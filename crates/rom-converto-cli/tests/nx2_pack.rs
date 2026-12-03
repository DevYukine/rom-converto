//! `rom-converto nx2 pack|unpack|verify` against synthetic Switch 2 RAW
//! dumps. No keys or real ROMs are involved.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::nx::*;

/// A Switch 2 RAW dump in `<tempdir>/raw` and an empty `<tempdir>/out`.
fn fixture(edition: bool) -> (Env, PathBuf) {
    let env = Env::new();
    let raw = env.dir.path().join("raw");
    write_dump(&raw, Platform::Switch2, edition);
    fs::create_dir_all(&env.out).expect("create out");
    (env, raw)
}

fn pack(input: &Path, format: &str, output: &Path, flags: &[&str]) -> Output {
    let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![
        &"nx2",
        &"pack",
        &input,
        &"--format",
        &format,
        &"-o",
        &output,
    ];
    args.extend(flags.iter().map(|f| f as &dyn AsRef<std::ffi::OsStr>));
    run(&args)
}

fn unpack(input: &Path, output_dir: &Path, flags: &[&str]) -> Output {
    let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> =
        vec![&"nx2", &"unpack", &input, &"--output-dir", &output_dir];
    args.extend(flags.iter().map(|f| f as &dyn AsRef<std::ffi::OsStr>));
    run(&args)
}

fn verify(file: &Path) -> Output {
    run(&[&"nx2", &"verify", &file])
}

#[test]
fn raw_dump_survives_pack_and_unpack_in_both_formats() {
    let (env, raw) = fixture(false);
    let want = tree_files(&raw);
    assert!(want.contains_key("base/exefs/main.npdm"));
    assert!(want.contains_key("updates/65536/romfs/unique.bin"));
    assert!(want.contains_key("dlc/0400aaaa00011001/0/romfs/item.bin"));

    for format in ["nup", "nx"] {
        let archive = env.out.join(format!("game.{format}"));
        let unpacked = env.dir.path().join(format!("unpacked-{format}"));

        assert_ok(&pack(&raw, format, &archive, &[]));
        assert_ok(&unpack(&archive, &unpacked, &[]));

        assert_same_files(&tree_files(&unpacked), &want, format);
    }
}

#[test]
fn nup_and_nx_convert_into_each_other_keeping_every_file() {
    let (env, raw) = fixture(false);
    let want = tree_files(&raw);
    let nup = env.out.join("game.nup");
    let nx = env.out.join("game.nx");
    assert_ok(&pack(&raw, "nup", &nup, &[]));
    assert_ok(&pack(&raw, "nx", &nx, &[]));

    let nup_to_nx = env.out.join("from-nup.nx");
    let nx_to_nup = env.out.join("from-nx.nup");
    assert_ok(&pack(&nup, "nx", &nup_to_nx, &[]));
    assert_ok(&pack(&nx, "nup", &nx_to_nup, &[]));

    for (label, archive) in [("nup to nx", &nup_to_nx), ("nx to nup", &nx_to_nup)] {
        let unpacked = env.dir.path().join(label.replace(' ', "-"));
        assert_ok(&unpack(archive, &unpacked, &[]));
        assert_same_files(&tree_files(&unpacked), &want, label);
    }
}

#[test]
fn converting_an_archive_to_its_own_format_is_refused() {
    let (env, raw) = fixture(false);
    let nup = env.out.join("game.nup");
    let nx = env.out.join("game.nx");
    assert_ok(&pack(&raw, "nup", &nup, &[]));
    assert_ok(&pack(&raw, "nx", &nx, &[]));
    let before = names(&env.out);

    assert_failed(&pack(&nup, "nup", &env.out.join("again.nup"), &[]));
    assert_failed(&pack(&nx, "nx", &env.out.join("again.nx"), &[]));

    assert_eq!(names(&env.out), before);
}

#[test]
fn switch_2_edition_packs_to_nx_and_is_refused_by_nup() {
    let (env, raw) = fixture(true);
    let want = tree_files(&raw);
    assert!(want.contains_key("base/program1/exefs/main.npdm"));

    assert_failed(&pack(&raw, "nup", &env.out.join("edition.nup"), &[]));
    assert!(untouched(&env.out), "{:?}", names(&env.out));

    let nx = env.out.join("edition.nx");
    let unpacked = env.dir.path().join("unpacked");
    assert_ok(&pack(&raw, "nx", &nx, &[]));
    assert_ok(&unpack(&nx, &unpacked, &[]));
    assert_same_files(&tree_files(&unpacked), &want, "edition");
}

#[test]
fn switch_1_family_refuses_a_switch_2_dump() {
    let (env, raw) = fixture(false);
    let keys = env.keys.clone();

    for format in ["nup", "nx"] {
        let output = run(&[
            &"nx",
            &"pack",
            &raw,
            &"--format",
            &format,
            &"-o",
            &env.out.join(format!("game.{format}")),
            &"--keys",
            &keys,
        ]);
        assert_failed(&output);
    }
    assert!(untouched(&env.out), "{:?}", names(&env.out));

    // The same folder is fine for the Switch 2 family.
    assert_ok(&pack(&raw, "nx", &env.out.join("game.nx"), &[]));
}

#[test]
fn verify_passes_good_archives_and_fails_on_a_flipped_data_byte() {
    let (env, raw) = fixture(false);
    for format in ["nup", "nx"] {
        let archive = env.out.join(format!("game.{format}"));
        assert_ok(&pack(&raw, format, &archive, &[]));

        assert_ok(&verify(&archive));

        flip_byte(&archive, data_start(&archive, format));
        assert_failed(&verify(&archive));
    }
}

#[test]
fn info_reports_the_switch_2_platform() {
    let (env, raw) = fixture(false);
    for format in ["nup", "nx"] {
        let archive = env.out.join(format!("game.{format}"));
        assert_ok(&pack(&raw, format, &archive, &[]));

        let output = run(&[&"info", &archive]);

        assert_ok(&output);
        assert!(
            combined(&output).contains("Switch 2"),
            "{format}: {}",
            combined(&output)
        );
    }
}

#[test]
fn dry_run_writes_nothing() {
    let (env, raw) = fixture(false);
    let archive = env.out.join("game.nx");

    assert_ok(&pack(&raw, "nx", &archive, &["--dry-run"]));
    assert!(untouched(&env.out), "{:?}", names(&env.out));

    assert_ok(&pack(&raw, "nx", &archive, &[]));
    let unpacked = env.dir.path().join("unpacked");
    assert_ok(&unpack(&archive, &unpacked, &["--dry-run"]));
    assert!(untouched(&unpacked));
}
