//! Metadata that lets a frontend render the equivalent CLI invocation for a
//! [`RunRequest`](super::models::RunRequest).
//!
//! Paths and flag names are derived from the runner's own operation and
//! option names; [`OVERRIDES`] carries only the handful of cases where the
//! CLI spells something differently or has no equivalent at all. The
//! per-operation flag lists in [`PATH_FLAGS`] are checked against clap by
//! `cli_echo_derivations_parse` in the CLI crate, so drift fails that test.

use serde::Serialize;
use std::collections::BTreeMap;

use super::ops::operation_names;

/// How a [`CliFlag`] carries its value on the command line.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "cli_echo.ts"))]
pub enum FlagKind {
    /// Present or absent, no value.
    Bool,
    /// A single value in the next argument.
    Value,
    /// A comma-separated list in the next argument.
    List,
    /// One value per flag occurrence; the flag is repeated for each value.
    Repeated,
    /// An optional comma-separated list that only takes a value in the
    /// `--flag=a,b` form; the bare flag carries its own meaning.
    EqualsList,
    /// Not a flag: the values are extra positional arguments.
    Positional,
}

/// The CLI spelling of one [`RunOptions`](super::models::RunOptions) field.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "cli_echo.ts"))]
pub struct CliFlag {
    pub flag: String,
    /// Global flags are parsed before the subcommand, so they are emitted
    /// ahead of the operation path.
    pub global: bool,
    pub kind: FlagKind,
    /// The CLI can spell this option's explicit off or empty value
    /// (`--flag=false`, `--flag=`), which overrides a config or detected value
    /// where omitting the flag would take that value.
    pub explicit_off: bool,
}

/// Everything a frontend needs to echo a request as a CLI invocation.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "cli_echo.ts"))]
pub struct CliEchoManifest {
    /// Operation name to its subcommand path.
    pub ops: BTreeMap<String, Vec<String>>,
    /// Option field name to its flag, for every field the CLI exposes.
    pub flags: BTreeMap<String, CliFlag>,
    /// Operation name to the non-global option fields its subcommand
    /// accepts. Global flags apply everywhere and are left out.
    pub op_flags: BTreeMap<String, Vec<String>>,
    /// Operation name to where its subcommand takes an output path.
    pub output: BTreeMap<String, OutputKind>,
}

/// Where a subcommand takes its output path.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "cli_echo.ts"))]
pub enum OutputKind {
    /// As a positional argument after the input.
    Positional,
    /// Only through `--output-dir`.
    OutputDir,
    /// Only through `--output`.
    OutputFlag,
    /// The subcommand writes no output to a caller-chosen destination.
    None,
}

/// A derivation the CLI does not follow.
enum Override {
    /// The subcommand path differs from the operation name.
    Path(&'static [&'static str]),
    /// Parsed before the subcommand.
    Global,
    /// The CLI spells the flag differently.
    Flag(&'static str),
    /// No CLI equivalent.
    Dropped,
}

const OVERRIDES: &[(&str, Override)] = &[
    ("config", Override::Global),
    ("preset", Override::Global),
    ("dry_run", Override::Global),
    ("skip_space_check", Override::Global),
    ("extensions", Override::Flag("--ext")),
    ("deep_verify", Override::Flag("--deep")),
    // `ctr verify` spells its TMD content-hash pass --full.
    ("content_hashes", Override::Flag("--full")),
    // Legacy alias the runner folds into output_dir before dispatch.
    ("output_dir_cia", Override::Dropped),
    // The CLI only spells the inverse, --no-media-patch.
    ("media_patch", Override::Dropped),
    // `organize` spells the move_source option --move.
    ("move_source", Override::Flag("--move")),
    // RVZ conversions are reached through the Wii/GameCube family.
    ("rvz.compress", Override::Path(&["rvl", "compress"])),
    ("rvz.decompress", Override::Path(&["rvl", "decompress"])),
    ("rvz.migrate", Override::Path(&["rvl", "migrate"])),
    // Pre-rename aliases; the CLI subcommand is ntr (nds stays a clap alias).
    ("nds.encrypt", Override::Path(&["ntr", "encrypt"])),
    ("nds.decrypt", Override::Path(&["ntr", "decrypt"])),
    ("playlist.write", Override::Path(&["playlist"])),
    ("info.read", Override::Path(&["info"])),
];

/// Every option field the CLI can carry, with the shape of its value.
const FIELDS: &[(&str, FlagKind)] = &[
    ("config", FlagKind::Value),
    ("preset", FlagKind::Value),
    ("dry_run", FlagKind::Bool),
    ("skip_space_check", FlagKind::Bool),
    ("on_conflict", FlagKind::Value),
    ("recursive", FlagKind::Bool),
    ("output_dir", FlagKind::Value),
    ("output_template", FlagKind::Value),
    ("max_depth", FlagKind::Value),
    ("report", FlagKind::Value),
    ("format", FlagKind::Value),
    ("compression", FlagKind::Value),
    ("block_size", FlagKind::Value),
    ("hunk_size", FlagKind::Value),
    ("codecs", FlagKind::Value),
    ("mode", FlagKind::Value),
    ("parent", FlagKind::Value),
    ("full", FlagKind::Bool),
    ("fix", FlagKind::Bool),
    ("level", FlagKind::Value),
    ("chunk_size", FlagKind::Value),
    ("skip_verify", FlagKind::Bool),
    ("remove_partitions", FlagKind::List),
    ("deep", FlagKind::Bool),
    ("deep_verify", FlagKind::Bool),
    ("algo", FlagKind::Value),
    ("allow_encrypted", FlagKind::Bool),
    ("content_hashes", FlagKind::Bool),
    ("trim", FlagKind::Bool),
    ("compress", FlagKind::Bool),
    ("cleanup", FlagKind::Bool),
    ("ensure_ticket_exists", FlagKind::Bool),
    ("decrypt", FlagKind::Bool),
    ("output_dir_cia", FlagKind::Value),
    ("keys", FlagKind::Value),
    ("block_size_exp", FlagKind::Value),
    ("key", FlagKind::Value),
    ("seeddb", FlagKind::Value),
    ("extensions", FlagKind::Value),
    ("playlist_mode", FlagKind::Value),
    ("api_base", FlagKind::Value),
    ("input_checksum_min", FlagKind::Value),
    ("input_checksum_max", FlagKind::Value),
    ("inputs", FlagKind::Positional),
    ("platform", FlagKind::Value),
    ("dat_id", FlagKind::Value),
    ("dat_name", FlagKind::Value),
    ("subset", FlagKind::Value),
    ("verify_after", FlagKind::Bool),
    ("delete_source", FlagKind::Bool),
    ("quick", FlagKind::Bool),
    ("skip_probe", FlagKind::Bool),
    ("media_patch", FlagKind::Bool),
    ("title", FlagKind::Value),
    ("disc_id", FlagKind::Value),
    ("splash", FlagKind::Value),
    ("icon0", FlagKind::Value),
    ("pic1", FlagKind::Value),
    ("dat", FlagKind::Bool),
    ("move_source", FlagKind::Bool),
    ("playlists", FlagKind::Bool),
    ("bundle", FlagKind::Bool),
    ("no_trim", FlagKind::Bool),
    ("no_migrate", FlagKind::Bool),
    ("no_decrypt", FlagKind::Bool),
    ("no_compress", FlagKind::Bool),
    ("input_exclude", FlagKind::Repeated),
    ("filter_regex", FlagKind::Repeated),
    ("filter_regex_exclude", FlagKind::Repeated),
    ("filter_language", FlagKind::List),
    ("filter_region", FlagKind::List),
    ("no_type", FlagKind::List),
    ("only_type", FlagKind::List),
    ("only_retail", FlagKind::Bool),
    ("single", FlagKind::Bool),
    ("prefer_game_regex", FlagKind::Repeated),
    ("prefer_verified", FlagKind::Bool),
    ("prefer_good", FlagKind::Bool),
    ("prefer_language", FlagKind::List),
    ("prefer_region", FlagKind::List),
    ("prefer_revision", FlagKind::Value),
    ("prefer_retail", FlagKind::Bool),
    ("prefer_parent", FlagKind::Bool),
    ("prefer_filename_regex", FlagKind::Repeated),
    ("dir_letter", FlagKind::Bool),
    ("dir_letter_count", FlagKind::Value),
    ("dir_letter_limit", FlagKind::Value),
    ("dir_letter_group", FlagKind::Bool),
    ("multi_disc_dirs", FlagKind::Bool),
    ("zip_format", FlagKind::Value),
    ("archive_format", FlagKind::Value),
    ("zip_exclude", FlagKind::Value),
    ("link_mode", FlagKind::Value),
    ("symlink_relative", FlagKind::Bool),
    ("remove_headers", FlagKind::EqualsList),
    ("trim_add_padding", FlagKind::Bool),
    ("patch", FlagKind::Repeated),
    ("patch_file", FlagKind::Positional),
    ("patch_only", FlagKind::Bool),
    ("clean", FlagKind::Bool),
    ("clean_exclude", FlagKind::Repeated),
    ("clean_backup", FlagKind::Value),
    ("move_delete_dirs", FlagKind::Value),
    ("romfs", FlagKind::Bool),
    ("exefs", FlagKind::Bool),
    ("save_type", FlagKind::Value),
    ("rtc", FlagKind::Bool),
    ("title_id", FlagKind::Value),
    ("icon", FlagKind::Value),
    ("banner", FlagKind::Value),
];

/// Non-global option fields each subcommand accepts, keyed by the joined
/// subcommand path so aliases and shared paths share one entry.
const PATH_FLAGS: &[(&str, &[&str])] = &[
    (
        "chd compress",
        &[
            "codecs",
            "decrypt",
            "delete_source",
            "hunk_size",
            "key",
            "level",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    (
        "chd extract",
        &[
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "parent",
            "recursive",
            "report",
        ],
    ),
    (
        "chd migrate",
        &[
            "codecs",
            "delete_source",
            "hunk_size",
            "level",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    (
        "chd to-cso",
        &[
            "block_size",
            "format",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    ("chd verify", &["fix", "max_depth", "parent", "recursive"]),
    (
        "cso compress",
        &[
            "block_size",
            "delete_source",
            "format",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    (
        "cso decompress",
        &[
            "delete_source",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    (
        "cso to-chd",
        &[
            "codecs",
            "hunk_size",
            "level",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    (
        "cso verify",
        &["content_hashes", "full", "max_depth", "recursive"],
    ),
    (
        "ctr bundle",
        &["on_conflict", "output_dir", "output_template"],
    ),
    (
        "ctr cdn-to-cia",
        &[
            "cleanup",
            "compress",
            "decrypt",
            "ensure_ticket_exists",
            "keys",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "seeddb",
        ],
    ),
    (
        "ctr compress",
        &[
            "allow_encrypted",
            "decrypt",
            "delete_source",
            "keys",
            "level",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "seeddb",
            "verify_after",
        ],
    ),
    (
        "ctr convert",
        &[
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "trim",
        ],
    ),
    (
        "ctr decompress",
        &[
            "delete_source",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "verify_after",
        ],
    ),
    (
        "ctr decrypt",
        &[
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "seeddb",
        ],
    ),
    (
        "ctr encrypt",
        &[
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "seeddb",
        ],
    ),
    (
        "ctr gba-to-cia",
        &[
            "banner",
            "icon",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "rtc",
            "save_type",
            "title",
            "title_id",
        ],
    ),
    (
        "ctr generate-cdn-ticket",
        &["keys", "output_dir", "output_template"],
    ),
    (
        "ctr unbundle",
        &["on_conflict", "output_dir", "output_template"],
    ),
    // The runner reads `content_hashes` here; `full` is the same `--full`
    // flag and would echo it twice.
    (
        "ctr verify",
        &["content_hashes", "keys", "max_depth", "recursive"],
    ),
    ("cue merge", &["on_conflict"]),
    (
        "cue to-cso",
        &[
            "format",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
        ],
    ),
    (
        "cue to-iso",
        &[
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
        ],
    ),
    (
        "dat fixdat",
        &[
            "api_base",
            "dat_id",
            "dat_name",
            "keys",
            "max_depth",
            "on_conflict",
            "platform",
            "subset",
        ],
    ),
    (
        "dat identify",
        &[
            "algo",
            "api_base",
            "input_checksum_max",
            "input_checksum_min",
            "keys",
        ],
    ),
    (
        "dat rename",
        &[
            "api_base",
            "keys",
            "max_depth",
            "on_conflict",
            "recursive",
            "report",
        ],
    ),
    (
        "dat scan",
        &["algo", "api_base", "keys", "max_depth", "quick", "report"],
    ),
    (
        "dat verify",
        &[
            "algo",
            "api_base",
            "input_checksum_max",
            "input_checksum_min",
            "keys",
            "max_depth",
            "quick",
            "recursive",
            "report",
        ],
    ),
    (
        "dol compress",
        &[
            "chunk_size",
            "delete_source",
            "keys",
            "level",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    (
        "dol convert",
        &[
            "block_size",
            "chunk_size",
            "format",
            "keys",
            "level",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "skip_verify",
        ],
    ),
    (
        "dol decompress",
        &[
            "delete_source",
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "skip_verify",
            "verify_after",
        ],
    ),
    (
        "dol migrate",
        &[
            "chunk_size",
            "keys",
            "level",
            "output_dir",
            "output_template",
            "recursive",
            "skip_verify",
        ],
    ),
    (
        "dol verify",
        &["content_hashes", "full", "keys", "max_depth", "recursive"],
    ),
    (
        "hash",
        &["algo", "keys", "max_depth", "recursive", "report"],
    ),
    ("info", &["key", "keys", "seeddb"]),
    (
        "ntr decrypt",
        &[
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    (
        "ntr encrypt",
        &[
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    (
        "nx compress",
        &[
            "block_size_exp",
            "delete_source",
            "keys",
            "level",
            "max_depth",
            "mode",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    (
        "nx decompress",
        &[
            "delete_source",
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    (
        "nx decrypt",
        &[
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    (
        "nx decrypt-firmware",
        &["keys", "on_conflict", "output_dir", "output_template"],
    ),
    (
        "nx extract",
        &[
            "exefs",
            "keys",
            "on_conflict",
            "output_dir",
            "output_template",
            "romfs",
        ],
    ),
    (
        "nx merge",
        &[
            "format",
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    (
        "nx split",
        &[
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    (
        "nx pack",
        &[
            "format",
            "keys",
            "level",
            "on_conflict",
            "output_dir",
            "output_template",
        ],
    ),
    (
        "nx rebuild",
        &["on_conflict", "output_dir", "output_template"],
    ),
    (
        "nx unpack",
        &[
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    ("nx verify", &["keys", "max_depth", "recursive"]),
    (
        "nx2 pack",
        &[
            "format",
            "level",
            "on_conflict",
            "output_dir",
            "output_template",
        ],
    ),
    (
        "nx2 unpack",
        &[
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    ("nx2 verify", &["max_depth", "recursive"]),
    (
        "organize",
        &[
            "allow_encrypted",
            "api_base",
            "archive_format",
            "bundle",
            "clean",
            "clean_backup",
            "clean_exclude",
            "dat",
            "dir_letter",
            "dir_letter_count",
            "dir_letter_group",
            "dir_letter_limit",
            "filter_language",
            "filter_regex",
            "filter_regex_exclude",
            "filter_region",
            "input_exclude",
            "key",
            "keys",
            "link_mode",
            "max_depth",
            "move_delete_dirs",
            "move_source",
            "multi_disc_dirs",
            "no_compress",
            "no_decrypt",
            "no_migrate",
            "no_trim",
            "no_type",
            "on_conflict",
            "only_retail",
            "only_type",
            "output_dir",
            "output_template",
            "patch",
            "patch_only",
            "playlists",
            "prefer_filename_regex",
            "prefer_game_regex",
            "prefer_good",
            "prefer_language",
            "prefer_parent",
            "prefer_region",
            "prefer_retail",
            "prefer_revision",
            "prefer_verified",
            "remove_headers",
            "report",
            "seeddb",
            "single",
            "symlink_relative",
            "trim_add_padding",
            "verify_after",
            "zip_exclude",
            "zip_format",
        ],
    ),
    (
        "patch apply",
        &["on_conflict", "output_dir", "output_template"],
    ),
    (
        "playlist",
        &[
            "extensions",
            "max_depth",
            "on_conflict",
            "output_dir",
            "playlist_mode",
        ],
    ),
    (
        "ps3 compress",
        &[
            "delete_source",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    (
        "ps3 decrypt",
        &[
            "delete_source",
            "key",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "skip_probe",
            "verify_after",
        ],
    ),
    ("ps3 extract", &["output_dir", "output_template"]),
    ("ps3 verify", &[]),
    ("ps4 extract", &["output_dir", "output_template"]),
    (
        "ps4 to-zar",
        &[
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    ("ps4 verify", &[]),
    (
        "ps5 compress",
        &[
            "delete_source",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    ("ps5 extract", &["output_dir", "output_template"]),
    ("ps5 verify", &[]),
    ("psp extract", &["output_dir", "output_template"]),
    (
        "psp to-iso",
        &[
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    (
        "psx to-pbp",
        &[
            "compression",
            "disc_id",
            "icon0",
            "keys",
            "on_conflict",
            "output_dir",
            "output_template",
            "pic1",
            "report",
            "splash",
            "title",
        ],
    ),
    (
        "rvl cdn-to-wad",
        &[
            "cleanup",
            "keys",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
        ],
    ),
    (
        "rvl compress",
        &[
            "chunk_size",
            "delete_source",
            "keys",
            "level",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    (
        "rvl convert",
        &[
            "block_size",
            "chunk_size",
            "compression",
            "format",
            "keys",
            "level",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "remove_partitions",
            "report",
            "skip_verify",
        ],
    ),
    (
        "rvl decompress",
        &[
            "delete_source",
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "skip_verify",
            "verify_after",
        ],
    ),
    (
        "rvl migrate",
        &[
            "chunk_size",
            "deep",
            "deep_verify",
            "keys",
            "level",
            "output_dir",
            "output_template",
            "recursive",
            "skip_verify",
        ],
    ),
    (
        "rvl verify",
        &["content_hashes", "full", "keys", "max_depth", "recursive"],
    ),
    (
        "trim",
        &[
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    (
        "untrim",
        &[
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
        ],
    ),
    ("vita extract", &["keys", "output_dir", "output_template"]),
    (
        "wup compress",
        &[
            "delete_source",
            "key",
            "keys",
            "level",
            "on_conflict",
            "output_dir",
            "output_template",
            "verify_after",
        ],
    ),
    (
        "wup cdn-to-wua",
        &[
            "cleanup",
            "keys",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
        ],
    ),
    (
        "wup decrypt",
        &["keys", "on_conflict", "output_dir", "output_template"],
    ),
    (
        "wup to-wud",
        &[
            "delete_source",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    (
        "wup to-wux",
        &[
            "delete_source",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "verify_after",
        ],
    ),
    ("wup verify", &["key", "keys", "max_depth", "recursive"]),
    (
        "xbox convert",
        &[
            "delete_source",
            "output_dir",
            "output_template",
            "verify_after",
        ],
    ),
    ("xbox extract", &["output_dir", "output_template"]),
    (
        "xenon compress",
        &[
            "delete_source",
            "output_dir",
            "output_template",
            "verify_after",
        ],
    ),
    (
        "xenon convert",
        &[
            "keys",
            "max_depth",
            "on_conflict",
            "output_dir",
            "output_template",
            "recursive",
            "report",
            "title",
        ],
    ),
    ("xenon extract", &["output_dir", "output_template"]),
    ("xenon verify", &[]),
    (
        "x1z compress",
        &[
            "delete_source",
            "level",
            "on_conflict",
            "output_dir",
            "output_template",
            "verify_after",
        ],
    ),
    ("x1z extract", &["output_dir", "output_template"]),
    ("x1z verify", &[]),
];

/// Subcommands that do not take a positional output, keyed by the joined
/// subcommand path.
const PATH_OUTPUT: &[(&str, OutputKind)] = &[
    ("chd verify", OutputKind::None),
    ("cso verify", OutputKind::None),
    ("ctr bundle", OutputKind::OutputFlag),
    ("ctr unbundle", OutputKind::OutputDir),
    ("ctr verify", OutputKind::None),
    ("dat fixdat", OutputKind::OutputFlag),
    ("dat identify", OutputKind::None),
    ("dat rename", OutputKind::None),
    ("dat scan", OutputKind::None),
    ("dat verify", OutputKind::None),
    ("dol verify", OutputKind::None),
    ("hash", OutputKind::None),
    ("info", OutputKind::None),
    ("nx extract", OutputKind::OutputDir),
    ("nx merge", OutputKind::OutputFlag),
    ("nx split", OutputKind::OutputDir),
    ("nx pack", OutputKind::OutputFlag),
    ("nx rebuild", OutputKind::OutputDir),
    ("nx unpack", OutputKind::OutputDir),
    ("nx verify", OutputKind::None),
    ("nx2 pack", OutputKind::OutputFlag),
    ("nx2 unpack", OutputKind::OutputDir),
    ("nx2 verify", OutputKind::None),
    ("organize", OutputKind::OutputDir),
    ("playlist", OutputKind::OutputDir),
    ("ps3 verify", OutputKind::None),
    ("ps4 verify", OutputKind::None),
    ("ps5 verify", OutputKind::None),
    ("rvl verify", OutputKind::None),
    ("wup compress", OutputKind::OutputFlag),
    ("wup decrypt", OutputKind::OutputFlag),
    ("wup verify", OutputKind::None),
    ("xenon verify", OutputKind::None),
    ("x1z verify", OutputKind::None),
];

fn find_override(key: &str) -> Option<&'static Override> {
    OVERRIDES.iter().find(|(k, _)| *k == key).map(|(_, o)| o)
}

/// Option fields whose explicit off or empty value has a CLI spelling that
/// overrides a config or detected value.
const EXPLICIT_OFF: &[&str] = &[
    "dat",
    "move_source",
    "playlists",
    "bundle",
    "no_trim",
    "no_migrate",
    "no_decrypt",
    "no_compress",
    "only_retail",
    "single",
    "prefer_verified",
    "prefer_good",
    "prefer_retail",
    "prefer_parent",
    "dir_letter",
    "dir_letter_group",
    "multi_disc_dirs",
    "symlink_relative",
    "trim_add_padding",
    "clean",
    "filter_regex",
    "filter_regex_exclude",
    "filter_language",
    "filter_region",
    "no_type",
    "only_type",
    "prefer_game_regex",
    "prefer_language",
    "prefer_region",
    "prefer_filename_regex",
    "clean_exclude",
    "rtc",
];

/// The subcommand path for an operation: the name split on `.`, with `_`
/// turned into `-`, unless [`OVERRIDES`] says otherwise.
pub fn cli_path(op: &str) -> Vec<String> {
    if let Some(Override::Path(path)) = find_override(op) {
        return path.iter().map(|s| (*s).to_string()).collect();
    }
    op.split('.').map(|seg| seg.replace('_', "-")).collect()
}

/// The CLI flag for an option field, or `None` when the CLI has no
/// equivalent.
pub fn cli_flag(field: &str) -> Option<CliFlag> {
    let (_, kind) = FIELDS.iter().find(|(f, _)| *f == field)?;
    let ovr = find_override(field);
    if matches!(ovr, Some(Override::Dropped)) {
        return None;
    }
    Some(CliFlag {
        flag: match ovr {
            Some(Override::Flag(flag)) => (*flag).to_string(),
            _ => format!("--{}", field.replace('_', "-")),
        },
        global: matches!(ovr, Some(Override::Global)),
        kind: *kind,
        explicit_off: EXPLICIT_OFF.contains(&field),
    })
}

/// Where a subcommand takes its output path. Positional unless
/// [`PATH_OUTPUT`] says otherwise.
fn output_kind(path: &str) -> OutputKind {
    PATH_OUTPUT
        .iter()
        .find(|(p, _)| *p == path)
        .map_or(OutputKind::Positional, |(_, kind)| *kind)
}

/// The full CLI-echo metadata for every runner operation.
pub fn manifest() -> CliEchoManifest {
    let mut ops = BTreeMap::new();
    let mut op_flags = BTreeMap::new();
    let mut output = BTreeMap::new();
    for op in operation_names() {
        let path = cli_path(op);
        let key = path.join(" ");
        let fields = PATH_FLAGS
            .iter()
            .find(|(p, _)| *p == key)
            .map(|(_, f)| f.iter().map(|s| (*s).to_string()).collect())
            .unwrap_or_default();
        op_flags.insert((*op).to_string(), fields);
        output.insert((*op).to_string(), output_kind(&key));
        ops.insert((*op).to_string(), path);
    }
    let flags = FIELDS
        .iter()
        .filter_map(|(field, _)| cli_flag(field).map(|f| ((*field).to_string(), f)))
        .collect();
    CliEchoManifest {
        ops,
        flags,
        op_flags,
        output,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_split_on_dots_and_kebab_segments() {
        assert_eq!(cli_path("chd.compress"), ["chd", "compress"]);
        assert_eq!(cli_path("cue.to_iso"), ["cue", "to-iso"]);
        assert_eq!(cli_path("ctr.cdn_to_cia"), ["ctr", "cdn-to-cia"]);
        assert_eq!(cli_path("playlist.write"), ["playlist"]);
        assert_eq!(cli_path("hash"), ["hash"]);
    }

    #[test]
    fn flags_kebab_with_overrides() {
        let on_conflict = cli_flag("on_conflict").unwrap();
        assert_eq!(on_conflict.flag, "--on-conflict");
        assert!(!on_conflict.global);
        assert_eq!(on_conflict.kind, FlagKind::Value);
        assert!(cli_flag("dry_run").unwrap().global);
        assert_eq!(cli_flag("extensions").unwrap().flag, "--ext");
        assert_eq!(cli_flag("verify_after").unwrap().flag, "--verify-after");
        assert!(cli_flag("nonexistent").is_none());
    }

    #[test]
    fn manifest_covers_every_operation() {
        let manifest = manifest();
        assert_eq!(manifest.ops.len(), operation_names().len());
        assert_eq!(manifest.op_flags.len(), manifest.ops.len());
        assert!(manifest.flags.contains_key("recursive"));
    }

    #[test]
    fn ctr_compress_echo_carries_decrypt_seeddb_and_keys() {
        let manifest = manifest();
        let flags = &manifest.op_flags["ctr.compress"];
        for field in ["decrypt", "seeddb", "keys"] {
            assert!(
                flags.iter().any(|f| f == field),
                "{field} missing from {flags:?}"
            );
        }
        assert_eq!(manifest.flags["decrypt"].flag, "--decrypt");
        assert_eq!(manifest.flags["seeddb"].flag, "--seeddb");
    }
}
