use crate::nintendo::rvl::common_keys::common_key;
use crate::nintendo::rvl::test_fixtures::{
    WiiCdnContent, WiiCdnTitle, WiiTicketMode, write_wii_cdn_title,
};
use crate::nintendo::wup::test_fixtures::{WupTicketMode, write_wup_cdn_title};
use crate::nintendo::wup::title_key_derive::derive_title_key;
use crate::runner::models::{ProgressEvent, RunResponse};
use crate::runner::run_json;
use crate::util::{CancelToken, FileStatus};
use aes::{
    Aes128,
    cipher::{BlockModeDecrypt, KeyIvInit},
};
use block_padding::NoPadding;
use serde_json::json;
use sha1::{Digest, Sha1};
use std::io::Write;
use std::path::Path;

const TID: u64 = 0x0001_0001_5241_4241;
const WII_U_TID: u64 = 0x0005_0000_1010_1000;

/// Zip the flat files of `dir` under `folder` (the archive root when empty),
/// plus loose `(name, bytes)` entries.
fn zip_dir(zip_path: &Path, folder: &str, dir: &Path, extra: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(zip_path).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        let name = if folder.is_empty() {
            name
        } else {
            format!("{folder}/{name}")
        };
        zip.start_file(name, opts).unwrap();
        zip.write_all(&std::fs::read(entry.path()).unwrap())
            .unwrap();
    }
    for (name, bytes) in extra {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

/// A zip holding one title of `mode` under an `Inner Title/` folder.
fn title_zip(
    zip_path: &Path,
    title_id: u64,
    mode: WiiTicketMode,
    extra: &[(&str, &[u8])],
) -> WiiCdnTitle {
    let src = tempfile::tempdir().unwrap();
    let title = write_wii_cdn_title(src.path(), title_id, mode);
    zip_dir(zip_path, "Inner Title", src.path(), extra);
    title
}

async fn run_op(
    operation: &str,
    input: &Path,
    dry_run: bool,
    options: serde_json::Value,
) -> RunResponse {
    let req = json!({
        "operation": operation,
        "input": input,
        "dry_run": dry_run,
        "options": options
    });
    run_json(&req.to_string(), CancelToken::new()).await
}

async fn run_cdn_to_wad(input: &Path, dry_run: bool, options: serde_json::Value) -> RunResponse {
    run_op("rvl.cdn_to_wad", input, dry_run, options).await
}

fn warnings(res: &RunResponse) -> Vec<&str> {
    res.events
        .iter()
        .filter_map(|event| match event {
            ProgressEvent::Warn { message } => Some(message.as_str()),
            _ => None,
        })
        .collect()
}

fn align_up(n: usize, to: usize) -> usize {
    n.next_multiple_of(to)
}

fn be32(bytes: &[u8], at: usize) -> usize {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

fn decrypt(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut buf = data.to_vec();
    cbc::Decryptor::<Aes128>::new_from_slices(key, iv)
        .unwrap()
        .decrypt_padded::<NoPadding>(&mut buf)
        .unwrap();
    buf
}

/// The sections of an installable WAD, read from its header alone.
struct Wad<'a> {
    cert_chain: &'a [u8],
    ticket: &'a [u8],
    tmd: &'a [u8],
    data: &'a [u8],
}

fn parse_wad(bytes: &[u8]) -> Wad<'_> {
    assert_eq!(bytes[..8], [0x00, 0x00, 0x00, 0x20, 0x49, 0x73, 0x00, 0x00]);
    let (cert_size, ticket_size, tmd_size, data_size) = (
        be32(bytes, 0x08),
        be32(bytes, 0x10),
        be32(bytes, 0x14),
        be32(bytes, 0x18),
    );
    assert_eq!(be32(bytes, 0x0C), 0, "reserved");
    assert_eq!(be32(bytes, 0x1C), 0, "footer size");
    assert_eq!(ticket_size, 0x2A4);
    assert!(bytes[0x20..0x40].iter().all(|b| *b == 0), "header padding");

    let cert_at = 0x40;
    let ticket_at = align_up(cert_at + cert_size, 0x40);
    let tmd_at = align_up(ticket_at + ticket_size, 0x40);
    let data_at = align_up(tmd_at + tmd_size, 0x40);
    assert_eq!(
        bytes.len(),
        data_at + data_size,
        "the file ends with the last content slot"
    );
    for (from, to) in [
        (cert_at + cert_size, ticket_at),
        (ticket_at + ticket_size, tmd_at),
        (tmd_at + tmd_size, data_at),
    ] {
        assert!(
            bytes[from..to].iter().all(|b| *b == 0),
            "padding {from:#x}..{to:#x} is zero"
        );
    }
    Wad {
        cert_chain: &bytes[cert_at..cert_at + cert_size],
        ticket: &bytes[ticket_at..ticket_at + ticket_size],
        tmd: &bytes[tmd_at..tmd_at + tmd_size],
        data: &bytes[data_at..data_at + data_size],
    }
}

/// Each content's encrypted file bytes, zero-padded to its 0x40 slot.
fn expected_data(contents: &[WiiCdnContent]) -> Vec<u8> {
    let mut data = Vec::new();
    for content in contents {
        data.extend_from_slice(&content.encrypted);
        data.resize(
            data.len() + align_up(content.size, 0x40) - content.encrypted.len(),
            0,
        );
    }
    data
}

/// The cetk ticket and the CA, CP, XS chain are carried over verbatim.
fn assert_wad_with_the_cetk_ticket(wad: &Path, title: &WiiCdnTitle) {
    let bytes = std::fs::read(wad).unwrap_or_else(|err| panic!("{wad:?}: {err}"));
    let parsed = parse_wad(&bytes);
    assert_eq!(title.ticket.len(), 0x2A4);
    assert_eq!(parsed.ticket, title.ticket);
    assert_eq!(parsed.cert_chain.len(), 0xA00);
    assert_eq!(
        parsed.cert_chain,
        [&title.ca_cert[..], &title.cp_cert, &title.xs_cert].concat()
    );
    assert_eq!(parsed.tmd, title.tmd);
    assert_eq!(parsed.data, expected_data(&title.contents));
    let slots: usize = title.contents.iter().map(|c| align_up(c.size, 0x40)).sum();
    assert_eq!(parsed.data.len(), slots);
}

/// The generated ticket is fakesigned, carries the derived title key under
/// common key 0, and the chain is the CA then the CP.
fn assert_wad_with_a_fakesigned_ticket(wad: &Path, title: &WiiCdnTitle) {
    let bytes = std::fs::read(wad).unwrap_or_else(|err| panic!("{wad:?}: {err}"));
    let parsed = parse_wad(&bytes);
    assert_eq!(parsed.cert_chain.len(), 0x700);
    assert_eq!(
        parsed.cert_chain,
        [&title.ca_cert[..], &title.cp_cert].concat()
    );
    assert_eq!(parsed.tmd, title.tmd);
    assert_eq!(parsed.data, expected_data(&title.contents));

    let ticket = parsed.ticket;
    assert_eq!(ticket[0..4], 0x0001_0001u32.to_be_bytes());
    assert!(ticket[4..0x104].iter().all(|b| *b == 0), "zero signature");
    let mut issuer = [0u8; 0x40];
    issuer[..26].copy_from_slice(b"Root-CA00000001-XS00000003");
    assert_eq!(ticket[0x140..0x180], issuer);
    assert_eq!(ticket[0x1DC..0x1E4], title.title_id.to_be_bytes());
    assert_eq!(ticket[0x1E6..0x1E8], title.version.to_be_bytes());
    assert_eq!(ticket[0x1F1], 0, "common key index");
    assert!(
        ticket[0x222..0x262].iter().all(|b| *b == 0xFF),
        "content access permissions"
    );
    assert_eq!(Sha1::digest(&ticket[0x140..0x2A4])[0], 0, "trucha check");

    let mut iv = [0u8; 16];
    iv[..8].copy_from_slice(&title.title_id.to_be_bytes());
    let key = decrypt(&common_key(0).unwrap().unwrap(), &iv, &ticket[0x1BF..0x1CF]);
    assert_eq!(key, derive_title_key(title.title_id).unwrap());
}

fn content_path(folder: &Path, id: u32) -> std::path::PathBuf {
    folder.join(format!("{id:08x}"))
}

#[tokio::test]
async fn converts_a_folder_with_a_ticket_and_the_raw_cdn_names() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Cool Game");
    let title = write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);

    let res = run_cdn_to_wad(&folder, false, json!({})).await;
    assert!(res.ok, "{res:?}");
    assert_wad_with_the_cetk_ticket(&dir.path().join("Cool Game.wad"), &title);
    assert!(folder.join("tmd").exists());
    assert!(folder.join("cetk").exists());
}

#[tokio::test]
async fn converts_a_folder_with_numbered_tmd_and_cetk_names() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Numbered");
    let title = write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    std::fs::rename(folder.join("tmd"), folder.join("tmd.7")).unwrap();
    std::fs::rename(folder.join("cetk"), folder.join("cetk.7")).unwrap();

    let res = run_cdn_to_wad(&folder, false, json!({})).await;
    assert!(res.ok, "{res:?}");
    assert_wad_with_the_cetk_ticket(&dir.path().join("Numbered.wad"), &title);
}

#[tokio::test]
async fn converts_a_folder_whose_contents_are_named_dot_app() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Dot App");
    let title = write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    for content in &title.contents {
        let bare = content_path(&folder, content.id);
        std::fs::rename(&bare, bare.with_extension("app")).unwrap();
    }

    let res = run_cdn_to_wad(&folder, false, json!({})).await;
    assert!(res.ok, "{res:?}");
    assert_wad_with_the_cetk_ticket(&dir.path().join("Dot App.wad"), &title);
}

#[tokio::test]
async fn a_bare_content_file_wins_over_a_dot_app_twin() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Decoys");
    let title = write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    for content in &title.contents {
        let twin = content_path(&folder, content.id).with_extension("app");
        std::fs::write(twin, vec![0xEE; content.encrypted.len()]).unwrap();
    }

    let res = run_cdn_to_wad(&folder, false, json!({})).await;
    assert!(res.ok, "{res:?}");
    assert_wad_with_the_cetk_ticket(&dir.path().join("Decoys.wad"), &title);
}

#[tokio::test]
async fn converts_a_ticketless_folder_with_the_derived_key_and_a_fakesigned_ticket() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("No Ticket");
    let title = write_wii_cdn_title(&folder, TID, WiiTicketMode::NoTicketDerivedKey);
    assert!(!folder.join("cetk").exists());

    let res = run_cdn_to_wad(&folder, false, json!({})).await;
    assert!(res.ok, "{res:?}");
    assert_wad_with_a_fakesigned_ticket(&dir.path().join("No Ticket.wad"), &title);
}

#[tokio::test]
async fn names_a_derived_key_that_does_not_decrypt_a_ticketless_title() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Wrong Key");
    write_wii_cdn_title(&folder, TID, WiiTicketMode::NoTicketOtherKey);

    let res = run_cdn_to_wad(&folder, false, json!({ "cleanup": true })).await;
    assert!(!res.ok, "{res:?}");
    assert!(!res.message.contains("unknown operation"), "{res:?}");
    assert!(res.message.contains("Wrong Key"), "{res:?}");
    assert!(
        res.message.contains(
            "the title has no ticket and the key derived from the title ID does not decrypt it"
        ),
        "{res:?}"
    );
    assert!(folder.join("tmd").exists());
    assert!(!dir.path().join("Wrong Key.wad").exists());
}

#[tokio::test]
async fn fails_on_a_content_that_does_not_match_its_tmd_hash_and_cleanup_keeps_the_input() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Corrupt");
    write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    let content = content_path(&folder, 0x0a);
    let mut bytes = std::fs::read(&content).unwrap();
    bytes[1000] ^= 0xFF;
    std::fs::write(&content, bytes).unwrap();
    let zip = dir.path().join("Corrupt Zip.zip");
    zip_dir(&zip, "", &folder, &[]);

    for input in [&folder, &zip] {
        let res = run_cdn_to_wad(input, false, json!({ "cleanup": true })).await;
        assert!(!res.ok, "{res:?}");
        assert!(!res.message.contains("unknown operation"), "{res:?}");
        let name = input.file_name().unwrap().to_str().unwrap();
        assert!(res.message.contains(name), "{res:?}");
        assert!(
            res.message
                .contains("content 0000000a does not match its TMD hash: the dump is corrupt"),
            "{res:?}"
        );
        assert!(input.exists(), "{input:?}");
        assert!(!input.with_extension("wad").exists(), "{input:?}");
    }
}

#[tokio::test]
async fn fails_naming_a_missing_content_and_cleanup_keeps_the_input() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Missing");
    write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    std::fs::remove_file(content_path(&folder, 0x0a)).unwrap();
    let zip = dir.path().join("Missing Zip.zip");
    zip_dir(&zip, "", &folder, &[]);

    for input in [&folder, &zip] {
        let res = run_cdn_to_wad(input, false, json!({ "cleanup": true })).await;
        assert!(!res.ok, "{res:?}");
        assert!(!res.message.contains("unknown operation"), "{res:?}");
        let name = input.file_name().unwrap().to_str().unwrap();
        assert!(res.message.contains(name), "{res:?}");
        assert!(
            res.message
                .contains("content 0000000a is missing: the dump is incomplete"),
            "{res:?}"
        );
        assert!(input.exists(), "{input:?}");
        assert!(!input.with_extension("wad").exists(), "{input:?}");
    }
}

#[tokio::test]
async fn fails_naming_a_short_content_and_cleanup_keeps_the_input() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Short");
    write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    std::fs::OpenOptions::new()
        .write(true)
        .open(content_path(&folder, 0x0a))
        .unwrap()
        .set_len(16)
        .unwrap();
    let zip = dir.path().join("Short Zip.zip");
    zip_dir(&zip, "", &folder, &[]);

    for input in [&folder, &zip] {
        let res = run_cdn_to_wad(input, false, json!({ "cleanup": true })).await;
        assert!(!res.ok, "{res:?}");
        assert!(!res.message.contains("unknown operation"), "{res:?}");
        let name = input.file_name().unwrap().to_str().unwrap();
        assert!(res.message.contains(name), "{res:?}");
        assert!(
            res.message.contains(
                "content 0000000a is 16 bytes but the TMD lists 4147: the dump is incomplete"
            ),
            "{res:?}"
        );
        assert!(input.exists(), "{input:?}");
        assert!(!input.with_extension("wad").exists(), "{input:?}");
    }
}

#[tokio::test]
async fn fails_on_a_cetk_that_belongs_to_another_title() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Mixed Up");
    write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    let other = tempfile::tempdir().unwrap();
    write_wii_cdn_title(other.path(), TID + 1, WiiTicketMode::Ticket);
    std::fs::copy(other.path().join("cetk"), folder.join("cetk")).unwrap();

    let res = run_cdn_to_wad(&folder, false, json!({ "cleanup": true })).await;
    assert!(!res.ok, "{res:?}");
    assert!(!res.message.contains("unknown operation"), "{res:?}");
    assert!(res.message.contains("Mixed Up"), "{res:?}");
    assert!(
        res.message
            .contains("the ticket is for title 0001000152414242, not 0001000152414241"),
        "{res:?}"
    );
    assert!(folder.join("cetk").exists());
    assert!(!dir.path().join("Mixed Up.wad").exists());
}

#[tokio::test]
async fn converts_the_title_in_an_archive_subfolder_beside_the_archive() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("Cool Game.zip");
    let title = title_zip(&zip, TID, WiiTicketMode::Ticket, &[]);

    let res = run_cdn_to_wad(&zip, false, json!({})).await;
    assert!(res.ok, "{res:?}");
    assert_wad_with_the_cetk_ticket(&dir.path().join("Cool Game.wad"), &title);
    assert!(zip.exists());
}

#[tokio::test]
async fn recursive_converts_folders_and_archives_into_the_output_dir() {
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join("lib");
    let out = dir.path().join("out");
    let alpha = write_wii_cdn_title(&lib.join("Alpha"), TID, WiiTicketMode::Ticket);
    let beta = write_wii_cdn_title(
        &lib.join("Beta"),
        TID + 1,
        WiiTicketMode::NoTicketDerivedKey,
    );
    let gamma = title_zip(&lib.join("Gamma.zip"), TID + 2, WiiTicketMode::Ticket, &[]);

    let res = run_cdn_to_wad(&lib, false, json!({ "recursive": true, "output_dir": out })).await;
    assert!(res.ok, "{res:?}");
    assert_wad_with_the_cetk_ticket(&out.join("Alpha.wad"), &alpha);
    assert_wad_with_a_fakesigned_ticket(&out.join("Beta.wad"), &beta);
    assert_wad_with_the_cetk_ticket(&out.join("Gamma.wad"), &gamma);
    let wads: Vec<_> = res
        .records
        .iter()
        .filter(|record| record.status == FileStatus::Ok)
        .collect();
    assert_eq!(wads.len(), 3, "{:?}", res.records);
    assert!(std::fs::read_dir(&lib).unwrap().all(|entry| {
        entry
            .unwrap()
            .path()
            .extension()
            .is_none_or(|ext| ext != "wad")
    }));
}

#[tokio::test]
async fn cleanup_removes_a_title_only_folder_and_a_title_only_archive() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Folder Game");
    let folder_title = write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    let zip = dir.path().join("Zip Game.zip");
    let zip_title = title_zip(&zip, TID + 1, WiiTicketMode::Ticket, &[]);

    for input in [&folder, &zip] {
        let res = run_cdn_to_wad(input, false, json!({ "cleanup": true })).await;
        assert!(res.ok, "{res:?}");
    }
    assert_wad_with_the_cetk_ticket(&dir.path().join("Folder Game.wad"), &folder_title);
    assert_wad_with_the_cetk_ticket(&dir.path().join("Zip Game.wad"), &zip_title);
    assert!(!folder.exists());
    assert!(!zip.exists());
}

#[tokio::test]
async fn cleanup_keeps_a_folder_with_an_extra_file_and_warns() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Folder Game");
    let title = write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    std::fs::write(folder.join("notes.txt"), b"hello").unwrap();

    let res = run_cdn_to_wad(&folder, false, json!({ "cleanup": true })).await;
    assert!(res.ok, "{res:?}");
    assert_wad_with_the_cetk_ticket(&dir.path().join("Folder Game.wad"), &title);
    assert_eq!(std::fs::read(folder.join("notes.txt")).unwrap(), b"hello");
    assert!(
        warnings(&res)
            .iter()
            .any(|warning| warning.contains("Folder Game")),
        "{:?}",
        warnings(&res)
    );
}

#[tokio::test]
async fn platform_mismatch_fails_naming_the_input_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    let wii_u = dir.path().join("Wii U Game");
    write_wup_cdn_title(&wii_u, WII_U_TID, WupTicketMode::Ticket, true);
    let wii_u_zip = dir.path().join("Wii U Zip.zip");
    zip_dir(&wii_u_zip, "", &wii_u, &[]);
    let wii = dir.path().join("Wii Game");
    write_wii_cdn_title(&wii, TID, WiiTicketMode::Ticket);
    let wii_zip = dir.path().join("Wii Zip.zip");
    zip_dir(&wii_zip, "", &wii, &[]);

    for input in [&wii_u, &wii_u_zip] {
        let res = run_cdn_to_wad(input, false, json!({})).await;
        assert!(!res.ok, "{res:?}");
        assert!(!res.message.contains("unknown operation"), "{res:?}");
        assert!(res.message.contains("holds no Wii CDN title"), "{res:?}");
        assert!(!input.with_extension("wad").exists(), "{input:?}");
    }
    for input in [&wii, &wii_zip] {
        let res = run_op("wup.cdn_to_wua", input, false, json!({})).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("holds no Wii U CDN title"), "{res:?}");
        assert!(!input.with_extension("wua").exists(), "{input:?}");
    }
}

#[tokio::test]
async fn dry_run_plans_the_output_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Cool Game");
    write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);

    let res = run_cdn_to_wad(&folder, true, json!({})).await;
    assert!(res.ok, "{res:?}");
    let data = serde_json::to_value(res.data.unwrap()).unwrap();
    assert_eq!(
        data["output"].as_str(),
        dir.path().join("Cool Game.wad").to_str()
    );
    assert!(!dir.path().join("Cool Game.wad").exists());
}

#[tokio::test]
async fn cleanup_keeps_a_folder_with_a_decrypted_twin_or_an_older_tmd_and_names_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let twin = dir.path().join("Twin");
    let twin_title = write_wii_cdn_title(&twin, TID, WiiTicketMode::Ticket);
    std::fs::write(twin.join("0000000a.app"), vec![0xEE; 4147]).unwrap();
    let old_tmd = dir.path().join("Old TMD");
    let old_tmd_title = write_wii_cdn_title(&old_tmd, TID + 1, WiiTicketMode::Ticket);
    std::fs::copy(old_tmd.join("tmd"), old_tmd.join("tmd.31")).unwrap();

    for (folder, title, extra) in [
        (&twin, &twin_title, "0000000a.app"),
        (&old_tmd, &old_tmd_title, "tmd.31"),
    ] {
        let before = std::fs::read_dir(folder).unwrap().count();
        let res = run_cdn_to_wad(folder, false, json!({ "cleanup": true })).await;
        assert!(res.ok, "{res:?}");
        assert_wad_with_the_cetk_ticket(&folder.with_extension("wad"), title);
        assert!(folder.join(extra).exists(), "{extra}");
        assert!(
            warnings(&res).iter().any(|warning| warning.contains(extra)),
            "{extra}: {:?}",
            warnings(&res)
        );
        assert!(std::fs::read_dir(folder).unwrap().count() <= before);
    }
    assert_eq!(
        std::fs::read(twin.join("0000000a.app")).unwrap(),
        vec![0xEE; 4147]
    );
}

#[tokio::test]
async fn cleanup_keeps_an_archive_with_an_extra_entry_and_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("Zip Game.zip");
    let title = title_zip(
        &zip,
        TID,
        WiiTicketMode::Ticket,
        &[("readme.txt", b"hello")],
    );

    let res = run_cdn_to_wad(&zip, false, json!({ "cleanup": true })).await;
    assert!(res.ok, "{res:?}");
    assert_wad_with_the_cetk_ticket(&dir.path().join("Zip Game.wad"), &title);
    assert!(zip.exists());
    assert!(
        warnings(&res)
            .iter()
            .any(|warning| warning.contains("Zip Game.zip")),
        "{:?}",
        warnings(&res)
    );
}

#[tokio::test]
async fn on_conflict_overwrite_replaces_an_existing_wad() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Cool Game");
    let title = write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    let wad = dir.path().join("Cool Game.wad");
    std::fs::write(&wad, b"dummy").unwrap();

    let res = run_cdn_to_wad(&folder, false, json!({ "on_conflict": "overwrite" })).await;
    assert!(res.ok, "{res:?}");
    assert_wad_with_the_cetk_ticket(&wad, &title);
}

#[tokio::test]
async fn on_conflict_error_refuses_and_leaves_an_existing_wad_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Cool Game");
    write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
    let wad = dir.path().join("Cool Game.wad");
    std::fs::write(&wad, b"dummy").unwrap();

    let res = run_cdn_to_wad(&folder, false, json!({ "on_conflict": "error" })).await;
    assert!(!res.ok, "{res:?}");
    assert!(!res.message.contains("unknown operation"), "{res:?}");
    assert_eq!(std::fs::read(&wad).unwrap(), b"dummy");
}
