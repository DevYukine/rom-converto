//! Split a super / multi-title NSP or XCI into one NSP per title group.
//! Every NCA is copied byte-verbatim; only the meta NCAs are decrypted,
//! to map each content NCA to its owning title.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use crate::nintendo::nx::container::{ContainerKind, detect_container, list_container};
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::extract::write::{create_dirs, remove_created_dirs};
use crate::nintendo::nx::keys::KeySet;
use crate::nintendo::nx::meta::{merge_inline_tickets, read_meta_cnmt};
use crate::nintendo::nx::models::cnmt::{CNMT_TYPE_ADD_ON_CONTENT, CNMT_TYPE_PATCH};
use crate::nintendo::nx::util::{Pfs0Source, write_pfs0_from_sources};
use crate::nintendo::nx::walker::NcaWalker;
use crate::util::{
    AtomicProgress, CancelToken, Cancelled, ProgressReporter, await_with_progress_cancel,
};

/// Splits a multi-title NSP/XCI into one NSP per title, copying every NCA
/// byte-verbatim, and returns the written paths.
///
/// # Errors
/// Returns an error if `input` is a compressed container, holds no title
/// content, is a single-title NSP (a single-title XCI converts), or a meta
/// NCA cannot be decrypted with `keys`.
pub fn split_container(
    input: &Path,
    output_dir: &Path,
    keys: &KeySet,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<Vec<PathBuf>> {
    let plan = settle_plan(plan_split(input, keys)?, input, progress)?;
    publish(write_split(&plan, output_dir, None, progress, cancel)?)
}

/// The per-title source ranges a split will copy, plus the naming inputs
/// for the output files.
pub(crate) struct SplitPlan {
    groups: BTreeMap<u64, Vec<Pfs0Source>>,
    titles: BTreeMap<u64, TitleInfo>,
    stem: String,
    /// What the container was detected as, whatever its file name says.
    kind: ContainerKind,
    /// Planning runs off the reporter (behind a byte-counter proxy under
    /// `spawn_blocking`), so its warnings are replayed by the caller.
    warnings: Vec<String>,
}

impl SplitPlan {
    /// Bytes the split copies: every group, or only those `names` keeps.
    fn total_bytes(&self, names: Option<&BTreeMap<u64, PathBuf>>) -> u64 {
        self.groups
            .iter()
            .filter(|(id, _)| names.is_none_or(|names| names.contains_key(id)))
            .flat_map(|(_, sources)| sources)
            .map(|s| s.size)
            .sum()
    }

    /// Each title group the split writes, by title id, with what its newest
    /// CNMT says; `None` for a group no CNMT names.
    pub(crate) fn titles(&self) -> impl Iterator<Item = (u64, Option<TitleInfo>)> + '_ {
        self.groups
            .keys()
            .map(|id| (*id, self.titles.get(id).copied()))
    }

    /// A single-title container would only be re-copied when the output is
    /// another NSP, so a detected NSP with one title group is a skip; a
    /// single-title XCI is a real XCI-to-NSP conversion.
    pub(crate) fn is_single_title_skip(&self) -> bool {
        self.groups.len() == 1 && self.kind == ContainerKind::Nsp
    }

    /// The planner's warnings, replayed by the caller that owns the reporter.
    pub(crate) fn warnings(&self) -> &[String] {
        &self.warnings
    }

    fn output_paths(&self, output_dir: &Path) -> Vec<PathBuf> {
        self.groups
            .keys()
            .map(|title_id| {
                let info = self.titles.get(title_id).copied().unwrap_or(TitleInfo {
                    version: 0,
                    content_type: 0,
                    base_id: None,
                });
                let suffix = match info.content_type {
                    CNMT_TYPE_PATCH => " [UPD]",
                    CNMT_TYPE_ADD_ON_CONTENT => " [DLC]",
                    _ => "",
                };
                output_dir.join(format!(
                    "{} [{title_id:016X}] [v{}]{suffix}.nsp",
                    self.stem, info.version
                ))
            })
            .collect()
    }
}

/// The split plan for `input`: one source group per title. Never refuses a
/// plan; callers decide what to refuse with [`SplitPlan::is_single_title_skip`]
/// and the group count.
///
/// # Errors
/// Returns an error if `input` is a compressed container or unreadable, or
/// a meta NCA cannot be decrypted with `keys`.
pub(crate) fn plan_split(input: &Path, keys: &KeySet) -> NxResult<SplitPlan> {
    let kind = detect_container(input)?;
    if kind.is_compressed() {
        return Err(NxError::CompressedInputUnsupported(input.to_path_buf()));
    }
    let listing = list_container(input)?;
    let mut keys = keys.clone();
    merge_inline_tickets(input, &listing, &mut keys);
    let file = Arc::new(File::open(input)?);

    let mut nca_to_title: BTreeMap<String, u64> = BTreeMap::new();
    let mut titles: BTreeMap<u64, TitleInfo> = BTreeMap::new();
    for entry in &listing.entries {
        if !entry.name.to_ascii_lowercase().ends_with(".cnmt.nca") {
            continue;
        }
        let cnmt = read_meta_cnmt(file.clone(), entry.abs_offset, entry.size, &keys)?;
        // A super container can hold several versions of the same title;
        // the filename tag has to report the newest of them.
        let info = titles.entry(cnmt.title_id).or_insert(TitleInfo {
            version: cnmt.version,
            content_type: cnmt.content_type,
            base_id: cnmt.base_application_id(),
        });
        if cnmt.version >= info.version {
            info.version = cnmt.version;
            info.content_type = cnmt.content_type;
        }
        nca_to_title.insert(content_id_of(&entry.name), cnmt.title_id);
        for content in &cnmt.contents {
            nca_to_title.insert(hex::encode(content.content_id), cnmt.title_id);
        }
    }

    let mut warnings = Vec::new();
    let mut groups: BTreeMap<u64, Vec<Pfs0Source>> = BTreeMap::new();
    for entry in &listing.entries {
        let lower = entry.name.to_ascii_lowercase();
        if !lower.ends_with(".nca") {
            continue;
        }
        let id = content_id_of(&entry.name);
        let title_id = match nca_to_title.get(&id) {
            Some(&t) => t,
            None => match NcaWalker::open(file.clone(), entry.abs_offset, entry.size, &keys) {
                Ok(walker) => walker.header.title_id,
                Err(err) => {
                    warnings.push(format!(
                        "skipping {}: no CNMT references it and its header could not be read ({err})",
                        entry.name
                    ));
                    continue;
                }
            },
        };
        groups.entry(title_id).or_default().push(Pfs0Source {
            file: file.clone(),
            abs_offset: entry.abs_offset,
            size: entry.size,
            name: entry.name.clone(),
        });
    }

    // Attach tickets and certs to the group whose title id matches the
    // 16-hex-char filename prefix (the rights-id title id).
    for entry in &listing.entries {
        let lower = entry.name.to_ascii_lowercase();
        if !lower.ends_with(".tik") && !lower.ends_with(".cert") {
            continue;
        }
        let Some(title_id) = title_id_from_prefix(&entry.name) else {
            continue;
        };
        if let Some(sources) = groups.get_mut(&title_id) {
            sources.push(Pfs0Source {
                file: file.clone(),
                abs_offset: entry.abs_offset,
                size: entry.size,
                name: entry.name.clone(),
            });
        }
    }

    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".into());

    Ok(SplitPlan {
        groups,
        titles,
        stem,
        kind,
        warnings,
    })
}

/// Replays the plan's warnings and settles the two plans a split refuses:
/// an empty container and, for an NSP input, a single title that would only
/// be re-copied. A single-title XCI still converts to one NSP.
pub(crate) fn settle_plan(
    plan: SplitPlan,
    input: &Path,
    progress: &dyn ProgressReporter,
) -> NxResult<SplitPlan> {
    for warning in plan.warnings() {
        progress.warn(warning);
    }
    if plan.groups.is_empty() {
        return Err(NxError::NoContentInInput(input.to_path_buf()));
    }
    if plan.is_single_title_skip() {
        return Err(NxError::SingleTitle);
    }
    Ok(plan)
}

/// Stages every group under its default name in `output_dir`, or with
/// `names` only the groups it maps, each at its path; the scratch file
/// creates a path's missing parent folders.
fn write_split(
    plan: &SplitPlan,
    output_dir: &Path,
    names: Option<&BTreeMap<u64, PathBuf>>,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<(Vec<tempfile::TempPath>, Vec<PathBuf>)> {
    std::fs::create_dir_all(output_dir)?;
    let targets: Vec<(&Vec<Pfs0Source>, PathBuf)> = match names {
        Some(names) => names
            .iter()
            .filter_map(|(id, path)| Some((plan.groups.get(id)?, path.clone())))
            .collect(),
        None => plan
            .groups
            .values()
            .zip(plan.output_paths(output_dir))
            .collect(),
    };
    let mut temps = Vec::with_capacity(targets.len());
    let mut paths = Vec::with_capacity(targets.len());
    for (sources, out_path) in targets {
        let (file, temp) = crate::util::scratch_output_file(&out_path)?.into_parts();
        write_pfs0_from_sources(file, sources, progress, cancel)?;
        temps.push(temp);
        paths.push(out_path);
    }

    Ok((temps, paths))
}

/// Publishes every staged output as one set, overwriting whatever sits at
/// the planned names: the conflict policy was settled by the caller before
/// the writer ran.
fn publish((temps, paths): (Vec<tempfile::TempPath>, Vec<PathBuf>)) -> NxResult<Vec<PathBuf>> {
    let members: Vec<(tempfile::TempPath, &Path)> = temps
        .into_iter()
        .zip(paths.iter().map(PathBuf::as_path))
        .collect();
    crate::util::publish_set(members, true)?;
    Ok(paths)
}

/// Splits `input` off the async runtime, reporting progress and honoring
/// `cancel` through both the planning pass and the writes.
///
/// # Errors
/// Same as [`split_container`], plus [`NxError::Cancelled`] when `cancel`
/// fires.
pub async fn split_container_async(
    input: PathBuf,
    output_dir: PathBuf,
    keys: KeySet,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> NxResult<Vec<PathBuf>> {
    let planned_input = input.clone();
    let planned = tokio::task::spawn_blocking(move || plan_split(&input, &keys)).await??;
    let plan = settle_plan(planned, &planned_input, progress)?;
    split_planned_async(plan, output_dir, None, progress, cancel).await
}

/// Writes a plan that [`settle_plan`] kept, off the async runtime: every
/// group under its default name in `output_dir`, or with `names` only the
/// groups it maps, each at its path. Returns the written paths.
///
/// # Errors
/// I/O errors, and [`NxError::Cancelled`] when `cancel` fires.
pub(crate) async fn split_planned_async(
    plan: SplitPlan,
    output_dir: PathBuf,
    names: Option<BTreeMap<u64, PathBuf>>,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> NxResult<Vec<PathBuf>> {
    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    // Named paths can sit in subfolders, which a failed or cancelled run
    // takes back. Created here, not in the writer, because a cancel that
    // lands after the write drops its result.
    let mut created = Vec::new();
    let result = async {
        if let Some(names) = &names {
            let parents = names.values().filter_map(|path| path.parent());
            for dir in std::iter::once(output_dir.as_path()).chain(parents) {
                create_dirs(dir, &mut created)?;
            }
        }
        progress.start(
            plan.total_bytes(names.as_ref()),
            "Splitting Switch container",
        );
        let bytes_done = Arc::new(AtomicU64::new(0));
        let proxy = AtomicProgress {
            counter: bytes_done.clone(),
        };
        let cancel_bg = cancel.clone();
        let handle = tokio::task::spawn_blocking(move || {
            write_split(&plan, &output_dir, names.as_ref(), &proxy, &cancel_bg)
        });
        publish(await_with_progress_cancel(progress, &bytes_done, handle, &cancel).await?)
    }
    .await;
    if result.is_err() {
        remove_created_dirs(&created);
    }
    result
}

/// What the newest CNMT of one title says.
#[derive(Clone, Copy)]
pub(crate) struct TitleInfo {
    pub(crate) version: u32,
    /// The CNMT content type, one of the `CNMT_TYPE_*` bytes.
    pub(crate) content_type: u8,
    /// The base application of an update or DLC.
    pub(crate) base_id: Option<u64>,
}

/// Bare content id of an NCA filename: lowercased, minus a trailing
/// `.cnmt.nca` or `.nca`, matching the ids CNMT content records carry.
fn content_id_of(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".cnmt.nca")
        .or_else(|| lower.strip_suffix(".nca"))
        .unwrap_or(&lower);
    stem.to_string()
}

fn title_id_from_prefix(name: &str) -> Option<u64> {
    let prefix = name.get(..16)?;
    if !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(prefix, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::nx::merge::{NxMergeFormat, merge_containers};
    use crate::nintendo::nx::models::cnmt::{
        CNMT_TYPE_ADD_ON_CONTENT, CNMT_TYPE_APPLICATION, CNMT_TYPE_PATCH,
    };
    use crate::nintendo::nx::models::pfs0::Pfs0;
    use crate::nintendo::nx::test_fixtures::{
        WarnRecorder, build_meta_nca, build_test_nsp, build_test_xci, synthetic_keyset,
    };
    use crate::util::NoProgress;
    use std::io::{Cursor, Write};
    use tempfile::{Builder, NamedTempFile, tempdir};

    fn id(byte: u8) -> [u8; 16] {
        [byte; 16]
    }

    fn prog(id: [u8; 16], size: usize) -> (String, Vec<u8>) {
        (format!("{}.nca", hex::encode(id)), vec![0xAB; size])
    }

    fn meta_file(
        meta_id: [u8; 16],
        title_id: u64,
        version: u32,
        ty: u8,
        contents: &[[u8; 16]],
    ) -> (String, Vec<u8>) {
        (
            format!("{}.cnmt.nca", hex::encode(meta_id)),
            build_meta_nca(title_id, version, ty, contents),
        )
    }

    fn nsp_names(path: &Path) -> Vec<String> {
        let blob = std::fs::read(path).unwrap();
        let pfs0 = Pfs0::read(&mut Cursor::new(&blob)).unwrap();
        let mut names: Vec<String> = pfs0.files.iter().map(|f| f.name.clone()).collect();
        names.sort();
        names
    }

    fn write_nsp(files: &[(String, Vec<u8>)]) -> NamedTempFile {
        let blob = build_test_nsp(files);
        let mut f = Builder::new().suffix(".nsp").tempfile().unwrap();
        std::io::Write::write_all(&mut f, &blob).unwrap();
        f.flush().unwrap();
        f
    }

    #[test]
    fn splits_two_titles() {
        let nsp = write_nsp(&[
            meta_file(
                id(0x01),
                0x0100_AAAA_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
            meta_file(
                id(0x02),
                0x0100_BBBB_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x22)],
            ),
            prog(id(0x22), 0x800),
        ]);
        let dir = tempdir().unwrap();
        let out = split_container(
            nsp.path(),
            dir.path(),
            &synthetic_keyset(),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(out.len(), 2);

        let mut sets: Vec<Vec<String>> = out.iter().map(|p| nsp_names(p)).collect();
        sets.sort();
        let mut want = vec![
            {
                let mut v = vec![
                    format!("{}.cnmt.nca", hex::encode(id(0x01))),
                    format!("{}.nca", hex::encode(id(0x11))),
                ];
                v.sort();
                v
            },
            {
                let mut v = vec![
                    format!("{}.cnmt.nca", hex::encode(id(0x02))),
                    format!("{}.nca", hex::encode(id(0x22))),
                ];
                v.sort();
                v
            },
        ];
        want.sort();
        assert_eq!(sets, want);
    }

    #[test]
    fn names_base_patch_dlc() {
        let nsp = write_nsp(&[
            meta_file(
                id(0x01),
                0x0100_AAAA_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
            meta_file(
                id(0x02),
                0x0100_AAAA_0000_0800,
                0x10000,
                CNMT_TYPE_PATCH,
                &[id(0x22)],
            ),
            prog(id(0x22), 0x800),
            meta_file(
                id(0x03),
                0x0100_AAAA_0000_1000,
                0,
                CNMT_TYPE_ADD_ON_CONTENT,
                &[id(0x33)],
            ),
            prog(id(0x33), 0x800),
        ]);
        let dir = tempdir().unwrap();
        let out = split_container(
            nsp.path(),
            dir.path(),
            &synthetic_keyset(),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(out.len(), 3);

        let names: Vec<String> = out
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().any(|n| n.contains("[0100AAAA00000000]")
            && !n.contains("[UPD]")
            && !n.contains("[DLC]")));
        assert!(
            names
                .iter()
                .any(|n| n.contains("[0100AAAA00000800]") && n.contains("[UPD]"))
        );
        assert!(
            names
                .iter()
                .any(|n| n.contains("[0100AAAA00001000]") && n.contains("[DLC]"))
        );
    }

    #[test]
    fn names_title_with_its_highest_cnmt_version() {
        let title = 0x0100_DDDD_0000_0800;
        let nsp = write_nsp(&[
            meta_file(id(0x01), title, 1, CNMT_TYPE_PATCH, &[id(0x11)]),
            prog(id(0x11), 0x800),
            meta_file(id(0x02), title, 0x30000, CNMT_TYPE_PATCH, &[id(0x22)]),
            prog(id(0x22), 0x800),
            meta_file(
                id(0x03),
                0x0100_CCCC_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x33)],
            ),
            prog(id(0x33), 0x800),
        ]);
        let dir = tempdir().unwrap();
        let out = split_container(
            nsp.path(),
            dir.path(),
            &synthetic_keyset(),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(out.len(), 2);

        let name = out
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .find(|name| name.contains("[0100DDDD00000800]"))
            .unwrap();
        assert!(name.contains("[v196608]"), "{name}");
    }

    #[test]
    fn skips_unreferenced_nca_whose_header_cannot_be_read() {
        let nsp = write_nsp(&[
            meta_file(
                id(0x01),
                0x0100_EEEE_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
            meta_file(
                id(0x02),
                0x0100_BBBB_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x22)],
            ),
            prog(id(0x22), 0x800),
            (format!("{}.nca", hex::encode(id(0x99))), vec![0u8; 0x400]),
        ]);
        let dir = tempdir().unwrap();
        let recorder = WarnRecorder::default();
        let out = split_container(
            nsp.path(),
            dir.path(),
            &synthetic_keyset(),
            &recorder,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(out.len(), 2);
        let names = out
            .iter()
            .map(|path| nsp_names(path))
            .find(|names| names.contains(&format!("{}.cnmt.nca", hex::encode(id(0x01)))))
            .unwrap();
        assert_eq!(names, {
            let mut v = vec![
                format!("{}.cnmt.nca", hex::encode(id(0x01))),
                format!("{}.nca", hex::encode(id(0x11))),
            ];
            v.sort();
            v
        });
        let warnings = recorder.warnings.lock().unwrap();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains(&hex::encode(id(0x99))) && w.contains("skipping")),
            "{warnings:?}"
        );
    }

    /// Fires `cancel` once the blocking write has already finished, the
    /// race `await_with_progress_cancel` maps to `Cancelled`.
    struct CancelOnFinish(CancelToken);

    impl ProgressReporter for CancelOnFinish {
        fn start(&self, _total: u64, _msg: &str) {}
        fn inc(&self, _delta: u64) {}
        fn finish(&self) {
            self.0.cancel();
        }
    }

    #[tokio::test]
    async fn async_split_cancelled_after_completion_leaves_no_files() {
        let nsp = write_nsp(&[
            meta_file(
                id(0x01),
                0x0100_7777_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
            meta_file(
                id(0x02),
                0x0100_BBBB_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x22)],
            ),
            prog(id(0x22), 0x800),
        ]);
        let dir = tempdir().unwrap();
        let cancel = CancelToken::new();
        let err = split_container_async(
            nsp.path().to_path_buf(),
            dir.path().to_path_buf(),
            synthetic_keyset(),
            &CancelOnFinish(cancel.clone()),
            cancel,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, NxError::Cancelled(_)));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn async_split_replays_plan_warnings() {
        let nsp = write_nsp(&[
            meta_file(
                id(0x01),
                0x0100_8888_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
            meta_file(
                id(0x02),
                0x0100_BBBB_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x22)],
            ),
            prog(id(0x22), 0x800),
            (format!("{}.nca", hex::encode(id(0x99))), vec![0u8; 0x400]),
        ]);
        let dir = tempdir().unwrap();
        let recorder = WarnRecorder::default();
        let out = split_container_async(
            nsp.path().to_path_buf(),
            dir.path().to_path_buf(),
            synthetic_keyset(),
            &recorder,
            CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(out.len(), 2);
        let warnings = recorder.warnings.lock().unwrap();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains(&hex::encode(id(0x99))) && w.contains("skipping")),
            "{warnings:?}"
        );
    }

    #[test]
    fn single_title_container_is_refused_without_writes() {
        let nsp = write_nsp(&[
            meta_file(
                id(0x01),
                0x0100_FFFF_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
        ]);
        let dir = tempdir().unwrap();
        let err = split_container(
            nsp.path(),
            dir.path(),
            &synthetic_keyset(),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap_err();
        assert!(matches!(err, NxError::SingleTitle));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// A single-title XCI is a real XCI-to-NSP conversion, not a skip: the
    /// one title group is written out.
    #[test]
    fn single_title_xci_converts_instead_of_skipping() {
        let ncas = [
            meta_file(
                id(0x01),
                0x0100_FFFF_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
        ];
        let mut xci = Builder::new().suffix(".xci").tempfile().unwrap();
        std::io::Write::write_all(&mut xci, &build_test_xci(&ncas)).unwrap();
        xci.flush().unwrap();
        let dir = tempdir().unwrap();
        let out = split_container(
            xci.path(),
            dir.path(),
            &synthetic_keyset(),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(out.len(), 1);
        assert!(out[0].extension().is_some_and(|ext| ext == "nsp"));
    }

    /// The skip follows the detected container, not the file name: an NSP
    /// saved as `.xci` is still a pointless re-copy.
    #[test]
    fn single_title_nsp_named_xci_is_still_skipped() {
        let nsp = write_nsp(&[
            meta_file(
                id(0x01),
                0x0100_FFFF_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
        ]);
        let renamed = nsp.path().with_extension("xci");
        std::fs::copy(nsp.path(), &renamed).unwrap();
        let dir = tempdir().unwrap();
        let err = split_container(
            &renamed,
            dir.path(),
            &synthetic_keyset(),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap_err();
        let _ = std::fs::remove_file(&renamed);
        assert!(matches!(err, NxError::SingleTitle));
    }

    #[test]
    fn merge_then_split_round_trips() {
        let base = write_nsp(&[
            meta_file(
                id(0x01),
                0x0100_CCCC_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
        ]);
        let update = write_nsp(&[
            meta_file(
                id(0x02),
                0x0100_CCCC_0000_0800,
                0x10000,
                CNMT_TYPE_PATCH,
                &[id(0x22)],
            ),
            prog(id(0x22), 0x800),
        ]);

        let merged = NamedTempFile::new().unwrap();
        merge_containers(
            &[base.path().to_path_buf(), update.path().to_path_buf()],
            merged.path(),
            NxMergeFormat::Nsp,
            &synthetic_keyset(),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();

        let dir = tempdir().unwrap();
        let out = split_container(
            merged.path(),
            dir.path(),
            &synthetic_keyset(),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(out.len(), 2);

        let mut sets: Vec<Vec<String>> = out.iter().map(|p| nsp_names(p)).collect();
        sets.sort();
        let mut base_set = vec![
            format!("{}.cnmt.nca", hex::encode(id(0x01))),
            format!("{}.nca", hex::encode(id(0x11))),
        ];
        base_set.sort();
        let mut update_set = vec![
            format!("{}.cnmt.nca", hex::encode(id(0x02))),
            format!("{}.nca", hex::encode(id(0x22))),
        ];
        update_set.sort();
        let mut want = vec![base_set, update_set];
        want.sort();
        assert_eq!(sets, want);
    }

    #[cfg(unix)]
    #[test]
    fn split_replaces_planted_symlink_without_touching_target() {
        let nsp = write_nsp(&[
            meta_file(
                id(0x01),
                0x0100_AAAA_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
            meta_file(
                id(0x02),
                0x0100_BBBB_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x22)],
            ),
            prog(id(0x22), 0x800),
        ]);
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let target = outside.path().join("outside.bin");
        std::fs::write(&target, b"outside").unwrap();
        let stem = nsp
            .path()
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let planted = dir
            .path()
            .join(format!("{stem} [0100AAAA00000000] [v0].nsp"));
        std::os::unix::fs::symlink(&target, &planted).unwrap();

        let out = split_container(
            nsp.path(),
            dir.path(),
            &synthetic_keyset(),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(out.len(), 2);

        let metadata = std::fs::symlink_metadata(&planted).unwrap();
        assert!(!metadata.file_type().is_symlink());
        let names = nsp_names(&planted);
        assert_eq!(
            names,
            vec![
                format!("{}.cnmt.nca", hex::encode(id(0x01))),
                format!("{}.nca", hex::encode(id(0x11))),
            ]
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"outside");
    }

    #[test]
    fn failed_split_leaves_existing_outputs_and_no_scratch_files() {
        let files = [
            meta_file(
                id(0x01),
                0x0100_AAAA_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x11)],
            ),
            prog(id(0x11), 0x800),
            meta_file(
                id(0x02),
                0x0100_BBBB_0000_0000,
                0,
                CNMT_TYPE_APPLICATION,
                &[id(0x22)],
            ),
            prog(id(0x22), 0x800),
        ];
        let blob = build_test_nsp(&files);
        let mut input = Builder::new().suffix(".nsp").tempfile().unwrap();
        input.write_all(&blob).unwrap();
        input.flush().unwrap();
        // Cut into the last copy source so the second group's write fails
        // after the first group was fully staged.
        input.as_file().set_len(blob.len() as u64 - 0x100).unwrap();
        let dir = tempdir().unwrap();
        let stem = input
            .path()
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let existing_a = dir
            .path()
            .join(format!("{stem} [0100AAAA00000000] [v0].nsp"));
        let existing_b = dir
            .path()
            .join(format!("{stem} [0100BBBB00000000] [v0].nsp"));
        std::fs::write(&existing_a, b"old-a").unwrap();
        std::fs::write(&existing_b, b"old-b").unwrap();

        let err = split_container(
            input.path(),
            dir.path(),
            &synthetic_keyset(),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap_err();
        assert!(matches!(err, NxError::IoError(_)));

        assert_eq!(std::fs::read(&existing_a).unwrap(), b"old-a");
        assert_eq!(std::fs::read(&existing_b).unwrap(), b"old-b");
        assert!(!crate::util::scratch_output_exists(&existing_a).unwrap());
        assert!(!crate::util::scratch_output_exists(&existing_b).unwrap());
    }
}
