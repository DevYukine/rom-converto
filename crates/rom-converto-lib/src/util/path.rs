//! Home-directory tilde expansion for paths read from config or CLI args.

use std::path::{Path, PathBuf};

/// Expands a leading `~` to the user's home directory. Only `~` on its own
/// or `~/...` / `~\...` are expanded; `~user` forms and paths without a
/// leading `~` are returned unchanged, as is any path when the home
/// directory can't be determined.
pub fn expand_tilde(path: &Path) -> PathBuf {
    expand_tilde_with(path, dirs::home_dir().as_deref())
}

fn expand_tilde_with(path: &Path, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return path.to_path_buf();
    };
    let Some(s) = path.to_str() else {
        return path.to_path_buf();
    };

    if s == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        return home.join(rest);
    }
    path.to_path_buf()
}

/// Lowercases `path` to compare names the way a case-insensitive volume
/// does. Such a volume takes the final sigma, which lowercasing writes at the
/// end of a word, and the plain one for the same letter, so both fold to the
/// plain one.
pub(crate) fn fold_name_case(path: &str) -> String {
    path.to_lowercase().replace('ς', "σ")
}

/// Inserts `tag` before the file extension, so `game.cia` with tag
/// `decrypted` becomes `game.decrypted.cia`. An input without an
/// extension gets `stem.tag`.
pub fn with_tag(input: &Path, tag: &str) -> PathBuf {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("out");
    let name = match input.extension().and_then(|s| s.to_str()) {
        Some(ext) if !ext.is_empty() => format!("{stem}.{tag}.{ext}"),
        _ => format!("{stem}.{tag}"),
    };
    input.with_file_name(name)
}

/// True when `a` and `b` are the same file. Canonicalization fails for an
/// output that does not exist yet, which is the common case, so that falls
/// back to a literal comparison.
pub(crate) fn is_same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Shortens a path under the home directory to a `~`-prefixed display
/// string. The inverse of `expand_tilde`, for showing paths compactly.
pub fn contract_tilde(path: &Path) -> String {
    contract_tilde_with(path, dirs::home_dir().as_deref())
}

fn contract_tilde_with(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Ok(rest) = path.strip_prefix(home)
    {
        return format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display());
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::{contract_tilde_with, expand_tilde_with};
    use std::path::{Path, PathBuf};

    fn home() -> PathBuf {
        PathBuf::from("/home/user")
    }

    #[test]
    fn bare_tilde_expands_to_home() {
        assert_eq!(expand_tilde_with(Path::new("~"), Some(&home())), home());
    }

    #[test]
    fn tilde_slash_expands() {
        assert_eq!(
            expand_tilde_with(Path::new("~/x/y"), Some(&home())),
            home().join("x/y")
        );
    }

    #[test]
    fn tilde_backslash_expands_on_all_platforms() {
        assert_eq!(
            expand_tilde_with(Path::new("~\\x"), Some(&home())),
            home().join("x")
        );
    }

    #[test]
    fn tilde_user_form_unchanged() {
        let path = Path::new("~user/x");
        assert_eq!(expand_tilde_with(path, Some(&home())), path.to_path_buf());
    }

    #[test]
    fn absolute_path_unchanged() {
        let path = Path::new("/abs/x");
        assert_eq!(expand_tilde_with(path, Some(&home())), path.to_path_buf());
    }

    #[test]
    fn relative_path_unchanged() {
        let path = Path::new("relative/x");
        assert_eq!(expand_tilde_with(path, Some(&home())), path.to_path_buf());
    }

    #[test]
    fn mixed_separator_output_path_expands() {
        // Issue #19 shape: a `~/dir` prefix joined with a backslash file name.
        assert_eq!(
            expand_tilde_with(Path::new("~/roms/output\\game.chd"), Some(&home())),
            home().join("roms/output\\game.chd")
        );
    }

    #[test]
    fn no_home_returns_unchanged() {
        let path = Path::new("~/x");
        assert_eq!(expand_tilde_with(path, None), path.to_path_buf());
    }

    #[test]
    fn contract_shortens_home_prefixed_path() {
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(
            contract_tilde_with(&home().join(".switch").join("prod.keys"), Some(&home())),
            format!("~{sep}.switch{sep}prod.keys")
        );
    }

    #[test]
    fn contract_leaves_foreign_and_homeless_paths() {
        let path = Path::new("/opt/app/prod.keys");
        assert_eq!(
            contract_tilde_with(path, Some(&home())),
            path.display().to_string()
        );
        assert_eq!(contract_tilde_with(path, None), path.display().to_string());
    }
}
