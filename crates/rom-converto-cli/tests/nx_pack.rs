//! `rom-converto nx pack|unpack|rebuild|verify` against synthetic Switch 1
//! NSPs and an XCI. Every NCA is stored plaintext, so no real keys are
//! needed.

mod common;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::nx::*;

type Files = BTreeMap<String, Vec<u8>>;

/// Base, update and DLC NSPs in the tempdir; `env.out` is where archives go.
struct Game {
    env: Env,
    base: PathBuf,
    update: PathBuf,
    dlc: PathBuf,
}

impl Game {
    fn new() -> Self {
        let env = Env::new();
        let base = env.input("base.nsp", base_title(&base_romfs()));
        let update = env.input("update.nsp", update_title(V1));
        let dlc = env.input("dlc.nsp", dlc_title());
        fs::create_dir_all(&env.out).expect("create out");
        Self {
            env,
            base,
            update,
            dlc,
        }
    }

    fn inputs(&self) -> [&Path; 3] {
        [&self.base, &self.update, &self.dlc]
    }

    fn archive(&self, name: &str) -> PathBuf {
        self.env.out.join(name)
    }

    fn scratch(&self, name: &str) -> PathBuf {
        self.env.dir.path().join(name)
    }

    fn pack(&self, inputs: &[&Path], format: &str, output: &Path) -> Output {
        let mut args: Vec<&dyn AsRef<OsStr>> = vec![&"nx", &"pack"];
        args.extend(inputs.iter().map(|p| p as &dyn AsRef<OsStr>));
        args.extend_from_slice(&[
            &"--format",
            &format,
            &"-o",
            &output,
            &"--keys",
            &self.env.keys,
        ]);
        run(&args)
    }

    fn unpack(&self, archive: &Path, output_dir: &Path) -> Output {
        run(&[&"nx", &"unpack", &archive, &"--output-dir", &output_dir])
    }

    fn decrypt(&self, input: &Path, output: &Path) -> Output {
        run(&[
            &"nx",
            &"decrypt",
            &input,
            &output,
            &"--keys",
            &self.env.keys,
        ])
    }

    fn verify(&self, file: &Path) -> Output {
        run(&[&"nx", &"verify", &file, &"--keys", &self.env.keys])
    }

    fn extracted(&self, label: &str, inputs: &[&Path]) -> Files {
        let out = self.scratch(&format!("extract-{label}"));
        assert_ok(&self.env.extract_to(&out, inputs, &[]));
        tree(&out)
    }

    /// What `nx pack` then `nx unpack` must write: `nx extract`'s output
    /// for the base alone, the patched update and the DLC, moved to the
    /// RAW layout (`base/`, `updates/<version>/`, `dlc/<id>/<version>/`).
    fn expected(&self) -> Expected {
        let base = self.extracted("base", &[&self.base]);
        let update = self.extracted("update", &[&self.base, &self.update]);
        let dlc = self.extracted("dlc", &[&self.dlc]);
        Expected {
            base: under(&base, APP, "base"),
            update: under(&update, APP, &format!("updates/{V1}")),
            dlc: under(&dlc, DLC, &format!("dlc/{}/0", DLC.to_lowercase())),
        }
    }
}

struct Expected {
    base: Files,
    update: Files,
    dlc: Files,
}

impl Expected {
    fn game(&self) -> Files {
        self.base
            .clone()
            .into_iter()
            .chain(self.update.clone())
            .collect()
    }

    fn all(&self) -> Files {
        self.game().into_iter().chain(self.dlc.clone()).collect()
    }
}

/// The files of `files` below `<title>/`, moved below `dest/`.
fn under(files: &Files, title: &str, dest: &str) -> Files {
    files
        .iter()
        .filter_map(|(path, data)| {
            let rest = path.strip_prefix(&format!("{title}/"))?;
            Some((format!("{dest}/{rest}"), data.clone()))
        })
        .collect()
}

#[test]
fn packed_games_unpack_to_the_files_nx_extract_writes() {
    let game = Game::new();
    let want = game.expected();
    assert!(want.base.len() > 2 && !want.update.is_empty() && !want.dlc.is_empty());

    for format in ["nup", "nx"] {
        let archive = game.archive(&format!("game.{format}"));
        let unpacked = game.scratch(&format!("unpacked-{format}"));

        assert_ok(&game.pack(&game.inputs(), format, &archive));
        assert_ok(&game.unpack(&archive, &unpacked));

        assert_same_files(&tree_files(&unpacked), &want.all(), format);
    }
}

#[test]
fn rebuild_writes_what_decrypt_writes_for_each_input() {
    let game = Game::new();
    let archive = game.archive("game.nx");
    let rebuilt = game.scratch("rebuilt");
    assert_ok(&game.pack(&game.inputs(), "nx", &archive));

    assert_ok(&run(&[
        &"nx",
        &"rebuild",
        &archive,
        &"--output-dir",
        &rebuilt,
    ]));

    assert_eq!(
        names(&rebuilt),
        set(&["base.dnsp", "update.dnsp", "dlc.dnsp"])
    );
    for (name, input) in [
        ("base.dnsp", &game.base),
        ("update.dnsp", &game.update),
        ("dlc.dnsp", &game.dlc),
    ] {
        let decrypted = game.scratch(&format!("decrypted-{name}"));
        assert_ok(&game.decrypt(input, &decrypted));
        assert!(
            fs::read(rebuilt.join(name)).unwrap() == fs::read(&decrypted).unwrap(),
            "{name} differs from nx decrypt"
        );
    }
}

#[test]
fn xci_packs_to_the_trees_and_rebuilds_to_the_dxci_decrypt_writes() {
    let game = Game::new();
    let mut members = base_title(&base_romfs());
    members.extend(update_title(V1));
    let xci = game.env.xci("game.xci", members);
    let expected = game.expected();
    let from_extract = under(
        &game.extracted("xci", &[&xci]),
        APP,
        &format!("updates/{V1}"),
    );
    assert_same_files(&from_extract, &expected.update, "extract of the xci");
    let want = expected.game();

    let nup = game.archive("game.nup");
    let nx = game.archive("game.nx");
    let unpacked = game.scratch("unpacked");
    let rebuilt = game.scratch("rebuilt");
    let decrypted = game.scratch("decrypted.dxci");
    assert_ok(&game.pack(&[&xci], "nup", &nup));
    assert_ok(&game.pack(&[&xci], "nx", &nx));
    assert_ok(&game.unpack(&nup, &unpacked));
    assert_ok(&run(&[&"nx", &"rebuild", &nx, &"--output-dir", &rebuilt]));
    assert_ok(&game.decrypt(&xci, &decrypted));

    assert_same_files(&tree_files(&unpacked), &want, "xci to nup");
    assert_eq!(names(&rebuilt), set(&["game.dxci"]));
    assert!(
        fs::read(rebuilt.join("game.dxci")).unwrap() == fs::read(&decrypted).unwrap(),
        "game.dxci differs from nx decrypt"
    );
}

#[test]
fn nup_and_nx_convert_into_each_other_and_a_native_nx_unpacks() {
    let game = Game::new();
    let want = game.expected().all();
    let nup = game.archive("game.nup");
    let nx = game.archive("game.nx");
    assert_ok(&game.pack(&game.inputs(), "nup", &nup));
    assert_ok(&game.pack(&game.inputs(), "nx", &nx));
    let nx_to_nup = game.archive("from-nx.nup");
    let nup_to_nx = game.archive("from-nup.nx");

    assert_ok(&game.pack(&[&nx], "nup", &nx_to_nup));
    assert_ok(&game.pack(&[&nup], "nx", &nup_to_nx));

    for (label, archive) in [
        ("native nx", &nx),
        ("nx to nup", &nx_to_nup),
        ("nup to nx", &nup_to_nx),
    ] {
        let unpacked = game.scratch(&label.replace(' ', "-"));
        assert_ok(&game.unpack(archive, &unpacked));
        assert_same_files(&tree_files(&unpacked), &want, label);
    }
}

#[test]
fn converting_an_archive_to_its_own_format_is_refused() {
    let game = Game::new();
    let nup = game.archive("game.nup");
    let nx = game.archive("game.nx");
    assert_ok(&game.pack(&game.inputs(), "nup", &nup));
    assert_ok(&game.pack(&game.inputs(), "nx", &nx));
    let before = names(&game.env.out);

    assert_failed(&game.pack(&[&nup], "nup", &game.archive("again.nup")));
    assert_failed(&game.pack(&[&nx], "nx", &game.archive("again.nx")));

    assert_eq!(names(&game.env.out), before);
}

#[test]
fn default_output_goes_next_to_the_input() {
    let game = Game::new();
    let want = game.expected();
    let library = game.scratch("library");
    let folder = library.join("game");
    fs::create_dir_all(&folder).unwrap();
    for (name, members) in [
        ("base.nsp", base_title(&base_romfs())),
        ("update.nsp", update_title(V1)),
        ("dlc.nsp", dlc_title()),
    ] {
        fs::write(folder.join(name), pfs0(&members)).unwrap();
    }

    let by_file = run(&[
        &"nx",
        &"pack",
        &game.base,
        &"--format",
        &"nx",
        &"--keys",
        &game.env.keys,
    ]);
    let by_folder = run(&[
        &"nx",
        &"pack",
        &folder,
        &"--format",
        &"nup",
        &"--keys",
        &game.env.keys,
    ]);

    assert_ok(&by_file);
    assert_ok(&by_folder);
    assert!(game.scratch("base.nx").is_file());
    let unpacked = game.scratch("unpacked");
    assert_ok(&game.unpack(&library.join("game.nup"), &unpacked));
    assert_same_files(&tree_files(&unpacked), &want.all(), "folder input");
}

#[test]
fn switch_1_raw_dump_packs_and_unpacks_to_identical_files() {
    let game = Game::new();
    let raw = game.scratch("raw");
    write_dump(&raw, Platform::Switch1, false);
    let want = tree_files(&raw);
    assert!(want.contains_key("base/exefs/main.npdm"));
    assert!(want.contains_key("dlc/0100aaaa00011001/0/romfs/item.bin"));

    for format in ["nup", "nx"] {
        let archive = game.archive(&format!("raw.{format}"));
        let unpacked = game.scratch(&format!("unpacked-{format}"));

        assert_ok(&game.pack(&[&raw], format, &archive));
        assert_ok(&game.unpack(&archive, &unpacked));

        assert_same_files(&tree_files(&unpacked), &want, format);
    }
}

#[test]
fn switch_2_family_refuses_switch_1_content() {
    let game = Game::new();
    let raw = game.scratch("raw");
    write_dump(&raw, Platform::Switch1, false);
    let nup = game.archive("game.nup");
    let nx = game.archive("game.nx");
    assert_ok(&game.pack(&[&raw], "nup", &nup));
    assert_ok(&game.pack(&[&raw], "nx", &nx));
    let refused = game.scratch("refused");
    fs::create_dir_all(&refused).unwrap();

    for (input, format) in [(&raw, "nup"), (&raw, "nx"), (&nup, "nx"), (&nx, "nup")] {
        let output = run(&[
            &"nx2",
            &"pack",
            input,
            &"--format",
            &format,
            &"-o",
            &refused.join(format!("out.{format}")),
        ]);
        assert_failed(&output);
    }

    assert!(untouched(&refused), "{:?}", names(&refused));
}

#[test]
fn verify_passes_good_archives_and_fails_on_a_flipped_data_byte() {
    let game = Game::new();
    for format in ["nup", "nx"] {
        let archive = game.archive(&format!("game.{format}"));
        assert_ok(&game.pack(&game.inputs(), format, &archive));

        assert_ok(&game.verify(&archive));

        flip_byte(&archive, data_start(&archive, format));
        assert_failed(&game.verify(&archive));
    }
}
