//! CTR (3DS) format constants. The console keys are only compiled in with
//! the `embedded-keys` feature.

use crate::keys::console::{self, ConsoleKey};
use crate::util::embedded_keys::{EmbeddedKey, embedded_key};

pub const CTR_COMMON_KEYS_HEX: EmbeddedKey<[[u8; 16]; 6]> = embedded_key!([
    hex_literal::hex!("64c5fd55dd3ad988325baaec5243db98"),
    hex_literal::hex!("4aaa3d0e27d4d728d0b1b433f0f9cbc8"),
    hex_literal::hex!("fbb0ef8cdbb0d8e453cd99344371697f"),
    hex_literal::hex!("25959b7ad0409f72684198ba2ecd7dc6"),
    hex_literal::hex!("7ada22caffc476cc8297a0c7ceeeeebe"),
    hex_literal::hex!("a5051ca1b37dcf3afbcf8cc1edd9ce02"),
]);

pub const CTR_TITLE_KEY_SECRET: EmbeddedKey<&str> = embedded_key!("fd040105060b111c2d49");

pub const CTR_DEFAULT_TITLE_KEY_PASSWORD: EmbeddedKey<&str> = embedded_key!("mypass");

#[cfg(feature = "embedded-keys")]
pub const CTR_KEY_0X2C: u128 = 246647523836745093481291640204864831571;
#[cfg(feature = "embedded-keys")]
pub const CTR_KEY_0X25: u128 = 275024782269591852539264289417494026995;
#[cfg(feature = "embedded-keys")]
pub const CTR_KEY_0X18: u128 = 174013536497093865167571429864564540276;
#[cfg(feature = "embedded-keys")]
pub const CTR_KEY_0X1B: u128 = 92615092018138441822550407327763030402;
#[cfg(feature = "embedded-keys")]
pub const CTR_FIXED_SYS: u128 = 109645209274529458878270608689136408907;

pub const CTR_KEYS_0: EmbeddedKey<[u128; 4]> =
    embedded_key!([CTR_KEY_0X2C, CTR_KEY_0X25, CTR_KEY_0X18, CTR_KEY_0X1B]);

const CTR_COMMON_KEY_IDS: [ConsoleKey; 6] = [
    ConsoleKey::CtrCommon0,
    ConsoleKey::CtrCommon1,
    ConsoleKey::CtrCommon2,
    ConsoleKey::CtrCommon3,
    ConsoleKey::CtrCommon4,
    ConsoleKey::CtrCommon5,
];

const CTR_KEY_X_IDS: [ConsoleKey; 4] = [
    ConsoleKey::CtrKeyX2C,
    ConsoleKey::CtrKeyX25,
    ConsoleKey::CtrKeyX18,
    ConsoleKey::CtrKeyX1B,
];

/// Normal common key `index`, or `None` for an index no 3DS ticket uses.
pub(crate) fn common_key(index: usize) -> Option<EmbeddedKey<[u8; 16]>> {
    let id = *CTR_COMMON_KEY_IDS.get(index)?;
    Some(console::key(
        id,
        CTR_COMMON_KEYS_HEX.map(|keys| keys[index]),
    ))
}

/// KeyX `index` of [`CTR_KEYS_0`]: slots 0x2C, 0x25, 0x18, 0x1B.
pub(crate) fn key_x(index: usize) -> EmbeddedKey<u128> {
    console::key(
        CTR_KEY_X_IDS[index],
        CTR_KEYS_0.map(|keys| keys[index].to_be_bytes()),
    )
    .map(u128::from_be_bytes)
}

/// Fixed NCCH key `index`: 0 is the all-zero key, 1 the system key.
pub(crate) fn fixed_ncch_key(index: usize) -> EmbeddedKey<u128> {
    if index == 0 {
        return Ok(0);
    }
    console::key(
        ConsoleKey::CtrFixedSystemKey,
        embedded_key!(CTR_FIXED_SYS.to_be_bytes()),
    )
    .map(u128::from_be_bytes)
}

/// Title key derivation secret, hex-decoded.
pub(crate) fn title_key_secret() -> EmbeddedKey<[u8; 10]> {
    console::key(
        ConsoleKey::CtrTitleKeySecret,
        CTR_TITLE_KEY_SECRET.map(|secret_hex| {
            let mut secret = [0; 10];
            hex::decode_to_slice(secret_hex, &mut secret)
                .expect("the embedded secret is 10 hex bytes");
            secret
        }),
    )
}

/// Default title key derivation password.
pub(crate) fn default_title_key_password() -> EmbeddedKey<String> {
    let password = console::key(
        ConsoleKey::CtrTitleKeyPassword,
        CTR_DEFAULT_TITLE_KEY_PASSWORD.map(|password| {
            <[u8; 6]>::try_from(password.as_bytes()).expect("the embedded password is 6 bytes")
        }),
    )?;
    Ok(String::from_utf8_lossy(&password).into_owned())
}

pub const CTR_NCSD_PARTITIONS: [&str; 8] = [
    "Main",
    "Manual",
    "Download Play",
    "Partition4",
    "Partition5",
    "Partition6",
    "N3DSUpdateData",
    "UpdateData",
];

pub const CTR_MEDIA_UNIT_SIZE: u32 = 512;

// NCCH header offsets (relative to the start of an NCCH block)
pub const NCCH_MAGIC_OFFSET: usize = 0x100;
pub const NCCH_FLAGS_OFFSET: usize = 0x188;
pub const NCCH_FLAGS7_FIXED_KEY: u8 = 0x01;
pub const NCCH_FLAGS7_NOCRYPTO: u8 = 0x04;
pub const NCCH_FLAGS7_SEED_CRYPTO: u8 = 0x20;
pub const NCCH_FLAGS_EXTRA_CRYPTO_INDEX: usize = 3;

// NCSD partition table
pub const NCSD_PARTITION_TABLE_OFFSET: usize = 0x120;
pub const NCSD_PARTITION_COUNT: usize = 8;
pub const NCSD_PARTITION_ENTRY_SIZE: usize = 8; // 4 bytes offset + 4 bytes size, both in media units
pub const NCSD_TITLE_ID_OFFSET: u64 = 0x108;

// ExeFS format
pub const EXEFS_HEADER_SIZE: usize = 0x200;
pub const EXEFS_MAX_FILE_ENTRIES: usize = 10;
pub const EXEFS_ENTRY_SIZE: usize = 16;
pub const EXEFS_SECTION_ICON: [u8; 4] = *b"icon";
pub const EXEFS_SECTION_BANNER: [u8; 6] = *b"banner";

// NCCH magic identifier
pub const NCCH_MAGIC: &str = "NCCH";

// Ticket structure offsets (relative to start of ticket)
pub const TICKET_SIG_BODY_OFFSET: u64 = 0x140;
pub const TICKET_TITLE_KEY_OFFSET: u64 = 0x7F;
pub const TICKET_TITLE_ID_OFFSET: u64 = 0x9C;
pub const TICKET_COMMON_KEY_IDX_OFFSET: u64 = 0xB1;
pub const TICKET_TITLE_VERSION_OFFSET: u64 = 0xA6;

// TMD structure offsets (relative to start of TMD)
// Assumes the 0x140 RSA-2048 signature block, like TMD_CONTENT_RECORDS_OFFSET.
pub const TMD_TITLE_VERSION_OFFSET: u64 = 0x1DC;
pub const TMD_CONTENT_COUNT_OFFSET: u64 = 0x1DE;
pub const TMD_CONTENT_RECORDS_OFFSET: u64 = 0xB04;
pub const TMD_CONTENT_RECORD_SIZE: u64 = 48;

// Key scrambler constant used in 3DS key derivation
pub const CTR_KEY_SCRAMBLE_C: EmbeddedKey<u128> =
    embedded_key!(42503689118608475533858958821215598218);

/// Key scrambler constant.
pub(crate) fn key_scramble_c() -> EmbeddedKey<u128> {
    console::key(
        ConsoleKey::CtrGenerator,
        CTR_KEY_SCRAMBLE_C.map(u128::to_be_bytes),
    )
    .map(u128::from_be_bytes)
}

// CIA format
pub const CIA_CONTENT_INDEX_SIZE: usize = 0x2000;
pub const CIA_CERT_CHAIN_SIZE: u32 = 0xA00;
pub const CERT_SIG_TYPE_MIN: u32 = 0x010000;
pub const CERT_SIG_TYPE_MAX: u32 = 0x010005;

// Title key derivation
pub const CTR_TITLE_KEY_PBKDF2_ITERATIONS: u32 = 20;

// Seed fetch countries for NCCH seed crypto
pub const CTR_SEED_COUNTRIES: [&str; 7] = ["JP", "US", "GB", "KR", "TW", "AU", "NZ"];
