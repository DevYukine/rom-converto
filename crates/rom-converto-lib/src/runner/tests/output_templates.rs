use crate::info::{CtrInfo, InfoResult};
use crate::nintendo::nx::info::{CnmtTitleKind, NxFullInfo, NxInfo, RelatedTitleSummary};
use crate::runner::cli_echo::manifest;
use crate::runner::models::{RunData, RunResponse};
use crate::runner::ops::{batch_exts, find_op, operation_names};
use crate::runner::run_json;
use crate::util::frontends;
use crate::util::{CancelToken, TemplateTokens, apply_template};
use serde_json::json;
use std::path::{Path, PathBuf};

/// Output-writing ops that take no `--output-template`, by design.
const EXEMPT_OPS: &[&str] = &[
    // Joins several cue sheets into one file, there is no per-input name.
    "cue.merge",
    // Writes one DAT, named by the DAT header.
    "dat.fixdat",
    // Renames in place to the DAT's names.
    "dat.rename",
    // Writes playlists named after the folder or set.
    "playlist.write",
    // Has its own template engine and layout options.
    "organize",
];

/// Ops that write nothing. `OpSpec::writes_output` is private to `ops.rs`, so
/// the guard is keyed on this list instead of the cli_echo output kind: any op
/// not listed here must take the flag or be exempt, so a new or mislabeled op
/// cannot slip through.
const READ_ONLY_OPS: &[&str] = &[
    "cso.verify",
    "chd.verify",
    "dol.verify",
    "rvl.verify",
    "ctr.verify",
    "nx.verify",
    "wup.verify",
    "nx2.verify",
    "xenon.verify",
    "x1z.verify",
    "ps3.verify",
    "ps4.verify",
    "ps5.verify",
    "dat.verify",
    "dat.scan",
    "dat.identify",
    "hash",
    "info",
];

/// Ops whose output is a folder: the template names it, `{ext}` is empty.
const FOLDER_OUTPUT_OPS: &[&str] = &[
    "ctr.unbundle",
    "nx.extract",
    "nx.unpack",
    "nx2.unpack",
    "wup.decrypt",
    "psx.to_pbp",
    "xenon.convert",
    "psp.extract",
    "vita.extract",
    "xbox.extract",
    "xenon.extract",
    "x1z.extract",
    "ps3.extract",
    "ps4.extract",
    "ps5.extract",
];

/// Ops whose input is a title folder, not a file.
const FOLDER_INPUT_OPS: &[&str] = &[
    "wup.decrypt",
    "ctr.cdn_to_cia",
    "ctr.generate_cdn_ticket",
    "wup.cdn_to_wua",
    "rvl.cdn_to_wad",
    "nx.pack",
    "nx2.pack",
    "nx.decrypt_firmware",
    "x1z.compress",
    "ps3.compress",
    "ps5.compress",
];

/// Input extension for writing ops that have no `batch_exts`.
fn sample_ext(name: &str) -> &'static str {
    match name {
        "ctr.unbundle" => "3dsx",
        "nx.extract" => "nsp",
        "psp.extract" | "psp.to_iso" => "cso",
        "ps4.to_zar" => "pkg",
        "psx.to_pbp" => "cue",
        "vita.extract" => "vpk",
        _ => "iso",
    }
}

/// Ops tested at the CLI level: their dry run needs a real container.
const NEEDS_REAL_CONTAINER: &[&str] = &["nx.merge", "nx.split", "nx.rebuild"];

fn nx_info(related: Vec<RelatedTitleSummary>) -> InfoResult {
    InfoResult::Nx(NxInfo {
        full: Some(NxFullInfo {
            application_title_id: 0x0100_AAAA_0000_0000,
            title_version: 0,
            title_kind: CnmtTitleKind::Application,
            related_titles: related,
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn related(title_id: u64, kind: CnmtTitleKind, version: u32) -> RelatedTitleSummary {
    RelatedTitleSummary {
        title_id,
        title_id_hex: format!("{title_id:016X}"),
        kind,
        version,
        control: None,
    }
}

fn resolve(template: &str, info: Option<&InfoResult>, input: &str, ext: &str) -> String {
    render(template, &TemplateTokens::new(info, Path::new(input), ext))
}

fn render(template: &str, tokens: &TemplateTokens) -> String {
    apply_template(template, tokens)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn mixed_case_tokens() -> TemplateTokens {
    let mut tokens = TemplateTokens::new(None, Path::new("ÉTOILE Game.NSP"), "NSZ");
    tokens.title = Some("Super ÉTOILE".to_string());
    tokens.title_id = Some("0100AAAA00010000".to_string());
    tokens.region = Some("PAL Europe".to_string());
    tokens.console = Some("Game Boy Advance".to_string());
    tokens.frontend_console = Some("NES".to_string());
    tokens.serial = Some("AGB-AXVE".to_string());
    tokens.version = Some("Rev A".to_string());
    tokens.display_version = Some("1.0.2 Beta".to_string());
    tokens.latest_version = Some("Rev B".to_string());
    tokens.content_counts = Some("1G+1U+2D".to_string());
    tokens.content_type = Some("Update".to_string());
    tokens.base_title_id = Some("0100AAAA00000000".to_string());
    tokens.disc = Some("Disc 2".to_string());
    tokens.content_id = Some("UP0001-ABCD00000_00-0000000000000000".to_string());
    tokens.language = Some("EN-Us".to_string());
    tokens.game_type = Some("Retail".to_string());
    tokens.dat = Some("Nintendo - Wii".to_string());
    tokens.game = Some("Mario Kart Wii".to_string());
    tokens.input_dir = Some("Wii/Mario Folder".to_string());
    tokens
}

#[test]
fn latest_version_and_content_counts_name_a_super_container() {
    let info = nx_info(vec![
        related(0x0100_AAAA_0000_0800, CnmtTitleKind::Patch, 65536),
        related(0x0100_AAAA_0000_1001, CnmtTitleKind::AddOnContent, 0),
        related(0x0100_AAAA_0000_1002, CnmtTitleKind::AddOnContent, 0),
    ]);
    assert_eq!(
        resolve(
            "[v{latestVersion}] ({contentCounts}).{ext}",
            Some(&info),
            "game.nsp",
            "nsp"
        ),
        "[v65536] (1G+1U+2D).nsp"
    );
}

#[test]
fn two_versions_of_one_update_count_once_and_the_newest_wins() {
    let info = nx_info(vec![
        related(0x0100_AAAA_0000_0800, CnmtTitleKind::Patch, 65536),
        related(0x0100_AAAA_0000_0800, CnmtTitleKind::Patch, 131072),
    ]);
    assert_eq!(
        resolve(
            "[v{latestVersion}] ({contentCounts}).{ext}",
            Some(&info),
            "game.nsp",
            "nsp"
        ),
        "[v131072] (1G+1U).nsp"
    );
}

#[test]
fn a_lone_base_resolves_its_own_version_and_one_game() {
    let info = nx_info(Vec::new());
    assert_eq!(
        resolve(
            "[v{latestVersion}] ({contentCounts}).{ext}",
            Some(&info),
            "game.nsp",
            "nsp"
        ),
        "[v0] (1G).nsp"
    );
}

#[test]
fn non_switch_inputs_fall_back_to_version_and_no_counts() {
    let ctr = InfoResult::Ctr(CtrInfo::default());
    for info in [None, Some(&ctr)] {
        assert_eq!(
            resolve("a{latestVersion}b.{ext}", info, "game.3ds", "cia"),
            resolve("a{version}b.{ext}", info, "game.3ds", "cia"),
        );
        assert_eq!(
            resolve("a{contentCounts}b.{ext}", info, "game.3ds", "cia"),
            "ab.cia"
        );
    }
}

#[test]
fn lower_modifier_lowercases_every_token() {
    let tokens = mixed_case_tokens();
    let names = [
        "title",
        "titleId",
        "region",
        "console",
        "serial",
        "ext",
        "basename",
        "version",
        "displayVersion",
        "latestVersion",
        "contentCounts",
        "contentType",
        "baseTitleId",
        "disc",
        "contentId",
        "language",
        "type",
        "dat",
        "game",
        "input_dir",
    ];
    for name in names
        .into_iter()
        .chain(frontends::FRONTENDS.iter().copied())
    {
        assert_eq!(
            render(&format!("x{{{name}:lower}}x"), &tokens),
            render(&format!("x{{{name}}}x"), &tokens).to_lowercase(),
            "{name}"
        );
    }
}

#[test]
fn lower_modifier_renders_basename_and_input_dir_verbatim() {
    let tokens = mixed_case_tokens();
    assert_eq!(
        apply_template("{basename:lower}.{ext:lower}", &tokens).unwrap(),
        PathBuf::from("étoile game.nsz")
    );
    assert_eq!(
        apply_template("{input_dir:lower}/{title:lower}", &tokens).unwrap(),
        PathBuf::from("wii/mario folder/super étoile")
    );
}

#[test]
fn unknown_modifier_stays_literal_text() {
    let tokens = mixed_case_tokens();
    assert_eq!(
        render("{bogus:lower}-{title:upper}-{title:lower}.{ext}", &tokens),
        "{bogus_lower}-{title_upper}-super étoile.NSZ"
    );
}

/// Canonical op names that write output, minus the exempt set.
fn writing_ops() -> Vec<&'static str> {
    operation_names()
        .iter()
        .copied()
        .filter(|name| find_op(name).is_some_and(|op| op.name == *name))
        .filter(|name| !READ_ONLY_OPS.contains(name))
        .filter(|name| !EXEMPT_OPS.contains(name))
        .collect()
}

#[test]
fn every_output_writing_op_lists_the_output_template_flag() {
    let manifest = manifest();
    let missing: Vec<&str> = writing_ops()
        .into_iter()
        .filter(|name| {
            !manifest
                .op_flags
                .get(*name)
                .is_some_and(|flags| flags.iter().any(|f| f == "output_template"))
        })
        .collect();
    assert!(
        missing.is_empty(),
        "output-writing ops without output_template in cli_echo op_flags (add the flag or exempt the op): {missing:?}"
    );
}

fn plan_output(res: &RunResponse) -> Option<&Path> {
    match &res.data {
        Some(RunData::Plan(line)) => Some(line.output.as_path()),
        _ => None,
    }
}

async fn dry_run(
    operation: &str,
    input: &Path,
    output: Option<&Path>,
    options: serde_json::Value,
) -> RunResponse {
    let req = json!({
        "operation": operation,
        "input": input,
        "output": output,
        "dry_run": true,
        "options": options,
    });
    run_json(&req.to_string(), CancelToken::new()).await
}

#[tokio::test]
async fn every_output_writing_op_plans_the_templated_name() {
    let root = tempfile::tempdir().unwrap();
    let mut failures = Vec::new();
    let mut skipped = Vec::new();
    let mut compared = 0;
    for name in writing_ops() {
        if NEEDS_REAL_CONTAINER.contains(&name) {
            continue;
        }
        let dir = root.path().join(name.replace('.', "_"));
        std::fs::create_dir_all(&dir).unwrap();
        let sample = if FOLDER_INPUT_OPS.contains(&name) {
            let folder = dir.join("Game");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("title.bin"), vec![0u8; 4096]).unwrap();
            folder
        } else {
            let ext = batch_exts(name)
                .ok()
                .and_then(|exts| exts.first().copied())
                .unwrap_or_else(|| sample_ext(name));
            let file = dir.join(format!("Game.{ext}"));
            std::fs::write(&file, vec![0u8; 4096]).unwrap();
            file
        };

        // An op whose dry run cannot plan placeholder bytes even without a
        // template (keys, headers) cannot be compared. A folder op that only
        // lacks its required output path is compared: the template supplies it.
        let plain = dry_run(
            name,
            &sample,
            None,
            json!({ "skip_space_check": true, "on_conflict": "overwrite" }),
        )
        .await;
        if plan_output(&plain).is_none() && !plain.message.contains("output path is required") {
            skipped.push(format!("{name}: {}", plain.message));
            continue;
        }

        let res = dry_run(
            name,
            &sample,
            None,
            json!({
                "output_template": "{basename:lower} T.{ext}",
                "skip_space_check": true,
                "on_conflict": "overwrite"
            }),
        )
        .await;
        compared += 1;
        let folder_out = FOLDER_OUTPUT_OPS.contains(&name);
        match plan_output(&res) {
            Some(out)
                if out.parent() == Some(dir.as_path())
                    && out
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.trim_end_matches('.'))
                        .is_some_and(|n| {
                            if folder_out {
                                n == "game T"
                            } else {
                                n.starts_with("game T")
                            }
                        }) => {}
            Some(out) => failures.push(format!("{name}: planned {}", out.display())),
            None => failures.push(format!("{name}: no plan ({})", res.message)),
        }
    }
    assert!(
        compared >= 10,
        "only {compared} ops were comparable, skipped: {skipped:#?}"
    );
    assert!(
        failures.is_empty(),
        "ops that ignore output_template:\n{}\nskipped (placeholder cannot plan):\n{}",
        failures.join("\n"),
        skipped.join("\n")
    );
}

#[tokio::test]
async fn folder_op_names_its_folder_from_the_template() {
    let dir = tempfile::tempdir().unwrap();
    let sample = dir.path().join("game.iso");
    std::fs::write(&sample, vec![0u8; 4096]).unwrap();

    let res = dry_run(
        "xbox.extract",
        &sample,
        None,
        json!({ "output_template": "{basename} out", "skip_space_check": true }),
    )
    .await;
    assert_eq!(
        plan_output(&res),
        Some(dir.path().join("game out").as_path()),
        "{res:?}"
    );
}

#[tokio::test]
async fn folder_op_rejects_a_template_with_an_explicit_output() {
    let dir = tempfile::tempdir().unwrap();
    let sample = dir.path().join("game.iso");
    std::fs::write(&sample, vec![0u8; 4096]).unwrap();
    let explicit = dir.path().join("explicit");

    let res = dry_run(
        "xbox.extract",
        &sample,
        Some(&explicit),
        json!({ "output_template": "{basename} out", "skip_space_check": true }),
    )
    .await;
    assert!(!res.ok, "{res:?}");
    let text = format!(
        "{} {}",
        res.message,
        res.details.clone().unwrap_or_default()
    );
    assert!(text.contains("output_template"), "{text}");
}

#[tokio::test]
async fn recursive_folder_op_plans_one_templated_folder_per_input() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    for sub in ["a/x.iso", "b/y.iso"] {
        let path = dir.path().join(sub);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![0u8; 4096]).unwrap();
    }

    let res = dry_run(
        "xenon.convert",
        dir.path(),
        None,
        json!({
            "recursive": true,
            "output_dir": out.path(),
            "output_template": "{basename} out",
            "skip_space_check": true
        }),
    )
    .await;
    let mut outputs: Vec<_> = res
        .records
        .iter()
        .map(|record| record.output_path.clone())
        .collect();
    outputs.sort();
    let expected: Vec<String> = ["x out", "y out"]
        .iter()
        .map(|name| out.path().join(name).display().to_string())
        .collect();
    assert_eq!(outputs, expected, "{res:?}");
}

#[tokio::test]
async fn folder_op_refuses_a_template_that_resolves_to_the_input_folder() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("Game");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::write(game.join("title.bin"), vec![0u8; 4096]).unwrap();

    // The op plans a distinct folder, so a failure below is the template's.
    let other = dir.path().join("elsewhere");
    let ok = dry_run(
        "wup.decrypt",
        &game,
        Some(&other),
        json!({ "skip_space_check": true, "on_conflict": "overwrite" }),
    )
    .await;
    assert!(ok.ok, "wup.decrypt cannot plan placeholders: {ok:?}");

    let res = dry_run(
        "wup.decrypt",
        &game,
        None,
        json!({
            "output_template": "{basename}",
            "output_dir": dir.path(),
            "skip_space_check": true,
            "on_conflict": "overwrite"
        }),
    )
    .await;
    assert!(!res.ok, "{res:?}");
    assert!(res.message.contains("overlaps the input"), "{res:?}");
}

#[tokio::test]
async fn bundle_run_with_inputs_and_no_input_plans_the_templated_name() {
    // What the GUI bundle sends: input null, the parts under options.inputs.
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("game.wud");
    std::fs::write(&part, vec![0u8; 4096]).unwrap();
    let req = json!({
        "operation": "wup.compress",
        "input": null,
        "output": null,
        "dry_run": true,
        "options": {
            "inputs": [{ "path": part, "format": "disc", "key": null, "key_path": null }],
            "output_template": "{basename} T.{ext}",
            "skip_space_check": true,
            "on_conflict": "overwrite"
        }
    });
    let res = run_json(&req.to_string(), CancelToken::new()).await;
    assert_eq!(
        plan_output(&res),
        Some(dir.path().join("game T.wua").as_path()),
        "{res:?}"
    );
}

fn write_zip(archive: &Path, entries: &[(&str, &[u8])]) {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::fs::File::create(archive).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (member, data) in entries {
        zip.start_file(*member, opts).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

#[tokio::test]
async fn archive_input_is_named_from_its_staged_member() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("bundle.zip");
    write_zip(&archive, &[("Inner Game.iso", &[0u8; 4096])]);

    let res = dry_run(
        "xenon.convert",
        &archive,
        None,
        json!({ "output_template": "{basename} out", "skip_space_check": true }),
    )
    .await;
    assert_eq!(
        plan_output(&res),
        Some(dir.path().join("Inner Game out").as_path()),
        "{res:?}"
    );
}

#[tokio::test]
async fn bundle_template_must_keep_the_bundle_extension() {
    let dir = tempfile::tempdir().unwrap();
    let cci = dir.path().join("game.cci");
    let cia = dir.path().join("update.cia");
    std::fs::write(&cci, b"cci-bytes").unwrap();
    std::fs::write(&cia, b"cia-bytes").unwrap();
    let run = |template: &str| {
        let req = json!({
            "operation": "ctr.bundle",
            "input": cci,
            "dry_run": true,
            "options": {
                "inputs": [cci, cia],
                "output_template": template,
                "skip_space_check": true,
                "on_conflict": "overwrite"
            }
        });
        async move { run_json(&req.to_string(), CancelToken::new()).await }
    };

    let wrong = run("{basename}.zip").await;
    assert!(!wrong.ok, "{wrong:?}");
    assert_eq!(wrong.code, "invalid_argument", "{wrong:?}");
    assert!(wrong.message.contains("zip"), "{wrong:?}");

    let right = run("{basename} T.{ext}").await;
    assert_eq!(
        plan_output(&right),
        Some(dir.path().join("game T.bcci").as_path()),
        "{right:?}"
    );
}
