//! A dry run's plan as text: the final layout as a folder tree, then what is
//! skipped and what needs attention, so the problems sit next to the prompt.

use rom_converto_lib::runner::plan_entry::{PlanEntry, PlanStatus};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const SKIP_LIMIT: usize = 20;

/// Logs the plan one line at a time, so `-q` hides it and `--debug-log` keeps it.
pub fn print(library: &Path, output_dir: Option<&Path>, entries: &[PlanEntry]) {
    for line in render(library, output_dir, entries) {
        log::info!("{line}");
    }
}

/// Keyed by the lowercased name first, so the order ignores case.
type Name = (String, String);

#[derive(Default)]
struct Folder<'a> {
    folders: BTreeMap<Name, Folder<'a>>,
    results: BTreeMap<Name, Vec<&'a PlanEntry>>,
}

fn render(library: &Path, output_dir: Option<&Path>, entries: &[PlanEntry]) -> Vec<String> {
    let root = output_dir.map_or_else(|| common_folder(entries), Path::to_path_buf);
    let mut lines = vec![
        format!("Dry run of {} (nothing was written)", display(library)),
        String::new(),
    ];

    let mut tree = Folder::default();
    for entry in entries {
        let Some(output) = &entry.output else {
            continue;
        };
        let shown = relative(output, &root);
        let mut folder = &mut tree;
        let name = match shown.file_name() {
            Some(name) if shown.is_relative() => {
                for part in shown.parent().into_iter().flat_map(Path::components) {
                    let part = part.as_os_str().to_string_lossy().into_owned();
                    folder = folder
                        .folders
                        .entry((part.to_lowercase(), part))
                        .or_default();
                }
                name.to_string_lossy().into_owned()
            }
            _ => display(shown),
        };
        folder
            .results
            .entry((name.to_lowercase(), name))
            .or_default()
            .push(entry);
    }
    if !tree.folders.is_empty() || !tree.results.is_empty() {
        lines.push(if root.as_os_str().is_empty() {
            ".".to_string()
        } else {
            display(&root)
        });
        push_folder(&mut lines, &tree, library, 1);
        lines.push(String::new());
    }

    let mut skipped: Vec<(&str, Vec<&PlanEntry>)> = Vec::new();
    for entry in entries.iter().filter(|e| e.status == PlanStatus::Skip) {
        match skipped.iter_mut().find(|(label, _)| *label == entry.label) {
            Some((_, group)) => group.push(entry),
            None => skipped.push((&entry.label, vec![entry])),
        }
    }
    if !skipped.is_empty() {
        lines.push("Skipped".to_string());
        for (label, group) in &skipped {
            let shared = group[0]
                .note
                .as_ref()
                .filter(|_| group.len() > 1 && group.iter().all(|e| e.note == group[0].note));
            lines.push(match shared {
                Some(note) => format!("  {label} ({}): {note}", group.len()),
                None => format!("  {label} ({})", group.len()),
            });
            for entry in group.iter().take(SKIP_LIMIT) {
                lines.push(format!("    {}", source(entry, library)));
                if let Some(note) = entry.note.as_ref().filter(|_| shared.is_none()) {
                    lines.push(format!("      {note}"));
                }
            }
            if group.len() > SKIP_LIMIT {
                lines.push(format!(
                    "    and {} more, use --report to list them all",
                    group.len() - SKIP_LIMIT
                ));
            }
        }
        lines.push(String::new());
    }

    let attention: Vec<&PlanEntry> = entries
        .iter()
        .filter(|e| e.status == PlanStatus::Attention)
        .collect();
    if !attention.is_empty() {
        lines.push("Needs attention".to_string());
        for entry in &attention {
            lines.push(match &entry.output {
                Some(output) => format!("  {}", display(relative(output, &root))),
                None => format!("  {}", source(entry, library)),
            });
            let detail = match (&entry.note, &entry.output) {
                (Some(note), Some(_)) => note.clone(),
                (Some(note), None) => format!("{}: {note}", entry.label),
                (None, _) => entry.label.clone(),
            };
            lines.push(format!("    {detail}"));
        }
        lines.push(String::new());
    }

    let count = |status| entries.iter().filter(|e| e.status == status).count();
    let mut counts = format!("{} to write", count(PlanStatus::Write));
    match attention.len() {
        0 => {}
        1 => counts.push_str(", 1 needs attention"),
        n => counts.push_str(&format!(", {n} need attention")),
    }
    let skips = count(PlanStatus::Skip);
    if skips > 0 {
        counts.push_str(&format!(", {skips} skipped"));
    }
    lines.push(counts);
    lines
}

fn push_folder(lines: &mut Vec<String>, folder: &Folder, library: &Path, depth: usize) {
    let pad = "  ".repeat(depth);
    for ((_, name), sub) in &folder.folders {
        lines.push(format!("{pad}{name}/"));
        push_folder(lines, sub, library, depth + 1);
    }
    for ((_, name), entries) in &folder.results {
        lines.push(format!("{pad}{name}"));
        // "Skipped" names a file that stays out of a shared result, and why.
        let mut shown: Vec<&PlanEntry> = entries
            .iter()
            .copied()
            .filter(|e| e.status != PlanStatus::Skip)
            .collect();
        if shown.is_empty() {
            shown.clone_from(entries);
        }
        let first = shown[0];
        if first.status == PlanStatus::Skip {
            for entry in &shown {
                lines.push(if entry.output.as_ref() == Some(&entry.source) {
                    format!("{pad}  {}", entry.label)
                } else {
                    let from = source(entry, library);
                    format!("{pad}  {}, so {from} is skipped", entry.label)
                });
            }
            continue;
        }
        if shown.len() == 1 {
            let from = source(first, library);
            lines.push(format!("{pad}  {}, from {from}", first.label));
        } else {
            lines.push(format!("{pad}  {}, from:", first.label));
            for entry in &shown {
                lines.push(format!("{pad}    {}", source(entry, library)));
            }
        }
        let mut notes: Vec<&str> = Vec::new();
        for note in shown.iter().filter_map(|e| e.note.as_deref()) {
            if !notes.contains(&note) {
                notes.push(note);
                lines.push(format!("{pad}  {note}"));
            }
        }
    }
}

/// The deepest folder that holds every result.
fn common_folder(entries: &[PlanEntry]) -> PathBuf {
    let mut parents = entries.iter().filter_map(|e| e.output.as_deref()?.parent());
    let mut common = parents.next().map(Path::to_path_buf).unwrap_or_default();
    for parent in parents {
        while !parent.starts_with(&common) && common.pop() {}
    }
    common
}

/// `path` below `base`, or the whole path when it is not inside it.
fn relative<'a>(path: &'a Path, base: &Path) -> &'a Path {
    path.strip_prefix(base)
        .ok()
        .filter(|rest| !rest.as_os_str().is_empty())
        .unwrap_or(path)
}

fn display(path: &Path) -> String {
    let text = path.display().to_string();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text
    }
}

fn source(entry: &PlanEntry, library: &Path) -> String {
    let path = display(relative(&entry.source, library));
    match entry.files {
        Some(1) => format!("{path}/ (1 file)"),
        Some(files) => format!("{path}/ ({files} files)"),
        None => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(status: PlanStatus, label: &str, source: &str, output: Option<&str>) -> PlanEntry {
        PlanEntry {
            status,
            label: label.to_string(),
            source: PathBuf::from(source),
            files: None,
            output: output.map(PathBuf::from),
            note: None,
        }
    }

    fn write(source: &str, output: &str) -> PlanEntry {
        entry(PlanStatus::Write, "Compress", source, Some(output))
    }

    fn plan(output_dir: Option<&str>, entries: &[PlanEntry]) -> Vec<String> {
        render(Path::new("/lib"), output_dir.map(Path::new), entries)
    }

    #[test]
    fn tree_lists_folders_first_and_ignores_case() {
        let lines = plan(
            Some("/out"),
            &[
                write("/lib/b.iso", "/out/b.cso"),
                write("/lib/A.iso", "/out/A.cso"),
                write("/lib/z/c.iso", "/out/z/deep/c.cso"),
            ],
        );

        assert_eq!(
            lines[2..],
            [
                "/out",
                "  z/",
                "    deep/",
                "      c.cso",
                "        Compress, from z/c.iso",
                "  A.cso",
                "    Compress, from A.iso",
                "  b.cso",
                "    Compress, from b.iso",
                "",
                "3 to write",
            ]
        );
    }

    #[test]
    fn a_shared_output_lists_each_source_once() {
        let lines = plan(
            None,
            &[
                write("/lib/base.cia", "/out/game.bcia"),
                write("/lib/update.cia", "/out/game.bcia"),
            ],
        );

        assert_eq!(
            lines[2..],
            [
                "/out",
                "  game.bcia",
                "    Compress, from:",
                "      base.cia",
                "      update.cia",
                "",
                "2 to write",
            ]
        );
    }

    #[test]
    fn a_skip_group_is_cut_after_twenty() {
        let entries: Vec<PlanEntry> = (0..23)
            .map(|i| {
                let source = format!("/lib/{i}.txt");
                entry(PlanStatus::Skip, "Not recognized", &source, None)
            })
            .collect();

        let lines = plan(None, &entries);

        assert_eq!(lines[2], "Skipped");
        assert_eq!(lines[3], "  Not recognized (23)");
        assert_eq!(lines[23], "    19.txt");
        assert_eq!(lines[24], "    and 3 more, use --report to list them all");
        assert_eq!(lines[26], "0 to write, 23 skipped");
    }

    #[test]
    fn a_result_already_there_is_in_the_tree_and_under_skipped() {
        let lines = plan(
            Some("/out"),
            &[entry(
                PlanStatus::Skip,
                "Already there",
                "/lib/a.iso",
                Some("/out/gc/a.rvz"),
            )],
        );

        assert_eq!(
            lines[2..],
            [
                "/out",
                "  gc/",
                "    a.rvz",
                "      Already there, so a.iso is skipped",
                "",
                "Skipped",
                "  Already there (1)",
                "    a.iso",
                "",
                "0 to write, 1 skipped",
            ]
        );
    }

    #[test]
    fn a_file_in_place_is_not_called_its_own_source() {
        let lines = plan(
            Some("/lib"),
            &[entry(
                PlanStatus::Skip,
                "Already there",
                "/lib/a.rvz",
                Some("/lib/a.rvz"),
            )],
        );

        assert_eq!(lines[3..5], ["  a.rvz", "    Already there"]);
    }

    #[test]
    fn a_skip_group_says_a_shared_note_once() {
        let skipped = |source: &str, note: &str| {
            let mut entry = entry(PlanStatus::Skip, "Extracted game folder", source, None);
            entry.note = Some(note.to_string());
            entry
        };

        assert_eq!(
            plan(None, &[skipped("/lib/a", "No"), skipped("/lib/b", "No")])[3..6],
            ["  Extracted game folder (2): No", "    a", "    b"]
        );
        assert_eq!(
            plan(None, &[skipped("/lib/a", "No"), skipped("/lib/b", "Yes")])[3..8],
            [
                "  Extracted game folder (2)",
                "    a",
                "      No",
                "    b",
                "      Yes"
            ]
        );
    }

    #[test]
    fn an_output_outside_the_root_keeps_its_full_path() {
        let lines = plan(Some("/out"), &[write("/elsewhere/a.iso", "/other/a.cso")]);

        assert_eq!(
            lines[2..5],
            [
                "/out",
                "  /other/a.cso",
                "    Compress, from /elsewhere/a.iso"
            ]
        );
    }

    #[test]
    fn game_folders_and_problems_carry_their_detail() {
        let mut title = write("/lib/3ds/Title", "/out/Title.zcia");
        title.files = Some(3);
        title.note = Some("1 file is not needed and stays where it is".to_string());
        let mut broken = entry(PlanStatus::Attention, "Fails", "/lib/broken.cue", None);
        broken.note = Some("cannot read broken.bin".to_string());

        let lines = plan(None, &[title, broken]);

        assert_eq!(
            lines[2..],
            [
                "/out",
                "  Title.zcia",
                "    Compress, from 3ds/Title/ (3 files)",
                "    1 file is not needed and stays where it is",
                "",
                "Needs attention",
                "  broken.cue",
                "    Fails: cannot read broken.bin",
                "",
                "1 to write, 1 needs attention",
            ]
        );
    }

    #[test]
    fn no_entries_leaves_only_the_header_and_the_count() {
        assert_eq!(
            plan(None, &[]),
            ["Dry run of /lib (nothing was written)", "", "0 to write"]
        );
    }
}
