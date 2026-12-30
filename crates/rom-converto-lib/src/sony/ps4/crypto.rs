//! PS4 `.pkg` key derivation.
//!
//! The package stores its entry keys RSA encrypted. Entry key 3 decrypts the
//! entries flagged with key index 3, the PFS image key among them. A
//! fake-signed package encrypts that image key with a published RSA key, so
//! its file system opens without a console. That RSA key is embedded with the
//! `embedded-keys` feature. The one that wraps entry key 3 belongs to the
//! console, so it only ever comes from a key file.

use hmac::{Hmac, KeyInit, Mac};
use rsa::hazmat::rsa_decrypt;
use rsa::rand_core::CryptoRng;
use rsa::{BoxedUint, PrivateKey};
use sha2::{Digest, Sha256};

use super::error::{Ps4Error, Ps4Result};
use crate::keys::console::{ConsoleKey, key};
use crate::util::aes::aes128_cbc_decrypt_nopad;
use crate::util::embedded_keys::{EmbeddedKey, NoEmbeddedKeys, embedded_key};

/// Size of an RSA-2048 block, and of the two primes of its key together.
pub(super) const RSA_LEN: usize = 256;
const RSA_EXPONENT: u32 = 65537;

/// Primes `p` and `q` of the RSA key that wraps the PFS image key of a
/// fake-signed package.
pub(crate) const PKG_IMAGE_KEY: EmbeddedKey<[u8; 256]> = embedded_key!([
    0xfe, 0xf6, 0xbf, 0x1d, 0x69, 0xab, 0x16, 0x25, 0x08, 0x47, 0x55, 0x6b, 0x86, 0xe4, 0x35, 0x88,
    0x72, 0x2a, 0xb1, 0x3d, 0xf8, 0xb6, 0x44, 0xca, 0xb3, 0xab, 0x19, 0xd1, 0x04, 0x24, 0x28, 0x0a,
    0x74, 0x55, 0xb8, 0x15, 0x45, 0x09, 0xcc, 0x13, 0x1c, 0xf2, 0xba, 0x37, 0xa9, 0x03, 0x90, 0x8f,
    0x02, 0x10, 0xff, 0x25, 0x79, 0x86, 0xcc, 0x18, 0x50, 0x9a, 0x10, 0x5f, 0x5b, 0x4c, 0x1c, 0x4e,
    0xb0, 0xa7, 0xe3, 0x59, 0xb1, 0x2d, 0xa0, 0xc6, 0xb0, 0x20, 0x2c, 0x21, 0x33, 0x12, 0xb3, 0xaf,
    0x72, 0x34, 0x83, 0xcd, 0x52, 0x2f, 0xaf, 0x0f, 0x20, 0x5a, 0x1b, 0xc0, 0xe2, 0xa3, 0x76, 0x34,
    0x0f, 0xd7, 0xfc, 0xc1, 0x41, 0xc9, 0xf9, 0x79, 0x40, 0x17, 0x42, 0x21, 0x3e, 0x9d, 0xfd, 0xc7,
    0xc1, 0x50, 0xde, 0x44, 0x5a, 0xc9, 0x31, 0x89, 0x6a, 0x78, 0x05, 0xbe, 0x65, 0xb4, 0xe8, 0x2d,
    0xc7, 0x9e, 0x47, 0x58, 0x00, 0x7d, 0x62, 0x82, 0xb0, 0xd2, 0x22, 0x81, 0xd4, 0xa8, 0x97, 0x1b,
    0x79, 0x0c, 0x3a, 0xb0, 0xd7, 0xc9, 0x30, 0xe3, 0xc3, 0x53, 0x8e, 0x57, 0xef, 0xf0, 0x9b, 0x9f,
    0xb3, 0x90, 0x52, 0xc6, 0x94, 0x22, 0x36, 0xaa, 0xe6, 0x4a, 0x5f, 0x72, 0x1d, 0x70, 0xe8, 0x76,
    0x58, 0xc8, 0xb2, 0x91, 0xce, 0x9c, 0xc3, 0xe9, 0x09, 0x7f, 0x2e, 0x47, 0x97, 0xcc, 0x90, 0x39,
    0x15, 0x35, 0x31, 0xde, 0x1f, 0x0c, 0x8c, 0x0d, 0xc1, 0xc2, 0x92, 0xbe, 0x97, 0xbf, 0x2f, 0x91,
    0xa1, 0x8c, 0x7d, 0x50, 0xa8, 0x21, 0x2f, 0xd7, 0xa2, 0x9a, 0x7e, 0xb5, 0xa7, 0x2a, 0x90, 0x02,
    0xd9, 0xf3, 0x3d, 0xd1, 0xeb, 0xb8, 0xe0, 0x5a, 0x79, 0x9e, 0x7d, 0x8d, 0xca, 0x18, 0x6d, 0xbd,
    0x9e, 0xa1, 0x80, 0x28, 0x6b, 0x2a, 0xfe, 0x51, 0x24, 0x9b, 0x6f, 0x4d, 0x84, 0x77, 0x80, 0x23,
]);

/// Offset of the wrapped entry key 3 in the entry keys: a 0x20-byte seed,
/// seven 0x20-byte digests, then seven wrapped keys.
const WRAPPED_KEY_3: usize = 0x20 + 7 * 0x20 + 3 * RSA_LEN;

/// Undoes RSA encryption with PKCS #1 v1.5 padding, or returns `None` when
/// `wrapped` was encrypted with another key.
///
/// The padding is checked here because the crate's own decryption answers bad
/// padding with made-up plaintext, which would hide a wrong key.
fn unwrap_rsa(primes: &[u8; RSA_LEN], wrapped: &[u8]) -> Option<Vec<u8>> {
    let (p, q) = primes.split_at(RSA_LEN / 2);
    let key = PrivateKey::from_p_q(
        BoxedUint::from_be_slice_vartime(p),
        BoxedUint::from_be_slice_vartime(q),
        BoxedUint::from(RSA_EXPONENT),
    )
    .ok()?;
    let wrapped = BoxedUint::from_be_slice(wrapped, 8 * RSA_LEN as u32).ok()?;
    let block = rsa_decrypt(None::<&mut dyn CryptoRng>, &key, &wrapped)
        .ok()?
        .to_be_bytes();
    // 00 02, at least eight nonzero bytes, 00, then the message.
    let padded = block.strip_prefix(&[0x00, 0x02])?;
    let end = padded.iter().position(|&byte| byte == 0)?;
    (end >= 8).then(|| padded[end + 1..].to_vec())
}

/// The two primes of the RSA key that wraps entry key 3, when a key file
/// supplied them.
pub(super) fn entry_key_3_primes() -> Option<[u8; RSA_LEN]> {
    key(ConsoleKey::Ps4PkgEntryKey3, Err(NoEmbeddedKeys)).ok()
}

/// Unwraps entry key 3 from the payload of the entry keys entry with the RSA
/// key of `primes`.
///
/// # Errors
/// Returns [`Ps4Error::EntryKeys`] when the payload is short or does not
/// unwrap.
pub(super) fn entry_key_3(primes: &[u8; RSA_LEN], entry_keys: &[u8]) -> Ps4Result<Vec<u8>> {
    let wrapped = entry_keys
        .get(WRAPPED_KEY_3..WRAPPED_KEY_3 + RSA_LEN)
        .ok_or(Ps4Error::EntryKeys)?;
    unwrap_rsa(primes, wrapped).ok_or(Ps4Error::EntryKeys)
}

/// Decrypts an entry payload in place. `record` is the entry's raw table
/// record, which the key and IV are derived from.
///
/// # Errors
/// Returns [`Ps4Error::EntryLength`] when `data` is not a whole number of
/// AES blocks.
pub(super) fn decrypt_entry(record: &[u8], entry_key: &[u8], data: &mut [u8]) -> Ps4Result<()> {
    let secret: [u8; 32] = Sha256::new()
        .chain_update(record)
        .chain_update(entry_key)
        .finalize()
        .into();
    let (iv, key) = halves(&secret);
    aes128_cbc_decrypt_nopad(&key, &iv, data).map_err(|_| Ps4Error::EntryLength(data.len()))
}

/// Unwraps the file system key from the decrypted PFS image key entry.
///
/// # Errors
/// Returns [`Ps4Error::NotFakeSigned`] when the key was not wrapped with the
/// fake-signing key, and [`Ps4Error::NoEmbeddedKeys`] without the RSA key.
pub(super) fn file_system_key(image_key: &[u8]) -> Ps4Result<Vec<u8>> {
    let primes = key(ConsoleKey::Ps4PkgImageKey, PKG_IMAGE_KEY)?;
    unwrap_rsa(&primes, image_key).ok_or(Ps4Error::NotFakeSigned)
}

/// Derives the AES-XTS data and tweak keys of a PFS image from its file
/// system key and the seed in its header. With `seeded_key` the seed goes
/// into the file system key first.
pub(super) fn xts_keys(
    file_system_key: &[u8],
    seed: &[u8],
    seeded_key: bool,
) -> ([u8; 16], [u8; 16]) {
    let index = 1u32.to_le_bytes();
    let secret = if seeded_key {
        hmac_sha256(&hmac_sha256(file_system_key, &[seed]), &[&index, seed])
    } else {
        hmac_sha256(file_system_key, &[&index, seed])
    };
    let (tweak, data) = halves(&secret);
    (data, tweak)
}

fn hmac_sha256(key: &[u8], message: &[&[u8]]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    for part in message {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

fn halves(secret: &[u8; 32]) -> ([u8; 16], [u8; 16]) {
    let (halves, _) = secret.as_chunks::<16>();
    (halves[0], halves[1])
}
