//! 3DS bundles in organize (`bundle`): a base game, its newest update, and
//! its newest DLC, matched by the low 32 bits of their title IDs, become one
//! Azahar bundle at the base's output with the bundle extension. A title a
//! bundle in the output folder already holds merges into that bundle
//! instead: its entries compete with the input in the same newest-wins
//! selection, and one writer rewrites it from the entries it keeps plus the
//! new members.

use super::detail::{BUNDLED_IN, SUPERSEDED_BY};
use super::plan::{Action, Decision, UnitPlan};
use crate::dat::units::DatUnit;
use crate::nintendo::ctr::bundle::{
    BundleEntry, BundleKind, BundleMember, MAX_MEMBERS, MAX_NAME_LEN, bundle_members_async,
    derive_bundle_path, list_bundle, name_key, plan_bundle_members, probe_members,
};
use crate::nintendo::ctr::info::{read_bundle_entry_title_version, read_title_version};
use crate::runner::models::OrganizeRow;
use crate::util::{CancelToken, Cancelled, FileStatus, ProgressReporter, ResolvedInput};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Title ID high words: a base application, its update, its DLC.
const BASE: u64 = 0x0004_0000;
const UPDATE: u64 = 0x0004_000E;
const DLC: u64 = 0x0004_008C;

/// Detail of a member row whose new bundle was not written because its base
/// failed.
const BASE_FAILED: &str = "not bundled: the base failed";

/// The part of a 3DS title ID a base shares with its update and DLC.
pub(super) fn title_key(id: u64) -> u32 {
    id as u32
}

pub(super) fn is_base(id: u64) -> bool {
    id >> 32 == BASE
}

/// Whether a plan's output comes out decrypted, as bundle members must.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Crypto {
    /// The source already is.
    Plain,
    /// It stays encrypted: compressed as it is, or refused.
    Encrypted,
    /// Only a run with 3DS keys decrypts it.
    NeedsKeys,
}

/// A 3DS plan's title, read while planning under `bundle`. A cartridge
/// image has no title version and counts as version 0.
#[derive(Clone, Copy, Debug)]
pub(super) struct CtrTitle {
    id: u64,
    version: u16,
    crypto: Crypto,
}

/// The bundle member extension a plan writes, if it writes one.
fn member_ext(plan: &UnitPlan) -> Option<&str> {
    let ext = match &plan.action {
        Action::Convert { ext, .. } => ext.as_str(),
        Action::Copy | Action::Link => plan.source_ext.as_str(),
        Action::Zip => return None,
    };
    matches!(ext, "zcia" | "zcci" | "zcxi").then_some(ext)
}

/// Reads the title of a Keep plan that writes a bundle member: a 3DS image
/// compressed, decrypted, or copied to `.zcia`, `.zcci` or `.zcxi`, or a CDN
/// title. `staged` is the unit's archive extraction. A title that cannot be
/// read warns and stays out of bundles.
///
/// # Errors
/// Only [`Cancelled`].
pub(super) async fn probe_title(
    plan: &UnitPlan,
    unit: &DatUnit,
    staged: Option<&ResolvedInput>,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<Option<CtrTitle>> {
    if !matches!(plan.decision, Decision::Keep) || member_ext(plan).is_none() {
        return Ok(None);
    }
    let cdn = super::cdn::is_cdn(&plan.action);
    let decrypting = matches!(
        plan.action,
        Action::Convert {
            op: "ctr.decrypt",
            ..
        }
    );
    let source = staged.map_or_else(|| plan.source.clone(), |staged| staged.path().to_path_buf());
    let unit = unit.clone();
    let token = cancel.clone();
    let read = tokio::task::spawn_blocking(move || -> Result<CtrTitle> {
        if cdn {
            let (id, version) = super::cdn::unit_title(&unit, &token)?;
            return Ok(CtrTitle {
                id,
                version,
                crypto: Crypto::NeedsKeys,
            });
        }
        let (id, version) = read_title_version(&source)?;
        let crypto = if decrypting {
            Crypto::NeedsKeys
        } else if probe_members(&[BundleMember::File(source)], &token).is_ok() {
            Crypto::Plain
        } else {
            Crypto::Encrypted
        };
        Ok(CtrTitle {
            id,
            version: version.unwrap_or(0),
            crypto,
        })
    })
    .await?;
    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    match read {
        Ok(title) => Ok(Some(title)),
        Err(err) => {
            progress.warn(&format!("{}: not bundled: {err:#}", plan.source.display()));
            Ok(None)
        }
    }
}

/// Whether a decrypt of the unit at `basis` finds 3DS keys: the build
/// carries them, or a key file given with `keys` or found from `basis`
/// supplied them.
pub(super) fn has_ctr_keys(keys: Option<&Path>, basis: &Path) -> bool {
    use crate::nintendo::ctr::constants::{common_key, key_x};
    crate::keys::console::prepare_any(keys, Some(basis)).is_ok()
        && key_x(0).is_ok()
        && common_key(0).is_some_and(|key| key.is_ok())
}

/// Settles each title only 3DS keys decrypt: it stays encrypted unless the
/// keys are found from its unit, as the unit's decrypting compress child
/// searches for them. One search per folder.
pub(super) fn settle_keys(titles: &mut [Option<CtrTitle>], units: &[DatUnit], keys: Option<&Path>) {
    let mut found: HashMap<PathBuf, bool> = HashMap::new();
    for (title, unit) in titles.iter_mut().zip(units) {
        if let Some(title) = title
            && title.crypto == Crypto::NeedsKeys
        {
            let basis = unit.display_path();
            let folder = basis.parent().unwrap_or(basis).to_path_buf();
            let has_keys = *found
                .entry(folder)
                .or_insert_with(|| has_ctr_keys(keys, basis));
            if !has_keys {
                title.crypto = Crypto::Encrypted;
            }
        }
    }
}

/// The title ID and version under which an unpatched plan may join a
/// bundle: a base, update, or DLC whose output comes out decrypted. `titles`
/// is indexed by unit, settled by [`settle_keys`], and holds nothing without
/// `bundle`.
pub(super) fn bundle_title(plan: &UnitPlan, titles: &[Option<CtrTitle>]) -> Option<(u64, u16)> {
    let title = titles.get(plan.index)?.as_ref()?;
    (plan.patch.is_none() && title.crypto != Crypto::Encrypted && role(title.id).is_some())
        .then_some((title.id, title.version))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Base,
    Update,
    Dlc,
}

fn role(id: u64) -> Option<Role> {
    match id >> 32 {
        BASE => Some(Role::Base),
        UPDATE => Some(Role::Update),
        DLC => Some(Role::Dlc),
        _ => None,
    }
}

/// A bundle in the output folder: its regular entries with the title and
/// version each holds, `None` when an entry's headers do not read.
struct HeldBundle {
    path: PathBuf,
    entries: Vec<(BundleEntry, Option<(u64, u16)>)>,
}

/// The bundles in the output folder, by the title key of each base they
/// hold.
#[derive(Default)]
pub(super) struct BundleIndex {
    bundles: Vec<HeldBundle>,
    by_key: HashMap<u32, Vec<usize>>,
}

/// Indexes the bundles under `output_dir` from their headers alone. Links
/// are never followed and `skip` drops input files. A bundle that does not
/// list, or lists past the member cap, is left out: it cannot be rewritten
/// whole. Returns warnings for the capped ones.
///
/// # Errors
/// Only [`Cancelled`].
pub(super) fn index_bundles(
    output_dir: &Path,
    skip: impl Fn(&Path) -> bool,
    cancel: &CancelToken,
) -> Result<(BundleIndex, Vec<String>)> {
    let mut index = BundleIndex::default();
    let mut warnings = Vec::new();
    let mut dirs = vec![output_dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                dirs.push(path);
                continue;
            }
            let is_bundle = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| BundleKind::from_ext(ext).is_some());
            if !kind.is_file() || !is_bundle || skip(&path) {
                continue;
            }
            let listing = match list_bundle(&path) {
                Ok(listing) if listing.truncated => {
                    warnings.push(format!(
                        "{} holds more than {MAX_MEMBERS} members; nothing merges into it",
                        path.display()
                    ));
                    continue;
                }
                Ok(listing) => listing,
                Err(_) => continue,
            };
            let entries: Vec<_> = listing
                .entries
                .into_iter()
                .filter(|entry| entry.regular)
                .map(|entry| {
                    let title = read_bundle_entry_title_version(&path, &entry)
                        .ok()
                        .map(|(id, version)| (id, version.unwrap_or(0)));
                    (entry, title)
                })
                .collect();
            let keys: BTreeSet<u32> = entries
                .iter()
                .filter_map(|(_, title)| *title)
                .filter(|&(id, _)| is_base(id))
                .map(|(id, _)| title_key(id))
                .collect();
            if keys.is_empty() {
                continue;
            }
            for key in keys {
                index
                    .by_key
                    .entry(key)
                    .or_default()
                    .push(index.bundles.len());
            }
            index.bundles.push(HeldBundle { path, entries });
        }
    }
    Ok((index, warnings))
}

/// One bundle this run writes or merges into, or the plans of a title held
/// bundles already cover.
pub(super) struct Group {
    /// The bundle every row of the group names.
    pub(super) bundle: PathBuf,
    /// Whether `bundle` is held and rewritten with the entries it keeps.
    pub(super) merge: bool,
    /// The held bundle's entries, each with the member plan that supersedes
    /// it: the rewrite drops an entry only when that member is bundled.
    pub(super) entries: Vec<(BundleEntry, Option<usize>)>,
    /// The plans converted into the bundle with their member names; a new
    /// bundle's base first.
    pub(super) members: Vec<(usize, String)>,
    /// Every plan of the group in plan order: the members and the plans
    /// grouping skipped.
    pub(super) plans: Vec<usize>,
    /// The bundles clean keeps for the group.
    pub(super) keep: Vec<PathBuf>,
    /// Each grouped plan's output path from before grouping, by plan
    /// position.
    pub(super) flat: Vec<(usize, PathBuf)>,
}

/// Groups the Keep plans that may bundle ([`bundle_title`] and `eligible`)
/// by title key. A title with one base and no held bundle becomes a new
/// bundle at the base's output; a title one held bundle holds merges into
/// it, and an input base it holds is skipped. The newest update and the
/// newest DLC join, held entries included: an older or equal input is
/// skipped, and a held entry a newer input supersedes is dropped. A title
/// two held bundles hold, or one held bundle holding a second base, is
/// skipped whole. Every grouped plan's `desired` becomes the bundle; a
/// title without exactly one base or held bundle stays as plain outputs.
pub(super) fn group_plans(
    plans: &mut [UnitPlan],
    titles: &[Option<CtrTitle>],
    index: &BundleIndex,
    eligible: impl Fn(&UnitPlan) -> bool,
) -> Vec<Group> {
    let mut by_key: BTreeMap<u32, Vec<(usize, u64, u16)>> = BTreeMap::new();
    for (position, plan) in plans.iter().enumerate() {
        if !matches!(plan.decision, Decision::Keep) || plan.desired.is_none() || !eligible(plan) {
            continue;
        }
        if let Some((id, version)) = bundle_title(plan, titles) {
            by_key
                .entry(title_key(id))
                .or_default()
                .push((position, id, version));
        }
    }
    let held_bases = |held: &HeldBundle| {
        held.entries
            .iter()
            .filter(|(_, title)| title.is_some_and(|(id, _)| is_base(id)))
            .count()
    };
    let mut groups = Vec::new();
    for (key, candidates) in by_key {
        let held: Vec<&HeldBundle> = index
            .by_key
            .get(&key)
            .map(|at| at.iter().map(|&at| &index.bundles[at]).collect())
            .unwrap_or_default();
        let bases: Vec<(usize, u64)> = candidates
            .iter()
            .filter(|&&(_, id, _)| is_base(id))
            .map(|&(position, id, _)| (position, id))
            .collect();
        let mut skips: Vec<(usize, String)> = Vec::new();
        let (bundle, mut entries, mut members) = match held.as_slice() {
            [] if bases.len() == 1 => {
                let base = &plans[bases[0].0];
                let kind = match member_ext(base) {
                    Some("zcci") => BundleKind::Cci,
                    Some("zcxi") => BundleKind::Cxi,
                    _ => BundleKind::Cia,
                };
                let desired = base
                    .desired
                    .as_deref()
                    .expect("candidates have a desired path");
                (
                    derive_bundle_path(desired, kind),
                    Vec::new(),
                    vec![bases[0]],
                )
            }
            [] => continue,
            // Two groups never rewrite one bundle.
            [held] if held_bases(held) == 1 => {
                for &(base, _) in &bases {
                    skips.push((base, format!("{BUNDLED_IN}{}", held.path.display())));
                }
                let entries = held
                    .entries
                    .iter()
                    .map(|(entry, title)| (entry.clone(), *title, None))
                    .collect();
                (held.path.clone(), entries, Vec::new())
            }
            blocked => {
                let reason = match blocked {
                    [held] => format!(
                        "{} holds more than one base; nothing merges into it",
                        held.path.display()
                    ),
                    several => {
                        let names: Vec<String> = several
                            .iter()
                            .map(|held| held.path.display().to_string())
                            .collect();
                        format!(
                            "{} bundles hold this title: {}",
                            several.len(),
                            names.join(", ")
                        )
                    }
                };
                skips.extend(
                    candidates
                        .iter()
                        .map(|&(position, ..)| (position, reason.clone())),
                );
                groups.push(settle_group(
                    plans,
                    blocked[0].path.clone(),
                    true,
                    Vec::new(),
                    Vec::new(),
                    skips,
                    blocked.iter().map(|held| held.path.clone()).collect(),
                ));
                continue;
            }
        };
        for wanted in [Role::Update, Role::Dlc] {
            let of_role = |id: u64| role(id) == Some(wanted) && title_key(id) == key;
            let inputs: Vec<(usize, u64, u16)> = candidates
                .iter()
                .copied()
                .filter(|&(_, id, _)| of_role(id))
                .collect();
            let held_version = entries
                .iter()
                .filter_map(|(_, title, _)| *title)
                .filter(|&(id, _)| of_role(id))
                .map(|(_, version)| version)
                .max();
            let chosen = inputs
                .iter()
                .copied()
                .reduce(|best, input| if input.2 > best.2 { input } else { best })
                .filter(|&(_, _, version)| held_version.is_none_or(|held| version > held));
            if let Some((position, id, _)) = chosen {
                for (_, title, replaced_by) in &mut entries {
                    if title.is_some_and(|(id, _)| of_role(id)) {
                        *replaced_by = Some(position);
                    }
                }
                members.push((position, id));
            }
            for &(position, ..) in &inputs {
                let reason = match chosen {
                    Some((chosen, _, version)) if chosen != position => format!(
                        "{SUPERSEDED_BY}{} (v{version})",
                        plans[chosen].source.display()
                    ),
                    Some(_) => continue,
                    None => format!("{BUNDLED_IN}{}", bundle.display()),
                };
                skips.push((position, reason));
            }
        }
        let keep = held.iter().map(|held| held.path.clone()).collect();
        let entries = entries
            .into_iter()
            .map(|(entry, _, replaced_by)| (entry, replaced_by))
            .collect();
        groups.push(settle_group(
            plans,
            bundle,
            !held.is_empty(),
            entries,
            members,
            skips,
            keep,
        ));
    }
    groups
}

/// Names the members, points every plan of the group at `bundle`, and turns
/// the skipped ones into Skip plans.
fn settle_group(
    plans: &mut [UnitPlan],
    bundle: PathBuf,
    merge: bool,
    entries: Vec<(BundleEntry, Option<usize>)>,
    members: Vec<(usize, u64)>,
    skips: Vec<(usize, String)>,
    mut keep: Vec<PathBuf>,
) -> Group {
    // Members keep their planned file names unless one is taken or too long
    // for a tar name; the title ID then names it. A superseded entry leaves
    // the bundle when its successor joins, so its name is free.
    let mut taken: BTreeSet<String> = entries
        .iter()
        .filter(|(_, replaced_by)| replaced_by.is_none())
        .map(|(entry, _)| name_key(&entry.name))
        .collect();
    let members: Vec<(usize, String)> = members
        .into_iter()
        .map(|(position, id)| {
            let plan = &plans[position];
            let name = plan
                .desired
                .as_deref()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let name = if name.len() > MAX_NAME_LEN || taken.contains(&name_key(&name)) {
                format!("{id:016X}.{}", member_ext(plan).unwrap_or("zcia"))
            } else {
                name
            };
            taken.insert(name_key(&name));
            (position, name)
        })
        .collect();
    let mut grouped: Vec<usize> = members
        .iter()
        .map(|&(position, _)| position)
        .chain(skips.iter().map(|&(position, _)| position))
        .collect();
    grouped.sort_unstable();
    let mut flat = Vec::with_capacity(grouped.len());
    for &position in &grouped {
        if let Some(prior) = plans[position].desired.replace(bundle.clone()) {
            flat.push((position, prior));
        }
    }
    for (position, reason) in skips {
        plans[position].decision = Decision::Skip(reason);
    }
    if !keep.contains(&bundle) {
        keep.push(bundle.clone());
    }
    Group {
        bundle,
        merge,
        entries,
        members,
        plans: grouped,
        keep,
        flat,
    }
}

/// Settles a group's converted member rows, in member order, before the
/// write: when the base of a new bundle (`base`) failed nothing is written,
/// so every member fails; otherwise a failed member fails only its own row.
/// Returns the positions of the members to bundle.
pub(super) fn bundled_members(rows: &mut [OrganizeRow], base: bool) -> Vec<usize> {
    if base && rows.first().is_some_and(|row| row.status != FileStatus::Ok) {
        for row in rows.iter_mut().skip(1) {
            row.status = FileStatus::Failed;
            row.detail = Some(BASE_FAILED.to_string());
            row.output_bytes = 0;
        }
        return Vec::new();
    }
    rows.iter()
        .enumerate()
        .filter(|(_, row)| row.status == FileStatus::Ok)
        .map(|(position, _)| position)
        .collect()
}

/// What a group's bundle is written from: the held entries no joining
/// member supersedes, then the converted file of each member in `joined`
/// (its plan position with the file).
pub(super) fn contents(group: &Group, joined: Vec<(usize, PathBuf)>) -> Vec<BundleMember> {
    let mut members: Vec<BundleMember> = group
        .entries
        .iter()
        .filter(|(_, replaced_by)| {
            replaced_by.is_none_or(|member| joined.iter().all(|&(position, _)| position != member))
        })
        .map(|(entry, _)| BundleMember::Entry {
            bundle: group.bundle.clone(),
            entry: entry.clone(),
        })
        .collect();
    members.extend(joined.into_iter().map(|(_, file)| BundleMember::File(file)));
    members
}

/// Writes the bundle at `target` from `members` through a scratch sibling
/// published only on success. With `check_space`, first refuses when the
/// new bundle does not fit beside the files already there (a merge keeps the
/// old bundle until the new one is written).
///
/// # Errors
/// Planning, space, and write errors, and [`Cancelled`].
pub(super) async fn write(
    members: Vec<BundleMember>,
    target: &Path,
    check_space: bool,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    let plan = plan_bundle_members(members)?;
    if check_space {
        let mut needed = 0u64;
        for member in &plan.members {
            needed = needed.saturating_add(match member {
                BundleMember::File(path) => std::fs::metadata(path)?.len(),
                BundleMember::Entry { entry, .. } => entry.size,
            });
        }
        crate::runner::ops::preflight_space(
            target.parent().unwrap_or_else(|| Path::new(".")),
            needed,
        )?;
    }
    bundle_members_async(plan, target.to_path_buf(), progress, cancel.clone()).await?;
    Ok(())
}

/// A private scratch folder beside `bundle` for its converted members, on
/// the bundle's volume; dropping it removes them.
///
/// # Errors
/// I/O errors creating the folder.
pub(super) async fn scratch_beside(bundle: &Path) -> std::io::Result<tempfile::TempDir> {
    if let Some(parent) = bundle.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    crate::nintendo::ctr::private_temp_dir(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: FileStatus) -> OrganizeRow {
        OrganizeRow {
            input: PathBuf::from("in"),
            output: None,
            console: None,
            action: "ctr.compress".to_string(),
            status,
            planned: false,
            verify: None,
            detail: None,
            input_bytes: 1,
            output_bytes: 1,
            elapsed_ms: 0,
            folder: None,
            missing_keys: None,
        }
    }

    #[test]
    fn a_failed_base_fails_every_member_of_a_new_bundle() {
        let mut rows = vec![
            row(FileStatus::Failed),
            row(FileStatus::Ok),
            row(FileStatus::Ok),
        ];
        assert!(bundled_members(&mut rows, true).is_empty());
        assert!(rows.iter().all(|row| row.status == FileStatus::Failed));
        assert_eq!(rows[1].detail.as_deref(), Some(BASE_FAILED));
        assert_eq!(rows[2].output_bytes, 0);
    }

    #[test]
    fn a_failed_member_fails_only_its_own_row() {
        let mut rows = vec![
            row(FileStatus::Ok),
            row(FileStatus::Failed),
            row(FileStatus::Ok),
        ];
        assert_eq!(bundled_members(&mut rows, true), vec![0, 2]);
        assert_eq!(rows[0].status, FileStatus::Ok);
        assert_eq!(rows[1].detail, None);
        assert_eq!(rows[2].status, FileStatus::Ok);
    }

    /// A held entry leaves the bundle only when the member that supersedes
    /// it joins: a member that failed to convert keeps the old one.
    #[test]
    fn a_held_entry_stays_unless_its_successor_joins() {
        let entry = |name: &str| BundleEntry {
            name: name.to_string(),
            offset: 512,
            size: 1,
            regular: true,
        };
        let group = Group {
            bundle: PathBuf::from("Game.bcia"),
            merge: true,
            entries: vec![(entry("Base.cia"), None), (entry("Update.cia"), Some(4))],
            members: vec![(4, "Update.zcia".to_string()), (7, "DLC.zcia".to_string())],
            plans: vec![4, 7],
            keep: Vec::new(),
            flat: Vec::new(),
        };
        let names = |members: Vec<BundleMember>| -> Vec<String> {
            members
                .into_iter()
                .map(|member| match member {
                    BundleMember::Entry { entry, .. } => entry.name,
                    BundleMember::File(path) => path.display().to_string(),
                })
                .collect()
        };
        assert_eq!(
            names(contents(
                &group,
                vec![(4, PathBuf::from("u")), (7, PathBuf::from("d"))]
            )),
            ["Base.cia", "u", "d"]
        );
        assert_eq!(
            names(contents(&group, vec![(7, PathBuf::from("d"))])),
            ["Base.cia", "Update.cia", "d"]
        );
    }

    /// A merge has no base among its members: its first member failing
    /// leaves the rest bundled.
    #[test]
    fn a_failed_first_member_of_a_merge_fails_only_its_own_row() {
        let mut rows = vec![row(FileStatus::Failed), row(FileStatus::Ok)];
        assert_eq!(bundled_members(&mut rows, false), vec![1]);
        assert_eq!(rows[1].status, FileStatus::Ok);
    }
}
