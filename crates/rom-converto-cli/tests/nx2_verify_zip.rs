//! `nx2 verify -R` over a folder holding a zipped `.nx`. The archive needs
//! no keys, so the run must pass with no `prod.keys` anywhere. HOME points at
//! an empty directory so the developer's own key files are never read.

mod common;

use std::fs::{self, File};
use std::io::Write;

use common::nx::*;

#[test]
fn zipped_nx_verifies_without_prod_keys() {
    let env = Env::new();
    let base = env.input("base.nsp", base_title(&base_romfs()));
    let nx = env.dir.path().join("Game.nx");
    assert_ok(&run(&[
        &"nx",
        &"pack",
        &base,
        &"--format",
        &"nx",
        &"-o",
        &nx,
        &"--keys",
        &env.keys,
    ]));

    let library = env.dir.path().join("library");
    fs::create_dir(&library).unwrap();
    let mut zip = zip::ZipWriter::new(File::create(library.join("Game.zip")).unwrap());
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("Game.nx", opts).unwrap();
    zip.write_all(&fs::read(&nx).unwrap()).unwrap();
    zip.finish().unwrap();

    let home = env.dir.path().join("home");
    fs::create_dir(&home).unwrap();
    let output = bin()
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env_remove("XDG_CONFIG_HOME")
        .current_dir(&home)
        .args(["nx2", "verify", "-R"])
        .arg(&library)
        .output()
        .unwrap();
    assert_ok(&output);
}
