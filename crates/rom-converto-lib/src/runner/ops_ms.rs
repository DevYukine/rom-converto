//! Xbox, Xbox 360, Xbox One, and Xbox Series X|S handlers.

use super::models::{
    RunData, RunRequest, RunResponse, X1zVerifyData, XenonConvertData, XenonVerifyData,
};
use super::ops::{
    ConvertTarget, convert_op, dir_op, output_or, required_input, required_output_dir, stage_input,
    staged_path,
};
use crate::microsoft::x1z;
use crate::microsoft::xbox::XisoCreateOptions;
use crate::util::fs::file_len;
use crate::util::{CancelToken, OutputVerify, ProgressReporter};
use anyhow::Result;

pub(crate) async fn xbox_convert(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let opts = XisoCreateOptions {
        media_patch: req
            .options
            .media_patch
            .unwrap_or(XisoCreateOptions::default().media_patch),
    };
    let mut response = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| basis.with_extension("xiso"),
            operation: "xbox.convert",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::microsoft::xbox::convert_to_xiso(&input, &output, opts, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await?;
    if let Some(RunData::Plan(line)) = &mut response.data {
        line.media = Some("XISO".to_string());
    }
    Ok(response)
}

pub(crate) async fn xbox_extract(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    dir_op(
        &req,
        &input,
        || required_output_dir(&req),
        "xbox.extract",
        |source| {
            crate::microsoft::xbox::read_info(source)
                .map(|info| info.total_file_bytes)
                .unwrap_or_else(|_| file_len(source))
        },
        cancel,
        |source, output, cancel| async move {
            crate::microsoft::xbox::extract_xiso(&source, &output, progress, cancel)
                .await
                .map(|_| (0, None))
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn xenon_compress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let mut response = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| basis.with_extension("zar"),
            operation: "xenon.compress",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::microsoft::xenon::pack_zar(&input, &output, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await?;
    if let Some(RunData::Plan(line)) = &mut response.data {
        line.media = Some("ZAR".to_string());
    }
    Ok(response)
}

pub(crate) async fn xenon_extract(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    dir_op(
        &req,
        &input,
        || required_output_dir(&req),
        "xenon.extract",
        |source| {
            crate::microsoft::xenon::read_info(source)
                .map(|info| info.logical_size)
                .unwrap_or_else(|_| file_len(source))
        },
        cancel,
        |source, output, cancel| async move {
            crate::microsoft::xenon::extract_zar(&source, &output, progress, cancel)
                .await
                .map(|_| (0, None))
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn xenon_convert(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let title = req.options.title.clone();
    dir_op(
        &req,
        &input,
        || required_output_dir(&req),
        "xenon.convert",
        // On top of the payload: one hash block per 0xCC data blocks, plus
        // the container header.
        |source| {
            let len = file_len(source);
            len + len / 0xCC + 0xB000
        },
        cancel,
        |source, output, cancel| async move {
            let summary = crate::microsoft::xenon::convert_to_god(
                &source,
                &output,
                title.as_deref(),
                progress,
                cancel,
            )
            .await?;
            let data = RunData::XenonConvert(XenonConvertData {
                title_id: summary.title_id,
                media_id: summary.media_id,
                part_count: summary.part_count,
                total_bytes: summary.total_bytes,
            });
            Ok((summary.total_bytes, Some(data)))
        },
    )
    .await
}

pub(crate) async fn xenon_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, "xenon.verify", &cancel).await?;
    let result =
        crate::microsoft::xenon::verify_zar(staged_path(&resolved, &input), progress, cancel)
            .await?;
    Ok(RunResponse::ok(
        "ZAR verification complete.",
        Some(RunData::XenonVerify(XenonVerifyData {
            blocks: result.blocks,
            logical_bytes: result.logical_bytes,
            hash_ok: result.hash_ok,
        })),
    ))
}

pub(crate) async fn x1z_compress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let level = req.options.level.unwrap_or(x1z::DEFAULT_COMPRESSION_LEVEL);
    // Packing refuses all of this too, but a dry run never packs.
    tokio::task::spawn_blocking({
        let (input, cancel) = (input.clone(), cancel.clone());
        move || x1z::total_input_bytes(&input, &cancel)
    })
    .await??;
    let output = output_or(&req, &input, &input, || x1z::derive_output(&input))?;
    x1z::ensure_output_outside(&input, &output)?;

    let mut response = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| x1z::derive_output(basis),
            operation: "x1z.compress",
            verify: OutputVerify::X1z,
        },
        cancel,
        |input, output, cancel| async move {
            x1z::pack(&input, &output, level, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await?;
    match &mut response.data {
        Some(RunData::Plan(line)) => line.media = Some("X1Z".to_string()),
        // A folder has no format, and its name can hold dots.
        Some(RunData::Comparison(data)) => data.comparison.input_format.clear(),
        _ => {}
    }
    Ok(response)
}

pub(crate) async fn x1z_extract(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    dir_op(
        &req,
        &input,
        || required_output_dir(&req),
        "x1z.extract",
        |source| x1z::logical_size(source).unwrap_or_else(|_| file_len(source)),
        cancel,
        |source, output, cancel| async move {
            x1z::extract(&source, &output, progress, cancel)
                .await
                .map(|_| (0, None))
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn x1z_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, "x1z.verify", &cancel).await?;
    let result = x1z::verify(staged_path(&resolved, &input), progress, cancel).await?;
    Ok(RunResponse::ok(
        "X1Z verification complete.",
        Some(RunData::X1zVerify(X1zVerifyData {
            files: result.files,
            blocks: result.blocks,
            logical_bytes: result.logical_bytes,
            content_id: result.content_id,
        })),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::models::RunResponse;
    use super::super::release::release_folder;
    use super::super::run_json;
    use crate::nintendo::nxar::format::CRC32C;
    use crate::util::{CancelToken, FileStatus};
    use serde_json::{Value, json};
    use std::io::Write;
    use std::path::{Path, PathBuf};

    #[tokio::test]
    async fn ms_ops_dry_run_plans() {
        let dir = tempfile::tempdir().unwrap();
        let iso = dir.path().join("game.iso");
        let zar = dir.path().join("packed.zar");
        let x1z = dir.path().join("packed.x1z");
        for path in [&iso, &zar, &x1z] {
            std::fs::write(path, b"x").unwrap();
        }
        let dump = dump_folder(dir.path());
        let out_dir = dir.path().join("out");
        let cases = [
            (
                "xbox.convert",
                &iso,
                None,
                dir.path().join("game.xiso"),
                Some("XISO"),
            ),
            ("xbox.extract", &iso, Some(&out_dir), out_dir.clone(), None),
            (
                "xenon.compress",
                &iso,
                None,
                dir.path().join("game.zar"),
                Some("ZAR"),
            ),
            ("xenon.extract", &zar, Some(&out_dir), out_dir.clone(), None),
            ("xenon.convert", &iso, Some(&out_dir), out_dir.clone(), None),
            (
                "x1z.compress",
                &dump,
                None,
                dir.path().join(format!("{DUMP_NAME}.x1z")),
                Some("X1Z"),
            ),
            ("x1z.extract", &x1z, Some(&out_dir), out_dir.clone(), None),
        ];
        for (operation, input, output, expected, media) in cases {
            let req = json!({
                "operation": operation,
                "input": input,
                "output": output,
                "dry_run": true,
                "options": { "title": "Game" }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{operation}: {res:?}");
            let data = serde_json::to_value(res.data.unwrap()).unwrap();
            assert_eq!(data["operation"], operation);
            assert_eq!(data["decision"], "New", "{operation}");
            assert_eq!(data["output"].as_str(), expected.to_str(), "{operation}");
            assert_eq!(data["media"].as_str(), media, "{operation}");
        }
    }

    const DUMP_NAME: &str = "Contoso.Racer_1.0.0.20_x64__zjr0dfhgjwvde";

    /// A dump folder with the package in `Mount` and one OS junk file.
    fn dump_folder(parent: &Path) -> PathBuf {
        let dump = parent.join(DUMP_NAME);
        let mount = dump.join("Mount");
        std::fs::create_dir_all(&mount).unwrap();
        let manifest = r#"<Package><Identity Name="ContosoRacer" Publisher="CN=Publisher"
            Version="1.0.0.20" ProcessorArchitecture="x64"/></Package>"#;
        std::fs::write(mount.join("AppxManifest.xml"), manifest).unwrap();
        std::fs::write(mount.join("level.bin"), [7u8; 5000]).unwrap();
        std::fs::write(mount.join(".DS_Store"), b"junk").unwrap();
        std::fs::write(dump.join("era.vbi"), [1u8; 100]).unwrap();
        dump
    }

    async fn compress(
        input: &Path,
        output: Option<&Path>,
        dry_run: bool,
        options: Value,
    ) -> RunResponse {
        let req = json!({
            "operation": "x1z.compress",
            "input": input,
            "output": output,
            "dry_run": dry_run,
            "options": options,
        });
        run_json(&req.to_string(), CancelToken::new()).await
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn x1z_compress_keeps_the_whole_folder_name_in_every_output_mode() {
        let dir = tempfile::tempdir().unwrap();
        let dump = dump_folder(dir.path());
        let out = dir.path().join("out");
        for (options, name) in [
            (json!({}), format!("{DUMP_NAME}.x1z")),
            (json!({ "output_dir": out }), format!("out/{DUMP_NAME}.x1z")),
            (
                json!({ "output_template": "{basename} T.{ext}" }),
                format!("{DUMP_NAME} T.x1z"),
            ),
            (
                json!({ "output_template": "{title}/{basename}.{ext}", "output_dir": out }),
                format!("out/ContosoRacer/{DUMP_NAME}.x1z"),
            ),
        ] {
            let mut options = options;
            options["level"] = json!(1);
            let res = compress(&dump, None, false, options).await;
            assert!(res.ok, "{res:?}");
            assert_eq!(
                Path::new(&res.records[0].output_path),
                dir.path().join(&name)
            );
            assert!(dir.path().join(&name).is_file(), "{name}");
            let data = serde_json::to_value(res.data.unwrap()).unwrap();
            assert_eq!(data["comparison"]["input_format"], "");
            assert_eq!(data["comparison"]["output_format"], "X1Z");
        }
    }

    #[tokio::test]
    async fn x1z_compress_refuses_a_bad_input_or_output_before_it_writes() {
        let dir = tempfile::tempdir().unwrap();
        let dump = dump_folder(dir.path());
        let loose = dir.path().join("loose");
        std::fs::create_dir(&loose).unwrap();
        let file = dir.path().join("game.zip");
        std::fs::write(&file, b"x").unwrap();
        let before = names(dir.path());

        for dry_run in [true, false] {
            for input in [&loose, &file] {
                let res = compress(input, None, dry_run, json!({})).await;
                assert!(!res.ok, "{res:?}");
                assert!(res.message.contains("dump folder"), "{res:?}");
            }
            let inside = dump.join("new/game.x1z");
            for (output, options) in [
                (Some(inside.as_path()), json!({})),
                (None, json!({ "output_dir": dump })),
            ] {
                let res = compress(&dump, output, dry_run, options).await;
                assert!(!res.ok, "{res:?}");
                assert!(res.message.contains("inside the input folder"), "{res:?}");
            }
        }
        assert_eq!(names(dir.path()), before);
        assert_eq!(names(&dump), ["Mount", "era.vbi"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn x1z_compress_deletes_the_dump_once_the_output_verified() {
        let dir = tempfile::tempdir().unwrap();
        let dump = dump_folder(dir.path());
        let options = json!({ "level": 1, "delete_source": true, "verify_after": true });

        let res = compress(&dump, None, true, options.clone()).await;
        assert!(res.ok, "{res:?}");
        assert!(dump.exists());

        let res = compress(&dump, None, false, options).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["comparison"]["verify"]["verdict"], "verified");
        assert_eq!(names(dir.path()), [format!("{DUMP_NAME}.x1z")]);
    }

    /// Makes both header copies of an `.x1z` file say that it is an update.
    fn as_update(mut container: Vec<u8>) -> Vec<u8> {
        let end_copy = container.len() - 4096;
        for start in [0, end_copy] {
            let header = &mut container[start..start + 4096];
            header[16] = 2;
            let crc = CRC32C.checksum(&header[..4092]);
            header[4092..].copy_from_slice(&crc.to_le_bytes());
        }
        container
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn overwrite_invalid_rewrites_a_damaged_x1z_and_keeps_an_update() {
        let dir = tempfile::tempdir().unwrap();
        let dump = dump_folder(dir.path());
        let output = dir.path().join("game.x1z");
        let options = json!({ "level": 1, "on_conflict": "overwrite-invalid" });
        let res = compress(&dump, Some(&output), false, options.clone()).await;
        assert!(res.ok, "{res:?}");
        let good = std::fs::read(&output).unwrap();

        std::fs::write(&output, &good[..good.len() - 1]).unwrap();
        let res = compress(&dump, Some(&output), false, options.clone()).await;
        assert_eq!(res.records[0].status, FileStatus::Ok, "{res:?}");
        assert_eq!(std::fs::read(&output).unwrap(), good);

        let update = as_update(good);
        std::fs::write(&output, &update).unwrap();
        let res = compress(&dump, Some(&output), false, options).await;
        assert_eq!(res.records[0].status, FileStatus::Skipped, "{res:?}");
        assert_eq!(std::fs::read(&output).unwrap(), update);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dump_that_changed_since_it_was_packed_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let dump = dump_folder(dir.path());
        let output = dir.path().join("game.x1z");
        let res = compress(&dump, Some(&output), false, json!({ "level": 1 })).await;
        assert!(res.ok, "{res:?}");
        let cancel = CancelToken::new();
        let release = async || {
            let outputs = std::slice::from_ref(&output);
            release_folder(&dump, "x1z.compress", outputs, false, &cancel).await
        };

        let added = dump.join("Mount/save.bin");
        std::fs::write(&added, b"new").unwrap();
        let (removed, _, kept) = release().await;
        assert!(removed.is_empty());
        assert!(kept[0].contains("Mount/save.bin"), "{kept:?}");
        std::fs::remove_file(&added).unwrap();

        let level = std::fs::File::options()
            .write(true)
            .open(dump.join("Mount/level.bin"))
            .unwrap();
        let packed_time = level.metadata().unwrap().modified().unwrap();
        level.set_modified(std::time::UNIX_EPOCH).unwrap();
        let (removed, _, kept) = release().await;
        assert!(removed.is_empty());
        assert!(kept[0].contains("Mount/level.bin"), "{kept:?}");
        level.set_modified(packed_time).unwrap();
        drop(level);

        let cancelled = CancelToken::new();
        cancelled.cancel();
        let outputs = std::slice::from_ref(&output);
        let (removed, _, kept) =
            release_folder(&dump, "x1z.compress", outputs, false, &cancelled).await;
        assert_eq!((removed.len(), kept.len()), (0, 1));

        let packed = std::fs::read(&output).unwrap();
        std::fs::write(&output, &packed[..packed.len() - 1]).unwrap();
        let (removed, failures, _) = release().await;
        assert_eq!((removed.len(), failures.len()), (0, 1));
        assert!(dump.exists());
        std::fs::write(&output, packed).unwrap();

        let (removed, _, kept) = release().await;
        assert_eq!((removed, kept), (vec![dump.clone()], Vec::new()));
        assert!(!dump.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn x1z_verify_reports_what_it_checked_and_refuses_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let dump = dump_folder(dir.path());
        let output = dir.path().join("game.x1z");
        let res = compress(&dump, Some(&output), false, json!({ "level": 1 })).await;
        assert!(res.ok, "{res:?}");
        let good = std::fs::read(&output).unwrap();
        let archive = dir.path().join("game.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file("game.x1z", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&good).unwrap();
        zip.finish().unwrap();

        let verify = async |input: &Path| {
            let req = json!({ "operation": "x1z.verify", "input": input });
            run_json(&req.to_string(), CancelToken::new()).await
        };
        for input in [&output, &archive] {
            let res = verify(input).await;
            assert!(res.ok, "{res:?}");
            let data = serde_json::to_value(res.data.unwrap()).unwrap();
            assert_eq!(data["files"], 3);
            assert_eq!(data["content_id"].as_str().unwrap().len(), 64);
        }

        std::fs::write(&output, as_update(good.clone())).unwrap();
        let res = verify(&output).await;
        assert!(!res.ok && res.message.contains("update"), "{res:?}");
        std::fs::write(&output, &good[..good.len() - 1]).unwrap();
        assert!(!verify(&output).await.ok);
    }
}
