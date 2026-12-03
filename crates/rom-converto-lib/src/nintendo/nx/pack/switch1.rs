//! Switch 1 containers (NSP, NSZ, XCI, XCZ, DNSP, DXCI) and native NX
//! snapshots as package sets. Every package is a complete tree read from
//! the decrypted NCAs in place, as `nx extract` writes it: a base
//! program's ExeFS and RomFS, an update's own ExeFS (else its base's) and
//! its RomFS patched over the base, a DLC's RomFS. Display metadata comes
//! from each package's Control NCA, the NPDM and build ID from its ExeFS,
//! versions and IDs from its CNMT.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::is_tree_folder;
use super::model::{Archive, Budget, FileSource, Metadata, Package, PackageKind, PackageSet};
use crate::nintendo::nup::TreeNode;
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::extract::{NxExtractPart, NxExtractParts, OpenKey, PlainNcas, plan_ncas};
use crate::nintendo::nx::models::npdm::{MAX_NPDM_SIZE, NSO_BUILD_ID_END, Platform, nso_build_id};
use crate::nintendo::nx::romfs::Tree;
use crate::nintendo::nx::walker::NcaInput;
use crate::nintendo::nxar::SnapshotType;
use crate::nintendo::nxar::native::{NativePlan, Planned};
use crate::util::CancelToken;
use crate::util::fs::{is_os_junk_dir, is_os_junk_file};

const EXTENSIONS: [&str; 6] = ["nsp", "nsz", "xci", "xcz", "dnsp", "dxci"];

/// Whether `path` names a Switch container by its extension.
pub(crate) fn is_container(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The containers anywhere below `dir`, sorted, or `None` when it is a RAW
/// dump folder: it has an `exefs` or `romfs` folder at its root, or no
/// container below it. The search skips symlinks and OS junk and never
/// enters an `exefs`, `romfs` or `program<N>` folder, which marks a RAW
/// dump tree.
///
/// # Errors
///
/// [`NxError::UnsupportedPackInput`] when `dir` holds both containers and
/// RAW dump trees; I/O errors listing it.
pub(crate) fn folder_containers(dir: &Path) -> NxResult<Option<Vec<PathBuf>>> {
    let is_dir = |name| fs::symlink_metadata(dir.join(name)).is_ok_and(|m| m.is_dir());
    if ["exefs", "romfs"].into_iter().any(is_dir) {
        return Ok(None);
    }
    let mut files = Vec::new();
    let mut trees = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry.file_name();
            let name = name.to_str().unwrap_or_default();
            if kind.is_dir() {
                if is_tree_folder(name) {
                    trees.push(entry.path());
                } else if !is_os_junk_dir(name) {
                    pending.push(entry.path());
                }
            } else if kind.is_file() && !is_os_junk_file(name) && is_container(&entry.path()) {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    match (files.first(), trees.iter().min()) {
        (None, _) => Ok(None),
        (Some(_), None) => Ok(Some(files)),
        (Some(file), Some(tree)) => Err(NxError::UnsupportedPackInput(format!(
            "{} holds both Switch containers ({}) and a RAW dump tree ({}); pack them separately",
            dir.display(),
            file.display(),
            tree.display()
        ))),
    }
}

/// The application and snapshots of the one game `plan` holds.
///
/// # Errors
///
/// [`NxError::UnsupportedPackInput`] when the inputs hold several games.
pub(crate) fn one_game(plan: &NativePlan) -> NxResult<(u64, &[Planned])> {
    match plan.apps.iter().collect::<Vec<_>>()[..] {
        [(&app, planned)] => Ok((app, planned)),
        ref apps => Err(NxError::UnsupportedPackInput(format!(
            "the inputs hold {} games; pack one game at a time",
            apps.len()
        ))),
    }
}

/// The package set of the game `plan` holds, its trees read from the
/// decrypted inputs in place.
///
/// # Errors
///
/// [`NxError::UnsupportedPackInput`] for several games or several base
/// versions; extract planning errors, malformed filesystems, and trees or
/// metadata past `budget`.
pub(crate) fn package_set(
    plan: &NativePlan,
    budget: &mut Budget,
    warnings: &mut Vec<String>,
) -> NxResult<PackageSet> {
    let (app, planned) = one_game(plan)?;
    let mut bases: Vec<usize> = planned
        .iter()
        .map(|p| p.meta)
        .filter(|&m| plan.metas[m].kind == SnapshotType::Base)
        .collect();
    bases.sort_unstable();
    bases.dedup();
    if bases.len() > 1 {
        return Err(NxError::UnsupportedPackInput(format!(
            "the inputs hold {} base versions of {app:016x}; pack one",
            bases.len()
        )));
    }
    let mut sections = Sections::default();
    let mut packages = Vec::with_capacity(planned.len());
    for p in planned {
        let m = &plan.metas[p.meta];
        let ncas = p
            .files
            .iter()
            .map(|name| {
                let (input, offset, size) =
                    plan.nca(name).expect("planned NCAs are among the inputs");
                (name.clone(), input, offset, size)
            })
            .collect();
        let content = content(
            Path::new(&format!("{:016x} v{}", m.title_id, m.version)),
            ncas,
            Some(p.program.map_or(m.title_id, |(id, _)| id)),
            &mut sections,
            budget,
            warnings,
        )?;
        let mut meta = Metadata {
            npdm: content.npdm,
            build_id: content.build_id,
            ..Metadata::default()
        };
        if let Some(control) = &p.control {
            meta.nacp = Some(control.nacp.clone());
            meta.localized = control
                .icons
                .iter()
                .map(|(language, icon)| (language.tag().to_owned(), None, Some(icon.clone())))
                .collect();
        }
        meta.fill_from_nacp();
        packages.push(Package {
            kind: match m.kind {
                SnapshotType::Base => PackageKind::Base,
                SnapshotType::Dlc => PackageKind::Addon,
                _ => PackageKind::Update,
            },
            standalone: false,
            title_id: content.title_id,
            program: p.program.map_or(0, |(_, offset)| offset),
            version: m.version,
            tree: content.tree,
            meta,
        });
    }
    packages.sort_by_key(|p| (p.kind, p.version, p.program, p.title_id));
    Ok(PackageSet {
        platform: Some(Platform::Switch1),
        application_id: app,
        packages,
        archive: Some(Archive::Sections(sections.storages)),
    })
}

/// The section storages of a set. Each distinct section is opened once,
/// and every package naming it shares its storage and listing. Keys hold
/// their sources, so an address cannot come back as another source.
#[derive(Default)]
pub(crate) struct Sections {
    pub storages: Vec<Box<dyn NcaInput>>,
    /// The storage index of each opened section, `None` when it lists no
    /// files, and its listing.
    opened: HashMap<OpenKey, (Option<usize>, Tree)>,
}

/// One package's tree and what its ExeFS tells.
pub(crate) struct Content {
    pub title_id: u64,
    pub tree: Vec<(TreeNode, Option<FileSource>)>,
    pub npdm: Option<Arc<[u8]>>,
    pub build_id: Option<[u8; 32]>,
}

/// The ExeFS and RomFS of title `title` among the decrypted `ncas`, given
/// as `(name, input, offset, size)`, as tree nodes over the storages of
/// `sections`. An update program's content is filed under the
/// program it updates; `None` takes the one title the NCAs hold. An
/// update's RomFS is patched over its base, and an update without an ExeFS
/// has its base's. `label` names the NCAs in messages. The table bytes,
/// listing and storage tables of each section opened, the NPDM and the
/// tree are charged to `budget`.
///
/// # Errors
///
/// [`NxError::UnsupportedPackInput`] when `title` is `None` and the NCAs
/// hold several titles; extract planning errors, malformed filesystems,
/// work past `budget`, and I/O errors.
pub(crate) fn content(
    label: &Path,
    ncas: PlainNcas,
    title: Option<u64>,
    sections: &mut Sections,
    budget: &mut Budget,
    warnings: &mut Vec<String>,
) -> NxResult<Content> {
    let parts = NxExtractParts {
        romfs: true,
        exefs: true,
    };
    let plan = plan_ncas(label, ncas, Path::new(""), parts)?;
    warnings.extend(plan.warnings.iter().cloned());
    let mut out = Content {
        title_id: title.unwrap_or(0),
        tree: Vec::new(),
        npdm: None,
        build_id: None,
    };
    let cancel = CancelToken::new();
    for target in &plan.targets {
        match title {
            Some(id) if target.title_id != id => continue,
            None if out.title_id != 0 && target.title_id != out.title_id => {
                return Err(NxError::UnsupportedPackInput(format!(
                    "{} holds the content of several titles",
                    label.display()
                )));
            }
            _ => out.title_id = target.title_id,
        }
        let (index, tree) = match sections.opened.entry(target.open_key()) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let mut charge = |n| budget.tables(n);
                let (storage, tree) =
                    target.open_charged(&plan.keys, &cancel, Some(&mut charge))?;
                // Opening parsed the storage tables even when nothing is kept.
                budget.visit(storage.table_entries())?;
                let index = if tree.files.is_empty() {
                    budget.visit(tree.dirs.len() as u64)?;
                    None
                } else {
                    sections.storages.push(storage);
                    Some(sections.storages.len() - 1)
                };
                e.insert((index, tree))
            }
        };
        let Some(index) = *index else {
            continue;
        };
        let storage = &sections.storages[index];
        let (root, exefs) = match target.part {
            NxExtractPart::Exefs => ("exefs", true),
            NxExtractPart::Romfs => ("romfs", false),
        };
        out.tree.push((dir(root.into()), None));
        for path in &tree.dirs {
            out.tree.push((dir(tree_path(root, path)?), None));
        }
        for file in &tree.files {
            let read = |len: usize| -> NxResult<Vec<u8>> {
                let mut bytes = vec![0u8; len];
                storage.read_exact_at(&mut bytes, file.offset)?;
                Ok(bytes)
            };
            if exefs && file.path == Path::new("main.npdm") {
                if file.size > MAX_NPDM_SIZE as u64 {
                    warnings.push(format!(
                        "{}: main.npdm is larger than 1 MiB; ignored",
                        label.display()
                    ));
                } else {
                    budget.meta(file.size)?;
                    out.npdm = Some(read(file.size as usize)?.into());
                }
            } else if exefs && file.path == Path::new("main") {
                let len = file.size.min(NSO_BUILD_ID_END as u64) as usize;
                out.build_id = nso_build_id(&read(len)?);
            }
            let node = TreeNode {
                path: tree_path(root, &file.path)?,
                size: Some(file.size),
            };
            let src = FileSource::Section {
                storage: index,
                offset: file.offset,
                size: file.size,
            };
            out.tree.push((node, Some(src)));
        }
    }
    budget.tree(&out.tree)?;
    Ok(out)
}

fn dir(path: String) -> TreeNode {
    TreeNode { path, size: None }
}

/// `root/` and `path` joined with `/`.
fn tree_path(root: &str, path: &Path) -> NxResult<String> {
    let mut out = root.to_owned();
    for part in path.components() {
        let part = part
            .as_os_str()
            .to_str()
            .ok_or_else(|| NxError::UnsafeEntryName(path.display().to_string()))?;
        out.push('/');
        out.push_str(part);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use tempfile::TempDir;

    use super::*;
    use crate::nintendo::nx::compress::{NxCompressOptions, compress_container};
    use crate::nintendo::nx::decrypt::decrypt_container;
    use crate::nintendo::nx::extract::{extract_planned_async, plan_extract};
    use crate::nintendo::nx::models::cnmt::{CNMT_CONTENT_TYPE_PROGRAM, CNMT_TYPE_APPLICATION};
    use crate::nintendo::nx::pack::test_fixtures::{dump, files};
    use crate::nintendo::nx::pack::{
        PackFormat, PackInputKind, nup, pack_async, plan_pack, plan_rebuild, plan_unpack,
        rebuild_async, unpack_async,
    };
    use crate::nintendo::nx::test_fixtures::titles::*;
    use crate::nintendo::nx::test_fixtures::{
        build_test_nsp, build_test_xci_partitions, synthetic_keyset,
    };
    use crate::nintendo::nxar::native::plan_native;
    use crate::util::NoProgress;

    type Files = BTreeMap<String, Vec<u8>>;

    struct Game {
        dir: TempDir,
        base: PathBuf,
        update: PathBuf,
        dlc: PathBuf,
    }

    impl Game {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let write = |name: &str, members: &[(String, Vec<u8>)]| {
                let path = dir.path().join(name);
                fs::write(&path, build_test_nsp(members)).unwrap();
                path
            };
            let base = write("base.nsp", &base_title());
            let update = write("update.nsp", &update_title());
            let dlc = write("dlc.nsp", &dlc_title());
            Self {
                dir,
                base,
                update,
                dlc,
            }
        }

        fn inputs(&self) -> Vec<PathBuf> {
            vec![self.base.clone(), self.update.clone(), self.dlc.clone()]
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        async fn extracted(&self, label: &str, inputs: &[PathBuf]) -> Files {
            let out = self.path(&format!("extract-{label}"));
            let parts = NxExtractParts {
                romfs: true,
                exefs: true,
            };
            let plan = plan_extract(inputs, &out, parts, &synthetic_keyset()).unwrap();
            extract_planned_async(plan, &NoProgress, CancelToken::new())
                .await
                .unwrap();
            files(&out)
        }

        /// What packing then unpacking must write: `nx extract`'s output for
        /// the base alone, the patched update and the DLC, in the RAW layout.
        async fn expected(&self) -> (Files, Files) {
            let mut game = under(
                &self
                    .extracted("base", std::slice::from_ref(&self.base))
                    .await,
                APP,
                "base",
            );
            let update = self
                .extracted("update", &[self.base.clone(), self.update.clone()])
                .await;
            game.extend(under(&update, APP, &format!("updates/{V1}")));
            let dlc = self.extracted("dlc", std::slice::from_ref(&self.dlc)).await;
            let dlc = under(&dlc, DLC, &format!("dlc/{DLC:016x}/0"));
            (game, dlc)
        }
    }

    /// The files of `files` below `<TITLE>/`, moved below `dest/`.
    fn under(files: &Files, title: u64, dest: &str) -> Files {
        let prefix = format!("{title:016X}/");
        files
            .iter()
            .filter_map(|(path, data)| {
                let rest = path.strip_prefix(&prefix)?;
                Some((format!("{dest}/{rest}"), data.clone()))
            })
            .collect()
    }

    async fn pack(inputs: &[PathBuf], output: &Path, format: PackFormat) -> NxResult<()> {
        let plan = plan_pack(
            inputs,
            output.to_path_buf(),
            format,
            Platform::Switch1,
            Some(synthetic_keyset()),
        )?;
        pack_async(plan, 3, false, &NoProgress, CancelToken::new()).await
    }

    /// Unpacks `archive` into `out` and returns its ExeFS and RomFS files.
    async fn unpack(archive: &Path, out: &Path) -> Files {
        let plan = plan_unpack(archive, out.to_path_buf()).unwrap();
        unpack_async(plan, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        files(out)
            .into_iter()
            .filter(|(path, _)| path.split('/').any(|p| p == "exefs" || p == "romfs"))
            .collect()
    }

    #[tokio::test]
    async fn containers_unpack_to_the_trees_nx_extract_writes() {
        let g = Game::new();
        let (mut want, dlc) = g.expected().await;
        want.extend(dlc);
        assert!(want.contains_key(&format!("updates/{V1}/romfs/new/d.bin")));

        for (name, format) in [("game.nup", PackFormat::Nup), ("game.nx", PackFormat::Nx)] {
            let archive = g.path(name);
            pack(&g.inputs(), &archive, format).await.unwrap();
            let out = g.path(&format!("out-{name}"));
            assert_eq!(unpack(&archive, &out).await, want, "{name}");
            assert_eq!(
                fs::read(out.join(format!("updates/{V1}/control.nacp"))).unwrap(),
                nacp("Game Plus", "1.1.0"),
                "{name}"
            );
            assert_eq!(
                fs::read(out.join("base/icon_AmericanEnglish.dat")).unwrap(),
                png(7),
                "{name}"
            );
        }
        let from_nx = g.path("from-nx.nup");
        let plan = plan_pack(
            &[g.path("game.nx")],
            from_nx.clone(),
            PackFormat::Nup,
            Platform::Switch1,
            None,
        )
        .unwrap();
        pack_async(plan, 3, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(unpack(&from_nx, &g.path("out-from-nx")).await, want);
        assert!(matches!(
            pack(&[g.path("game.nx")], &g.path("again.nx"), PackFormat::Nx).await,
            Err(NxError::SameFormat("nx"))
        ));
    }

    #[tokio::test]
    async fn nup_packages_carry_their_own_metadata() {
        let g = Game::new();
        let nup_path = g.path("game.nup");
        let plan = plan_pack(
            &g.inputs(),
            nup_path.clone(),
            PackFormat::Nup,
            Platform::Switch1,
            Some(synthetic_keyset()),
        )
        .unwrap();
        assert_eq!(plan.input, PackInputKind::Container);
        pack_async(plan, 3, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let set = nup::read(&nup_path, &mut Budget::default(), &mut Vec::new()).unwrap();

        let summary: Vec<_> = set
            .packages
            .iter()
            .map(|p| (p.kind, p.title_id, p.version, p.meta.name.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                (PackageKind::Base, APP, 0, Some("Game")),
                (PackageKind::Update, APP, V1, Some("Game Plus")),
                (PackageKind::Addon, DLC, 0, None),
            ]
        );
        let [base, update, _] = &set.packages[..] else {
            unreachable!()
        };
        let npdm = |seed| exefs(seed)[1].1.clone();
        let build_id = |seed| -> [u8; 32] { nso(seed)[0x40..0x60].try_into().unwrap() };
        assert_eq!(base.meta.npdm.as_deref(), Some(&npdm(1)[..]));
        assert_eq!(base.meta.build_id, Some(build_id(1)));
        assert_eq!(base.meta.display_version.as_deref(), Some("1.0.0"));
        assert_eq!(base.meta.icon.as_deref(), Some(&png(7)[..]));
        assert_eq!(base.meta.publisher.as_deref(), Some("Pub"));
        assert_eq!(update.meta.npdm.as_deref(), Some(&npdm(22)[..]));
        assert_eq!(update.meta.build_id, Some(build_id(22)));
        assert_eq!(
            update.meta.nacp.as_deref(),
            Some(&nacp("Game Plus", "1.1.0")[..])
        );
    }

    #[tokio::test]
    async fn xci_and_nsz_inputs_unpack_to_the_patched_game() {
        let g = Game::new();
        let (want, _) = g.expected().await;
        let mut members = base_title();
        members.extend(update_title());
        let xci = g.path("game.xci");
        fs::write(&xci, build_test_xci_partitions(&[("secure", &members)])).unwrap();
        let mut nsz = Vec::new();
        for input in [&g.base, &g.update] {
            let compressed = input.with_extension("nsz");
            compress_container(
                input,
                &compressed,
                NxCompressOptions::default(),
                &synthetic_keyset(),
                &NoProgress,
                None,
            )
            .unwrap();
            nsz.push(compressed);
        }

        for (label, inputs) in [("xci", vec![xci.clone()]), ("nsz", nsz)] {
            for (name, format) in [("nup", PackFormat::Nup), ("nx", PackFormat::Nx)] {
                let archive = g.path(&format!("{label}.{name}"));
                pack(&inputs, &archive, format).await.unwrap();
                let out = g.path(&format!("out-{label}-{name}"));
                assert_eq!(unpack(&archive, &out).await, want, "{label} to {name}");
            }
        }

        let plan = plan_rebuild(&g.path("xci.nx"), g.path("rebuilt")).unwrap();
        let decrypted = g.path("decrypted.dxci");
        decrypt_container(&xci, &decrypted, &synthetic_keyset(), &NoProgress, None).unwrap();
        let size = fs::metadata(&decrypted).unwrap().len();
        assert_eq!(plan.outputs, [(g.path("rebuilt/game.dxci"), size)]);
        let written = rebuild_async(plan, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(written, [g.path("rebuilt/game.dxci")]);
        assert!(fs::read(&written[0]).unwrap() == fs::read(&decrypted).unwrap());
    }

    #[tokio::test]
    async fn rebuild_writes_each_input_decrypted_and_needs_recipes() {
        let g = Game::new();
        let nx = g.path("game.nx");
        pack(&g.inputs(), &nx, PackFormat::Nx).await.unwrap();

        let plan = plan_rebuild(&nx, g.path("rebuilt")).unwrap();
        let mut names: Vec<_> = plan
            .outputs
            .iter()
            .map(|(path, _)| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["base.dnsp", "dlc.dnsp", "update.dnsp"]);
        rebuild_async(plan, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        for input in g.inputs() {
            let decrypted = g.path("decrypted");
            decrypt_container(&input, &decrypted, &synthetic_keyset(), &NoProgress, None).unwrap();
            let rebuilt = g
                .path("rebuilt")
                .join(input.with_extension("dnsp").file_name().unwrap());
            assert!(fs::read(rebuilt).unwrap() == fs::read(&decrypted).unwrap());
            fs::remove_file(decrypted).unwrap();
        }

        let raw = g.path("raw");
        dump(&raw, 0x200, APP, false);
        let tree_nx = g.path("tree.nx");
        let plan = plan_pack(
            &[raw],
            tree_nx.clone(),
            PackFormat::Nx,
            Platform::Switch1,
            None,
        )
        .unwrap();
        pack_async(plan, 3, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert!(matches!(
            plan_rebuild(&tree_nx, g.path("none")),
            Err(NxError::UnsupportedPackInput(_))
        ));
    }

    #[tokio::test]
    async fn a_folder_of_containers_packs_like_its_files() {
        let g = Game::new();
        let (mut want, dlc) = g.expected().await;
        want.extend(dlc);
        let folder = g.path("library/game");
        fs::create_dir_all(&folder).unwrap();
        for input in g.inputs() {
            fs::copy(&input, folder.join(input.file_name().unwrap())).unwrap();
        }
        fs::write(folder.join("readme.txt"), b"notes").unwrap();
        let archive = g.path("game.nup");

        let folder_input = std::slice::from_ref(&folder);
        let without_keys = plan_pack(
            folder_input,
            archive.clone(),
            PackFormat::Nup,
            Platform::Switch1,
            None,
        );
        let switch2 = plan_pack(
            folder_input,
            archive.clone(),
            PackFormat::Nx,
            Platform::Switch2,
            Some(synthetic_keyset()),
        );
        pack(folder_input, &archive, PackFormat::Nup).await.unwrap();

        let Err(NxError::UnsupportedPackInput(why)) = without_keys else {
            panic!("encrypted containers need keys");
        };
        assert!(why.contains("prod.keys") && why.contains(".nsp"), "{why}");
        assert!(matches!(
            switch2,
            Err(NxError::WrongPlatform {
                found: Platform::Switch1
            })
        ));
        assert_eq!(unpack(&archive, &g.path("out")).await, want);
    }

    #[tokio::test]
    async fn decrypted_containers_pack_and_rebuild_without_keys() {
        let g = Game::new();
        let xci = g.path("base.xci");
        fs::write(
            &xci,
            build_test_xci_partitions(&[("secure", &base_title())]),
        )
        .unwrap();
        let inputs = [g.path("base.dxci"), g.path("update.dnsp")];
        for (from, to) in [(&xci, &inputs[0]), (&g.update, &inputs[1])] {
            decrypt_container(from, to, &synthetic_keyset(), &NoProgress, None).unwrap();
        }
        let nx = g.path("game.nx");
        let plan = plan_pack(&inputs, nx.clone(), PackFormat::Nx, Platform::Switch1, None).unwrap();
        pack_async(plan, 3, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let plan = plan_rebuild(&nx, g.path("rebuilt")).unwrap();
        let written = rebuild_async(plan, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert_eq!(written.len(), 2);
        for input in &inputs {
            let rebuilt = g.path("rebuilt").join(input.file_name().unwrap());
            assert!(fs::read(rebuilt).unwrap() == fs::read(input).unwrap());
        }
    }

    fn planned(inputs: &[PathBuf]) -> NativePlan {
        plan_native(inputs, &synthetic_keyset(), &mut Vec::new()).unwrap()
    }

    #[test]
    fn packages_share_the_planned_control_blobs() {
        let g = Game::new();
        let plan = planned(std::slice::from_ref(&g.base));

        let set = package_set(&plan, &mut Budget::default(), &mut Vec::new()).unwrap();

        let control = plan.apps[&APP][0].control.as_ref().unwrap();
        let meta = &set.packages[0].meta;
        assert!(Arc::ptr_eq(meta.nacp.as_ref().unwrap(), &control.nacp));
        let localized = meta
            .localized
            .iter()
            .find_map(|(.., i)| i.as_ref())
            .unwrap();
        assert!(Arc::ptr_eq(localized, &control.icons[0].1));
        assert!(Arc::ptr_eq(meta.icon.as_ref().unwrap(), localized));
    }

    #[test]
    fn content_charges_the_patch_tables_it_walks() {
        let g = Game::new();
        let plan = planned(&[g.base.clone(), g.update.clone()]);
        let set = package_set(&plan, &mut Budget::default(), &mut Vec::new()).unwrap();
        let nodes: u64 = set.packages.iter().map(|p| p.tree.len() as u64).sum();
        let Some(Archive::Sections(storages)) = &set.archive else {
            unreachable!()
        };
        let tables: u64 = storages.iter().map(|s| s.table_entries()).sum();
        assert!(tables > 0);

        let mut budget = Budget::limited(u64::MAX, nodes + tables - 1, u64::MAX, u64::MAX);

        assert!(package_set(&plan, &mut budget, &mut Vec::new()).is_err());
    }

    #[test]
    fn several_base_versions_are_refused_before_any_tree_is_read() {
        let g = Game::new();
        // Keyed by name, so the shared Program NCA is stored once.
        let members: Vec<(String, Vec<u8>)> = (0..3)
            .flat_map(|version| {
                title(
                    CNMT_TYPE_APPLICATION,
                    APP,
                    version,
                    0,
                    &ext(PATCH, FIRMWARE, 0x10),
                    vec![(program(1), CNMT_CONTENT_TYPE_PROGRAM)],
                )
            })
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .collect();
        let nsp = g.path("bases.nsp");
        fs::write(&nsp, build_test_nsp(&members)).unwrap();
        let plan = planned(std::slice::from_ref(&nsp));

        let err = package_set(&plan, &mut Budget::limited(1, 1, 1, 1), &mut Vec::new())
            .err()
            .unwrap();

        assert!(
            matches!(&err, NxError::UnsupportedPackInput(m) if m.contains("3 base versions")),
            "{err}"
        );
        let out = g.path("bases.nup");
        let nup = plan_pack(
            &[nsp],
            out.clone(),
            PackFormat::Nup,
            Platform::Switch1,
            Some(synthetic_keyset()),
        );
        assert!(nup.is_err());
        assert!(!out.exists());
    }

    #[test]
    fn a_dump_folder_is_no_container_folder() {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("romfs")).unwrap();
        fs::write(dir.path().join("game.nsp"), b"x").unwrap();
        let only = dir.path().join("only");
        fs::create_dir(&only).unwrap();
        fs::write(only.join("game.NSZ"), b"x").unwrap();
        fs::write(only.join("notes.txt"), b"x").unwrap();

        assert_eq!(folder_containers(dir.path()).unwrap(), None);
        assert_eq!(
            folder_containers(&only).unwrap(),
            Some(vec![only.join("game.NSZ")])
        );
    }

    #[tokio::test]
    async fn package_folders_of_containers_pack_like_their_files() {
        let g = Game::new();
        let (mut want, dlc) = g.expected().await;
        want.extend(dlc);
        let folder = g.path("Game");
        for (input, rel) in [
            (&g.base, "base/Game.nsp"),
            (&g.update, "updates/Game-v65536.nsp"),
            (&g.dlc, "dlc/Game-dlc.nsp"),
        ] {
            fs::create_dir_all(folder.join(rel).parent().unwrap()).unwrap();
            fs::copy(input, folder.join(rel)).unwrap();
        }
        fs::write(folder.join("base/._Game.nsp"), b"junk").unwrap();
        let archive = g.path("game.nup");

        pack(std::slice::from_ref(&folder), &archive, PackFormat::Nup)
            .await
            .unwrap();

        assert_eq!(unpack(&archive, &g.path("out")).await, want);
    }

    #[test]
    fn containers_beside_a_dump_tree_are_refused() {
        let dir = TempDir::new().unwrap();
        let raw = dir.path().join("dump");
        dump(&raw, 0x200, APP, true);
        assert_eq!(folder_containers(&raw).unwrap(), None);

        for (i, (tree, leaf)) in [
            ("updates/65536/romfs", "romfs"),
            ("base/program1", "program1"),
        ]
        .into_iter()
        .enumerate()
        {
            let game = dir.path().join(format!("game{i}"));
            fs::create_dir_all(game.join(tree)).unwrap();
            fs::create_dir_all(game.join("base")).unwrap();
            fs::write(game.join("base/game.nsp"), b"x").unwrap();

            let Err(NxError::UnsupportedPackInput(why)) = folder_containers(&game) else {
                panic!("{tree}: containers and a RAW tree must be refused");
            };
            assert!(why.contains("game.nsp") && why.contains(leaf), "{why}");
        }
    }
}
