//! Transparent archive input. Read-side commands accept a zip, 7z, rar, tar,
//! or tar.gz container holding a supported image and operate on the first
//! member matching the caller's extension set. The member (and, for a cue
//! sheet, the bin tracks it references) is extracted to a temp dir that is
//! removed when the returned [`ResolvedInput`] is dropped. Rar support is
//! read-only and binds the vendored unrar sources, which are free to use but
//! not OSI-permissive.

use crate::util::fs::{has_any_extension, is_os_junk_file};
use crate::util::{
    DEFAULT_SPACE_HEADROOM, available_space, format_bytes, is_safe_dirent_name, space_shortfall,
};
use anyhow::{Result, anyhow, bail};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

/// Extensions the recursive walker treats as archives. Matches the form
/// [`Path::extension`] returns, so `foo.tar.gz` is caught by `gz` and refined
/// to a gzipped tar by [`kind_of`].
pub const ARCHIVE_EXTS: &[&str] = &["zip", "7z", "tar", "tgz", "gz", "rar"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArchiveKind {
    Zip,
    SevenZ,
    Tar,
    TarGz,
    Rar,
}

/// A single non-junk file inside an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveMember {
    /// Member path as stored in the archive (forward-slash separated).
    pub name: String,
    /// Uncompressed size in bytes.
    pub size: u64,
}

/// Listing and selected member retained from an archive probe until staging.
#[derive(Debug, Clone)]
pub struct ArchiveSelection {
    members: Vec<ArchiveMember>,
    member_index: usize,
    /// How many members matched the probe's extensions.
    candidates: usize,
}

impl ArchiveSelection {
    /// The [`ResolvedInput::output_basis`] an archive would resolve to for
    /// this selection, read from the member listing without extracting.
    pub fn output_basis(&self, archive: &Path) -> Result<PathBuf> {
        basis_for(archive, &self.members[self.member_index])
    }

    /// The picked member's in-archive name, for callers that must re-check
    /// it: a collection walk keeps an archive only when its picked member
    /// carries one of the plain extensions.
    pub fn member_name(&self) -> &str {
        &self.members[self.member_index].name
    }

    /// How many members matched the probe's extensions.
    pub fn candidates(&self) -> usize {
        self.candidates
    }

    /// Logs the several-members warning for an archive a walk kept: the walk
    /// probes quietly, and the child reuses this selection instead of
    /// probing again, so nothing else would report it.
    fn warn_if_ambiguous(&self, archive: &Path) {
        if self.candidates > 1 {
            log::warn!(
                "{} contains {} matching members; using {}",
                archive.display(),
                self.candidates,
                self.member_name()
            );
        }
    }
}

/// True when `path` carries an extension the archive layer recognizes. A bare
/// `.gz` (a single gzipped file with no tar container) matches here but is
/// reported unsupported once opened.
pub fn is_archive_path(path: &Path) -> bool {
    has_any_extension(path, ARCHIVE_EXTS)
}

pub(crate) fn kind_of(path: &Path) -> Option<ArchiveKind> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        return Some(ArchiveKind::TarGz);
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "zip" => Some(ArchiveKind::Zip),
        "7z" => Some(ArchiveKind::SevenZ),
        "tar" => Some(ArchiveKind::Tar),
        "rar" => Some(ArchiveKind::Rar),
        _ => None,
    }
}

fn basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

/// Archive suffixes [`strip_archive_ext`] removes, `.tar.gz` first so the
/// pair counts as one extension. A bare `.gz` is no container and stays.
const STRIPPED_ARCHIVE_SUFFIXES: &[&str] = &[".tar.gz", ".tgz", ".zip", ".7z", ".tar", ".rar"];

/// The file name without one archive extension, matched case-insensitively
/// while keeping the original case of the rest, so `Game.ISO.zip` becomes
/// `Game.ISO`.
pub(crate) fn strip_archive_ext(name: &OsStr) -> String {
    let name = name.to_string_lossy();
    let raw = name.as_bytes();
    for suffix in STRIPPED_ARCHIVE_SUFFIXES {
        // Compare bytes: slicing the string could land inside a multi-byte
        // character. A match is ASCII, so the cut is a character boundary.
        if raw.len() >= suffix.len()
            && raw[raw.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
        {
            return name[..name.len() - suffix.len()].to_string();
        }
    }
    name.into_owned()
}

/// Basename of a member path, rejecting names that would escape the extraction
/// directory: empty, `.`, `..`, NULs, and on Windows drive-relative or
/// alternate data stream names.
fn safe_basename(name: &str) -> Result<String> {
    let base = basename(name);
    if !is_safe_dirent_name(base) {
        bail!("unsafe archive member name: {name}");
    }
    Ok(base.to_string())
}

/// Case-insensitive extension match against a member name, mirroring
/// [`has_any_extension`] but operating on an in-archive path string.
fn name_has_ext(name: &str, exts: &[&str]) -> bool {
    match basename(name).rsplit_once('.') {
        Some((_, e)) => exts.iter().any(|want| e.eq_ignore_ascii_case(want)),
        None => false,
    }
}

fn is_kept(name: &str, is_dir: bool) -> bool {
    let base = basename(name);
    // Nested archives are hidden the same way the recursive walker hides them.
    !is_dir && !base.is_empty() && !is_os_junk_file(base) && !name_has_ext(name, ARCHIVE_EXTS)
}

fn keep_member(name: &str, size: u64, is_dir: bool) -> Option<ArchiveMember> {
    if !is_kept(name, is_dir) {
        return None;
    }
    Some(ArchiveMember {
        name: name.to_string(),
        size,
    })
}

/// Members a listing may keep before the archive is refused: a listing
/// feeds picks and walks, and keeping millions of junk entries costs more
/// than any conversion it could enable.
const MAX_LISTED_MEMBERS: usize = 100_000;
/// Total member-name bytes a listing may keep.
const MAX_LISTED_NAME_BYTES: usize = 64 << 20;

/// Appends a listed member, refusing the listing once it holds more members
/// or name bytes than the caps.
fn push_member(
    out: &mut Vec<ArchiveMember>,
    name_bytes: &mut usize,
    member: ArchiveMember,
    path: &Path,
) -> anyhow::Result<()> {
    if out.len() == MAX_LISTED_MEMBERS {
        bail!(
            "{} holds more than {MAX_LISTED_MEMBERS} members",
            path.display()
        );
    }
    let total = name_bytes.saturating_add(member.name.len());
    if total > MAX_LISTED_NAME_BYTES {
        bail!(
            "{} member names add up to more than {MAX_LISTED_NAME_BYTES} bytes",
            path.display()
        );
    }
    *name_bytes = total;
    out.push(member);
    Ok(())
}

/// List the convertible members of an archive in archive order: regular files
/// only, with OS junk and nested archives filtered out. Bare gzip returns a
/// clear unsupported error.
///
/// # Errors
/// Errors on unsupported or corrupt archives, 7z header guard refusals,
/// I/O failures, or listings exceeding the member-count or name-byte caps.
pub fn list_members(path: &Path) -> Result<Vec<ArchiveMember>> {
    list_members_with(path, &crate::util::CancelToken::new())
}

/// [`list_members`] that stops a long tar listing when `cancel` fires: a
/// `.tar.gz` listing is a full decompression pass.
///
/// # Errors
/// Same as [`list_members`], plus [`crate::util::Cancelled`] when a tar
/// listing is cancelled.
pub(crate) fn list_members_with(
    path: &Path,
    cancel: &crate::util::CancelToken,
) -> Result<Vec<ArchiveMember>> {
    let kind = kind_of(path).ok_or_else(|| {
        anyhow!(
            "gzip archives without a tar container are not supported, extract the file first: {}",
            path.display()
        )
    })?;
    Ok(match kind {
        ArchiveKind::Zip => list_zip(path)?,
        ArchiveKind::SevenZ => list_7z(path)?,
        ArchiveKind::Tar => list_tar(path, false, cancel)?,
        ArchiveKind::TarGz => list_tar(path, true, cancel)?,
        ArchiveKind::Rar => list_rar(path)?,
    })
}

fn list_zip(path: &Path) -> Result<Vec<ArchiveMember>> {
    let mut zip = zip::ZipArchive::new(File::open(path)?)?;
    let mut out = Vec::new();
    let mut name_bytes = 0;
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        let name = entry.name()?;
        // enclosed_name is None for absolute or parent-traversing paths.
        if entry.enclosed_name().is_none() {
            continue;
        }
        if let Some(m) = keep_member(&name, entry.size(), entry.is_dir()) {
            push_member(&mut out, &mut name_bytes, m, path)?;
        }
    }
    Ok(out)
}

/// Index of the zip entry whose decoded name is `member_name`.
fn zip_member_index<R>(zip: &mut zip::ZipArchive<R>, member_name: &str) -> Result<usize>
where
    R: std::io::Read + std::io::Seek,
{
    for index in 0..zip.len() {
        if zip.name_for_index(index).transpose()?.as_deref() == Some(member_name) {
            return Ok(index);
        }
    }
    bail!("member {member_name} not found")
}

/// The zip central directory's CRC32 and uncompressed size for `member_name`,
/// read without decompressing the member. Backs dat verify/scan's `--quick`
/// mode, which trusts a zip's own checksum for an eligible cartridge image
/// instead of extracting and hashing it.
pub(crate) fn zip_member_crc32(path: &Path, member_name: &str) -> Result<(u32, u64)> {
    let mut zip = zip::ZipArchive::new(File::open(path)?)?;
    let index = zip_member_index(&mut zip, member_name)?;
    let entry = zip.by_index(index)?;
    Ok((entry.crc32(), entry.size()))
}

/// Read up to `len` leading bytes of a zip member without extracting the whole
/// thing, so the `--quick` path can magic-sniff a member's head cheaply. A
/// member shorter than `len` yields a shorter buffer.
pub(crate) fn zip_member_head(path: &Path, member_name: &str, len: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(File::open(path)?)?;
    let index = zip_member_index(&mut zip, member_name)?;
    let entry = zip.by_index(index)?;
    let mut buf = Vec::with_capacity(len);
    entry.take(len as u64).read_to_end(&mut buf)?;
    Ok(buf)
}

/// Lists an archive once, picks the member a probe would, and reads up to
/// `len` leading bytes of it without extracting the whole member. The head is
/// `None` for a RAR, whose reader has no partial extraction, so those
/// callers keep gating after staging. `None` overall for a plain file. The
/// selection carries over to staging so the archive is not listed again.
///
/// # Errors
/// Errors when listing the archive, picking its member, or reading it fails.
pub(crate) fn probe_with_head(
    path: &Path,
    exts: &[&str],
    len: usize,
    cancel: &crate::util::CancelToken,
) -> Result<Option<(ArchiveSelection, Option<Vec<u8>>)>> {
    use std::io::Read;
    if !is_archive_path(path) {
        return Ok(None);
    }
    let kind = kind_of(path).ok_or_else(|| {
        anyhow!(
            "gzip archives without a tar container are not supported: {}",
            path.display()
        )
    })?;
    let selection = probe_selection(path, exts, false, cancel)?;
    if kind == ArchiveKind::Rar {
        return Ok(Some((selection, None)));
    }
    let name = selection.member_name().to_string();
    let head = read_member(path, kind, &name, selection.member_index, cancel, |rd| {
        let mut buf = Vec::with_capacity(len);
        rd.take(len as u64).read_to_end(&mut buf)?;
        Ok(buf)
    })
    .map_err(|err| cancelled_or(err, cancel))?;
    Ok(Some((selection, Some(head))))
}

/// Streams one member of a zip, 7z, or tar archive into `read`. Tar uses
/// `member_index`, the member's position among the listing's entries in
/// archive order, and checks the lossy decoded name; distinct raw names can
/// share that name. 7z does the same over its listing. Zip resolves by
/// exact decoded name. Reading stops with [`crate::util::Cancelled`] once
/// `cancel` fires.
pub(crate) fn read_member<T>(
    path: &Path,
    kind: ArchiveKind,
    member_name: &str,
    member_index: usize,
    cancel: &crate::util::CancelToken,
    read: impl FnOnce(&mut dyn std::io::Read) -> std::io::Result<T>,
) -> Result<T> {
    match kind {
        ArchiveKind::Zip => {
            let mut zip = zip::ZipArchive::new(CancelRead::new(File::open(path)?, cancel))?;
            let index = zip_member_index(&mut zip, member_name)?;
            let mut entry = zip.by_index(index)?;
            Ok(read(&mut entry)?)
        }
        ArchiveKind::SevenZ => {
            let (archive, file) = crate::util::sevenz_guard::open(path)?;
            let mut file = CancelRead::new(file, cancel);
            // list_7z keeps members in `archive.files` order, so the
            // listing index maps back through the same filter. Names can
            // repeat in a 7z, so the exact entry is matched by address.
            let index = archive
                .files
                .iter()
                .enumerate()
                .filter(|(_, entry)| is_kept(entry.name(), entry.is_directory()))
                .nth(member_index)
                .map(|(index, _)| index)
                .ok_or_else(|| anyhow!("member {member_name} not found in {}", path.display()))?;
            let target = &archive.files[index];
            if target.name() != member_name {
                bail!(
                    "archive member at index {member_index} changed: expected {member_name}, found {}",
                    target.name()
                );
            }
            let mut read = Some(read);
            let mut result: Option<std::io::Result<T>> = None;
            match archive.stream_map.file_block_index[index] {
                // An empty-stream member carries no data to decode.
                None => {
                    let mut empty: &[u8] = &[];
                    if let Some(read) = read.take() {
                        result = Some(read(&mut empty));
                    }
                }
                Some(block) => {
                    crate::util::sevenz_guard::check_block(&archive, block, path)?;
                    // One thread: the multithreaded LZMA2 reader allocates
                    // one dictionary per worker and buffers whole work
                    // units. Decoding only the target's block leaves the
                    // members after it in other blocks untouched.
                    let password = sevenz_rust2::Password::empty();
                    let decoder =
                        sevenz_rust2::BlockDecoder::new(1, block, &archive, &password, &mut file);
                    // A block that does not list the member (empty entries
                    // interleaved among the data ones) would decode to the
                    // end and report it missing.
                    if !decoder
                        .entries()
                        .iter()
                        .any(|entry| std::ptr::eq(entry, target))
                    {
                        bail!(
                            "{} stores {member_name} in a block layout that is not supported",
                            path.display()
                        );
                    }
                    decoder
                        .for_each_entries(&mut |entry, rd| {
                            if std::ptr::eq(entry, target)
                                && let Some(read) = read.take()
                            {
                                result = Some(read(rd));
                                return Ok(false);
                            }
                            // A solid block hands every entry a reader over
                            // the same decoded stream, so a member that is
                            // not drained leaves the stream mid-entry and
                            // the next member reads the wrong bytes.
                            std::io::copy(&mut CancelRead::new(rd, cancel), &mut std::io::sink())?;
                            Ok(true)
                        })
                        .map_err(|err| anyhow!("decoding {}: {err}", path.display()))?;
                }
            }
            result
                .ok_or_else(|| anyhow!("member {member_name} not found in {}", path.display()))?
                .map_err(Into::into)
        }
        ArchiveKind::Tar | ArchiveKind::TarGz => {
            let mut archive = open_tar(path, kind == ArchiveKind::TarGz, cancel)?;
            // Count members exactly as list_tar does, so member_index
            // addresses the sequence the selection was built from.
            let mut kept = 0;
            for entry in archive.entries()? {
                let mut entry = entry?;
                let is_file = entry.header().entry_type().is_file();
                let name = entry.path()?.to_string_lossy().replace('\\', "/");
                if is_kept(&name, !is_file) {
                    if kept == member_index {
                        if name != member_name {
                            bail!(
                                "archive member at index {member_index} changed: expected {member_name}, found {name}"
                            );
                        }
                        return Ok(read(&mut entry)?);
                    }
                    kept += 1;
                }
            }
            bail!("member {member_name} not found in {}", path.display())
        }
        ArchiveKind::Rar => bail!("rar members are extracted, not streamed"),
    }
}

fn list_7z(path: &Path) -> Result<Vec<ArchiveMember>> {
    let (archive, _) = crate::util::sevenz_guard::open(path)?;
    let mut out = Vec::new();
    let mut name_bytes = 0;
    for entry in &archive.files {
        if let Some(m) = keep_member(entry.name(), entry.size(), entry.is_directory()) {
            push_member(&mut out, &mut name_bytes, m, path)?;
        }
    }
    Ok(out)
}

fn list_rar(path: &Path) -> Result<Vec<ArchiveMember>> {
    let archive = unrar::Archive::new(path).open_for_listing()?;
    let mut out = Vec::new();
    let mut name_bytes = 0;
    for entry in archive {
        let entry = entry?;
        let name = entry.filename.to_string_lossy().replace('\\', "/");
        if let Some(m) = keep_member(&name, entry.unpacked_size, entry.is_directory()) {
            push_member(&mut out, &mut name_bytes, m, path)?;
        }
    }
    Ok(out)
}

pub(crate) fn open_tar(
    path: &Path,
    gz: bool,
    cancel: &crate::util::CancelToken,
) -> Result<tar::Archive<Box<dyn std::io::Read>>> {
    let file = CancelRead::new(File::open(path)?, cancel);
    let reader: Box<dyn std::io::Read> = if gz {
        Box::new(flate2::read::GzDecoder::new(file))
    } else {
        Box::new(file)
    };
    Ok(tar::Archive::new(reader))
}

fn list_tar(
    path: &Path,
    gz: bool,
    cancel: &crate::util::CancelToken,
) -> Result<Vec<ArchiveMember>> {
    let mut archive = open_tar(path, gz, cancel)?;
    let mut out = Vec::new();
    let mut name_bytes = 0;
    for entry in archive.entries()? {
        if cancel.is_cancelled() {
            return Err(crate::util::Cancelled.into());
        }
        let entry = entry?;
        let is_file = entry.header().entry_type().is_file();
        let name = entry.path()?.to_string_lossy().replace('\\', "/");
        if let Some(m) = keep_member(&name, entry.size(), !is_file) {
            push_member(&mut out, &mut name_bytes, m, path)?;
        }
    }
    Ok(out)
}

/// The error for a member that decoded to `written` bytes when its archive
/// declares `declared_size`.
fn declared_size_error(
    path: &Path,
    member_name: &str,
    written: u64,
    declared_size: u64,
) -> anyhow::Error {
    if written > declared_size {
        anyhow!(
            "{} member {member_name} decodes past its declared {declared_size} bytes",
            path.display()
        )
    } else {
        anyhow!(
            "{} member {member_name} decoded only {written} of {declared_size} bytes",
            path.display()
        )
    }
}

/// A reader that fails with [`crate::util::Cancelled`] once `cancel` fires.
/// The error kind is `Other`, never `Interrupted`, which std's copy and
/// read loops retry forever.
pub(crate) struct CancelRead<R> {
    inner: R,
    cancel: crate::util::CancelToken,
}

impl<R> CancelRead<R> {
    pub(crate) fn new(inner: R, cancel: &crate::util::CancelToken) -> Self {
        Self {
            inner,
            cancel: cancel.clone(),
        }
    }
}

impl<R: std::io::Read> std::io::Read for CancelRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::other(crate::util::Cancelled));
        }
        self.inner.read(buf)
    }
}

impl<R: std::io::Seek> std::io::Seek for CancelRead<R> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Copies at most one byte beyond the declared size, and at most `limit`
/// bytes, and flushes before returning, so a buffered write failure cannot
/// pass the size check. A member cut at `limit` is not checked for decoding
/// past its declared size.
fn copy_member(
    rd: &mut dyn std::io::Read,
    out: &Path,
    declared_size: u64,
    limit: u64,
    cancel: &crate::util::CancelToken,
) -> std::io::Result<u64> {
    let mut writer = std::io::BufWriter::with_capacity(1 << 20, File::create(out)?);
    // The source side is cancellable too, but a highly compressible member
    // decodes a lot of output per source read.
    let written = std::io::copy(
        &mut CancelRead::new(
            std::io::Read::take(&mut *rd, declared_size.saturating_add(1).min(limit)),
            cancel,
        ),
        &mut writer,
    )?;
    writer.into_inner().map_err(|err| err.into_error())?;
    Ok(written)
}

/// Stages referenced 7z tracks in one decode pass per block, after the sheet
/// has been read to learn its references, each cut at `limit` bytes.
/// The caller's temporary directory cleans up staged files on error.
fn extract_7z_members(
    path: &Path,
    members: &[ArchiveMember],
    indices: &[usize],
    limit: u64,
    dest_dir: &Path,
    cancel: &crate::util::CancelToken,
) -> Result<()> {
    if indices.is_empty() {
        return Ok(());
    }
    let (archive, file) = crate::util::sevenz_guard::open(path)?;
    let mut file = CancelRead::new(file, cancel);
    let kept: Vec<usize> = archive
        .files
        .iter()
        .enumerate()
        .filter(|(_, entry)| is_kept(entry.name(), entry.is_directory()))
        .map(|(index, _)| index)
        .collect();
    let mut blocks = std::collections::BTreeMap::new();
    for &index in indices {
        let member = &members[index];
        let file_index = *kept
            .get(index)
            .ok_or_else(|| anyhow!("member {} not found in {}", member.name, path.display()))?;
        let target = &archive.files[file_index];
        if target.name() != member.name {
            bail!(
                "archive member at index {index} changed: expected {}, found {}",
                member.name,
                target.name()
            );
        }
        blocks
            .entry(archive.stream_map.file_block_index[file_index])
            .or_insert_with(Vec::new)
            .push((target, member, dest_dir.join(safe_basename(&member.name)?)));
    }
    let password = sevenz_rust2::Password::empty();
    for (block, targets) in blocks {
        let mut remaining = targets.len();
        let mut failure = None;
        let mut stage = |entry: &sevenz_rust2::ArchiveEntry, rd: &mut dyn std::io::Read| {
            if let Some((_, member, out)) = targets
                .iter()
                .find(|(target, _, _)| std::ptr::eq(*target, entry))
            {
                let copied = copy_member(rd, out, member.size, limit, cancel);
                match copied {
                    Ok(written) if written == member.size.min(limit) => {}
                    Ok(written) => {
                        failure = Some(declared_size_error(
                            path,
                            &member.name,
                            written,
                            member.size,
                        ));
                    }
                    Err(err) => failure = Some(err.into()),
                }
                remaining -= 1;
                // The decoder drains the tail of a member cut at the limit
                // before the next member.
                Ok(failure.is_none() && remaining != 0)
            } else {
                // Solid members share the decoded stream: drain every
                // preceding member so the next starts at its own bytes.
                std::io::copy(&mut CancelRead::new(rd, cancel), &mut std::io::sink())?;
                Ok(true)
            }
        };
        let decoded = match block {
            None => {
                for (entry, _, _) in &targets {
                    if !stage(entry, &mut std::io::empty())? {
                        break;
                    }
                }
                Ok(true)
            }
            Some(block) => {
                crate::util::sevenz_guard::check_block(&archive, block, path)?;
                let decoder =
                    sevenz_rust2::BlockDecoder::new(1, block, &archive, &password, &mut file);
                if targets.iter().any(|(target, _, _)| {
                    !decoder
                        .entries()
                        .iter()
                        .any(|entry| std::ptr::eq(entry, *target))
                }) {
                    bail!(
                        "{} stores tracks in an unsupported block layout",
                        path.display()
                    );
                }
                decoder.for_each_entries(&mut stage)
            }
        };
        decoded
            .map_err(|err| anyhow!("decoding {}: {err}", path.display()))
            .and_then(|_| match failure {
                Some(err) => Err(err),
                None if remaining != 0 => bail!("{} is missing referenced tracks", path.display()),
                None => Ok(()),
            })?;
    }
    Ok(())
}

/// Extract one member to `dest_dir`, returning the written path. Streams so a
/// multi-gigabyte member never buffers in memory. See [`read_member`] for how
/// each format finds its member.
fn extract_one(
    path: &Path,
    kind: ArchiveKind,
    member_name: &str,
    member_index: usize,
    dest_dir: &Path,
    declared_size: u64,
    cancel: &crate::util::CancelToken,
) -> Result<PathBuf> {
    match kind {
        ArchiveKind::Zip | ArchiveKind::SevenZ | ArchiveKind::Tar | ArchiveKind::TarGz => {
            let out = dest_dir.join(safe_basename(member_name)?);
            // A member that decodes to other bytes than the size its
            // archive declares must not silently stage the difference:
            // hold the copy to the declared size and refuse a mismatch.
            let copied = read_member(path, kind, member_name, member_index, cancel, |rd| {
                copy_member(rd, &out, declared_size, u64::MAX, cancel)
            });
            match copied {
                Ok(written) if written == declared_size => Ok(out),
                Ok(written) => {
                    let _ = std::fs::remove_file(&out);
                    Err(declared_size_error(
                        path,
                        member_name,
                        written,
                        declared_size,
                    ))
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&out);
                    Err(err)
                }
            }
        }
        ArchiveKind::Rar => {
            let out = dest_dir.join(safe_basename(member_name)?);
            let mut archive = unrar::Archive::new(path).open_for_processing()?;
            // Count members exactly as list_rar does, so member_index
            // addresses the sequence the selection was built from.
            let mut kept = 0;
            // unrar has no per-chunk hook, so a cancel lands between members.
            loop {
                if cancel.is_cancelled() {
                    return Err(crate::util::Cancelled.into());
                }
                let Some(header) = archive.read_header()? else {
                    break;
                };
                let entry = header.entry();
                // Processing mode re-reports a split file's continuation
                // header in every volume part, while list mode hides it;
                // skipping it keeps the kept counter aligned with the list.
                if entry.is_split_before() {
                    archive = header.skip()?;
                    continue;
                }
                let name = entry.filename.to_string_lossy().replace('\\', "/");
                if is_kept(&name, entry.is_directory()) {
                    if kept == member_index {
                        if name != member_name {
                            bail!(
                                "archive member at index {member_index} changed: expected {member_name}, found {name}"
                            );
                        }
                        header.extract_to(&out)?;
                        let staged = std::fs::metadata(&out)?.len();
                        if staged != declared_size {
                            let _ = std::fs::remove_file(&out);
                            return Err(declared_size_error(
                                path,
                                member_name,
                                staged,
                                declared_size,
                            ));
                        }
                        return Ok(out);
                    }
                    kept += 1;
                }
                archive = header.skip()?;
            }
            bail!("member {member_name} not found in {}", path.display())
        }
    }
}

/// A read input resolved to a real file on disk. For a plain file this is a
/// passthrough; for an archive it holds the extracted member and a temp dir
/// that is deleted when this value drops.
#[derive(Debug)]
pub struct ResolvedInput {
    path: PathBuf,
    output_basis: PathBuf,
    staged_bytes: u64,
    sole_member: bool,
    _tmp: Option<tempfile::TempDir>,
}

impl ResolvedInput {
    /// Real file the pipeline should read.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Path to derive default output names from. For an archive this points
    /// next to the archive (parent dir + member basename) so results land
    /// beside the archive rather than in the temp dir.
    pub fn output_basis(&self) -> &Path {
        &self.output_basis
    }
    /// Uncompressed bytes occupying the staging directory, including cue sidecars.
    pub fn staged_bytes(&self) -> u64 {
        self.staged_bytes
    }

    /// The archive lists exactly one convertible member, so every member
    /// pick, whatever extensions it accepts, selects this one.
    pub fn sole_member(&self) -> bool {
        self.sole_member
    }
}

/// An archive holds no member with one of the extensions a caller accepts.
/// Carried in the error chain so a library scan can treat such an archive
/// as unrecognized rather than as a read failure.
#[derive(Debug, thiserror::Error)]
#[error("archive contains no matching image")]
pub struct NoMatchingMember;

/// The temp volume has too little free space to extract a member. Carried
/// in the error chain so a caller holding other extractions can free them
/// and retry.
#[derive(Debug, thiserror::Error)]
#[error("not enough space on the temp volume")]
pub struct TempSpaceShortfall;

/// How many non-directory entries `path` holds, counted from the raw
/// listing with no filtering: an archive holding several entries is never
/// removed wholesale, because every entry this run did not place (a sidecar
/// or a nested archive) would be destroyed with it.
///
/// # Errors
/// Errors on unsupported or corrupt archives, 7z header guard refusals,
/// or I/O failures while reading their raw entry listings.
pub fn entry_count(path: &Path) -> Result<usize> {
    count_entries(path, &crate::util::CancelToken::new(), |_| true)
}

/// [`entry_count`] without OS junk files, which may go with the archive.
/// A tar read stops once `cancel` fires.
///
/// # Errors
/// Same as [`entry_count`], and [`crate::util::Cancelled`] once `cancel`
/// fires during a tar read.
pub(crate) fn entry_count_without_junk(
    path: &Path,
    cancel: &crate::util::CancelToken,
) -> Result<usize> {
    count_entries(path, cancel, |name| !is_os_junk_file(basename(name)))
}

/// [`entry_count`] over the entries whose in-archive name `counts` keeps.
/// An entry whose name cannot be decoded is passed as an empty name.
fn count_entries(
    path: &Path,
    cancel: &crate::util::CancelToken,
    counts: impl Fn(&str) -> bool,
) -> Result<usize> {
    let kind = kind_of(path).ok_or_else(|| {
        anyhow!(
            "gzip archives without a tar container are not supported, extract the file first: {}",
            path.display()
        )
    })?;
    Ok(match kind {
        ArchiveKind::Zip => {
            let mut zip = zip::ZipArchive::new(File::open(path)?)?;
            (0..zip.len())
                .filter(|index| {
                    zip.by_index_raw(*index)
                        .map(|e| !e.is_dir() && counts(&e.name().unwrap_or_default()))
                        .unwrap_or(true)
                })
                .count()
        }
        ArchiveKind::SevenZ => crate::util::sevenz_guard::open(path)?
            .0
            .files
            .iter()
            .filter(|entry| !entry.is_directory() && counts(entry.name()))
            .count(),
        ArchiveKind::Rar => {
            let mut count = 0;
            for entry in unrar::Archive::new(path).open_for_listing()? {
                let entry = entry?;
                if !entry.is_directory() && counts(&entry.filename.to_string_lossy()) {
                    count += 1;
                }
            }
            count
        }
        ArchiveKind::Tar | ArchiveKind::TarGz => {
            // Only entries that hold data count: a pax global header (what
            // `git archive` writes) or another metadata header is no file
            // the archive's removal would destroy.
            let mut count = 0;
            for entry in open_tar(path, kind == ArchiveKind::TarGz, cancel)?.entries()? {
                let entry = entry?;
                let kind = entry.header().entry_type();
                if (kind.is_file()
                    || kind.is_symlink()
                    || kind.is_hard_link()
                    || kind.is_gnu_sparse())
                    && counts(
                        &entry
                            .path()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    )
                {
                    count += 1;
                }
            }
            count
        }
    })
}

/// True when converting `path` for `exts` reads every entry the archive
/// holds apart from directories and OS junk: the member [`resolve_input`]
/// picks plus, for a cue or gdi sheet, the tracks it references. Only the
/// sheet member is extracted, so a dry run decides the way a real run does.
/// A nested archive or another entry the member listing hides counts as
/// unused.
///
/// # Errors
/// Errors when the archive cannot be listed, holds no member for `exts`,
/// or its sheet cannot be extracted or names a track ambiguously.
pub(crate) fn uses_every_entry(
    path: &Path,
    exts: &[&str],
    cancel: &crate::util::CancelToken,
) -> Result<bool> {
    let ArchiveSelection {
        members,
        member_index,
        ..
    } = probe_selection(path, exts, true, cancel)?;
    let member = &members[member_index];
    let mut used = 1;
    if name_has_ext(&member.name, &["cue", "gdi"]) {
        let kind = kind_of(path).expect("a listed archive has a known kind");
        let tmp = tempfile::tempdir()?;
        let sheet = extract_one(
            path,
            kind,
            &member.name,
            member_index,
            tmp.path(),
            member.size,
            cancel,
        )?;
        let wanted = sheet_track_names(&sheet, &member.name)?;
        used += cue_sidecar_members(path, &members, &member.name, &wanted)?.len();
    }
    Ok(entry_count_without_junk(path, cancel)? == used)
}

/// Extensions a cue or gdi sheet's tracks carry: when a sheet is a candidate
/// these are its tracks, not images of their own (a 2048-byte data track is a
/// plain `.iso`).
const SHEET_TRACK_EXTS: &[&str] = &["iso", "bin", "raw"];

/// The member [`probe_archive`] extracts for `exts`: the first match by sorted
/// name, except that a sheet candidate displaces the track-like candidates
/// (`.iso`, `.bin`, `.raw`) it would reference, and `.md` ranks last, where a
/// readme competes with the Mega Drive extension. A `.chd` next to a sheet
/// still wins by name, as it always did. `quiet` drops the several-members
/// warning, which a collection walk must not log once per candidate archive;
/// it logs the ones it keeps. `members` is in archive order and the returned
/// position addresses that sequence, with the count of matches.
fn pick_member(
    path: &Path,
    members: &[ArchiveMember],
    exts: &[&str],
    quiet: bool,
) -> Result<(usize, usize)> {
    let candidates: Vec<(usize, &ArchiveMember)> = members
        .iter()
        .enumerate()
        .filter(|(_, member)| name_has_ext(&member.name, exts))
        .collect();
    let total = candidates.len();
    let has_sheet = candidates
        .iter()
        .any(|(_, member)| name_has_ext(&member.name, &["cue", "gdi"]));
    let rank = |name: &str| u8::from(name_has_ext(name, &["md"]));
    let picked = candidates
        .iter()
        .filter(|(_, member)| !(has_sheet && name_has_ext(&member.name, SHEET_TRACK_EXTS)))
        .min_by(|a, b| (rank(&a.1.name), &a.1.name).cmp(&(rank(&b.1.name), &b.1.name)))
        .map(|(index, _)| *index);
    match picked {
        Some(index) => {
            if total > 1 && !quiet {
                log::warn!(
                    "{} contains {total} matching members; using {}",
                    path.display(),
                    members[index].name
                );
            }
            Ok((index, total))
        }
        None => Err(anyhow::Error::new(NoMatchingMember).context(format!(
            "archive {} contains no matching image ({:?})",
            path.display(),
            exts
        ))),
    }
}

/// Default-output basis for `member` of `path`: next to the archive, named
/// after the member.
fn basis_for(path: &Path, member: &ArchiveMember) -> Result<PathBuf> {
    Ok(path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(safe_basename(&member.name)?))
}

/// Lists an archive once and retains its selected member for later staging.
/// Plain files return `None`; archives without a matching member return an error.
pub fn probe_archive(
    path: &Path,
    exts: &[&str],
    cancel: &crate::util::CancelToken,
) -> Result<Option<ArchiveSelection>> {
    if !is_archive_path(path) {
        return Ok(None);
    }
    Ok(Some(probe_selection(path, exts, false, cancel)?))
}

/// Lists an archive and retains its selected member. Callers pass the path
/// through [`is_archive_path`] first, so the selection always exists.
fn probe_selection(
    path: &Path,
    exts: &[&str],
    quiet: bool,
    cancel: &crate::util::CancelToken,
) -> Result<ArchiveSelection> {
    let members = list_members_with(path, cancel)?;
    let (member_index, candidates) = pick_member(path, &members, exts, quiet)?;
    Ok(ArchiveSelection {
        members,
        member_index,
        candidates,
    })
}

/// True for the second and later volumes of a split rar set
/// (`name.part2.rar`, in any letter case): opening `part1` reads the whole
/// set, so the others are no inputs of their own.
pub(crate) fn is_rar_continuation(path: &Path) -> bool {
    rar_part(path).is_some_and(|(number, _)| number > 1)
}

/// The volume number of a split rar set's `name.partN.rar`, with the width
/// of its digits, or `None` for any other file.
fn rar_part(path: &Path) -> Option<(u32, usize)> {
    let stem = path.file_stem()?.to_str()?;
    if !crate::util::fs::has_ext(path, "rar") {
        return None;
    }
    let (_, tag) = stem.rsplit_once('.')?;
    if !tag.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("part")) {
        return None;
    }
    Some((tag[4..].parse().ok()?, tag.len() - 4))
}

/// The volumes the reader opens for `path`, first to last: for the first
/// volume of a split rar set (`name.part1.rar`) it and each following
/// `name.partN.rar`, numbered in the first one's digit width up to the
/// first missing one; any other path is just itself.
pub(crate) fn rar_volumes(path: &Path) -> Vec<PathBuf> {
    let mut volumes = vec![path.to_path_buf()];
    let (Some((1, width)), Some(stem), Some(ext)) = (
        rar_part(path),
        path.file_stem().and_then(|s| s.to_str()),
        path.extension().and_then(|e| e.to_str()),
    ) else {
        return volumes;
    };
    let prefix = &stem[..stem.len() - width];
    for number in 2u32.. {
        let volume = path.with_file_name(format!("{prefix}{number:0width$}.{ext}"));
        if !volume.is_file() {
            break;
        }
        volumes.push(volume);
    }
    volumes
}

/// True for `name.rar` beside `name.r00`: a split set in the old volume
/// naming.
pub(crate) fn has_old_rar_volumes(path: &Path) -> bool {
    crate::util::fs::has_ext(path, "rar")
        && rar_part(path).is_none()
        && (path.with_extension("r00").is_file() || path.with_extension("R00").is_file())
}

/// Stages the member a hash should read, or `None` when the archive bytes
/// themselves are the input: a plain file, no member with one of `exts`, a
/// continuation volume of a split rar set, or an archive that cannot be
/// listed. An extraction failure after a member was picked, and a temp-space
/// shortfall, are errors.
///
/// # Errors
/// Errors when staging a picked archive member fails; an archive whose
/// listing or member search fails is logged and returned as `None`.
/// A cancel is always an error, never a fallback to the archive bytes.
pub fn resolve_for_hash(
    path: &Path,
    exts: &[&str],
    cancel: &crate::util::CancelToken,
) -> anyhow::Result<Option<ResolvedInput>> {
    if !is_archive_path(path) {
        return Ok(None);
    }
    // A bare gzip or a later rar volume is no container to open.
    if kind_of(path).is_none() || is_rar_continuation(path) {
        return Ok(None);
    }
    match probe_selection(path, exts, false, cancel) {
        Err(_) if cancel.is_cancelled() => Err(crate::util::Cancelled.into()),
        Err(err) if err.downcast_ref::<NoMatchingMember>().is_some() => {
            log::debug!("hashing {} as a file: {err:#}", path.display());
            Ok(None)
        }
        Err(err) => {
            log::warn!("hashing {} as a file: {err:#}", path.display());
            Ok(None)
        }
        Ok(selection) => {
            resolve_input_with_selection(path, exts, Some(selection), cancel).map(Some)
        }
    }
}

/// What a recursive walk collects.
pub struct InputScan<'a> {
    /// Extensions of the plain files to collect.
    pub exts: &'a [&'a str],
    /// Extensions the member pick considers, the same set staging picks
    /// with; `None` reuses `exts`. The archive is an input only when the
    /// picked member carries one of `exts`.
    pub member_exts: Option<&'a [&'a str]>,
    /// How deep the walk descends; `None` for unlimited.
    pub max_depth: Option<usize>,
    /// Leave out an archive whose member also sits unpacked beside it, in
    /// a folder named after the archive, or at the member's own path below
    /// it (both would write the same output).
    pub skip_unpacked_twins: bool,
}

/// One input a [`collect_inputs`] walk kept.
#[derive(Debug, Clone)]
pub struct CollectedInput {
    /// The walked path: a plain file, or an archive the run opens.
    pub path: PathBuf,
    /// Default-output basis for the run: the file itself, or for an archive
    /// the picked member's name placed beside the archive. An archive that
    /// cannot be listed has no member to name and reports its own path.
    pub output_basis: PathBuf,
    /// The listing and pick the walk already made for an archive, so the
    /// child run does not list it again (a `.tar.gz` listing is a full
    /// decompression).
    pub selection: Option<ArchiveSelection>,
    /// The listing error of an archive the walk kept only so the run can
    /// report it; `None` for every other input.
    pub unreadable: Option<String>,
}

impl CollectedInput {
    /// A plain walked file: its own path is the output basis and there is
    /// no listing to carry.
    pub fn plain(path: PathBuf) -> Self {
        Self {
            output_basis: path.clone(),
            path,
            selection: None,
            unreadable: None,
        }
    }
}

/// [`collect_input_entries`] reduced to the walked paths, for callers that
/// report their own rows: an archive that cannot be read stays in, so those
/// callers fail it as a row like any other input they cannot open.
///
/// # Errors
/// Same as [`collect_input_entries`].
pub fn collect_inputs(
    dir: &Path,
    scan: &InputScan<'_>,
    cancel: &crate::util::CancelToken,
) -> std::io::Result<Vec<PathBuf>> {
    Ok(collect_input_entries(dir, scan, cancel)?
        .into_iter()
        .map(|input| input.path)
        .collect())
}

/// Every file under `dir` carrying one of `scan.exts`, plus every archive
/// under `dir` whose picked member (picked with `scan.member_exts`, or
/// `scan.exts` when that is `None`) carries one of `scan.exts`, in one
/// sorted walk up to `scan.max_depth`. An archive without such a member is
/// left out, as is one whose member also sits unpacked beside it, in a
/// folder named after the archive, or at the member's own path when
/// `scan.skip_unpacked_twins`. One that cannot be listed stays in: the run
/// reports it with the listing error as its row, skipped for an operation
/// that writes output and failed for a read-only one, and failed in every
/// run when its own name carries one of the scanned extensions.
///
/// # Errors
/// Cancellation stops the walk, or stops before the next archive is listed,
/// and a failing directory walk is an error.
pub fn collect_input_entries(
    dir: &Path,
    scan: &InputScan<'_>,
    cancel: &crate::util::CancelToken,
) -> std::io::Result<Vec<CollectedInput>> {
    let member_exts = scan.member_exts.unwrap_or(scan.exts);
    let mut wanted: Vec<&str> = scan.exts.to_vec();
    wanted.extend(ARCHIVE_EXTS);
    let candidates =
        crate::util::fs::collect_files_with_exts(dir, &wanted, scan.max_depth, cancel)?;
    // Twin detection folds case, so a member and a plain file that differ
    // only in case are one output on case-insensitive volumes.
    let plain: HashSet<String> = candidates
        .iter()
        .filter(|path| !is_archive_path(path))
        .map(|path| path.to_string_lossy().to_lowercase())
        .collect();
    let mut inputs = Vec::with_capacity(candidates.len());
    for path in &candidates {
        if !is_archive_path(path) {
            inputs.push(CollectedInput::plain(path.clone()));
            continue;
        }
        // A bare gzip is no container the batch could open.
        if kind_of(path).is_none() || is_rar_continuation(path) {
            log::debug!("skipping {}: not an archive to open", path.display());
            continue;
        }
        if cancel.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                crate::util::Cancelled,
            ));
        }
        match probe_selection(path, member_exts, true, cancel) {
            Ok(selection) if name_has_ext(selection.member_name(), scan.exts) => {
                let basis = selection
                    .output_basis(path)
                    .unwrap_or_else(|_| path.clone());
                if scan.skip_unpacked_twins {
                    let parent = path.parent().unwrap_or_else(|| Path::new(""));
                    // The member may sit beside the archive, in a folder
                    // named after it, with or without the member's own
                    // directories, or at the member's own path. Paths build
                    // by component, never by joining a separator string.
                    let folder =
                        parent.join(strip_archive_ext(path.file_name().unwrap_or_default()));
                    let member_path = |root: &Path| {
                        selection
                            .member_name()
                            .split(['/', '\\'])
                            .fold(root.to_path_buf(), |built, part| built.join(part))
                    };
                    let twins = [
                        basis.clone(),
                        folder.join(basename(selection.member_name())),
                        member_path(&folder),
                        member_path(parent),
                    ];
                    if let Some(twin) = twins.iter().find(|candidate| {
                        plain.contains(&candidate.to_string_lossy().to_lowercase())
                    }) {
                        log::warn!(
                            "skipping {}: its member is also present unpacked as {}",
                            path.display(),
                            twin.display()
                        );
                        continue;
                    }
                }
                selection.warn_if_ambiguous(path);
                inputs.push(CollectedInput {
                    path: path.clone(),
                    output_basis: basis,
                    selection: Some(selection),
                    unreadable: None,
                });
            }
            Ok(_) => {
                log::debug!(
                    "skipping {}: its picked member carries none of {:?}",
                    path.display(),
                    scan.exts
                );
            }
            Err(err) if err.downcast_ref::<NoMatchingMember>().is_some() => {
                log::debug!(
                    "skipping {}: no member matches {member_exts:?}",
                    path.display()
                );
            }
            // A name that claims a scanned extension fails on staging.
            // Other unreadable archives carry the listing error so the
            // operation can report a skipped write or a failed verify.
            Err(err) => {
                if cancel.is_cancelled() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        crate::util::Cancelled,
                    ));
                }
                let claims_image = path
                    .file_name()
                    .map(strip_archive_ext)
                    .is_some_and(|stem| name_has_ext(&stem, scan.exts));
                if claims_image {
                    log::debug!("keeping {} for the run to report: {err:#}", path.display());
                    inputs.push(CollectedInput::plain(path.clone()));
                } else {
                    log::debug!("keeping {}: {err:#}", path.display());
                    inputs.push(CollectedInput {
                        path: path.clone(),
                        output_basis: path.clone(),
                        selection: None,
                        unreadable: Some(format!("{err:#}")),
                    });
                }
            }
        }
    }
    Ok(inputs)
}

/// Directory portion of an in-archive member path (empty at the archive
/// root), tolerating either separator.
fn parent_dir(name: &str) -> &str {
    match name.rsplit_once(['/', '\\']) {
        Some((dir, _)) => dir,
        None => "",
    }
}

/// Lowercased basenames of the tracks the extracted sheet `sheet` (the
/// archive member `member_name`) references. Best-effort: a non-UTF-8 or
/// nonstandard sheet yields none rather than failing extraction of the
/// primary member.
fn sheet_track_names(sheet: &Path, member_name: &str) -> Result<HashSet<String>> {
    Ok(if name_has_ext(member_name, &["gdi"]) {
        crate::sega::katana::parse_gdi_index(sheet)
            .map(|index| {
                index
                    .tracks
                    .iter()
                    .map(|track| basename(&track.filename).to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default()
    } else {
        crate::disc::cue::CueParser::new(sheet)
            .parse_reader(BufReader::new(File::open(sheet)?))
            .map(|cue| cue.files)
            .unwrap_or_default()
            .into_iter()
            .map(|file| basename(&file.filename).to_ascii_lowercase())
            .collect()
    })
}

fn cue_sidecar_members(
    path: &Path,
    members: &[ArchiveMember],
    cue_name: &str,
    references: &HashSet<String>,
) -> Result<Vec<usize>> {
    let cue_dir = parent_dir(cue_name);
    let mut indices = Vec::new();
    for reference in references {
        // A multi-disc archive repeats track names per disc folder, so the
        // sheet's own directory disambiguates; only a reference that matches
        // nothing there falls back to the whole archive.
        let hits: Vec<usize> = members
            .iter()
            .enumerate()
            .filter(|(_, member)| {
                member.name != cue_name && basename(&member.name).to_ascii_lowercase() == *reference
            })
            .map(|(index, _)| index)
            .collect();
        let in_cue_dir: Vec<usize> = hits
            .iter()
            .copied()
            .filter(|&index| parent_dir(&members[index].name).eq_ignore_ascii_case(cue_dir))
            .collect();
        let matched: &[usize] = match in_cue_dir.as_slice() {
            [] => &hits,
            found => found,
        };
        match matched {
            [] => {}
            [index] => indices.push(*index),
            _ => bail!(
                "referenced archive basename {reference} appears multiple times in {}",
                path.display()
            ),
        }
    }
    indices.sort_unstable();
    Ok(indices)
}

/// Resolve a read input, reusing an archive probe if available.
///
/// # Errors
/// Errors on unsupported or corrupt archives, 7z guard refusals, listing
/// caps, no matching image, unsafe member names, ambiguous track references,
/// insufficient temp space, declared-size mismatches, or extraction I/O failures,
/// and with [`crate::util::Cancelled`] once `cancel` fires.
pub fn resolve_input(
    path: &Path,
    exts: &[&str],
    cancel: &crate::util::CancelToken,
) -> Result<ResolvedInput> {
    resolve_input_with_selection(path, exts, None, cancel)
}

/// Same as [`resolve_input`], but reuses a previously probed
/// [`ArchiveSelection`] instead of listing the archive again.
///
/// # Errors
/// Same as [`resolve_input`], plus a member name changing after the probe.
pub fn resolve_input_with_selection(
    path: &Path,
    exts: &[&str],
    selection: Option<ArchiveSelection>,
    cancel: &crate::util::CancelToken,
) -> Result<ResolvedInput> {
    stage_selection(path, exts, selection, cancel).map_err(|err| cancelled_or(err, cancel))
}

/// A decoder can carry a reader error out as text (sevenz_rust2's error has
/// no `source()`), dropping the [`crate::util::Cancelled`] payload, so any
/// error under a cancelled token is reported as the cancel.
pub(crate) fn cancelled_or(err: anyhow::Error, cancel: &crate::util::CancelToken) -> anyhow::Error {
    if cancel.is_cancelled() {
        crate::util::Cancelled.into()
    } else {
        err
    }
}

fn stage_selection(
    path: &Path,
    exts: &[&str],
    selection: Option<ArchiveSelection>,
    cancel: &crate::util::CancelToken,
) -> Result<ResolvedInput> {
    if !is_archive_path(path) {
        return Ok(ResolvedInput {
            path: path.to_path_buf(),
            output_basis: path.to_path_buf(),
            staged_bytes: 0,
            sole_member: false,
            _tmp: None,
        });
    }

    let kind = kind_of(path).ok_or_else(|| {
        anyhow!(
            "gzip archives without a tar container are not supported, extract the file first: {}",
            path.display()
        )
    })?;
    let selection = match selection {
        Some(selection) => selection,
        None => probe_selection(path, exts, false, cancel)?,
    };
    let ArchiveSelection {
        members,
        member_index,
        ..
    } = selection;
    let member = &members[member_index];

    let tmp = tempfile::tempdir()?;
    let is_sheet = name_has_ext(&member.name, &["cue", "gdi"]);
    let mut needed = member.size;
    let mut referenced = Vec::new();
    let extracted_sheet = if is_sheet {
        if let Ok(available) = available_space(tmp.path())
            && space_shortfall(available, member.size, DEFAULT_SPACE_HEADROOM).is_some()
        {
            return Err(anyhow::Error::new(TempSpaceShortfall).context(format!(
                "not enough space on the temp volume at {} to extract {}: need about {}, only {} free. Point TMPDIR at a larger volume or extract the archive first.",
                tmp.path().display(),
                format_bytes(member.size),
                format_bytes(member.size.saturating_add(DEFAULT_SPACE_HEADROOM)),
                format_bytes(available)
            )));
        }
        Some(extract_one(
            path,
            kind,
            &member.name,
            member_index,
            tmp.path(),
            member.size,
            cancel,
        )?)
    } else {
        None
    };
    if let Some(sheet_path) = extracted_sheet.as_ref() {
        let wanted = sheet_track_names(sheet_path, &member.name)?;
        referenced = cue_sidecar_members(path, &members, &member.name, &wanted)?;
        for &index in &referenced {
            needed = needed
                .checked_add(members[index].size)
                .ok_or_else(|| anyhow!("archive extraction size overflow"))?;
        }
    }
    if let Ok(available) = available_space(tmp.path()) {
        let available_before_sheet =
            available.saturating_add(if is_sheet { member.size } else { 0 });
        if space_shortfall(available_before_sheet, needed, DEFAULT_SPACE_HEADROOM).is_some() {
            return Err(anyhow::Error::new(TempSpaceShortfall).context(format!(
                "not enough space on the temp volume at {} to extract {}: need about {}, only {} free. Point TMPDIR at a larger volume or extract the archive first.",
                tmp.path().display(),
                format_bytes(needed),
                format_bytes(needed.saturating_add(DEFAULT_SPACE_HEADROOM)),
                format_bytes(available_before_sheet)
            )));
        }
    }
    let extracted = match extracted_sheet {
        Some(path) => path,
        None => extract_one(
            path,
            kind,
            &member.name,
            member_index,
            tmp.path(),
            member.size,
            cancel,
        )?,
    };
    if kind == ArchiveKind::SevenZ {
        extract_7z_members(path, &members, &referenced, u64::MAX, tmp.path(), cancel)?;
    } else {
        for index in referenced {
            extract_one(
                path,
                kind,
                &members[index].name,
                index,
                tmp.path(),
                members[index].size,
                cancel,
            )?;
        }
    }

    Ok(ResolvedInput {
        path: extracted,
        output_basis: basis_for(path, member)?,
        staged_bytes: needed,
        sole_member: members.len() == 1,
        _tmp: Some(tmp),
    })
}

/// Extracts the `members` at `indices` (positions in a [`list_members_with`]
/// listing of `path`) side by side into one temp directory, for an input that
/// spans several entries such as a 3DS CDN title. The returned input's path
/// is that directory. Only basenames are written: an entry whose name is
/// absolute or climbs out of the archive, two entries sharing a basename, and
/// an entry extracted as a link are refused. Each entry is cut at `limit`
/// bytes, see [`extract_flat_into`]. Every format is read in one pass.
///
/// # Errors
/// Errors on unsafe or clashing names, [`TempSpaceShortfall`] when the temp
/// volume cannot hold the entries, declared-size mismatches, extraction
/// failures, and [`crate::util::Cancelled`] once `cancel` fires.
pub(crate) fn extract_flat(
    path: &Path,
    members: &[ArchiveMember],
    indices: &[usize],
    limit: u64,
    cancel: &crate::util::CancelToken,
) -> Result<ResolvedInput> {
    let tmp = tempfile::tempdir()?;
    let needed = extract_flat_into(path, members, indices, limit, tmp.path(), cancel)?;
    Ok(ResolvedInput {
        path: tmp.path().to_path_buf(),
        output_basis: path.with_file_name(strip_archive_ext(path.file_name().unwrap_or_default())),
        staged_bytes: needed,
        sole_member: members.len() == 1,
        _tmp: Some(tmp),
    })
}

/// [`extract_flat`] into the existing folder `dir`, returning the bytes it
/// may write. Each entry stops at `limit` bytes, the prefix a reader needs,
/// and only those bytes must fit on the volume. unrar cannot stop inside a
/// member, so a rar entry over `limit` is left out. An entry whose name
/// `dir` already holds is refused.
///
/// # Errors
/// As [`extract_flat`].
pub(crate) fn extract_flat_into(
    path: &Path,
    members: &[ArchiveMember],
    indices: &[usize],
    limit: u64,
    dir: &Path,
    cancel: &crate::util::CancelToken,
) -> Result<u64> {
    let kind = kind_of(path).ok_or_else(|| {
        anyhow!(
            "gzip archives without a tar container are not supported, extract the file first: {}",
            path.display()
        )
    })?;
    let mut names = HashSet::new();
    let mut needed = 0u64;
    for &index in indices {
        let name = &members[index].name;
        if name.starts_with(['/', '\\']) || name.split(['/', '\\']).any(|part| part == "..") {
            bail!("unsafe archive member name: {name}");
        }
        let base = safe_basename(name)?;
        if dir.join(&base).exists() || !names.insert(base) {
            bail!(
                "{} holds two entries named {}",
                path.display(),
                basename(name)
            );
        }
        needed = needed
            .checked_add(members[index].size.min(limit))
            .ok_or_else(|| anyhow!("archive extraction size overflow"))?;
    }
    if let Ok(available) = available_space(dir)
        && space_shortfall(available, needed, DEFAULT_SPACE_HEADROOM).is_some()
    {
        return Err(anyhow::Error::new(TempSpaceShortfall).context(format!(
            "not enough space on the temp volume at {} to extract {}: need about {}, only {} free. Point TMPDIR at a larger volume or extract the archive first.",
            dir.display(),
            path.display(),
            format_bytes(needed.saturating_add(DEFAULT_SPACE_HEADROOM)),
            format_bytes(available)
        )));
    }
    match kind {
        ArchiveKind::Zip => extract_zip_members(path, members, indices, limit, dir, cancel)?,
        ArchiveKind::SevenZ => extract_7z_members(path, members, indices, limit, dir, cancel)?,
        ArchiveKind::Tar | ArchiveKind::TarGz => extract_tar_members(
            path,
            kind == ArchiveKind::TarGz,
            members,
            indices,
            limit,
            dir,
            cancel,
        )?,
        ArchiveKind::Rar => extract_rar_members(path, members, indices, limit, dir, cancel)?,
    }
    Ok(needed)
}

/// The temp paths [`extract_flat`] writes the `members` at `indices` to,
/// keyed by listing position.
fn flat_targets(
    members: &[ArchiveMember],
    indices: &[usize],
    dest_dir: &Path,
) -> Result<std::collections::HashMap<usize, PathBuf>> {
    indices
        .iter()
        .map(|&index| Ok((index, dest_dir.join(safe_basename(&members[index].name)?))))
        .collect()
}

/// Extracts the zip members at `indices` into `dest_dir`, opening the archive
/// once and resolving every name in one pass over its directory. A name maps
/// to its first entry, as [`read_member`] resolves it. Each member stops at
/// `limit` bytes. The caller's temporary directory cleans up staged files on
/// error.
fn extract_zip_members(
    path: &Path,
    members: &[ArchiveMember],
    indices: &[usize],
    limit: u64,
    dest_dir: &Path,
    cancel: &crate::util::CancelToken,
) -> Result<()> {
    let mut zip = zip::ZipArchive::new(CancelRead::new(File::open(path)?, cancel))?;
    let mut wanted: std::collections::HashMap<&str, &ArchiveMember> = indices
        .iter()
        .map(|&index| (members[index].name.as_str(), &members[index]))
        .collect();
    let mut found = Vec::with_capacity(wanted.len());
    for index in 0..zip.len() {
        if wanted.is_empty() {
            break;
        }
        let Some(name) = zip.name_for_index(index).transpose()? else {
            continue;
        };
        if let Some(member) = wanted.remove(name.as_ref()) {
            found.push((index, member));
        }
    }
    if let Some(name) = wanted.keys().next() {
        bail!("member {name} not found in {}", path.display());
    }
    for (index, member) in found {
        let out = dest_dir.join(safe_basename(&member.name)?);
        let written = copy_member(&mut zip.by_index(index)?, &out, member.size, limit, cancel)?;
        if written != member.size.min(limit) {
            return Err(declared_size_error(
                path,
                &member.name,
                written,
                member.size,
            ));
        }
    }
    Ok(())
}

/// Extracts the tar members at `indices` into `dest_dir` in one pass, so a
/// title with many contents does not decompress the archive once per entry.
/// Each member stops at `limit` bytes.
fn extract_tar_members(
    path: &Path,
    gz: bool,
    members: &[ArchiveMember],
    indices: &[usize],
    limit: u64,
    dest_dir: &Path,
    cancel: &crate::util::CancelToken,
) -> Result<()> {
    let mut wanted = flat_targets(members, indices, dest_dir)?;
    let mut archive = open_tar(path, gz, cancel)?;
    // Count members exactly as list_tar does, so the indices address the
    // listing they came from.
    let mut kept = 0;
    for entry in archive.entries()? {
        if wanted.is_empty() {
            break;
        }
        let mut entry = entry?;
        let is_file = entry.header().entry_type().is_file();
        let name = entry.path()?.to_string_lossy().replace('\\', "/");
        if !is_kept(&name, !is_file) {
            continue;
        }
        if let Some(out) = wanted.remove(&kept) {
            let member = &members[kept];
            if name != member.name {
                bail!(
                    "archive member at index {kept} changed: expected {}, found {name}",
                    member.name
                );
            }
            let written = copy_member(&mut entry, &out, member.size, limit, cancel)?;
            if written != member.size.min(limit) {
                return Err(declared_size_error(
                    path,
                    &member.name,
                    written,
                    member.size,
                ));
            }
        }
        kept += 1;
    }
    if !wanted.is_empty() {
        bail!("{} is missing listed members", path.display());
    }
    Ok(())
}

/// Extracts the rar members at `indices` into `dest_dir` in one pass. unrar
/// recreates link entries as links, which would redirect every later read
/// of the extraction, so anything but a plain file with one link is
/// refused. A member over `limit` bytes is left out.
fn extract_rar_members(
    path: &Path,
    members: &[ArchiveMember],
    indices: &[usize],
    limit: u64,
    dest_dir: &Path,
    cancel: &crate::util::CancelToken,
) -> Result<()> {
    let mut wanted = flat_targets(members, indices, dest_dir)?;
    let mut archive = unrar::Archive::new(path).open_for_processing()?;
    // Count members exactly as list_rar does, so the indices address the
    // listing they came from.
    let mut kept = 0;
    while !wanted.is_empty() {
        if cancel.is_cancelled() {
            return Err(crate::util::Cancelled.into());
        }
        let Some(header) = archive.read_header()? else {
            break;
        };
        let entry = header.entry();
        // A split file's continuation header repeats in every volume part.
        if entry.is_split_before() {
            archive = header.skip()?;
            continue;
        }
        let name = entry.filename.to_string_lossy().replace('\\', "/");
        if !is_kept(&name, entry.is_directory()) {
            archive = header.skip()?;
            continue;
        }
        archive = match wanted.remove(&kept) {
            // unrar cannot stop inside a member.
            Some(_) if members[kept].size > limit => header.skip()?,
            Some(out) => {
                let member = &members[kept];
                if name != member.name {
                    bail!(
                        "archive member at index {kept} changed: expected {}, found {name}",
                        member.name
                    );
                }
                let next = header.extract_to(&out)?;
                let meta = std::fs::symlink_metadata(&out)?;
                #[cfg(unix)]
                let linked = std::os::unix::fs::MetadataExt::nlink(&meta) > 1;
                #[cfg(not(unix))]
                let linked = false;
                if !meta.file_type().is_file() || linked {
                    bail!("{} member {} is a link", path.display(), member.name);
                }
                if meta.len() != member.size {
                    return Err(declared_size_error(
                        path,
                        &member.name,
                        meta.len(),
                        member.size,
                    ));
                }
                next
            }
            None => header.skip()?,
        };
        kept += 1;
    }
    if !wanted.is_empty() {
        bail!("{} is missing listed members", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::hash::Reshape;
    use crate::util::{CancelToken, NoProgress, ZipFormat, ZipMember};

    #[test]
    fn safe_basename_refuses_unsafe_names_and_keeps_plain_basenames() {
        for name in ["..", ".", "", "nul\0.bin"] {
            assert!(safe_basename(name).is_err(), "{name:?}");
        }
        for name in ["C:x.iso", "C:", "ab:c"] {
            assert_eq!(safe_basename(name).is_err(), cfg!(windows), "{name:?}");
        }

        for (name, expected) in [
            ("Game (USA).iso", "Game (USA).iso"),
            ("a.b.c.bin", "a.b.c.bin"),
            ("Pokémon.iso", "Pokémon.iso"),
            ("dir/file.bin", "file.bin"),
        ] {
            assert_eq!(safe_basename(name).unwrap(), expected);
        }
    }

    /// A zip whose non-ASCII member name is stored CP437 without the UTF-8
    /// flag stages through the decoded name: the member is found, extracted,
    /// and its bytes come back whole.
    #[test]
    fn a_cp437_stored_member_stages_by_its_decoded_name() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("Pok\u{e9}mon.gba");
        let bytes = b"pokemon rom bytes";
        std::fs::write(&raw, bytes).unwrap();
        let zip_path = dir.path().join("Pokemon.zip");
        crate::util::write_torrentzip(
            &ZipMember {
                name: "Pok\u{e9}mon.gba".to_string(),
                path: raw,
                reshape: Reshape::default(),
            },
            &zip_path,
            ZipFormat::TorrentZip,
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        // The writer stored the name as CP437, so its raw bytes differ from the UTF-8 name.
        let zip = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        assert!(
            zip.index_for_name_raw("Pok\u{e9}mon.gba".as_bytes())
                .is_none()
        );

        let resolved = resolve_input(&zip_path, &["gba"], &CancelToken::new()).unwrap();
        let extracted = std::fs::read(resolved.path()).unwrap();
        assert_eq!(extracted, bytes);
        assert_eq!(
            resolved.path().file_name().and_then(|name| name.to_str()),
            Some("Pok\u{e9}mon.gba")
        );
    }

    use std::io::Write;

    fn write_zip(path: &Path, method: zip::CompressionMethod, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts: zip::write::SimpleFileOptions =
            zip::write::FileOptions::default().compression_method(method);
        for (name, data) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    fn write_tar(path: &Path, gz: bool, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let writer: Box<dyn std::io::Write> = if gz {
            Box::new(flate2::write::GzEncoder::new(
                file,
                flate2::Compression::fast(),
            ))
        } else {
            Box::new(file)
        };
        let mut builder = tar::Builder::new(writer);
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, name, *data).unwrap();
        }
        builder.into_inner().unwrap();
    }

    /// Like [`write_tar`], but stores raw, possibly non-UTF-8 member name
    /// bytes. Unix only: raw byte names only exist as an OsStr extension.
    #[cfg(unix)]
    fn write_tar_raw_names(path: &Path, entries: &[(&[u8], &[u8])]) {
        use std::os::unix::ffi::OsStringExt;
        let file = File::create(path).unwrap();
        let mut builder = tar::Builder::new(file);
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(
                    &mut header,
                    std::ffi::OsString::from_vec(name.to_vec()),
                    *data,
                )
                .unwrap();
        }
        builder.into_inner().unwrap();
    }

    fn write_7z(path: &Path, entries: &[(&str, &[u8])]) {
        let mut writer = sevenz_rust2::ArchiveWriter::create(path).unwrap();
        for (name, data) in entries {
            writer
                .push_archive_entry::<&[u8]>(sevenz_rust2::ArchiveEntry::new_file(name), Some(data))
                .unwrap();
        }
        writer.finish().unwrap();
    }

    /// Like [`write_7z`], but packs all members into one solid block.
    fn write_7z_solid(path: &Path, entries: &[(&str, &[u8])]) {
        let mut writer = sevenz_rust2::ArchiveWriter::create(path).unwrap();
        let names = entries
            .iter()
            .map(|(name, _)| sevenz_rust2::ArchiveEntry::new_file(name))
            .collect();
        let sources = entries
            .iter()
            .map(|(_, data)| sevenz_rust2::SourceReader::new(*data))
            .collect();
        writer.push_archive_entries(names, sources).unwrap();
        writer.finish().unwrap();
    }

    /// A listing stops keeping members at the caps: one more member is
    /// refused, and so are names that add up past the byte budget.
    #[test]
    fn push_member_refuses_more_members_or_name_bytes_than_the_caps() {
        let path = Path::new("many.zip");
        let mut out: Vec<ArchiveMember> = (0..MAX_LISTED_MEMBERS)
            .map(|index| ArchiveMember {
                name: format!("f/{index}.bin"),
                size: 0,
            })
            .collect();
        let mut name_bytes = 0;
        let err = push_member(
            &mut out,
            &mut name_bytes,
            ArchiveMember {
                name: "one.bin".into(),
                size: 0,
            },
            path,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains(&MAX_LISTED_MEMBERS.to_string()), "{err}");

        let mut out = Vec::new();
        let mut name_bytes = MAX_LISTED_NAME_BYTES - 4;
        let err = push_member(
            &mut out,
            &mut name_bytes,
            ArchiveMember {
                name: "toolongname.bin".into(),
                size: 0,
            },
            path,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains(&MAX_LISTED_NAME_BYTES.to_string()), "{err}");
        assert!(out.is_empty());
    }

    #[test]
    fn lists_members_filtering_junk_and_nested_archives() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("lib.zip");
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[
                ("game.iso", b"iso-bytes"),
                ("readme.txt", b"hi"),
                (".DS_Store", b"junk"),
                ("box/art.png", b"img"),
                ("inner.zip", b"nested"),
            ],
        );
        let members = list_members(&zip).unwrap();
        let names: Vec<&str> = members.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"game.iso"));
        assert!(names.contains(&"readme.txt"));
        assert!(names.contains(&"box/art.png"));
        assert!(!names.contains(&".DS_Store"));
        assert!(!names.contains(&"inner.zip"));
    }

    #[test]
    fn zip_round_trip_extraction() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("g.zip");
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[("readme.txt", b"junk"), ("game.iso", b"payload")],
        );
        let resolved = resolve_input(&zip, &["iso"], &CancelToken::new()).unwrap();
        assert_eq!(std::fs::read(resolved.path()).unwrap(), b"payload");
        assert_eq!(resolved.path().file_name().unwrap(), "game.iso");
        // Output lands next to the archive, named after the member.
        assert_eq!(resolved.output_basis(), dir.path().join("game.iso"));
    }

    #[test]
    fn collect_inputs_keeps_plain_files_and_archives_with_a_matching_member() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("sub");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(dir.path().join("plain.iso"), b"iso").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"txt").unwrap();
        write_zip(
            &nested.join("packed.zip"),
            zip::CompressionMethod::Stored,
            &[("readme.txt", b"x"), ("game.iso", b"iso")],
        );
        write_zip(
            &dir.path().join("docs.zip"),
            zip::CompressionMethod::Stored,
            &[("readme.txt", b"x")],
        );
        std::fs::write(dir.path().join("broken.7z"), b"not an archive").unwrap();
        std::fs::write(dir.path().join("broken.iso.7z"), b"not an archive").unwrap();
        std::fs::write(dir.path().join("log.gz"), b"gz").unwrap();
        std::fs::write(dir.path().join("set.part2.rar"), b"rar").unwrap();
        std::fs::write(dir.path().join("Game.Part2.rar"), b"rar").unwrap();
        write_tar(&dir.path().join("disc.tar"), false, &[("disc.cue", b"cue")]);
        // The same image unpacked beside its archive: the plain file wins.
        write_zip(
            &dir.path().join("plain.zip"),
            zip::CompressionMethod::Stored,
            &[("plain.iso", b"iso")],
        );
        // A member unpacked into a folder named after the archive, and a
        // member that unpacks to its own stored path, are twins too.
        write_zip(
            &dir.path().join("Game.zip"),
            zip::CompressionMethod::Stored,
            &[("game.iso", b"iso")],
        );
        std::fs::create_dir(dir.path().join("Game")).unwrap();
        std::fs::write(dir.path().join("Game/game.iso"), b"iso").unwrap();
        write_zip(
            &dir.path().join("extraction.zip"),
            zip::CompressionMethod::Stored,
            &[("disc/game.iso", b"iso")],
        );
        std::fs::create_dir(dir.path().join("disc")).unwrap();
        std::fs::write(dir.path().join("disc/game.iso"), b"iso").unwrap();

        let scan = InputScan {
            exts: &["iso", "cue"],
            member_exts: None,
            max_depth: None,
            skip_unpacked_twins: true,
        };
        let found = collect_input_entries(dir.path(), &scan, &CancelToken::new()).unwrap();
        // A corrupt archive whose name claims no scanned extension stays in
        // flagged so the run reports it; one that claims one (`broken.iso.7z`)
        // stays in to fail on staging.
        assert_eq!(
            collected_paths(&found),
            vec![
                dir.path().join("Game/game.iso"),
                dir.path().join("broken.7z"),
                dir.path().join("broken.iso.7z"),
                dir.path().join("disc/game.iso"),
                dir.path().join("disc.tar"),
                dir.path().join("plain.iso"),
                nested.join("packed.zip"),
            ]
        );
        let broken = found
            .iter()
            .find(|input| input.path == dir.path().join("broken.7z"))
            .unwrap();
        assert!(broken.unreadable.is_some());
        let claimed = found
            .iter()
            .find(|input| input.path == dir.path().join("broken.iso.7z"))
            .unwrap();
        assert!(claimed.unreadable.is_none());

        let shallow = collect_input_entries(
            dir.path(),
            &InputScan {
                exts: &["iso"],
                member_exts: None,
                max_depth: Some(1),
                skip_unpacked_twins: true,
            },
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(
            collected_paths(&shallow),
            vec![
                dir.path().join("Game.zip"),
                dir.path().join("broken.7z"),
                dir.path().join("broken.iso.7z"),
                dir.path().join("extraction.zip"),
                dir.path().join("plain.iso")
            ]
        );

        // `Game.Part2.rar` is a continuation volume in any letter case, and
        // without the twin rule the unpacked archive stays an input too.
        let keep_twin = collect_input_entries(
            dir.path(),
            &InputScan {
                exts: &["iso"],
                member_exts: None,
                max_depth: None,
                skip_unpacked_twins: false,
            },
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(
            collected_paths(&keep_twin),
            vec![
                dir.path().join("Game/game.iso"),
                dir.path().join("Game.zip"),
                dir.path().join("broken.7z"),
                dir.path().join("broken.iso.7z"),
                dir.path().join("disc/game.iso"),
                dir.path().join("extraction.zip"),
                dir.path().join("plain.iso"),
                dir.path().join("plain.zip"),
                nested.join("packed.zip"),
            ]
        );
    }

    #[test]
    fn collect_inputs_probes_archives_with_their_own_member_extensions() {
        let dir = tempfile::tempdir().unwrap();
        // The pick considers `member_exts`, but the archive is kept only when
        // the picked member carries one of the plain `exts`: a `.chd`-only
        // member leaves it out.
        write_zip(
            &dir.path().join("chd_only.zip"),
            zip::CompressionMethod::Stored,
            &[("game.chd", b"chd")],
        );
        // Holding both, the pick goes by name order and the archive is kept
        // because the picked member carries an `exts` extension.
        write_zip(
            &dir.path().join("both.zip"),
            zip::CompressionMethod::Stored,
            &[("game.iso", b"iso"), ("readme.chd", b"chd")],
        );

        let found = collect_input_entries(
            dir.path(),
            &InputScan {
                exts: &["iso"],
                member_exts: Some(&["iso", "chd"]),
                max_depth: None,
                skip_unpacked_twins: false,
            },
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(collected_paths(&found), vec![dir.path().join("both.zip")]);

        // With `member_exts: None` the pick considers the plain `exts` only,
        // so the keep rule never rejects what the pick chose.
        let none = collect_input_entries(
            dir.path(),
            &InputScan {
                exts: &["iso"],
                member_exts: None,
                max_depth: None,
                skip_unpacked_twins: false,
            },
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(collected_paths(&none), vec![dir.path().join("both.zip")]);
    }

    #[test]
    fn a_cancelled_tar_listing_stops_with_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let tar = dir.path().join("set.tar.gz");
        write_tar(&tar, true, &[("game.iso", b"iso"), ("b.iso", b"iso")]);
        let cancel = CancelToken::new();
        cancel.cancel();
        let err = list_members_with(&tar, &cancel).unwrap_err();
        assert!(crate::util::Cancelled::in_chain(&err));
        assert_eq!(list_members(&tar).unwrap().len(), 2);
    }

    /// The walked paths of a [`collect_inputs`] result.
    fn collected_paths(inputs: &[CollectedInput]) -> Vec<PathBuf> {
        inputs.iter().map(|input| input.path.clone()).collect()
    }

    #[test]
    fn member_pick_prefers_a_sheet_over_its_tracks_and_ranks_md_last() {
        let dir = tempfile::tempdir().unwrap();
        // A 2048-byte data track named like a disc image sorts before the
        // sheet; the sheet must still win.
        let gdi = b"2\n1 0 4 2048 track01.iso 0\n2 450 0 2352 track02.raw 0\n";
        let set = dir.path().join("set.zip");
        write_zip(
            &set,
            zip::CompressionMethod::Stored,
            &[
                ("track01.iso", b"track"),
                ("track02.raw", b"audio"),
                ("zombie.gdi", gdi.as_slice()),
            ],
        );
        let selection = probe_archive(&set, &["iso", "cue", "gdi"], &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(selection.member_name(), "zombie.gdi");

        // A `.chd` beside a cue sheet still wins by name, as it did before
        // sheets ranked first for tracks.
        let mixed = dir.path().join("mixed.zip");
        write_zip(
            &mixed,
            zip::CompressionMethod::Stored,
            &[("Game.chd", b"chd"), ("Game.cue", b"cue")],
        );
        let all = ["chd", "cue", "iso"];
        let selection = probe_archive(&mixed, &all, &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(selection.member_name(), "Game.chd");

        // A readme must not beat a ROM through the Mega Drive extension.
        let rom = dir.path().join("rom.zip");
        write_zip(
            &rom,
            zip::CompressionMethod::Stored,
            &[("README.md", b"notes"), ("zelda.nes", b"rom")],
        );
        let selection = probe_archive(&rom, &["md", "nes"], &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(selection.member_name(), "zelda.nes");
        // With nothing else, the md member is still the pick.
        let only = dir.path().join("only.zip");
        write_zip(
            &only,
            zip::CompressionMethod::Stored,
            &[("sonic.md", b"rom")],
        );
        let selection = probe_archive(&only, &["md", "nes"], &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(selection.member_name(), "sonic.md");
    }

    #[test]
    fn resolve_for_hash_stages_a_matching_member_and_skips_plain_files() {
        let dir = tempfile::tempdir().unwrap();
        write_zip(
            &dir.path().join("docs.zip"),
            zip::CompressionMethod::Stored,
            &[("readme.txt", b"x")],
        );
        write_zip(
            &dir.path().join("game.zip"),
            zip::CompressionMethod::Stored,
            &[("readme.txt", b"x"), ("game.iso", b"iso")],
        );
        std::fs::write(dir.path().join("broken.zip"), b"not an archive").unwrap();
        let plain = dir.path().join("game.iso");
        std::fs::write(&plain, b"iso").unwrap();

        // No matching member, and an archive that cannot be listed: the
        // archive bytes themselves are the input.
        assert!(
            resolve_for_hash(&dir.path().join("docs.zip"), &["iso"], &CancelToken::new())
                .unwrap()
                .is_none()
        );
        assert!(
            resolve_for_hash(
                &dir.path().join("broken.zip"),
                &["iso"],
                &CancelToken::new()
            )
            .unwrap()
            .is_none()
        );

        let resolved =
            resolve_for_hash(&dir.path().join("game.zip"), &["iso"], &CancelToken::new())
                .unwrap()
                .unwrap();
        assert_eq!(
            resolved.path().file_name(),
            Some(std::ffi::OsStr::new("game.iso"))
        );
        assert_ne!(resolved.path(), dir.path().join("game.zip"));

        let passthrough = resolve_for_hash(&plain, &["iso"], &CancelToken::new()).unwrap();
        assert!(passthrough.is_none());
    }

    #[test]
    fn a_cancelled_token_stops_staging_a_zip_tar_or_7z_member() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("set.zip");
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[("game.iso", b"iso")],
        );
        let tar = dir.path().join("set.tar");
        write_tar(&tar, false, &[("game.iso", b"iso")]);
        let sevenz = dir.path().join("set.7z");
        write_7z(&sevenz, &[("game.iso", b"iso")]);
        let targz = dir.path().join("set.tar.gz");
        write_tar(&targz, true, &[("game.iso", b"iso")]);
        let rar = dir.path().join("set.rar");
        std::fs::write(&rar, RAR_FIXTURE).unwrap();

        let cancel = CancelToken::new();
        cancel.cancel();
        for path in [&zip, &tar, &sevenz, &targz, &rar] {
            let selection = probe_selection(path, &["iso"], false, &CancelToken::new()).unwrap();
            let err = resolve_input_with_selection(path, &["iso"], Some(selection), &cancel)
                .err()
                .unwrap_or_else(|| panic!("{} staged despite the cancel", path.display()));
            assert!(crate::util::Cancelled::in_chain(&err), "{}", path.display());
        }
    }

    /// An endless member that cancels on its first read.
    struct CancelsOnFirstRead {
        cancel: CancelToken,
    }

    impl std::io::Read for CancelsOnFirstRead {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.cancel.cancel();
            buf.fill(0xAB);
            Ok(buf.len())
        }
    }

    #[test]
    fn copy_member_stops_mid_member_when_cancelled() {
        const DECLARED: u64 = 64 << 20;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("member.bin");
        let cancel = CancelToken::new();
        let mut reader = CancelsOnFirstRead {
            cancel: cancel.clone(),
        };

        let err = copy_member(&mut reader, &out, DECLARED, u64::MAX, &cancel).unwrap_err();

        assert!(
            err.get_ref()
                .is_some_and(|inner| inner.is::<crate::util::Cancelled>()),
            "{err:?}"
        );
        // io::copy retries Interrupted forever.
        assert_ne!(err.kind(), std::io::ErrorKind::Interrupted);
        assert!(std::fs::metadata(&out).unwrap().len() < DECLARED);
    }

    #[test]
    fn resolve_for_hash_propagates_a_cancel_instead_of_hashing_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("game.zip");
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[("game.iso", b"iso")],
        );
        let cancel = CancelToken::new();
        cancel.cancel();

        let err = resolve_for_hash(&zip, &["iso"], &cancel)
            .expect_err("a cancelled run must not resolve");
        assert!(crate::util::Cancelled::in_chain(&err));
    }

    #[test]
    fn strip_archive_ext_keeps_case_and_survives_multibyte_names() {
        for (name, expected) in [
            ("Game.ISO.zip", "Game.ISO"),
            ("Game.TAR.GZ", "Game"),
            ("Game.tgz", "Game"),
            ("Pok\u{e9}mon.7z", "Pok\u{e9}mon"),
            (
                "\u{30dd}\u{30b1}\u{30e2}\u{30f3}.7z",
                "\u{30dd}\u{30b1}\u{30e2}\u{30f3}",
            ),
            (
                "\u{30dd}\u{30b1}\u{30e2}\u{30f3}",
                "\u{30dd}\u{30b1}\u{30e2}\u{30f3}",
            ),
            ("log.gz", "log.gz"),
            ("game.iso", "game.iso"),
        ] {
            assert_eq!(strip_archive_ext(OsStr::new(name)), expected, "{name}");
        }
        // Every archive extension the walker recognizes strips, bar a bare `.gz`.
        for ext in ARCHIVE_EXTS.iter().filter(|ext| **ext != "gz") {
            assert_eq!(
                strip_archive_ext(OsStr::new(&format!("a.{ext}"))),
                "a",
                "{ext}"
            );
        }
    }

    #[test]
    fn rar_continuation_volumes_are_recognized_by_name() {
        for (name, expected) in [
            ("set.part2.rar", true),
            ("set.part10.rar", true),
            ("set.PART02.rar", true),
            ("Game.Part2.rar", true),
            ("set.part1.rar", false),
            ("set.part01.rar", false),
            ("set.rar", false),
            ("part2.rar", false),
            ("set.part2.zip", false),
        ] {
            assert_eq!(is_rar_continuation(Path::new(name)), expected, "{name}");
        }
    }

    #[test]
    fn zip_codec_round_trip_extraction() {
        for method in [
            zip::CompressionMethod::Stored,
            zip::CompressionMethod::Deflated,
            zip::CompressionMethod::Bzip2,
            zip::CompressionMethod::Zstd,
            zip::CompressionMethod::Xz,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let zip = dir.path().join("g.zip");
            write_zip(&zip, method, &[("game.iso", b"codec-payload")]);
            let resolved = resolve_input(&zip, &["iso"], &CancelToken::new()).unwrap();
            assert_eq!(
                std::fs::read(resolved.path()).unwrap(),
                b"codec-payload",
                "{method:?}"
            );
        }
    }

    #[test]
    fn tar_round_trip_extraction() {
        let dir = tempfile::tempdir().unwrap();
        let tar = dir.path().join("g.tar");
        write_tar(&tar, false, &[("game.chd", b"chd-data")]);
        let resolved = resolve_input(&tar, &["chd"], &CancelToken::new()).unwrap();
        assert_eq!(std::fs::read(resolved.path()).unwrap(), b"chd-data");
    }

    /// A member whose decoder produces more bytes than the size its archive
    /// declares must fail staging and leave nothing larger than the declared
    /// size behind.
    #[test]
    fn zip_member_decoding_past_its_declared_size_fails_to_stage() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("g.zip");
        let payload = b"deflate-payload-longer-than-declared-bytes";
        write_zip(
            &zip,
            zip::CompressionMethod::Deflated,
            &[("game.iso", payload)],
        );

        // Shrink the declared uncompressed size in the local file header and
        // in the central directory entry, keeping the CRC.
        let declared = u32::try_from(payload.len() / 2).unwrap();
        let mut raw = std::fs::read(&zip).unwrap();
        let mut patched = 0;
        let mut scan = 0;
        while scan + 4 <= raw.len() {
            match u32::from_le_bytes(raw[scan..scan + 4].try_into().unwrap()) {
                0x0403_4b50 if patched & 1 == 0 => {
                    raw[scan + 22..scan + 26].copy_from_slice(&declared.to_le_bytes());
                    patched |= 1;
                }
                0x0201_4b50 if patched & 2 == 0 => {
                    raw[scan + 24..scan + 28].copy_from_slice(&declared.to_le_bytes());
                    patched |= 2;
                }
                _ => {}
            }
            scan += 1;
        }
        assert_eq!(patched, 3);
        std::fs::write(&zip, raw).unwrap();

        // The listing now reports the patched declared size.
        assert_eq!(list_members(&zip).unwrap()[0].size, declared as u64);

        let staging = tempfile::tempdir().unwrap();
        let err = extract_one(
            &zip,
            ArchiveKind::Zip,
            "game.iso",
            0,
            staging.path(),
            declared as u64,
            &CancelToken::new(),
        )
        .unwrap_err();
        assert_eq!(
            err.downcast_ref::<std::io::Error>()
                .map(std::io::Error::kind),
            Some(std::io::ErrorKind::InvalidData),
            "{err}"
        );
        assert!(
            std::fs::read_dir(staging.path()).unwrap().next().is_none(),
            "a leftover file stayed in the staging dir"
        );
    }

    /// Two tar members whose raw names differ only in a non-UTF-8 byte share
    /// one lossy display name; the selection index, not the name, decides
    /// which entry's bytes are extracted.
    #[cfg(unix)]
    #[test]
    fn tar_selects_by_index_when_lossy_names_collide() {
        let dir = tempfile::tempdir().unwrap();
        let tar = dir.path().join("collide.tar");
        write_tar_raw_names(
            &tar,
            &[
                (b"z.iso", b"unselected"),
                (b".DS_Store", b"junk"),
                (b"game\xff.iso", b"first"),
                (b"game\xfe.iso", b"second"),
            ],
        );
        let members = list_members(&tar).unwrap();
        assert_eq!(members.len(), 3);
        assert_eq!(members[0].name, "z.iso");
        assert_eq!(members[1].name, members[2].name);
        let selection = ArchiveSelection {
            members,
            member_index: 2,
            candidates: 3,
        };
        let resolved =
            resolve_input_with_selection(&tar, &["iso"], Some(selection), &CancelToken::new())
                .unwrap();
        assert_eq!(std::fs::read(resolved.path()).unwrap(), b"second");
    }

    #[test]
    fn tar_rejects_member_name_changes_after_probe() {
        for gz in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(if gz { "g.tar.gz" } else { "g.tar" });
            write_tar(&path, gz, &[("game.iso", b"original")]);
            let selection = probe_archive(&path, &["iso"], &CancelToken::new())
                .unwrap()
                .unwrap();
            write_tar(&path, gz, &[("other.iso", b"replacement")]);
            let err =
                resolve_input_with_selection(&path, &["iso"], Some(selection), &CancelToken::new())
                    .unwrap_err()
                    .to_string();
            assert!(err.contains("expected game.iso, found other.iso"), "{err}");
        }
    }

    #[test]
    fn targz_detection_and_extraction() {
        let dir = tempfile::tempdir().unwrap();
        let targz = dir.path().join("g.tar.gz");
        write_tar(&targz, true, &[("game.iso", b"gz-payload")]);
        assert!(is_archive_path(&targz));
        let resolved = resolve_input(&targz, &["iso"], &CancelToken::new()).unwrap();
        assert_eq!(std::fs::read(resolved.path()).unwrap(), b"gz-payload");
    }

    #[test]
    fn sevenz_round_trip_extraction() {
        let dir = tempfile::tempdir().unwrap();
        let sz = dir.path().join("g.7z");
        write_7z(&sz, &[("junk.txt", b"x"), ("game.iso", b"seven-payload")]);
        let members = list_members(&sz).unwrap();
        assert!(members.iter().any(|m| m.name == "game.iso"));
        let resolved = resolve_input(&sz, &["iso"], &CancelToken::new()).unwrap();
        assert_eq!(std::fs::read(resolved.path()).unwrap(), b"seven-payload");
    }

    /// One solid block hands every member a reader over the same decoded
    /// stream, so staging a member that is not first must drain the ones
    /// before it.
    #[test]
    fn sevenz_solid_block_stages_a_member_that_is_not_first() {
        let dir = tempfile::tempdir().unwrap();
        let sz = dir.path().join("solid.7z");
        write_7z_solid(
            &sz,
            &[
                ("readme.txt", b"first member bytes"),
                ("game.iso", b"second member payload"),
            ],
        );
        let (archive, _) = crate::util::sevenz_guard::open(&sz).unwrap();
        assert_eq!(archive.blocks.len(), 1);
        let resolved = resolve_input(&sz, &["iso"], &CancelToken::new()).unwrap();
        assert_eq!(
            std::fs::read(resolved.path()).unwrap(),
            b"second member payload"
        );
    }

    #[test]
    fn sevenz_solid_tracks_stage_together_with_a_sheet_last() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disc.7z");
        let cue = b"FILE \"track01.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\nFILE \"track02.bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n";
        write_7z_solid(
            &path,
            &[
                ("track01.bin", b"first track bytes"),
                ("unrelated.bin", b"drained but not staged"),
                ("track02.bin", b"second track bytes"),
                ("game.cue", cue),
            ],
        );
        let (archive, _) = crate::util::sevenz_guard::open(&path).unwrap();
        assert_eq!(archive.blocks.len(), 1);
        let resolved = resolve_input(&path, &["cue"], &CancelToken::new()).unwrap();
        let staged = resolved.path().parent().unwrap();
        assert_eq!(std::fs::read(resolved.path()).unwrap(), cue);
        assert_eq!(
            std::fs::read(staged.join("track01.bin")).unwrap(),
            b"first track bytes"
        );
        assert_eq!(
            std::fs::read(staged.join("track02.bin")).unwrap(),
            b"second track bytes"
        );
        assert!(!staged.join("unrelated.bin").exists());
        assert_eq!(
            resolved.staged_bytes(),
            cue.len() as u64
                + b"first track bytes".len() as u64
                + b"second track bytes".len() as u64
        );
    }

    #[test]
    fn sevenz_grouped_staging_checks_declared_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disc.7z");
        write_7z_solid(&path, &[("one.bin", b"first"), ("two.bin", b"second")]);
        let mut members = list_members(&path).unwrap();
        members[1].size -= 1;
        let staged = tempfile::tempdir().unwrap();
        let err = extract_7z_members(
            &path,
            &members,
            &[0, 1],
            u64::MAX,
            staged.path(),
            &CancelToken::new(),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains(&format!(
                "member {} decodes past its declared {} bytes",
                members[1].name, members[1].size
            )),
            "{err}"
        );
        let staged_path = staged.path().to_path_buf();
        drop(staged);
        assert!(!staged_path.exists());
    }

    #[test]
    fn sevenz_grouped_staging_handles_empty_members_and_separate_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tracks.7z");
        write_7z(
            &path,
            &[
                ("empty.bin", b""),
                ("one.bin", b"first"),
                ("two.bin", b"second"),
            ],
        );
        let members = list_members(&path).unwrap();
        let staged = tempfile::tempdir().unwrap();
        extract_7z_members(
            &path,
            &members,
            &[0, 1, 2],
            u64::MAX,
            staged.path(),
            &CancelToken::new(),
        )
        .unwrap();
        assert!(
            std::fs::read(staged.path().join("empty.bin"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            std::fs::read(staged.path().join("one.bin")).unwrap(),
            b"first"
        );
        assert_eq!(
            std::fs::read(staged.path().join("two.bin")).unwrap(),
            b"second"
        );
    }

    /// Members pushed separately sit in their own blocks: corrupting the
    /// packed bytes of the member after the target must not stop staging
    /// the target, whose block is never built.
    #[test]
    fn sevenz_other_block_corruption_does_not_stop_staging() {
        let dir = tempfile::tempdir().unwrap();
        let sz = dir.path().join("twoblock.7z");
        write_7z(
            &sz,
            &[("game.iso", b"iso-payload"), ("zz.txt", b"second block")],
        );
        let (archive, _) = crate::util::sevenz_guard::open(&sz).unwrap();
        assert_eq!(archive.blocks.len(), 2);
        let mut raw = std::fs::read(&sz).unwrap();
        let packed_end =
            (32 + archive.pack_pos()) as usize + archive.pack_sizes().iter().sum::<u64>() as usize;
        // The last packed byte belongs to the last block, the one behind
        // the target.
        raw[packed_end - 1] ^= 0xFF;
        std::fs::write(&sz, raw).unwrap();
        let resolved = resolve_input(&sz, &["iso"], &CancelToken::new()).unwrap();
        assert_eq!(std::fs::read(resolved.path()).unwrap(), b"iso-payload");
    }

    #[test]
    fn rejects_traversal_member_names_in_zip() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("evil.zip");
        // A parent-traversing name is dropped by enclosed_name.
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[("../escape.iso", b"nope"), ("ok.iso", b"good")],
        );
        let members = list_members(&zip).unwrap();
        assert!(members.iter().all(|m| !m.name.contains("..")));
        let resolved = resolve_input(&zip, &["iso"], &CancelToken::new()).unwrap();
        assert_eq!(std::fs::read(resolved.path()).unwrap(), b"good");
    }

    /// A RAR5 archive holding `game.iso` (`rar-payload`) and `readme.txt`
    /// (`hi`), stored uncompressed. Embedded because rar cannot be produced
    /// at test time: no permissively licensed encoder exists.
    const RAR_FIXTURE: &[u8] = &[
        82, 97, 114, 33, 26, 7, 1, 0, 51, 146, 181, 229, 10, 1, 5, 6, 0, 5, 1, 1, 128, 128, 0, 73,
        41, 127, 148, 36, 2, 3, 11, 139, 0, 4, 139, 0, 32, 47, 28, 138, 144, 128, 0, 0, 8, 103, 97,
        109, 101, 46, 105, 115, 111, 10, 3, 2, 233, 77, 17, 63, 141, 12, 221, 1, 114, 97, 114, 45,
        112, 97, 121, 108, 111, 97, 100, 108, 5, 180, 188, 38, 2, 3, 11, 130, 0, 4, 130, 0, 32,
        172, 42, 147, 216, 128, 0, 0, 10, 114, 101, 97, 100, 109, 101, 46, 116, 120, 116, 10, 3, 2,
        52, 117, 17, 63, 141, 12, 221, 1, 104, 105, 29, 119, 86, 81, 3, 5, 4, 0,
    ];

    #[test]
    fn rar_lists_and_extracts() {
        let dir = tempfile::tempdir().unwrap();
        let rar = dir.path().join("g.rar");
        std::fs::write(&rar, RAR_FIXTURE).unwrap();
        let members = list_members(&rar).unwrap();
        let names: Vec<&str> = members.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["game.iso", "readme.txt"]);
        let resolved = resolve_input(&rar, &["iso"], &CancelToken::new()).unwrap();
        assert_eq!(std::fs::read(resolved.path()).unwrap(), b"rar-payload");
        assert_eq!(resolved.output_basis(), dir.path().join("game.iso"));
    }

    /// unrar cannot stop inside a member, so one over the limit is left out
    /// and the rest still extract.
    #[test]
    fn extract_flat_leaves_out_a_rar_member_over_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let rar = dir.path().join("g.rar");
        std::fs::write(&rar, RAR_FIXTURE).unwrap();
        let cancel = CancelToken::new();
        let members = list_members_with(&rar, &cancel).unwrap();
        let staged = extract_flat(&rar, &members, &[0, 1], 4, &cancel).unwrap();
        assert!(!staged.path().join("game.iso").exists());
        assert_eq!(
            std::fs::read(staged.path().join("readme.txt")).unwrap(),
            b"hi"
        );
    }

    #[test]
    fn sevenz_rejects_member_name_mismatch_at_selected_index() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.7z");
        write_7z(&path, &[("game.iso", b"payload")]);
        let mut selection = probe_archive(&path, &["iso"], &CancelToken::new())
            .unwrap()
            .unwrap();
        selection.members[selection.member_index].name = "other.iso".into();
        let err =
            resolve_input_with_selection(&path, &["iso"], Some(selection), &CancelToken::new())
                .unwrap_err()
                .to_string();
        assert!(
            err.contains("other.iso") && err.contains("game.iso"),
            "{err}"
        );
    }

    #[test]
    fn rar_rejects_member_name_mismatch_at_selected_index() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.rar");
        std::fs::write(&path, RAR_FIXTURE).unwrap();
        let mut selection = probe_archive(&path, &["iso"], &CancelToken::new())
            .unwrap()
            .unwrap();
        selection.members[selection.member_index].name = "other.iso".into();
        let err =
            resolve_input_with_selection(&path, &["iso"], Some(selection), &CancelToken::new())
                .unwrap_err()
                .to_string();
        assert!(err.contains("expected other.iso, found game.iso"), "{err}");
    }

    #[test]
    fn bare_gzip_reports_unsupported() {
        let dir = tempfile::tempdir().unwrap();
        let gz = dir.path().join("game.iso.gz");
        std::fs::write(&gz, b"\x1f\x8b\x08\x00").unwrap();
        let err = resolve_input(&gz, &["iso"], &CancelToken::new())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("gzip archives without a tar container"),
            "{err}"
        );
    }

    #[test]
    fn no_match_is_hard_error_as_direct_input() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("docs.zip");
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[("readme.txt", b"x")],
        );
        assert!(resolve_input(&zip, &["iso"], &CancelToken::new()).is_err());
    }

    #[test]
    fn multi_match_uses_first_sorted() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("multi.zip");
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[("b.iso", b"second"), ("a.iso", b"first")],
        );
        let members = list_members(&zip).unwrap();
        assert_eq!(members[0].name, "b.iso");
        assert_eq!(members[1].name, "a.iso");
        let resolved = resolve_input(&zip, &["iso"], &CancelToken::new()).unwrap();
        assert_eq!(resolved.path().file_name().unwrap(), "a.iso");
        assert_eq!(std::fs::read(resolved.path()).unwrap(), b"first");
    }

    #[test]
    fn cue_pulls_referenced_bin_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("disc.zip");
        let cue = b"FILE \"disc.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n";
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[
                ("disc.cue", cue.as_slice()),
                ("disc.bin", b"bin-track-bytes"),
                ("unrelated.bin", b"other"),
            ],
        );
        let resolved = resolve_input(&zip, &["cue"], &CancelToken::new()).unwrap();
        let dir = resolved.path().parent().unwrap();
        assert_eq!(
            std::fs::read(dir.join("disc.bin")).unwrap(),
            b"bin-track-bytes"
        );
        // Only referenced bins are pulled, not every bin in the archive.
        assert!(!dir.join("unrelated.bin").exists());
    }

    #[test]
    fn gdi_pulls_referenced_track_files() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("disc.zip");
        let gdi = b"2\n1 0 4 2352 track01.bin 0\n2 4500 0 2352 track02.raw 0\n";
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[
                ("game.gdi", gdi.as_slice()),
                ("track01.bin", b"first-track"),
                ("track02.raw", b"second-track"),
                ("unrelated.bin", b"other"),
            ],
        );
        let resolved = resolve_input(&zip, &["gdi"], &CancelToken::new()).unwrap();
        assert_eq!(resolved.path().file_name().unwrap(), "game.gdi");
        let dir = resolved.path().parent().unwrap();
        assert_eq!(
            std::fs::read(dir.join("track01.bin")).unwrap(),
            b"first-track"
        );
        assert_eq!(
            std::fs::read(dir.join("track02.raw")).unwrap(),
            b"second-track"
        );
        // Only referenced tracks are pulled, not every file in the archive.
        assert!(!dir.join("unrelated.bin").exists());
    }

    #[test]
    fn cue_rejects_ambiguous_referenced_basenames() {
        let cue = b"FILE \"Track 01.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n";
        for names in [
            ["Disc 1/Track 01.bin", "Disc 2/Track 01.bin"],
            ["Disc 1/Track 01.bin", "Disc 2/TRACK 01.BIN"],
        ] {
            for extension in ["zip", "tar"] {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join(format!("disc.{extension}"));
                let entries: &[(&str, &[u8])] = &[
                    ("disc.cue", cue),
                    (names[0], b"first"),
                    (names[1], b"second"),
                ];
                if extension == "zip" {
                    write_zip(&path, zip::CompressionMethod::Stored, entries);
                } else {
                    write_tar(&path, false, entries);
                }
                let err = resolve_input(&path, &["cue"], &CancelToken::new())
                    .unwrap_err()
                    .to_string();
                assert!(
                    err.contains("referenced archive basename track 01.bin appears multiple times"),
                    "{err}"
                );
            }
        }
    }

    #[test]
    fn cue_resolves_track_references_within_its_own_disc_folder() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("multi.zip");
        let cue = b"FILE \"Track 01.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n";
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[
                ("Disc 1/game.cue", cue.as_slice()),
                ("Disc 1/Track 01.bin", b"first-disc"),
                ("Disc 2/game.cue", cue.as_slice()),
                ("Disc 2/Track 01.bin", b"second-disc"),
            ],
        );
        let resolved = resolve_input(&zip, &["cue"], &CancelToken::new()).unwrap();
        // The first sorted cue is Disc 1's, and its track resolves inside
        // Disc 1 even though Disc 2 repeats the basename.
        assert_eq!(resolved.output_basis().file_name().unwrap(), "game.cue");
        assert_eq!(
            std::fs::read(resolved.path().parent().unwrap().join("Track 01.bin")).unwrap(),
            b"first-disc"
        );
    }

    #[test]
    fn plain_file_passes_through() {
        let dir = tempfile::tempdir().unwrap();
        let iso = dir.path().join("game.iso");
        std::fs::write(&iso, b"x").unwrap();
        let resolved = resolve_input(&iso, &["iso"], &CancelToken::new()).unwrap();
        assert_eq!(resolved.path(), iso);
        assert_eq!(resolved.output_basis(), iso);
    }

    #[test]
    fn probed_selection_stages_without_changing_selected_output_basis() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("bundle.zip");
        write_zip(
            &zip,
            zip::CompressionMethod::Stored,
            &[("b.iso", b"second"), ("a.iso", b"first")],
        );
        let selection = probe_archive(&zip, &["iso"], &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(
            selection.output_basis(&zip).unwrap(),
            dir.path().join("a.iso")
        );
        let resolved =
            resolve_input_with_selection(&zip, &["iso"], Some(selection), &CancelToken::new())
                .unwrap();
        assert_eq!(std::fs::read(resolved.path()).unwrap(), b"first");
        assert_eq!(resolved.output_basis(), dir.path().join("a.iso"));
    }

    #[test]
    fn tar_cue_extracts_only_referenced_regular_track() {
        let dir = tempfile::tempdir().unwrap();
        let tar = dir.path().join("disc.tar");
        let cue = b"FILE \"tracks/one.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n";
        write_tar(
            &tar,
            false,
            &[
                ("disc.cue", cue.as_slice()),
                ("tracks/one.bin", b"track"),
                ("other.bin", b"unreferenced"),
            ],
        );
        let resolved = resolve_input(&tar, &["cue"], &CancelToken::new()).unwrap();
        let staged = resolved.path().parent().unwrap();
        assert_eq!(std::fs::read(staged.join("one.bin")).unwrap(), b"track");
        assert!(!staged.join("other.bin").exists());
    }

    #[test]
    fn cue_sidecar_preflight_counts_only_referenced_regular_entries() {
        let members = vec![
            ArchiveMember {
                name: "disc.cue".into(),
                size: 32,
            },
            ArchiveMember {
                name: "tracks/one.bin".into(),
                size: 100,
            },
            ArchiveMember {
                name: "two.bin".into(),
                size: 200,
            },
            ArchiveMember {
                name: "unrelated.bin".into(),
                size: u64::MAX,
            },
        ];
        let wanted = HashSet::from(["one.bin".to_string(), "two.bin".to_string()]);
        let tracks =
            cue_sidecar_members(Path::new("a.rar"), &members, "disc.cue", &wanted).unwrap();
        assert_eq!(tracks, [1, 2]);
        let required = tracks
            .iter()
            .try_fold(members[0].size, |sum, &index| {
                sum.checked_add(members[index].size)
            })
            .unwrap();
        assert_eq!(required, 332);
        assert!(
            space_shortfall(
                required + DEFAULT_SPACE_HEADROOM - 1,
                required,
                DEFAULT_SPACE_HEADROOM
            )
            .is_some()
        );
    }
    /// A tar carrying a pax global header (what `git archive` writes) beside
    /// one ROM holds one entry: the metadata header is no file the archive's
    /// removal would destroy.
    #[test]
    fn a_pax_global_header_is_not_an_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rom.tar");
        let mut builder = tar::Builder::new(File::create(&path).unwrap());
        let global = b"52 comment=abcdef0123456789abcdef0123456789abcdef01\n";
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(tar::EntryType::XGlobalHeader);
        header.set_size(global.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "pax_global_header", &global[..])
            .unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_size(4);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "Game.gba", &b"rom!"[..])
            .unwrap();
        builder.into_inner().unwrap();
        assert_eq!(entry_count(&path).unwrap(), 1);
    }

    /// An archive goes with its conversion only when the conversion read
    /// every entry: the picked member plus the tracks its sheet names. OS
    /// junk does not count; an unused file or a nested archive does.
    #[test]
    fn uses_every_entry_counts_the_member_and_its_sheet_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let cue =
            b"FILE \"Game (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n";
        type Entries<'a> = &'a [(&'a str, &'a [u8])];
        let cases: [(&str, Entries, bool); 5] = [
            ("iso", &[("Game.iso", b"iso")], true),
            (
                "junk",
                &[
                    ("Game.iso", b"iso"),
                    ("__MACOSX/._Game.iso", b"junk"),
                    (".DS_Store", b"junk"),
                ],
                true,
            ),
            (
                "set",
                &[("Game.cue", cue), ("Game (Track 1).bin", b"bin")],
                true,
            ),
            (
                "readme",
                &[("Game.iso", b"iso"), ("readme.txt", b"hi")],
                false,
            ),
            (
                "nested",
                &[("Game.iso", b"iso"), ("more.zip", b"zip")],
                false,
            ),
        ];
        for (name, entries, expected) in cases {
            let path = dir.path().join(format!("{name}.zip"));
            write_zip(&path, zip::CompressionMethod::Stored, entries);
            assert_eq!(
                uses_every_entry(&path, &["iso", "cue"], &cancel).unwrap(),
                expected,
                "{name}"
            );
        }
    }

    /// The picked entries of one folder land side by side under their
    /// basenames, and nothing else is extracted.
    #[test]
    fn extract_flat_writes_the_picked_entries_side_by_side() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let entries: &[(&str, &[u8])] = &[
            ("Title/tmd", b"tmd bytes"),
            ("Other/readme.txt", b"readme"),
            ("Title/00000000", b"content"),
        ];
        let zip = dir.path().join("t.zip");
        write_zip(&zip, zip::CompressionMethod::Deflated, entries);
        let tar = dir.path().join("t.tar.gz");
        write_tar(&tar, true, entries);
        for path in [zip, tar] {
            let members = list_members_with(&path, &cancel).unwrap();
            let staged = extract_flat(&path, &members, &[0, 2], u64::MAX, &cancel).unwrap();
            let mut names: Vec<_> = std::fs::read_dir(staged.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            assert_eq!(names, ["00000000", "tmd"], "{}", path.display());
            assert_eq!(
                std::fs::read(staged.path().join("tmd")).unwrap(),
                b"tmd bytes"
            );
            assert_eq!(
                std::fs::read(staged.path().join("00000000")).unwrap(),
                b"content"
            );
        }
    }

    /// A rooted or escaping name is refused before anything is read, and
    /// two entries sharing a basename are refused instead of one silently
    /// replacing the other.
    #[test]
    fn extract_flat_refuses_rooted_escaping_and_clashing_names() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let path = dir.path().join("t.zip");
        write_zip(
            &path,
            zip::CompressionMethod::Stored,
            &[("A/tmd", b"a"), ("B/tmd", b"b")],
        );
        for name in ["../tmd", "Title/../../tmd", "/abs/tmd", "\\abs\\tmd"] {
            let members = [ArchiveMember {
                name: name.to_string(),
                size: 1,
            }];
            assert!(
                extract_flat(&path, &members, &[0], u64::MAX, &cancel).is_err(),
                "{name}"
            );
        }
        let members = list_members_with(&path, &cancel).unwrap();
        assert!(extract_flat(&path, &members, &[0, 1], u64::MAX, &cancel).is_err());
    }

    /// Each entry stops at the limit, and in a solid 7z the entry after a
    /// cut one still reads its own bytes.
    #[test]
    fn extract_flat_stops_each_member_at_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let content: Vec<u8> = (0u32..64 << 10).map(|i| (i % 251) as u8).collect();
        let entries: &[(&str, &[u8])] = &[("T/00000000", &content), ("T/tmd", b"tmd")];
        let zip = dir.path().join("t.zip");
        write_zip(&zip, zip::CompressionMethod::Deflated, entries);
        let tar = dir.path().join("t.tar.gz");
        write_tar(&tar, true, entries);
        let sevenz = dir.path().join("t.7z");
        write_7z_solid(&sevenz, entries);
        for path in [zip, tar, sevenz] {
            let members = list_members_with(&path, &cancel).unwrap();
            let staged = extract_flat(&path, &members, &[0, 1], 4096, &cancel).unwrap();
            assert_eq!(
                std::fs::read(staged.path().join("00000000")).unwrap(),
                &content[..4096],
                "{}",
                path.display()
            );
            assert_eq!(
                std::fs::read(staged.path().join("tmd")).unwrap(),
                b"tmd",
                "{}",
                path.display()
            );
        }
    }

    /// Only the bytes under the limit must fit on the temp volume, whatever
    /// size the archive declares.
    #[test]
    fn extract_flat_checks_space_for_the_limited_bytes_only() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let content = vec![0x5A; 8 << 10];
        let path = dir.path().join("t.zip");
        write_zip(
            &path,
            zip::CompressionMethod::Deflated,
            &[("T/00000000", &content)],
        );
        let mut members = list_members_with(&path, &cancel).unwrap();
        members[0].size = 1 << 50;
        let staged = extract_flat(&path, &members, &[0], 4096, &cancel).unwrap();
        assert_eq!(
            std::fs::read(staged.path().join("00000000")).unwrap(),
            &content[..4096]
        );
        assert_eq!(staged.staged_bytes(), 4096);
    }

    #[test]
    fn a_first_rar_volume_owns_the_volumes_the_reader_opens_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let volumes: Vec<PathBuf> = ["set.part01.rar", "set.part02.rar", "set.part03.rar"]
            .iter()
            .map(|name| dir.path().join(name))
            .collect();
        for path in volumes.iter().chain([&dir.path().join("set.part05.rar")]) {
            std::fs::write(path, b"x").unwrap();
        }
        assert_eq!(rar_volumes(&volumes[0]), volumes);
        assert_eq!(rar_volumes(&volumes[1]), std::slice::from_ref(&volumes[1]));

        let plain = dir.path().join("old.rar");
        std::fs::write(&plain, b"x").unwrap();
        assert_eq!(rar_volumes(&plain), std::slice::from_ref(&plain));
        assert!(!has_old_rar_volumes(&plain));
        std::fs::write(dir.path().join("old.r00"), b"x").unwrap();
        assert!(has_old_rar_volumes(&plain));
        assert!(!has_old_rar_volumes(&volumes[0]));
    }
}
