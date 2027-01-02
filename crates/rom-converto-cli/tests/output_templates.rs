//! `--output-template` on `nx merge`, `nx split` and a folder-output command,
//! against synthetic NSPs. Every NCA is stored plaintext, so the keys file
//! only has to exist. HOME points at an empty directory so a `prod.keys` on
//! the machine running the tests is never read.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::nx::*;

const BASE_ID: &str = APP;
const FULL_TEMPLATE: &str = "{title} [{baseTitleId}] [v{latestVersion}] ({contentCounts}).{ext}";
const FULL_NAME: &str = "Game A [0100AAAA00010000] [v65536] (1G+1U+2D)";

fn second_dlc() -> Vec<Entry> {
    let id = DLC_ID + 1;
    let (image, _) = romfs(&dlc_romfs());
    let data = nca(NCA_DATA, id, &[romfs_section(&image)]);
    title(CNMT_ADD_ON_CONTENT, id, 0, data, 5)
}

struct Fx {
    env: Env,
    home: PathBuf,
}

impl Fx {
    fn new() -> Self {
        let env = Env::new();
        let home = env.dir.path().join("home");
        fs::create_dir(&home).unwrap();
        Self { env, home }
    }

    fn root(&self) -> &Path {
        self.env.dir.path()
    }

    fn cmd(&self) -> std::process::Command {
        let mut cmd = bin();
        cmd.env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env_remove("XDG_CONFIG_HOME")
            .current_dir(self.root());
        cmd
    }

    /// `<root>/<parent>/<name>` holding a base, an update and two DLC NSPs
    /// (or only the base when `base_only`).
    fn game(&self, parent: &str, name: &str, base_only: bool) -> PathBuf {
        let dir = self.root().join(parent).join(name);
        fs::create_dir_all(&dir).unwrap();
        let put = |file: &str, members: Vec<Entry>| {
            fs::write(dir.join(file), pfs0(&members)).unwrap();
        };
        put("base.nsp", base_title(&base_romfs()));
        if !base_only {
            put("update.nsp", update_title(V1));
            put("dlc1.nsp", dlc_title());
            put("dlc2.nsp", second_dlc());
        }
        dir
    }

    fn merge(&self, args: &[&str], paths: &[&Path]) -> Output {
        self.cmd()
            .args(args)
            .args(["nx", "merge"])
            .args(paths)
            .arg("--keys")
            .arg(&self.env.keys)
            .output()
            .unwrap()
    }

    /// Runs in the first input's parent: without `--output-dir` a template
    /// resolves against the current directory, so that is "beside the folder".
    fn merge_with(&self, args: &[&str], paths: &[&Path], extra: &[&str]) -> Output {
        self.cmd()
            .current_dir(paths[0].parent().unwrap())
            .args(args)
            .args(["nx", "merge"])
            .args(paths)
            .arg("--keys")
            .arg(&self.env.keys)
            .args(extra)
            .output()
            .unwrap()
    }

    fn super_nsp(&self) -> PathBuf {
        let mut members = base_title(&base_romfs());
        members.extend(update_title(V1));
        members.extend(dlc_title());
        self.env.input("super.nsp", members)
    }

    fn split(&self, out: &Path, extra: &[&str]) -> Output {
        let input = self.super_nsp();
        self.cmd()
            .args(["nx", "split"])
            .arg(&input)
            .arg("--keys")
            .arg(&self.env.keys)
            .arg("--output-dir")
            .arg(out)
            .args(extra)
            .output()
            .unwrap()
    }
}

/// File names directly inside `dir`, sorted.
fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[test]
fn game_folder_merge_writes_the_templated_name() {
    let fx = Fx::new();
    let game = fx.game("lib", "Game A", false);
    let lib = game.parent().unwrap();

    let output = fx.merge_with(&[], &[&game], &["--output-template", FULL_TEMPLATE]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        listing(lib),
        ["Game A".to_string(), format!("{FULL_NAME}.nsp")]
    );
    assert!(!lib.join("Game A (Merged).nsp").exists());
}

#[test]
fn game_folder_merge_with_xci_format_uses_the_xci_extension() {
    let fx = Fx::new();
    let game = fx.game("lib", "Game A", false);
    let lib = game.parent().unwrap();

    let output = fx.merge_with(
        &[],
        &[&game],
        &["--output-template", FULL_TEMPLATE, "--format", "xci"],
    );

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        listing(lib),
        ["Game A".to_string(), format!("{FULL_NAME}.xci")]
    );
}

#[test]
fn recursive_merge_names_each_game_in_the_output_dir() {
    let fx = Fx::new();
    fx.game("lib", "Game A", false);
    fx.game("lib", "Game B", true);
    let lib = fx.root().join("lib");
    let out = fx.root().join("merged");
    let out_arg = out.to_str().unwrap();

    let output = fx.merge_with(
        &["--dry-run"],
        &[&lib],
        &[
            "-R",
            "--output-dir",
            out_arg,
            "--output-template",
            "{baseTitleId} ({contentCounts}).{ext}",
        ],
    );
    assert!(output.status.success(), "{}", combined(&output));
    assert!(!out.exists(), "dry run wrote {out_arg}");

    let output = fx.merge_with(
        &[],
        &[&lib],
        &[
            "-R",
            "--output-dir",
            out_arg,
            "--output-template",
            "{baseTitleId} ({contentCounts}).{ext}",
        ],
    );

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        listing(&out),
        [
            format!("{BASE_ID} (1G).nsp"),
            format!("{BASE_ID} (1G+1U+2D).nsp")
        ]
    );
    assert_eq!(listing(&lib), ["Game A", "Game B"]);
}

#[test]
fn dry_run_prints_the_templated_name_and_writes_nothing() {
    let fx = Fx::new();
    let game = fx.game("lib", "Game A", false);
    let lib = game.parent().unwrap();

    let output = fx.merge_with(
        &["--dry-run"],
        &[&game],
        &["--output-template", FULL_TEMPLATE],
    );

    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains(&format!("{FULL_NAME}.nsp")), "{text}");
    assert_eq!(listing(lib), ["Game A"]);
}

#[test]
fn merge_without_a_template_keeps_the_default_name() {
    let fx = Fx::new();
    let game = fx.game("lib", "Game A", false);
    let lib = game.parent().unwrap();

    let output = fx.merge(&[], &[&game]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(listing(lib), ["Game A", "Game A (Merged).nsp"]);
}

#[test]
fn template_conflicts_with_an_explicit_output() {
    let fx = Fx::new();
    let a = fx.env.input("a.nsp", base_title(&base_romfs()));
    let b = fx.env.input("b.nsp", update_title(V1));
    let out = fx.root().join("out.nsp");

    let output = fx.merge_with(
        &[],
        &[&a, &b],
        &["-o", out.to_str().unwrap(), "--output-template", "X"],
    );

    assert_eq!(output.status.code(), Some(2), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("cannot be used with"), "{text}");
    assert!(!out.exists());
}

#[test]
fn skip_policy_sees_the_templated_output() {
    let fx = Fx::new();
    let game = fx.game("lib", "Game A", false);
    let lib = game.parent().unwrap();
    let existing = lib.join(format!("{FULL_NAME}.nsp"));
    fs::write(&existing, b"already merged").unwrap();

    let output = fx.merge_with(
        &[],
        &[&game],
        &["--output-template", FULL_TEMPLATE, "--on-conflict", "skip"],
    );

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(fs::read(&existing).unwrap(), b"already merged");
    assert_eq!(
        listing(lib),
        ["Game A".to_string(), format!("{FULL_NAME}.nsp")]
    );
}

#[test]
fn split_names_each_title_from_the_template() {
    let fx = Fx::new();
    let out = fx.root().join("split-out");

    let output = fx.split(&out, &["--output-template", "{titleId} [v{version}].{ext}"]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        listing(&out),
        [
            format!("{APP} [v0].nsp"),
            format!("{PATCH_ID:016X} [v{V1}].nsp"),
            format!("{DLC} [v0].nsp"),
        ]
    );
}

#[test]
fn split_template_with_a_slash_writes_into_a_subfolder() {
    let fx = Fx::new();
    let out = fx.root().join("split-out");

    let output = fx.split(
        &out,
        &["--output-template", "{baseTitleId}/{titleId}.{ext}"],
    );

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(listing(&out), [BASE_ID]);
    assert_eq!(
        listing(&out.join(BASE_ID)),
        [
            format!("{APP}.nsp"),
            format!("{PATCH_ID:016X}.nsp"),
            format!("{DLC}.nsp"),
        ]
    );
}

#[test]
fn split_lowercases_a_template_token() {
    let fx = Fx::new();
    let out = fx.root().join("split-out");

    let output = fx.split(
        &out,
        &["--output-template", "{titleId:lower} [v{version}].{ext}"],
    );

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        listing(&out),
        [
            format!("{} [v0].nsp", APP.to_lowercase()),
            format!("{PATCH_ID:016x} [v{V1}].nsp"),
            format!("{} [v0].nsp", DLC.to_lowercase()),
        ]
    );
}

#[test]
fn folder_output_command_plans_the_templated_folder_without_output_dir() {
    let fx = Fx::new();
    let iso = fx.root().join("game.iso");
    fs::write(&iso, b"placeholder").unwrap();

    let output = fx
        .cmd()
        .args(["--dry-run", "xbox", "extract"])
        .arg(&iso)
        .args(["--output-template", "{basename} files"])
        .output()
        .unwrap();

    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    let planned = Path::new(".").join("game files");
    assert!(
        text.contains(&format!("-> {}", planned.display())),
        "{text}"
    );
    assert!(!fx.root().join("game files").exists());
}

#[test]
fn folder_output_command_places_the_template_under_output_dir() {
    let fx = Fx::new();
    let iso = fx.root().join("game.iso");
    fs::write(&iso, b"placeholder").unwrap();
    let out = fx.root().join("out");

    let output = fx
        .cmd()
        .args(["--dry-run", "xbox", "extract"])
        .arg(&iso)
        .args(["--output-template", "{basename} files", "--output-dir"])
        .arg(&out)
        .output()
        .unwrap();

    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    assert!(
        text.contains(&format!("-> {}", out.join("game files").display())),
        "{text}"
    );
    assert!(!out.exists());
}

#[test]
fn folder_output_command_lowercases_a_template_token() {
    let fx = Fx::new();
    let iso = fx.root().join("Big Game.iso");
    fs::write(&iso, b"placeholder").unwrap();
    let out = fx.root().join("out");

    let output = fx
        .cmd()
        .args(["--dry-run", "xbox", "extract"])
        .arg(&iso)
        .args([
            "--output-template",
            "{basename:lower} Files",
            "--output-dir",
        ])
        .arg(&out)
        .output()
        .unwrap();

    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    assert!(
        text.contains(&format!("-> {}", out.join("big game Files").display())),
        "{text}"
    );
}

#[test]
fn output_dir_without_a_template_is_rejected_for_folder_output_commands() {
    let fx = Fx::new();
    let iso = fx.root().join("game.iso");
    fs::write(&iso, b"placeholder").unwrap();
    let out = fx.root().join("out");

    let output = fx
        .cmd()
        .args(["--dry-run", "xbox", "extract"])
        .arg(&iso)
        .arg("--output-dir")
        .arg(&out)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2), "{}", combined(&output));
    assert!(!out.exists());
}

#[test]
fn files_mode_merge_writes_the_templated_name_beside_the_first_input() {
    let fx = Fx::new();
    let base = fx.env.input("Game A.nsp", base_title(&base_romfs()));
    let update = fx.env.input("update.nsp", update_title(V1));
    let dlc1 = fx.env.input("dlc1.nsp", dlc_title());
    let dlc2 = fx.env.input("dlc2.nsp", second_dlc());

    let output = fx.merge_with(
        &[],
        &[&base, &update, &dlc1, &dlc2],
        &["--format", "nsp", "--output-template", FULL_TEMPLATE],
    );

    assert!(output.status.success(), "{}", combined(&output));
    let merged = format!("{FULL_NAME}.nsp");
    let names = listing(fx.root());
    assert!(names.contains(&merged), "{names:?}");
    assert!(
        !names.contains(&"Game A (Merged).nsp".to_string()),
        "{names:?}"
    );
}

#[test]
fn zipped_update_is_counted_in_the_templated_name() {
    use std::io::Write;

    let fx = Fx::new();
    let base = fx.env.input("Game A.nsp", base_title(&base_romfs()));
    let dlc1 = fx.env.input("dlc1.nsp", dlc_title());
    let dlc2 = fx.env.input("dlc2.nsp", second_dlc());
    let zipped = fx.root().join("update.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&zipped).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("update.nsp", opts).unwrap();
    zip.write_all(&pfs0(&update_title(V1))).unwrap();
    zip.finish().unwrap();

    let output = fx.merge_with(
        &[],
        &[&base, &zipped, &dlc1, &dlc2],
        &["--output-template", FULL_TEMPLATE],
    );

    assert!(output.status.success(), "{}", combined(&output));
    let names = listing(fx.root());
    assert!(names.contains(&format!("{FULL_NAME}.nsp")), "{names:?}");
}
