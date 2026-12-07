//! Nintendo DS secure-area crypto: turn the KEY1-encrypted 2 KiB block at
//! `0x4000` into plaintext, or put it back.
//!
//! Only the first 0x800 bytes of the secure-area window are encrypted; the
//! rest of the ROM is copied byte-for-byte. The key comes from the header
//! id code plus the embedded KEY1 table (see [`embedded_keys`]), so no key
//! file is ever needed.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use log::info;

use crate::disc::cd::IO_BUFFER_SIZE;
use crate::util::bytes::u32_le;
use crate::util::embedded_keys::EmbeddedKey;
use crate::util::{BYTES_PER_MB, CancelToken, Cancelled, ProgressReporter, run_scratch_write};

pub mod embedded_keys;
pub mod error;
pub mod info;
pub mod key1;

#[cfg(test)]
pub(crate) mod test_fixtures;

pub use error::{NtrError, NtrResult};
pub use key1::Key1;

/// Bytes in the cartridge header.
pub const HEADER_SIZE: usize = 0x200;

/// File offset of the secure-area window.
pub const SECURE_AREA_OFFSET: usize = 0x4000;

/// End of the secure-area window. An ARM9 `rom_offset` at or past this
/// means the title has no secure area.
pub const SECURE_AREA_END: usize = 0x8000;

/// Bytes of the secure area that KEY1 covers.
pub const SECURE_BLOCK_LEN: usize = 0x800;

/// Byte-wise key-code wrap the secure area uses.
const KEYCODE_MODULO: usize = 8;

/// Check value the first block decrypts to.
const SECURE_AREA_ID: &[u8; 8] = b"encryObj";

/// The decrypted value left at `0x4000` by the reference implementation: two
/// `0xE7FFDEFF` words, an undefined-instruction pair that doubles as the
/// "already decrypted" marker.
const DECRYPTED_MARKER: &[u8; 8] = &[0xFF, 0xDE, 0xFF, 0xE7, 0xFF, 0xDE, 0xFF, 0xE7];

/// Decrypted first blocks of the retail carts mastered with a nonstandard
/// secure-area id instead of `encryObj`, as the two little-endian words
/// [`load_block`] reads. The DS library is closed, so this list is too.
const NONSTANDARD_IDS: [[u32; 2]; 5] = [
    [0xD0D4_8B67, 0x3939_2F23], // Dragon Quest V (Europe)
    [0x014A_191A, 0xA5C4_70B9], // Dragon Quest V (USA)
    [0x7829_BC8D, 0x9968_EF44], // Dragon Quest V (Japan)
    [0xC4A1_5AB8, 0xD2E6_67C8], // Prince of Persia (Europe)
    [0xD5E9_7D20, 0x21B2_A159], // Prince of Persia (USA)
];

/// Whether a ROM's secure area holds plaintext or KEY1 ciphertext.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecureAreaState {
    /// The secure area is plaintext.
    Decrypted,
    /// The secure area is KEY1 ciphertext.
    Encrypted,
}

/// Classifies a ROM's secure area from its header and the first 0x800
/// bytes of the secure-area window.
///
/// Known nonstandard ids from [`NONSTANDARD_IDS`] count like `encryObj`.
///
/// # Errors
///
/// [`NtrError::NoSecureArea`] when the ARM9 code sits outside the
/// secure-area window or the window is blank,
/// [`NtrError::SecureAreaCorrupt`] when it is neither plaintext nor
/// decryptable with the key derived from the header id code, and
/// [`NtrError::NoEmbeddedKeys`] when it is not plaintext and the build has
/// no KEY1 table.
pub fn detect_state(
    header: &[u8; HEADER_SIZE],
    secure: &[u8; SECURE_BLOCK_LEN],
) -> NtrResult<SecureAreaState> {
    let arm9_rom_offset = u32_le(header, 0x20) as usize;
    if !(SECURE_AREA_OFFSET..SECURE_AREA_END).contains(&arm9_rom_offset) {
        return Err(NtrError::NoSecureArea);
    }

    if is_decrypted_head(&secure[..8]) {
        return Ok(SecureAreaState::Decrypted);
    }

    if secure.iter().all(|&b| b == 0x00) || secure.iter().all(|&b| b == 0xFF) {
        return Err(NtrError::NoSecureArea);
    }

    let idcode = u32_le(header, 0x0C);
    let mut block = load_block(secure, 0);
    Key1::new(idcode, 2, KEYCODE_MODULO)?.decrypt_block(&mut block);
    Key1::new(idcode, 3, KEYCODE_MODULO)?.decrypt_block(&mut block);
    if (block[0].to_le_bytes() == SECURE_AREA_ID[..4]
        && block[1].to_le_bytes() == SECURE_AREA_ID[4..])
        || NONSTANDARD_IDS.contains(&block)
    {
        return Ok(SecureAreaState::Encrypted);
    }
    Err(NtrError::SecureAreaCorrupt)
}

/// Whether the first 8 bytes of the secure area are plaintext: the
/// decrypted marker, a plain `encryObj`, or a known nonstandard id.
fn is_decrypted_head(head: &[u8]) -> bool {
    head == DECRYPTED_MARKER
        || head == SECURE_AREA_ID
        || NONSTANDARD_IDS.contains(&[u32_le(head, 0), u32_le(head, 4)])
}

/// Encrypts or decrypts the KEY1-covered secure-area block in place.
///
/// The first 64-bit block is crypted twice, at level 2 over level 3, and
/// carries [`SECURE_AREA_ID`] as the check value while encrypted; the
/// remaining 0x7F8 bytes use level 3 only. Decryption swaps a decrypted
/// [`SECURE_AREA_ID`] for [`DECRYPTED_MARKER`], and encryption swaps
/// [`DECRYPTED_MARKER`] back, as in the reference implementation. Any other
/// first block, such as a nonstandard id, passes through both directions
/// unchanged so the round trip stays lossless.
///
/// # Errors
///
/// Returns [`crate::util::embedded_keys::NoEmbeddedKeys`] in a build
/// without the `embedded-keys` feature.
pub fn crypt_secure_area(
    buf: &mut [u8; SECURE_BLOCK_LEN],
    idcode: u32,
    encrypt: bool,
) -> EmbeddedKey<()> {
    let key2 = Key1::new(idcode, 2, KEYCODE_MODULO)?;
    let key3 = Key1::new(idcode, 3, KEYCODE_MODULO)?;

    if encrypt {
        for offset in (8..SECURE_BLOCK_LEN).step_by(8) {
            let mut block = load_block(buf, offset);
            key3.encrypt_block(&mut block);
            store_block(buf, offset, block);
        }
        if buf[..8] == *DECRYPTED_MARKER {
            buf[..8].copy_from_slice(SECURE_AREA_ID);
        }
        let mut block = load_block(buf, 0);
        key3.encrypt_block(&mut block);
        key2.encrypt_block(&mut block);
        store_block(buf, 0, block);
    } else {
        let mut block = load_block(buf, 0);
        key2.decrypt_block(&mut block);
        key3.decrypt_block(&mut block);
        store_block(buf, 0, block);
        if buf[..8] == *SECURE_AREA_ID {
            buf[..8].copy_from_slice(DECRYPTED_MARKER);
        }
        for offset in (8..SECURE_BLOCK_LEN).step_by(8) {
            let mut block = load_block(buf, offset);
            key3.decrypt_block(&mut block);
            store_block(buf, offset, block);
        }
    }
    Ok(())
}

/// Default output path for an NDS encrypt: `.encrypted` before the extension.
pub fn derive_encrypted_path(input: &Path) -> PathBuf {
    crate::util::with_tag(input, "encrypted")
}

/// Default output path for an NDS decrypt: `.decrypted` before the extension.
pub fn derive_decrypted_path(input: &Path) -> PathBuf {
    crate::util::with_tag(input, "decrypted")
}

/// Encrypts a ROM's secure area, copying the rest of the file unchanged.
pub async fn encrypt_ntr_rom(
    progress: &dyn ProgressReporter,
    input_path: PathBuf,
    output_path: PathBuf,
    force: bool,
    cancel: CancelToken,
) -> NtrResult<()> {
    crypt_ntr_rom(progress, input_path, output_path, force, cancel, true).await
}

/// Decrypts a ROM's secure area, copying the rest of the file unchanged.
pub async fn decrypt_ntr_rom(
    progress: &dyn ProgressReporter,
    input_path: PathBuf,
    output_path: PathBuf,
    force: bool,
    cancel: CancelToken,
) -> NtrResult<()> {
    crypt_ntr_rom(progress, input_path, output_path, force, cancel, false).await
}

async fn crypt_ntr_rom(
    progress: &dyn ProgressReporter,
    input_path: PathBuf,
    output_path: PathBuf,
    force: bool,
    cancel: CancelToken,
    encrypt: bool,
) -> NtrResult<()> {
    let preexisting = tokio::fs::metadata(&output_path).await.is_ok();
    if preexisting && !force {
        return Err(NtrError::OutputAlreadyExists);
    }

    let input_size = tokio::fs::metadata(&input_path).await?.len();
    if input_size < (SECURE_AREA_OFFSET + SECURE_BLOCK_LEN) as u64 {
        return Err(NtrError::TooSmall);
    }

    let peek_path = input_path.clone();
    let secure = tokio::task::spawn_blocking(move || -> NtrResult<[u8; SECURE_BLOCK_LEN]> {
        let mut file = std::fs::File::open(&peek_path)?;
        let mut header = [0u8; HEADER_SIZE];
        file.read_exact(&mut header)?;
        file.seek(SeekFrom::Start(SECURE_AREA_OFFSET as u64))?;
        let mut secure = [0u8; SECURE_BLOCK_LEN];
        file.read_exact(&mut secure)?;

        match (detect_state(&header, &secure)?, encrypt) {
            (SecureAreaState::Encrypted, true) => return Err(NtrError::AlreadyEncrypted),
            (SecureAreaState::Decrypted, false) => return Err(NtrError::AlreadyDecrypted),
            _ => {}
        }
        crypt_secure_area(&mut secure, u32_le(&header, 0x0C), encrypt)?;
        Ok(secure)
    })
    .await??;

    let total_mb = input_size as f64 / BYTES_PER_MB;
    let verb = if encrypt { "Encrypting" } else { "Decrypting" };
    progress.start(
        input_size,
        &format!("{verb} NDS secure area (~{total_mb:.2} MB)"),
    );

    let input_owned = input_path.clone();
    run_scratch_write(
        &output_path,
        force,
        progress,
        &cancel,
        move |out_file, bytes_done, cancel| -> NtrResult<()> {
            let in_file = std::fs::File::open(&input_owned)?;
            let mut reader = std::io::BufReader::with_capacity(IO_BUFFER_SIZE, in_file);
            let mut writer = std::io::BufWriter::with_capacity(IO_BUFFER_SIZE, out_file);

            let mut chunk = vec![0u8; IO_BUFFER_SIZE];
            loop {
                if cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                let read = reader.read(&mut chunk)?;
                if read == 0 {
                    break;
                }
                writer.write_all(&chunk[..read])?;
                bytes_done.fetch_add(read as u64, Ordering::Relaxed);
            }

            let mut out = writer.into_inner().map_err(|err| err.into_error())?;
            out.seek(SeekFrom::Start(SECURE_AREA_OFFSET as u64))?;
            out.write_all(&secure)?;
            out.flush()?;
            Ok(())
        },
    )
    .await?;

    info!(
        "{} NDS secure area: {:.2} MB from {}",
        if encrypt { "Encrypted" } else { "Decrypted" },
        total_mb,
        input_path.display()
    );
    Ok(())
}

fn load_block(buf: &[u8; SECURE_BLOCK_LEN], offset: usize) -> [u32; 2] {
    [u32_le(buf, offset), u32_le(buf, offset + 4)]
}

fn store_block(buf: &mut [u8; SECURE_BLOCK_LEN], offset: usize, block: [u32; 2]) {
    buf[offset..offset + 4].copy_from_slice(&block[0].to_le_bytes());
    buf[offset + 4..offset + 8].copy_from_slice(&block[1].to_le_bytes());
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "embedded-keys")]
    use super::test_fixtures::{DQ5_USA_ID, nonstandard_ntr};
    use super::test_fixtures::{SYNTH_IDCODE, synth_ntr};
    use super::*;
    #[cfg(feature = "embedded-keys")]
    use crate::nintendo::ntr::info::crc16;
    use crate::util::NoProgress;

    fn parts(rom: &[u8]) -> ([u8; HEADER_SIZE], [u8; SECURE_BLOCK_LEN]) {
        let mut header = [0u8; HEADER_SIZE];
        header.copy_from_slice(&rom[..HEADER_SIZE]);
        let mut secure = [0u8; SECURE_BLOCK_LEN];
        secure.copy_from_slice(&rom[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + SECURE_BLOCK_LEN]);
        (header, secure)
    }

    fn state(rom: &[u8]) -> NtrResult<SecureAreaState> {
        let (header, secure) = parts(rom);
        detect_state(&header, &secure)
    }

    #[cfg(feature = "embedded-keys")]
    fn idcode() -> u32 {
        u32::from_le_bytes(SYNTH_IDCODE)
    }

    #[test]
    fn fresh_synth_reads_as_decrypted() {
        let rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        assert_eq!(state(&rom).expect("detects"), SecureAreaState::Decrypted);
    }

    #[test]
    fn plain_encryobj_head_reads_as_decrypted() {
        let mut rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        rom[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + 8].copy_from_slice(SECURE_AREA_ID);
        assert_eq!(state(&rom).expect("detects"), SecureAreaState::Decrypted);
    }

    #[test]
    fn known_ids_match_their_stored_bytes() {
        assert!(is_decrypted_head(&[
            0x67, 0x8B, 0xD4, 0xD0, 0x23, 0x2F, 0x39, 0x39
        ]));
        assert!(!is_decrypted_head(&[
            0xD0, 0xD4, 0x8B, 0x67, 0x39, 0x39, 0x2F, 0x23
        ]));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn secure_area_round_trips() {
        let rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        let (_, plain) = parts(&rom);

        let mut block = plain;
        crypt_secure_area(&mut block, idcode(), true).unwrap();
        assert_ne!(block, plain);

        let mut encrypted_rom = rom.clone();
        encrypted_rom[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + SECURE_BLOCK_LEN]
            .copy_from_slice(&block);
        assert_eq!(
            state(&encrypted_rom).expect("detects"),
            SecureAreaState::Encrypted
        );

        crypt_secure_area(&mut block, idcode(), false).unwrap();
        assert_eq!(block, plain);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn plain_encryobj_head_encrypts_like_the_marker() {
        let marked = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        let mut encryobj = marked.clone();
        encryobj[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + 8].copy_from_slice(SECURE_AREA_ID);

        let (_, mut from_marker) = parts(&marked);
        let (_, mut from_encryobj) = parts(&encryobj);
        crypt_secure_area(&mut from_marker, idcode(), true).unwrap();
        crypt_secure_area(&mut from_encryobj, idcode(), true).unwrap();
        assert_eq!(from_marker, from_encryobj);
    }

    #[test]
    fn arm9_offset_past_window_has_no_secure_area() {
        let rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_END as u32);
        assert!(matches!(state(&rom), Err(NtrError::NoSecureArea)));
    }

    #[test]
    fn blank_secure_area_has_no_secure_area() {
        let mut rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        rom[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + SECURE_BLOCK_LEN].fill(0xFF);
        assert!(matches!(state(&rom), Err(NtrError::NoSecureArea)));
    }

    #[test]
    fn all_zero_secure_area_has_no_secure_area() {
        let mut rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        rom[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + SECURE_BLOCK_LEN].fill(0x00);
        assert!(matches!(state(&rom), Err(NtrError::NoSecureArea)));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn garbage_secure_area_is_corrupt() {
        let mut rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        rom[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + 8].copy_from_slice(b"garbage!");
        assert!(matches!(state(&rom), Err(NtrError::SecureAreaCorrupt)));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn known_nonstandard_id_is_classified_in_both_states() {
        let (enc, dec) = nonstandard_ntr(DQ5_USA_ID);
        let head = &dec[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + 8];
        assert_ne!(head, DECRYPTED_MARKER);
        assert_ne!(head, SECURE_AREA_ID);
        assert_eq!(state(&enc).expect("detects"), SecureAreaState::Encrypted);
        assert_eq!(state(&dec).expect("detects"), SecureAreaState::Decrypted);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn every_known_nonstandard_id_round_trips() {
        for id in NONSTANDARD_IDS {
            let (enc, dec) = nonstandard_ntr(id);
            assert_eq!(state(&enc).expect("detects"), SecureAreaState::Encrypted);
            assert_eq!(state(&dec).expect("detects"), SecureAreaState::Decrypted);

            let (_, enc_secure) = parts(&enc);
            let (_, dec_secure) = parts(&dec);
            let mut block = enc_secure;
            crypt_secure_area(&mut block, idcode(), false).unwrap();
            assert_eq!(block, dec_secure);
            crypt_secure_area(&mut block, idcode(), true).unwrap();
            assert_eq!(block, enc_secure);
        }
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn plaintext_window_with_matching_crc_is_corrupt() {
        let mut rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        rom[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + 8].copy_from_slice(b"garbage!");
        let crc = crc16(&rom[SECURE_AREA_OFFSET..SECURE_AREA_END]);
        rom[0x6C..0x6E].copy_from_slice(&crc.to_le_bytes());
        assert!(matches!(state(&rom), Err(NtrError::SecureAreaCorrupt)));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn key1_block_round_trips_at_both_levels() {
        let plain = [0x0123_4567u32, 0x89AB_CDEFu32];
        let mut level2 = plain;
        let mut level3 = plain;
        let key2 = Key1::new(idcode(), 2, KEYCODE_MODULO).unwrap();
        let key3 = Key1::new(idcode(), 3, KEYCODE_MODULO).unwrap();

        key2.encrypt_block(&mut level2);
        key3.encrypt_block(&mut level3);
        assert_ne!(level2, plain);
        assert_ne!(level2, level3);

        key2.decrypt_block(&mut level2);
        key3.decrypt_block(&mut level3);
        assert_eq!(level2, plain);
        assert_eq!(level3, plain);
    }

    async fn write_rom(dir: &Path, name: &str, rom: &[u8]) -> PathBuf {
        let path = dir.join(name);
        tokio::fs::write(&path, rom).await.expect("writes rom");
        path
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn file_round_trip_restores_every_byte() {
        let dir = tempfile::tempdir().expect("tempdir");
        let rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        let input = write_rom(dir.path(), "game.nds", &rom).await;

        let encrypted = derive_encrypted_path(&input);
        encrypt_ntr_rom(
            &NoProgress,
            input.clone(),
            encrypted.clone(),
            false,
            CancelToken::new(),
        )
        .await
        .expect("encrypts");

        let encrypted_rom = tokio::fs::read(&encrypted).await.expect("reads");
        assert_eq!(
            state(&encrypted_rom).expect("detects"),
            SecureAreaState::Encrypted
        );

        let decrypted = derive_decrypted_path(&encrypted);
        decrypt_ntr_rom(
            &NoProgress,
            encrypted.clone(),
            decrypted.clone(),
            false,
            CancelToken::new(),
        )
        .await
        .expect("decrypts");

        assert_eq!(tokio::fs::read(&decrypted).await.expect("reads"), rom);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn nonstandard_file_round_trip_restores_every_byte() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (enc, dec) = nonstandard_ntr(DQ5_USA_ID);
        let encrypted = write_rom(dir.path(), "game.nds", &enc).await;

        let err = encrypt_ntr_rom(
            &NoProgress,
            encrypted.clone(),
            dir.path().join("out.nds"),
            false,
            CancelToken::new(),
        )
        .await
        .expect_err("rejects");
        assert!(matches!(err, NtrError::AlreadyEncrypted));

        let decrypted = derive_decrypted_path(&encrypted);
        decrypt_ntr_rom(
            &NoProgress,
            encrypted.clone(),
            decrypted.clone(),
            false,
            CancelToken::new(),
        )
        .await
        .expect("decrypts");
        assert_eq!(tokio::fs::read(&decrypted).await.expect("reads"), dec);

        let err = decrypt_ntr_rom(
            &NoProgress,
            decrypted.clone(),
            dir.path().join("twice.nds"),
            false,
            CancelToken::new(),
        )
        .await
        .expect_err("rejects");
        assert!(matches!(err, NtrError::AlreadyDecrypted));

        let reencrypted = derive_encrypted_path(&decrypted);
        encrypt_ntr_rom(
            &NoProgress,
            decrypted.clone(),
            reencrypted.clone(),
            false,
            CancelToken::new(),
        )
        .await
        .expect("encrypts");
        assert_eq!(tokio::fs::read(&reencrypted).await.expect("reads"), enc);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn file_round_trip_from_encrypted_restores_every_byte() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        let (_, mut secure) = parts(&rom);
        crypt_secure_area(&mut secure, idcode(), true).unwrap();
        rom[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + SECURE_BLOCK_LEN].copy_from_slice(&secure);
        let input = write_rom(dir.path(), "game.nds", &rom).await;

        let decrypted = derive_decrypted_path(&input);
        decrypt_ntr_rom(
            &NoProgress,
            input.clone(),
            decrypted.clone(),
            false,
            CancelToken::new(),
        )
        .await
        .expect("decrypts");

        let encrypted = derive_encrypted_path(&decrypted);
        encrypt_ntr_rom(
            &NoProgress,
            decrypted.clone(),
            encrypted.clone(),
            false,
            CancelToken::new(),
        )
        .await
        .expect("encrypts");

        assert_eq!(tokio::fs::read(&encrypted).await.expect("reads"), rom);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn encrypting_an_encrypted_rom_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        let (_, mut secure) = parts(&rom);
        crypt_secure_area(&mut secure, idcode(), true).unwrap();
        rom[SECURE_AREA_OFFSET..SECURE_AREA_OFFSET + SECURE_BLOCK_LEN].copy_from_slice(&secure);
        let input = write_rom(dir.path(), "game.nds", &rom).await;

        let err = encrypt_ntr_rom(
            &NoProgress,
            input.clone(),
            dir.path().join("out.nds"),
            false,
            CancelToken::new(),
        )
        .await
        .expect_err("rejects");
        assert!(matches!(err, NtrError::AlreadyEncrypted));
    }

    #[tokio::test]
    async fn decrypting_a_decrypted_rom_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        let input = write_rom(dir.path(), "game.nds", &rom).await;

        let err = decrypt_ntr_rom(
            &NoProgress,
            input.clone(),
            dir.path().join("out.nds"),
            false,
            CancelToken::new(),
        )
        .await
        .expect_err("rejects");
        assert!(matches!(err, NtrError::AlreadyDecrypted));
    }

    #[cfg(feature = "embedded-keys")]
    /// Locks the port to the reference implementation. The expected digest comes
    /// from running a direct transcription of upstream `encryption.cpp`'s
    /// `encrypt_arm9` over the same fixture, so a drift in the key schedule fails
    /// here rather than silently producing ROMs no DS will boot.
    #[test]
    fn encrypted_block_matches_ndstool() {
        use sha2::{Digest, Sha256};

        let rom = synth_ntr(SYNTH_IDCODE, SECURE_AREA_OFFSET as u32);
        let (_, mut secure) = parts(&rom);
        crypt_secure_area(&mut secure, idcode(), true).unwrap();
        assert_eq!(
            hex::encode(Sha256::digest(secure)),
            "86d31bc47af8118fc8fa92b7b7a3156dccc211fbb875a3c7b63ec8a307c83082"
        );
    }

    #[test]
    fn derived_paths_tag_before_the_extension() {
        assert_eq!(
            derive_encrypted_path(Path::new("/roms/Game.nds")),
            PathBuf::from("/roms/Game.encrypted.nds")
        );
        assert_eq!(
            derive_decrypted_path(Path::new("/roms/Game.nds")),
            PathBuf::from("/roms/Game.decrypted.nds")
        );
    }
}
