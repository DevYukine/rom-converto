//! Installable WAD builder for a Wii CDN (NUS) dump: the `tmd`, the `cetk`
//! when the dump has one, and the encrypted contents become one `.wad`.

use std::collections::{BTreeSet, HashSet};
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use binrw::BinRead;
use sha1::{Digest, Sha1};

use crate::nintendo::ctr::check_metadata_size;
use crate::nintendo::ctr::models::certificate::Certificate;
use crate::nintendo::disc::rvz::error::RvzError;
use crate::nintendo::rvl::common_keys::common_key;
use crate::nintendo::rvl::constants::{
    WII_TICKET_SIZE, WII_TICKET_TITLE_ID_OFFSET, WII_TICKET_TITLE_KEY_OFFSET,
};
use crate::nintendo::rvl::disc::decrypt_title_key;
use crate::nintendo::rvl::models::tmd::{WII_TMD_CONTENT_RECORD_SIZE, WiiTmd, WiiTmdContent};
use crate::nintendo::wup::error::WupError;
use crate::nintendo::wup::nus::layout::{NusNames, file_names, pick_nus_names};
use crate::nintendo::wup::title_key_derive::derive_title_key;
use crate::util::aes::{aes128_cbc_decrypt_nopad, aes128_cbc_encrypt_nopad};
use crate::util::{CancelToken, Cancelled, ProgressReporter, atomic_write};

/// Signature type of an RSA-2048 SHA-1 signed TMD or ticket, the only one
/// whose field offsets this module reads.
const RSA_2048_SHA1: u32 = 0x0001_0001;
/// The TMD up to its first content record.
const TMD_HEADER_SIZE: usize = 0x1E4;
/// Where a TMD or ticket names its signer.
const ISSUER: Range<usize> = 0x140..0x180;
const WAD_HEADER_SIZE: usize = 0x20;
/// Every WAD section and content slot starts on this boundary.
const WAD_ALIGN: u64 = 0x40;
/// Content bytes read, written and decrypted per step.
const CHUNK: u64 = 1 << 20;
const BOOT2_TITLE_ID: u64 = 0x0000_0001_0000_0001;

/// Reads the TMD at `path`, refusing one past the metadata size cap or
/// not signed RSA-2048.
///
/// # Errors
/// An oversized, unreadable, otherwise signed or malformed TMD.
pub(crate) fn read_wii_tmd(path: &Path) -> Result<WiiTmd> {
    WiiTmd::parse(&read_metadata(path)?)
}

/// The names among a Wii CDN title folder's file `names` its `.wad` reads:
/// the `picked` TMD and ticket and, for each content the TMD lists that is
/// there, the file [`content_file`] picks. `None` when no listed content is
/// there.
pub(crate) fn wad_names<'a, S: AsRef<str>>(
    names: &'a [S],
    picked: &NusNames<'a>,
    tmd: &WiiTmd,
) -> Option<BTreeSet<&'a str>> {
    let present: HashSet<&'a str> = names.iter().map(AsRef::as_ref).collect();
    let mut wad: BTreeSet<&'a str> = tmd
        .contents
        .iter()
        .filter_map(|content| content_file(&present, content.content_id))
        .collect();
    if wad.is_empty() {
        return None;
    }
    wad.insert(picked.tmd);
    wad.extend(picked.ticket);
    Some(wad)
}

/// The exact length of the `.wad` [`cdn_to_wad`] writes for the title in
/// `dir`.
///
/// # Errors
/// The checks of [`cdn_to_wad`] that need no decryption: an unreadable or
/// malformed TMD or ticket, a ticket for another title, a missing cert, a
/// missing content, a content file shorter than its encrypted size or
/// longer than its slot, or contents past the 4 GiB a WAD can hold.
pub(crate) fn wad_size(dir: &Path) -> Result<u64> {
    Ok(read_title(dir)?.wad_len())
}

/// Writes the Wii CDN title in `dir` to `output` as an installable WAD,
/// published only once complete. Each content file goes whole into its
/// slot. A title without a cetk gets the key derived from its title ID,
/// checked on a content before anything is written, and a fakesigned
/// ticket.
///
/// # Errors
/// The [`wad_size`] errors, a derived key that does not decrypt the title,
/// a content whose SHA-1 differs from its TMD hash,
/// [`NoEmbeddedKeys`](crate::util::embedded_keys::NoEmbeddedKeys) (under
/// [`WupError::NoTicketNoKeys`] for a title without a cetk),
/// [`Cancelled`], or a write error.
pub(crate) fn cdn_to_wad(
    dir: &Path,
    output: &Path,
    overwrite: bool,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    let title = read_title(dir)?;
    let (ticket, title_key) = match title.ticket {
        Some(ticket) => {
            let key = decrypt_title_key(&ticket).map_err(|err| match err {
                RvzError::NoEmbeddedKeys(err) => anyhow::Error::from(err),
                err => err.into(),
            })?;
            (ticket, key)
        }
        None => {
            let key = derive_title_key(title.tmd.title_id).map_err(WupError::NoTicketNoKeys)?;
            check_derived_key(&title, &key, cancel)?;
            (fakesigned_ticket(&title.tmd, &key)?, key)
        }
    };

    let mut header = [0u8; WAD_HEADER_SIZE];
    header[0..4].copy_from_slice(&(WAD_HEADER_SIZE as u32).to_be_bytes());
    header[4..6].copy_from_slice(if title.tmd.title_id == BOOT2_TITLE_ID {
        b"ib"
    } else {
        b"Is"
    });
    header[0x08..0x0C].copy_from_slice(&(title.cert_chain.len() as u32).to_be_bytes());
    header[0x10..0x14].copy_from_slice(&(WII_TICKET_SIZE as u32).to_be_bytes());
    header[0x14..0x18].copy_from_slice(&(title.tmd_len as u32).to_be_bytes());
    header[0x18..0x1C].copy_from_slice(&title.data_size.to_be_bytes());

    let total = title.contents.iter().map(|(_, len)| len).sum();
    progress.start(total, "Writing WAD");
    atomic_write(output, overwrite, |file: &mut File| -> Result<()> {
        write_padded(file, &header)?;
        write_padded(file, &title.cert_chain)?;
        write_padded(file, &ticket)?;
        write_padded(file, &title.tmd_file[..title.tmd_len])?;
        for (content, (path, len)) in title.tmd.contents.iter().zip(&title.contents) {
            let matches = content_matches(path, *len, content, &title_key, cancel, &mut |chunk| {
                file.write_all(chunk)?;
                progress.inc(chunk.len() as u64);
                Ok(())
            })?;
            if !matches {
                bail!(
                    "content {:08x} does not match its TMD hash: the dump is corrupt",
                    content.content_id
                );
            }
            // A file is never longer than its slot, so this ends the slot.
            pad(file, *len)?;
        }
        Ok(())
    })?;
    progress.finish();
    Ok(())
}

/// A Wii CDN title folder, read and checked up to its content bytes.
struct Title {
    tmd: WiiTmd,
    /// The tmd file: the TMD, then the certs NUS appends.
    tmd_file: Vec<u8>,
    /// The TMD's own length at the head of `tmd_file`.
    tmd_len: usize,
    /// The ticket at the head of the cetk, when the dump has one.
    ticket: Option<[u8; WII_TICKET_SIZE]>,
    /// CA, CP, then XS when there is a ticket.
    cert_chain: Vec<u8>,
    /// Each TMD content's file and its length, in TMD order.
    contents: Vec<(PathBuf, u64)>,
    /// Each content's size aligned to its slot, summed.
    data_size: u32,
}

impl Title {
    fn wad_len(&self) -> u64 {
        [
            WAD_HEADER_SIZE,
            self.cert_chain.len(),
            WII_TICKET_SIZE,
            self.tmd_len,
        ]
        .into_iter()
        .map(|len| (len as u64).next_multiple_of(WAD_ALIGN))
        .sum::<u64>()
            + u64::from(self.data_size)
    }
}

fn read_title(dir: &Path) -> Result<Title> {
    let names = file_names(dir)?;
    let picked = pick_nus_names(&names).ok_or_else(|| anyhow!("the folder holds no TMD"))?;
    let tmd_file = read_metadata(&dir.join(picked.tmd))?;
    let tmd = WiiTmd::parse(&tmd_file)?;
    let tmd_len = TMD_HEADER_SIZE + tmd.contents.len() * WII_TMD_CONTENT_RECORD_SIZE;
    let data_size = tmd
        .contents
        .iter()
        .try_fold(0u64, |sum, content| {
            sum.checked_add(content.size.checked_next_multiple_of(WAD_ALIGN)?)
        })
        .and_then(|sum| u32::try_from(sum).ok())
        .ok_or_else(|| anyhow!("the TMD lists more content than a WAD can hold"))?;

    let cetk = picked
        .ticket
        .map(|name| read_metadata(&dir.join(name)))
        .transpose()?;
    let ticket = cetk
        .as_deref()
        .map(|cetk| ticket_of(cetk, tmd.title_id))
        .transpose()?;

    let mut pool = certs(&tmd_file[tmd_len..]);
    if let Some(cetk) = &cetk {
        pool.extend(certs(&cetk[WII_TICKET_SIZE..]));
    }
    let (cp, cp_bytes) = find_cert(&pool, &tmd_file[ISSUER])?;
    let (_, ca_bytes) = find_cert(&pool, &cp.issuer)?;
    let mut cert_chain = [*ca_bytes, *cp_bytes].concat();
    if let Some(ticket) = &ticket {
        cert_chain.extend_from_slice(find_cert(&pool, &ticket[ISSUER])?.1);
    }

    let present: HashSet<&str> = names.iter().map(String::as_str).collect();
    let contents = tmd
        .contents
        .iter()
        .map(|content| {
            let id = content.content_id;
            let Some(name) = content_file(&present, id) else {
                bail!("content {id:08x} is missing: the dump is incomplete");
            };
            let path = dir.join(name);
            let len = std::fs::metadata(&path)?.len();
            let size = content.size;
            if len < size.next_multiple_of(16) {
                bail!(
                    "content {id:08x} is {len} bytes but the TMD lists {size}: the dump is incomplete"
                );
            }
            // Cleanup deletes the file once the WAD exists, so the WAD holds
            // all of it or the conversion fails.
            if len > size.next_multiple_of(WAD_ALIGN) {
                bail!(
                    "content {id:08x} is {len} bytes but the TMD lists {size}: the file holds more than the content"
                );
            }
            Ok((path, len))
        })
        .collect::<Result<_>>()?;

    Ok(Title {
        tmd,
        tmd_file,
        tmd_len,
        ticket,
        cert_chain,
        contents,
        data_size,
    })
}

/// The ticket at the head of `cetk`, refused when the cetk is too short
/// for one or the ticket is for another title than `title_id`.
fn ticket_of(cetk: &[u8], title_id: u64) -> Result<[u8; WII_TICKET_SIZE]> {
    let ticket: [u8; WII_TICKET_SIZE] = cetk
        .first_chunk()
        .copied()
        .ok_or_else(|| anyhow!("the cetk is {} bytes, too short for a ticket", cetk.len()))?;
    let ticket_title = u64::from_be_bytes(
        ticket[WII_TICKET_TITLE_ID_OFFSET..WII_TICKET_TITLE_ID_OFFSET + 8]
            .try_into()
            .expect("a title ID is 8 bytes"),
    );
    if ticket_title != title_id {
        bail!("the ticket is for title {ticket_title:016x}, not {title_id:016x}");
    }
    Ok(ticket)
}

/// A Wii title as `info` reads it from a `.wad` or a CDN folder.
pub(crate) struct TitleView {
    pub(crate) tmd: WiiTmd,
    /// The ticket, absent from a CDN folder without a cetk.
    pub(crate) ticket: Option<[u8; WII_TICKET_SIZE]>,
    /// Bytes of the `.wad`, or of the folder files its `.wad` reads.
    pub(crate) physical_bytes: u64,
    /// Content 0's TMD record, the file holding its encrypted bytes and
    /// where they start, when the title holds it.
    pub(crate) content0: Option<(WiiTmdContent, PathBuf, u64)>,
}

/// The TMD up to its last possible content record.
const MAX_TMD_SIZE: u64 =
    (TMD_HEADER_SIZE + u16::MAX as usize * WII_TMD_CONTENT_RECORD_SIZE) as u64;

/// Reads the TMD and ticket of the `.wad` at `path` and finds content 0.
///
/// # Errors
/// A header that is no WAD's, a file that ends before its TMD, a malformed
/// TMD, or a ticket for another title.
pub(crate) fn read_wad_view(path: &Path) -> Result<TitleView> {
    let mut file = File::open(path)?;
    let mut header = [0u8; WAD_HEADER_SIZE];
    file.read_exact(&mut header)?;
    let field = |at: usize| {
        u64::from(u32::from_be_bytes(
            header[at..at + 4]
                .try_into()
                .expect("a header field is 4 bytes"),
        ))
    };
    let (cert_size, ticket_size, tmd_size) = (field(0x08), field(0x10), field(0x14));
    if field(0) != WAD_HEADER_SIZE as u64
        || ticket_size < WII_TICKET_SIZE as u64
        || !(TMD_HEADER_SIZE as u64..=MAX_TMD_SIZE).contains(&tmd_size)
    {
        bail!("{} is not a Wii WAD", path.display());
    }
    let ticket_at = [WAD_HEADER_SIZE as u64, cert_size]
        .into_iter()
        .map(|len| len.next_multiple_of(WAD_ALIGN))
        .sum::<u64>();
    let tmd_at = ticket_at + ticket_size.next_multiple_of(WAD_ALIGN);
    let len = file.metadata()?.len();
    if tmd_at + tmd_size > len {
        bail!("{} ends before its TMD", path.display());
    }

    let mut ticket = [0u8; WII_TICKET_SIZE];
    file.seek(SeekFrom::Start(ticket_at))?;
    file.read_exact(&mut ticket)?;
    let mut tmd = vec![0u8; tmd_size as usize];
    file.seek(SeekFrom::Start(tmd_at))?;
    file.read_exact(&mut tmd)?;
    let tmd = WiiTmd::parse(&tmd)?;
    let ticket = ticket_of(&ticket, tmd.title_id)?;

    // The contents follow in TMD order, each in a slot ending on the boundary.
    let mut at = Some(tmd_at + tmd_size.next_multiple_of(WAD_ALIGN));
    let mut content0 = None;
    for content in &tmd.contents {
        let Some(start) = at else { break };
        if content.index == 0 {
            content0 = Some((content.clone(), path.to_path_buf(), start));
            break;
        }
        at = content
            .size
            .checked_next_multiple_of(WAD_ALIGN)
            .and_then(|slot| start.checked_add(slot));
    }
    Ok(TitleView {
        physical_bytes: len,
        tmd,
        ticket: Some(ticket),
        content0,
    })
}

/// Reads the TMD and ticket of the Wii CDN title in `dir` and finds
/// content 0. A missing content only leaves it out.
///
/// # Errors
/// A folder without a TMD, an unreadable or malformed TMD or cetk, or a
/// ticket for another title.
pub(crate) fn read_cdn_view(dir: &Path) -> Result<TitleView> {
    let names = file_names(dir)?;
    let picked = pick_nus_names(&names).ok_or_else(|| anyhow!("the folder holds no TMD"))?;
    let tmd = read_wii_tmd(&dir.join(picked.tmd))?;
    let ticket = picked
        .ticket
        .map(|name| read_metadata(&dir.join(name)).and_then(|cetk| ticket_of(&cetk, tmd.title_id)))
        .transpose()?;
    let files = wad_names(&names, &picked, &tmd)
        .unwrap_or_else(|| std::iter::once(picked.tmd).chain(picked.ticket).collect());
    let physical_bytes = files
        .iter()
        .map(|name| std::fs::metadata(dir.join(name)).map(|meta| meta.len()))
        .sum::<std::io::Result<u64>>()?;
    let present: HashSet<&str> = names.iter().map(String::as_str).collect();
    let content0 = tmd.contents.iter().find(|c| c.index == 0).and_then(|c| {
        content_file(&present, c.content_id).map(|name| (c.clone(), dir.join(name), 0))
    });
    Ok(TitleView {
        tmd,
        ticket,
        physical_bytes,
        content0,
    })
}

/// Reads the TMD or cetk at `path` whole once its size is under the
/// metadata cap, refusing one not signed RSA-2048: other signature
/// lengths move every field this module reads.
fn read_metadata(path: &Path) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    check_metadata_size(path, file.metadata()?.len())?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if bytes.first_chunk().map(|sig| u32::from_be_bytes(*sig)) != Some(RSA_2048_SHA1) {
        bail!(
            "{} is not signed with RSA-2048 (signature type 0x00010001)",
            path.display()
        );
    }
    Ok(bytes)
}

/// The file of content `id`: the bare `{id:08x}` CDN name, else
/// `{id:08x}.app`. PyNUSD writes the decrypted content as `.app` beside
/// the encrypted one, so the bare name wins.
fn content_file<'a>(present: &HashSet<&'a str>, id: u32) -> Option<&'a str> {
    let find = |name: String| present.get(name.as_str()).copied();
    find(format!("{id:08x}")).or_else(|| find(format!("{id:08x}.app")))
}

/// The certificates NUS appends to a TMD or ticket, each with its verbatim
/// bytes, up to the first that does not parse.
fn certs(bytes: &[u8]) -> Vec<(Certificate, &[u8])> {
    let mut cursor = Cursor::new(bytes);
    let mut certs = Vec::new();
    loop {
        let start = cursor.position() as usize;
        let Ok(cert) = Certificate::read_be(&mut cursor) else {
            return certs;
        };
        certs.push((cert, &bytes[start..cursor.position() as usize]));
    }
}

/// The cert in `pool` named by the last `-` part of `issuer`.
fn find_cert<'c, 'a>(
    pool: &'c [(Certificate, &'a [u8])],
    issuer: &[u8],
) -> Result<&'c (Certificate, &'a [u8])> {
    let issuer = c_str(issuer);
    let name = issuer.rsplit(|&b| b == b'-').next().unwrap_or(issuer);
    pool.iter()
        .find(|(cert, _)| c_str(&cert.name) == name)
        .ok_or_else(|| {
            anyhow!(
                "no {} certificate in the tmd or cetk",
                String::from_utf8_lossy(name)
            )
        })
}

fn c_str(field: &[u8]) -> &[u8] {
    &field[..field.iter().position(|&b| b == 0).unwrap_or(field.len())]
}

/// Checks the key derived for a ticketless title on its smallest content
/// with data, so a wrong key fails before any output exists.
fn check_derived_key(title: &Title, key: &[u8; 16], cancel: &CancelToken) -> Result<()> {
    let (content, (path, len)) = title
        .tmd
        .contents
        .iter()
        .zip(&title.contents)
        .filter(|(content, _)| content.size > 0)
        .min_by_key(|(content, _)| content.size)
        .ok_or_else(|| {
            anyhow!("the title has no ticket and no content to check the key derived from the title ID on")
        })?;
    if !content_matches(path, *len, content, key, cancel, &mut |_| Ok(()))? {
        bail!("the title has no ticket and the key derived from the title ID does not decrypt it");
    }
    Ok(())
}

/// A ticket for `tmd`'s title carrying `title_key` under the Wii common
/// key, fakesigned: the signature stays zero and the padding at 0x262 is
/// picked so the SHA-1 of the signed part starts with a zero byte, which
/// IOS's strncmp signature check accepts.
fn fakesigned_ticket(tmd: &WiiTmd, title_key: &[u8; 16]) -> Result<[u8; WII_TICKET_SIZE]> {
    let mut ticket = [0u8; WII_TICKET_SIZE];
    ticket[..4].copy_from_slice(&RSA_2048_SHA1.to_be_bytes());
    let issuer = b"Root-CA00000001-XS00000003";
    ticket[ISSUER.start..ISSUER.start + issuer.len()].copy_from_slice(issuer);
    let title_id = tmd.title_id.to_be_bytes();
    let mut iv = [0u8; 16];
    iv[..8].copy_from_slice(&title_id);
    let mut key = *title_key;
    let common = common_key(0)?.expect("index 0 is the Wii common key");
    aes128_cbc_encrypt_nopad(&common, &iv, &mut key).expect("a title key is one AES block");
    ticket[WII_TICKET_TITLE_KEY_OFFSET..WII_TICKET_TITLE_KEY_OFFSET + 16].copy_from_slice(&key);
    // Ticket ID, console ID and common key index (0, the Wii key) stay zero.
    ticket[WII_TICKET_TITLE_ID_OFFSET..WII_TICKET_TITLE_ID_OFFSET + 8].copy_from_slice(&title_id);
    ticket[0x1E4..0x1E6].copy_from_slice(&0xFFFFu16.to_be_bytes());
    ticket[0x1E6..0x1E8].copy_from_slice(&tmd.title_version.to_be_bytes());
    ticket[0x222..0x262].fill(0xFF);
    (0..=u16::MAX)
        .find(|padding| {
            ticket[0x262..0x264].copy_from_slice(&padding.to_be_bytes());
            Sha1::digest(&ticket[ISSUER.start..])[0] == 0
        })
        .ok_or_else(|| anyhow!("no padding fakesigns the ticket"))?;
    Ok(ticket)
}

/// Streams the `len` bytes of the file at `path` into `sink`, in chunks
/// with a cancel check before each, and returns whether the first `size`
/// bytes of `content` decrypt to the TMD SHA-1. Only the AES blocks that
/// hold those bytes decrypt; the rest of the file is slot padding.
fn content_matches(
    path: &Path,
    len: u64,
    content: &WiiTmdContent,
    key: &[u8; 16],
    cancel: &CancelToken,
    sink: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<bool> {
    let mut file = File::open(path)?;
    let mut left = len;
    let mut encrypted_left = content.size.next_multiple_of(16);
    let mut plain_left = content.size;
    let mut iv = [0u8; 16];
    iv[..2].copy_from_slice(&content.index.to_be_bytes());
    let mut hasher = Sha1::new();
    let buf_len = left.min(CHUNK) as usize;
    let (mut chunk_buf, mut plain_buf) = (vec![0u8; buf_len], vec![0u8; buf_len]);
    while left > 0 {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let chunk = &mut chunk_buf[..left.min(CHUNK) as usize];
        file.read_exact(chunk)?;
        sink(chunk)?;
        // Whole blocks: every chunk before the last is CHUNK long.
        let blocks = encrypted_left.min(chunk.len() as u64) as usize;
        if blocks > 0 {
            let plain = &mut plain_buf[..blocks];
            plain.copy_from_slice(&chunk[..blocks]);
            aes128_cbc_decrypt_nopad(key, &iv, plain).expect("chunks are whole AES blocks");
            iv.copy_from_slice(&chunk[blocks - 16..blocks]);
            let take = plain_left.min(blocks as u64) as usize;
            hasher.update(&plain[..take]);
            plain_left -= take as u64;
            encrypted_left -= blocks as u64;
        }
        left -= chunk.len() as u64;
    }
    Ok(<[u8; 20]>::from(hasher.finalize()) == content.hash)
}

/// Writes `bytes` and the zeros that end them on a section boundary.
fn write_padded(file: &mut File, bytes: &[u8]) -> std::io::Result<()> {
    file.write_all(bytes)?;
    pad(file, bytes.len() as u64)
}

/// Writes the zeros that take a section of `len` bytes to the boundary.
fn pad(file: &mut File, len: u64) -> std::io::Result<()> {
    let zeros = [0u8; WAD_ALIGN as usize];
    file.write_all(&zeros[..(len.next_multiple_of(WAD_ALIGN) - len) as usize])
}

#[cfg(all(test, feature = "embedded-keys"))]
mod tests {
    use super::*;
    use crate::nintendo::rvl::test_fixtures::{WiiTicketMode, write_wii_cdn_title};
    use crate::util::NoProgress;

    const TID: u64 = 0x0001_0001_5241_4241;

    fn convert(dir: &Path, output: &Path) -> Result<()> {
        cdn_to_wad(dir, output, false, &NoProgress, &CancelToken::new())
    }

    fn fixture_tmd() -> WiiTmd {
        let dir = tempfile::tempdir().unwrap();
        let title = write_wii_cdn_title(dir.path(), TID, WiiTicketMode::Ticket);
        WiiTmd::parse(&title.tmd).unwrap()
    }

    #[test]
    fn wad_names_take_the_bare_content_name_before_dot_app() {
        let tmd = fixture_tmd();
        let names = [
            "tmd",
            "cetk",
            "00000000",
            "00000000.app",
            "0000000a.app",
            "notes.txt",
        ];
        let picked = pick_nus_names(&names[..]).unwrap();
        let wad = wad_names(&names[..], &picked, &tmd).unwrap();
        assert_eq!(
            wad.into_iter().collect::<Vec<_>>(),
            ["00000000", "0000000a.app", "cetk", "tmd"]
        );
    }

    #[test]
    fn wad_names_are_none_without_a_listed_content() {
        let tmd = fixture_tmd();
        let names = ["tmd", "cetk", "00000001", "notes.txt"];
        let picked = pick_nus_names(&names[..]).unwrap();
        assert_eq!(wad_names(&names[..], &picked, &tmd), None);
    }

    #[test]
    fn wad_size_is_the_written_length() {
        for mode in [WiiTicketMode::Ticket, WiiTicketMode::NoTicketDerivedKey] {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("title");
            write_wii_cdn_title(&folder, TID, mode);
            let output = dir.path().join("title.wad");
            convert(&folder, &output).unwrap();
            assert_eq!(
                wad_size(&folder).unwrap(),
                std::fs::metadata(&output).unwrap().len()
            );
        }
    }

    #[test]
    fn a_content_file_goes_whole_into_its_slot_and_never_past_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("title");
        let title = write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
        // Content 0 lists 69 bytes: 80 encrypted, a 0x80 byte slot.
        let mut file = title.contents[0].encrypted.clone();
        file.resize(0x80, 0xEE);
        std::fs::write(folder.join("00000000"), &file).unwrap();
        let output = dir.path().join("title.wad");
        convert(&folder, &output).unwrap();
        let wad = std::fs::read(&output).unwrap();
        assert_eq!(wad.len() as u64, wad_size(&folder).unwrap());
        let data: usize = title
            .contents
            .iter()
            .map(|c| c.size.next_multiple_of(0x40))
            .sum();
        let data_at = wad.len() - data;
        assert_eq!(wad[data_at..data_at + 0x80], file);

        file.push(0xEE);
        std::fs::write(folder.join("00000000"), &file).unwrap();
        let output = dir.path().join("long.wad");
        let err = convert(&folder, &output).unwrap_err();
        assert!(
            format!("{err:#}").contains(
                "content 00000000 is 129 bytes but the TMD lists 69: the file holds more than the content"
            ),
            "{err:#}"
        );
        assert!(wad_size(&folder).is_err());
        assert!(!output.exists());
    }

    /// Lists content 3, the smallest, with size 0 and the SHA-1 of no
    /// bytes, and empties its file.
    fn empty_the_smallest_content(folder: &Path) {
        let mut tmd = std::fs::read(folder.join("tmd")).unwrap();
        let record = TMD_HEADER_SIZE + 2 * WII_TMD_CONTENT_RECORD_SIZE;
        assert_eq!(tmd[record..record + 4], 3u32.to_be_bytes());
        tmd[record + 8..record + 16].copy_from_slice(&0u64.to_be_bytes());
        tmd[record + 16..record + 36].copy_from_slice(&Sha1::digest(b""));
        std::fs::write(folder.join("tmd"), tmd).unwrap();
        std::fs::write(folder.join("00000003"), b"").unwrap();
    }

    #[test]
    fn the_derived_key_is_checked_on_the_smallest_content_with_data() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good");
        write_wii_cdn_title(&good, TID, WiiTicketMode::NoTicketDerivedKey);
        empty_the_smallest_content(&good);
        let output = dir.path().join("good.wad");
        convert(&good, &output).unwrap();
        assert_eq!(
            wad_size(&good).unwrap(),
            std::fs::metadata(&output).unwrap().len()
        );

        // The empty content hashes the same under any key.
        let wrong = dir.path().join("wrong");
        write_wii_cdn_title(&wrong, TID, WiiTicketMode::NoTicketOtherKey);
        empty_the_smallest_content(&wrong);
        let output = dir.path().join("wrong.wad");
        let err = convert(&wrong, &output).unwrap_err();
        assert!(
            format!("{err:#}").contains(
                "the title has no ticket and the key derived from the title ID does not decrypt it"
            ),
            "{err:#}"
        );
        assert!(!output.exists());
    }

    #[test]
    fn a_tmd_without_certs_fails_naming_the_cp_cert() {
        for mode in [WiiTicketMode::Ticket, WiiTicketMode::NoTicketDerivedKey] {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("title");
            let title = write_wii_cdn_title(&folder, TID, mode);
            std::fs::remove_file(folder.join("tmd")).unwrap();
            std::fs::write(folder.join("title.tmd"), &title.tmd).unwrap();
            let output = dir.path().join("title.wad");
            let err = convert(&folder, &output).unwrap_err();
            assert!(
                format!("{err:#}").contains("no CP00000004 certificate in the tmd or cetk"),
                "{err:#}"
            );
            assert!(wad_size(&folder).is_err());
            assert!(!output.exists());
        }
    }

    #[test]
    fn a_tmd_or_ticket_not_signed_rsa_2048_is_refused() {
        for file in ["tmd", "cetk"] {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("title");
            write_wii_cdn_title(&folder, TID, WiiTicketMode::Ticket);
            let path = folder.join(file);
            let mut bytes = std::fs::read(&path).unwrap();
            bytes[..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
            std::fs::write(&path, bytes).unwrap();
            let output = dir.path().join("title.wad");
            let err = convert(&folder, &output).unwrap_err();
            assert!(
                format!("{err:#}").contains("is not signed with RSA-2048"),
                "{err:#}"
            );
            assert!(!output.exists());
        }
        let dir = tempfile::tempdir().unwrap();
        write_wii_cdn_title(dir.path(), TID, WiiTicketMode::Ticket);
        let path = dir.path().join("tmd");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[..4].copy_from_slice(&0x0001_0002u32.to_be_bytes());
        std::fs::write(&path, bytes).unwrap();
        assert!(read_wii_tmd(&path).is_err());
    }
}

#[cfg(all(test, not(feature = "embedded-keys")))]
mod keyless_tests {
    use super::*;
    use crate::util::NoProgress;
    use crate::util::embedded_keys::NoEmbeddedKeys;

    const TID: u64 = 0x0001_0001_5241_4241;

    /// `len` zero bytes signed RSA-2048 by `issuer`.
    fn signed(len: usize, issuer: &str) -> Vec<u8> {
        let mut bytes = vec![0u8; len];
        bytes[..4].copy_from_slice(&RSA_2048_SHA1.to_be_bytes());
        bytes[ISSUER.start..ISSUER.start + issuer.len()].copy_from_slice(issuer.as_bytes());
        bytes
    }

    /// A 0x300 byte cert `name` with an RSA-2048 key.
    fn cert(issuer: &str, name: &str) -> Vec<u8> {
        let mut cert = signed(0x300, issuer);
        cert[0x180..0x184].copy_from_slice(&1u32.to_be_bytes());
        cert[0x184..0x184 + name.len()].copy_from_slice(name.as_bytes());
        cert
    }

    #[test]
    fn a_keyless_build_fails_with_no_embedded_keys_with_and_without_a_cetk() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("title");
        std::fs::create_dir(&folder).unwrap();
        let mut tmd = signed(
            TMD_HEADER_SIZE + WII_TMD_CONTENT_RECORD_SIZE,
            "Root-CA00000001-CP00000004",
        );
        tmd[0x18C..0x194].copy_from_slice(&TID.to_be_bytes());
        tmd[0x1DE..0x1E0].copy_from_slice(&1u16.to_be_bytes());
        tmd[0x1EC..0x1F4].copy_from_slice(&16u64.to_be_bytes());
        tmd.extend(cert("Root-CA00000001", "CP00000004"));
        tmd.extend(cert("Root", "CA00000001"));
        std::fs::write(folder.join("tmd"), tmd).unwrap();
        std::fs::write(folder.join("00000000"), [0u8; 16]).unwrap();
        let mut cetk = signed(WII_TICKET_SIZE, "Root-CA00000001-XS00000003");
        cetk[WII_TICKET_TITLE_ID_OFFSET..WII_TICKET_TITLE_ID_OFFSET + 8]
            .copy_from_slice(&TID.to_be_bytes());
        cetk.extend(cert("Root-CA00000001", "XS00000003"));
        let output = dir.path().join("title.wad");

        for with_cetk in [false, true] {
            if with_cetk {
                std::fs::write(folder.join("cetk"), &cetk).unwrap();
            }
            let err =
                cdn_to_wad(&folder, &output, false, &NoProgress, &CancelToken::new()).unwrap_err();
            assert!(
                err.chain().any(|cause| cause.is::<NoEmbeddedKeys>()),
                "{err:#}"
            );
            assert_eq!(
                format!("{err:#}").contains(
                    "the title has no ticket and no embedded keys to derive its title key"
                ),
                !with_cetk,
                "{err:#}"
            );
            assert!(!output.exists());
        }
    }
}
