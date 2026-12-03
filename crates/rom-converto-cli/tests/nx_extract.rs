//! `rom-converto nx extract` against synthetic NSPs. Every NCA is stored
//! plaintext (zeroed header padding at 0x340), so no real keys are needed.

mod common;

use std::fs;
use std::path::PathBuf;

use common::nx::*;

#[test]
fn base_game_extracts_exefs_and_romfs_under_its_title_id() {
    let env = Env::new();
    let base = env.input("base.nsp", base_title(&base_romfs()));

    let output = env.extract(&[&base], &[]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        tree(&env.out),
        expected(&[(APP, "exefs", base_exefs()), (APP, "romfs", base_romfs())])
    );
}

#[test]
fn part_flags_select_romfs_exefs_or_both() {
    let cases: [(&[&str], &[&str]); 3] = [
        (&["--romfs"], &["romfs"]),
        (&["--exefs"], &["exefs"]),
        (&["--romfs", "--exefs"], &["exefs", "romfs"]),
    ];
    for (flags, parts) in cases {
        let env = Env::new();
        let base = env.input("base.nsp", base_title(&base_romfs()));

        let output = env.extract(&[&base], flags);

        assert!(output.status.success(), "{flags:?}: {}", combined(&output));
        let want: Vec<_> = parts
            .iter()
            .map(|&part| {
                let files = if part == "exefs" {
                    base_exefs()
                } else {
                    base_romfs()
                };
                (APP, part, files)
            })
            .collect();
        assert_eq!(tree(&env.out), expected(&want), "{flags:?}");
        assert_eq!(names(&env.out.join(APP)), set(parts), "{flags:?}");
    }
}

#[test]
fn update_in_separate_file_patches_romfs_and_supplies_exefs() {
    let env = Env::new();
    let base = env.input("base.nsp", base_title(&base_romfs()));
    let update = env.input("update.nsp", update_title(V1));

    let output = env.extract(&[&base, &update], &[]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        tree(&env.out),
        expected(&[
            (APP, "exefs", update_exefs(V1)),
            (APP, "romfs", patched_romfs(V1)),
        ])
    );
}

#[test]
fn merged_container_extracts_patched_game_and_dlc_romfs() {
    let env = Env::new();
    let mut members = base_title(&base_romfs());
    members.extend(update_title(V1));
    members.extend(dlc_title());
    let merged = env.input("merged.nsp", members);

    let output = env.extract(&[&merged], &[]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        tree(&env.out),
        expected(&[
            (APP, "exefs", update_exefs(V1)),
            (APP, "romfs", patched_romfs(V1)),
            (DLC, "romfs", dlc_romfs()),
        ])
    );
    assert_eq!(names(&env.out.join(DLC)), set(&["romfs"]));
}

#[test]
fn highest_update_version_wins() {
    for order in [[V1, V2], [V2, V1]] {
        let env = Env::new();
        let base = env.input("base.nsp", base_title(&base_romfs()));
        // Names follow argument order, so sorting inputs by path cannot
        // undo the order under test.
        let updates: Vec<PathBuf> = order
            .iter()
            .enumerate()
            .map(|(i, &v)| env.input(&format!("update-{i}.nsp"), update_title(v)))
            .collect();

        let output = env.extract(&[&base, &updates[0], &updates[1]], &[]);

        assert!(output.status.success(), "{order:?}: {}", combined(&output));
        assert_eq!(
            tree(&env.out),
            expected(&[
                (APP, "exefs", update_exefs(V2)),
                (APP, "romfs", patched_romfs(V2)),
            ]),
            "{order:?}"
        );
    }
}

#[test]
fn lone_update_extracts_exefs_and_warns_about_romfs() {
    let env = Env::new();
    let update = env.input("update.nsp", update_title(V1));

    let output = env.extract(&[&update], &[]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        tree(&env.out),
        expected(&[(APP, "exefs", update_exefs(V1))])
    );
    assert_eq!(names(&env.out), set(&[APP]));
    assert_eq!(names(&env.out.join(APP)), set(&["exefs"]));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&format!("{PATCH_ID:016X}")), "{stderr}");
    assert!(stderr.contains("needs the base game"), "{stderr}");
}

#[test]
fn dry_run_writes_nothing() {
    let env = Env::new();
    let base = env.input("base.nsp", base_title(&base_romfs()));
    let update = env.input("update.nsp", update_title(V1));

    let output = env.extract(&[&base, &update], &["--dry-run"]);

    assert!(output.status.success(), "{}", combined(&output));
    assert!(tree(&env.out).is_empty(), "{:?}", tree(&env.out).keys());
}

#[test]
fn existing_target_is_kept_unless_forced() {
    let env = Env::new();
    let base = env.input("base.nsp", base_title(&base_romfs()));
    let update = env.input("update.nsp", update_title(V1));
    let first = env.extract(&[&base], &[]);
    assert!(first.status.success(), "{}", combined(&first));
    fs::write(env.out.join(APP).join("romfs").join("stale.txt"), b"stale").unwrap();
    let before = tree(&env.out);

    let refused = env.extract(&[&base, &update], &[]);

    assert!(!refused.status.success(), "{}", combined(&refused));
    assert_eq!(tree(&env.out), before);

    let skipped = env.extract(&[&base, &update], &["--on-conflict", "skip"]);

    assert!(skipped.status.success(), "{}", combined(&skipped));
    assert_eq!(tree(&env.out), before);

    let forced = env.extract(&[&base, &update], &["-f"]);

    assert!(forced.status.success(), "{}", combined(&forced));
    assert_eq!(
        tree(&env.out),
        expected(&[
            (APP, "exefs", update_exefs(V1)),
            (APP, "romfs", patched_romfs(V1)),
        ])
    );
}

#[test]
fn romfs_entry_named_dot_dot_fails_without_escaping_output() {
    let mut env = Env::new();
    let mut romfs_files = base_romfs();
    // Deep enough that a write through the target or a scratch dir next
    // to it would land outside the output dir but inside the tempdir.
    romfs_files.push(("../../../../../escape.txt".into(), b"escaped".to_vec()));
    let evil = env.input("evil.nsp", base_title(&romfs_files));

    // The rest of the input is valid: its ExeFS alone extracts.
    env.out = env.dir.path().join("exefs-only");
    let control = env.extract(&[&evil], &["--exefs"]);
    assert!(control.status.success(), "{}", combined(&control));

    env.out = env.dir.path().join("a/b/c/out");
    fs::create_dir_all(&env.out).unwrap();
    let output = env.extract(&[&evil], &[]);

    assert!(!output.status.success(), "{}", combined(&output));
    let outside: Vec<String> = tree(env.dir.path())
        .into_keys()
        .filter(|p| !p.starts_with("a/b/c/out/") && !p.starts_with("exefs-only/"))
        .collect();
    assert_eq!(outside, ["evil.nsp", "prod.keys"]);
}
