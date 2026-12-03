//! Package set to and from an NX archive of tree snapshots. Every package
//! is one complete snapshot: the application ID is the base program ID, an
//! update depends on the base snapshot of its program (or stands alone),
//! an add-on is a DLC snapshot keyed by its add-on ID, and each Switch 2
//! Edition program is an auxiliary program with its own snapshots. A
//! Switch 2 upgrade of a Switch 1 base is a standalone update of the
//! Switch 2 program that requires the newest Switch 1 update at or below
//! its version, and turns the Switch 1 program auxiliary. Every package
//! keeps its own display metadata.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use super::model::{
    Archive, Budget, Counted, FileSource, Metadata, Package, PackageKind, PackageSet, expect_end,
    npdm_platform,
};
use super::switch1::{self, Sections};
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::models::npdm::{AcidProfile, Npdm, Platform};
use crate::nintendo::nxar::native::{is_native, snapshot_ncas};
use crate::nintendo::nxar::write::check_snapshot_strings;
use crate::nintendo::nxar::{
    self, AppSpec, DependencyKind, MediaKind, MediaRef, NxFileRef, NxReader, NxWriter, ProgramKind,
    SnapshotId, SnapshotMetadata, SnapshotSpec, SnapshotType,
};
use crate::util::{CancelToken, ProgressReporter};

/// Reads the NX archive at `path` into a package set; the reader stays
/// open as the set's archive. Native NCA snapshots become the trees their
/// NCAs hold, read in place (see [`switch1::content`]). Programs sharing a
/// base or update folder become the Edition programs of the lowest program
/// ID among them.
///
/// # Errors
///
/// [`NxError::UnsupportedPackInput`] for an archive with more or fewer
/// than one application, native NCA snapshots beside file trees, a
/// snapshot of unknown type, or programs that cannot share a folder;
/// trees or metadata past `budget`; NX validation, extract planning and
/// I/O errors.
pub(crate) fn read(
    path: &Path,
    budget: &mut Budget,
    warnings: &mut Vec<String>,
) -> NxResult<PackageSet> {
    let reader = NxReader::open(File::open(path)?)?;
    let refuse = |why: String| {
        Err(NxError::UnsupportedPackInput(format!(
            "{} {why}",
            path.display()
        )))
    };
    let app = match reader.apps() {
        [app] => app.clone(),
        apps => {
            return refuse(format!(
                "holds {} applications; only an archive of one can be unpacked or converted",
                apps.len()
            ));
        }
    };
    // One icon may serve any number of snapshots: each record is read
    // once and shared, and every use is charged to the budget.
    let mut cache: HashMap<MediaRef, Arc<[u8]>> = HashMap::new();
    let mut media = |m: Option<MediaRef>, budget: &mut Budget| -> NxResult<Option<Arc<[u8]>>> {
        let Some(m) = m else { return Ok(None) };
        let bytes = match cache.entry(m) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(reader.media(m)?.into()),
        };
        budget.meta(bytes.len() as u64)?;
        Ok(Some(bytes.clone()))
    };
    let has_base = reader
        .snapshots()
        .iter()
        .any(|s| s.kind == SnapshotType::Base);
    let native = reader.snapshots().iter().any(is_native);
    if native && !reader.snapshots().iter().all(is_native) {
        return refuse("holds native NCA snapshots beside file trees".into());
    }
    let mut sections = Sections::default();
    let mut views = HashMap::new();
    let mut npdms = Vec::new();
    let mut packages = Vec::with_capacity(reader.snapshots().len());
    for (i, s) in reader.snapshots().iter().enumerate() {
        let kind = match s.kind {
            SnapshotType::Base => PackageKind::Base,
            SnapshotType::Update | SnapshotType::StandaloneUpdate => PackageKind::Update,
            SnapshotType::Dlc => PackageKind::Addon,
            SnapshotType::Unknown => return refuse("holds a snapshot of unknown type".into()),
        };
        let mut meta = Metadata {
            npdm: media(s.npdm, budget)?,
            build_id: s.build_id,
            display_version: s.display_version.clone(),
            ..Metadata::default()
        };
        if let Some(m) = &s.metadata {
            meta.name = m.title.clone();
            meta.publisher = m.publisher.clone();
            meta.icon = media(m.icon, budget)?;
            meta.nacp = media(m.nacp, budget)?;
            for (tag, title, icon) in &m.localized {
                meta.localized
                    .push((tag.clone(), title.clone(), media(*icon, budget)?));
            }
        }
        meta.fill_from_nacp();
        let (title_id, tree) = if native {
            let content = switch1::content(
                path,
                snapshot_ncas(&reader, i, &mut views)?,
                s.program.map(|(id, _)| id),
                &mut sections,
                budget,
                warnings,
            )?;
            meta.npdm = meta.npdm.or(content.npdm);
            meta.build_id = meta.build_id.or(content.build_id);
            (content.title_id, content.tree)
        } else {
            let tree: Vec<_> = reader
                .tree(i)
                .into_iter()
                .map(|(node, f)| (node, f.map(FileSource::Nx)))
                .collect();
            budget.tree(&tree)?;
            let id = s.addon_id.or(s.program.map(|(id, _)| id)).unwrap_or(app.id);
            (id, tree)
        };
        if kind != PackageKind::Addon
            && let Some(bytes) = &meta.npdm
        {
            match Npdm::parse(bytes) {
                Ok(npdm) => npdms.push(npdm),
                Err(err) => warnings.push(format!("snapshot {i}: {err}")),
            }
        }
        packages.push(Package {
            kind,
            standalone: kind == PackageKind::Update && !has_base,
            title_id,
            program: 0,
            version: s.version,
            tree,
            meta,
        });
    }

    let mut mains: HashMap<(PackageKind, u32), u64> = HashMap::new();
    for p in packages.iter().filter(|p| p.kind != PackageKind::Addon) {
        mains
            .entry((p.kind, p.version))
            .and_modify(|main| *main = (*main).min(p.title_id))
            .or_insert(p.title_id);
    }
    for p in packages.iter_mut().filter(|p| p.kind != PackageKind::Addon) {
        let main = mains[&(p.kind, p.version)];
        let n = p.title_id & 0xF;
        if p.title_id != main {
            if p.title_id != (main & !0xF) | n {
                return refuse(format!(
                    "holds programs {main:016x} and {:016x} for one version, which are no Edition programs",
                    p.title_id
                ));
            }
            p.program = n as u8;
        }
    }
    packages.sort_by_key(|p| (p.kind, p.version, p.program, p.title_id));

    let platform = match app.platform {
        nxar::Platform::Switch1 => Some(Platform::Switch1),
        nxar::Platform::Switch2 => Some(Platform::Switch2),
        nxar::Platform::Unknown => npdm_platform(npdms.iter()),
    };
    Ok(PackageSet {
        platform,
        application_id: app.id,
        packages,
        archive: Some(if native {
            Archive::Sections(sections.storages)
        } else {
            Archive::Nx(reader)
        }),
    })
}

/// Refuses a set no NPDM names the application of, which a .nx needs.
///
/// # Errors
///
/// [`NxError::UnsupportedPackInput`] when the application ID is unknown.
pub(crate) fn check(set: &PackageSet) -> NxResult<()> {
    if set.application_id == 0 {
        return Err(NxError::UnsupportedPackInput(
            "no main.npdm names the game's program, which a .nx needs".into(),
        ));
    }
    Ok(())
}

/// A Switch 2 program that upgrades a Switch 1 program: same title family
/// in the 04xx range.
pub(super) fn switch2_program_of(switch1: u64, switch2: u64) -> bool {
    const FAMILY: u64 = 0x00FF_FFFF_FFFF_F000;
    switch1 >> 56 == 1
        && switch1 & 0xFFF == 0
        && switch2 >> 56 == 4
        && switch1 & FAMILY == switch2 & FAMILY
}

fn is_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
}

/// Stores a package's display metadata for its snapshot.
fn add_metadata(
    w: &mut NxWriter,
    meta: &Metadata,
    progress: &dyn ProgressReporter,
) -> NxResult<SnapshotMetadata> {
    let icon = add_icon(w, meta.icon.as_deref(), progress)?;
    let nacp = match &meta.nacp {
        Some(bytes) if !bytes.is_empty() => Some(w.add_media(MediaKind::Nacp, bytes.to_vec())?),
        _ => None,
    };
    let mut localized = Vec::new();
    for (tag, title, bytes) in &meta.localized {
        let icon = add_icon(w, bytes.as_deref(), progress)?;
        if title.is_some() || icon.is_some() {
            localized.push((tag.clone(), title.clone(), icon));
        }
    }
    Ok(SnapshotMetadata {
        title: meta.name.clone(),
        publisher: meta.publisher.clone(),
        icon,
        nacp,
        localized,
    })
}

fn add_icon(
    w: &mut NxWriter,
    icon: Option<&[u8]>,
    progress: &dyn ProgressReporter,
) -> NxResult<Option<MediaRef>> {
    match icon {
        Some(bytes) if is_image(bytes) => Ok(Some(w.add_media(MediaKind::Icon, bytes.to_vec())?)),
        Some(_) => {
            progress.warn("An icon is neither PNG nor JPEG; it is not stored in the .nx");
            Ok(None)
        }
        None => Ok(None),
    }
}

/// Writes `set` as an NX archive of `platform` into `out`, reading every
/// distinct source once.
///
/// # Errors
///
/// NX writer errors, source read errors, and [`NxError::Cancelled`].
pub(crate) fn write(
    set: &PackageSet,
    platform: Platform,
    out: File,
    level: i32,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<File> {
    let packages = &set.packages;
    let base_main = packages
        .iter()
        .position(|p| p.kind == PackageKind::Base && p.program == 0);
    let is_upgrade = |p: &Package| {
        p.kind == PackageKind::Update
            && p.program == 0
            && base_main.is_some_and(|b| switch2_program_of(packages[b].title_id, p.title_id))
            && p.meta
                .npdm
                .as_deref()
                .and_then(|b| Npdm::parse(b).ok())
                .is_some_and(|n| n.profile == AcidProfile::Rsa3072)
    };
    let upgraded = packages.iter().any(is_upgrade);

    // Bad metadata must fail before any content is compressed.
    for p in packages {
        let metadata = SnapshotMetadata {
            title: p.meta.name.clone(),
            publisher: p.meta.publisher.clone(),
            icon: None,
            nacp: None,
            localized: p
                .meta
                .localized
                .iter()
                .filter(|(_, title, icon)| title.is_some() || icon.as_deref().is_some_and(is_image))
                .map(|(tag, title, _)| (tag.clone(), title.clone(), None))
                .collect(),
        };
        check_snapshot_strings(
            p.meta.display_version.as_deref(),
            p.meta.has_display().then_some(&metadata),
        )
        .map_err(NxError::from)?;
    }

    let mut w = NxWriter::create(out, level)?;
    // Dependencies point back, so bases go first and every update after
    // the updates it may require.
    let mut order: Vec<usize> = (0..packages.len()).collect();
    order.sort_by_key(|&i| {
        let p = &packages[i];
        (p.kind, p.version, is_upgrade(p), p.program)
    });
    let mut ids: Vec<Option<SnapshotId>> = vec![None; packages.len()];
    let mut files: HashMap<&FileSource, NxFileRef> = HashMap::new();
    for i in order {
        let p = &packages[i];
        let mut entries = Vec::with_capacity(p.tree.len());
        for (node, src) in &p.tree {
            let file = match (src, node.size) {
                (Some(src), Some(size)) => Some(match files.get(src) {
                    Some(&f) => f,
                    None => {
                        let mut input = set.open(src)?;
                        let (f, _) = w.add_file(
                            &mut Counted {
                                inner: &mut *input,
                                progress,
                            },
                            size,
                            cancel,
                        )?;
                        expect_end(&mut *input, &node.path)?;
                        files.insert(src, f);
                        f
                    }
                }),
                _ => None,
            };
            entries.push((node.clone(), file));
        }
        let added = |j: usize| ids[j].expect("dependencies are added first");
        let upgrade = is_upgrade(p);
        let (kind, deps) = match p.kind {
            PackageKind::Base => (SnapshotType::Base, Vec::new()),
            PackageKind::Addon => (SnapshotType::Dlc, Vec::new()),
            PackageKind::Update if upgrade => {
                let previous = packages
                    .iter()
                    .enumerate()
                    .filter(|(_, u)| {
                        u.kind == PackageKind::Update
                            && u.program == 0
                            && !is_upgrade(u)
                            && u.version <= p.version
                    })
                    .max_by_key(|(_, u)| u.version)
                    .map(|(j, _)| j)
                    .or(base_main);
                let deps = previous
                    .map(|j| (DependencyKind::Requires, added(j)))
                    .into_iter()
                    .collect();
                (SnapshotType::StandaloneUpdate, deps)
            }
            PackageKind::Update => match packages.iter().position(|b| {
                b.kind == PackageKind::Base && b.program == p.program && b.title_id == p.title_id
            }) {
                Some(b) => (
                    SnapshotType::Update,
                    vec![(DependencyKind::RequiredBase, added(b))],
                ),
                None => (SnapshotType::StandaloneUpdate, Vec::new()),
            },
        };
        let program = (p.kind != PackageKind::Addon).then(|| {
            let auxiliary = p.program != 0 || (upgraded && !upgrade);
            let kind = if auxiliary {
                ProgramKind::Auxiliary
            } else {
                ProgramKind::Primary
            };
            (p.title_id, kind)
        });
        let npdm = match &p.meta.npdm {
            Some(bytes) if program.is_some() && !bytes.is_empty() => {
                Some(w.add_media(MediaKind::Npdm, bytes.to_vec())?)
            }
            _ => None,
        };
        let metadata = if p.meta.has_display() {
            Some(add_metadata(&mut w, &p.meta, progress)?)
        } else {
            None
        };
        ids[i] = Some(w.add_snapshot(SnapshotSpec {
            app: set.application_id,
            program,
            kind,
            version: p.version,
            content_id: [0; 16],
            addon_id: (p.kind == PackageKind::Addon).then_some(p.title_id),
            build_id: p.meta.build_id.unwrap_or([0; 32]),
            display_version: p.meta.display_version.clone(),
            npdm,
            required_firmware: None,
            metadata,
            deps,
            entries,
        })?);
    }

    w.set_app(AppSpec {
        platform: match platform {
            Platform::Switch1 => nxar::Platform::Switch1,
            Platform::Switch2 => nxar::Platform::Switch2,
        },
        id: set.application_id,
    })?;
    Ok(w.finish()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::nup::TreeNode;
    use crate::nintendo::nx::models::cnmt::{CNMT_CONTENT_TYPE_PROGRAM, CNMT_TYPE_APPLICATION};
    use crate::nintendo::nx::models::nca::{CONTENT_TYPE_META, CONTENT_TYPE_PROGRAM};
    use crate::nintendo::nx::pack::test_fixtures::{dump, files, nacp, put};
    use crate::nintendo::nx::pack::{nup, raw};
    use crate::nintendo::nx::test_fixtures::titles::{
        APP, FIRMWARE, PATCH, base_romfs, cnmt, content_id, exefs, ext, png,
    };
    use crate::nintendo::nx::test_fixtures::{
        build_plaintext_nca, pfs0_section, romfs_image, romfs_section,
    };
    use crate::util::NoProgress;

    const S1: u64 = 0x0100_AAAA_0001_0000;
    const S2: u64 = 0x0400_AAAA_0001_0000;

    fn to_nx(set: &PackageSet, platform: Platform, path: &Path) {
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        write(set, platform, file, 3, &NoProgress, &CancelToken::new()).unwrap();
    }

    /// Files below an exefs, romfs or data folder.
    fn tree_files(root: &Path) -> Vec<(String, Vec<u8>)> {
        files(root)
            .into_iter()
            .filter(|(path, _)| {
                path.split('/')
                    .any(|part| matches!(part, "exefs" | "romfs" | "data"))
            })
            .collect()
    }

    fn round_trip(src: &Path, platform: Platform) -> (PackageSet, std::path::PathBuf) {
        let dir = src.parent().unwrap();
        let set = raw::scan(src, &mut Vec::new()).unwrap();
        let nx = dir.join("game.nx");
        to_nx(&set, platform, &nx);
        let back = read(&nx, &mut Budget::default(), &mut Vec::new()).unwrap();
        let out = dir.join("out");
        raw::write(&back, &out, &NoProgress, &CancelToken::new()).unwrap();
        (back, out)
    }

    #[derive(Default)]
    struct CountingProgress(std::sync::atomic::AtomicU64);

    impl ProgressReporter for CountingProgress {
        fn start(&self, _total: u64, _msg: &str) {}
        fn inc(&self, delta: u64) {
            self.0
                .fetch_add(delta, std::sync::atomic::Ordering::Relaxed);
        }
        fn finish(&self) {}
    }

    #[test]
    fn invalid_metadata_fails_before_any_content_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        dump(&src, 0x300, S2, false);
        let mut set = raw::scan(&src, &mut Vec::new()).unwrap();
        set.packages.last_mut().unwrap().meta.localized.push((
            "EN_us".into(),
            Some("Title".into()),
            None,
        ));
        let file = File::create_new(dir.path().join("game.nx")).unwrap();
        let progress = CountingProgress::default();

        let result = write(
            &set,
            Platform::Switch2,
            file,
            3,
            &progress,
            &CancelToken::new(),
        );

        assert!(result.is_err());
        assert_eq!(progress.0.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[test]
    fn raw_dump_round_trips_through_nx() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        dump(&src, 0x300, S2, false);

        let (back, out) = round_trip(&src, Platform::Switch2);

        assert_eq!(tree_files(&out), tree_files(&src));
        assert_eq!(back.platform, Some(Platform::Switch2));
        assert_eq!(back.application_id, S2);
        // The newest package with metadata carries the application's.
        assert_eq!(
            fs_read(&out, "updates/65536/control.nacp"),
            nacp("Test Game v2")
        );
        assert_eq!(back.packages[1].meta.name.as_deref(), Some("Test Game v2"));
        // The base keeps its own metadata in the history.
        assert_eq!(fs_read(&out, "base/control.nacp"), nacp("Test Game"));
        assert_eq!(back.packages[0].meta.name.as_deref(), Some("Test Game"));
        assert_eq!(back.packages[0].meta.build_id, Some([0x42; 32]));
    }

    fn fs_read(root: &Path, rel: &str) -> Vec<u8> {
        std::fs::read(root.join(rel)).unwrap()
    }

    #[test]
    fn edition_programs_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        dump(&src, 0x300, S2, true);

        let (back, out) = round_trip(&src, Platform::Switch2);

        assert_eq!(tree_files(&out), tree_files(&src));
        let programs: Vec<(PackageKind, u8, u64)> = back
            .packages
            .iter()
            .map(|p| (p.kind, p.program, p.title_id))
            .collect();
        assert_eq!(
            programs,
            [
                (PackageKind::Base, 0, S2),
                (PackageKind::Base, 1, S2 | 1),
                (PackageKind::Update, 0, S2),
                (PackageKind::Update, 1, S2 | 1),
                (PackageKind::Addon, 0, S2 + 0x1001),
            ]
        );
    }

    #[test]
    fn snapshots_follow_the_mapping_rules() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        dump(&src, 0x300, S2, true);
        let set = raw::scan(&src, &mut Vec::new()).unwrap();
        let nx = dir.path().join("game.nx");
        to_nx(&set, Platform::Switch2, &nx);

        let reader = NxReader::open(File::open(&nx).unwrap()).unwrap();
        let s = reader.snapshots();
        let find = |program: Option<u64>, kind| {
            s.iter()
                .position(|x| x.program.map(|p| p.0) == program && x.kind == kind)
                .unwrap()
        };
        let base = find(Some(S2), SnapshotType::Base);
        let aux = find(Some(S2 | 1), SnapshotType::Base);
        let update = find(Some(S2), SnapshotType::Update);
        let aux_update = find(Some(S2 | 1), SnapshotType::Update);
        let dlc = find(None, SnapshotType::Dlc);

        assert_eq!(reader.apps()[0].platform, nxar::Platform::Switch2);
        assert_eq!(s[base].program, Some((S2, ProgramKind::Primary)));
        assert_eq!(s[aux].program, Some((S2 | 1, ProgramKind::Auxiliary)));
        assert_eq!(s[update].deps[0].kind, DependencyKind::RequiredBase);
        assert_eq!(s[update].deps[0].target, s[base].identity);
        assert_eq!(s[aux_update].deps[0].target, s[aux].identity);
        assert_eq!(s[dlc].addon_id, Some(S2 + 0x1001));
        assert!(s[dlc].deps.is_empty());
        assert!(s[base].npdm.is_some() && s[dlc].npdm.is_none());
        assert_eq!(s[base].content_id, None);
        assert_eq!(
            reader.apps()[0].metadata_snapshot,
            Some(SnapshotId(update as u32))
        );
    }

    #[test]
    fn switch_2_upgrade_of_a_switch_1_base() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        dump(&src, 0x200, S1, false);
        let upgrade = S2 | 1;
        put(
            &src,
            "updates/131072/exefs/main.npdm",
            &crate::nintendo::nx::models::npdm::tests::npdm(0x300, upgrade),
        );
        put(&src, "updates/131072/romfs/new.bin", b"new");
        let set = raw::scan(&src, &mut Vec::new()).unwrap();
        assert_eq!(set.platform, Some(Platform::Switch2));
        let nx = dir.path().join("game.nx");
        to_nx(&set, Platform::Switch2, &nx);

        let reader = NxReader::open(File::open(&nx).unwrap()).unwrap();
        let s = reader.snapshots();
        let up = s
            .iter()
            .find(|x| x.program.map(|p| p.0) == Some(upgrade))
            .unwrap();
        let update = s.iter().find(|x| x.kind == SnapshotType::Update).unwrap();
        let base = s.iter().find(|x| x.kind == SnapshotType::Base).unwrap();

        assert_eq!(up.kind, SnapshotType::StandaloneUpdate);
        assert_eq!(up.program, Some((upgrade, ProgramKind::Primary)));
        assert_eq!(up.deps[0].kind, DependencyKind::Requires);
        assert_eq!(up.deps[0].target, update.identity);
        assert_eq!(base.program, Some((S1, ProgramKind::Auxiliary)));
        assert_eq!(update.program, Some((S1, ProgramKind::Auxiliary)));
        assert_eq!(reader.apps()[0].id, S1);

        let back = read(&nx, &mut Budget::default(), &mut Vec::new()).unwrap();
        let out = dir.path().join("out");
        raw::write(&back, &out, &NoProgress, &CancelToken::new()).unwrap();
        assert_eq!(tree_files(&out), tree_files(&src));
    }

    #[test]
    fn nup_converts_to_nx_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        dump(&src, 0x300, S2, false);
        let set = raw::scan(&src, &mut Vec::new()).unwrap();
        let nup_path = dir.path().join("game.nup");
        nup::write(
            &set,
            File::create_new(&nup_path).unwrap(),
            3,
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        let from_nup = nup::read(&nup_path, &mut Budget::default(), &mut Vec::new()).unwrap();
        let nx = dir.path().join("game.nx");
        to_nx(&from_nup, Platform::Switch2, &nx);
        let from_nx = read(&nx, &mut Budget::default(), &mut Vec::new()).unwrap();
        let again = dir.path().join("again.nup");
        nup::write(
            &from_nx,
            File::create_new(&again).unwrap(),
            3,
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();

        let out = dir.path().join("out");
        let last = nup::read(&again, &mut Budget::default(), &mut Vec::new()).unwrap();
        raw::write(&last, &out, &NoProgress, &CancelToken::new()).unwrap();

        assert_eq!(tree_files(&out), tree_files(&src));
    }

    fn snapshot(app: u64, entries: Vec<(TreeNode, Option<NxFileRef>)>) -> SnapshotSpec {
        SnapshotSpec {
            app,
            program: Some((app, ProgramKind::Primary)),
            kind: SnapshotType::Base,
            version: 0,
            content_id: [0; 16],
            addon_id: None,
            build_id: [0; 32],
            display_version: None,
            npdm: None,
            required_firmware: None,
            metadata: None,
            deps: Vec::new(),
            entries,
        }
    }

    fn archive(path: &Path, specs: Vec<SnapshotSpec>) {
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        let mut w = NxWriter::create(file, 3).unwrap();
        let (f, _) = w
            .add_file(&mut &b"data"[..], 4, &CancelToken::new())
            .unwrap();
        for mut spec in specs {
            spec.entries = vec![(
                TreeNode {
                    path: "romfs/a.bin".into(),
                    size: Some(4),
                },
                Some(f),
            )];
            w.set_app(AppSpec {
                platform: nxar::Platform::Switch2,
                id: spec.app,
            })
            .unwrap();
            w.add_snapshot(spec).unwrap();
        }
        w.finish().unwrap();
    }

    #[test]
    fn refuses_several_applications_and_native_snapshots_beside_trees() {
        let dir = tempfile::tempdir().unwrap();
        let two = dir.path().join("two.nx");
        archive(
            &two,
            vec![snapshot(S2, vec![]), snapshot(S2 + 0x2000, vec![])],
        );
        let mixed = dir.path().join("mixed.nx");
        let mut native = snapshot(S2, vec![]);
        native.content_id = [1; 16];
        let mut tree = snapshot(S2, vec![]);
        tree.kind = SnapshotType::Update;
        tree.version = 1;
        archive(&mixed, vec![native, tree]);

        for path in [two, mixed] {
            assert!(matches!(
                read(&path, &mut Budget::default(), &mut Vec::new()),
                Err(NxError::UnsupportedPackInput(_))
            ));
        }
    }

    fn writer(path: &Path) -> NxWriter {
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        NxWriter::create(file, 3).unwrap()
    }

    /// The plaintext meta and Program NCAs of a base whose ExeFS is
    /// `exefs(seed)`, by name.
    fn plain_base(seed: u32) -> [(String, Vec<u8>); 2] {
        let romfs = romfs_section(&romfs_image(&base_romfs(1)).0);
        let program = build_plaintext_nca(
            CONTENT_TYPE_PROGRAM,
            APP,
            &[pfs0_section(&exefs(seed)), romfs],
        );
        let records = [(content_id(&program), CNMT_CONTENT_TYPE_PROGRAM)];
        let cnmt = cnmt(
            CNMT_TYPE_APPLICATION,
            APP,
            0,
            0,
            &ext(PATCH, FIRMWARE, 0x10),
            &records,
        );
        let meta = build_plaintext_nca(
            CONTENT_TYPE_META,
            APP,
            &[pfs0_section(&[(format!("{APP:016x}.cnmt"), cnmt)])],
        );
        [
            (format!("{}.cnmt.nca", hex::encode(content_id(&meta))), meta),
            (
                format!("{}.nca", hex::encode(content_id(&program))),
                program,
            ),
        ]
    }

    /// A native .nx whose `k` snapshots, of distinct versions, all name the
    /// NCAs of one base when `shared`, else each its own base, whose
    /// tables are the same size.
    fn native_archive(path: &Path, k: u8, shared: bool) {
        let mut w = writer(path);
        w.set_app(AppSpec {
            platform: nxar::Platform::Switch1,
            id: APP,
        })
        .unwrap();
        for version in 0..k {
            let seed = if shared { 1 } else { u32::from(version) + 1 };
            let entries = plain_base(seed)
                .into_iter()
                .map(|(name, nca)| {
                    let size = nca.len() as u64;
                    let (f, _) = w
                        .add_file(&mut &nca[..], size, &CancelToken::new())
                        .unwrap();
                    let node = TreeNode {
                        path: name,
                        size: Some(size),
                    };
                    (node, Some(f))
                })
                .collect();
            let mut spec = snapshot(APP, entries);
            spec.version = u32::from(version);
            spec.content_id = [version + 1; 16];
            w.add_snapshot(spec).unwrap();
        }
        w.finish().unwrap();
    }

    #[test]
    fn native_snapshots_sharing_ncas_are_charged_per_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let two = dir.path().join("two.nx");
        native_archive(&two, 2, true);
        let six = dir.path().join("six.nx");
        native_archive(&six, 6, true);

        let set = read(&two, &mut Budget::default(), &mut Vec::new()).unwrap();
        let nodes = |p: &Package| p.tree.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
        assert_eq!(nodes(&set.packages[0]), nodes(&set.packages[1]));
        let one = set.packages[0].tree.len() as u64;
        let mut budget = Budget::limited(one, 2 * one, u64::MAX, u64::MAX);
        let err = read(&six, &mut budget, &mut Vec::new()).err().unwrap();

        assert!(err.to_string().contains("tree nodes"), "{err}");
    }

    #[test]
    fn native_snapshots_sharing_ncas_open_each_section_once() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one.nx");
        native_archive(&one, 1, true);
        let six = dir.path().join("six.nx");
        native_archive(&six, 6, true);
        let mut alone = Budget::default();
        read(&one, &mut alone, &mut Vec::new()).unwrap();
        let mut budget = Budget::default();

        let set = read(&six, &mut budget, &mut Vec::new()).unwrap();

        assert_eq!(budget.table_bytes(), alone.table_bytes());

        let Some(Archive::Sections(storages)) = &set.archive else {
            unreachable!()
        };
        // The ExeFS and RomFS of the one Program NCA.
        assert_eq!(storages.len(), 2);
        assert_eq!(set.packages.len(), 6);
        let sources = |p: &Package| p.tree.iter().map(|(_, s)| s.clone()).collect::<Vec<_>>();
        assert!(
            set.packages
                .iter()
                .all(|p| sources(p) == sources(&set.packages[0]))
        );
    }

    #[test]
    fn snapshots_with_own_nca_records_are_charged_their_table_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one.nx");
        native_archive(&one, 1, false);
        let six = dir.path().join("six.nx");
        native_archive(&six, 6, false);
        let mut alone = Budget::default();
        read(&one, &mut alone, &mut Vec::new()).unwrap();
        let tables = alone.table_bytes();
        assert!(tables > 0);
        let limited = |n| Budget::limited(u64::MAX, u64::MAX, u64::MAX, n);

        let err = read(&six, &mut limited(2 * tables), &mut Vec::new())
            .err()
            .unwrap();

        assert!(err.to_string().contains("table bytes"), "{err}");
        read(&six, &mut limited(6 * tables), &mut Vec::new()).unwrap();
    }

    #[test]
    fn an_icon_shared_by_snapshots_is_charged_per_use_and_kept_once() {
        let dir = tempfile::tempdir().unwrap();
        let icon = png(7);
        let read_k = |k: u32| {
            let path = dir.path().join(format!("{k}.nx"));
            let mut w = writer(&path);
            let (f, _) = w
                .add_file(&mut &b"data"[..], 4, &CancelToken::new())
                .unwrap();
            let media = w.add_media(MediaKind::Icon, icon.clone()).unwrap();
            w.set_app(AppSpec {
                platform: nxar::Platform::Switch2,
                id: S2,
            })
            .unwrap();
            for version in 0..k {
                let node = TreeNode {
                    path: "romfs/a.bin".into(),
                    size: Some(4),
                };
                let mut spec = snapshot(S2, vec![(node, Some(f))]);
                spec.version = version;
                spec.metadata = Some(SnapshotMetadata {
                    icon: Some(media),
                    ..SnapshotMetadata::default()
                });
                w.add_snapshot(spec).unwrap();
            }
            w.finish().unwrap();
            let meta = icon.len() as u64 * 5 / 2;
            read(
                &path,
                &mut Budget::limited(u64::MAX, u64::MAX, meta, u64::MAX),
                &mut Vec::new(),
            )
        };

        assert!(read_k(3).is_err());
        let set = read_k(2).unwrap();
        let icon = |i: usize| set.packages[i].meta.icon.clone().unwrap();
        assert!(Arc::ptr_eq(&icon(0), &icon(1)));
    }

    #[test]
    fn unknown_application_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "romfs/a.bin", b"a");
        let set = raw::scan(dir.path(), &mut Vec::new()).unwrap();

        assert!(check(&set).is_err());
    }
}
