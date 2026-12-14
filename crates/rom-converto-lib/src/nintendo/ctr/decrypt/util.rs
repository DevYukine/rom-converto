use byteorder::{BigEndian, ByteOrder};
use std::io::{Read, Seek, SeekFrom};

use crate::util::aes::aes128_cbc_decrypt_nopad;
use crate::util::positional_reader::seek_target;

use crate::nintendo::ctr::constants::{
    TICKET_COMMON_KEY_IDX_OFFSET, TICKET_SIG_BODY_OFFSET, TICKET_TITLE_ID_OFFSET,
    TICKET_TITLE_KEY_OFFSET, common_key,
};
use crate::nintendo::ctr::error::{NintendoCTRError, NintendoCTRResult};
use crate::nintendo::ctr::models::ticket::Ticket;

pub fn gen_iv(cidx: u16) -> [u8; 16] {
    let mut iv: [u8; 16] = [0; 16];
    BigEndian::write_u16(&mut iv[0..2], cidx);

    iv
}

pub fn cbc_decrypt(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) -> anyhow::Result<()> {
    aes128_cbc_decrypt_nopad(key, iv, data).map_err(|e| anyhow::anyhow!(e))
}

/// Decrypts an encrypted title key with the common key at `common_key_index`,
/// using the big-endian title id (zero-padded to 16 bytes) as the CBC IV.
pub fn decrypt_title_key(
    common_key_index: usize,
    title_id_be: &[u8; 8],
    mut key: [u8; 16],
) -> NintendoCTRResult<[u8; 16]> {
    let common_key = common_key(common_key_index)
        .ok_or(NintendoCTRError::TicketCommonKeyIndex(common_key_index))??;
    let mut iv = [0u8; 16];
    iv[..8].copy_from_slice(title_id_be);
    cbc_decrypt(&common_key, &iv, &mut key).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(key)
}

/// Decrypts a parsed ticket's title key.
pub fn derive_title_key(ticket: &Ticket) -> NintendoCTRResult<[u8; 16]> {
    let td = &ticket.ticket_data;
    let key: [u8; 16] = td
        .title_key
        .as_slice()
        .try_into()
        .map_err(|_| NintendoCTRError::TicketTitleKeyLength(td.title_key.len()))?;
    decrypt_title_key(
        td.common_key_index as usize,
        &td.title_id.to_be_bytes(),
        key,
    )
}

/// `ticket_offset` is the absolute byte offset of the ticket section
/// in the source file.
pub fn derive_title_key_from_ticket<R: Read + Seek>(
    reader: &mut R,
    ticket_offset: u64,
) -> anyhow::Result<[u8; 16]> {
    let sig_body = ticket_offset + TICKET_SIG_BODY_OFFSET;

    reader.seek(SeekFrom::Start(sig_body + TICKET_TITLE_KEY_OFFSET))?;
    let mut enckey = [0u8; 16];
    reader.read_exact(&mut enckey)?;

    reader.seek(SeekFrom::Start(sig_body + TICKET_TITLE_ID_OFFSET))?;
    let mut title_id = [0u8; 8];
    reader.read_exact(&mut title_id)?;

    reader.seek(SeekFrom::Start(sig_body + TICKET_COMMON_KEY_IDX_OFFSET))?;
    let mut cmnkey_idx = [0u8; 1];
    reader.read_exact(&mut cmnkey_idx)?;

    Ok(decrypt_title_key(
        cmnkey_idx[0] as usize,
        &title_id,
        enckey,
    )?)
}

/// `Read + Seek` view of one CIA or CDN content: the `len` bytes at `start`
/// in `inner`. With a title key, each read undoes the content's AES-CBC
/// layer, taking the IV from the ciphertext block before the read, so any
/// offset decrypts without the bytes before it.
pub(crate) struct ContentReader<R> {
    inner: R,
    start: u64,
    len: u64,
    title_key: Option<[u8; 16]>,
    first_iv: [u8; 16],
    position: u64,
}

impl<R: Read + Seek> ContentReader<R> {
    /// Creates a reader over the content with index `content_index`.
    pub(crate) fn new(
        inner: R,
        start: u64,
        len: u64,
        title_key: Option<[u8; 16]>,
        content_index: u16,
    ) -> Self {
        Self {
            inner,
            start,
            len,
            title_key,
            first_iv: gen_iv(content_index),
            position: 0,
        }
    }
}

impl<R: Read + Seek> Read for ContentReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (buf.len() as u64).min(self.len.saturating_sub(self.position)) as usize;
        if n == 0 {
            return Ok(0);
        }
        let Some(key) = &self.title_key else {
            self.inner
                .seek(SeekFrom::Start(self.start + self.position))?;
            self.inner.read_exact(&mut buf[..n])?;
            self.position += n as u64;
            return Ok(n);
        };
        let block_start = self.position & !15;
        let block_end = (self.position + n as u64).next_multiple_of(16);
        let mut iv = self.first_iv;
        if block_start == 0 {
            self.inner.seek(SeekFrom::Start(self.start))?;
        } else {
            self.inner
                .seek(SeekFrom::Start(self.start + block_start - 16))?;
            self.inner.read_exact(&mut iv)?;
        }
        let mut blocks = vec![0u8; (block_end - block_start) as usize];
        self.inner.read_exact(&mut blocks)?;
        cbc_decrypt(key, &iv, &mut blocks).map_err(std::io::Error::other)?;
        let skip = (self.position - block_start) as usize;
        buf[..n].copy_from_slice(&blocks[skip..skip + n]);
        self.position += n as u64;
        Ok(n)
    }
}

impl<R> Seek for ContentReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.position = seek_target(self.position, self.len, pos)?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gen_iv_zero() {
        assert_eq!(gen_iv(0), [0u8; 16]);
    }

    #[test]
    fn gen_iv_one() {
        let iv = gen_iv(1);
        assert_eq!(iv[0], 0x00);
        assert_eq!(iv[1], 0x01);
        assert!(iv[2..].iter().all(|&b| b == 0));
    }

    #[test]
    fn gen_iv_high_byte() {
        let iv = gen_iv(0xFF00);
        assert_eq!(iv[0], 0xFF);
        assert_eq!(iv[1], 0x00);
        assert!(iv[2..].iter().all(|&b| b == 0));
    }

    #[test]
    fn content_reader_decrypts_any_range_of_a_content() {
        use aes::Aes128;
        use block_padding::NoPadding;
        use cbc::cipher::{BlockModeEncrypt, KeyIvInit};
        use std::io::Cursor;

        let key = [0x5A; 16];
        let plain: Vec<u8> = (0..0x400u32).map(|i| (i % 251) as u8).collect();
        let mut cipher = plain.clone();
        cbc::Encryptor::<Aes128>::new_from_slices(&key, &gen_iv(3))
            .unwrap()
            .encrypt_padded::<NoPadding>(&mut cipher, plain.len())
            .unwrap();
        let mut file = vec![0xEE; 0x40];
        file.extend_from_slice(&cipher);
        file.extend_from_slice(&[0xEE; 0x40]);

        let mut reader = ContentReader::new(Cursor::new(file), 0x40, 0x400, Some(key), 3);
        for (at, len) in [(0, 0x200), (0x23, 40), (0x3F0, 0x10), (0x3F8, 0x20)] {
            reader.seek(SeekFrom::Start(at)).unwrap();
            let mut buf = vec![0; len];
            let n = reader.read(&mut buf).unwrap();
            let end = (at as usize + len).min(plain.len());
            assert_eq!(&buf[..n], &plain[at as usize..end], "{at:#x}");
        }
        assert_eq!(reader.seek(SeekFrom::End(0)).unwrap(), 0x400);
    }

    #[test]
    fn gen_iv_max() {
        let iv = gen_iv(0xFFFF);
        assert_eq!(iv[0], 0xFF);
        assert_eq!(iv[1], 0xFF);
        assert!(iv[2..].iter().all(|&b| b == 0));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn title_key_round_trip_through_ticket() {
        use crate::nintendo::ctr::constants::{
            CTR_COMMON_KEYS_HEX, TICKET_COMMON_KEY_IDX_OFFSET, TICKET_SIG_BODY_OFFSET,
            TICKET_TITLE_ID_OFFSET, TICKET_TITLE_KEY_OFFSET,
        };
        use aes::cipher::{BlockModeEncrypt, KeyIvInit};
        use std::io::Cursor;

        let plaintext_title_key = [0xA5u8; 16];
        let title_id_bytes: [u8; 8] = [0x00, 0x04, 0x00, 0x00, 0x00, 0x12, 0x56, 0x00];
        let common_key_idx: u8 = 0;

        let mut iv = [0u8; 16];
        iv[..8].copy_from_slice(&title_id_bytes);
        let mut enc_title_key = plaintext_title_key;
        type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
        let mut enc = Aes128CbcEnc::new_from_slices(
            &CTR_COMMON_KEYS_HEX.unwrap()[common_key_idx as usize],
            &iv,
        )
        .unwrap();
        for block in enc_title_key.chunks_mut(16) {
            let array_block = <&mut aes::cipher::array::Array<_, _>>::try_from(block)
                .expect("chunk is exactly one AES block");
            enc.encrypt_block(array_block);
        }

        let ticket_offset = 0x100u64;
        let total = (TICKET_SIG_BODY_OFFSET + TICKET_COMMON_KEY_IDX_OFFSET + 1) as usize
            + ticket_offset as usize;
        let mut buf = vec![0u8; total + 0x100];

        let sig_body = ticket_offset + TICKET_SIG_BODY_OFFSET;
        let key_at = (sig_body + TICKET_TITLE_KEY_OFFSET) as usize;
        buf[key_at..key_at + 16].copy_from_slice(&enc_title_key);
        let tid_at = (sig_body + TICKET_TITLE_ID_OFFSET) as usize;
        buf[tid_at..tid_at + 8].copy_from_slice(&title_id_bytes);
        let cmnidx_at = (sig_body + TICKET_COMMON_KEY_IDX_OFFSET) as usize;
        buf[cmnidx_at] = common_key_idx;

        let mut cursor = Cursor::new(buf);
        let recovered = derive_title_key_from_ticket(&mut cursor, ticket_offset).unwrap();
        assert_eq!(recovered, plaintext_title_key);
    }
}
