//! Detects the package manager that installed the running binary, so update
//! paths can hand the upgrade to that manager instead of replacing the binary.

use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

const FLATPAK_APP_ID: &str = "io.github.devyukine.rom-converto";

/// A package manager that owns the running binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallSource {
    /// A Homebrew formula.
    Homebrew {
        /// The `brew` executable of the prefix that holds the keg.
        brew: PathBuf,
        /// The formula name, taken from the Cellar folder.
        formula: String,
        /// The `<user>/<repo>` tap from the install receipt, when it names a valid one.
        tap: Option<String>,
    },
    /// A Scoop app.
    Scoop {
        /// The app name, taken from the `apps` folder.
        app: String,
    },
    /// A winget portable package.
    Winget {
        /// The winget package identifier.
        id: String,
    },
    /// A pacman package, built from the AUR.
    Pacman {
        /// The package that owns the binary.
        package: String,
        /// The absolute path of the first AUR helper found on `PATH`.
        helper: Option<PathBuf>,
    },
    /// The Flatpak app.
    Flatpak {
        /// The Flatpak application ID.
        app_id: String,
    },
}

impl InstallSource {
    /// Detects how the running binary was installed, or returns `None` for a
    /// direct download.
    ///
    /// Blocks on file system checks and, on Linux, a `pacman` query, so call
    /// it from a blocking context.
    pub fn detect() -> Option<Self> {
        if Path::new("/.flatpak-info").exists()
            && std::env::var("FLATPAK_ID").is_ok_and(|id| id == FLATPAK_APP_ID)
        {
            return Some(Self::Flatpak {
                app_id: FLATPAK_APP_ID.to_owned(),
            });
        }
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        Self::detect_at(&exe).or_else(|| pacman(&exe))
    }

    /// Detects a Homebrew (Unix only), Scoop or winget install from the
    /// layout around `exe`, comparing folder names without regard to ASCII
    /// case.
    pub fn detect_at(exe: &Path) -> Option<Self> {
        let parts: Vec<Component> = exe.components().collect();
        #[cfg(unix)]
        if let Some(source) = homebrew(&parts) {
            return Some(source);
        }
        scoop(exe, &parts).or_else(|| winget(&parts))
    }

    /// Returns the package manager's display name.
    pub fn manager(&self) -> &'static str {
        match self {
            Self::Homebrew { .. } => "Homebrew",
            Self::Scoop { .. } => "Scoop",
            Self::Winget { .. } => "winget",
            Self::Pacman { .. } => "pacman",
            Self::Flatpak { .. } => "Flatpak",
        }
    }

    /// Returns the shell command that updates rom-converto, for display only.
    pub fn update_command(&self) -> String {
        match self {
            Self::Homebrew { formula, tap, .. } => {
                format!(
                    "brew update && brew upgrade {}",
                    brew_target(formula, tap.as_deref())
                )
            }
            Self::Scoop { app } => format!("scoop update {app}"),
            Self::Winget { id } => format!("winget upgrade --id {id} --exact"),
            Self::Pacman {
                package,
                helper: Some(helper),
            } => {
                let name = helper.file_name().unwrap_or(helper.as_os_str());
                format!("{} -S --needed {package}", name.to_string_lossy())
            }
            Self::Pacman { package, .. } => format!(
                "git clone https://aur.archlinux.org/{package}.git && cd {package} && makepkg -si"
            ),
            Self::Flatpak { app_id } => format!("flatpak update {app_id}"),
        }
    }

    /// Returns the programs and arguments that upgrade rom-converto in
    /// place, in the order they must run, or `None` when the user has to run
    /// [`update_command`](Self::update_command) themselves.
    pub fn upgrade_steps(&self) -> Option<Vec<(PathBuf, Vec<String>)>> {
        match self {
            Self::Homebrew { brew, formula, tap } => Some(vec![
                (brew.clone(), vec!["update".to_owned()]),
                (
                    brew.clone(),
                    vec!["upgrade".to_owned(), brew_target(formula, tap.as_deref())],
                ),
            ]),
            Self::Pacman {
                package,
                helper: Some(helper),
            } => Some(vec![(
                helper.clone(),
                vec!["-S".to_owned(), "--needed".to_owned(), package.clone()],
            )]),
            _ => None,
        }
    }
}

/// The formula argument for `brew upgrade`, qualified by its tap when known.
fn brew_target(formula: &str, tap: Option<&str>) -> String {
    match tap {
        Some(tap) => format!("{tap}/{formula}"),
        None => formula.to_owned(),
    }
}

fn is_named(part: &Component, name: &str) -> bool {
    part.as_os_str().eq_ignore_ascii_case(name)
}

/// Accepts a Homebrew formula, user or repo name. Names that start with `-`
/// would be read as options once passed to `brew`.
#[cfg(unix)]
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Matches `<prefix>/Cellar/<formula>/<version>/...` with `<prefix>/bin/brew`
/// owned by the Cellar's owner, so a `brew` planted by another user is never
/// run.
#[cfg(unix)]
fn homebrew(parts: &[Component]) -> Option<InstallSource> {
    use std::os::unix::fs::MetadataExt;

    let cellar = parts.iter().position(|part| is_named(part, "Cellar"))?;
    let [_, formula, _, _, ..] = &parts[cellar..] else {
        return None;
    };
    let formula = formula
        .as_os_str()
        .to_str()
        .filter(|name| valid_name(name))?;
    let brew = parts[..cellar]
        .iter()
        .collect::<PathBuf>()
        .join("bin")
        .join("brew");
    let brew_meta = std::fs::metadata(&brew).ok()?;
    let cellar_meta = std::fs::metadata(parts[..=cellar].iter().collect::<PathBuf>()).ok()?;
    if !brew_meta.is_file() || brew_meta.uid() != cellar_meta.uid() {
        return None;
    }
    let receipt = parts[..cellar + 3]
        .iter()
        .collect::<PathBuf>()
        .join("INSTALL_RECEIPT.json");
    Some(InstallSource::Homebrew {
        brew,
        formula: formula.to_owned(),
        tap: receipt_tap(&receipt),
    })
}

#[cfg(unix)]
fn receipt_tap(receipt: &Path) -> Option<String> {
    let text = std::fs::read_to_string(receipt).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let tap = value.pointer("/source/tap")?.as_str()?;
    let (user, repo) = tap.split_once('/')?;
    (valid_name(user) && valid_name(repo)).then(|| tap.to_owned())
}

/// Matches `.../apps/<app>/<dir>/<exe>` with `<dir>/install.json`.
fn scoop(exe: &Path, parts: &[Component]) -> Option<InstallSource> {
    let [.., apps, app, _, _] = parts else {
        return None;
    };
    if !is_named(apps, "apps") || !exe.parent()?.join("install.json").is_file() {
        return None;
    }
    Some(InstallSource::Scoop {
        app: app.as_os_str().to_str()?.to_owned(),
    })
}

/// Matches `.../WinGet/Packages/<id>_<source>/...`.
fn winget(parts: &[Component]) -> Option<InstallSource> {
    let package = parts.windows(3).find_map(|window| match window {
        [winget, packages, package]
            if is_named(winget, "WinGet") && is_named(packages, "Packages") =>
        {
            Some(package)
        }
        _ => None,
    })?;
    let (id, _) = package.as_os_str().to_str()?.split_once('_')?;
    if id.is_empty() || id.starts_with('-') {
        return None;
    }
    Some(InstallSource::Winget { id: id.to_owned() })
}

/// Asks pacman which package owns `exe`, for binaries under `/usr` on Linux.
fn pacman(exe: &Path) -> Option<InstallSource> {
    if !cfg!(target_os = "linux") || !exe.starts_with("/usr") {
        return None;
    }
    let output = Command::new("/usr/bin/pacman")
        .arg("-Qqo")
        .arg(exe)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let package = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    if package.is_empty() {
        return None;
    }
    let helper = ["paru", "yay"].into_iter().find_map(find_on_path);
    Some(InstallSource::Pacman { package, helper })
}

/// Finds `name` in the absolute `PATH` entries. Relative and empty entries
/// resolve against the working directory, where anyone could plant a file.
fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn touch(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[cfg(unix)]
    fn brew_keg(formula: &str, receipt: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempdir().unwrap();
        let keg = dir.path().join("Cellar").join(formula).join("1.0.0");
        touch(&dir.path().join("bin/brew"), "");
        touch(&keg.join("INSTALL_RECEIPT.json"), receipt);
        (dir, keg.join("bin/rom-converto"))
    }

    #[cfg(unix)]
    #[test]
    fn cellar_with_brew_and_receipt_is_homebrew_from_the_tap() {
        let (dir, exe) = brew_keg("rom-converto", r#"{"source":{"tap":"devyukine/tap"}}"#);

        assert_eq!(
            InstallSource::detect_at(&exe),
            Some(InstallSource::Homebrew {
                brew: dir.path().join("bin/brew"),
                formula: "rom-converto".into(),
                tap: Some("devyukine/tap".into()),
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn cellar_without_brew_is_not_homebrew() {
        let dir = tempdir().unwrap();
        let keg = dir.path().join("Cellar/rom-converto/1.0.0");
        touch(
            &keg.join("INSTALL_RECEIPT.json"),
            r#"{"source":{"tap":"devyukine/tap"}}"#,
        );

        assert_eq!(
            InstallSource::detect_at(&keg.join("bin/rom-converto")),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn cellar_formula_starting_with_a_dash_is_not_homebrew() {
        let (_dir, exe) = brew_keg("-rom-converto", r#"{"source":{"tap":"devyukine/tap"}}"#);

        assert_eq!(InstallSource::detect_at(&exe), None);
    }

    #[cfg(unix)]
    #[test]
    fn invalid_receipt_taps_are_dropped() {
        for tap in ["-devyukine/tap", "devyukine/my tap"] {
            let (_dir, exe) = brew_keg(
                "rom-converto",
                &format!(r#"{{"source":{{"tap":"{tap}"}}}}"#),
            );

            assert!(
                matches!(
                    InstallSource::detect_at(&exe),
                    Some(InstallSource::Homebrew { tap: None, .. })
                ),
                "{tap}"
            );
        }
    }

    #[test]
    fn scoop_app_needs_install_json() {
        let dir = tempdir().unwrap();
        let current = dir.path().join("scoop/apps/rom-converto/current");
        let exe = current.join("rom-converto.exe");
        std::fs::create_dir_all(&current).unwrap();

        assert_eq!(InstallSource::detect_at(&exe), None);

        touch(&current.join("install.json"), "{}");

        assert_eq!(
            InstallSource::detect_at(&exe),
            Some(InstallSource::Scoop {
                app: "rom-converto".into()
            })
        );
    }

    #[test]
    fn winget_package_folder_gives_the_id() {
        for packages in ["WinGet/Packages", "winget/packages"] {
            let exe = Path::new("/Users/u/AppData/Local/Microsoft")
                .join(packages)
                .join("DevYukine.RomConverto.CLI_Microsoft.Winget.Source_8wekyb3d8bbwe")
                .join("rom-converto.exe");

            assert_eq!(
                InstallSource::detect_at(&exe),
                Some(InstallSource::Winget {
                    id: "DevYukine.RomConverto.CLI".into()
                }),
                "{packages}"
            );
        }
    }

    #[test]
    fn winget_package_folder_without_a_valid_id_is_not_winget() {
        for package in [
            "_Microsoft.Winget.Source_8wekyb3d8bbwe",
            "-DevYukine.RomConverto.CLI_Microsoft.Winget.Source_8wekyb3d8bbwe",
        ] {
            let exe = Path::new("/Users/u/AppData/Local/Microsoft/WinGet/Packages")
                .join(package)
                .join("rom-converto.exe");

            assert_eq!(InstallSource::detect_at(&exe), None, "{package}");
        }
    }

    #[test]
    fn plain_path_is_a_direct_install() {
        let dir = tempdir().unwrap();

        assert_eq!(
            InstallSource::detect_at(&dir.path().join("bin/rom-converto")),
            None
        );
    }

    #[test]
    fn update_command_for_every_variant() {
        let cases = [
            (
                InstallSource::Homebrew {
                    brew: PathBuf::from("/opt/homebrew/bin/brew"),
                    formula: "rom-converto".into(),
                    tap: Some("devyukine/tap".into()),
                },
                "brew update && brew upgrade devyukine/tap/rom-converto",
            ),
            (
                InstallSource::Homebrew {
                    brew: PathBuf::from("/opt/homebrew/bin/brew"),
                    formula: "rom-converto".into(),
                    tap: None,
                },
                "brew update && brew upgrade rom-converto",
            ),
            (
                InstallSource::Scoop {
                    app: "rom-converto".into(),
                },
                "scoop update rom-converto",
            ),
            (
                InstallSource::Winget {
                    id: "DevYukine.RomConverto.CLI".into(),
                },
                "winget upgrade --id DevYukine.RomConverto.CLI --exact",
            ),
            (
                InstallSource::Pacman {
                    package: "rom-converto-bin".into(),
                    helper: Some(PathBuf::from("/usr/bin/paru")),
                },
                "paru -S --needed rom-converto-bin",
            ),
            (
                InstallSource::Pacman {
                    package: "rom-converto-bin".into(),
                    helper: None,
                },
                "git clone https://aur.archlinux.org/rom-converto-bin.git && cd rom-converto-bin && makepkg -si",
            ),
            (
                InstallSource::Flatpak {
                    app_id: FLATPAK_APP_ID.into(),
                },
                "flatpak update io.github.devyukine.rom-converto",
            ),
        ];

        for (source, command) in cases {
            assert_eq!(source.update_command(), command);
        }
    }

    #[test]
    fn upgrade_steps_run_brew_update_then_upgrade() {
        let brew = PathBuf::from("/opt/homebrew/bin/brew");
        for (tap, target) in [
            (
                Some("devyukine/tap".to_owned()),
                "devyukine/tap/rom-converto",
            ),
            (None, "rom-converto"),
        ] {
            let source = InstallSource::Homebrew {
                brew: brew.clone(),
                formula: "rom-converto".into(),
                tap,
            };

            assert_eq!(
                source.upgrade_steps(),
                Some(vec![
                    (brew.clone(), vec!["update".to_owned()]),
                    (brew.clone(), vec!["upgrade".to_owned(), target.to_owned()]),
                ])
            );
        }
    }

    #[test]
    fn upgrade_steps_run_the_aur_helper() {
        let helper = PathBuf::from("/usr/bin/paru");
        let source = InstallSource::Pacman {
            package: "rom-converto-bin".into(),
            helper: Some(helper.clone()),
        };

        assert_eq!(
            source.upgrade_steps(),
            Some(vec![(
                helper,
                vec![
                    "-S".to_owned(),
                    "--needed".to_owned(),
                    "rom-converto-bin".to_owned()
                ],
            )])
        );
    }

    #[test]
    fn upgrade_steps_leave_scoop_to_the_user() {
        let source = InstallSource::Scoop {
            app: "rom-converto".into(),
        };

        assert_eq!(source.upgrade_steps(), None);
    }
}
