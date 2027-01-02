//! The row details a dry-run plan reads again: `plan_entry` turns them into
//! plain words, so both sides share one definition. Reports and JSON output
//! carry these texts, so changing one changes their format.

use std::path::Path;

pub(crate) const OVERWRITE: &str = "overwrite";
pub(crate) const REWRITE_INVALID: &str = "rewrite (invalid)";
pub(crate) const MERGE: &str = "merge";
/// Before the path the output gets instead.
pub(crate) const RENAME_TO: &str = "rename to ";

pub(crate) const IN_PLACE: &str = "already in place";
/// Before the path of the bundle.
pub(crate) const BUNDLED_IN: &str = "already bundled in ";
pub(crate) const KEPT_UNDER_INPUT: &str =
    "kept: existing output is in the input tree, not rewritten";
pub(crate) const KEPT_WRITTEN: &str = "kept: this run already wrote the output";
pub(crate) const KEPT_OTHER_SOURCE: &str = "kept: it is another unit's source file";

pub(crate) const UNRECOGNIZED: &str = "unrecognized";
pub(crate) const UNSUPPORTED: &str = "unsupported";
pub(crate) const NO_RECOGNIZED_FILES: &str = "no recognized files";
pub(crate) const EXTRACTED_GAME: &str = "extracted game folder";
pub(crate) const UNREAD_TITLE: &str = "CDN folder organize cannot convert";

/// Before the source of the unit that won.
pub(crate) const DUPLICATE_OF: &str = "duplicate of ";
/// Before the output path two units share.
pub(crate) const DUPLICATE_OUTPUT: &str = "duplicate output ";
/// Before the source of the newer unit and its version.
pub(crate) const SUPERSEDED_BY: &str = "superseded by ";
pub(crate) const PATCH_ONLY: &str = "patch-only";
pub(crate) const DROPPED_BASE: &str = "single dropped its base";

pub(crate) const FILTER_REGEX: &str = "filtered: no filter_regex match";
pub(crate) const FILTER_REGEX_EXCLUDE: &str = "filtered: filter_regex_exclude match";
pub(crate) const FILTER_LANGUAGE: &str = "filtered: no filter_language match";
pub(crate) const FILTER_REGION: &str = "filtered: no filter_region match";
/// Before the kind that is left out.
pub(crate) const FILTER_NO_TYPE: &str = "filtered: no_type ";
pub(crate) const FILTER_ONLY_TYPE: &str = "filtered: only_type unmatched";
pub(crate) const FILTER_ONLY_RETAIL: &str = "filtered: only_retail";

pub(crate) const PLAYLIST_CURRENT: &str = "already current";
pub(crate) const PLAYLIST_REWRITTEN: &str = "rewrote playlist that differed";
pub(crate) const PLAYLIST_UNDER_INPUT: &str = "playlist is under the input directory";
pub(crate) const PLAYLIST_SYMLINK: &str = "playlist is a symlink";

/// Before the reason clean does not run.
pub(crate) const CLEAN_SKIPPED: &str = "clean skipped: ";
/// Before the path of the planned backup.
pub(crate) const BACK_UP_TO: &str = "would back up to ";

/// Before the path a refused write would replace; the reason follows it.
pub(crate) const REFUSED: &str = "refusing to overwrite ";
pub(crate) const REFUSED_WRITTEN: &str = "this run already wrote it";
pub(crate) const REFUSED_OTHER_SOURCE: &str = "it is another unit's source file";
pub(crate) const REFUSED_UNDER_INPUT: &str = "it is under the input directory";

/// Before the reason a move leaves an archive or a whole unit.
pub(crate) const SOURCE_KEPT: &str = "source kept: ";
/// Before the path of one source a move leaves; the reason follows it.
pub(crate) const KEPT: &str = "kept ";
pub(crate) const KEPT_SHARED: &str = "another scanned unit references it";
pub(crate) const KEPT_OUTSIDE_INPUT: &str = "it lies outside the input";

/// The note on one source a move leaves.
pub(super) fn kept_note(path: &Path, reason: &str) -> String {
    format!("{KEPT}{}: {reason}", path.display())
}
