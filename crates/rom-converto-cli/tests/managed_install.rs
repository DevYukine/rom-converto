#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

/// Proxies at a closed port, so any GitHub request fails at once.
const OFFLINE: [(&str, &str); 4] = [
    ("ROM_CONVERTO_NO_UPDATE_CHECK", "1"),
    ("HTTPS_PROXY", "http://127.0.0.1:9"),
    ("HTTP_PROXY", "http://127.0.0.1:9"),
    ("ALL_PROXY", "http://127.0.0.1:9"),
];

/// Copies the built binary to `path`, creating its folders. `fs::copy` keeps the exec bit.
fn copy_binary(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_rom-converto"), path).unwrap();
}

#[test]
fn scoop_install_prints_the_scoop_update_and_keeps_the_binary() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir
        .path()
        .join("scoop/apps/rom-converto/current/rom-converto");
    copy_binary(&exe);
    std::fs::write(
        dir.path()
            .join("scoop/apps/rom-converto/current/install.json"),
        r#"{"bucket":"devyukine","architecture":"64bit"}"#,
    )
    .unwrap();
    let before = std::fs::read(&exe).unwrap();

    let output = run(Command::new(&exe).arg("self-update").envs(OFFLINE));

    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("scoop update rom-converto"), "{text}");
    assert_eq!(std::fs::read(&exe).unwrap(), before, "{text}");
}

#[test]
fn scoop_layout_without_install_json_is_a_direct_install() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir
        .path()
        .join("scoop/apps/rom-converto/current/rom-converto");
    copy_binary(&exe);

    let output = run(Command::new(&exe).arg("self-update").envs(OFFLINE));

    let text = combined(&output);
    assert!(!text.contains("scoop update"), "{text}");
}

#[test]
fn winget_install_prints_the_winget_upgrade_command() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir
        .path()
        .join("WinGet/Packages/DevYukine.RomConverto.CLI_Microsoft.Winget.Source_8wekyb3d8bbwe/rom-converto");
    copy_binary(&exe);

    let output = run(Command::new(&exe).arg("self-update").envs(OFFLINE));

    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    assert!(
        text.contains("winget upgrade --id DevYukine.RomConverto.CLI --exact"),
        "{text}"
    );
}

#[test]
fn homebrew_install_runs_brew_update_then_upgrades_from_the_tap() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path().join("brew");
    let exe = prefix.join("Cellar/rom-converto/0.0.1/bin/rom-converto");
    copy_binary(&exe);
    std::fs::write(
        prefix.join("Cellar/rom-converto/0.0.1/INSTALL_RECEIPT.json"),
        r#"{"source":{"tap":"devyukine/tap"}}"#,
    )
    .unwrap();
    let brew = prefix.join("bin/brew");
    std::fs::create_dir_all(brew.parent().unwrap()).unwrap();
    std::fs::write(&brew, "#!/bin/sh\necho \"$*\" >> \"$BREW_LOG\"\n").unwrap();
    std::fs::set_permissions(&brew, std::fs::Permissions::from_mode(0o755)).unwrap();
    let log = dir.path().join("brew.log");

    let output = run(Command::new(&exe)
        .arg("self-update")
        .envs(OFFLINE)
        .env("BREW_LOG", &log));

    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        ["update", "upgrade devyukine/tap/rom-converto"],
        "{text}"
    );
}

#[test]
fn homebrew_upgrade_failure_fails_self_update() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path().join("brew");
    let exe = prefix.join("Cellar/rom-converto/0.0.1/bin/rom-converto");
    copy_binary(&exe);
    std::fs::write(
        prefix.join("Cellar/rom-converto/0.0.1/INSTALL_RECEIPT.json"),
        r#"{"source":{"tap":"devyukine/tap"}}"#,
    )
    .unwrap();
    let brew = prefix.join("bin/brew");
    std::fs::create_dir_all(brew.parent().unwrap()).unwrap();
    std::fs::write(
        &brew,
        "#!/bin/sh\necho \"$*\" >> \"$BREW_LOG\"\nif [ \"$1\" = upgrade ]; then exit 1; fi\n",
    )
    .unwrap();
    std::fs::set_permissions(&brew, std::fs::Permissions::from_mode(0o755)).unwrap();
    let log = dir.path().join("brew.log");

    let output = run(Command::new(&exe)
        .arg("self-update")
        .envs(OFFLINE)
        .env("BREW_LOG", &log));

    let text = combined(&output);
    assert!(!output.status.success(), "{text}");
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        ["update", "upgrade devyukine/tap/rom-converto"],
        "{text}"
    );
}

fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Runs `cmd`, retrying while a fork from a parallel test still holds a freshly
/// written executable open, which makes exec fail with ETXTBSY on Linux.
fn run(cmd: &mut Command) -> Output {
    loop {
        match cmd.output() {
            Err(err) if err.raw_os_error() == Some(libc::ETXTBSY) => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            result => return result.unwrap(),
        }
    }
}
