//! Package set to and from a NUP container. Each package keeps its own
//! NPDM, NACP and build ID TLVs; the application's title, publisher,
//! display version and icons go on the base, or on the first package of a
//! container without one. Updates read from a NUP are overlays: the
//! update's ExeFS replaces the ExeFS below it and its RomFS shadows the
//! RomFS below it. Below an update is its base; below a Switch 2 upgrade
//! of a Switch 1 base is the newest Switch 1 update at or below its
//! version, else the base.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use super::model::{
    Archive, Budget, Counted, FileSource, Localized, Metadata, Package, PackageKind, PackageSet,
    expect_end, npdm_platform,
};
use super::nxar::switch2_program_of;
use crate::nintendo::nup::{
    Digest, FileId, NupError, NupKind, NupPackageSpec, NupReader, NupWriter, TLV_BUILD_ID,
    TLV_DISPLAY_VERSION, TLV_ICON, TLV_LOCALIZED_ICONS, TLV_LOCALIZED_TITLES, TLV_NACP, TLV_NPDM,
    TLV_PUBLISHER, TLV_TITLE_NAME, TreeNode, decode_localized, encode_localized,
};
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::models::npdm::{AcidProfile, Npdm};
use crate::util::{CancelToken, Cancelled, ProgressReporter};

type Tree = Vec<(TreeNode, Option<FileSource>)>;

/// Paths a removed-files warning names.
const NAMED_PATHS: usize = 3;
/// Updates a removed-files warning is written for; the rest are counted
/// in one line.
const NAMED_UPDATES: usize = 4;

/// Reads the NUP at `path` into a package set; the reader stays open as
/// the set's archive.
///
/// # Errors
///
/// NUP validation errors, a malformed localized TLV, an update that puts
/// a file where the tree below it has a folder (or the reverse), trees
/// resolving past `budget`, and I/O errors.
pub(crate) fn read(
    path: &Path,
    budget: &mut Budget,
    warnings: &mut Vec<String>,
) -> NxResult<PackageSet> {
    let reader = NupReader::open(File::open(path)?)?;
    let mut npdms = Vec::new();
    let mut packages = Vec::with_capacity(reader.packages().len());
    for (i, p) in reader.packages().iter().enumerate() {
        let kind = match p.kind {
            NupKind::Base => PackageKind::Base,
            NupKind::Update => PackageKind::Update,
            NupKind::Addon => PackageKind::Addon,
        };
        let meta = metadata(reader.meta(i)?)?;
        if kind != PackageKind::Addon
            && let Some(bytes) = &meta.npdm
        {
            match Npdm::parse(bytes) {
                Ok(npdm) => npdms.push(npdm),
                Err(err) => warnings.push(format!("package {i} ({:016x}): {err}", p.title_id)),
            }
        }
        packages.push(Package {
            kind,
            standalone: p.standalone,
            title_id: p.title_id,
            program: 0,
            version: p.version,
            tree: reader
                .tree(i)
                .into_iter()
                .map(|(node, id)| (node, id.map(FileSource::Nup)))
                .collect(),
            meta,
        });
    }
    let below = below(&packages);
    for (p, b) in packages.iter().zip(&below) {
        if b.is_none() {
            budget.tree(&p.tree)?;
        }
    }
    // Upgrades read over a resolved Switch 1 update, so those come last.
    let mut order: Vec<(bool, usize, usize)> = below
        .into_iter()
        .enumerate()
        .filter_map(|(i, b)| Some((packages[b?].kind == PackageKind::Update, i, b?)))
        .collect();
    order.sort_unstable();
    for (_, i, below) in order {
        budget.visit(packages[below].tree.len() as u64)?;
        let own = std::mem::take(&mut packages[i].tree);
        let tree = overlay(&packages[below].tree, own)?;
        budget.tree(&tree)?;
        packages[i].tree = tree;
    }
    let application_id = packages
        .iter()
        .filter(|p| p.kind != PackageKind::Addon)
        .min_by_key(|p| p.kind != PackageKind::Base)
        .map_or(0, |p| p.title_id);
    Ok(PackageSet {
        platform: npdm_platform(npdms.iter()),
        application_id,
        packages,
        archive: Some(Archive::Nup(reader)),
    })
}

/// The package each update is stored over in a NUP: the base, or for a
/// Switch 2 upgrade of the Switch 1 base (its NPDM names a Switch 2
/// program of the base's family with Switch 2 keys) the newest Switch 1
/// update at or below its version. `None` for the other packages and
/// without a base.
fn below(packages: &[Package]) -> Vec<Option<usize>> {
    let Some(base) = packages.iter().position(|p| p.kind == PackageKind::Base) else {
        return vec![None; packages.len()];
    };
    let upgrades: Vec<bool> = packages
        .iter()
        .map(|p| {
            p.kind == PackageKind::Update
                && p.meta
                    .npdm
                    .as_deref()
                    .and_then(|b| Npdm::parse(b).ok())
                    .is_some_and(|n| {
                        n.profile == AcidProfile::Rsa3072
                            && switch2_program_of(packages[base].title_id, n.program_id)
                    })
        })
        .collect();
    let mut legacy: Vec<(u32, usize)> = (0..packages.len())
        .filter(|&j| packages[j].kind == PackageKind::Update && !upgrades[j])
        .map(|j| (packages[j].version, j))
        .collect();
    legacy.sort_unstable();
    packages
        .iter()
        .zip(upgrades)
        .map(|(p, upgrade)| {
            if p.kind != PackageKind::Update || p.standalone {
                return None;
            }
            if !upgrade {
                return Some(base);
            }
            let newer = legacy.partition_point(|&(version, _)| version <= p.version);
            Some(newer.checked_sub(1).map_or(base, |k| legacy[k].1))
        })
        .collect()
}

fn metadata(tlvs: Vec<(u16, Vec<u8>)>) -> NxResult<Metadata> {
    let mut meta = Metadata::default();
    let mut tags = HashMap::new();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).ok();
    for (ty, payload) in tlvs {
        match ty {
            TLV_NPDM => meta.npdm = Some(payload.into()),
            TLV_NACP => meta.nacp = Some(payload.into()),
            TLV_ICON => meta.icon = Some(payload.into()),
            TLV_DISPLAY_VERSION => meta.display_version = text(payload),
            TLV_TITLE_NAME => meta.name = text(payload),
            TLV_PUBLISHER => meta.publisher = text(payload),
            TLV_BUILD_ID => meta.build_id = payload.try_into().ok(),
            TLV_LOCALIZED_TITLES => {
                for (tag, name) in decode_localized(&payload)? {
                    localized(&mut meta, &mut tags, tag).1 = text(name);
                }
            }
            TLV_LOCALIZED_ICONS => {
                for (tag, icon) in decode_localized(&payload)? {
                    localized(&mut meta, &mut tags, tag).2 = Some(icon.into());
                }
            }
            _ => {}
        }
    }
    meta.fill_from_nacp();
    Ok(meta)
}

/// The localized entry of `tag`, added when new; `tags` indexes
/// `meta.localized` by tag.
fn localized<'a>(
    meta: &'a mut Metadata,
    tags: &mut HashMap<String, usize>,
    tag: String,
) -> &'a mut Localized {
    let list = &mut meta.localized;
    let i = *tags.entry(tag).or_insert_with_key(|tag| {
        list.push((tag.clone(), None, None));
        list.len() - 1
    });
    &mut list[i]
}

/// Whether `path` is `root` or below it.
fn under(path: &str, root: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The complete tree of an update stored as changes to `below`. Only
/// ExeFS and RomFS inherit; the update's other folders are its own.
fn overlay(below: &Tree, mut update: Tree) -> NxResult<Tree> {
    let own: HashMap<String, bool> = update
        .iter()
        .map(|(node, _)| (node.path.clone(), node.size.is_none()))
        .collect();
    let replaces_exefs = own.contains_key("exefs");
    for (node, src) in below {
        if !(under(&node.path, "romfs") || !replaces_exefs && under(&node.path, "exefs")) {
            continue;
        }
        match own.get(&node.path) {
            None => update.push((node.clone(), src.clone())),
            Some(&dir) if dir == node.size.is_none() => {}
            Some(_) => {
                return Err(NupError::Malformed(
                    "an update file and a base folder share a path, or the reverse",
                )
                .into());
            }
        }
    }
    Ok(update)
}

/// Refuses what a NUP cannot hold: the programs of a Switch 2 Edition.
///
/// # Errors
///
/// [`NxError::EditionNeedsNx`] when the set has an Edition program.
pub(crate) fn check(set: &PackageSet) -> NxResult<()> {
    if set.packages.iter().any(|p| p.program != 0) {
        return Err(NxError::EditionNeedsNx);
    }
    Ok(())
}

/// Writes `set` as a NUP into `out`, reading every tree file once and
/// every section storage front to back. Warns for updates that lack RomFS
/// paths of the tree they are stored over, which readers see again.
///
/// # Errors
///
/// NUP writer errors, source read errors, and [`NxError::Cancelled`].
pub(crate) fn write(
    set: &PackageSet,
    out: File,
    level: i32,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<File> {
    warn_removed(set, progress, cancel)?;
    let app = set
        .packages
        .iter()
        .position(|p| p.kind == PackageKind::Base)
        .unwrap_or(0);
    let specs = set
        .packages
        .iter()
        .enumerate()
        .map(|(i, p)| {
            Ok(NupPackageSpec {
                title_id: p.title_id,
                version: p.version,
                kind: match p.kind {
                    PackageKind::Base => NupKind::Base,
                    PackageKind::Update => NupKind::Update,
                    PackageKind::Addon => NupKind::Addon,
                },
                standalone: p.standalone,
                meta: tlvs(&p.meta, i == app)?,
                tree: p.tree.iter().map(|(node, _)| node.clone()).collect(),
            })
        })
        .collect::<NxResult<Vec<_>>>()?;
    let (mut writer, ids) = NupWriter::create(out, specs, level)?;
    let mut files: Vec<(String, FileId, &FileSource)> = Vec::new();
    for (pkg, ids) in set.packages.iter().zip(ids) {
        let sources: HashMap<&str, &FileSource> = pkg
            .tree
            .iter()
            .filter_map(|(node, src)| Some((node.path.as_str(), src.as_ref()?)))
            .collect();
        files.extend(ids.into_iter().map(|(path, id)| {
            let src = sources[path.as_str()];
            (path, id, src)
        }));
    }
    // Front to back through each section storage across all packages,
    // which a solid NCZ needs; other sources keep the writer's order.
    files.sort_by_key(|(.., src)| src.position());
    // Packages sharing a source get the bytes stored for the first, so no
    // source is read twice, which would restart a solid NCZ.
    let mut written: HashMap<&FileSource, Digest> = HashMap::new();
    for (path, id, src) in files {
        if let Some(&digest) = written.get(src) {
            writer.link_file(id, digest)?;
            progress.inc(digest.size);
            continue;
        }
        let mut input = set.open(src)?;
        let digest = writer.write_file(
            id,
            &mut Counted {
                inner: &mut *input,
                progress,
            },
            cancel,
        )?;
        expect_end(&mut *input, &path)?;
        written.insert(src, digest);
    }
    Ok(writer.finish()?)
}

/// Names the RomFS paths the first [`NAMED_UPDATES`] updates lack of the
/// tree they are stored over, and counts the other updates lacking some.
/// Each tree below is indexed once, so the work stays linear in the trees.
///
/// # Errors
///
/// [`NxError::Cancelled`] once `cancel` fires.
fn warn_removed(
    set: &PackageSet,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<()> {
    fn romfs_paths(tree: &Tree) -> impl Iterator<Item = &str> {
        tree.iter()
            .map(|(n, _)| n.path.as_str())
            .filter(|path| under(path, "romfs"))
    }
    let mut indexed: HashMap<usize, HashSet<&str>> = HashMap::new();
    let mut warned = 0;
    for (p, below) in set.packages.iter().zip(below(&set.packages)) {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let Some(below) = below else {
            continue;
        };
        let paths = indexed
            .entry(below)
            .or_insert_with(|| romfs_paths(&set.packages[below].tree).collect());
        let hits = p
            .tree
            .iter()
            .filter(|(n, _)| paths.contains(n.path.as_str()))
            .count();
        let lost = paths.len().saturating_sub(hits);
        if lost == 0 {
            continue;
        }
        warned += 1;
        if warned > NAMED_UPDATES {
            continue;
        }
        let own: HashSet<&str> = p.tree.iter().map(|(n, _)| n.path.as_str()).collect();
        let named: Vec<&str> = romfs_paths(&set.packages[below].tree)
            .filter(|path| !own.contains(path))
            .take(NAMED_PATHS)
            .collect();
        progress.warn(&format!(
            "Update {:016x} v{} removes {lost} of the RomFS paths below it ({}); \
             a .nup cannot store removed files; readers will see them from the base",
            p.title_id,
            p.version,
            named.join(", ")
        ));
    }
    if warned > NAMED_UPDATES {
        progress.warn(&format!(
            "{} more updates remove RomFS paths; readers will see them from the base",
            warned - NAMED_UPDATES
        ));
    }
    Ok(())
}

fn tlvs(meta: &Metadata, app: bool) -> NxResult<Vec<(u16, Vec<u8>)>> {
    let text = |s: &Option<String>| s.clone().map(String::into_bytes);
    let blob = |b: &Option<Arc<[u8]>>| b.as_deref().map(<[u8]>::to_vec);
    let mut out: Vec<(u16, Option<Vec<u8>>)> = vec![
        (TLV_NPDM, blob(&meta.npdm)),
        (TLV_NACP, blob(&meta.nacp)),
        (TLV_BUILD_ID, meta.build_id.map(Vec::from)),
    ];
    if app {
        let titles: Vec<(String, Vec<u8>)> = meta
            .localized
            .iter()
            .filter_map(|(tag, name, _)| Some((tag.clone(), name.clone()?.into_bytes())))
            .collect();
        let icons: Vec<(String, Vec<u8>)> = meta
            .localized
            .iter()
            .filter_map(|(tag, _, icon)| Some((tag.clone(), icon.as_deref()?.to_vec())))
            .collect();
        out.extend([
            (TLV_ICON, blob(&meta.icon)),
            (TLV_DISPLAY_VERSION, text(&meta.display_version)),
            (TLV_TITLE_NAME, text(&meta.name)),
            (TLV_PUBLISHER, text(&meta.publisher)),
            (
                TLV_LOCALIZED_TITLES,
                (!titles.is_empty())
                    .then(|| encode_localized(&titles))
                    .transpose()?,
            ),
            (
                TLV_LOCALIZED_ICONS,
                (!icons.is_empty())
                    .then(|| encode_localized(&icons))
                    .transpose()?,
            ),
        ]);
    }
    Ok(out
        .into_iter()
        .filter_map(|(ty, payload)| Some((ty, payload?)))
        .collect())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Read;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::nintendo::nx::models::npdm::tests::npdm;
    use crate::nintendo::nx::pack::raw;
    use crate::nintendo::nx::pack::test_fixtures::{dump, files, put};
    use crate::nintendo::nx::test_fixtures::WarnRecorder;
    use crate::nintendo::nx::walker::NcaInput;
    use crate::util::NoProgress;

    const S1: u64 = 0x0100_AAAA_0001_0000;
    const S2: u64 = 0x0400_AAAA_0001_0000;

    fn to_nup(set: &PackageSet, path: &Path) {
        let file = File::create_new(path).unwrap();
        write(set, file, 3, &NoProgress, &CancelToken::new()).unwrap();
    }

    /// Kind, title ID, version, NPDM and files of one stored package.
    type Stored<'a> = (
        NupKind,
        u64,
        u32,
        Option<Vec<u8>>,
        &'a [(&'a str, &'a [u8])],
    );

    /// Writes `packages` into a NUP at `path` as they are given, so an
    /// update holds only what it changes.
    fn stored_nup(path: &Path, packages: &[Stored]) {
        let specs = packages
            .iter()
            .map(|(kind, title_id, version, npdm, files)| NupPackageSpec {
                title_id: *title_id,
                version: *version,
                kind: *kind,
                standalone: false,
                meta: npdm.iter().map(|b| (TLV_NPDM, b.clone())).collect(),
                tree: files
                    .iter()
                    .map(|(path, data)| TreeNode {
                        path: (*path).into(),
                        size: Some(data.len() as u64),
                    })
                    .collect(),
            })
            .collect();
        let (mut writer, ids) =
            NupWriter::create(File::create_new(path).unwrap(), specs, 3).unwrap();
        for (package, ids) in packages.iter().zip(ids) {
            for (path, id) in ids {
                let data = package.4.iter().find(|(p, _)| *p == path).unwrap().1;
                writer
                    .write_file(id, &mut &data[..], &CancelToken::new())
                    .unwrap();
            }
        }
        writer.finish().unwrap();
    }

    /// The files of package `i` of `set` by path.
    fn contents(set: &PackageSet, i: usize) -> BTreeMap<String, Vec<u8>> {
        set.packages[i]
            .tree
            .iter()
            .filter_map(|(node, src)| {
                let mut bytes = Vec::new();
                set.open(src.as_ref()?)
                    .unwrap()
                    .read_to_end(&mut bytes)
                    .unwrap();
                Some((node.path.clone(), bytes))
            })
            .collect()
    }

    #[test]
    fn raw_dump_round_trips_through_nup() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        dump(&src, 0x300, S2, false);
        let set = raw::scan(&src, &mut Vec::new()).unwrap();
        let nup = dir.path().join("game.nup");
        to_nup(&set, &nup);

        let back = read(&nup, &mut Budget::default(), &mut Vec::new()).unwrap();
        let out = dir.path().join("out");
        raw::write(&back, &out, &NoProgress, &CancelToken::new()).unwrap();

        assert_eq!(files(&out), files(&src));
        assert_eq!(back.platform, set.platform);
        assert_eq!(back.application_id, S2);
        let base = &back.packages[0].meta;
        assert_eq!(base.name.as_deref(), Some("Test Game"));
        assert_eq!(base.display_version.as_deref(), Some("1.0.0"));
        assert_eq!(base.build_id, Some([0x42; 32]));
        assert_eq!(back.packages[1].meta.name.as_deref(), Some("Test Game v2"));
    }

    #[test]
    fn app_tlvs_go_on_the_base_only() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        dump(&src, 0x300, S2, false);
        let set = raw::scan(&src, &mut Vec::new()).unwrap();
        let nup = dir.path().join("game.nup");
        to_nup(&set, &nup);

        let reader = NupReader::open(File::open(&nup).unwrap()).unwrap();
        let types = |i| -> Vec<u16> { reader.meta(i).unwrap().iter().map(|t| t.0).collect() };

        assert_eq!(types(0), [1, 2, 3, 4, 5, 6, 7, 9, 10]);
        assert_eq!(types(1), [1, 2, 7]);
        assert!(types(2).is_empty());
    }

    #[test]
    fn stored_updates_read_as_overlays_on_their_base() {
        let dir = tempfile::tempdir().unwrap();
        let nup = dir.path().join("game.nup");
        stored_nup(
            &nup,
            &[
                (
                    NupKind::Base,
                    S1,
                    0,
                    None,
                    &[
                        ("exefs/main", b"old main"),
                        ("exefs/rtld", b"old rtld"),
                        ("romfs/a.bin", b"a"),
                        ("romfs/b.bin", b"b"),
                        ("data/x.bin", b"x"),
                    ],
                ),
                (
                    NupKind::Update,
                    S1,
                    1,
                    None,
                    &[("exefs/main", b"new main"), ("romfs/b.bin", b"b2")],
                ),
                (NupKind::Update, S1, 2, None, &[("romfs/c.bin", b"c")]),
            ],
        );

        let set = read(&nup, &mut Budget::default(), &mut Vec::new()).unwrap();

        let v1 = contents(&set, 1);
        let v2 = contents(&set, 2);
        assert_eq!(
            v1.keys().collect::<Vec<_>>(),
            ["exefs/main", "romfs/a.bin", "romfs/b.bin"]
        );
        assert_eq!(v1["exefs/main"], b"new main");
        assert_eq!(v1["romfs/b.bin"], b"b2");
        assert_eq!(
            v2.keys().collect::<Vec<_>>(),
            [
                "exefs/main",
                "exefs/rtld",
                "romfs/a.bin",
                "romfs/b.bin",
                "romfs/c.bin"
            ]
        );
        assert_eq!(v2["exefs/main"], b"old main");
    }

    #[test]
    fn removed_update_files_are_warned_and_read_back_from_the_base() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        put(&src, "base/romfs/a.bin", b"a");
        put(&src, "base/romfs/b.bin", b"b");
        put(&src, "updates/1/romfs/b.bin", b"b2");
        let set = raw::scan(&src, &mut Vec::new()).unwrap();
        let nup = dir.path().join("game.nup");
        let recorder = WarnRecorder::default();

        write(
            &set,
            File::create_new(&nup).unwrap(),
            3,
            &recorder,
            &CancelToken::new(),
        )
        .unwrap();

        let warnings = recorder.warnings.into_inner().unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("removes 1 of the RomFS paths below it (romfs/a.bin)")
                && warnings[0].contains("cannot store removed files"),
            "{warnings:?}"
        );
        let back = read(&nup, &mut Budget::default(), &mut Vec::new()).unwrap();
        assert_eq!(contents(&back, 1)["romfs/a.bin"], b"a");
    }

    #[test]
    fn removed_files_are_named_for_four_updates_then_counted() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        put(&src, "base/romfs/a.bin", b"a");
        put(&src, "base/romfs/b.bin", b"b");
        for version in 1..=10 {
            put(&src, &format!("updates/{version}/romfs/b.bin"), b"b2");
        }
        let set = raw::scan(&src, &mut Vec::new()).unwrap();
        let recorder = WarnRecorder::default();

        warn_removed(&set, &recorder, &CancelToken::new()).unwrap();

        let warnings = recorder.warnings.into_inner().unwrap();
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert!(
            warnings[..4]
                .iter()
                .all(|w| w.contains("removes 1 of the RomFS paths below it (romfs/a.bin)")),
            "{warnings:?}"
        );
        assert!(
            warnings[4].starts_with("6 more updates remove RomFS paths"),
            "{warnings:?}"
        );
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(matches!(
            warn_removed(&set, &NoProgress, &cancel),
            Err(NxError::Cancelled(_))
        ));
    }

    #[test]
    fn overlays_are_charged_for_the_tree_they_walk() {
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<String> = (0..10)
            .map(|i| format!("romfs/f{i}"))
            .chain((0..26).map(|i| format!("data/d{i}")))
            .collect();
        let mut base: Vec<(&str, &[u8])> = vec![("exefs/main", b"main")];
        base.extend(names.iter().map(|n| (n.as_str(), &b"x"[..])));
        let changed: &[(&str, &[u8])] = &[("romfs/f0", b"y")];
        let nup = |name: &str, updates: u32, files: &[(&str, &[u8])]| {
            let path = dir.path().join(name);
            let mut packages: Vec<Stored> = vec![(NupKind::Base, S1, 0, None, &base)];
            packages.extend((1..=updates).map(|v| (NupKind::Update, S1, v, None, files)));
            stored_nup(&path, &packages);
            path
        };
        let delta = nup("delta.nup", 2, changed);
        let empty = nup("empty.nup", 10, &[]);

        let set = read(
            &delta,
            &mut Budget::limited(50, 200, u64::MAX, u64::MAX),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(set.packages[0].tree.len(), 40);
        let err = read(
            &empty,
            &mut Budget::limited(50, 200, u64::MAX, u64::MAX),
            &mut Vec::new(),
        )
        .err()
        .unwrap();

        assert!(err.to_string().contains("tree nodes"), "{err}");
    }

    #[test]
    fn a_switch_2_upgrade_reads_over_the_newest_switch_1_update_below_it() {
        let dir = tempfile::tempdir().unwrap();
        let nup = dir.path().join("game.nup");
        let s1 = || Some(npdm(0x200, S1));
        stored_nup(
            &nup,
            &[
                (
                    NupKind::Base,
                    S1,
                    0,
                    s1(),
                    &[("romfs/a.bin", b"a0"), ("romfs/b.bin", b"b0")],
                ),
                (
                    NupKind::Update,
                    S1,
                    1 << 16,
                    s1(),
                    &[("romfs/a.bin", b"a1")],
                ),
                (
                    NupKind::Update,
                    S2,
                    2 << 16,
                    Some(npdm(0x300, S2)),
                    &[("romfs/c.bin", b"c")],
                ),
                (
                    NupKind::Update,
                    S1,
                    3 << 16,
                    s1(),
                    &[("romfs/a.bin", b"a3")],
                ),
            ],
        );

        let set = read(&nup, &mut Budget::default(), &mut Vec::new()).unwrap();

        let upgrade = set.packages.iter().position(|p| p.title_id == S2).unwrap();
        let got = contents(&set, upgrade);
        assert_eq!(
            got.keys().collect::<Vec<_>>(),
            ["romfs/a.bin", "romfs/b.bin", "romfs/c.bin"]
        );
        assert_eq!(got["romfs/a.bin"], b"a1");
        assert_eq!(got["romfs/b.bin"], b"b0");
    }

    /// A section storage that refuses reads behind the previous one, as a
    /// solid NCZ budgets them.
    struct ForwardOnly {
        data: Vec<u8>,
        next: AtomicU64,
    }

    impl NcaInput for ForwardOnly {
        fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> NxResult<()> {
            let end = offset + buf.len() as u64;
            if offset < self.next.swap(end, Ordering::Relaxed) {
                return Err(std::io::Error::other("read behind the previous one").into());
            }
            buf.copy_from_slice(&self.data[offset as usize..end as usize]);
            Ok(())
        }
    }

    #[test]
    fn packages_sharing_a_storage_read_it_front_to_back() {
        let package = |kind, file: &str, offset| Package {
            kind,
            standalone: false,
            title_id: S1,
            program: 0,
            version: u32::from(kind == PackageKind::Update),
            tree: vec![
                (
                    TreeNode {
                        path: "romfs".into(),
                        size: None,
                    },
                    None,
                ),
                (
                    TreeNode {
                        path: format!("romfs/{file}"),
                        size: Some(8),
                    },
                    Some(FileSource::Section {
                        storage: 0,
                        offset,
                        size: 8,
                    }),
                ),
            ],
            meta: Metadata::default(),
        };
        let storage = ForwardOnly {
            data: (0..16).collect(),
            next: AtomicU64::new(0),
        };
        let set = PackageSet {
            platform: None,
            application_id: S1,
            packages: vec![
                package(PackageKind::Base, "late.bin", 8),
                package(PackageKind::Update, "early.bin", 0),
            ],
            archive: Some(Archive::Sections(vec![Box::new(storage)])),
        };

        let result = write(
            &set,
            tempfile::tempfile().unwrap(),
            3,
            &NoProgress,
            &CancelToken::new(),
        );

        assert!(result.is_ok(), "{:?}", result.err());
    }

    #[test]
    fn a_section_two_packages_share_is_read_once() {
        let dir = tempfile::tempdir().unwrap();
        let package = |kind| Package {
            kind,
            standalone: false,
            title_id: S1,
            program: 0,
            version: u32::from(kind == PackageKind::Update),
            tree: vec![(
                TreeNode {
                    path: "romfs/a.bin".into(),
                    size: Some(8),
                },
                Some(FileSource::Section {
                    storage: 0,
                    offset: 0,
                    size: 8,
                }),
            )],
            meta: Metadata::default(),
        };
        let storage = ForwardOnly {
            data: (0..8).collect(),
            next: AtomicU64::new(0),
        };
        let set = PackageSet {
            platform: None,
            application_id: S1,
            packages: vec![package(PackageKind::Base), package(PackageKind::Update)],
            archive: Some(Archive::Sections(vec![Box::new(storage)])),
        };
        let nup = dir.path().join("game.nup");

        to_nup(&set, &nup);

        let back = read(&nup, &mut Budget::default(), &mut Vec::new()).unwrap();
        assert_eq!(
            contents(&back, 1)["romfs/a.bin"],
            (0..8).collect::<Vec<u8>>()
        );
    }

    #[test]
    fn overlay_refuses_a_file_over_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        put(&src, "base/romfs/a/b.bin", b"b");
        put(&src, "updates/1/romfs/a", b"file");
        let set = raw::scan(&src, &mut Vec::new()).unwrap();
        let nup = dir.path().join("game.nup");
        to_nup(&set, &nup);

        assert!(read(&nup, &mut Budget::default(), &mut Vec::new()).is_err());
    }

    #[test]
    fn edition_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        dump(dir.path(), 0x300, S2, true);
        let set = raw::scan(dir.path(), &mut Vec::new()).unwrap();

        assert!(matches!(check(&set), Err(NxError::EditionNeedsNx)));
    }

    #[test]
    fn corrupt_source_fails_the_write() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        put(&src, "romfs/a.bin", &[7; 64]);
        let set = raw::scan(&src, &mut Vec::new()).unwrap();
        put(&src, "romfs/a.bin", &[7; 65]);

        let result = write(
            &set,
            tempfile::tempfile().unwrap(),
            3,
            &NoProgress,
            &CancelToken::new(),
        );

        assert!(result.is_err());
    }
}
