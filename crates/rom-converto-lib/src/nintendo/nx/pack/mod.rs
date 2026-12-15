//! Pack and unpack decrypted Switch and Switch 2 games: a RAW dump folder,
//! a `.nup`, a `.nx` or the Switch 1 containers of one game becomes a
//! `.nup` or `.nx`, a `.nup` or `.nx` unpacks to a RAW dump folder, and a
//! `.nx` packed from containers rebuilds them.
//!
//! [`plan_pack`] reads the input into one package set (base, updates,
//! add-ons and Switch 2 Edition programs, each a complete tree), checks
//! the platform its NPDMs or CNMTs show against the command family, and
//! refuses what the output cannot hold, all without writing. Containers
//! packed to `.nx` keep their decrypted NCAs as native snapshots with a
//! rebuild recipe per input instead. [`pack_async`] then writes the
//! archive through a scratch file and publishes it. [`plan_unpack`] and
//! [`unpack_async`] write the structured RAW layout into a scratch folder
//! and publish it; [`plan_rebuild`] and [`rebuild_async`] write the
//! containers a `.nx` keeps recipes for. Updates read from a `.nup` are
//! overlays on their base; the other inputs hold complete trees. Only
//! containers holding encrypted NCAs need keys.

mod model;
mod nup;
mod nxar;
mod raw;
pub(crate) mod switch1;

#[cfg(test)]
mod test_fixtures;

use std::fs::File;
use std::path::{Path, PathBuf};

pub(crate) use model::npdm_platform;
use model::{Budget, PackageSet, check_family};
pub use raw::{NxRawInfo, read_raw_info};
pub(crate) use raw::{is_raw_dump, is_tree_folder};

use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::extract::write::publish_dirs;
use crate::nintendo::nx::info::NxFullInfo;
use crate::nintendo::nx::keys::KeySet;
use crate::nintendo::nx::models::npdm::Platform;
use crate::nintendo::nxar::native::{self, NativePlan, Recipe};
use crate::nintendo::nxar::{NxReader, NxWriter};
use crate::util::{
    AtomicProgress, CancelToken, ProgressReporter, run_scratch_write, spawn_blocking_with_progress,
};

/// Archive format a pack writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackFormat {
    Nup,
    Nx,
}

/// What a pack or unpack reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackInputKind {
    /// A RAW dump folder.
    Raw,
    Nup,
    Nx,
    /// Switch 1 NSP, NSZ, XCI, XCZ, DNSP or DXCI files of one game, or a
    /// folder holding them.
    Container,
}

/// A checked pack: what is read, as which platform, and where it goes.
pub struct PackPlan {
    pub input: PackInputKind,
    pub platform: Platform,
    pub format: PackFormat,
    pub output: PathBuf,
    /// Bytes the pack reads: the sum of every tree file size, or for
    /// containers packed to `.nx` their decrypted size.
    pub logical_size: u64,
    /// Skipped entries and NPDMs that did not parse.
    pub warnings: Vec<String>,
    source: Source,
}

enum Source {
    Set(Box<PackageSet>),
    /// Containers packed to `.nx` as native snapshots.
    Native(NativePlan),
}

/// A checked unpack of a `.nup` or `.nx` into a RAW dump folder.
pub struct UnpackPlan {
    pub input: PackInputKind,
    pub output_dir: PathBuf,
    /// Sum of every tree file size, which is what the folder will hold.
    pub logical_size: u64,
    pub warnings: Vec<String>,
    set: PackageSet,
}

/// A checked rebuild of the DNSP and DXCI files a `.nx` keeps recipes for.
pub struct RebuildPlan {
    /// Each file the rebuild writes, below the output folder, and its size.
    pub outputs: Vec<(PathBuf, u64)>,
    reader: NxReader,
    targets: Vec<(Recipe, PathBuf)>,
}

impl RebuildPlan {
    /// The recipe name of every output, in `outputs` order, with the title
    /// it rebuilds (see [`native::recipe_title`]). Reads the archive's
    /// stored meta NCAs only, so it needs no keys.
    ///
    /// # Errors
    /// A stored meta NCA that cannot be read.
    pub(crate) fn titles(&self) -> NxResult<Vec<(&str, Option<NxFullInfo>)>> {
        let metas = native::snapshot_metas(&self.reader);
        self.targets
            .iter()
            .map(|(recipe, _)| {
                Ok((
                    recipe.name.as_str(),
                    native::recipe_title(&self.reader, &metas, recipe)?,
                ))
            })
            .collect()
    }

    /// Points the outputs at `paths`, given in `outputs` order.
    pub(crate) fn retarget(&mut self, paths: Vec<PathBuf>) {
        for (((output, _), (_, target)), path) in
            self.outputs.iter_mut().zip(&mut self.targets).zip(paths)
        {
            output.clone_from(&path);
            *target = path;
        }
    }
}

/// What `inputs` are, with the paths to read: Switch 1 containers given as
/// files or as one folder holding them, else one RAW dump folder, `.nup`
/// or `.nx`.
fn classify(inputs: &[PathBuf]) -> NxResult<(PackInputKind, Vec<PathBuf>)> {
    if !inputs.is_empty()
        && inputs
            .iter()
            .all(|p| !p.is_dir() && switch1::is_container(p))
    {
        return Ok((PackInputKind::Container, inputs.to_vec()));
    }
    let [input] = inputs else {
        return Err(NxError::UnsupportedPackInput(
            "pack reads one RAW dump folder, .nup or .nx, or the Switch containers of one game"
                .into(),
        ));
    };
    if input.is_dir()
        && let Some(files) = switch1::folder_containers(input)?
    {
        return Ok((PackInputKind::Container, files));
    }
    Ok((input_kind(input)?, inputs.to_vec()))
}

fn input_kind(input: &Path) -> NxResult<PackInputKind> {
    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        _ if input.is_dir() => Ok(PackInputKind::Raw),
        Some("nup") => Ok(PackInputKind::Nup),
        Some("nx") => Ok(PackInputKind::Nx),
        _ => Err(NxError::UnsupportedPackInput(format!(
            "{} is not a RAW dump folder, .nup or .nx",
            input.display()
        ))),
    }
}

fn read_input(
    kind: PackInputKind,
    input: &Path,
    warnings: &mut Vec<String>,
) -> NxResult<PackageSet> {
    match kind {
        PackInputKind::Raw => raw::scan(input, warnings),
        PackInputKind::Nup => nup::read(input, &mut Budget::default(), warnings),
        PackInputKind::Nx => nxar::read(input, &mut Budget::default(), warnings),
        PackInputKind::Container => unreachable!("containers are read by plan_pack"),
    }
}

/// Reads `inputs` (one RAW dump folder, `.nup` or `.nx`, or the Switch 1
/// NSP, NSZ, XCI, XCZ, DNSP or DXCI files of one game, or a folder holding
/// them) and checks that they can be packed to `format` at `output` as the
/// `family` platform. When no NPDM or CNMT shows a platform, `family`
/// decides. Containers holding encrypted NCAs need `keys`; plaintext ones
/// (DNSP, DXCI, `DNCA` or plaintext NCAs) and the other inputs do not.
/// Blocking; reads directory listings, NPDM, NSO and NCA headers, CNMTs,
/// Control NCAs and filesystem tables only.
///
/// # Errors
///
/// [`NxError::UnsupportedPackInput`] for another input or several that
/// are not all containers, a folder holding both containers and RAW dump
/// trees, a RAW package folder without a tree, containers with encrypted
/// NCAs `keys` cannot open, containers of several games or of several
/// base versions packed to `.nup`, a `.nx` holding other than one application or native NCA
/// snapshots beside file trees, or a `.nx` output without a known
/// application ID; [`NxError::SameFormat`] for a `.nup` to `.nup` or
/// `.nx` to `.nx`; [`NxError::WrongPlatform`] for content of the other
/// platform; [`NxError::EditionNeedsNx`] for a game of several programs
/// packed to `.nup`; container errors as for
/// [`decrypt_container`](crate::nintendo::nx::decrypt_container); RAW
/// layout, archive validation and I/O errors.
pub fn plan_pack(
    inputs: &[PathBuf],
    output: PathBuf,
    format: PackFormat,
    family: Platform,
    keys: Option<KeySet>,
) -> NxResult<PackPlan> {
    let (kind, paths) = classify(inputs)?;
    match (kind, format) {
        (PackInputKind::Nup, PackFormat::Nup) => return Err(NxError::SameFormat("nup")),
        (PackInputKind::Nx, PackFormat::Nx) => return Err(NxError::SameFormat("nx")),
        _ => {}
    }
    let mut warnings = Vec::new();
    let source = if kind == PackInputKind::Container {
        let plan = native::plan_native(&paths, &keys.unwrap_or_default(), &mut warnings)?;
        match format {
            PackFormat::Nup => Source::Set(Box::new(switch1::package_set(
                &plan,
                &mut Budget::default(),
                &mut warnings,
            )?)),
            PackFormat::Nx => {
                switch1::one_game(&plan)?;
                Source::Native(plan)
            }
        }
    } else {
        Source::Set(Box::new(read_input(kind, &paths[0], &mut warnings)?))
    };
    let (evidence, logical_size) = match &source {
        Source::Set(set) => (set.platform, set.logical_size()),
        Source::Native(plan) => (Some(Platform::Switch1), plan.total()),
    };
    let platform = check_family(evidence, family)?;
    match (&source, format) {
        (Source::Set(set), PackFormat::Nup) => nup::check(set)?,
        (Source::Set(set), PackFormat::Nx) => nxar::check(set)?,
        (Source::Native(_), _) => {}
    }
    Ok(PackPlan {
        input: kind,
        platform,
        format,
        output,
        logical_size,
        warnings,
        source,
    })
}

/// Writes the archive `plan` describes to a scratch file beside
/// `plan.output` and publishes it; `overwrite` replaces an existing file.
/// `level` is the zstd level. A failed or cancelled run leaves nothing.
///
/// # Errors
///
/// Source read errors (a RAW file changed since planning, or an archive
/// file failing its hash), archive writer errors, I/O errors, and
/// [`NxError::Cancelled`].
pub async fn pack_async(
    plan: PackPlan,
    level: i32,
    overwrite: bool,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> NxResult<()> {
    let PackPlan {
        platform,
        format,
        output,
        logical_size,
        source,
        ..
    } = plan;
    progress.start(
        logical_size,
        match format {
            PackFormat::Nup => "Packing NUP",
            PackFormat::Nx => "Packing NX",
        },
    );
    run_scratch_write(
        &output,
        overwrite,
        progress,
        &cancel,
        move |file, bytes_done, cancel| {
            let progress = AtomicProgress {
                counter: bytes_done,
            };
            match (source, format) {
                (Source::Set(set), PackFormat::Nup) => {
                    nup::write(&set, file, level, &progress, &cancel)?;
                }
                (Source::Set(set), PackFormat::Nx) => {
                    nxar::write(&set, platform, file, level, &progress, &cancel)?;
                }
                (Source::Native(plan), _) => {
                    let mut writer = NxWriter::create(file, level)?;
                    native::write_native(&mut writer, &plan, &progress, &cancel)?;
                    writer.finish()?;
                }
            }
            Ok(())
        },
    )
    .await
}

/// Reads the `.nup` or `.nx` at `input` for an unpack into `output_dir`.
/// Blocking; reads archive tables, and for native NCA snapshots their NCA
/// headers, CNMTs and filesystem tables.
///
/// # Errors
///
/// [`NxError::UnsupportedPackInput`] for another input, or a `.nx`
/// holding other than one application or native NCA snapshots beside file
/// trees; archive validation and I/O errors.
pub fn plan_unpack(input: &Path, output_dir: PathBuf) -> NxResult<UnpackPlan> {
    let kind = input_kind(input)?;
    if kind == PackInputKind::Raw {
        return Err(NxError::UnsupportedPackInput(format!(
            "{} is a folder; unpack reads a .nup or .nx",
            input.display()
        )));
    }
    let mut warnings = Vec::new();
    let set = read_input(kind, input, &mut warnings)?;
    Ok(UnpackPlan {
        input: kind,
        output_dir,
        logical_size: set.logical_size(),
        warnings,
        set,
    })
}

/// Writes the RAW dump folder `plan` describes (`base/`,
/// `updates/<version>/`, `dlc/<add-on id>/<version>/`, `program<N>/`,
/// plus `control.nacp` and `icon_<Language>.dat` where the archive has
/// them) into a scratch folder and publishes it at `plan.output_dir`.
/// `overwrite` replaces an existing folder; an empty one is always
/// replaced. Returns the tree bytes written.
///
/// # Errors
///
/// An `OutputExists` refusal when the folder holds files and `overwrite`
/// is off; unsafe or colliding names; archive read errors; I/O errors;
/// and [`NxError::Cancelled`].
pub async fn unpack_async(
    plan: UnpackPlan,
    overwrite: bool,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> NxResult<u64> {
    let UnpackPlan {
        output_dir,
        logical_size,
        set,
        ..
    } = plan;
    spawn_blocking_with_progress(progress, move |progress| {
        progress.start(logical_size, "Unpacking to a RAW dump");
        let written = publish_dirs(&[(&output_dir, overwrite)], progress, &cancel, |_, root| {
            raw::write(&set, root, progress, &cancel)
        });
        progress.finish();
        Ok(written?[0])
    })
    .await
}

/// Lists what the rebuild recipes of the `.nx` at `input` write into
/// `output_dir`: the DNSP or DXCI each packed container decrypts to.
/// Blocking; reads archive tables only.
///
/// # Errors
///
/// [`NxError::UnsupportedPackInput`] when the archive keeps no recipe;
/// a malformed recipe, one naming a file that is unsafe, no DNSP or DXCI,
/// repeated or `input` itself, or needing a file the archive lacks;
/// archive validation and I/O errors.
pub fn plan_rebuild(input: &Path, output_dir: PathBuf) -> NxResult<RebuildPlan> {
    let reader = NxReader::open(File::open(input)?)?;
    let targets = native::rebuild_targets(&reader, input, &output_dir)?;
    if targets.is_empty() {
        return Err(NxError::UnsupportedPackInput(format!(
            "{} keeps no rebuild recipe; only a .nx packed from Switch containers rebuilds them",
            input.display()
        )));
    }
    Ok(RebuildPlan {
        outputs: targets
            .iter()
            .map(|(recipe, path)| (path.clone(), recipe.size))
            .collect(),
        reader,
        targets,
    })
}

/// Writes every file `plan` lists, each to a scratch file checked against
/// its SHA-256, then publishes them together; `overwrite` replaces
/// existing files. A failed or cancelled run leaves nothing. Returns the
/// paths written.
///
/// # Errors
///
/// An existing output without `overwrite`, a stored file failing its
/// hash, a result not matching its SHA-256, I/O errors, and
/// [`NxError::Cancelled`].
pub async fn rebuild_async(
    plan: RebuildPlan,
    overwrite: bool,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> NxResult<Vec<PathBuf>> {
    spawn_blocking_with_progress(progress, move |progress| {
        // Saturating, as recipe sizes are untrusted.
        let total = plan
            .outputs
            .iter()
            .fold(0, |sum: u64, (_, size)| sum.saturating_add(*size));
        progress.start(total, "Rebuilding Switch containers");
        let result = native::rebuild(&plan.reader, &plan.targets, overwrite, progress, &cancel);
        progress.finish();
        result?;
        Ok(plan.outputs.into_iter().map(|(path, _)| path).collect())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::NoProgress;
    use test_fixtures::{dump, files, put};

    const S1: u64 = 0x0100_AAAA_0001_0000;
    const S2: u64 = 0x0400_AAAA_0001_0000;

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    async fn pack(
        input: &Path,
        output: &Path,
        format: PackFormat,
        family: Platform,
    ) -> NxResult<()> {
        let plan = plan_pack(
            &[input.to_path_buf()],
            output.to_path_buf(),
            format,
            family,
            None,
        )?;
        pack_async(plan, 3, false, &NoProgress, CancelToken::new()).await
    }

    async fn unpack(input: &Path, output: &Path) -> NxResult<u64> {
        let plan = plan_unpack(input, output.to_path_buf())?;
        unpack_async(plan, false, &NoProgress, CancelToken::new()).await
    }

    #[tokio::test]
    async fn raw_packs_and_unpacks_in_both_formats() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("raw");
        dump(&src, 0x300, S2, false);
        for (format, name) in [(PackFormat::Nup, "game.nup"), (PackFormat::Nx, "game.nx")] {
            let archive = dir.path().join(name);
            let out = dir.path().join(format!("out-{name}"));

            pack(&src, &archive, format, Platform::Switch2)
                .await
                .unwrap();
            let written = unpack(&archive, &out).await.unwrap();

            let want: Vec<_> = files(&src)
                .into_iter()
                .filter(|(p, _)| {
                    p.contains("/exefs/") || p.contains("/romfs/") || p.contains("/data/")
                })
                .collect();
            let got: Vec<_> = files(&out)
                .into_iter()
                .filter(|(p, _)| {
                    p.contains("/exefs/") || p.contains("/romfs/") || p.contains("/data/")
                })
                .collect();
            assert_eq!(got, want, "{name}");
            assert_eq!(
                written,
                want.iter().map(|(_, d)| d.len() as u64).sum::<u64>()
            );
        }
    }

    #[test]
    fn plans_report_input_platform_and_size() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("raw");
        dump(&src, 0x300, S2, false);
        let size: u64 = files(&src)
            .iter()
            .filter(|(p, _)| !p.ends_with("control.nacp") && !p.contains("/icon_"))
            .map(|(_, d)| d.len() as u64)
            .sum();

        let plan = plan_pack(
            std::slice::from_ref(&src),
            dir.path().join("game.nx"),
            PackFormat::Nx,
            Platform::Switch2,
            None,
        )
        .unwrap();

        assert_eq!(plan.input, PackInputKind::Raw);
        assert_eq!(plan.platform, Platform::Switch2);
        assert_eq!(plan.logical_size, size);
        assert_eq!(entries(dir.path()), ["raw"]);
    }

    #[tokio::test]
    async fn refusals_write_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let s1 = dir.path().join("s1");
        let edition = dir.path().join("edition");
        dump(&s1, 0x200, S1, false);
        dump(&edition, 0x300, S2, true);
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        pack(
            &s1,
            &out.join("game.nup"),
            PackFormat::Nup,
            Platform::Switch1,
        )
        .await
        .unwrap();
        pack(&s1, &out.join("game.nx"), PackFormat::Nx, Platform::Switch1)
            .await
            .unwrap();
        let refused = dir.path().join("refused");
        std::fs::create_dir(&refused).unwrap();

        let cases = [
            (s1.clone(), PackFormat::Nup, Platform::Switch2),
            (out.join("game.nup"), PackFormat::Nx, Platform::Switch2),
            (out.join("game.nx"), PackFormat::Nup, Platform::Switch2),
            (edition.clone(), PackFormat::Nup, Platform::Switch2),
            (edition.clone(), PackFormat::Nx, Platform::Switch1),
            (out.join("game.nup"), PackFormat::Nup, Platform::Switch1),
            (out.join("game.nx"), PackFormat::Nx, Platform::Switch1),
        ];
        for (input, format, family) in cases {
            let result = pack(&input, &refused.join("x"), format, family).await;
            assert!(result.is_err(), "{input:?} {format:?} {family:?}");
        }

        assert!(entries(&refused).is_empty());
        assert!(matches!(
            pack(
                &edition,
                &refused.join("x"),
                PackFormat::Nup,
                Platform::Switch2
            )
            .await,
            Err(NxError::EditionNeedsNx)
        ));
        assert!(matches!(
            pack(&s1, &refused.join("x"), PackFormat::Nx, Platform::Switch2).await,
            Err(NxError::WrongPlatform {
                found: Platform::Switch1
            })
        ));
    }

    #[tokio::test]
    async fn without_npdm_the_family_decides() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("raw");
        put(&src, "romfs/a.bin", b"a");

        let plan = plan_pack(
            &[src],
            dir.path().join("game.nup"),
            PackFormat::Nup,
            Platform::Switch1,
            None,
        )
        .unwrap();

        assert_eq!(plan.platform, Platform::Switch1);
    }

    #[tokio::test]
    async fn cancelled_pack_and_unpack_leave_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("raw");
        dump(&src, 0x300, S2, false);
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let archive = dir.path().join("game.nup");
        pack(&src, &archive, PackFormat::Nup, Platform::Switch2)
            .await
            .unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();

        for format in [PackFormat::Nup, PackFormat::Nx] {
            let plan = plan_pack(
                std::slice::from_ref(&src),
                out.join("x"),
                format,
                Platform::Switch2,
                None,
            )
            .unwrap();
            let result = pack_async(plan, 3, false, &NoProgress, cancel.clone()).await;
            assert!(matches!(result, Err(NxError::Cancelled(_))));
        }
        let plan = plan_unpack(&archive, out.join("dump")).unwrap();
        let result = unpack_async(plan, false, &NoProgress, cancel).await;

        assert!(matches!(result, Err(NxError::Cancelled(_))));
        assert!(entries(&out).is_empty());
    }

    #[tokio::test]
    async fn unpack_refuses_a_folder_with_files() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("raw");
        dump(&src, 0x300, S2, false);
        let archive = dir.path().join("game.nx");
        pack(&src, &archive, PackFormat::Nx, Platform::Switch2)
            .await
            .unwrap();
        let out = dir.path().join("out");
        put(&out, "keep.txt", b"keep");

        assert!(unpack(&archive, &out).await.is_err());
        assert_eq!(entries(&out), ["keep.txt"]);
    }
}
