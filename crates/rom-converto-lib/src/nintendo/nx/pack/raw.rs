//! RAW dump folders: decrypted ExeFS/RomFS trees on disk. [`scan`] reads
//! the bare layout (`exefs/`, `romfs/` at the root) or the structured one
//! (`base/`, `updates/<version>/`, `dlc/<add-on id>/<version>/`, with
//! `program<N>/` Edition programs inside a base or update), and [`write`]
//! writes a set back in the structured layout. `control.nacp` and
//! `icon_<Language>.dat` beside `exefs/` are metadata, not tree files;
//! `.listing` files are skipped and symlinks are not followed.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::model::{
    FileSource, Metadata, Package, PackageKind, PackageSet, expect_end, npdm_platform,
};
use crate::info::Image;
use crate::nintendo::nup::TreeNode;
use crate::nintendo::nup::info::NupPackageInfo;
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::models::nacp::{Nacp, NacpLanguage};
use crate::nintendo::nx::models::npdm::{MAX_NPDM_SIZE, NSO_BUILD_ID_END, Npdm, nso_build_id};
use crate::nintendo::nxar::info::{archive_control, icon_image};
use crate::util::fs::is_os_junk_file;
use crate::util::{CancelToken, Cancelled, ProgressReporter, is_safe_dirent_name};

/// Files and folders one dump may hold.
const MAX_NODES: usize = 1_000_000;
const NACP_SIZE: u64 = 0x4000;
/// Larger `icon_*.dat` files are kept as plain files.
const MAX_ICON_SIZE: u64 = 16 << 20;
/// FTP listing artifact some dump tools leave in every folder.
const LISTING: &str = ".listing";
const CHUNK: u64 = 4 << 20;

/// One package folder as found on disk.
#[derive(Default)]
struct Folder {
    path: PathBuf,
    tree: Vec<(TreeNode, Option<FileSource>)>,
    nacp: Option<Vec<u8>>,
    icons: Vec<(NacpLanguage, Vec<u8>)>,
    programs: Vec<(u8, Folder)>,
}

impl Folder {
    fn is_empty(&self) -> bool {
        !self.tree.iter().any(|(node, _)| node.size.is_some())
            && self.nacp.is_none()
            && self.icons.is_empty()
            && self.programs.iter().all(|(_, p)| p.is_empty())
    }

    /// Refuses a folder whose files all sit outside `exefs/`, `romfs/`
    /// and `program<N>/`, such as one holding containers or archives. OS
    /// junk does not count, so a metadata-only folder (an overlay update
    /// without changed files) still passes.
    fn check_trees(&self) -> NxResult<()> {
        let mut files = self
            .tree
            .iter()
            .filter(|(node, _)| node.size.is_some())
            .map(|(node, _)| node.path.as_str());
        let in_tree = |path: &str| {
            path.split_once('/')
                .is_some_and(|(root, _)| is_tree_folder(root))
        };
        if !self.programs.is_empty() || files.clone().any(in_tree) {
            return Ok(());
        }
        let stray = files.find(|path| !is_os_junk_file(path.rsplit('/').next().unwrap_or(path)));
        match stray {
            Some(path) => Err(NxError::UnsupportedPackInput(format!(
                "{} holds {path} but no exefs, romfs or program<N> folder",
                self.path.display()
            ))),
            None => Ok(()),
        }
    }

    /// The RAW path of tree file `path`, if the tree holds it.
    fn file(&self, path: &str) -> Option<(&Path, u64)> {
        self.tree
            .iter()
            .find_map(|(node, src)| match (src, node.size) {
                (Some(FileSource::Raw(raw)), Some(size)) if node.path == path => {
                    Some((raw.as_path(), size))
                }
                _ => None,
            })
    }
}

struct Scanner<'a> {
    nodes: usize,
    warnings: &'a mut Vec<String>,
    /// Every NPDM of a base or update program that parsed.
    npdms: Vec<Npdm>,
}

/// Reads the RAW dump at `root` into a package set. Updates of a dump
/// without a (non-empty) base are standalone.
///
/// # Errors
///
/// [`NxError::UnsupportedPackInput`] when `root` holds neither layout or
/// a package folder holds files but no `exefs`, `romfs` or `program<N>`
/// tree; [`NxError::InvalidDump`] for a name that is not UTF-8 or not safe, a
/// bad `program<N>` folder or Edition NPDM, two folders for one version,
/// or more than a million entries; I/O errors.
pub(crate) fn scan(root: &Path, warnings: &mut Vec<String>) -> NxResult<PackageSet> {
    let mut s = Scanner {
        nodes: 0,
        warnings,
        npdms: Vec::new(),
    };
    let is_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let mut found = Vec::new();
    let mut base = None;
    if is_dir(&root.join("base")) || is_dir(&root.join("updates")) {
        if is_dir(&root.join("base")) {
            base = Some(s.folder(&root.join("base"), true)?).filter(|f| !f.is_empty());
        }
        if is_dir(&root.join("updates")) {
            for (version, path) in s.numbered(&root.join("updates"), "version", parse_version)? {
                found.push((PackageKind::Update, 0, version, s.folder(&path, true)?));
            }
        }
        if is_dir(&root.join("dlc")) {
            for (id, path) in s.numbered(&root.join("dlc"), "add-on ID", parse_addon)? {
                for (version, path) in s.numbered(&path, "version", parse_version)? {
                    found.push((PackageKind::Addon, id, version, s.folder(&path, false)?));
                }
            }
        }
    } else if is_dir(&root.join("exefs")) || is_dir(&root.join("romfs")) {
        base = Some(s.folder(root, true)?);
    } else {
        return Err(NxError::UnsupportedPackInput(format!(
            "{} is not a RAW dump folder (no base, updates, exefs or romfs folder)",
            root.display()
        )));
    }

    let standalone = base.is_none();
    let mut packages = Vec::new();
    for (kind, id, version, folder) in base
        .map(|f| (PackageKind::Base, 0, 0, f))
        .into_iter()
        .chain(found)
    {
        if !folder.is_empty() {
            folder.check_trees()?;
            let standalone = standalone && kind == PackageKind::Update;
            s.package(kind, standalone, id, version, folder, &mut packages)?;
        }
    }
    if packages.is_empty() {
        return Err(NxError::UnsupportedPackInput(format!(
            "{} holds no files to pack",
            root.display()
        )));
    }
    let application_id = packages
        .iter()
        .find(|p| p.kind != PackageKind::Addon && p.title_id != 0)
        .map_or(0, |p| p.title_id);
    for p in &mut packages {
        if p.title_id == 0 {
            p.title_id = application_id;
        }
    }
    Ok(PackageSet {
        platform: npdm_platform(s.npdms.iter()),
        application_id,
        packages,
        archive: None,
    })
}

/// Payload for [`crate::info::InfoResult::NxRaw`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NxRawInfo {
    /// "Switch 1", "Switch 2" or "Unknown", from the `main.npdm` files as
    /// for a NUP.
    pub platform: String,
    /// Sum of the tree file sizes.
    pub physical_bytes: u64,
    /// Bases and updates first, each followed by its Edition programs, then
    /// add-ons. Every file is raw.
    pub packages: Vec<NupPackageInfo>,
    /// Icon of the first package that has one.
    pub icon: Option<Image>,
}

/// Whether `root` has a layout [`scan`] reads: `exefs/` or `romfs/` at the
/// root or in `base/`, or a version folder in `updates/`. Lists one folder
/// at most and follows no symlinks.
pub(crate) fn is_raw_dump(root: &Path) -> bool {
    let is_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let tree = |dir: &Path| is_dir(&dir.join("exefs")) || is_dir(&dir.join("romfs"));
    let (base, updates) = (root.join("base"), root.join("updates"));
    tree(root)
        || (is_dir(&base) && tree(&base))
        || (is_dir(&updates)
            && fs::read_dir(&updates).is_ok_and(|entries| {
                entries.flatten().any(|entry| {
                    entry.file_type().is_ok_and(|kind| kind.is_dir())
                        && entry.file_name().to_str().and_then(parse_version).is_some()
                })
            }))
}

/// Reads the RAW dump at `root` for `info`.
///
/// # Errors
///
/// As [`scan`].
pub fn read_raw_info(root: &Path) -> NxResult<NxRawInfo> {
    let set = scan(root, &mut Vec::new())?;
    let packages = set
        .packages
        .iter()
        .map(|p| {
            let id = format!("{:016X}", p.title_id);
            let (program_id, addon_id) = match p.kind {
                PackageKind::Addon => (None, Some(id)),
                // 0 when no NPDM names the program.
                _ => ((p.title_id != 0).then_some(id), None),
            };
            let file_count = p.tree.iter().filter(|(n, _)| n.size.is_some()).count() as u64;
            NupPackageInfo {
                kind: match p.kind {
                    PackageKind::Base => "base",
                    PackageKind::Update => "update",
                    PackageKind::Addon => "addon",
                }
                .to_string(),
                program_id,
                addon_id,
                version: p.version,
                display_version: p.meta.display_version.clone(),
                name: p.meta.name.clone(),
                publisher: p.meta.publisher.clone(),
                file_count,
                logical_size: p
                    .tree
                    .iter()
                    .filter_map(|(n, _)| n.size)
                    .fold(0, u64::saturating_add),
                raw_files: file_count,
                zstd_files: 0,
                control: p.meta.nacp.as_deref().and_then(|n| archive_control(n, [])),
            }
        })
        .collect();
    Ok(NxRawInfo {
        platform: set
            .platform
            .map_or_else(|| "Unknown".to_string(), |p| p.to_string()),
        physical_bytes: set.logical_size(),
        packages,
        icon: set
            .packages
            .iter()
            .find_map(|p| p.meta.icon.as_deref())
            .and_then(|icon| icon_image(icon.to_vec())),
    })
}

fn parse_version(name: &str) -> Option<u32> {
    name.parse::<u32>().ok().filter(|v| v.to_string() == name)
}

fn parse_addon(name: &str) -> Option<u64> {
    (name.len() == 16)
        .then(|| u64::from_str_radix(name, 16).ok())
        .flatten()
}

/// `program1`..`program15`; other `program<digits>` names are refused so
/// a typo never turns an Edition program into ordinary files.
fn program_index(name: &str) -> NxResult<Option<u8>> {
    let Some(digits) = name
        .strip_prefix("program")
        .filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    else {
        return Ok(None);
    };
    match digits.parse::<u8>() {
        Ok(n @ 1..=15) if n.to_string() == digits => Ok(Some(n)),
        _ => Err(NxError::InvalidDump(format!(
            "{name} is not a Switch 2 Edition program folder (program1 to program15)"
        ))),
    }
}

/// Whether a folder named `name` holds a RAW dump tree: `exefs`, `romfs`
/// or a `program<N>` Edition program, valid or not.
pub(crate) fn is_tree_folder(name: &str) -> bool {
    name == "exefs" || name == "romfs" || !matches!(program_index(name), Ok(None))
}

/// Up to `max` bytes from the start of `path`.
fn read_head(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    File::open(path)?.take(max).read_to_end(&mut out)?;
    Ok(out)
}

impl Scanner<'_> {
    fn warn(&mut self, message: String) {
        self.warnings.push(message);
    }

    /// The entries of `dir` by name, without symlinks (warned) and
    /// `.listing` files.
    fn entries(&mut self, dir: &Path) -> NxResult<Vec<(String, PathBuf, fs::Metadata)>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_symlink() || !(kind.is_dir() || kind.is_file()) {
                self.warn(format!(
                    "{} skipped: symlinks and special files are not packed",
                    path.display()
                ));
                continue;
            }
            let name = entry.file_name().into_string().map_err(|_| {
                NxError::InvalidDump(format!("{} has a name that is not UTF-8", path.display()))
            })?;
            if kind.is_file() && name == LISTING {
                continue;
            }
            if !is_safe_dirent_name(&name) {
                return Err(NxError::InvalidDump(format!(
                    "{} has an unsafe name",
                    path.display()
                )));
            }
            self.nodes += 1;
            if self.nodes > MAX_NODES {
                return Err(NxError::InvalidDump(format!(
                    "more than {MAX_NODES} files and folders"
                )));
            }
            out.push((name, path, entry.metadata()?));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// The folders of `dir` whose names `parse` accepts, in key order;
    /// anything else is skipped with a warning.
    fn numbered<T: Ord + Copy>(
        &mut self,
        dir: &Path,
        what: &str,
        parse: fn(&str) -> Option<T>,
    ) -> NxResult<Vec<(T, PathBuf)>> {
        let mut out = Vec::new();
        for (name, path, meta) in self.entries(dir)? {
            match parse(&name) {
                Some(key) if meta.is_dir() => out.push((key, path)),
                _ => self.warn(format!("{} skipped: not a {what} folder", path.display())),
            }
        }
        out.sort_by_key(|(key, _)| *key);
        if out.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(NxError::InvalidDump(format!(
                "{} holds two folders for the same {what}",
                dir.display()
            )));
        }
        Ok(out)
    }

    /// Scans one package folder. Root folders without any file are left
    /// out, so an empty `exefs/` or `romfs/` never names a filesystem.
    fn folder(&mut self, dir: &Path, programs: bool) -> NxResult<Folder> {
        let mut folder = Folder {
            path: dir.to_path_buf(),
            ..Folder::default()
        };
        for (name, path, meta) in self.entries(dir)? {
            if meta.is_dir() {
                if programs && let Some(n) = program_index(&name)? {
                    folder.programs.push((n, self.folder(&path, false)?));
                    continue;
                }
                let start = folder.tree.len();
                self.walk(&path, name, &mut folder.tree)?;
                if !folder.tree[start..].iter().any(|(n, _)| n.size.is_some()) {
                    folder.tree.truncate(start);
                }
            } else if name == "control.nacp" && meta.len() == NACP_SIZE {
                folder.nacp = Some(read_head(&path, NACP_SIZE)?);
            } else if let Some(language) =
                NacpLanguage::from_icon_file_name(&name).filter(|_| meta.len() <= MAX_ICON_SIZE)
            {
                folder
                    .icons
                    .push((language, read_head(&path, MAX_ICON_SIZE)?));
            } else {
                folder.tree.push(file_node(name, path, meta.len()));
            }
        }
        Ok(folder)
    }

    /// Adds `dir` as tree folder `rel` with everything below it.
    fn walk(
        &mut self,
        dir: &Path,
        rel: String,
        tree: &mut Vec<(TreeNode, Option<FileSource>)>,
    ) -> NxResult<()> {
        let mut pending = vec![(dir.to_path_buf(), rel)];
        while let Some((dir, rel)) = pending.pop() {
            tree.push((
                TreeNode {
                    path: rel.clone(),
                    size: None,
                },
                None,
            ));
            for (name, path, meta) in self.entries(&dir)? {
                let child = format!("{rel}/{name}");
                if meta.is_dir() {
                    pending.push((path, child));
                } else {
                    tree.push(file_node(child, path, meta.len()));
                }
            }
        }
        Ok(())
    }

    /// Turns a scanned folder into its package and Edition programs.
    fn package(
        &mut self,
        kind: PackageKind,
        standalone: bool,
        addon_id: u64,
        version: u32,
        folder: Folder,
        out: &mut Vec<Package>,
    ) -> NxResult<()> {
        let (mut meta, npdm) = self.exefs_meta(&folder, kind != PackageKind::Addon)?;
        meta.nacp = folder.nacp.map(Arc::from);
        meta.localized = folder
            .icons
            .into_iter()
            .map(|(language, icon)| (language.tag().to_owned(), None, Some(icon.into())))
            .collect();
        meta.fill_from_nacp();
        let title_id = match kind {
            PackageKind::Addon => addon_id,
            _ => npdm.map_or(0, |n| n.program_id),
        };
        out.push(Package {
            kind,
            standalone,
            title_id,
            program: 0,
            version,
            tree: folder.tree,
            meta,
        });
        for (n, program) in folder.programs {
            let invalid =
                |why: &str| NxError::InvalidDump(format!("{}: {why}", program.path.display()));
            let main = npdm.ok_or_else(|| invalid("the main program has no valid main.npdm"))?;
            let (meta, aux) = self.exefs_meta(&program, true)?;
            let aux = aux.ok_or_else(|| invalid("exefs/main.npdm is missing or invalid"))?;
            if aux.program_id != (main.program_id & !0xF) | u64::from(n)
                || aux.program_id == main.program_id
                || aux.profile != main.profile
            {
                return Err(invalid(
                    "its program ID or key profile does not match the main program",
                ));
            }
            out.push(Package {
                kind,
                standalone,
                title_id: aux.program_id,
                program: n,
                version,
                tree: program.tree,
                meta,
            });
        }
        Ok(())
    }

    /// Reads `exefs/main.npdm` and the build ID of `exefs/main`. An NPDM
    /// that does not parse is no evidence, so it only warns.
    fn exefs_meta(&mut self, folder: &Folder, program: bool) -> NxResult<(Metadata, Option<Npdm>)> {
        let mut meta = Metadata::default();
        if let Some((path, _)) = folder.file("exefs/main") {
            meta.build_id = nso_build_id(&read_head(path, NSO_BUILD_ID_END as u64)?);
        }
        let mut parsed = None;
        if let Some((path, size)) = folder.file("exefs/main.npdm") {
            if size > MAX_NPDM_SIZE as u64 {
                self.warn(format!("{} is larger than 1 MiB; ignored", path.display()));
            } else {
                let bytes = read_head(path, size)?;
                if program {
                    match Npdm::parse(&bytes) {
                        Ok(npdm) => {
                            self.npdms.push(npdm);
                            parsed = Some(npdm);
                        }
                        Err(err) => self.warn(format!("{}: {err}", path.display())),
                    }
                }
                meta.npdm = Some(bytes.into());
            }
        }
        Ok((meta, parsed))
    }
}

fn file_node(path: String, raw: PathBuf, size: u64) -> (TreeNode, Option<FileSource>) {
    (
        TreeNode {
            path,
            size: Some(size),
        },
        Some(FileSource::Raw(raw)),
    )
}

/// Writes `set` into the new folder `root` in the structured layout and
/// returns the tree bytes written. Tree paths are checked again before
/// anything is created from them.
///
/// # Errors
///
/// [`NxError::UnsafeEntryName`] for an unsafe tree path;
/// [`NxError::DuplicateEntryName`] when two files land on one path;
/// [`NxError::InvalidDump`] when two packages map to one folder;
/// [`NxError::Cancelled`]; read and I/O errors.
pub(crate) fn write(
    set: &PackageSet,
    root: &Path,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<u64> {
    fs::create_dir(root)?;
    let mut folders = HashSet::new();
    let mut buf = Vec::new();
    let mut written = 0;
    for pkg in &set.packages {
        let mut rel = match pkg.kind {
            PackageKind::Base => PathBuf::from("base"),
            PackageKind::Update => Path::new("updates").join(pkg.version.to_string()),
            PackageKind::Addon => Path::new("dlc")
                .join(format!("{:016x}", pkg.title_id))
                .join(pkg.version.to_string()),
        };
        if pkg.program != 0 {
            rel.push(format!("program{}", pkg.program));
        }
        if !folders.insert(rel.clone()) {
            return Err(NxError::InvalidDump(format!(
                "two packages map to {}",
                rel.display()
            )));
        }
        let dir = root.join(&rel);
        fs::create_dir_all(&dir)?;
        for (node, src) in &pkg.tree {
            if !node.path.split('/').all(is_safe_dirent_name) {
                return Err(NxError::UnsafeEntryName(node.path.clone()));
            }
            let target = dir.join(&node.path);
            match (src, node.size) {
                (Some(src), Some(size)) => {
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    let mut out = create_new(&target)?;
                    let mut input = set.open(src)?;
                    let mut left = size;
                    buf.resize(size.min(CHUNK) as usize, 0);
                    while left > 0 {
                        if cancel.is_cancelled() {
                            return Err(Cancelled.into());
                        }
                        let n = left.min(CHUNK) as usize;
                        input.read_exact(&mut buf[..n])?;
                        out.write_all(&buf[..n])?;
                        progress.inc(n as u64);
                        left -= n as u64;
                    }
                    expect_end(&mut *input, &node.path)?;
                    written += size;
                }
                _ => fs::create_dir_all(&target)?,
            }
        }
        if let Some(nacp) = &pkg.meta.nacp {
            create_new(&dir.join("control.nacp"))?.write_all(nacp)?;
        }
        let mut icons = false;
        for (tag, _, icon) in &pkg.meta.localized {
            if let (Some(icon), Some(language)) = (icon, NacpLanguage::from_tag(tag)) {
                create_new(&dir.join(language.icon_file_name()))?.write_all(icon)?;
                icons = true;
            }
        }
        if let Some(icon) = pkg.meta.icon.as_ref().filter(|_| !icons) {
            create_new(&dir.join(default_icon_language(&pkg.meta).icon_file_name()))?
                .write_all(icon)?;
        }
    }
    Ok(written)
}

/// The language a default icon without localized icons is written as:
/// the first one the NACP has a title for, as [`Metadata::fill_from_nacp`]
/// reads it back, else American English.
fn default_icon_language(meta: &Metadata) -> NacpLanguage {
    meta.nacp
        .as_deref()
        .and_then(|b| Nacp::parse(b).ok())
        .and_then(|n| n.titles.first().map(|t| t.language))
        .unwrap_or(NacpLanguage::AmericanEnglish)
}

fn create_new(path: &Path) -> NxResult<File> {
    File::create_new(path).map_err(|err| {
        if err.kind() == io::ErrorKind::AlreadyExists {
            NxError::DuplicateEntryName(path.to_path_buf())
        } else {
            err.into()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::nx::models::npdm::Platform;
    use crate::nintendo::nx::models::npdm::tests::npdm;
    use crate::nintendo::nx::pack::test_fixtures::{dump, files, icon, nacp, nso, put};
    use crate::util::NoProgress;

    const S2: u64 = 0x0400_AAAA_0001_0000;

    fn scan_ok(root: &Path) -> (PackageSet, Vec<String>) {
        let mut warnings = Vec::new();
        let set = scan(root, &mut warnings).unwrap();
        (set, warnings)
    }

    fn summary(set: &PackageSet) -> Vec<(PackageKind, bool, u64, u8, u32)> {
        set.packages
            .iter()
            .map(|p| (p.kind, p.standalone, p.title_id, p.program, p.version))
            .collect()
    }

    fn paths(p: &Package) -> Vec<&str> {
        let mut out: Vec<&str> = p.tree.iter().map(|(n, _)| n.path.as_str()).collect();
        out.sort_unstable();
        out
    }

    #[test]
    fn scans_the_structured_layout() {
        let dir = tempfile::tempdir().unwrap();
        dump(dir.path(), 0x300, S2, false);

        let (set, warnings) = scan_ok(dir.path());

        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(set.platform, Some(Platform::Switch2));
        assert_eq!(set.application_id, S2);
        assert_eq!(
            summary(&set),
            vec![
                (PackageKind::Base, false, S2, 0, 0),
                (PackageKind::Update, false, S2, 0, 65536),
                (PackageKind::Addon, false, S2 + 0x1001, 0, 0),
            ]
        );
        let base = &set.packages[0];
        assert!(paths(base).contains(&"data/extra.bin"));
        assert!(!paths(base).iter().any(|p| p.contains("control.nacp")));
        assert!(base.meta.nacp.is_some());
        assert_eq!(base.meta.name.as_deref(), Some("Test Game"));
        assert_eq!(base.meta.build_id, Some([0x42; 32]));
        assert_eq!(base.meta.localized.len(), 1);
        assert!(base.meta.icon.is_some());
    }

    #[test]
    fn reads_switch_and_switch_2_dumps_for_info() {
        const S1: u64 = 0x0100_0000_0000_1000;
        for (magic, id, platform) in [(0x200, S1, "Switch 1"), (0x300, S2, "Switch 2")] {
            let dir = tempfile::tempdir().unwrap();
            dump(dir.path(), magic, id, true);
            let png = crate::util::pixel::encode_png(&[0; 16], 2, 2).unwrap();
            put(dir.path(), "base/icon_AmericanEnglish.dat", &png);
            assert!(is_raw_dump(dir.path()));

            let info = read_raw_info(dir.path()).unwrap();

            assert_eq!(info.platform, platform);
            let hex = |id: u64| Some(format!("{id:016X}"));
            let packages: Vec<_> = info
                .packages
                .iter()
                .map(|p| {
                    let name = p.name.as_deref();
                    (
                        p.kind.as_str(),
                        p.program_id.clone(),
                        p.addon_id.clone(),
                        p.version,
                        name,
                    )
                })
                .collect();
            assert_eq!(
                packages,
                [
                    ("base", hex(id), None, 0, Some("Test Game")),
                    ("base", hex(id | 1), None, 0, None),
                    ("update", hex(id), None, 65536, Some("Test Game v2")),
                    ("update", hex(id | 1), None, 65536, None),
                    ("addon", None, hex(id + 0x1001), 0, None),
                ]
            );
            let base = &info.packages[0];
            assert_eq!(base.display_version.as_deref(), Some("1.0.0"));
            assert_eq!(base.publisher.as_deref(), Some("Test"));
            assert_eq!(base.file_count, base.raw_files);
            let control = base.control.as_ref().unwrap();
            assert_eq!(control.titles[0].name, "Test Game");
            assert_eq!(
                info.icon.as_ref().map(|i| (i.width, i.height)),
                Some((2, 2))
            );
            assert!(info.physical_bytes > 0);
        }
    }

    #[test]
    fn raw_dump_markers_need_a_tree_or_version_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(!is_raw_dump(root));
        fs::create_dir_all(root.join("updates/latest")).unwrap();
        fs::create_dir_all(root.join("dlc/0100000000001001/0")).unwrap();
        fs::create_dir_all(root.join("base/data")).unwrap();
        assert!(!is_raw_dump(root));
        fs::create_dir(root.join("updates/65536")).unwrap();
        assert!(is_raw_dump(root));
        fs::remove_dir(root.join("updates/65536")).unwrap();
        fs::create_dir(root.join("base/romfs")).unwrap();
        assert!(is_raw_dump(root));
        let bare = tempfile::tempdir().unwrap();
        fs::create_dir(bare.path().join("exefs")).unwrap();
        assert!(is_raw_dump(bare.path()));
    }

    #[test]
    fn scans_a_bare_folder_as_one_base() {
        let dir = tempfile::tempdir().unwrap();
        put(
            dir.path(),
            "exefs/main.npdm",
            &npdm(0x200, 0x0100_0000_0000_1000),
        );
        put(dir.path(), "romfs/a.bin", b"a");
        put(dir.path(), "romfs/.listing", b"listing");
        put(dir.path(), "romfs/sub/.listing", b"listing");

        let (set, _) = scan_ok(dir.path());

        assert_eq!(set.platform, Some(Platform::Switch1));
        assert_eq!(
            summary(&set),
            vec![(PackageKind::Base, false, 0x0100_0000_0000_1000, 0, 0)]
        );
        assert_eq!(
            paths(&set.packages[0]),
            [
                "exefs",
                "exefs/main.npdm",
                "romfs",
                "romfs/a.bin",
                "romfs/sub"
            ]
        );
    }

    #[test]
    fn updates_without_a_base_are_standalone() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("base/exefs")).unwrap();
        put(dir.path(), "updates/7/romfs/a.bin", b"a");
        put(dir.path(), "updates/9/romfs/a.bin", b"b");

        let (set, _) = scan_ok(dir.path());

        assert_eq!(
            summary(&set),
            vec![
                (PackageKind::Update, true, 0, 0, 7),
                (PackageKind::Update, true, 0, 0, 9),
            ]
        );
        assert_eq!(set.platform, None);
    }

    #[test]
    fn skips_empty_filesystems_and_odd_entries() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("base/exefs/empty")).unwrap();
        put(dir.path(), "base/romfs/a.bin", b"a");
        put(dir.path(), "updates/v1/romfs/a.bin", b"a");
        put(dir.path(), "updates/notes.txt", b"x");
        put(dir.path(), "dlc/zz/0/romfs/a.bin", b"a");

        let (set, warnings) = scan_ok(dir.path());

        assert_eq!(paths(&set.packages[0]), ["romfs", "romfs/a.bin"]);
        assert_eq!(set.packages.len(), 1);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        put(outside.path(), "secret.bin", b"secret");
        put(dir.path(), "romfs/a.bin", b"a");
        std::os::unix::fs::symlink(outside.path(), dir.path().join("romfs/link")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.bin"),
            dir.path().join("romfs/file"),
        )
        .unwrap();

        let (set, warnings) = scan_ok(dir.path());

        assert_eq!(paths(&set.packages[0]), ["romfs", "romfs/a.bin"]);
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn edition_programs_become_auxiliary_packages() {
        let dir = tempfile::tempdir().unwrap();
        dump(dir.path(), 0x300, S2, true);

        let (set, _) = scan_ok(dir.path());

        assert_eq!(
            summary(&set),
            vec![
                (PackageKind::Base, false, S2, 0, 0),
                (PackageKind::Base, false, S2 | 1, 1, 0),
                (PackageKind::Update, false, S2, 0, 65536),
                (PackageKind::Update, false, S2 | 1, 1, 65536),
                (PackageKind::Addon, false, S2 + 0x1001, 0, 0),
            ]
        );
        assert!(
            !paths(&set.packages[0])
                .iter()
                .any(|p| p.starts_with("program1"))
        );
        assert!(paths(&set.packages[1]).contains(&"exefs/main.npdm"));
    }

    #[test]
    fn refuses_bad_edition_programs() {
        let cases: [(&str, u64, usize); 4] = [
            ("program16", S2 | 1, 0x300),
            ("program01", S2 | 1, 0x300),
            ("program1", S2 | 2, 0x300),
            ("program1", S2 | 1, 0x200),
        ];
        for (name, id, magic) in cases {
            let dir = tempfile::tempdir().unwrap();
            put(dir.path(), "exefs/main.npdm", &npdm(0x300, S2));
            put(
                dir.path(),
                &format!("{name}/exefs/main.npdm"),
                &npdm(magic, id),
            );

            let result = scan(dir.path(), &mut Vec::new());

            assert!(
                matches!(result, Err(NxError::InvalidDump(_))),
                "{name} {id:x}"
            );
        }
    }

    #[test]
    fn refuses_folders_that_are_no_dump() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "game.nsp", b"x");

        assert!(matches!(
            scan(dir.path(), &mut Vec::new()),
            Err(NxError::UnsupportedPackInput(_))
        ));
    }

    #[test]
    fn package_folders_need_a_tree_unless_they_hold_only_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let stray = dir.path().join("stray");
        put(&stray, "base/Game.nsp", b"x");
        put(&stray, "updates/65536/Game-v65536.nsp", b"x");
        let notes = dir.path().join("notes");
        dump(&notes, 0x300, S2, false);
        put(&notes, "dlc/0400aaaa00012001/0/readme.txt", b"x");
        let overlay = dir.path().join("overlay");
        dump(&overlay, 0x300, S2, false);
        fs::remove_dir_all(overlay.join("updates/65536")).unwrap();
        put(
            &overlay,
            "updates/65536/control.nacp",
            &nacp("Test Game v2"),
        );
        put(&overlay, "updates/65536/icon_AmericanEnglish.dat", &icon());
        put(&overlay, "updates/65536/.DS_Store", b"junk");

        for (root, file) in [(&stray, "Game.nsp"), (&notes, "readme.txt")] {
            let Err(NxError::UnsupportedPackInput(why)) = scan(root, &mut Vec::new()) else {
                panic!("{} holds no tree", root.display());
            };
            assert!(why.contains(file) && why.contains("no exefs"), "{why}");
        }
        let (set, _) = scan_ok(&overlay);
        let update = &set.packages[1];
        assert_eq!(update.kind, PackageKind::Update);
        assert!(update.meta.nacp.is_some());
        assert!(
            !paths(update)
                .iter()
                .any(|p| p.starts_with("exefs") || p.starts_with("romfs"))
        );
    }

    #[test]
    fn invalid_npdm_is_no_evidence() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "exefs/main.npdm", b"garbage");
        put(dir.path(), "exefs/main", &nso(1));

        let (set, warnings) = scan_ok(dir.path());

        assert_eq!(set.platform, None);
        assert_eq!(set.application_id, 0);
        assert_eq!(warnings.len(), 1);
        assert_eq!(set.packages[0].meta.npdm.as_deref(), Some(&b"garbage"[..]));
    }

    #[test]
    fn writes_the_structured_layout_back() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        dump(&src, 0x300, S2, true);
        put(&src, "base/romfs/.listing", b"skip me");
        let (set, _) = scan_ok(&src);
        let out = dir.path().join("out");

        let written = write(&set, &out, &NoProgress, &CancelToken::new()).unwrap();

        let mut want = files(&src);
        want.remove("base/romfs/.listing");
        assert_eq!(files(&out), want);
        assert_eq!(written, set.logical_size());
        assert_eq!(
            fs::read(out.join("base/control.nacp")).unwrap(),
            nacp("Test Game")
        );
    }

    #[test]
    fn a_default_icon_alone_is_written_as_the_first_titled_language() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "src/romfs/a.bin", b"a");
        let (mut set, _) = scan_ok(&dir.path().join("src"));
        set.packages[0].meta.icon = Some(icon().into());
        let mut japanese = vec![0u8; NACP_SIZE as usize];
        japanese[2 * 0x300..2 * 0x300 + 4].copy_from_slice(b"Game");
        let out = |name: &str| dir.path().join(name);

        write(&set, &out("plain"), &NoProgress, &CancelToken::new()).unwrap();
        set.packages[0].meta.nacp = Some(japanese.into());
        write(&set, &out("titled"), &NoProgress, &CancelToken::new()).unwrap();

        assert_eq!(
            fs::read(out("plain/base/icon_AmericanEnglish.dat")).unwrap(),
            icon()
        );
        assert_eq!(
            fs::read(out("titled/base/icon_Japanese.dat")).unwrap(),
            icon()
        );
        let (back, _) = scan_ok(&out("titled"));
        assert_eq!(back.packages[0].meta.icon.as_deref(), Some(&icon()[..]));
    }

    #[test]
    fn writer_refuses_unsafe_paths() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "romfs/a.bin", b"a");
        let (mut set, _) = scan_ok(dir.path());
        set.packages[0].tree[0].0.path = "romfs/../../escape".into();

        let result = write(
            &set,
            &dir.path().join("out"),
            &NoProgress,
            &CancelToken::new(),
        );

        assert!(matches!(result, Err(NxError::UnsafeEntryName(_))));
        assert!(!dir.path().join("escape").exists());
    }

    #[test]
    fn writer_stops_on_cancel() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "romfs/a.bin", b"a");
        let (set, _) = scan_ok(dir.path());
        let cancel = CancelToken::new();
        cancel.cancel();

        let result = write(&set, &dir.path().join("out"), &NoProgress, &cancel);

        assert!(matches!(result, Err(NxError::Cancelled(_))));
    }
}
