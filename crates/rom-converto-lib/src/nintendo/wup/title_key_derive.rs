//! Wii U title key derivation for titles that ship without a ticket.
//!
//! Re-computes the plaintext title key from the title id alone using
//! the PBKDF2-HMAC-SHA1 scheme Nintendo's CDN used to mint tickets.
//! The encrypted key then goes into a synthesized ticket under the
//! Wii U common key (see [`super::ticket_synth`]).
//!
//! Constants are duplicated from the ctr title_key module on purpose.
//! Both platforms happen to share the same values today, but the two
//! code paths can diverge without affecting each other. Both are only
//! compiled in with the `embedded-keys` feature.

use hmac::Hmac;
use pbkdf2::pbkdf2;
use sha1::Sha1;

use crate::keys::console::{self, ConsoleKey};
use crate::util::embedded_keys::{EmbeddedKey, embedded_key};

pub(crate) const SECRET_HEX: EmbeddedKey<&str> = embedded_key!("fd040105060b111c2d49");
pub(crate) const PASSWORD: EmbeddedKey<&[u8]> = embedded_key!(b"mypass");
const PBKDF2_ITERATIONS: u32 = 20;

/// The hex-decoded secret: the one a key file supplied, else the embedded one.
fn secret() -> EmbeddedKey<[u8; 10]> {
    console::key(
        ConsoleKey::WiiUTitleKeySecret,
        SECRET_HEX.map(|secret_hex| {
            let mut secret = [0; 10];
            hex::decode_to_slice(secret_hex, &mut secret)
                .expect("the embedded secret is 10 hex bytes");
            secret
        }),
    )
}

/// The PBKDF2 password: the one a key file supplied, else the embedded one.
fn password() -> EmbeddedKey<[u8; 6]> {
    console::key(
        ConsoleKey::WiiUTitleKeyPassword,
        PASSWORD.map(|password| {
            <[u8; 6]>::try_from(password).expect("the embedded password is 6 bytes")
        }),
    )
}

/// Derive the plaintext title key for the given Wii U title id.
///
/// Format the 64 bit title id as 16 lowercase hex digits, drop the
/// first two, concatenate to the secret, hex-decode, MD5 to form
/// the salt, then run PBKDF2-HMAC-SHA1 with the password for
/// `PBKDF2_ITERATIONS` rounds to produce the 16 byte key.
///
/// # Errors
///
/// Returns [`crate::util::embedded_keys::NoEmbeddedKeys`] in a build
/// without the `embedded-keys` feature.
pub fn derive_title_key(title_id: u64) -> EmbeddedKey<[u8; 16]> {
    // The salt hashes the secret followed by the low seven bytes of the title id.
    let mut salt_input = [0u8; 17];
    salt_input[..10].copy_from_slice(&secret()?);
    salt_input[10..].copy_from_slice(&title_id.to_be_bytes()[1..]);

    let salt = md5::compute(salt_input);

    let mut out = [0u8; 16];
    // pbkdf2 only fails when the output length is zero.
    pbkdf2::<Hmac<Sha1>>(&password()?, salt.0.as_ref(), PBKDF2_ITERATIONS, &mut out)
        .expect("16 byte PBKDF2 output is never an invalid length");
    Ok(out)
}

#[cfg(all(test, feature = "embedded-keys"))]
mod tests {
    use super::*;

    // Fixed known-answer vector: title id 0x0005000e10101e00 derives
    // to the byte sequence below. Any change breaks CDN-minted titles.
    #[test]
    fn matches_known_title_key_vector() {
        let title_id = 0x0005_000E_1010_1E00;
        let key = derive_title_key(title_id).unwrap();
        let expected = [
            0x52, 0x86, 0x80, 0x7B, 0x77, 0x51, 0xD5, 0x6A, 0x7F, 0x02, 0xEA, 0x6D, 0xA6, 0xD1,
            0xBA, 0x10,
        ];
        assert_eq!(key, expected);
    }

    #[test]
    fn deterministic_across_calls() {
        let tid = 0x0005_000E_1010_1E00;
        assert_eq!(
            derive_title_key(tid).unwrap(),
            derive_title_key(tid).unwrap()
        );
    }

    #[test]
    fn different_titles_produce_different_keys() {
        let a = derive_title_key(0x0005_000E_1010_1E00).unwrap();
        let b = derive_title_key(0x0005_000E_1010_1E01).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn base_title_key_differs_from_update_title_key() {
        // Title type high-half (0x00050000 vs 0x0005000E) flows into
        // PBKDF2 so swapping only that produces a different key.
        let base = derive_title_key(0x0005_0000_1010_1E00).unwrap();
        let update = derive_title_key(0x0005_000E_1010_1E00).unwrap();
        assert_ne!(base, update);
    }
}
