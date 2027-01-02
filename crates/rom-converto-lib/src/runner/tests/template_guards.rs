//! The guards that keep a templated output, named from untrusted metadata,
//! from replacing an input or another output of the same run.

use crate::runner::models::{RunData, RunResponse};
use crate::runner::run_json;
use crate::util::{CancelToken, FileStatus};
use serde_json::{Value, json};
use std::path::Path;

async fn run(req: Value) -> RunResponse {
    run_json(&req.to_string(), CancelToken::new()).await
}

fn plan_output(res: &RunResponse) -> Option<&Path> {
    match &res.data {
        Some(RunData::Plan(line)) => Some(line.output.as_path()),
        _ => None,
    }
}

/// The failed rows of a recursive run, as (input, error).
fn failures(res: &RunResponse) -> Vec<(String, String)> {
    res.records
        .iter()
        .filter(|record| record.status == FileStatus::Failed)
        .map(|record| {
            (
                record.input_path.clone(),
                record.error.clone().unwrap_or_default(),
            )
        })
        .collect()
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

// Rule (a): never at or under a folder input.

#[tokio::test]
async fn a_cdn_output_inside_its_title_folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let title = dir.path().join("Game");
    write(&title.join("title.tmd"), b"x");
    let res = run(json!({
        "operation": "wup.cdn_to_wua",
        "input": title,
        "dry_run": true,
        "options": { "output_template": "{basename}/inside.{ext}", "skip_space_check": true }
    }))
    .await;
    assert!(!res.ok, "{res:?}");
    assert!(res.message.contains("inside the input folder"), "{res:?}");
}

#[tokio::test]
async fn a_merge_inside_its_game_folder_is_refused_and_a_dotted_name_stays_whole() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("Game v1.0");
    write(&game.join("base.nsp"), &[0u8; 4096]);
    let merge = |template: &str| {
        run(json!({
            "operation": "nx.merge",
            "input": game,
            "dry_run": true,
            "options": { "output_template": template, "skip_space_check": true }
        }))
    };

    let res = merge("{basename}/merged.{ext}").await;
    assert!(!res.ok, "{res:?}");
    assert!(res.message.contains("inside the input folder"), "{res:?}");

    let res = merge("{basename} M.{ext}").await;
    assert_eq!(
        plan_output(&res),
        Some(dir.path().join("Game v1.0 M.nsp").as_path()),
        "{res:?}"
    );
}

#[tokio::test]
async fn a_recursive_merge_never_writes_into_a_walked_game_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("games");
    write(&root.join("A/a.nsp"), &[0u8; 4096]);
    write(&root.join("B/b.nsp"), &[0u8; 4096]);
    let res = run(json!({
        "operation": "nx.merge",
        "input": root,
        "dry_run": true,
        "options": {
            "recursive": true,
            "output_dir": root,
            "output_template": "B/{basename}.{ext}",
            "skip_space_check": true
        }
    }))
    .await;
    let failed = failures(&res);
    assert_eq!(failed.len(), 2, "{res:?}");
    assert!(
        failed
            .iter()
            .all(|(_, error)| error.contains("inside the input folder")),
        "{res:?}"
    );
}

// Rule (b): a folder output never is, holds, or lies inside an input.

#[tokio::test]
async fn a_templated_folder_holding_a_walked_input_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("sub/a.iso"), b"x");
    write(&dir.path().join("b.iso"), b"x");
    let res = run(json!({
        "operation": "xenon.convert",
        "input": dir.path(),
        "dry_run": true,
        "options": {
            "recursive": true,
            "output_template": "sub",
            "skip_space_check": true
        }
    }))
    .await;
    let failed = failures(&res);
    assert_eq!(failed.len(), 1, "{res:?}");
    assert!(failed[0].0.ends_with("b.iso"), "{res:?}");
    assert!(failed[0].1.contains("overlaps the input"), "{res:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_templated_folder_holding_a_linked_input_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("elsewhere/game.iso");
    write(&target, b"x");
    let link = dir.path().join("box/game.iso");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let res = run(json!({
        "operation": "xbox.extract",
        "input": link,
        "dry_run": true,
        "options": {
            "output_template": "box",
            "output_dir": dir.path(),
            "skip_space_check": true
        }
    }))
    .await;
    assert!(!res.ok, "{res:?}");
    assert!(res.message.contains("overlaps the input"), "{res:?}");
}

#[tokio::test]
async fn a_title_folder_names_its_output_by_its_whole_name() {
    let dir = tempfile::tempdir().unwrap();
    let title = dir.path().join("Game v1.0");
    write(&title.join("title.tmd"), b"x");
    let res = run(json!({
        "operation": "wup.decrypt",
        "input": title,
        "dry_run": true,
        "options": { "output_template": "{basename} T", "skip_space_check": true }
    }))
    .await;
    assert_eq!(
        plan_output(&res),
        Some(dir.path().join("Game v1.0 T").as_path()),
        "{res:?}"
    );
}

// An occupied templated folder path is never written over (N1, S2).

#[tokio::test]
async fn an_occupied_templated_folder_is_refused_under_overwrite_only() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("game.iso");
    write(&iso, b"x");
    write(&dir.path().join("out/keep.bin"), b"keep");
    write(&dir.path().join("other.bin"), b"keep");
    let extract = |template: &str, policy: &str| {
        run(json!({
            "operation": "xbox.extract",
            "input": iso,
            "options": {
                "output_template": template,
                "on_conflict": policy,
                "skip_space_check": true
            }
        }))
    };

    let res = extract("out", "overwrite").await;
    assert!(!res.ok, "{res:?}");
    assert!(res.message.contains("already holds files"), "{res:?}");
    let res = extract("other.bin", "overwrite").await;
    assert!(!res.ok, "{res:?}");
    assert!(
        res.message
            .contains("is a file where output_template names a folder"),
        "{res:?}"
    );
    assert_eq!(
        std::fs::read(dir.path().join("out/keep.bin")).unwrap(),
        b"keep"
    );
    assert_eq!(
        std::fs::read(dir.path().join("other.bin")).unwrap(),
        b"keep"
    );

    let res = extract("out", "skip").await;
    assert!(res.ok, "{res:?}");
    assert_eq!(res.records[0].status, FileStatus::Skipped, "{res:?}");
}

// Rule (c): only an overwrite refuses a walked input or a taken name.

#[tokio::test]
async fn a_walked_input_is_refused_only_when_the_policy_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["A.iso", "B.iso"] {
        write(&dir.path().join(name), &[0u8; 4096]);
    }
    let compress = |policy: &str| {
        run(json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "dry_run": true,
            "options": {
                "recursive": true,
                "output_template": "B.iso",
                "on_conflict": policy,
                "skip_space_check": true
            }
        }))
    };

    let res = compress("overwrite").await;
    let failed = failures(&res);
    assert_eq!(failed.len(), 2, "{res:?}");
    for (input, error) in &failed {
        // The run's own input keeps the message its op gives it.
        let expected = if input.ends_with("A.iso") {
            "resolves to the input"
        } else {
            "is the input file"
        };
        assert!(error.contains(expected), "{input}: {error}");
    }

    let res = compress("skip").await;
    assert!(failures(&res).is_empty(), "{res:?}");
}

#[tokio::test]
async fn a_name_an_earlier_child_took_is_refused_only_when_the_policy_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    for sub in ["a/x.iso", "b/x.iso"] {
        write(&dir.path().join(sub), &[0u8; 4096]);
    }
    let compress = |policy: &str| {
        run(json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "dry_run": true,
            "options": {
                "recursive": true,
                "output_dir": out.path(),
                "output_template": "{basename}.{ext}",
                "on_conflict": policy,
                "skip_space_check": true
            }
        }))
    };

    let res = compress("overwrite").await;
    let failed = failures(&res);
    assert_eq!(failed.len(), 1, "{res:?}");
    assert!(
        failed[0].1.contains("of this run already writes"),
        "{res:?}"
    );

    let res = compress("skip").await;
    assert!(failures(&res).is_empty(), "{res:?}");
    assert_eq!(res.records.len(), 2, "{res:?}");
}

/// A lowercased capital sigma becomes the final sigma at the end of a name,
/// which a case-insensitive volume does not tell from the plain one.
#[tokio::test]
async fn lowercased_names_that_differ_only_in_sigma_are_one_output() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    for sub in ["a/ΣΑΣ.iso", "b/σασ.iso"] {
        write(&dir.path().join(sub), &[0u8; 4096]);
    }
    let res = run(json!({
        "operation": "cso.compress",
        "input": dir.path(),
        "dry_run": true,
        "options": {
            "recursive": true,
            "output_dir": out.path(),
            "output_template": "{basename:lower}.{ext}",
            "on_conflict": "overwrite",
            "skip_space_check": true
        }
    }))
    .await;
    let failed = failures(&res);
    assert_eq!(failed.len(), 1, "{res:?}");
    assert!(
        failed[0].1.contains("of this run already writes"),
        "{res:?}"
    );
}

#[tokio::test]
async fn a_bundle_template_onto_a_later_input_is_refused_under_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = (dir.path().join("a.wud"), dir.path().join("b.wud"));
    write(&first, &[0u8; 4096]);
    write(&second, &[0u8; 4096]);
    let res = run(json!({
        "operation": "wup.compress",
        "input": null,
        "dry_run": true,
        "options": {
            "inputs": [
                { "path": first, "format": "disc", "key": null, "key_path": null },
                { "path": second, "format": "disc", "key": null, "key_path": null }
            ],
            "output_template": "b.wud",
            "on_conflict": "overwrite",
            "skip_space_check": true
        }
    }))
    .await;
    assert!(!res.ok, "{res:?}");
    assert!(res.message.contains("resolves to the input"), "{res:?}");
}
