//! The `rom-converto.toml` config file: discovery, parsing, and the
//! per-format default and preset structures. Precedence is
//! flag > preset > config default > built-in default; presets and
//! top-level format defaults never merge, a preset fully replaces the
//! top-level defaults for the formats it sets.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Context;

mod write;
pub use write::*;

pub const CONFIG_FILENAMES: [&str; 2] = ["rom-converto.toml", ".rom-converto.toml"];
pub const USER_CONFIG_SUBPATH: &str = "rom-converto/config.toml";

/// Top-level `rom-converto.toml` structure: per-format defaults plus named presets.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "config.ts", optional_fields = nullable))]
pub struct UserConfig {
    pub dol: Option<DiscDefaults>,
    pub rvl: Option<DiscDefaults>,
    pub nx: Option<NxDefaults>,
    pub chd: Option<ChdDefaults>,
    pub cso: Option<CsoDefaults>,
    pub wup: Option<WupDefaults>,
    pub dat: Option<DatDefaults>,
    pub organize: Option<OrganizeDefaults>,
    #[serde(default)]
    pub presets: HashMap<String, Preset>,
}

/// Config defaults shared by the GameCube/Wii (`dol`/`rvl`) disc formats.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "config.ts", optional_fields = nullable))]
pub struct DiscDefaults {
    /// Zstandard compression level, -22 to 22. Defaults to 22.
    pub level: Option<i32>,
    /// Chunk size in bytes; must be a power of two between 32 KiB and 2 MiB.
    /// Defaults to 128 KiB.
    pub chunk_size: Option<u32>,
    pub on_conflict: Option<String>,
    pub output_dir: Option<PathBuf>,
    pub report: Option<PathBuf>,
}

/// Config defaults for Switch (`nx`) NSZ/XCZ conversion.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "config.ts", optional_fields = nullable))]
pub struct NxDefaults {
    /// Zstd compression level, 1 to 22. Defaults to 18.
    pub level: Option<i32>,
    pub mode: Option<String>,
    pub block_size_exp: Option<u8>,
    pub on_conflict: Option<String>,
    pub output_dir: Option<PathBuf>,
    pub report: Option<PathBuf>,
}

/// Config defaults for CHD compression/extraction.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "config.ts", optional_fields = nullable))]
pub struct ChdDefaults {
    pub hunk_size: Option<u32>,
    /// Codec list, e.g. `["cdlz", "cdzl", "cdfl"]`.
    pub codecs: Option<Vec<String>>,
    /// Per-codec compression level.
    pub level: Option<i32>,
    pub on_conflict: Option<String>,
    pub output_dir: Option<PathBuf>,
    pub report: Option<PathBuf>,
}

/// Config defaults for CSO/ZSO compression.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "config.ts", optional_fields = nullable))]
pub struct CsoDefaults {
    pub block_size: Option<u32>,
    pub on_conflict: Option<String>,
    pub output_dir: Option<PathBuf>,
    pub report: Option<PathBuf>,
}

/// Config defaults for Wii U (`wup`) package conversion.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "config.ts", optional_fields = nullable))]
pub struct WupDefaults {
    /// Zstd compression level, 0 to 22. Defaults to 6.
    pub level: Option<i32>,
    pub on_conflict: Option<String>,
}

/// Config defaults for DAT-based verification and matching.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "config.ts", optional_fields = nullable))]
pub struct DatDefaults {
    pub api_base: Option<String>,
    pub report: Option<PathBuf>,
    /// Minimum checksum tier always computed before consulting Playmatch: crc32, md5, sha1, sha256.
    pub input_checksum_min: Option<String>,
    /// Maximum checksum tier escalation may reach when the floor tier alone does not verify.
    pub input_checksum_max: Option<String>,
}

/// Config defaults for the `organize` library-organizing run.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "config.ts", optional_fields = nullable))]
pub struct OrganizeDefaults {
    pub output_dir: Option<PathBuf>,
    pub output_template: Option<String>,
    pub on_conflict: Option<String>,
    pub report: Option<PathBuf>,
    pub dat: Option<bool>,
    pub move_source: Option<bool>,
    pub playlists: Option<bool>,
    pub bundle: Option<bool>,
    pub no_trim: Option<bool>,
    pub no_migrate: Option<bool>,
    pub no_decrypt: Option<bool>,
    pub no_compress: Option<bool>,
    pub filter_regex: Option<Vec<String>>,
    pub filter_regex_exclude: Option<Vec<String>>,
    pub filter_language: Option<Vec<String>>,
    pub filter_region: Option<Vec<String>>,
    pub no_type: Option<Vec<String>>,
    pub only_type: Option<Vec<String>>,
    pub only_retail: Option<bool>,
    pub single: Option<bool>,
    pub prefer_game_regex: Option<Vec<String>>,
    pub prefer_verified: Option<bool>,
    pub prefer_good: Option<bool>,
    pub prefer_language: Option<Vec<String>>,
    pub prefer_region: Option<Vec<String>>,
    pub prefer_revision: Option<String>,
    pub prefer_retail: Option<bool>,
    pub prefer_parent: Option<bool>,
    pub prefer_filename_regex: Option<Vec<String>>,
    pub dir_letter: Option<bool>,
    pub dir_letter_count: Option<usize>,
    pub dir_letter_limit: Option<usize>,
    pub dir_letter_group: Option<bool>,
    pub multi_disc_dirs: Option<bool>,
    pub zip_format: Option<String>,
    pub archive_format: Option<String>,
    pub zip_exclude: Option<String>,
    pub link_mode: Option<String>,
    pub symlink_relative: Option<bool>,
    pub remove_headers: Option<Vec<String>>,
    pub trim_add_padding: Option<bool>,
    pub clean: Option<bool>,
    pub clean_exclude: Option<Vec<String>>,
    pub clean_backup: Option<PathBuf>,
    pub move_delete_dirs: Option<String>,
}

/// Field-wise merge of two config layers: preset over config file, or
/// config file over nothing.
pub trait MergeOver: Sized + Clone + Default {
    /// Returns `self` with every unset field taken from `base`.
    fn merge_over(self, base: Self) -> Self;

    /// Merges optional layers, treating an absent layer as all-unset.
    fn merge_layers(top: Option<&Self>, base: Option<&Self>) -> Self {
        top.cloned()
            .unwrap_or_default()
            .merge_over(base.cloned().unwrap_or_default())
    }
}

macro_rules! impl_merge_over {
    ($ty:ident { $($field:ident),* $(,)? }) => {
        impl MergeOver for $ty {
            fn merge_over(self, base: Self) -> Self {
                Self { $($field: self.$field.or(base.$field)),* }
            }
        }
    };
}

impl_merge_over!(DiscDefaults {
    level,
    chunk_size,
    on_conflict,
    output_dir,
    report
});
impl_merge_over!(NxDefaults {
    level,
    mode,
    block_size_exp,
    on_conflict,
    output_dir,
    report
});
impl_merge_over!(ChdDefaults {
    hunk_size,
    codecs,
    level,
    on_conflict,
    output_dir,
    report
});
impl_merge_over!(CsoDefaults {
    block_size,
    on_conflict,
    output_dir,
    report
});
impl_merge_over!(WupDefaults { level, on_conflict });
impl_merge_over!(DatDefaults {
    api_base,
    report,
    input_checksum_min,
    input_checksum_max
});
impl_merge_over!(OrganizeDefaults {
    output_dir,
    output_template,
    on_conflict,
    report,
    dat,
    move_source,
    playlists,
    bundle,
    no_trim,
    no_migrate,
    no_decrypt,
    no_compress,
    filter_regex,
    filter_regex_exclude,
    filter_language,
    filter_region,
    no_type,
    only_type,
    only_retail,
    single,
    prefer_game_regex,
    prefer_verified,
    prefer_good,
    prefer_language,
    prefer_region,
    prefer_revision,
    prefer_retail,
    prefer_parent,
    prefer_filename_regex,
    dir_letter,
    dir_letter_count,
    dir_letter_limit,
    dir_letter_group,
    multi_disc_dirs,
    zip_format,
    archive_format,
    zip_exclude,
    link_mode,
    symlink_relative,
    remove_headers,
    trim_add_padding,
    clean,
    clean_exclude,
    clean_backup,
    move_delete_dirs
});

/// A named bundle of per-format defaults that fully replaces the matching
/// top-level defaults when applied.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "config.ts", optional_fields = nullable))]
pub struct Preset {
    pub dol: Option<DiscDefaults>,
    pub rvl: Option<DiscDefaults>,
    pub nx: Option<NxDefaults>,
    pub chd: Option<ChdDefaults>,
    pub cso: Option<CsoDefaults>,
    pub wup: Option<WupDefaults>,
    pub dat: Option<DatDefaults>,
    pub organize: Option<OrganizeDefaults>,
}

/// Ordered list of paths to probe for a config file. An explicit path
/// short-circuits discovery and is the only candidate when present.
pub fn candidate_paths(
    explicit: Option<&Path>,
    cwd: &Path,
    user_config_dir: Option<&Path>,
) -> Vec<PathBuf> {
    if let Some(explicit) = explicit {
        return vec![explicit.to_path_buf()];
    }
    let mut paths = Vec::new();
    for name in CONFIG_FILENAMES {
        paths.push(cwd.join(name));
    }
    if let Some(dir) = user_config_dir {
        paths.push(dir.join(USER_CONFIG_SUBPATH));
    }
    paths
}

/// Returns the first existing config path following the search order, or
/// `None` when no config exists. An explicit path that does not exist is
/// an error so a mistyped `--config` is not silently ignored.
pub fn discover_config_path(explicit: Option<&Path>) -> anyhow::Result<Option<PathBuf>> {
    let cwd = std::env::current_dir().context("cannot determine the current directory")?;
    let user_dir = dirs::config_dir();
    let candidates = candidate_paths(explicit, &cwd, user_dir.as_deref());

    if let Some(explicit) = explicit {
        if explicit.is_file() {
            return Ok(Some(explicit.to_path_buf()));
        }
        anyhow::bail!("config file not found: {}", explicit.display());
    }

    Ok(candidates.into_iter().find(|p| p.is_file()))
}

/// Path to the per-user config file, used as the write target when no
/// config file exists yet to save a preset into. Does not check that the
/// file or its parent directory exists.
pub fn user_config_write_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join(USER_CONFIG_SUBPATH))
}

/// Loads and parses the config, applying the discovery order. A missing
/// config (without an explicit path) yields the built-in defaults. A
/// missing explicit path or malformed TOML is a hard error so user
/// mistakes are not masked.
pub fn load_config(explicit: Option<&Path>) -> anyhow::Result<UserConfig> {
    let Some(path) = discover_config_path(explicit)? else {
        return Ok(UserConfig::default());
    };
    let content = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read config file: {}", path.display()))?;
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    parse_str(&content, base).with_context(|| format!("invalid config file: {}", path.display()))
}

/// Like `load_config`, but leaves relative output paths (`output_dir`,
/// `report`, `clean_backup`) untouched instead of resolving them against
/// the config file's directory. Used by the
/// GUI so a preset saved back keeps a hand-authored relative path relative
/// instead of baking in a machine-specific absolute one.
pub fn load_config_raw(explicit: Option<&Path>) -> anyhow::Result<UserConfig> {
    let Some(path) = discover_config_path(explicit)? else {
        return Ok(UserConfig::default());
    };
    let content = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read config file: {}", path.display()))?;
    toml::from_str(&content).with_context(|| format!("invalid config file: {}", path.display()))
}

/// Validates the preset name against the config. An unknown name is an
/// error listing the available presets (sorted) so the message is
/// actionable.
pub fn resolve_preset(cfg: &UserConfig, name: Option<&str>) -> anyhow::Result<Option<Preset>> {
    let Some(name) = name else {
        return Ok(None);
    };
    if let Some(preset) = cfg.presets.get(name) {
        return Ok(Some(preset.clone()));
    }
    let mut available: Vec<&str> = cfg.presets.keys().map(String::as_str).collect();
    available.sort_unstable();
    if available.is_empty() {
        anyhow::bail!("unknown preset '{name}': the config defines no presets");
    }
    anyhow::bail!(
        "unknown preset '{name}': available presets are {}",
        available.join(", ")
    );
}

fn parse_str(content: &str, base: &Path) -> anyhow::Result<UserConfig> {
    let mut cfg: UserConfig = toml::from_str(content)?;
    resolve_paths(&mut cfg, base);
    Ok(cfg)
}

/// Relative `output_dir`/`report`/`clean_backup` paths resolve against the
/// config file's own directory, not the process CWD, so a config in the
/// user config dir behaves the same from any working directory.
fn resolve_paths(cfg: &mut UserConfig, base: &Path) {
    resolve_disc(cfg.dol.as_mut(), base);
    resolve_disc(cfg.rvl.as_mut(), base);
    resolve_nx(cfg.nx.as_mut(), base);
    resolve_chd(cfg.chd.as_mut(), base);
    resolve_cso(cfg.cso.as_mut(), base);
    resolve_dat(cfg.dat.as_mut(), base);
    resolve_organize(cfg.organize.as_mut(), base);
    for preset in cfg.presets.values_mut() {
        resolve_disc(preset.dol.as_mut(), base);
        resolve_disc(preset.rvl.as_mut(), base);
        resolve_nx(preset.nx.as_mut(), base);
        resolve_chd(preset.chd.as_mut(), base);
        resolve_cso(preset.cso.as_mut(), base);
        resolve_dat(preset.dat.as_mut(), base);
        resolve_organize(preset.organize.as_mut(), base);
    }
}

fn resolve_relative(base: &Path, p: &mut Option<PathBuf>) {
    if let Some(path) = p {
        *path = crate::util::expand_tilde(path);
        if path.is_relative() {
            *path = base.join(&*path);
        }
    }
}

fn resolve_disc(d: Option<&mut DiscDefaults>, base: &Path) {
    if let Some(d) = d {
        resolve_relative(base, &mut d.output_dir);
        resolve_relative(base, &mut d.report);
    }
}

fn resolve_nx(d: Option<&mut NxDefaults>, base: &Path) {
    if let Some(d) = d {
        resolve_relative(base, &mut d.output_dir);
        resolve_relative(base, &mut d.report);
    }
}

fn resolve_chd(d: Option<&mut ChdDefaults>, base: &Path) {
    if let Some(d) = d {
        resolve_relative(base, &mut d.output_dir);
        resolve_relative(base, &mut d.report);
    }
}

fn resolve_cso(d: Option<&mut CsoDefaults>, base: &Path) {
    if let Some(d) = d {
        resolve_relative(base, &mut d.output_dir);
        resolve_relative(base, &mut d.report);
    }
}

fn resolve_dat(d: Option<&mut DatDefaults>, base: &Path) {
    if let Some(d) = d {
        resolve_relative(base, &mut d.report);
    }
}

fn resolve_organize(d: Option<&mut OrganizeDefaults>, base: &Path) {
    if let Some(d) = d {
        resolve_relative(base, &mut d.output_dir);
        resolve_relative(base, &mut d.report);
        resolve_relative(base, &mut d.clean_backup);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "/tmp/cfg";

    fn base() -> &'static Path {
        Path::new(BASE)
    }

    #[test]
    fn parses_minimal_config() {
        let cfg = parse_str("[dol]\nlevel = 5\n", base()).unwrap();
        assert_eq!(cfg.dol.unwrap().level, Some(5));
    }

    #[test]
    fn parses_preset() {
        let cfg = parse_str("[presets.archive.nx]\nlevel = 22\n", base()).unwrap();
        let preset = &cfg.presets["archive"];
        assert_eq!(preset.nx.as_ref().unwrap().level, Some(22));
    }

    #[test]
    fn tilde_output_dir_expands_to_home_not_config_dir() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        let cfg = parse_str("[chd]\noutput_dir = \"~/roms/output\"\n", base()).unwrap();
        assert_eq!(
            cfg.chd.unwrap().output_dir.unwrap(),
            home.join("roms/output")
        );
    }

    #[test]
    fn empty_config_is_default() {
        let cfg = parse_str("", base()).unwrap();
        assert!(cfg.dol.is_none());
        assert!(cfg.nx.is_none());
        assert!(cfg.presets.is_empty());
    }

    #[test]
    fn unknown_field_is_error() {
        assert!(parse_str("[dol]\nbogus = 1\n", base()).is_err());
    }

    #[test]
    fn malformed_toml_is_error() {
        assert!(parse_str("this is = = not toml", base()).is_err());
    }

    #[test]
    fn malformed_config_message_includes_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rom-converto.toml");
        std::fs::write(&path, "this is = = not toml").unwrap();
        let err = load_config(Some(&path)).unwrap_err().to_string();
        assert!(err.contains(&path.display().to_string()));
    }

    #[test]
    fn missing_explicit_config_is_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nope.toml");
        let err = load_config(Some(&path)).unwrap_err().to_string();
        assert!(err.contains("not found"));
    }

    #[test]
    fn unknown_preset_lists_available() {
        let cfg = parse_str(
            "[presets.archive.dol]\nlevel = 22\n[presets.fast.dol]\nlevel = 3\n",
            base(),
        )
        .unwrap();
        let err = resolve_preset(&cfg, Some("nope")).unwrap_err().to_string();
        assert!(err.contains("archive"));
        assert!(err.contains("fast"));
    }

    #[test]
    fn unknown_preset_with_no_presets_is_clear() {
        let cfg = UserConfig::default();
        let err = resolve_preset(&cfg, Some("nope")).unwrap_err().to_string();
        assert!(err.contains("no presets"));
    }

    #[test]
    fn known_preset_resolves() {
        let cfg = parse_str("[presets.archive.dol]\nlevel = 22\n", base()).unwrap();
        assert!(resolve_preset(&cfg, Some("archive")).unwrap().is_some());
        assert!(resolve_preset(&cfg, None).unwrap().is_none());
    }

    #[test]
    fn relative_output_dir_resolved_against_config_dir() {
        let cfg = parse_str("[dol]\noutput_dir = \"out\"\n", base()).unwrap();
        assert_eq!(
            cfg.dol.unwrap().output_dir.unwrap(),
            Path::new(BASE).join("out")
        );
    }

    /// A relative `clean_backup` resolves against the config file's
    /// directory like `output_dir` and `report`.
    #[test]
    fn relative_clean_backup_resolved_against_config_dir() {
        let cfg = parse_str("[organize]\nclean_backup = \"bak\"\n", base()).unwrap();
        assert_eq!(
            cfg.organize.unwrap().clean_backup.unwrap(),
            Path::new(BASE).join("bak")
        );
    }

    #[test]
    fn organize_bundle_key_reaches_run_options() {
        let cfg = parse_str("[organize]\nbundle = true\n", base()).unwrap();
        let mut options = crate::runner::models::RunOptions::default();
        crate::runner::defaults::apply_organize_defaults(&mut options, None, cfg.organize.as_ref());
        assert_eq!(serde_json::to_value(&options).unwrap()["bundle"], true);
    }

    #[test]
    fn organize_no_trim_and_no_migrate_keys_reach_run_options() {
        let cfg = parse_str("[organize]\nno_trim = true\nno_migrate = true\n", base()).unwrap();
        let mut options = crate::runner::models::RunOptions::default();
        crate::runner::defaults::apply_organize_defaults(&mut options, None, cfg.organize.as_ref());
        let options = serde_json::to_value(&options).unwrap();
        assert_eq!(options["no_trim"], true);
        assert_eq!(options["no_migrate"], true);
    }

    #[test]
    fn organize_no_decrypt_key_reaches_run_options() {
        let cfg = parse_str("[organize]\nno_decrypt = true\n", base()).unwrap();
        let mut options = crate::runner::models::RunOptions::default();
        crate::runner::defaults::apply_organize_defaults(&mut options, None, cfg.organize.as_ref());
        assert_eq!(serde_json::to_value(&options).unwrap()["no_decrypt"], true);
    }

    #[test]
    fn organize_no_compress_key_reaches_run_options() {
        let cfg = parse_str("[organize]\nno_compress = true\n", base()).unwrap();
        let mut options = crate::runner::models::RunOptions::default();
        crate::runner::defaults::apply_organize_defaults(&mut options, None, cfg.organize.as_ref());
        assert_eq!(serde_json::to_value(&options).unwrap()["no_compress"], true);
    }

    #[test]
    fn absolute_output_dir_unchanged() {
        let cfg = parse_str("[dol]\noutput_dir = \"/abs/out\"\n", base()).unwrap();
        assert_eq!(cfg.dol.unwrap().output_dir.unwrap(), Path::new("/abs/out"));
    }

    #[test]
    fn parses_dat_api_base() {
        let cfg = parse_str(
            "[dat]\napi_base = \"https://example.test/api/v2\"\n",
            base(),
        )
        .unwrap();
        assert_eq!(
            cfg.dat.unwrap().api_base.as_deref(),
            Some("https://example.test/api/v2")
        );
    }

    #[test]
    fn dat_unknown_field_is_error() {
        assert!(parse_str("[dat]\nbogus = 1\n", base()).is_err());
    }

    #[test]
    fn dat_relative_report_resolved_against_config_dir() {
        let cfg = parse_str("[dat]\nreport = \"dat-report.json\"\n", base()).unwrap();
        assert_eq!(
            cfg.dat.unwrap().report.unwrap(),
            Path::new(BASE).join("dat-report.json")
        );
    }

    #[test]
    fn preset_dat_overrides_config_dat() {
        let cfg = parse_str(
            "[dat]\napi_base = \"https://config.test/api/v2\"\n[presets.p.dat]\napi_base = \"https://preset.test/api/v2\"\n",
            base(),
        )
        .unwrap();
        assert_eq!(
            cfg.presets["p"].dat.as_ref().unwrap().api_base.as_deref(),
            Some("https://preset.test/api/v2")
        );
        assert_eq!(
            cfg.dat.as_ref().unwrap().api_base.as_deref(),
            Some("https://config.test/api/v2")
        );
    }

    #[test]
    fn relative_preset_path_resolved_against_config_dir() {
        let cfg = parse_str("[presets.a.cso]\nreport = \"r.json\"\n", base()).unwrap();
        assert_eq!(
            cfg.presets["a"]
                .cso
                .as_ref()
                .unwrap()
                .report
                .as_ref()
                .unwrap(),
            &Path::new(BASE).join("r.json")
        );
    }

    #[test]
    fn discover_prefers_cwd_over_user_dir() {
        let cwd = Path::new("/work");
        let user = Path::new("/home/u/.config");
        let paths = candidate_paths(None, cwd, Some(user));
        let cwd_idx = paths.iter().position(|p| p.starts_with(cwd)).unwrap();
        let user_idx = paths.iter().position(|p| p.starts_with(user)).unwrap();
        assert!(cwd_idx < user_idx);
        assert_eq!(paths[0], cwd.join("rom-converto.toml"));
        assert_eq!(paths[1], cwd.join(".rom-converto.toml"));
    }

    #[test]
    fn explicit_path_short_circuits_discovery() {
        let explicit = Path::new("/etc/custom.toml");
        let paths = candidate_paths(Some(explicit), Path::new("/work"), Some(Path::new("/u")));
        assert_eq!(paths, vec![explicit.to_path_buf()]);
    }
}
