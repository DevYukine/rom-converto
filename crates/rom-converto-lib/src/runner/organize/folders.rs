//! One dry-run row per game folder. Planning and execution work file by
//! file; once every row is there, [`fold_rows`] joins the rows of the files
//! that belong to one folder. A real run keeps its rows.

use super::plan::{Decision, UnitPlan};
use super::{cdn, detail, entry_location, wud_part_number};
use crate::dat::units::DatUnit;
use crate::info::{DetectedConsole, console_label, detect_dir};
use crate::nintendo::nx::pack::is_tree_folder;
use crate::nintendo::wup::nus::layout::{file_names, pick_nus_names};
use crate::runner::models::{GameFolderData, OrganizeRow};
use crate::util::{CancelToken, Cancelled};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// How a folder holds one game.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    /// A CDN title folder organize converts.
    Title,
    /// A folder with the file names of a CDN title that no conversion reads.
    UnreadTitle,
    /// An extracted game.
    Extracted(DetectedConsole),
}

/// The game folders around the files of one run, each probed once.
struct Probe<'a> {
    root: &'a Path,
    /// Whether the input root itself can own files. One that is a title
    /// organize converts always owns the files right in it.
    root_owns: bool,
    /// The title folders organize converts, with their rows.
    titles: &'a HashMap<PathBuf, usize>,
    seen: HashMap<PathBuf, Option<Layout>>,
}

impl Probe<'_> {
    fn layout(&mut self, dir: &Path) -> Option<Layout> {
        if self.titles.contains_key(dir) {
            return Some(Layout::Title);
        }
        if let Some(&layout) = self.seen.get(dir) {
            return layout;
        }
        let layout = match detect_dir(dir) {
            Some(DetectedConsole::Ctr | DetectedConsole::Wad) => Some(Layout::UnreadTitle),
            // An unpacked Wii U title has a `code` folder, a CDN one is flat.
            Some(DetectedConsole::Wup) if !dir.join("code").is_dir() => Some(Layout::UnreadTitle),
            Some(kind) => Some(Layout::Extracted(kind)),
            None => file_names(dir)
                .is_ok_and(|names| pick_nus_names(&names).is_some())
                .then_some(Layout::UnreadTitle),
        };
        self.seen.insert(dir.to_path_buf(), layout);
        layout
    }

    /// The game folder `file` belongs to: the nearest one, or the game that
    /// one is a part of. A title folder organize converts ends the search:
    /// what is inside it is not part of a game around it.
    fn owner(&mut self, file: &Path) -> Option<(PathBuf, Layout)> {
        if super::ext_of(file).eq_ignore_ascii_case("tik") {
            let beside = file.with_extension("");
            if self.titles.contains_key(&beside) {
                return Some((beside, Layout::Title));
            }
        }
        let root = self.root;
        // The leftovers of a CDN title lie right beside its TMD.
        let root_owns =
            self.root_owns || (file.parent() == Some(root) && self.titles.contains_key(root));
        let mut owner: Option<(&Path, Layout)> = None;
        for dir in folders_below(file, root).chain(root_owns.then_some(root)) {
            let Some(layout) = self.layout(dir) else {
                continue;
            };
            if owner.is_some_and(|(inner, _)| !is_part(inner, dir, layout)) {
                break;
            }
            owner = Some((dir, layout));
            if layout == Layout::Title {
                break;
            }
        }
        owner.map(|(dir, layout)| (dir.to_path_buf(), layout))
    }

    /// The [`Self::owner`] of each of `files`.
    fn owners(
        &mut self,
        files: &[PathBuf],
        cancel: &CancelToken,
    ) -> Result<Vec<Option<(PathBuf, Layout)>>> {
        files
            .iter()
            .map(|file| {
                if cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                Ok(self.owner(file))
            })
            .collect()
    }
}

/// Whether `inner`, which has the layout of a game itself, is only a part of
/// the `layout` game at `game`. No other layout holds such a folder.
fn is_part(inner: &Path, game: &Path, layout: Layout) -> bool {
    let Ok(rest) = inner.strip_prefix(game) else {
        return false;
    };
    let mut names = rest.iter().map(|name| name.to_string_lossy());
    let Some(first) = names.next() else {
        return false;
    };
    match layout {
        // An unpacked Wii U title keeps its TMD in `code`.
        Layout::Extracted(DetectedConsole::Wup) => {
            first.eq_ignore_ascii_case("code") && names.next().is_none()
        }
        // The content folder of a Games on Demand title.
        Layout::Extracted(DetectedConsole::God) => first == "00007000" && names.next().is_none(),
        // The packages of a Switch RAW dump.
        Layout::Extracted(DetectedConsole::NxRaw) => {
            ["base", "updates", "dlc"]
                .iter()
                .any(|name| first.eq_ignore_ascii_case(name))
                || is_tree_folder(&first)
        }
        _ => false,
    }
}

/// The folders between `file` and `root`, nearest first, without `root`.
fn folders_below<'a>(file: &'a Path, root: &'a Path) -> impl Iterator<Item = &'a Path> {
    file.ancestors()
        .skip(1)
        .take_while(move |dir| *dir != root && dir.starts_with(root))
}

/// The folder of an `EBOOT.PBP`.
fn eboot_dir(file: &Path) -> Option<&Path> {
    file.file_name()?
        .eq_ignore_ascii_case("EBOOT.PBP")
        .then(|| file.parent())?
}

/// Joins the rows of each game folder into one, in place of its first row.
/// `rows` holds one row per plan, in plan order, and `unit_files` every
/// unit's own files.
///
/// - The unrecognized files of a CDN title folder, and a ticket beside it
///   named after it, join the title's row.
/// - Those beside an `EBOOT.PBP` join its row.
/// - Those of an extracted game or of a title no conversion reads become one
///   skipped row, like those of any other folder without a recognized file.
/// - The parts of a split WUD join the row of the first part.
///
/// Every other row stays as it is, so a file organize places out of a game
/// folder is still listed.
///
/// # Errors
/// Only [`Cancelled`].
pub(super) async fn fold_rows(
    mut rows: Vec<OrganizeRow>,
    plans: &[UnitPlan],
    units: &[DatUnit],
    unit_files: &[Vec<PathBuf>],
    root: &Path,
    cancel: &CancelToken,
) -> Result<Vec<OrganizeRow>> {
    let files_of = |at: usize| &unit_files[plans[at].index];
    let mut titles: HashMap<PathBuf, usize> = HashMap::new();
    let mut eboots: HashMap<&Path, usize> = HashMap::new();
    let mut wud_parts: HashMap<PathBuf, usize> = HashMap::new();
    let mut unrecognized = Vec::new();
    // A stray game file in a library root must not claim the whole library.
    let mut root_owns = true;
    for (at, plan) in plans.iter().enumerate() {
        if let Some(dir) = cdn::title_dir(&units[plan.index]) {
            titles.entry(dir.to_path_buf()).or_insert(at);
            rows[at].folder = Some(GameFolderData {
                path: dir.to_path_buf(),
                files: files_of(at).len() as u64,
                unused: 0,
            });
            root_owns &= dir == root;
            continue;
        }
        if matches!(&plan.decision, Decision::Skip(reason) if reason == detail::UNRECOGNIZED) {
            unrecognized.push(at);
            continue;
        }
        let eboot = eboot_dir(&plan.source);
        if let Some(dir) = eboot {
            eboots.entry(dir).or_insert(at);
        }
        root_owns &= eboot == Some(root);
        if wud_part_number(&plan.source) == Some(1) {
            for part in &files_of(at)[1..] {
                wud_parts.insert(entry_location(part), at);
            }
        }
    }

    let files: Vec<PathBuf> = unrecognized
        .iter()
        .map(|&at| plans[at].source.clone())
        .collect();
    let (titles, owners) = {
        let (root, cancel) = (root.to_path_buf(), cancel.clone());
        tokio::task::spawn_blocking(move || -> Result<_> {
            let mut probe = Probe {
                root: &root,
                root_owns,
                titles: &titles,
                seen: HashMap::new(),
            };
            let mut owners = probe.owners(&files, &cancel)?;
            // The root is a game only when no folder below it is one of its own.
            if owners.iter().flatten().any(|(dir, _)| *dir != root) {
                probe.root_owns = false;
                owners = probe.owners(&files, &cancel)?;
            }
            Ok((titles, owners))
        })
        .await??
    };

    // Folders that hold a game or a file organize reads are never listed as
    // one unrecognized folder.
    let mut known: HashSet<&Path> = HashSet::new();
    let unowned: HashSet<usize> = unrecognized
        .iter()
        .zip(&owners)
        .filter(|(_, owner)| owner.is_none())
        .map(|(&at, _)| at)
        .collect();
    for (at, plan) in plans.iter().enumerate() {
        if !unowned.contains(&at) {
            known.extend(folders_below(&plan.source, root));
        }
    }

    let mut joined = vec![false; rows.len()];
    let mut folders: HashMap<PathBuf, usize> = HashMap::new();
    for (&at, owner) in unrecognized.iter().zip(owners) {
        let (dir, layout) = match owner {
            Some((dir, layout)) => (dir, Some(layout)),
            None => {
                let topmost = folders_below(&plans[at].source, root)
                    .take_while(|dir| !known.contains(dir))
                    .last();
                match topmost {
                    Some(dir) => (dir.to_path_buf(), None),
                    None => continue,
                }
            }
        };
        let game = match layout {
            Some(Layout::Title) => titles.get(&dir).copied(),
            Some(Layout::Extracted(DetectedConsole::Pbp)) => eboots.get(dir.as_path()).copied(),
            _ => None,
        };
        let into = game.unwrap_or_else(|| *folders.entry(dir.clone()).or_insert(at));
        if into == at {
            let (reason, console) = match layout {
                Some(Layout::Extracted(kind)) => (detail::EXTRACTED_GAME, console_label(kind)),
                Some(_) => (detail::UNREAD_TITLE, None),
                None => (detail::NO_RECOGNIZED_FILES, None),
            };
            rows[at].input = dir.clone();
            rows[at].console = console.map(str::to_string);
            rows[at].detail = Some(reason.to_string());
        } else {
            joined[at] = true;
            if game.is_none() {
                rows[into].input_bytes += rows[at].input_bytes;
            }
        }
        let files = files_of(at).len() as u64;
        let folder = rows[into].folder.get_or_insert(GameFolderData {
            path: dir,
            files: u64::from(game.is_some()),
            unused: 0,
        });
        folder.files += files;
        folder.unused += files;
    }
    for (at, plan) in plans.iter().enumerate() {
        if wud_part_number(&plan.source).is_some()
            && let Some(&first) = wud_parts.get(&entry_location(&plan.source))
        {
            joined[at] = true;
            rows[first].input_bytes += rows[at].input_bytes;
        }
    }
    Ok(rows
        .into_iter()
        .zip(joined)
        .filter_map(|(row, joined)| (!joined).then_some(row))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::super::organize;
    use super::*;
    use crate::nintendo::ctr::test_fixtures::write_cdn_title;
    use crate::runner::RecordingProgress;
    use crate::runner::models::{RunContext, RunData, RunOptions, RunRequest};
    use crate::util::FileStatus;
    use tempfile::TempDir;

    const CTR_TID: u64 = 0x0004_0000_0003_0000;
    const DSI_TID: u64 = 0x0003_0004_4B4E_4D45;

    const LOADIINE: [&str; 4] = [
        "meta/meta.xml",
        "code/app.xml",
        "code/cos.xml",
        "content/a.bin",
    ];

    fn write_files(dir: &Path, names: &[&str]) {
        for name in names {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"data").unwrap();
        }
    }

    fn write_gba(path: &Path) {
        let mut rom = vec![0u8; 0xC0];
        rom[0xB2] = 0x96;
        rom[0xA0..0xA8].copy_from_slice(b"TESTGAME");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, rom).unwrap();
    }

    async fn dry_run(lib: &Path) -> Vec<OrganizeRow> {
        let out = TempDir::new().unwrap();
        let req = RunRequest {
            schema: None,
            operation: "organize".to_string(),
            input: Some(lib.to_path_buf()),
            output: None,
            config: None,
            preset: None,
            options: RunOptions {
                output_dir: Some(out.path().to_path_buf()),
                ..RunOptions::default()
            },
            dry_run: true,
            ctx: RunContext::default(),
        };
        let response = organize(req, &RecordingProgress::default(), CancelToken::new())
            .await
            .unwrap();
        match response.data {
            Some(RunData::Organize(data)) => data.rows,
            other => panic!("expected organize data, got {other:?}"),
        }
    }

    /// What a row says: its path below `lib`, the detail of a skip, and the
    /// files of its game folder with the unused ones.
    type Shown = (String, Option<String>, Option<(u64, u64)>);

    fn shown(rows: &[OrganizeRow], lib: &Path) -> Vec<Shown> {
        let mut shown: Vec<Shown> = rows
            .iter()
            .map(|row| {
                let folder = row.folder.as_ref();
                let path = folder.map_or(&row.input, |folder| &folder.path);
                (
                    path.strip_prefix(lib)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                    row.detail
                        .clone()
                        .filter(|_| row.status == FileStatus::Skipped),
                    folder.map(|folder| (folder.files, folder.unused)),
                )
            })
            .collect();
        shown.sort();
        shown
    }

    #[tokio::test]
    async fn each_game_folder_is_one_row() {
        const EXTRACTED: Option<&str> = Some("extracted game folder");
        const UNREAD: Option<&str> = Some("CDN folder organize cannot convert");
        const NOTHING: Option<&str> = Some("no recognized files");
        const STRAY: Option<&str> = Some("unrecognized");
        type Case = (
            &'static str,
            fn(&Path),
            &'static [(&'static str, Option<&'static str>, Option<(u64, u64)>)],
        );
        let cases: &[Case] = &[
            (
                "a title of a console organize has no conversion for",
                |lib| write_cdn_title(&lib.join("DSi"), DSI_TID),
                &[("DSi", UNREAD, Some((3, 3)))],
            ),
            (
                "a title whose TMD does not read",
                |lib| write_files(&lib.join("Broken"), &["tmd", "cetk", "00000000"]),
                &[("Broken", UNREAD, Some((3, 3)))],
            ),
            (
                "a Games on Demand title and its content folder",
                |lib| {
                    write_files(
                        &lib.join("4D5307E6"),
                        &["00007000/ABCD", "00007000/ABCD.data/Data0000"],
                    );
                },
                &[("4D5307E6", EXTRACTED, Some((2, 2)))],
            ),
            (
                "an unpacked title that keeps its TMD",
                |lib| {
                    write_files(&lib.join("Unpacked"), &LOADIINE);
                    write_files(&lib.join("Unpacked/code"), &["title.tmd", "title.tik"]);
                },
                &[("Unpacked", EXTRACTED, Some((6, 6)))],
            ),
            (
                "the packages of a Switch RAW dump",
                |lib| {
                    write_files(
                        &lib.join("Dump"),
                        &[
                            "base/exefs/main",
                            "base/program1/romfs/a.bin",
                            "updates/65536/romfs/b.bin",
                            "dlc/0100000000001001/0/romfs/c.bin",
                        ],
                    );
                },
                &[("Dump", EXTRACTED, Some((4, 4)))],
            ),
            (
                "a stray game file in a console folder",
                |lib| {
                    write_files(
                        &lib.join("xbox"),
                        &[
                            "default.xbe",
                            "Fable/default.xbe",
                            "Halo/default.xbe",
                            "Halo/maps/a.map",
                        ],
                    );
                },
                &[
                    ("xbox", EXTRACTED, Some((1, 1))),
                    ("xbox/Fable", EXTRACTED, Some((1, 1))),
                    ("xbox/Halo", EXTRACTED, Some((2, 2))),
                ],
            ),
            (
                "a stray game file in a library of extracted games",
                |lib| {
                    write_files(lib, &["default.xbe", "readme.txt", "docs/a.txt"]);
                    write_files(&lib.join("Halo"), &["default.xbe", "maps/a.map"]);
                    write_files(&lib.join("wiiu/Unpacked"), &LOADIINE);
                },
                &[
                    ("Halo", EXTRACTED, Some((2, 2))),
                    ("default.xbe", STRAY, None),
                    ("docs", NOTHING, Some((1, 1))),
                    ("readme.txt", STRAY, None),
                    ("wiiu/Unpacked", EXTRACTED, Some((4, 4))),
                ],
            ),
            (
                "a title organize converts inside an extracted game",
                |lib| {
                    write_files(&lib.join("Unpacked"), &LOADIINE);
                    write_cdn_title(&lib.join("Unpacked/update"), CTR_TID);
                    write_files(&lib.join("Unpacked/update"), &["old/readme.txt"]);
                },
                &[
                    ("Unpacked", EXTRACTED, Some((4, 4))),
                    ("Unpacked/update", None, Some((4, 1))),
                ],
            ),
            (
                "only the ticket named after the folder belongs to it",
                |lib| {
                    write_cdn_title(&lib.join("Game"), CTR_TID);
                    write_files(lib, &["Game.tik", "Other.tik"]);
                },
                &[("Game", None, Some((4, 1))), ("Other.tik", STRAY, None)],
            ),
            (
                "folders around a recognized file stay open",
                |lib| {
                    write_gba(&lib.join("Mixed/Game.gba"));
                    write_files(
                        &lib.join("Mixed"),
                        &["readme.txt", "docs/a.txt", "docs/deep/b.txt"],
                    );
                },
                &[
                    ("Mixed/Game.gba", None, None),
                    ("Mixed/docs", NOTHING, Some((2, 2))),
                    ("Mixed/readme.txt", STRAY, None),
                ],
            ),
            (
                "an input that is an unpacked Wii U title",
                |lib| {
                    write_files(lib, &LOADIINE);
                    write_files(&lib.join("code"), &["title.tmd", "title.tik"]);
                },
                &[("", EXTRACTED, Some((6, 6)))],
            ),
            (
                "an input that is a title folder",
                |lib| {
                    write_cdn_title(lib, CTR_TID);
                    write_files(lib, &["tmd.1", "old/readme.txt"]);
                },
                &[("", None, Some((5, 2)))],
            ),
            (
                "an input that is a title folder with another title below",
                |lib| {
                    write_cdn_title(lib, CTR_TID);
                    write_cdn_title(&lib.join("other"), CTR_TID + 0x100);
                    write_files(lib, &["tmd.1", "docs/a.txt"]);
                },
                &[
                    ("", None, Some((4, 1))),
                    ("docs", NOTHING, Some((1, 1))),
                    ("other", None, Some((3, 0))),
                ],
            ),
            (
                "an input without a game keeps its own files apart",
                |lib| write_files(lib, &["a.txt", "b.txt", "docs/c.txt"]),
                &[
                    ("a.txt", STRAY, None),
                    ("b.txt", STRAY, None),
                    ("docs", NOTHING, Some((1, 1))),
                ],
            ),
        ];
        for (name, write, expected) in cases {
            let lib = TempDir::new().unwrap();
            write(lib.path());

            let rows = dry_run(lib.path()).await;

            let expected: Vec<Shown> = expected
                .iter()
                .map(|&(path, detail, files)| (path.to_string(), detail.map(str::to_string), files))
                .collect();
            assert_eq!(shown(&rows, lib.path()), expected, "{name}");
        }
    }

    /// The files of a PSP game join the row of its `EBOOT.PBP`, below an
    /// input folder and right in it.
    #[tokio::test]
    async fn the_files_beside_an_eboot_join_its_row() {
        for dir in ["Game", ""] {
            let lib = TempDir::new().unwrap();
            let game = lib.path().join(dir);
            write_files(&game, &["EBOOT.PBP", "PARAM.SFO", "data/a.bin"]);

            let rows = dry_run(lib.path()).await;

            assert_eq!(rows.len(), 1, "{rows:?}");
            assert_eq!(rows[0].input, game.join("EBOOT.PBP"));
            let folder = rows[0].folder.as_ref().unwrap();
            assert_eq!((folder.files, folder.unused), (3, 2));
            assert!(rows[0].detail.as_deref() != Some("extracted game folder"));
        }
    }

    #[tokio::test]
    async fn the_parts_of_a_split_wud_are_one_file_row() {
        let lib = TempDir::new().unwrap();
        let parts = ["game_part1.wud", "game_part2.wud", "game_part3.wud"];
        write_files(&lib.path().join("Game"), &parts);

        let rows = dry_run(lib.path()).await;

        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].input, lib.path().join("Game/game_part1.wud"));
        assert_eq!(rows[0].folder, None);
        assert_eq!(rows[0].input_bytes, 12);
    }

    /// A skipped folder row names the console and the bytes of every file.
    #[tokio::test]
    async fn a_folder_row_covers_all_its_files() {
        let lib = TempDir::new().unwrap();
        write_files(&lib.path().join("Game"), &LOADIINE);

        let rows = dry_run(lib.path()).await;

        assert_eq!(
            rows[0].console.as_deref(),
            console_label(DetectedConsole::Wup)
        );
        assert_eq!(rows[0].input_bytes, 16);
        assert_eq!(rows[0].output, None);
    }
}
