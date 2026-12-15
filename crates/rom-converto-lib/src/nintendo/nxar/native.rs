//! Switch 1 native content: the decrypted NCAs of each input stored as
//! files, one snapshot per content meta and program, and a rebuild recipe
//! (extension `0x00010006`) per input that turns the archive back into the
//! DNSP or DXCI the input decrypts to, byte for byte.
//!
//! [`plan_native`] reads and checks the inputs; [`write_native`] streams
//! each input's decrypted bytes once: NCAs a snapshot needs go to the
//! writer, a gamecard's update partition becomes a system-update source
//! resource, and everything else becomes literal or fill segments, so the
//! recipe matches the stream by construction. [`rebuild`] replays the
//! recipes.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest as _, Sha256};

use super::error::{format_err, input_err};
use super::format::{EXT_RECIPES, MAX_MEDIA_PAYLOAD, rd_array, rd16, rd32, rd64};
use super::{
    AppSpec, DependencyKind, ExtOwner, MediaKind, MediaRef, NxFileRef, NxReader, NxSnapshot,
    NxWriter, NxarError, NxarResult, Platform, ProgramKind, SnapshotMetadata, SnapshotSpec,
    SnapshotType,
};
use crate::nintendo::nup::TreeNode;
use crate::nintendo::nx::container::detect_container;
use crate::nintendo::nx::decrypt::{DecryptPlan, DecryptSink, UPDATE_PARTITION, plan_pack};
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::extract::write::{create_dirs, remove_created_dirs};
use crate::nintendo::nx::extract::{NxExtractPart, PlainNcas, open_plain_section};
use crate::nintendo::nx::info::{
    CnmtTitleKind, NxControl, NxFullInfo, NxNacpTitle, RelatedTitleSummary,
};
use crate::nintendo::nx::keys::KeySet;
use crate::nintendo::nx::meta::read_meta_cnmt;
use crate::nintendo::nx::models::cnmt::{
    CNMT_CONTENT_TYPE_CONTROL, CNMT_CONTENT_TYPE_DATA, CNMT_CONTENT_TYPE_DELTA_FRAGMENT,
    CNMT_CONTENT_TYPE_HTML_DOCUMENT, CNMT_CONTENT_TYPE_LEGAL_INFORMATION, CNMT_CONTENT_TYPE_META,
    CNMT_CONTENT_TYPE_PROGRAM, CNMT_TYPE_ADD_ON_CONTENT, CNMT_TYPE_APPLICATION, CNMT_TYPE_PATCH,
    CnmtContent, PATCH_ID_BIT,
};
use crate::nintendo::nx::models::nacp::{
    NACP_NAME_SIZE, NACP_OFFSET_DISPLAY_VERSION, NACP_TITLE_ENTRY_SIZE, NacpLanguage,
};
use crate::nintendo::nx::models::nca::{
    CONTENT_TYPE_CONTROL, CONTENT_TYPE_DATA, CONTENT_TYPE_META, CONTENT_TYPE_PROGRAM,
    CONTENT_TYPE_PUBLIC_DATA, NcaHeader,
};
use crate::nintendo::nx::walker::{NcaInput, NcaWalker};
use crate::util::bytes::{u32_le, u64_le};
use crate::util::{
    CancelToken, Cancelled, ProgressReporter, is_safe_dirent_name, publish_set, scratch_output_file,
};

const RECIPE_MAGIC: &[u8; 8] = b"NXRECIPE";
const RECIPE_VERSION: u16 = 1;
const RECIPE_HEADER: usize = 72;
const SEGMENT_SIZE: usize = 48;
const CHECKSUM_SIZE: usize = 32;
const MAX_SEGMENTS: usize = 1 << 20;
const MAX_NAME: usize = 4096;
/// A run of one byte value at least this long outside stored files becomes
/// a fill segment.
const MIN_FILL: u64 = 64 << 10;
const LITERAL_LEVEL: i32 = 19;
/// Most bytes one recipe keeps as literals, before compression.
const MAX_LITERALS: usize = 64 << 20;
/// Largest zstd window a recipe's literal frame may use.
const LITERAL_WINDOW_LOG_MAX: u32 = 27;
const RECIPES_MAGIC: &[u8; 4] = b"NXRC";
const RECIPES_HEADER: usize = 16;
const MAX_RECIPES: usize = 4096;
/// Most bytes the recipe extensions of one archive may hold.
const MAX_RECIPE_BYTES: usize = 8 << 20;
const CHUNK: usize = 4 << 20;

/// NCA content type of HTML document and legal information NCAs.
const CONTENT_TYPE_MANUAL: u8 = 3;
const NACP_SIZE: u64 = 0x4000;
/// Nonzero when the title table is not the legacy UTF-8 one.
const NACP_TITLES_FORMAT: usize = 0x3215;
const NACP_DISPLAY_VERSION_SIZE: usize = 0x10;
const NSO_HEADER_SIZE: u64 = 0x100;
/// Most NACP and icon bytes one plan keeps, counted once per content meta
/// naming each Control NCA. A native pack has no package set whose budget
/// would bound them.
const MAX_CONTROL_BYTES: u64 = 256 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Segment {
    Literal(u64),
    Fill(u8, u64),
    /// A whole stored file, by size and SHA-256.
    File(u64, [u8; 32]),
}

impl Segment {
    fn len(self) -> u64 {
        match self {
            Self::Literal(n) | Self::Fill(_, n) | Self::File(n, _) => n,
        }
    }
}

/// One rebuild recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    /// File name of the original, a hint only.
    pub name: String,
    pub size: u64,
    pub sha256: [u8; 32],
    /// SHA-256 trailer of the encoded recipe, which identifies it.
    pub checksum: [u8; 32],
    segments: Vec<Segment>,
    /// One zstd frame with every literal byte in segment order.
    frame: Vec<u8>,
}

fn encode_recipe(
    name: &str,
    size: u64,
    sha256: &[u8; 32],
    segments: &[Segment],
    literals: &[u8],
) -> NxarResult<Vec<u8>> {
    if segments.is_empty() || segments.len() > MAX_SEGMENTS {
        return Err(NxarError::Limit(
            "a rebuild recipe needs 1 to 2^20 segments".into(),
        ));
    }
    let mut cut = name.len().min(MAX_NAME);
    while !name.is_char_boundary(cut) {
        cut -= 1;
    }
    let name = &name[..cut];
    let mut out = Vec::with_capacity(RECIPE_HEADER + name.len() + segments.len() * SEGMENT_SIZE);
    out.extend_from_slice(RECIPE_MAGIC);
    out.extend_from_slice(&RECIPE_VERSION.to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    out.extend_from_slice(&(segments.len() as u32).to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(sha256);
    out.extend_from_slice(&(literals.len() as u64).to_le_bytes());
    out.extend_from_slice(&(name.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(name.as_bytes());
    for segment in segments {
        let mut row = [0u8; SEGMENT_SIZE];
        let (kind, fill, digest) = match *segment {
            Segment::Literal(_) => (0, 0, None),
            Segment::Fill(byte, _) => (1, byte, None),
            Segment::File(_, digest) => (2, 0, Some(digest)),
        };
        row[0] = kind;
        row[1] = fill;
        row[8..16].copy_from_slice(&segment.len().to_le_bytes());
        if let Some(digest) = digest {
            row[16..].copy_from_slice(&digest);
        }
        out.extend_from_slice(&row);
    }
    out.extend_from_slice(&zstd::bulk::compress(literals, LITERAL_LEVEL)?);
    let checksum = Sha256::digest(&out);
    out.extend_from_slice(&checksum);
    Ok(out)
}

fn decode_recipe(bytes: &[u8]) -> NxarResult<Recipe> {
    if bytes.len() < RECIPE_HEADER + CHECKSUM_SIZE {
        return Err(format_err("rebuild recipe is truncated"));
    }
    let (body, checksum) = bytes.split_at(bytes.len() - CHECKSUM_SIZE);
    if Sha256::digest(body).as_slice() != checksum {
        return Err(NxarError::Integrity(
            "rebuild recipe checksum mismatch".into(),
        ));
    }
    if &body[..8] != RECIPE_MAGIC {
        return Err(format_err("not a rebuild recipe"));
    }
    if rd16(body, 8) != RECIPE_VERSION || rd16(body, 10) != 0 || rd32(body, 68) != 0 {
        return Err(NxarError::Unsupported("rebuild recipe version".into()));
    }
    let count = rd32(body, 12) as usize;
    let name_len = rd32(body, 64) as usize;
    if count == 0 || count > MAX_SEGMENTS || name_len > MAX_NAME {
        return Err(NxarError::Limit(
            "rebuild recipe segment count or name length".into(),
        ));
    }
    let tables = RECIPE_HEADER + name_len + count * SEGMENT_SIZE;
    if tables > body.len() {
        return Err(format_err("rebuild recipe is truncated"));
    }
    let name = std::str::from_utf8(&body[RECIPE_HEADER..RECIPE_HEADER + name_len])
        .map_err(|_| format_err("rebuild recipe name is not UTF-8"))?;
    let mut segments = Vec::with_capacity(count);
    let (mut covered, mut literal) = (0u64, 0u64);
    let (rows, _) = body[RECIPE_HEADER + name_len..tables].as_chunks::<SEGMENT_SIZE>();
    for row in rows {
        let n = rd64(row, 8);
        let zero_tail = row[16..].iter().all(|&b| b == 0);
        let segment = match row[0] {
            0 if row[1] == 0 && zero_tail => Segment::Literal(n),
            1 if zero_tail => Segment::Fill(row[1], n),
            2 if row[1] == 0 => Segment::File(n, rd_array(row, 16)),
            _ => return Err(format_err("unknown rebuild recipe segment")),
        };
        if n == 0 || row[2..8].iter().any(|&b| b != 0) {
            return Err(format_err("invalid rebuild recipe segment"));
        }
        if let Segment::Literal(n) = segment {
            literal = literal
                .checked_add(n)
                .ok_or_else(|| format_err("rebuild recipe size overflows"))?;
        }
        covered = covered
            .checked_add(n)
            .ok_or_else(|| format_err("rebuild recipe size overflows"))?;
        segments.push(segment);
    }
    if covered != rd64(body, 16) || literal != rd64(body, 56) {
        return Err(format_err(
            "rebuild recipe segments do not cover the original size",
        ));
    }
    Ok(Recipe {
        name: name.to_string(),
        size: covered,
        sha256: rd_array(body, 24),
        checksum: rd_array(checksum, 0),
        segments,
        frame: body[tables..].to_vec(),
    })
}

/// The recipe extension payload: `recipes` sorted by checksum, duplicates
/// dropped.
fn encode_recipes(mut recipes: Vec<Vec<u8>>) -> Vec<u8> {
    recipes.sort_by(|a, b| a[a.len() - CHECKSUM_SIZE..].cmp(&b[b.len() - CHECKSUM_SIZE..]));
    recipes.dedup();
    let mut out = Vec::with_capacity(RECIPES_HEADER + recipes.iter().map(Vec::len).sum::<usize>());
    out.extend_from_slice(RECIPES_MAGIC);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(RECIPES_HEADER as u16).to_le_bytes());
    out.extend_from_slice(&(recipes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for recipe in &recipes {
        out.extend_from_slice(&(recipe.len() as u64).to_le_bytes());
        out.extend_from_slice(recipe);
        out.resize(out.len().next_multiple_of(8), 0);
    }
    out
}

fn decode_recipes(payload: &[u8]) -> NxarResult<Vec<Recipe>> {
    if payload.len() < RECIPES_HEADER
        || &payload[..4] != RECIPES_MAGIC
        || rd16(payload, 4) != 1
        || rd16(payload, 6) != RECIPES_HEADER as u16
        || rd32(payload, 12) != 0
    {
        return Err(format_err("invalid rebuild recipe extension header"));
    }
    let count = rd32(payload, 8) as usize;
    if count == 0 || count > MAX_RECIPES {
        return Err(format_err("invalid rebuild recipe count"));
    }
    let mut at = RECIPES_HEADER;
    let mut recipes: Vec<Recipe> = Vec::with_capacity(count);
    for _ in 0..count {
        let start = at + 8;
        if start > payload.len() {
            return Err(format_err("rebuild recipe is truncated"));
        }
        let end = usize::try_from(rd64(payload, at))
            .ok()
            .and_then(|n| start.checked_add(n))
            .filter(|&end| end <= payload.len())
            .ok_or_else(|| format_err("rebuild recipe is truncated"))?;
        let recipe = decode_recipe(&payload[start..end])?;
        if recipes
            .last()
            .is_some_and(|prior| prior.checksum >= recipe.checksum)
        {
            return Err(format_err("rebuild recipes are unsorted or duplicated"));
        }
        recipes.push(recipe);
        let padded = end.next_multiple_of(8);
        if padded > payload.len() || payload[end..padded].iter().any(|&b| b != 0) {
            return Err(format_err("invalid rebuild recipe padding"));
        }
        at = padded;
    }
    if at != payload.len() {
        return Err(format_err("rebuild recipe extension has trailing bytes"));
    }
    Ok(recipes)
}

/// Every rebuild recipe `reader` keeps, with the application keeping it.
///
/// # Errors
/// Fails when a recipe extension is malformed.
pub fn recipes(reader: &NxReader) -> NxarResult<Vec<(u64, Recipe)>> {
    let mut out = Vec::new();
    for app in reader.apps() {
        if let Some(payload) = reader.extension(EXT_RECIPES, ExtOwner::App(app.id)) {
            out.extend(decode_recipes(payload)?.into_iter().map(|r| (app.id, r)));
        }
    }
    Ok(out)
}

/// Every file `reader` stores in a snapshot or source resource, by size and
/// SHA-256.
fn stored_files(reader: &NxReader) -> HashMap<(u64, [u8; 32]), NxFileRef> {
    let snapshots = (0..reader.snapshots().len()).flat_map(|i| reader.tree(i));
    let resources = reader
        .source_resources()
        .iter()
        .flat_map(|r| r.files.iter().map(|(_, f)| *f));
    let mut files = HashMap::new();
    for f in snapshots.filter_map(|(_, f)| f).chain(resources) {
        let digest = reader.file_info(f);
        files.entry((digest.size, digest.sha256)).or_insert(f);
    }
    files
}

/// Writes what `recipe` rebuilds to `out`, checking every stored file and
/// the SHA-256 of the whole output.
fn apply(
    reader: &NxReader,
    files: &HashMap<(u64, [u8; 32]), NxFileRef>,
    recipe: &Recipe,
    out: &mut dyn Write,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxarResult<()> {
    let mut literals = zstd::stream::read::Decoder::with_buffer(recipe.frame.as_slice())?;
    literals.window_log_max(LITERAL_WINDOW_LOG_MAX)?;
    let mut whole = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut copy = |src: &mut dyn Read, mut left: u64| -> NxarResult<()> {
        while left > 0 {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let n = (buf.len() as u64).min(left) as usize;
            src.read_exact(&mut buf[..n])?;
            whole.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            progress.inc(n as u64);
            left -= n as u64;
        }
        Ok(())
    };
    for &segment in &recipe.segments {
        match segment {
            Segment::Literal(n) => copy(&mut literals, n)?,
            Segment::Fill(byte, n) => copy(&mut std::io::repeat(byte), n)?,
            Segment::File(n, digest) => {
                let f = files.get(&(n, digest)).ok_or_else(|| {
                    format_err(format!(
                        "{}: a file the recipe needs is missing",
                        recipe.name
                    ))
                })?;
                copy(&mut reader.open_file(*f)?, n)?;
            }
        }
    }
    if literals.read(&mut [0u8; 1])? != 0 {
        return Err(NxarError::Integrity(format!(
            "{}: recipe literals run past their segments",
            recipe.name
        )));
    }
    if <[u8; 32]>::from(whole.finalize()) != recipe.sha256 {
        return Err(NxarError::Integrity(format!(
            "rebuilt {} does not match its SHA-256",
            recipe.name
        )));
    }
    Ok(())
}

/// What the recipes of `reader`, read from the archive at `input`, rebuild
/// into `output_dir`: each recipe and the file it writes. Empty when the
/// archive keeps no recipe.
///
/// # Errors
/// Fails when a recipe is malformed, names a file that is unsafe, not a
/// `.dnsp` or `.dxci`, repeated (ignoring case) or `input` itself, or
/// needs a file the archive lacks; I/O errors resolving `input`.
pub(crate) fn rebuild_targets(
    reader: &NxReader,
    input: &Path,
    output_dir: &Path,
) -> NxarResult<Vec<(Recipe, PathBuf)>> {
    let files = stored_files(reader);
    let input = input.canonicalize()?;
    // Names are folded because a case-insensitive volume maps names that
    // differ only in case to one file.
    let input_name = output_dir
        .canonicalize()
        .ok()
        .filter(|dir| Some(dir.as_path()) == input.parent())
        .and(input.file_name())
        .map(|n| n.to_string_lossy().to_lowercase());
    let mut names = HashSet::new();
    let mut targets: Vec<(Recipe, PathBuf)> = Vec::new();
    for (_, recipe) in recipes(reader)? {
        let folded = recipe.name.to_lowercase();
        let container = [".dnsp", ".dxci"]
            .iter()
            .any(|ext| folded.len() > ext.len() && folded.ends_with(ext));
        if !container || !is_safe_dirent_name(&recipe.name) {
            return Err(format_err(format!(
                "rebuild recipe name {:?} is not a safe .dnsp or .dxci file name",
                recipe.name
            )));
        }
        let path = output_dir.join(&recipe.name);
        if input_name.as_ref() == Some(&folded) || path.canonicalize().is_ok_and(|p| p == input) {
            return Err(format_err(format!(
                "rebuild recipe {} would replace the archive it is read from",
                recipe.name
            )));
        }
        if !names.insert(folded) {
            return Err(format_err(format!(
                "two rebuild recipes are named {}",
                recipe.name
            )));
        }
        let missing = recipe.segments.iter().any(|s| match *s {
            Segment::File(n, digest) => !files.contains_key(&(n, digest)),
            _ => false,
        });
        if missing {
            return Err(format_err(format!(
                "{}: a file the recipe needs is missing",
                recipe.name
            )));
        }
        targets.push((recipe, path));
    }
    Ok(targets)
}

/// Each snapshot's own meta NCA, keyed by its stored digest, with the first
/// snapshot it belongs to. Built once per archive so naming every recipe
/// does not walk every snapshot tree again.
pub(crate) fn snapshot_metas(reader: &NxReader) -> HashMap<(u64, [u8; 32]), (NxFileRef, usize)> {
    let mut metas = HashMap::new();
    for (i, snap) in reader.snapshots().iter().enumerate() {
        let Some(content_id) = snap.content_id else {
            continue;
        };
        // An update's tree holds its base's meta NCA too, so the snapshot's
        // own one is found by its content ID.
        let name = format!("{}.cnmt.nca", hex::encode(content_id));
        if let Some(f) = reader
            .tree(i)
            .into_iter()
            .find_map(|(node, f)| f.filter(|_| node.path.eq_ignore_ascii_case(&name)))
        {
            let digest = reader.file_info(f);
            metas.entry((digest.size, digest.sha256)).or_insert((f, i));
        }
    }
    metas
}

/// The title `recipe` rebuilds, as `nx info` describes a container: the
/// CNMT of the first snapshot whose meta NCA (from [`snapshot_metas`]) the
/// recipe stores, the other such snapshots as related titles, and that
/// snapshot's title (else the app's) and display version as its control.
/// `None` when the recipe stores no snapshot's meta NCA. Stored NCAs are
/// decrypted, so no keys are needed.
///
/// # Errors
/// Fails when a stored meta NCA cannot be read.
pub(crate) fn recipe_title(
    reader: &NxReader,
    metas: &HashMap<(u64, [u8; 32]), (NxFileRef, usize)>,
    recipe: &Recipe,
) -> NxResult<Option<NxFullInfo>> {
    // Keyed by snapshot, so the first snapshot stored is the primary title.
    let stored: BTreeMap<usize, NxFileRef> = recipe
        .segments
        .iter()
        .filter_map(|segment| match *segment {
            Segment::File(n, digest) => metas.get(&(n, digest)).map(|&(f, i)| (i, f)),
            _ => None,
        })
        .collect();
    let mut titles = Vec::with_capacity(stored.len());
    for (i, f) in stored {
        let size = reader.file_info(f).size;
        let cnmt = read_meta_cnmt(reader.file_storage(f)?, 0, size, &KeySet::default())?;
        titles.push((cnmt, &reader.snapshots()[i]));
    }
    let mut titles = titles.into_iter();
    let Some((cnmt, snap)) = titles.next() else {
        return Ok(None);
    };
    let title = snap
        .metadata
        .as_ref()
        .and_then(|m| m.title.clone())
        .or_else(|| {
            reader
                .apps()
                .iter()
                .find(|app| app.id == snap.app)
                .and_then(|app| app.title.clone())
        });
    Ok(Some(NxFullInfo {
        application_title_id: cnmt.title_id,
        title_version: cnmt.version,
        title_kind: CnmtTitleKind::from_byte(cnmt.content_type),
        base_application_id: cnmt.base_application_id(),
        related_titles: titles
            .map(|(cnmt, _)| RelatedTitleSummary {
                title_id: cnmt.title_id,
                title_id_hex: format!("{:016X}", cnmt.title_id),
                kind: CnmtTitleKind::from_byte(cnmt.content_type),
                version: cnmt.version,
                control: None,
            })
            .collect(),
        control: Some(NxControl {
            titles: title
                .into_iter()
                .map(|name| NxNacpTitle {
                    language: "AmericanEnglish".into(),
                    name,
                    publisher: String::new(),
                })
                .collect(),
            display_version: snap.display_version.clone().unwrap_or_default(),
            ..NxControl::default()
        }),
        ..NxFullInfo::default()
    }))
}

/// Rebuilds every target of [`rebuild_targets`] from `reader`. Each is
/// written to a scratch file and checked, then all are published together;
/// an existing output is replaced only with `overwrite`. A failed or
/// cancelled run removes the folders it created that are still empty.
///
/// # Errors
/// Fails when a stored file is corrupt, a result does not match its
/// SHA-256, on I/O errors, and with [`NxarError::Cancelled`] once `cancel`
/// fires.
pub(crate) fn rebuild(
    reader: &NxReader,
    targets: &[(Recipe, PathBuf)],
    overwrite: bool,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxarResult<()> {
    let mut created = Vec::new();
    let result = stage_and_publish(reader, targets, overwrite, progress, cancel, &mut created);
    if result.is_err() {
        remove_created_dirs(&created);
    }
    result
}

fn stage_and_publish(
    reader: &NxReader,
    targets: &[(Recipe, PathBuf)],
    overwrite: bool,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
    created: &mut Vec<PathBuf>,
) -> NxarResult<()> {
    let files = stored_files(reader);
    let mut members = Vec::with_capacity(targets.len());
    for (recipe, path) in targets {
        if let Some(parent) = path.parent() {
            create_dirs(parent, created)?;
        }
        let file = scratch_output_file(path)?;
        let mut out = BufWriter::new(file.as_file());
        apply(reader, &files, recipe, &mut out, progress, cancel)?;
        out.flush()?;
        drop(out);
        members.push((file.into_temp_path(), path.as_path()));
    }
    publish_set(members, overwrite)?;
    Ok(())
}

/// Whether `snapshot` stores native NCAs rather than a file tree.
pub fn is_native(snapshot: &NxSnapshot) -> bool {
    snapshot.addon_id.is_none() && snapshot.content_id.is_some_and(|id| id != [0; 16])
}

/// The NCAs native snapshot `snap` stores, as `(name, storage, offset,
/// size)` read in place from `reader`. An update's NCAs include its base's.
/// Each file record gets one view in `views`, shared by every snapshot
/// naming it.
///
/// # Errors
/// Fails when a file record cannot be opened.
pub(crate) fn snapshot_ncas(
    reader: &NxReader,
    snap: usize,
    views: &mut HashMap<NxFileRef, Arc<dyn NcaInput>>,
) -> NxarResult<PlainNcas> {
    let mut ncas = Vec::new();
    for (node, f) in reader.tree(snap) {
        if let (Some(size), Some(f)) = (node.size, f) {
            let view = match views.entry(f) {
                Entry::Occupied(e) => e.get().clone(),
                Entry::Vacant(e) => e.insert(reader.file_storage(f)?).clone(),
            };
            ncas.push((node.path, view, 0, size));
        }
    }
    Ok(ncas)
}

/// The checked inputs of a native pack and the snapshots it adds.
pub(crate) struct NativePlan {
    inputs: Vec<NativeInput>,
    /// Every NCA by name: its input, offset and size. A gamecard may copy
    /// an NCA into several partitions; the first copy is the one read.
    ncas: HashMap<String, (usize, u64, u64)>,
    pub(crate) metas: Vec<Meta>,
    /// The snapshots of every application, in add order.
    pub(crate) apps: BTreeMap<u64, Vec<Planned>>,
}

/// One input: its decrypted view, the application keeping its recipe and
/// the file name the recipe rebuilds.
struct NativeInput {
    plan: Arc<DecryptPlan>,
    owner: u64,
    name: String,
}

impl NativePlan {
    /// Bytes [`write_native`] streams: every input's decrypted size,
    /// saturating so absurd sizes fail the space check.
    pub(crate) fn total(&self) -> u64 {
        self.inputs
            .iter()
            .fold(0, |sum: u64, i| sum.saturating_add(i.plan.total))
    }

    /// The decrypted NCA `name` as its input view, offset and size.
    pub(crate) fn nca(&self, name: &str) -> Option<(Arc<dyn NcaInput>, u64, u64)> {
        let &(input, offset, size) = self.ncas.get(name)?;
        Some((self.inputs[input].plan.clone(), offset, size))
    }
}

/// Reads the decrypted NCAs of every NSP, NSZ, XCI, XCZ, DNSP or DXCI in
/// `inputs` and plans their native snapshots: one per content meta and
/// program, an update's view holding its base NCAs too. Pushes what it
/// leaves out to `warnings`, such as the dependency of a DLC on an
/// application version no input holds.
///
/// # Errors
/// Fails when an input cannot be decrypted (see
/// [`decrypt_container`](crate::nintendo::nx::decrypt_container)), holds
/// encrypted NCAs `keys` cannot open, Switch 2 content or no content meta,
/// misses an NCA its CNMT lists or lists one twice, when two inputs
/// rebuild to one file name (ignoring case), an update has no single base
/// among the inputs, or a content meta repeats.
pub(crate) fn plan_native(
    inputs: &[PathBuf],
    keys: &KeySet,
    warnings: &mut Vec<String>,
) -> NxResult<NativePlan> {
    let mut plan = NativePlan {
        inputs: Vec::with_capacity(inputs.len()),
        ncas: HashMap::new(),
        metas: Vec::new(),
        apps: BTreeMap::new(),
    };
    let mut names = HashSet::new();
    let mut kept = 0;
    for path in inputs {
        let ext = if detect_container(path)?.is_xci() {
            "dxci"
        } else {
            "dnsp"
        };
        let name = path
            .with_extension(ext)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !names.insert(name.to_lowercase()) {
            return Err(NxError::UnsupportedPackInput(format!(
                "{} and another input both rebuild to {name}; rename one of them",
                path.display()
            )));
        }
        let decrypted = Arc::new(plan_pack(path, keys).map_err(|err| match err {
            NxError::MissingKey { name } => NxError::UnsupportedPackInput(format!(
                "{} holds encrypted NCAs, which need {name} from prod.keys",
                path.display()
            )),
            other => other,
        })?);
        warnings.extend(decrypted.warnings.iter().cloned());
        let found = scan(path, &decrypted, &mut kept, warnings)?;
        let owner = found
            .first()
            .ok_or_else(|| NxError::NoContentInInput(path.clone()))?
            .app;
        for (nca, offset, size) in decrypted.ncas() {
            plan.ncas
                .entry(nca.to_string())
                .or_insert((plan.inputs.len(), offset, size));
        }
        plan.inputs.push(NativeInput {
            plan: decrypted,
            owner,
            name,
        });
        plan.metas.extend(found);
    }
    plan.apps = plan_snapshots(&plan.metas, warnings)?;
    Ok(plan)
}

/// Writes `plan` into `writer`: its snapshots with each one's own NACP
/// display metadata, a system-update source resource per gamecard update
/// partition, and per input a recipe that rebuilds the DNSP or DXCI
/// `nx decrypt` makes of it. Starts `progress` with [`NativePlan::total`]
/// and leaves finishing it to the caller.
///
/// # Errors
/// Fails when two NCAs of one name differ, an input changed since it was
/// planned, on writer and I/O errors, and with [`NxError::Cancelled`] once
/// `cancel` fires.
pub(crate) fn write_native(
    writer: &mut NxWriter,
    plan: &NativePlan,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<()> {
    let mut stored: HashMap<String, Option<Stored>> = plan
        .apps
        .values()
        .flatten()
        .flat_map(|p| &p.files)
        .map(|name| (name.clone(), None))
        .collect();
    progress.start(plan.total(), "Packing Switch content");
    let mut recipes: BTreeMap<u64, Vec<Vec<u8>>> = BTreeMap::new();
    let mut resources = BTreeMap::new();
    for input in &plan.inputs {
        let mut sink = PackSink {
            writer: &mut *writer,
            cancel,
            stored: &mut stored,
            resource: None,
            whole: Sha256::new(),
            recipe: RecipeBuilder::default(),
        };
        input.plan.stream(&mut sink, progress, cancel)?;
        let PackSink {
            resource,
            whole,
            mut recipe,
            ..
        } = sink;
        recipe.end_run()?;
        let bytes = encode_recipe(
            &input.name,
            input.plan.total,
            &whole.finalize().into(),
            &recipe.segments,
            &recipe.literals,
        )?;
        recipes.entry(input.owner).or_default().push(bytes);
        if let Some((f, size, sha256)) = resource {
            resources.entry((input.owner, sha256)).or_insert((f, size));
        }
    }

    for (&app, planned) in &plan.apps {
        writer.set_app(AppSpec {
            platform: Platform::Switch1,
            id: app,
        })?;
        let mut ids = Vec::with_capacity(planned.len());
        for p in planned {
            let m = &plan.metas[p.meta];
            let mut entries = Vec::with_capacity(p.files.len());
            for name in &p.files {
                let (f, size, _) = stored[name].expect("every snapshot file is streamed");
                let node = TreeNode {
                    path: name.clone(),
                    size: Some(size),
                };
                entries.push((node, Some(f)));
            }
            let program = p.program.map(|(id, offset)| {
                let kind = if offset == 0 {
                    ProgramKind::Primary
                } else {
                    ProgramKind::Auxiliary
                };
                (id, kind)
            });
            let metadata = match &p.control {
                Some(control) => Some(snapshot_metadata(writer, control)?),
                None => None,
            };
            let id = writer.add_snapshot(SnapshotSpec {
                app,
                program,
                kind: m.kind,
                version: m.version,
                content_id: m.content_id,
                addon_id: None,
                build_id: p.build_id,
                display_version: p.control.as_ref().and_then(|c| c.display_version.clone()),
                npdm: None,
                required_firmware: m.required_firmware,
                metadata,
                deps: p.deps.iter().map(|&(kind, to)| (kind, ids[to])).collect(),
                entries,
            })?;
            ids.push(id);
        }
    }
    for ((app, _), (f, size)) in resources {
        let node = TreeNode {
            path: UPDATE_PARTITION.into(),
            size: Some(size),
        };
        writer.add_source_resource(app, 1, vec![(node, Some(f))])?;
    }
    let mut total = 0;
    for (app, list) in recipes {
        let payload = encode_recipes(list);
        total += payload.len();
        if total > MAX_RECIPE_BYTES {
            return Err(NxarError::Limit("rebuild recipes exceed 8 MiB".into()).into());
        }
        writer.add_extension(EXT_RECIPES, ExtOwner::App(app), payload)?;
    }
    Ok(())
}

/// One content meta of an input.
pub(crate) struct Meta {
    pub(crate) kind: SnapshotType,
    pub(crate) title_id: u64,
    pub(crate) version: u32,
    pub(crate) app: u64,
    /// Content ID of the meta NCA.
    content_id: [u8; 16],
    /// The update title of an application.
    patch_id: Option<u64>,
    required_firmware: Option<u32>,
    /// The application version a DLC needs.
    required_version: u32,
    records: Vec<CnmtContent>,
    /// The meta NCA and every NCA its records name that the input holds.
    files: Vec<String>,
    programs: Vec<Program>,
    /// Readable Control NCAs by program ID and ID offset.
    controls: Vec<(u64, u8, Arc<Control>)>,
}

struct Program {
    id: u64,
    offset: u8,
    build_id: [u8; 32],
}

/// The display metadata of a Control NCA.
pub(crate) struct Control {
    pub(crate) nacp: Arc<[u8]>,
    display_version: Option<String>,
    /// Populated title entries in NACP order: language, name and publisher.
    titles: Vec<(NacpLanguage, Option<String>, Option<String>)>,
    /// PNG or JPEG icons in NACP order.
    pub(crate) icons: Vec<(NacpLanguage, Arc<[u8]>)>,
}

/// One snapshot to add: its content meta, program ID and ID offset, files
/// and the earlier snapshots of its application it depends on.
pub(crate) struct Planned {
    pub(crate) meta: usize,
    pub(crate) program: Option<(u64, u8)>,
    build_id: [u8; 32],
    pub(crate) control: Option<Arc<Control>>,
    deps: Vec<(DependencyKind, usize)>,
    pub(crate) files: Vec<String>,
}

/// Reads every content meta of an input's decrypted container, its
/// records, programs and controls. Each Control NCA is read once; every
/// content meta naming it charges its bytes to `kept`.
fn scan(
    path: &Path,
    plan: &Arc<DecryptPlan>,
    kept: &mut u64,
    warnings: &mut Vec<String>,
) -> NxResult<Vec<Meta>> {
    let src: Arc<dyn NcaInput> = plan.clone();
    let keys = KeySet::default();
    let mut controls: HashMap<String, Option<Arc<Control>>> = HashMap::new();
    // A gamecard may copy NCAs into several partitions; the copies are one
    // unit, and the stream refuses copies that differ.
    let mut units: HashMap<&str, (u64, u64)> = HashMap::new();
    let mut order = Vec::new();
    for (name, offset, size) in plan.ncas() {
        if units.insert(name, (offset, size)).is_none() {
            order.push(name);
        }
    }
    let mut metas = Vec::new();
    for name in order {
        let (offset, size) = units[name];
        let is_meta = NcaWalker::open(src.clone(), offset, size, &keys)
            .is_ok_and(|w| w.header.content_type == CONTENT_TYPE_META);
        if !is_meta {
            continue;
        }
        let cnmt = read_meta_cnmt(src.clone(), offset, size, &keys)?;
        let what = format!("{name} in {}", path.display());
        match cnmt.platform {
            0 => {}
            1 => {
                return Err(input_err(format!(
                    "{what} is Switch 2 content, which the nx family does not pack"
                ))
                .into());
            }
            other => {
                return Err(input_err(format!("{what} has unknown CNMT platform {other}")).into());
            }
        }
        let kind = match cnmt.content_type {
            CNMT_TYPE_APPLICATION => SnapshotType::Base,
            CNMT_TYPE_PATCH => SnapshotType::Update,
            CNMT_TYPE_ADD_ON_CONTENT => SnapshotType::Dlc,
            other => {
                warnings.push(format!(
                    "{what} has content meta type {other:#04x}, which is not packed"
                ));
                continue;
            }
        };
        let ext = &cnmt.extended_header;
        let need = if kind == SnapshotType::Update {
            0x18
        } else {
            0x10
        };
        if ext.len() < need {
            return Err(input_err(format!("{what}: CNMT extended header is too small")).into());
        }
        let (app, patch_id, required_firmware, required_version) = match kind {
            SnapshotType::Base => (cnmt.title_id, Some(u64_le(ext, 0)), Some(u32_le(ext, 8)), 0),
            SnapshotType::Update => (u64_le(ext, 0), None, Some(u32_le(ext, 8)), 0),
            _ => (u64_le(ext, 0), None, None, u32_le(ext, 8)),
        };
        if cnmt.title_id == 0 || app == 0 {
            return Err(
                input_err(format!("{what}: CNMT has a zero title or application ID")).into(),
            );
        }
        let content_id = content_id_of(name)
            .filter(|_| name.ends_with(".cnmt.nca"))
            .ok_or_else(|| input_err(format!("{what} is not named after its content ID")))?;

        let mut meta = Meta {
            kind,
            title_id: cnmt.title_id,
            version: cnmt.version,
            app,
            content_id,
            patch_id,
            required_firmware,
            required_version,
            records: Vec::new(),
            files: vec![name.to_string()],
            programs: Vec::new(),
            controls: Vec::new(),
        };
        // Update content carries the update's ID; snapshots name the
        // program it updates.
        let program_id = |header: &NcaHeader| match kind {
            SnapshotType::Update => header.title_id & !PATCH_ID_BIT,
            _ => header.title_id,
        };
        let mut control_keys = HashSet::new();
        let mut program_offsets = HashSet::new();
        let mut ids = HashSet::new();
        for record in &cnmt.contents {
            if record.content_type == CNMT_CONTENT_TYPE_META {
                continue;
            }
            let nca_id = hex::encode(record.content_id);
            if !ids.insert(record.content_id) {
                return Err(input_err(format!("{what} lists content {nca_id} twice")).into());
            }
            let file = format!("{nca_id}.nca");
            let Some(&(offset, size)) = units.get(file.as_str()) else {
                // A delta fragment only updates an older install.
                if record.content_type == CNMT_CONTENT_TYPE_DELTA_FRAGMENT {
                    continue;
                }
                return Err(NxError::MissingReferencedNca {
                    input: path.to_path_buf(),
                    nca_id,
                });
            };
            let header = NcaWalker::open(src.clone(), offset, size, &keys)?.header;
            if !record_matches(record.content_type, header.content_type) {
                return Err(input_err(format!(
                    "{file} in {}: CNMT record type {} does not match NCA content type {}",
                    path.display(),
                    record.content_type,
                    header.content_type
                ))
                .into());
            }
            meta.files.push(file.clone());
            match record.content_type {
                CNMT_CONTENT_TYPE_PROGRAM => {
                    if !program_offsets.insert(record.id_offset) {
                        return Err(input_err(format!(
                            "{what} lists two Program NCAs at ID offset {}",
                            record.id_offset
                        ))
                        .into());
                    }
                    meta.programs.push(Program {
                        id: program_id(&header),
                        offset: record.id_offset,
                        build_id: build_id(&src, offset, size, &file, warnings)?,
                    });
                }
                CNMT_CONTENT_TYPE_CONTROL => {
                    if !control_keys.insert((program_id(&header), record.id_offset)) {
                        return Err(input_err(format!(
                            "{what} lists two Control NCAs for one program"
                        ))
                        .into());
                    }
                    let control = match controls.get(&file) {
                        Some(cached) => cached.clone().map(|c| {
                            let icons: u64 = c.icons.iter().map(|(_, i)| i.len() as u64).sum();
                            keep(kept, c.nacp.len() as u64 + icons).map(|()| c)
                        }),
                        None => {
                            let read = read_control(&src, offset, size, &file, kept, warnings)
                                .map(Arc::new);
                            controls.insert(file.clone(), read.as_ref().ok().cloned());
                            Some(read)
                        }
                    };
                    match control {
                        Some(Ok(c)) => {
                            meta.controls
                                .push((program_id(&header), record.id_offset, c))
                        }
                        Some(Err(err)) => warnings.push(format!(
                            "{file} in {}: display metadata left out: {err}",
                            path.display()
                        )),
                        // Its first read failed and warned.
                        None => {}
                    }
                }
                _ => {}
            }
            meta.records.push(record.clone());
        }
        metas.push(meta);
    }
    Ok(metas)
}

/// Whether a CNMT record of `record` type may name an NCA of `content`
/// type.
fn record_matches(record: u8, content: u8) -> bool {
    matches!(
        (record, content),
        (CNMT_CONTENT_TYPE_PROGRAM, CONTENT_TYPE_PROGRAM)
            | (CNMT_CONTENT_TYPE_CONTROL, CONTENT_TYPE_CONTROL)
            | (
                CNMT_CONTENT_TYPE_HTML_DOCUMENT | CNMT_CONTENT_TYPE_LEGAL_INFORMATION,
                CONTENT_TYPE_MANUAL
            )
            | (
                CNMT_CONTENT_TYPE_DATA | CNMT_CONTENT_TYPE_DELTA_FRAGMENT,
                CONTENT_TYPE_DATA | CONTENT_TYPE_PUBLIC_DATA
            )
    )
}

/// The content ID a `<id>.nca` or `<id>.cnmt.nca` name carries.
fn content_id_of(name: &str) -> Option<[u8; 16]> {
    let (hex_id, rest) = name.split_at_checked(32)?;
    if rest != ".nca" && rest != ".cnmt.nca" {
        return None;
    }
    let mut id = [0u8; 16];
    hex::decode_to_slice(hex_id, &mut id).ok()?;
    Some(id)
}

/// The build ID of ExeFS `main` in the Program NCA at `offset`, zero when
/// the ExeFS has no `main` or it is no NSO module (warned).
fn build_id(
    src: &Arc<dyn NcaInput>,
    offset: u64,
    size: u64,
    name: &str,
    warnings: &mut Vec<String>,
) -> NxResult<[u8; 32]> {
    let (storage, tree) =
        open_plain_section(src.clone(), offset, size, name, 0, NxExtractPart::Exefs)?;
    let Some(main) = tree.files.iter().find(|f| f.path == Path::new("main")) else {
        return Ok([0; 32]);
    };
    let mut header = [0u8; 0x60];
    if main.size >= NSO_HEADER_SIZE {
        storage.read_exact_at(&mut header, main.offset)?;
    }
    if &header[..4] != b"NSO0" {
        warnings.push(format!(
            "{name}: ExeFS main is not an NSO0 module; its build ID is left out"
        ));
        return Ok([0; 32]);
    }
    Ok(rd_array(&header, 0x40))
}

/// Charges `n` NACP and icon bytes to `kept`.
///
/// # Errors
/// Fails once `kept` passes [`MAX_CONTROL_BYTES`].
fn keep(kept: &mut u64, n: u64) -> NxResult<()> {
    *kept = kept.saturating_add(n);
    if *kept > MAX_CONTROL_BYTES {
        return Err(NxarError::Limit(
            "the inputs' Control NCAs hold more than 256 MiB of NACPs and icons".into(),
        )
        .into());
    }
    Ok(())
}

/// Reads `control.nacp` and the `icon_<language>.dat` files at the root of
/// the Control NCA at `offset`, charging what it keeps to `kept`.
fn read_control(
    src: &Arc<dyn NcaInput>,
    offset: u64,
    size: u64,
    name: &str,
    kept: &mut u64,
    warnings: &mut Vec<String>,
) -> NxResult<Control> {
    let (storage, tree) =
        open_plain_section(src.clone(), offset, size, name, 0, NxExtractPart::Romfs)?;
    let mut read = |offset: u64, size: u64| -> NxResult<Vec<u8>> {
        keep(kept, size)?;
        let mut bytes = vec![0u8; size as usize];
        storage.read_exact_at(&mut bytes, offset)?;
        Ok(bytes)
    };
    let nacp = tree
        .files
        .iter()
        .find(|f| f.path == Path::new("control.nacp"))
        .ok_or_else(|| input_err("the Control RomFS has no control.nacp"))?;
    if nacp.size != NACP_SIZE {
        return Err(input_err(format!(
            "control.nacp is {} bytes, not {NACP_SIZE:#x}",
            nacp.size
        ))
        .into());
    }
    let nacp = read(nacp.offset, nacp.size)?;
    let mut icons = Vec::new();
    for f in &tree.files {
        let Some(language) = f.path.to_str().and_then(NacpLanguage::from_icon_file_name) else {
            continue;
        };
        if f.size > MAX_MEDIA_PAYLOAD {
            return Err(
                input_err(format!("{}: icon is larger than 64 MiB", f.path.display())).into(),
            );
        }
        let bytes = read(f.offset, f.size)?;
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            icons.push((language, bytes.into()));
        }
    }

    let legacy_titles = nacp[NACP_TITLES_FORMAT] == 0;
    if !legacy_titles {
        warnings.push(format!(
            "{name}: control.nacp uses an unsupported title table; titles and publishers left out"
        ));
    }
    let mut text = |bytes: &[u8], field: &str| -> Option<String> {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        if end == 0 {
            return None;
        }
        let text = std::str::from_utf8(&bytes[..end]).ok();
        if text.is_none() {
            warnings.push(format!(
                "{name}: control.nacp {field} is not UTF-8; left out"
            ));
        }
        text.map(str::to_string)
    };
    let mut titles = Vec::new();
    if legacy_titles {
        for (i, language) in NacpLanguage::ALL.into_iter().enumerate() {
            let entry = &nacp[i * NACP_TITLE_ENTRY_SIZE..(i + 1) * NACP_TITLE_ENTRY_SIZE];
            let title = text(&entry[..NACP_NAME_SIZE], &format!("{language:?} name"));
            let publisher = text(&entry[NACP_NAME_SIZE..], &format!("{language:?} publisher"));
            if title.is_some() || publisher.is_some() {
                titles.push((language, title, publisher));
            }
        }
    }
    let display_version = text(
        &nacp[NACP_OFFSET_DISPLAY_VERSION..NACP_OFFSET_DISPLAY_VERSION + NACP_DISPLAY_VERSION_SIZE],
        "display version",
    );
    Ok(Control {
        nacp: nacp.into(),
        display_version,
        titles,
        icons,
    })
}

/// Lists the snapshots of every application: each base program, each
/// update over the one base among the inputs, each DLC. A DLC needing an
/// application version no input holds is listed without that dependency,
/// and warned.
fn plan_snapshots(
    metas: &[Meta],
    warnings: &mut Vec<String>,
) -> NxResult<BTreeMap<u64, Vec<Planned>>> {
    let mut by_app: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (i, m) in metas.iter().enumerate() {
        by_app.entry(m.app).or_default().push(i);
    }
    let mut apps = BTreeMap::new();
    for (app, mut list) in by_app {
        let key = |&i: &usize| (metas[i].kind, metas[i].title_id, metas[i].version);
        list.sort_by_key(key);
        if let Some(w) = list.windows(2).find(|w| key(&w[0]) == key(&w[1])) {
            let m = &metas[w[0]];
            return Err(input_err(format!(
                "{:016x} v{} is among the inputs twice",
                m.title_id, m.version
            ))
            .into());
        }
        let bases: Vec<usize> = list
            .iter()
            .copied()
            .filter(|&i| metas[i].kind == SnapshotType::Base)
            .collect();
        let mut planned: Vec<Planned> = Vec::new();
        for &i in &list {
            let m = &metas[i];
            let what = format!("{:016x} v{}", m.title_id, m.version);
            let control = |id: u64, offset: u8| {
                m.controls
                    .iter()
                    .find(|(cid, coff, _)| *cid == id && *coff == offset)
                    .map(|(_, _, c)| c.clone())
            };
            let mut files = m.files.clone();
            match m.kind {
                SnapshotType::Base => {
                    if !m.programs.iter().any(|p| p.offset == 0) {
                        return Err(
                            input_err(format!("base {what} lists no primary Program")).into()
                        );
                    }
                    files.sort();
                    for p in &m.programs {
                        planned.push(Planned {
                            meta: i,
                            program: Some((p.id, p.offset)),
                            build_id: p.build_id,
                            control: control(p.id, p.offset),
                            deps: Vec::new(),
                            files: files.clone(),
                        });
                    }
                }
                SnapshotType::Update => {
                    let &[base_meta] = bases.as_slice() else {
                        return Err(input_err(if bases.is_empty() {
                            format!("update {what} has no base among the inputs")
                        } else {
                            format!("update {what} has several base versions among the inputs")
                        })
                        .into());
                    };
                    let base = &metas[base_meta];
                    if base.patch_id != Some(m.title_id) {
                        return Err(input_err(format!(
                            "update {what} is not the update of base {:016x}",
                            base.title_id
                        ))
                        .into());
                    }
                    let base_snaps: Vec<usize> = (0..planned.len())
                        .filter(|&s| planned[s].meta == base_meta)
                        .collect();
                    let base_program = |s: usize| planned[s].program.unwrap_or_default();
                    for p in &m.programs {
                        let known = base_snaps
                            .iter()
                            .any(|&s| base_program(s) == (p.id, p.offset));
                        let new = p.offset != 0
                            && !base_snaps.iter().any(|&s| {
                                let (id, offset) = base_program(s);
                                id == p.id || offset == p.offset
                            });
                        if !known && !new {
                            return Err(input_err(format!(
                                "update {what} Program {:016x} does not match its base",
                                p.id
                            ))
                            .into());
                        }
                    }
                    for name in &base.files {
                        if !m.files.contains(name) {
                            files.push(name.clone());
                            continue;
                        }
                        let id = content_id_of(name);
                        let record = |meta: &Meta| {
                            meta.records
                                .iter()
                                .find(|r| Some(r.content_id) == id)
                                .cloned()
                        };
                        if record(base).is_none() || record(base) != record(m) {
                            return Err(input_err(format!(
                                "update {what} and its base list {name} differently"
                            ))
                            .into());
                        }
                    }
                    files.sort();
                    let primary = base_snaps.iter().copied().find(|&s| base_program(s).1 == 0);
                    let mut selections = Vec::new();
                    for &s in &base_snaps {
                        let (id, offset) = base_program(s);
                        let build_id = m
                            .programs
                            .iter()
                            .find(|p| p.offset == offset && p.build_id != [0; 32])
                            .map_or(planned[s].build_id, |p| p.build_id);
                        selections.push((id, offset, build_id, s));
                    }
                    for p in &m.programs {
                        if !base_snaps.iter().any(|&s| base_program(s).1 == p.offset)
                            && let Some(primary) = primary
                        {
                            selections.push((p.id, p.offset, p.build_id, primary));
                        }
                    }
                    for (id, offset, build_id, base_snap) in selections {
                        planned.push(Planned {
                            meta: i,
                            program: Some((id, offset)),
                            build_id,
                            control: control(id, offset),
                            deps: vec![(DependencyKind::RequiredBase, base_snap)],
                            files: files.clone(),
                        });
                    }
                }
                _ => {
                    let mut deps = Vec::new();
                    if !bases.is_empty() {
                        let target = (0..planned.len())
                            .filter(|&s| {
                                let t = &metas[planned[s].meta];
                                t.kind != SnapshotType::Dlc
                                    && planned[s].program.is_some_and(|(_, offset)| offset == 0)
                                    && t.version >= m.required_version
                            })
                            .min_by_key(|&s| {
                                let t = &metas[planned[s].meta];
                                (t.version, t.kind)
                            });
                        match target {
                            Some(target) => deps.push((DependencyKind::Requires, target)),
                            None => warnings.push(format!(
                                "DLC {what} needs application version {}, which no input holds; it is packed without that dependency",
                                m.required_version
                            )),
                        }
                    }
                    files.sort();
                    planned.push(Planned {
                        meta: i,
                        program: None,
                        build_id: [0; 32],
                        control: None,
                        deps,
                        files,
                    });
                }
            }
        }
        apps.insert(app, planned);
    }
    Ok(apps)
}

/// The display metadata of `control`: the title, publisher and icon of its
/// first populated NACP entry, and every language's title and icon.
fn snapshot_metadata(writer: &mut NxWriter, control: &Control) -> NxarResult<SnapshotMetadata> {
    let mut icons: Vec<(NacpLanguage, MediaRef)> = Vec::with_capacity(control.icons.len());
    for (language, bytes) in &control.icons {
        icons.push((
            *language,
            writer.add_media(MediaKind::Icon, bytes.to_vec())?,
        ));
    }
    let icon = |language: NacpLanguage| {
        icons
            .iter()
            .find(|(l, _)| *l == language)
            .map(|(_, icon)| *icon)
    };
    let mut metadata = SnapshotMetadata::default();
    for language in NacpLanguage::ALL {
        let title = control
            .titles
            .iter()
            .find(|t| t.0 == language)
            .and_then(|t| t.1.clone());
        if title.is_some() || icon(language).is_some() {
            metadata
                .localized
                .push((language.tag().to_string(), title, icon(language)));
        }
    }
    if let Some((language, title, publisher)) = control.titles.first() {
        metadata.title = title.clone();
        metadata.publisher = publisher.clone();
        metadata.icon = icon(*language);
    }
    metadata.nacp = Some(writer.add_media(MediaKind::Nacp, control.nacp.to_vec())?);
    Ok(metadata)
}

/// Splits the bytes between stored files into literal and fill segments,
/// keeping the literal bytes.
#[derive(Default)]
struct RecipeBuilder {
    segments: Vec<Segment>,
    literals: Vec<u8>,
    run_byte: u8,
    run: u64,
}

impl RecipeBuilder {
    fn literal(&mut self, bytes: &[u8]) -> NxResult<()> {
        self.reserve(bytes.len() as u64)?;
        self.literals.extend_from_slice(bytes);
        Ok(())
    }

    fn reserve(&mut self, n: u64) -> NxResult<()> {
        if self.literals.len() as u64 + n > MAX_LITERALS as u64 {
            return Err(NxarError::Limit(
                "more than 64 MiB of the container lies outside stored files".into(),
            )
            .into());
        }
        match self.segments.last_mut() {
            Some(Segment::Literal(len)) => *len += n,
            _ => self.segments.push(Segment::Literal(n)),
        }
        Ok(())
    }

    /// Ends the current run: a fill when long enough, literal otherwise.
    fn end_run(&mut self) -> NxResult<()> {
        let run = std::mem::take(&mut self.run);
        if run >= MIN_FILL {
            self.segments.push(Segment::Fill(self.run_byte, run));
        } else if run > 0 {
            self.reserve(run)?;
            let len = self.literals.len() + run as usize;
            self.literals.resize(len, self.run_byte);
        }
        Ok(())
    }

    fn gap(&mut self, bytes: &[u8]) -> NxResult<()> {
        let mut at = 0;
        while at < bytes.len() {
            if self.run > 0 {
                let same = bytes[at..]
                    .iter()
                    .position(|&b| b != self.run_byte)
                    .unwrap_or(bytes.len() - at);
                self.run += same as u64;
                at += same;
                if at == bytes.len() {
                    break;
                }
                self.end_run()?;
            }
            self.run_byte = bytes[at];
            self.run = 1;
            at += 1;
        }
        Ok(())
    }
}

/// A stored file: its record, size and SHA-256.
type Stored = (NxFileRef, u64, [u8; 32]);

/// Stores what snapshots need while recording the recipe of one input.
struct PackSink<'a> {
    writer: &'a mut NxWriter,
    cancel: &'a CancelToken,
    /// Every name a snapshot holds and the record stored for it.
    stored: &'a mut HashMap<String, Option<Stored>>,
    /// A gamecard's update partition.
    resource: Option<Stored>,
    /// SHA-256 of the whole container.
    whole: Sha256,
    recipe: RecipeBuilder,
}

impl DecryptSink for PackSink<'_> {
    fn bytes(&mut self, bytes: &[u8]) -> NxResult<()> {
        self.whole.update(bytes);
        self.recipe.gap(bytes)
    }

    fn file(&mut self, name: &str, size: u64, src: &mut dyn Read) -> NxResult<()> {
        self.recipe.end_run()?;
        let mut src = Hashing {
            inner: src,
            hasher: &mut self.whole,
        };
        let slot = self.stored.get_mut(name);
        if name != UPDATE_PARTITION && slot.is_none() {
            // Nothing keeps it, such as an NCA no content meta lists.
            let mut buf = vec![0u8; CHUNK.min(size as usize)];
            let mut left = size;
            while left > 0 {
                if self.cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                let n = (buf.len() as u64).min(left) as usize;
                src.read_exact(&mut buf[..n])?;
                self.recipe.literal(&buf[..n])?;
                left -= n as u64;
            }
            return Ok(());
        }
        let (f, digest) = self.writer.add_file(&mut src, size, self.cancel)?;
        let record = Some((f, size, digest.sha256));
        match slot {
            None => self.resource = record,
            Some(Some((_, _, sha256))) if *sha256 != digest.sha256 => {
                return Err(input_err(format!("two copies of {name} differ")).into());
            }
            Some(Some(_)) => {}
            Some(empty) => *empty = record,
        }
        self.recipe
            .segments
            .push(Segment::File(size, digest.sha256));
        Ok(())
    }
}

/// Hashes what passes through into the whole-container digest.
struct Hashing<'a> {
    inner: &'a mut dyn Read,
    hasher: &'a mut Sha256,
}

impl Read for Hashing<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::nx::compress::{NxCompressOptions, compress_container};
    use crate::nintendo::nx::container::list_container;
    use crate::nintendo::nx::decompress::decompress_container;
    use crate::nintendo::nx::decrypt::decrypt_container;
    use crate::nintendo::nx::test_fixtures::titles::*;
    use crate::nintendo::nx::test_fixtures::{
        build_nca, build_test_nsp, build_test_xci_partitions, noise, pfs0_section, romfs_image,
        romfs_section, synthetic_keyset,
    };
    use crate::util::NoProgress;
    use std::fs;
    use tempfile::TempDir;

    fn write(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn pack_warned(inputs: &[PathBuf]) -> NxResult<(NxReader, Vec<String>)> {
        let mut warnings = Vec::new();
        let plan = plan_native(inputs, &synthetic_keyset(), &mut warnings)?;
        let mut writer = NxWriter::create(tempfile::tempfile().unwrap(), 3)?;
        write_native(&mut writer, &plan, &NoProgress, &CancelToken::new())?;
        Ok((NxReader::open(writer.finish()?)?, warnings))
    }

    fn pack(inputs: &[PathBuf]) -> NxResult<NxReader> {
        Ok(pack_warned(inputs)?.0)
    }

    /// An archive saved in `dir` as `archive` whose recipes rebuild to
    /// `names`.
    fn recipe_archive(dir: &Path, archive: &str, names: &[&str]) -> (NxReader, PathBuf) {
        let path = dir.join(archive);
        let file = fs::File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let mut writer = NxWriter::create(file, 3).unwrap();
        writer
            .set_app(AppSpec {
                platform: Platform::Switch1,
                id: APP,
            })
            .unwrap();
        writer
            .add_snapshot(SnapshotSpec {
                app: APP,
                program: Some((APP, ProgramKind::Primary)),
                kind: SnapshotType::Base,
                version: 0,
                content_id: [1; 16],
                addon_id: None,
                build_id: [0; 32],
                display_version: None,
                npdm: None,
                required_firmware: None,
                metadata: None,
                deps: Vec::new(),
                entries: Vec::new(),
            })
            .unwrap();
        let recipes = names
            .iter()
            .map(|name| encode_recipe(name, 1, &[0; 32], &[Segment::Literal(1)], b"x").unwrap())
            .collect();
        writer
            .add_extension(EXT_RECIPES, ExtOwner::App(APP), encode_recipes(recipes))
            .unwrap();
        writer.finish().unwrap();
        (
            NxReader::open(fs::File::open(&path).unwrap()).unwrap(),
            path,
        )
    }

    fn rebuild_into(reader: &NxReader, out: &Path) -> Vec<PathBuf> {
        // The archive is an unnamed temp file, which no target can be.
        let targets = rebuild_targets(reader, Path::new("/"), out).unwrap();
        rebuild(reader, &targets, false, &NoProgress, &CancelToken::new()).unwrap();
        targets.into_iter().map(|(_, path)| path).collect()
    }

    /// Rebuilds `reader` and checks every output against what `nx decrypt`
    /// makes of the matching input in `expected`.
    fn assert_rebuilds(reader: &NxReader, dir: &TempDir, expected: &[PathBuf]) {
        let out = dir.path().join("rebuilt");
        let rebuilt = rebuild_into(reader, &out);
        assert_eq!(rebuilt.len(), expected.len());
        for input in expected {
            let ext = if detect_container(input).unwrap().is_xci() {
                "dxci"
            } else {
                "dnsp"
            };
            let decrypted = dir.path().join("decrypted").with_extension(ext);
            decrypt_container(input, &decrypted, &synthetic_keyset(), &NoProgress, None).unwrap();
            let name = input.with_extension(ext);
            let got = fs::read(out.join(name.file_name().unwrap())).unwrap();
            assert!(got == fs::read(&decrypted).unwrap(), "{}", name.display());
        }
    }

    fn names(reader: &NxReader, snap: usize) -> Vec<String> {
        reader.tree(snap).into_iter().map(|(n, _)| n.path).collect()
    }

    fn sorted(files: &[Files]) -> Vec<String> {
        let mut names: Vec<String> = files.concat().into_iter().map(|(n, _)| n).collect();
        names.sort();
        names
    }

    fn reseal(mut recipe: Vec<u8>) -> Vec<u8> {
        let end = recipe.len() - CHECKSUM_SIZE;
        let checksum = Sha256::digest(&recipe[..end]);
        recipe[end..].copy_from_slice(&checksum);
        recipe
    }

    #[test]
    fn recipe_round_trips_and_rejects_corruption() {
        let segments = [
            Segment::Literal(5),
            Segment::Fill(0xFF, 70_000),
            Segment::File(10, [7; 32]),
            Segment::Literal(3),
        ];
        let bytes = encode_recipe("game.dnsp", 70_018, &[9; 32], &segments, b"abcdefgh").unwrap();
        let recipe = decode_recipe(&bytes).unwrap();
        assert_eq!(
            (recipe.name.as_str(), recipe.size, recipe.sha256),
            ("game.dnsp", 70_018, [9; 32])
        );
        assert_eq!(recipe.segments, segments);
        assert_eq!(recipe.checksum, rd_array(&bytes, bytes.len() - 32));

        let other = encode_recipe("b.dnsp", 5, &[1; 32], &[Segment::Literal(5)], b"12345").unwrap();
        let payload = encode_recipes(vec![bytes.clone(), other.clone(), bytes.clone()]);
        let decoded = decode_recipes(&payload).unwrap();
        assert_eq!(decoded.len(), 2);
        assert!(decoded[0].checksum < decoded[1].checksum);

        let mut flipped = bytes.clone();
        flipped[RECIPE_HEADER] ^= 1;
        assert!(matches!(
            decode_recipe(&flipped),
            Err(NxarError::Integrity(_))
        ));
        assert!(decode_recipe(&bytes[..RECIPE_HEADER]).is_err());
        let row = RECIPE_HEADER + "game.dnsp".len();
        let corrupt = |at: usize, value: u8| {
            let mut bad = bytes.clone();
            bad[at] = value;
            decode_recipe(&reseal(bad))
        };
        assert!(corrupt(row, 3).is_err(), "unknown segment kind");
        assert!(corrupt(row + 1, 1).is_err(), "literal with a fill byte");
        assert!(corrupt(row + 2, 1).is_err(), "nonzero reserved bytes");
        assert!(
            corrupt(row + 8, 0).is_err(),
            "segments no longer cover the size"
        );
        assert!(corrupt(56, 9).is_err(), "literal total mismatch");
        assert!(corrupt(12, 0).is_err(), "zero segments");
        assert!(corrupt(10, 1).is_err(), "reserved header bytes");

        let mut unsorted = payload[..RECIPES_HEADER].to_vec();
        let first =
            RECIPES_HEADER + 8 + (rd64(&payload, RECIPES_HEADER) as usize).next_multiple_of(8);
        unsorted.extend_from_slice(&payload[first..]);
        unsorted.extend_from_slice(&payload[RECIPES_HEADER..first]);
        assert!(decode_recipes(&unsorted).is_err());
        let mut trailing = payload.clone();
        trailing.extend_from_slice(&[0; 8]);
        assert!(decode_recipes(&trailing).is_err());
    }

    #[test]
    fn nsp_packs_into_one_native_snapshot_and_rebuilds_exactly() {
        let dir = TempDir::new().unwrap();
        let stray = build_nca(CONTENT_TYPE_DATA, APP, [0; 16], &[pfs0_section(&exefs(9))]);
        let mut members = base_title();
        members.push(("ffffffffffffffffffffffffffffffff.nca".into(), stray));
        members.push(("cert".into(), noise(0x700, 3)));
        let nsp = write(&dir, "game.nsp", &build_test_nsp(&members));
        let reader = pack(std::slice::from_ref(&nsp)).unwrap();

        let [s] = reader.snapshots() else {
            panic!("one snapshot expected")
        };
        assert!(is_native(s));
        assert_eq!(
            (s.kind, s.program),
            (SnapshotType::Base, Some((APP, ProgramKind::Primary)))
        );
        let meta_id = members[0].0[..32].to_string();
        assert_eq!(s.content_id.map(hex::encode), Some(meta_id));
        assert_eq!(s.build_id, Some(rd_array(&nso(1), 0x40)));
        assert_eq!(s.display_version.as_deref(), Some("1.0.0"));
        assert_eq!(s.required_firmware, Some(FIRMWARE));
        assert_eq!(names(&reader, 0), sorted(&[base_title()]));
        let [app] = reader.apps() else {
            panic!("one application expected")
        };
        assert_eq!(
            (app.platform, app.title.as_deref(), app.publisher.as_deref()),
            (Platform::Switch1, Some("Game"), Some("Pub"))
        );
        assert!(app.icon.is_some() && app.nacp.is_some());
        let languages: Vec<_> = app.localized.iter().map(|l| l.0.as_str()).collect();
        assert_eq!(languages, ["en-us", "ja"]);
        assert_rebuilds(&reader, &dir, &[nsp]);
    }

    #[test]
    fn xci_with_logo_normal_and_update_partitions_rebuilds_exactly() {
        let dir = TempDir::new().unwrap();
        let game = base_title();
        let firmware = vec![(
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee.nca".to_string(),
            build_nca(
                CONTENT_TYPE_DATA,
                0x0100_0000_0000_0809,
                [0; 16],
                &[pfs0_section(&exefs(5))],
            ),
        )];
        let logo = vec![(
            "dddddddddddddddddddddddddddddddd.nca".to_string(),
            build_nca(CONTENT_TYPE_DATA, APP, [0; 16], &[pfs0_section(&exefs(6))]),
        )];
        // Early gamecards copy the CNMT and Control NCA into `normal`.
        let normal = vec![game[0].clone(), game[2].clone()];
        let xci = build_test_xci_partitions(&[
            ("update", &firmware),
            ("logo", &logo),
            ("normal", &normal),
            ("secure", &game),
        ]);
        let xci = write(&dir, "game.xci", &xci);
        let reader = pack(std::slice::from_ref(&xci)).unwrap();

        assert_eq!(reader.snapshots().len(), 1);
        assert_eq!(names(&reader, 0), sorted(&[base_title()]));
        let [resource] = reader.source_resources() else {
            panic!("one source resource expected")
        };
        assert_eq!((resource.app, resource.kind), (APP, 1));
        assert_eq!(resource.files[0].0, UPDATE_PARTITION);
        assert_rebuilds(&reader, &dir, &[xci]);
    }

    #[test]
    fn base_update_and_dlc_pack_as_linked_snapshots() {
        let dir = TempDir::new().unwrap();
        let inputs = [
            write(&dir, "base.nsp", &build_test_nsp(&base_title())),
            write(&dir, "update.nsp", &build_test_nsp(&update_title())),
            write(&dir, "dlc.nsp", &build_test_nsp(&dlc_title())),
        ];
        let reader = pack(&inputs).unwrap();

        let snaps = reader.snapshots();
        let kinds: Vec<_> = snaps.iter().map(|s| (s.kind, s.version)).collect();
        assert_eq!(
            kinds,
            [
                (SnapshotType::Base, 0),
                (SnapshotType::Update, 1 << 16),
                (SnapshotType::Dlc, 0)
            ]
        );
        assert_eq!(names(&reader, 1), sorted(&[base_title(), update_title()]));
        assert_eq!(names(&reader, 2), sorted(&[dlc_title()]));
        assert_eq!(
            snaps[1]
                .deps
                .iter()
                .map(|d| (d.kind, d.target))
                .collect::<Vec<_>>(),
            [(DependencyKind::RequiredBase, snaps[0].identity)]
        );
        assert_eq!(
            snaps[2]
                .deps
                .iter()
                .map(|d| (d.kind, d.target))
                .collect::<Vec<_>>(),
            [(DependencyKind::Requires, snaps[0].identity)]
        );
        assert_eq!(snaps[1].build_id, Some(rd_array(&nso(22), 0x40)));
        assert_eq!(snaps[2].program, None);
        assert_eq!(reader.apps()[0].title.as_deref(), Some("Game Plus"));
        // Every snapshot keeps its own control's metadata.
        let titles: Vec<_> = snaps
            .iter()
            .map(|s| s.metadata.as_ref().and_then(|m| m.title.as_deref()))
            .collect();
        assert_eq!(titles, [Some("Game"), Some("Game Plus"), None]);
        assert_eq!(snaps[0].display_version.as_deref(), Some("1.0.0"));
        assert_rebuilds(&reader, &dir, &inputs);
    }

    #[test]
    fn a_main_that_is_no_nso_leaves_the_build_id_out() {
        let dir = TempDir::new().unwrap();
        let romfs = romfs_section(&romfs_image(&base_romfs(1)).0);
        let exefs = vec![("main".to_string(), noise(0x400, 10))];
        let program = build_nca(
            CONTENT_TYPE_PROGRAM,
            APP,
            [0; 16],
            &[pfs0_section(&exefs), romfs],
        );
        let base = title(
            CNMT_TYPE_APPLICATION,
            APP,
            0,
            0,
            &ext(PATCH, FIRMWARE, 0x10),
            vec![(program, CNMT_CONTENT_TYPE_PROGRAM)],
        );
        let nsp = write(&dir, "game.nsp", &build_test_nsp(&base));

        let (reader, warnings) = pack_warned(std::slice::from_ref(&nsp)).unwrap();

        assert_eq!(reader.snapshots()[0].build_id, None);
        assert!(
            warnings.iter().any(|w| w.contains("not an NSO0 module")),
            "{warnings:?}"
        );
        assert_rebuilds(&reader, &dir, &[nsp]);
    }

    #[test]
    fn compressed_inputs_pack_like_their_decompressed_containers() {
        let dir = TempDir::new().unwrap();
        let game = base_title();
        let sources = [
            write(&dir, "game.nsp", &build_test_nsp(&game)),
            write(
                &dir,
                "game.xci",
                &build_test_xci_partitions(&[("secure", &game)]),
            ),
        ];
        for source in sources {
            let ext = if detect_container(&source).unwrap().is_xci() {
                "xcz"
            } else {
                "nsz"
            };
            let compressed = source.with_extension(ext);
            compress_container(
                &source,
                &compressed,
                NxCompressOptions::default(),
                &synthetic_keyset(),
                &NoProgress,
                None,
            )
            .unwrap();
            let listing = list_container(&compressed).unwrap();
            assert!(listing.entries.iter().any(|e| e.name.ends_with(".ncz")));
            let decompressed = dir.path().join(format!("decompressed-{ext}"));
            decompress_container(
                &compressed,
                &decompressed,
                &synthetic_keyset(),
                &NoProgress,
                None,
            )
            .unwrap();
            let decrypted = dir.path().join(format!("decrypted-{ext}"));
            decrypt_container(
                &decompressed,
                &decrypted,
                &synthetic_keyset(),
                &NoProgress,
                None,
            )
            .unwrap();

            let reader = pack(std::slice::from_ref(&compressed)).unwrap();
            let rebuilt = dir.path().join(format!("rebuilt-{ext}"));
            let outputs = rebuild_into(&reader, &rebuilt);
            let name = if ext == "xcz" {
                "game.dxci"
            } else {
                "game.dnsp"
            };
            assert_eq!(outputs, [rebuilt.join(name)]);
            assert!(
                fs::read(&outputs[0]).unwrap() == fs::read(&decrypted).unwrap(),
                "{ext}"
            );
        }
    }

    #[test]
    fn refuses_switch2_content_and_updates_without_a_base() {
        let dir = TempDir::new().unwrap();
        let switch2 = title(
            CNMT_TYPE_APPLICATION,
            APP,
            0,
            1,
            &ext(PATCH, 0, 0x10),
            vec![(program(1), CNMT_CONTENT_TYPE_PROGRAM)],
        );
        let switch2 = write(&dir, "s2.nsp", &build_test_nsp(&switch2));
        let err = pack(&[switch2]).err().unwrap();
        assert!(err.to_string().contains("Switch 2"), "{err}");

        let update = write(&dir, "update.nsp", &build_test_nsp(&update_title()));
        let err = pack(&[update]).err().unwrap();
        assert!(err.to_string().contains("no base"), "{err}");
    }

    #[test]
    fn rebuild_writes_only_containers_and_never_the_archive() {
        let dir = TempDir::new().unwrap();
        let out = dir.path();
        for (archive, names, why) in [
            ("a.nx", &[".zshenv"][..], "not a container"),
            ("b.nx", &["game.dnsp.sh"][..], "not a container"),
            ("c.nx", &[".dnsp"][..], "no name"),
            ("d.nx", &["A.dnsp", "a.DNSP"][..], "one name ignoring case"),
            ("Game.DXCI", &["game.dxci"][..], "the archive itself"),
        ] {
            let (reader, path) = recipe_archive(out, archive, names);
            assert!(rebuild_targets(&reader, &path, out).is_err(), "{why}");
        }
        let (reader, path) = recipe_archive(out, "e.nx", &["Game.DNSP", "game.dxci"]);
        let targets = rebuild_targets(&reader, &path, out).unwrap();
        assert_eq!(targets.len(), 2);
    }

    #[test]
    fn a_recipe_storing_no_meta_nca_maps_to_no_title() {
        let dir = TempDir::new().unwrap();
        let (reader, path) = recipe_archive(dir.path(), "a.nx", &["game.dnsp"]);
        let targets = rebuild_targets(&reader, &path, dir.path()).unwrap();
        let metas = snapshot_metas(&reader);
        assert!(
            recipe_title(&reader, &metas, &targets[0].0)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn inputs_rebuilding_to_one_name_are_refused() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("a")).unwrap();
        fs::create_dir(dir.path().join("b")).unwrap();
        let base = write(&dir, "a/game.nsp", &build_test_nsp(&base_title()));
        let update = write(&dir, "b/GAME.nsp", &build_test_nsp(&update_title()));

        let err = pack(&[base, update]).err().unwrap();

        assert!(matches!(err, NxError::UnsupportedPackInput(_)), "{err}");
        assert!(err.to_string().contains("GAME.dnsp"), "{err}");
    }

    #[test]
    fn a_dlc_needing_a_newer_application_packs_without_the_dependency() {
        let dir = TempDir::new().unwrap();
        let data = build_nca(
            CONTENT_TYPE_DATA,
            DLC,
            [0; 16],
            &[romfs_section(&romfs_image(&dlc_romfs()).0)],
        );
        let dlc = title(
            CNMT_TYPE_ADD_ON_CONTENT,
            DLC,
            0,
            0,
            &ext(APP, 5 * V1, 0x10),
            vec![(data, CNMT_CONTENT_TYPE_DATA)],
        );
        let inputs = [
            write(&dir, "base.nsp", &build_test_nsp(&base_title())),
            write(&dir, "dlc.nsp", &build_test_nsp(&dlc)),
        ];

        let (reader, warnings) = pack_warned(&inputs).unwrap();

        let snaps = reader.snapshots();
        assert_eq!(snaps[1].kind, SnapshotType::Dlc);
        assert!(snaps[1].deps.is_empty());
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("needs application version 327680")),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_cnmt_listing_one_nca_twice_is_refused() {
        let dir = TempDir::new().unwrap();
        let control = control(APP, "Game", "1.0.0");
        let mut members = title(
            CNMT_TYPE_APPLICATION,
            APP,
            0,
            0,
            &ext(PATCH, FIRMWARE, 0x10),
            vec![
                (program(1), CNMT_CONTENT_TYPE_PROGRAM),
                (control.clone(), CNMT_CONTENT_TYPE_CONTROL),
                (control, CNMT_CONTENT_TYPE_CONTROL),
            ],
        );
        members.dedup_by(|a, b| a.0 == b.0);
        let nsp = write(&dir, "game.nsp", &build_test_nsp(&members));

        let err = pack(&[nsp]).err().unwrap();

        assert!(err.to_string().contains("twice"), "{err}");
    }

    #[test]
    fn a_cnmt_with_two_programs_at_one_id_offset_is_refused() {
        let dir = TempDir::new().unwrap();
        let members = title(
            CNMT_TYPE_APPLICATION,
            APP,
            0,
            0,
            &ext(PATCH, FIRMWARE, 0x10),
            vec![
                (program(1), CNMT_CONTENT_TYPE_PROGRAM),
                (program(2), CNMT_CONTENT_TYPE_PROGRAM),
                (control(APP, "Game", "1.0.0"), CNMT_CONTENT_TYPE_CONTROL),
            ],
        );
        let nsp = write(&dir, "game.nsp", &build_test_nsp(&members));

        let err = pack(&[nsp]).err().unwrap();

        assert!(err.to_string().contains("two Program NCAs"), "{err}");
    }

    #[test]
    fn snapshots_naming_one_nca_share_its_view() {
        let dir = TempDir::new().unwrap();
        let reader = pack(&[
            write(&dir, "base.nsp", &build_test_nsp(&base_title())),
            write(&dir, "update.nsp", &build_test_nsp(&update_title())),
        ])
        .unwrap();
        let mut views = HashMap::new();

        let base = snapshot_ncas(&reader, 0, &mut views).unwrap();
        let update = snapshot_ncas(&reader, 1, &mut views).unwrap();

        let (name, view, ..) = &base[0];
        let (_, again, ..) = update.iter().find(|(n, ..)| n == name).unwrap();
        assert!(Arc::ptr_eq(view, again));
    }
}
