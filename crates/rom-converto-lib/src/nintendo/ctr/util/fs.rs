use crate::nintendo::ctr::constants::TMD_CONTENT_RECORD_SIZE;
use crate::nintendo::ctr::error::{NintendoCTRError, NintendoCTRResult};
use crate::nintendo::ctr::models::signature::SignatureType;
use crate::nintendo::ctr::models::title_metadata::{TitleMetadata, TitleMetadataHeader};
use binrw::BinRead;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use tokio::fs;

pub async fn get_all_files(dir_path: &Path) -> NintendoCTRResult<Vec<PathBuf>> {
    let mut dir = fs::read_dir(dir_path).await?;
    let mut files = Vec::new();

    while let Some(entry) = dir.next_entry().await? {
        let path = entry.path();

        if path.is_dir() {
            files.append(&mut Box::pin(get_all_files(&path)).await?);
        } else {
            files.push(path);
        }
    }

    Ok(files)
}

pub async fn find_title_file(folder_path: &Path) -> NintendoCTRResult<PathBuf> {
    let files = get_all_files(folder_path).await?;

    files
        .iter()
        .find(|file| is_ticket_file(file))
        .map(|file| file.to_path_buf())
        .ok_or_else(|| NintendoCTRError::NoTitleFileFound(folder_path.to_path_buf()))
}

pub async fn find_tmd_file(folder_path: &Path) -> NintendoCTRResult<PathBuf> {
    let files = get_all_files(folder_path).await?;

    pick_tmd_file(&files)
        .cloned()
        .ok_or_else(|| NintendoCTRError::NoTmdFileFound(folder_path.to_path_buf()))
}

/// True for a CDN ticket: `cetk` or any `*.tik`.
pub(crate) fn is_ticket_file(file: &Path) -> bool {
    let file_name = file.file_name().and_then(|n| n.to_str());
    let extension = file.extension().and_then(|s| s.to_str()).unwrap_or("");
    file_name == Some("cetk") || extension == "tik"
}

/// Picks the TMD among `files`: the file named exactly `tmd`, else the
/// `tmd.<n>` with the highest numeric extension. No other name is a TMD.
pub(crate) fn pick_tmd_file(files: &[PathBuf]) -> Option<&PathBuf> {
    let rank = |file: &PathBuf| {
        let name = file.file_name()?.to_str()?;
        if name == "tmd" {
            return Some(u64::MAX);
        }
        let digits = name.strip_prefix("tmd.")?;
        (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| digits.parse::<u32>().map_or(0, u64::from))
    };
    files
        .iter()
        .filter_map(|file| Some((rank(file)?, file)))
        .max_by_key(|&(rank, _)| rank)
        .map(|(_, file)| file)
}

/// Largest TMD or ticket a title may carry. A TMD with 0xFFFF content
/// records plus its certificates is about 3.2 MiB, and the conversion reads
/// both whole.
const MAX_METADATA_BYTES: u64 = 4 << 20;

/// Refuses a TMD or ticket `name` of `size` bytes past [`MAX_METADATA_BYTES`].
///
/// # Errors
/// `InvalidData` when `size` is over the cap.
pub(crate) fn check_metadata_size(name: &Path, size: u64) -> NintendoCTRResult<()> {
    if size > MAX_METADATA_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "{} is {size} bytes, more than a TMD or ticket can be",
                name.display()
            ),
        )
        .into());
    }
    Ok(())
}

/// A 3DS title in a CDN dump folder, found by [`probe_cdn_title`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CdnTitle {
    pub(crate) title_id: u64,
    pub(crate) version: u16,
    pub(crate) tmd_path: PathBuf,
    /// The `cetk` or `*.tik` ticket, when the dump has one.
    pub(crate) ticket_path: Option<PathBuf>,
    /// The TMD's content files present in the folder, in TMD order, each
    /// once.
    pub(crate) content_paths: Vec<PathBuf>,
}

/// Probes `dir` for a 3DS CDN title, looking only at its direct children
/// so a base game folder holding update or DLC subfolders reads as the base
/// alone. The TMD and ticket are picked like [`find_tmd_file`] and
/// [`find_title_file`] pick them. Returns `None` when `dir` holds no TMD or
/// the TMD's title is not a 3DS title.
///
/// # Errors
/// Returns I/O errors from listing `dir` or reading the TMD, with
/// `InvalidData` for a TMD or ticket over [`MAX_METADATA_BYTES`] or a
/// malformed TMD and `UnexpectedEof` for a truncated one.
pub(crate) fn probe_cdn_title(dir: &Path) -> NintendoCTRResult<Option<CdnTitle>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            files.push(entry.path());
        }
    }
    files.sort();

    let Some(tmd_path) = pick_tmd_file(&files).cloned() else {
        return Ok(None);
    };
    let file = std::fs::File::open(&tmd_path)?;
    check_metadata_size(&tmd_path, file.metadata()?.len())?;
    let Some(tmd) = read_tmd_title(&mut std::io::BufReader::new(file))? else {
        return Ok(None);
    };
    let ticket_path = files.iter().find(|file| is_ticket_file(file)).cloned();
    if let Some(ticket) = &ticket_path {
        check_metadata_size(ticket, std::fs::metadata(ticket)?.len())?;
    }
    let mut seen = std::collections::BTreeSet::new();
    let content_paths = tmd
        .content_ids
        .iter()
        .filter(|&&id| seen.insert(id))
        .map(|id| dir.join(format!("{id:08x}")))
        .filter(|path| files.binary_search(path).is_ok())
        .collect();
    Ok(Some(CdnTitle {
        title_id: tmd.title_id,
        version: tmd.version,
        tmd_path,
        ticket_path,
        content_paths,
    }))
}

/// The fields of a TMD that identify a title and its contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TmdTitle {
    pub(crate) title_id: u64,
    pub(crate) version: u16,
    /// Content IDs in TMD record order.
    pub(crate) content_ids: Vec<u32>,
}

const TMD_HEADER_SIZE: usize = 0xC4;
const TMD_INFO_RECORDS_SIZE: usize = 64 * 0x24;

/// Reads the TMD at the start of `reader`. Returns `None` when the title ID
/// is outside the 3DS range (high 16 bits `0x0004`), which is checked before
/// the content records are read. The content records are read as they
/// arrive, so a bogus content count in a short stream fails without
/// allocating its claimed size.
///
/// # Errors
/// Returns `InvalidData` for an unknown signature type or an unparsable
/// TMD and `UnexpectedEof` for a truncated one.
pub(crate) fn read_tmd_title<R: Read + ?Sized>(
    reader: &mut R,
) -> NintendoCTRResult<Option<TmdTitle>> {
    let mut buf = vec![0u8; 4];
    reader.read_exact(&mut buf)?;
    let signature_type = SignatureType::read_be(&mut Cursor::new(&buf)).map_err(invalid_tmd)?;
    let header_start = buf.len() + signature_type.signature_size() + signature_type.padding_size();
    let records_start = header_start + TMD_HEADER_SIZE + TMD_INFO_RECORDS_SIZE;
    buf.resize(records_start, 0);
    reader.read_exact(&mut buf[4..])?;

    let header =
        TitleMetadataHeader::read(&mut Cursor::new(&buf[header_start..])).map_err(invalid_tmd)?;
    if header.title_id >> 48 != 0x0004 {
        return Ok(None);
    }

    let records_len = u64::from(header.content_count) * TMD_CONTENT_RECORD_SIZE;
    reader.take(records_len).read_to_end(&mut buf)?;
    if ((buf.len() - records_start) as u64) < records_len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "TMD content records are truncated",
        )
        .into());
    }
    let tmd = TitleMetadata::read(&mut Cursor::new(&buf)).map_err(invalid_tmd)?;
    Ok(Some(TmdTitle {
        title_id: tmd.header.title_id,
        version: tmd.header.title_version,
        content_ids: tmd
            .content_chunk_records
            .iter()
            .map(|record| record.content_id)
            .collect(),
    }))
}

fn invalid_tmd(err: binrw::Error) -> NintendoCTRError {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("malformed TMD: {err}"),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::ctr::test_fixtures::{append_be, make_tmd, write_cdn_title};

    const BASE_TID: u64 = 0x0004_0000_0003_0000;
    const UPDATE_TID: u64 = 0x0004_000E_0003_0000;

    #[test]
    fn probe_accepts_a_cdn_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Game");
        write_cdn_title(&dir, BASE_TID);

        let title = probe_cdn_title(&dir).unwrap().expect("a 3DS CDN title");
        assert_eq!(
            title,
            CdnTitle {
                title_id: BASE_TID,
                version: 0x0100,
                tmd_path: dir.join("tmd"),
                ticket_path: Some(dir.join("cetk")),
                content_paths: vec![dir.join("00000000")],
            }
        );
    }

    #[test]
    fn probe_ignores_titles_in_subfolders() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("Game");
        write_cdn_title(&base, BASE_TID);
        write_cdn_title(&base.join("Update"), UPDATE_TID);
        std::fs::remove_file(base.join("cetk")).unwrap();

        let title = probe_cdn_title(&base).unwrap().expect("the base title");
        assert_eq!(title.title_id, BASE_TID);
        assert_eq!(title.tmd_path, base.join("tmd"));
        assert_eq!(title.ticket_path, None);

        let outer = tmp.path().join("outer");
        write_cdn_title(&outer.join("inner"), BASE_TID);
        assert_eq!(probe_cdn_title(&outer).unwrap(), None);
    }

    #[test]
    fn probe_rejects_a_non_3ds_tmd_and_a_folder_without_tmd() {
        let tmp = tempfile::tempdir().unwrap();
        let wiiu = tmp.path().join("wiiu");
        write_cdn_title(&wiiu, 0x0005_0000_1010_1000);
        assert_eq!(probe_cdn_title(&wiiu).unwrap(), None);

        let empty = tmp.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        std::fs::write(empty.join("00000000"), b"content").unwrap();
        assert_eq!(probe_cdn_title(&empty).unwrap(), None);
    }

    #[test]
    fn only_tmd_or_tmd_with_a_number_names_a_tmd() {
        let files = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(pick_tmd_file(&files(&["tmd.tik", "tmd.bak", "tmd."])), None);
        assert_eq!(
            pick_tmd_file(&files(&["tmd.10", "tmd.2", "tmd.tik"])),
            Some(&PathBuf::from("tmd.10"))
        );
        assert_eq!(
            pick_tmd_file(&files(&["tmd.10", "tmd"])),
            Some(&PathBuf::from("tmd"))
        );
    }

    #[test]
    fn probe_lists_a_content_the_tmd_repeats_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Game");
        write_cdn_title(&dir, BASE_TID);
        let content = std::fs::read(dir.join("00000000")).unwrap();
        let record = (0, 0, content, [0u8; 32]);
        let mut tmd = Vec::new();
        append_be(
            &mut tmd,
            &make_tmd(BASE_TID, vec![record.clone(), record], false),
        );
        std::fs::write(dir.join("tmd"), tmd).unwrap();

        let title = probe_cdn_title(&dir).unwrap().expect("a 3DS CDN title");
        assert_eq!(title.content_paths, vec![dir.join("00000000")]);
    }

    #[test]
    fn read_tmd_title_rejects_records_past_the_end() {
        let mut tmd = make_tmd(BASE_TID, vec![], false);
        tmd.header.content_count = u16::MAX;
        let mut buf = Vec::new();
        append_be(&mut buf, &tmd);

        let err = read_tmd_title(&mut Cursor::new(buf)).unwrap_err();
        assert!(matches!(
            err,
            NintendoCTRError::IoError(io) if io.kind() == std::io::ErrorKind::UnexpectedEof
        ));
    }
}
