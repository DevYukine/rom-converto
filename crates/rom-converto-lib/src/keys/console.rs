//! Console keys: fixed keys shared by every console of a kind, loaded from key files.
//!
//! A key read from a file is only accepted when its SHA-256 matches the key
//! rom-converto expects, so every accepted value equals the embedded one.
//! Accepted keys go into a process-wide store that the key accessors read
//! before falling back to the embedded constant. [`ConsoleKey::Ps4PkgEntryKey3`]
//! has none: the PS4 is a current console, so its key always comes from a file.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};

use hex_literal::hex;
use sha2::{Digest, Sha256};

use crate::keys::KeysError;
use crate::keys::disc_list::parse_disc_keys;
use crate::keys::search::{find_files, read_capped, search_dirs};
use crate::keys::text::{KeyLine, parse_key_file};
use crate::nintendo::ctr::constants::CTR_KEY_SCRAMBLE_C;
use crate::util::embedded_keys::{self, EmbeddedKey};

/// A console family that console keys belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Console {
    /// Nintendo 3DS.
    N3ds,
    /// Nintendo DS.
    Nds,
    /// Nintendo Wii.
    Wii,
    /// Nintendo Wii U.
    WiiU,
    /// PlayStation Portable, including its PS1 emulator.
    Psp,
    /// PlayStation 3.
    Ps3,
    /// PlayStation Vita.
    Vita,
    /// PlayStation 4.
    Ps4,
    /// Xbox 360.
    Xbox360,
}

impl Console {
    /// Returns the console's display name, such as `3DS`.
    pub fn label(self) -> &'static str {
        match self {
            Console::N3ds => "3DS",
            Console::Nds => "DS",
            Console::Wii => "Wii",
            Console::WiiU => "Wii U",
            Console::Psp => "PSP",
            Console::Ps3 => "PS3",
            Console::Vita => "Vita",
            Console::Ps4 => "PS4",
            Console::Xbox360 => "Xbox 360",
        }
    }
}

/// A fixed key every console of a kind shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleKey {
    /// 3DS normal common key 0, read from its KeyY `common0`.
    CtrCommon0,
    /// 3DS normal common key 1, read from its KeyY `common1`.
    CtrCommon1,
    /// 3DS normal common key 2, read from its KeyY `common2`.
    CtrCommon2,
    /// 3DS normal common key 3, read from its KeyY `common3`.
    CtrCommon3,
    /// 3DS normal common key 4, read from its KeyY `common4`.
    CtrCommon4,
    /// 3DS normal common key 5, read from its KeyY `common5`.
    CtrCommon5,
    /// 3DS KeyX for key slot 0x2C.
    CtrKeyX2C,
    /// 3DS KeyX for key slot 0x25.
    CtrKeyX25,
    /// 3DS KeyX for key slot 0x18.
    CtrKeyX18,
    /// 3DS KeyX for key slot 0x1B.
    CtrKeyX1B,
    /// 3DS key scrambler constant.
    CtrGenerator,
    /// 3DS fixed system key.
    CtrFixedSystemKey,
    /// 3DS title key derivation secret.
    CtrTitleKeySecret,
    /// 3DS title key derivation password.
    CtrTitleKeyPassword,
    /// DS KEY1 Blowfish table.
    NdsBlowfishTable,
    /// Wii common key.
    WiiCommonKey,
    /// Wii Korean common key.
    WiiKoreanCommonKey,
    /// vWii common key.
    VwiiCommonKey,
    /// Wii U common key.
    WiiUCommonKey,
    /// Wii U title key derivation secret.
    WiiUTitleKeySecret,
    /// Wii U title key derivation password.
    WiiUTitleKeyPassword,
    /// PSP KIRK command 7 key 0x38.
    PspKirk7Key38,
    /// PSP KIRK command 7 key 0x39.
    PspKirk7Key39,
    /// PSP KIRK command 7 key 0x63.
    PspKirk7Key63,
    /// PSP AMCTRL hash key 3.
    PspAmctrlHashKey3,
    /// PSP AMCTRL hash key 4.
    PspAmctrlHashKey4,
    /// PSP AMCTRL hash key 5.
    PspAmctrlHashKey5,
    /// PS1-on-PSP multi-disc table.
    PspPopsMultidiscTable,
    /// PSP PKG key.
    PspPkgKey,
    /// PS3 PKG key.
    Ps3PkgKey,
    /// Vita PKG key 2.
    VitaPkgKey2,
    /// Vita PKG key 3.
    VitaPkgKey3,
    /// Vita PKG key 4.
    VitaPkgKey4,
    /// Vita PFS HMAC key.
    VitaPfsHmacKey,
    /// Vita PFS contract key.
    VitaPfsContractKey,
    /// PS4 PKG RSA key for entry key 3, its two primes `p` and `q`. No build
    /// embeds it.
    Ps4PkgEntryKey3,
    /// PS4 fake-signed PKG RSA key for the PFS image key, its two primes
    /// `p` and `q`.
    Ps4PkgImageKey,
    /// Xbox 360 XEX retail key.
    Xbox360XexRetailKey,
}

impl ConsoleKey {
    /// Every console key, in declaration order.
    pub const ALL: &'static [ConsoleKey] = &[
        ConsoleKey::CtrCommon0,
        ConsoleKey::CtrCommon1,
        ConsoleKey::CtrCommon2,
        ConsoleKey::CtrCommon3,
        ConsoleKey::CtrCommon4,
        ConsoleKey::CtrCommon5,
        ConsoleKey::CtrKeyX2C,
        ConsoleKey::CtrKeyX25,
        ConsoleKey::CtrKeyX18,
        ConsoleKey::CtrKeyX1B,
        ConsoleKey::CtrGenerator,
        ConsoleKey::CtrFixedSystemKey,
        ConsoleKey::CtrTitleKeySecret,
        ConsoleKey::CtrTitleKeyPassword,
        ConsoleKey::NdsBlowfishTable,
        ConsoleKey::WiiCommonKey,
        ConsoleKey::WiiKoreanCommonKey,
        ConsoleKey::VwiiCommonKey,
        ConsoleKey::WiiUCommonKey,
        ConsoleKey::WiiUTitleKeySecret,
        ConsoleKey::WiiUTitleKeyPassword,
        ConsoleKey::PspKirk7Key38,
        ConsoleKey::PspKirk7Key39,
        ConsoleKey::PspKirk7Key63,
        ConsoleKey::PspAmctrlHashKey3,
        ConsoleKey::PspAmctrlHashKey4,
        ConsoleKey::PspAmctrlHashKey5,
        ConsoleKey::PspPopsMultidiscTable,
        ConsoleKey::PspPkgKey,
        ConsoleKey::Ps3PkgKey,
        ConsoleKey::VitaPkgKey2,
        ConsoleKey::VitaPkgKey3,
        ConsoleKey::VitaPkgKey4,
        ConsoleKey::VitaPfsHmacKey,
        ConsoleKey::VitaPfsContractKey,
        ConsoleKey::Ps4PkgEntryKey3,
        ConsoleKey::Ps4PkgImageKey,
        ConsoleKey::Xbox360XexRetailKey,
    ];

    /// Returns the entry name the key has in key files.
    pub fn name(self) -> &'static str {
        self.spec().0
    }

    /// Returns the key length in bytes.
    #[expect(
        clippy::len_without_is_empty,
        reason = "a key length, not a collection"
    )]
    pub fn len(self) -> usize {
        self.spec().1
    }

    /// Returns the console the key belongs to.
    pub fn console(self) -> Console {
        self.spec().2
    }

    fn sha256(self) -> [u8; 32] {
        // No build holds this key, so the tests stand in a throwaway one.
        #[cfg(all(test, feature = "embedded-keys"))]
        if self == ConsoleKey::Ps4PkgEntryKey3 {
            return Sha256::digest(crate::sony::ps4::test_fixtures::TEST_ENTRY_KEY_3).into();
        }
        self.spec().3
    }

    fn is_common_key_y(self) -> bool {
        matches!(
            self,
            ConsoleKey::CtrCommon0
                | ConsoleKey::CtrCommon1
                | ConsoleKey::CtrCommon2
                | ConsoleKey::CtrCommon3
                | ConsoleKey::CtrCommon4
                | ConsoleKey::CtrCommon5
        )
    }

    fn spec(self) -> (&'static str, usize, Console, [u8; 32]) {
        match self {
            ConsoleKey::CtrCommon0 => (
                "common0",
                16,
                Console::N3ds,
                hex!("a08109d85a91df473190ee5d818c7e2ed3cf8069dc6b6fbe81fd5eb7b6396fb2"),
            ),
            ConsoleKey::CtrCommon1 => (
                "common1",
                16,
                Console::N3ds,
                hex!("65f1702d60047133c49f013f55616307d26925b7459b0e43fc3d4c99d14aa28f"),
            ),
            ConsoleKey::CtrCommon2 => (
                "common2",
                16,
                Console::N3ds,
                hex!("4cf62b4f81691ab2d808506b6bea679d9acac71113d482b1aee5a8563bede2cc"),
            ),
            ConsoleKey::CtrCommon3 => (
                "common3",
                16,
                Console::N3ds,
                hex!("bc7d0739895b8147edb75422597300fb132591814de5d1260349643aad9eb83f"),
            ),
            ConsoleKey::CtrCommon4 => (
                "common4",
                16,
                Console::N3ds,
                hex!("75de144aa9d708ca59d1a3ea9422ae0d3bf81db87fd6c0d6dbb7005d15f279c9"),
            ),
            ConsoleKey::CtrCommon5 => (
                "common5",
                16,
                Console::N3ds,
                hex!("bbd4222c1fc24abfb082dc30962d7434dde311f48123ebf8d44625294f073013"),
            ),
            ConsoleKey::CtrKeyX2C => (
                "slot0x2CKeyX",
                16,
                Console::N3ds,
                hex!("585b02cd02ab39afd91ebe4a2189070e50c93df5ba5461eb91782910ecacb282"),
            ),
            ConsoleKey::CtrKeyX25 => (
                "slot0x25KeyX",
                16,
                Console::N3ds,
                hex!("7e878dde92938e4c717dd53d1ea35a75633f5130d8cfd7c76c8f4a8fb87050cd"),
            ),
            ConsoleKey::CtrKeyX18 => (
                "slot0x18KeyX",
                16,
                Console::N3ds,
                hex!("76c76b655db85219c5d35d517ffaf7a43ebad66e31fbdd5743925937a893ccfc"),
            ),
            ConsoleKey::CtrKeyX1B => (
                "slot0x1BKeyX",
                16,
                Console::N3ds,
                hex!("9a201e7c3737f3722e5b578d11837f197ca65bf52625b2690693e4165352c6bb"),
            ),
            ConsoleKey::CtrGenerator => (
                "generator",
                16,
                Console::N3ds,
                hex!("05d6564396705f79890a12cd05dd914b0adc01ccaa4d5158a90bb32553025997"),
            ),
            ConsoleKey::CtrFixedSystemKey => (
                "3ds_fixed_system_key",
                16,
                Console::N3ds,
                hex!("bad79fbf3957cf373295db38e1be850c58648d0606e3422db541d4c1d64b8a63"),
            ),
            ConsoleKey::CtrTitleKeySecret => (
                "3ds_title_key_secret",
                10,
                Console::N3ds,
                hex!("a57bf64149fc8b543f763b1a20e47f971830235da90212ec063a8cca0e5dd3fd"),
            ),
            ConsoleKey::CtrTitleKeyPassword => (
                "3ds_title_key_password",
                6,
                Console::N3ds,
                hex!("ea71c25a7a602246b4c39824b855678894a96f43bb9b71319c39700a1e045222"),
            ),
            ConsoleKey::NdsBlowfishTable => (
                "nds_blowfish_table",
                0x1048,
                Console::Nds,
                hex!("bedd20bd7f9cac742ad760e2448d4043e0d37121b67a1be3a6b8afbb8a34f08e"),
            ),
            ConsoleKey::WiiCommonKey => (
                "wii_common_key",
                16,
                Console::Wii,
                hex!("de38aeab4fe0c36d828a47e6fd315100e7ce234d3b00aa25e6ad6f5ff2824af8"),
            ),
            ConsoleKey::WiiKoreanCommonKey => (
                "wii_korean_common_key",
                16,
                Console::Wii,
                hex!("b9f42ca27a1e178f0f14ebf1a05d486fa8db8d08875336c4e6e8dfae29f2901c"),
            ),
            ConsoleKey::VwiiCommonKey => (
                "vwii_common_key",
                16,
                Console::Wii,
                hex!("d830ec964297fdd5a23862d8c8ac851b41ec071e0039abae10f51d5cc8e74308"),
            ),
            ConsoleKey::WiiUCommonKey => (
                "wiiu_common_key",
                16,
                Console::WiiU,
                hex!("3b4011e584ae694f59f49df13aa5f471a4230ff7c2c7078361b7d624b8eeaa9b"),
            ),
            ConsoleKey::WiiUTitleKeySecret => (
                "wiiu_title_key_secret",
                10,
                Console::WiiU,
                hex!("a57bf64149fc8b543f763b1a20e47f971830235da90212ec063a8cca0e5dd3fd"),
            ),
            ConsoleKey::WiiUTitleKeyPassword => (
                "wiiu_title_key_password",
                6,
                Console::WiiU,
                hex!("ea71c25a7a602246b4c39824b855678894a96f43bb9b71319c39700a1e045222"),
            ),
            ConsoleKey::PspKirk7Key38 => (
                "psp_kirk7_key_38",
                16,
                Console::Psp,
                hex!("b5e2a84dbaaf99015874182a8609494d3c8e38f1837755ee29858c78b986ad17"),
            ),
            ConsoleKey::PspKirk7Key39 => (
                "psp_kirk7_key_39",
                16,
                Console::Psp,
                hex!("be3798d2e2a46c0018a4f7e41f5557e6cc2aeb64b0b15ae6b7063a8fa41c8559"),
            ),
            ConsoleKey::PspKirk7Key63 => (
                "psp_kirk7_key_63",
                16,
                Console::Psp,
                hex!("16df5079b5e31b07045b9d117c9db8bf9c45e606dbe4a9c71bb763f12d61be83"),
            ),
            ConsoleKey::PspAmctrlHashKey3 => (
                "psp_amctrl_hash_key_3",
                16,
                Console::Psp,
                hex!("dbe5dd77c4a5f3b930b30f520ae71064a4b48161ba43d79252351effc0ecb403"),
            ),
            ConsoleKey::PspAmctrlHashKey4 => (
                "psp_amctrl_hash_key_4",
                16,
                Console::Psp,
                hex!("4aae0892755232421ac3077d844110b0c0334eeadc9cef6093e55a3fb8e56ee4"),
            ),
            ConsoleKey::PspAmctrlHashKey5 => (
                "psp_amctrl_hash_key_5",
                16,
                Console::Psp,
                hex!("e0942366cf4a2142ac1369df3d404198ac8d9bf9df73ccde6e540f2554dbcf4c"),
            ),
            ConsoleKey::PspPopsMultidiscTable => (
                "psp_pops_multidisc_table",
                64,
                Console::Psp,
                hex!("246a68a915cdb6b329de09ce51e340a985c1b49065a5f685f1b28c958ea7ec38"),
            ),
            ConsoleKey::PspPkgKey => (
                "psp_pkg_key",
                16,
                Console::Psp,
                hex!("3071f966c90bf91e16a81e14b4dc7ac24267dcd95d9311fc0be97acd910d1e5f"),
            ),
            ConsoleKey::Ps3PkgKey => (
                "ps3_pkg_key",
                16,
                Console::Ps3,
                hex!("9f59799419060804ae46982ba023f56c897206b951daeb507b8dcb384e597b5f"),
            ),
            ConsoleKey::VitaPkgKey2 => (
                "vita_pkg_key_2",
                16,
                Console::Vita,
                hex!("9335a70be7b2ebac48b98b5d1b357078b6a64f6454f4717b0b48c0fd4b22b2d2"),
            ),
            ConsoleKey::VitaPkgKey3 => (
                "vita_pkg_key_3",
                16,
                Console::Vita,
                hex!("8c49e0fd7ddf8ef7dfe35754e4768e5578fab70fb9a241f861b2aab6d94386aa"),
            ),
            ConsoleKey::VitaPkgKey4 => (
                "vita_pkg_key_4",
                16,
                Console::Vita,
                hex!("3f5879684a9217356f58019d3184a575fd03ae2f8cb3b1d074e5367d738022fe"),
            ),
            ConsoleKey::VitaPfsHmacKey => (
                "vita_pfs_hmac_key",
                20,
                Console::Vita,
                hex!("c78542294c1e25c78b98a7e6358ff08f730b6e2561536588fd00893edf7720c4"),
            ),
            ConsoleKey::VitaPfsContractKey => (
                "vita_pfs_contract_key",
                16,
                Console::Vita,
                hex!("852bd6c9636d7bcc28b79822db1dee443be0a457f35558cc032402f31228dd16"),
            ),
            ConsoleKey::Ps4PkgEntryKey3 => (
                "ps4_pkg_entry_key_3",
                256,
                Console::Ps4,
                hex!("3e920945a2a3a805787ce21997eacdaf016867d656d2e6a83c6b77b03cc6d67a"),
            ),
            ConsoleKey::Ps4PkgImageKey => (
                "ps4_pkg_image_key",
                256,
                Console::Ps4,
                hex!("052a0e270e9f34c148da6aa822695ada5f6c0c70a6ef24d4ec98e362b06d9039"),
            ),
            ConsoleKey::Xbox360XexRetailKey => (
                "xbox360_xex_retail_key",
                16,
                Console::Xbox360,
                hex!("a0bd3f5f56adf2b0238a2702c0c0cd8548fb34b3dc19345943dc011010723fe4"),
            ),
        }
    }
}

/// The key file with the PS4's own package key, which no build embeds.
const PS4_KEYS: &str = "ps4.keys";

/// Key files in the `name = hex` format that a search reads.
pub const TEXT_FILES: &[&str] = &[
    "aes_keys.txt",
    "wii.keys",
    "wiiu.keys",
    "psp.keys",
    "vita.keys",
    PS4_KEYS,
    "ps3.keys",
    "xbox360.keys",
];

/// Binary key dumps that a search reads.
pub const BINARY_FILES: &[&str] = &[
    "bios7.bin",
    "biosnds7.rom",
    "nds_blowfish.bin",
    "common-key.bin",
    "common.key",
];

const BIOS7_LEN: usize = 0x4000;
const BIOS7_BLOWFISH_TABLE: Range<usize> = 0x30..0x1078;
const KEY_X_0X3D: &str = "slot0x3DKeyX";

static STORE: [OnceLock<Box<[u8]>>; ConsoleKey::ALL.len()] =
    [const { OnceLock::new() }; ConsoleKey::ALL.len()];

type Entry = Result<(ConsoleKey, Vec<u8>), KeysError>;

/// Reads the console keys from a key file and checks each against the key
/// rom-converto expects.
///
/// A 16 KiB file is an ARM7 BIOS holding the DS Blowfish table, a file that
/// is the retail table itself loads as that table, a 16-byte file is one raw
/// key, and anything else is a `name = hex` key file whose
/// unknown names are ignored. The 3DS `common0`..`common5` entries are KeyY
/// values; the normal key is derived from them with `slot0x3DKeyX` and the
/// key scrambler constant.
///
/// # Errors
///
/// Any [`KeysError`] for the first file or entry problem: an unreadable or
/// oversized file, a syntax error, a value of the wrong length or the wrong
/// value, a common KeyY without what it needs, or a file in no known format.
pub fn load_key_file(path: &Path) -> Result<Vec<(ConsoleKey, Vec<u8>)>, KeysError> {
    entries(path, &read_capped(path)?)?.into_iter().collect()
}

/// Stores the console keys of `explicit`, or in a build without embedded
/// keys, of every key file found in the search folders for `input`.
///
/// Problems with found files are skipped with a warning. A build with
/// embedded keys searches only for the `ps4.keys` of a PS4 operation, since
/// every other accepted value equals the embedded one.
///
/// # Errors
///
/// For `explicit` only: any [`load_key_file`] error. A readable file that
/// holds no key for the operation ([`KeysError::NoKeys`], also for a disc key
/// file passed in place of a console key file, [`KeysError::NoKeysFor`] and
/// [`KeysError::SwitchOnly`]) is ignored with a warning instead, and the
/// search runs as if no file was given.
///
/// A warning is logged once while the program runs, so a batch does not
/// repeat it. See [`prepare_noted`] to get its text instead.
pub fn prepare(
    explicit: Option<&Path>,
    input: Option<&Path>,
    console: Option<Console>,
) -> Result<(), KeysError> {
    log_notes(prepare_keys(explicit, input, console, false)?);
    Ok(())
}

/// As [`prepare`] for an operation that also takes the Switch `prod.keys`
/// (`info`, `organize`, `dat`): an `explicit` file holding only Switch keys
/// supplies no console keys, so the search still runs.
///
/// # Errors
///
/// As [`prepare`].
pub fn prepare_any(explicit: Option<&Path>, input: Option<&Path>) -> Result<(), KeysError> {
    log_notes(prepare_keys(explicit, input, None, true)?);
    Ok(())
}

fn log_notes(notes: Vec<String>) {
    for note in notes {
        if first_time(&note) {
            log::warn!("{note}");
        }
    }
}

/// As [`prepare`], returning the warnings instead of logging them: one when
/// the explicit file was ignored and one per problem in a found one. The
/// caller shows them, so [`prepare`] does not log them again later.
pub fn prepare_noted(
    explicit: Option<&Path>,
    input: Option<&Path>,
    console: Option<Console>,
) -> Result<Vec<String>, KeysError> {
    prepare_keys(explicit, input, console, false).map(shown)
}

/// As [`prepare_any`], returning the warnings like [`prepare_noted`].
pub fn prepare_any_noted(
    explicit: Option<&Path>,
    input: Option<&Path>,
) -> Result<Vec<String>, KeysError> {
    prepare_keys(explicit, input, None, true).map(shown)
}

/// The warnings already shown. The info readers prepare again after the
/// runner did, and a batch of them prepares for every file.
static GIVEN_NOTES: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

fn first_time(note: &str) -> bool {
    GIVEN_NOTES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(note.to_owned())
}

fn shown(notes: Vec<String>) -> Vec<String> {
    for note in &notes {
        first_time(note);
    }
    notes
}

/// Moves `keys` into `key` when it holds only disc keys and `key` is unset,
/// as `info --keys <disc key>` took one before `--key` existed. Returns the
/// deprecation warning for the caller to show, if it moved the file.
pub fn reroute_disc_key(keys: &mut Option<PathBuf>, key: &mut Option<PathBuf>) -> Option<String> {
    if key.is_some() || !keys.as_deref().is_some_and(is_disc_key_file) {
        return None;
    }
    *key = keys.take();
    Some("--keys with a disc key is deprecated; use --key".to_string())
}

/// Stores the keys of `path` for `console`. `Ok(false)` means the file holds
/// only Switch keys, which an operation taking `prod.keys` reads itself.
fn store_explicit(
    path: &Path,
    console: Option<Console>,
    switch_ok: bool,
) -> Result<bool, KeysError> {
    let bytes = read_capped(path)?;
    let keys = match entries(path, &bytes) {
        Err(KeysError::Syntax { .. } | KeysError::Unrecognized(_))
            if holds_only_disc_keys(&bytes) =>
        {
            return Err(KeysError::NoKeys(path.to_path_buf()));
        }
        found => found?.into_iter().collect::<Result<Vec<_>, _>>()?,
    };
    if keys.is_empty() && !holds_switch_key(path, &bytes) {
        return Err(KeysError::NoKeys(path.to_path_buf()));
    }
    if let Some(console) = console
        && !keys.iter().any(|(key, _)| key.console() == console)
    {
        return Err(KeysError::NoKeysFor {
            path: path.to_path_buf(),
            console: console.label(),
        });
    }
    if !keys.is_empty() {
        keys.into_iter().for_each(store);
        return Ok(true);
    }
    if !switch_ok {
        return Err(KeysError::SwitchOnly(path.to_path_buf()));
    }
    Ok(false)
}

fn prepare_keys(
    explicit: Option<&Path>,
    input: Option<&Path>,
    console: Option<Console>,
    switch_ok: bool,
) -> Result<Vec<String>, KeysError> {
    let mut notes = Vec::new();
    if let Some(path) = explicit {
        match store_explicit(path, console, switch_ok) {
            Ok(true) => return Ok(notes),
            Ok(false) => {}
            Err(
                err @ (KeysError::NoKeys(_)
                | KeysError::NoKeysFor { .. }
                | KeysError::SwitchOnly(_)),
            ) => {
                notes.push(format!(
                    "{err}; ignoring {} and searching for keys",
                    path.display()
                ));
            }
            Err(err) => return Err(err),
        }
    }
    let names: Vec<&str> = if !embedded_keys::ENABLED {
        TEXT_FILES.iter().chain(BINARY_FILES).copied().collect()
    } else if console == Some(Console::Ps4) {
        vec![PS4_KEYS]
    } else {
        Vec::new()
    };
    for path in find_files(&search_dirs(input), &names) {
        let found = match read_capped(&path).and_then(|bytes| entries(&path, &bytes)) {
            Ok(found) => found,
            Err(err) => {
                notes.push(format!("skipping key file: {err}"));
                continue;
            }
        };
        for entry in found {
            match entry {
                Ok(key) => store(key),
                Err(err) => notes.push(format!("skipping key: {err}")),
            }
        }
    }
    Ok(notes)
}

/// Returns `keys` when it can serve an operation on `console`: the file
/// holds a key of that console, or cannot be read or parsed, so loading it
/// reports why. A file of another console's keys, a Switch-only file and an
/// operation without console keys give `None`, so the search supplies the
/// keys instead.
pub fn keys_for(keys: Option<&Path>, console: Option<Console>) -> Option<&Path> {
    let console = console?;
    keys.filter(
        |path| match read_capped(path).and_then(|bytes| entries(path, &bytes)) {
            Ok(found) => found.iter().any(|entry| {
                entry
                    .as_ref()
                    .map_or(true, |(key, _)| key.console() == console)
            }),
            Err(_) => true,
        },
    )
}

/// Returns the stored value of `key`, if a key file supplied it.
pub(crate) fn get(key: ConsoleKey) -> Option<&'static [u8]> {
    STORE[key as usize].get().map(|value| &**value)
}

/// Returns the stored value of `id`, else `embedded`.
pub(crate) fn key<const N: usize>(
    id: ConsoleKey,
    embedded: EmbeddedKey<[u8; N]>,
) -> EmbeddedKey<[u8; N]> {
    debug_assert_eq!(N, id.len(), "{} is {} bytes", id.name(), id.len());
    select(get(id), embedded)
}

fn select<const N: usize>(
    stored: Option<&[u8]>,
    embedded: EmbeddedKey<[u8; N]>,
) -> EmbeddedKey<[u8; N]> {
    match stored {
        Some(value) => Ok(value
            .try_into()
            .expect("a stored key has ConsoleKey::len() bytes, the length its accessor asks for")),
        None => embedded,
    }
}

fn store((key, value): (ConsoleKey, Vec<u8>)) {
    // A later value for a filled slot is dropped: every stored value passed
    // the SHA-256 check, so all values for a key are equal.
    let _ = STORE[key as usize].set(value.into_boxed_slice());
}

/// Applies the 3DS key scrambler: the normal key for `key_x` and `key_y`
/// under the scrambler constant `generator`.
pub(crate) fn scramble(key_x: u128, key_y: u128, generator: u128) -> u128 {
    (key_x.rotate_left(2) ^ key_y)
        .wrapping_add(generator)
        .rotate_left(87)
}

/// Splits a file into its key entries. File-level problems are the outer
/// error; problems with a single entry are the inner ones.
fn entries(path: &Path, bytes: &[u8]) -> Result<Vec<Entry>, KeysError> {
    if bytes.len() == BIOS7_LEN {
        let table = &bytes[BIOS7_BLOWFISH_TABLE];
        return Ok(vec![
            check(path, ConsoleKey::NdsBlowfishTable, table)
                .map(|()| (ConsoleKey::NdsBlowfishTable, table.to_vec())),
        ]);
    }
    // Only the retail table counts, so a text key file of its size still parses.
    if bytes.len() == ConsoleKey::NdsBlowfishTable.len()
        && check(path, ConsoleKey::NdsBlowfishTable, bytes).is_ok()
    {
        return Ok(vec![Ok((ConsoleKey::NdsBlowfishTable, bytes.to_vec()))]);
    }
    if bytes.len() == 16 {
        let digest = Sha256::digest(bytes);
        let found: Vec<Entry> = ConsoleKey::ALL
            .iter()
            .filter(|key| key.sha256() == digest[..])
            .map(|&key| Ok((key, bytes.to_vec())))
            .collect();
        if found.is_empty() {
            return Err(KeysError::Unrecognized(path.to_path_buf()));
        }
        return Ok(found);
    }
    let text =
        std::str::from_utf8(bytes).map_err(|_| KeysError::Unrecognized(path.to_path_buf()))?;
    let lines = parse_key_file(path, text)?;
    let named = |name: &str| {
        lines
            .iter()
            .find(|line| line.name.eq_ignore_ascii_case(name))
    };
    let key_x = named(KEY_X_0X3D);
    let generator = named(ConsoleKey::CtrGenerator.name());
    Ok(lines
        .iter()
        .filter_map(|line| {
            let key = ConsoleKey::ALL
                .iter()
                .copied()
                .find(|key| key.name().eq_ignore_ascii_case(&line.name))?;
            Some(text_entry(path, line, key, key_x, generator))
        })
        .collect())
}

fn text_entry(
    path: &Path,
    line: &KeyLine,
    id: ConsoleKey,
    key_x: Option<&KeyLine>,
    generator: Option<&KeyLine>,
) -> Entry {
    let value = if id.is_common_key_y() {
        let needs = |needs| KeysError::Needs {
            path: path.to_path_buf(),
            name: id.name().to_owned(),
            needs,
        };
        let key_y = decode_u128(path, line)?;
        let key_x = decode_u128(path, key_x.ok_or_else(|| needs(KEY_X_0X3D))?)?;
        let generator = match generator {
            Some(line) => {
                let value = decode_u128(path, line)?;
                check(path, ConsoleKey::CtrGenerator, &value.to_be_bytes())?;
                value
            }
            None => u128::from_be_bytes(
                key(
                    ConsoleKey::CtrGenerator,
                    CTR_KEY_SCRAMBLE_C.map(u128::to_be_bytes),
                )
                .map_err(|_| needs(ConsoleKey::CtrGenerator.name()))?,
            ),
        };
        scramble(key_x, key_y, generator).to_be_bytes().to_vec()
    } else {
        let mut value = vec![0; id.len()];
        decode(path, line, &mut value)?;
        value
    };
    check(path, id, &value)?;
    Ok((id, value))
}

fn decode(path: &Path, line: &KeyLine, out: &mut [u8]) -> Result<(), KeysError> {
    hex::decode_to_slice(&line.value, out).map_err(|_| KeysError::BadValue {
        path: path.to_path_buf(),
        line: line.line,
        name: line.name.clone(),
    })
}

fn decode_u128(path: &Path, line: &KeyLine) -> Result<u128, KeysError> {
    let mut bytes = [0; 16];
    decode(path, line, &mut bytes)?;
    Ok(u128::from_be_bytes(bytes))
}

fn check(path: &Path, key: ConsoleKey, value: &[u8]) -> Result<(), KeysError> {
    if Sha256::digest(value)[..] == key.sha256() {
        Ok(())
    } else {
        Err(KeysError::WrongKey {
            path: path.to_path_buf(),
            name: key.name().to_owned(),
        })
    }
}

/// True when `bytes`, read from `path`, is a key file holding a Switch key
/// name: `header_key`, `master_key_*`, `titlekek_*` or `key_area_key_*`.
pub(crate) fn holds_switch_key(path: &Path, bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|text| parse_key_file(path, text).ok())
        .is_some_and(|lines| lines.iter().any(|line| is_switch_key_name(&line.name)))
}

fn is_switch_key_name(name: &str) -> bool {
    name == "header_key"
        || ["master_key_", "titlekek_", "key_area_key_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// Whether the file at `path` is a disc key file rather than a console or
/// Switch key file, for a picker that takes either.
pub fn is_disc_key_file(path: &Path) -> bool {
    read_capped(path).is_ok_and(|bytes| holds_only_disc_keys(&bytes))
}

/// True when `bytes` holds disc keys and no entry named after a console or
/// Switch key, so a key file with a broken line is not taken for a list
/// while a list with a stray line still is.
fn holds_only_disc_keys(bytes: &[u8]) -> bool {
    let list = parse_disc_keys(bytes);
    !list.entries.is_empty()
        && !list
            .entries
            .iter()
            .filter_map(|entry| entry.label.as_deref())
            .any(|label| {
                is_switch_key_name(&label.to_ascii_lowercase())
                    || label.eq_ignore_ascii_case(KEY_X_0X3D)
                    || ConsoleKey::ALL
                        .iter()
                        .any(|key| key.name().eq_ignore_ascii_case(label))
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeysError;
    use std::collections::HashSet;
    use std::fs;
    use std::path::Path;
    use tempfile::tempdir;

    const ZEROS_32: &str = "00000000000000000000000000000000";

    const EXPECTED: &[(&str, usize)] = &[
        ("common0", 16),
        ("common1", 16),
        ("common2", 16),
        ("common3", 16),
        ("common4", 16),
        ("common5", 16),
        ("slot0x2CKeyX", 16),
        ("slot0x25KeyX", 16),
        ("slot0x18KeyX", 16),
        ("slot0x1BKeyX", 16),
        ("3ds_fixed_system_key", 16),
        ("generator", 16),
        ("3ds_title_key_secret", 10),
        ("3ds_title_key_password", 6),
        ("nds_blowfish_table", 0x1048),
        ("wii_common_key", 16),
        ("wii_korean_common_key", 16),
        ("vwii_common_key", 16),
        ("wiiu_common_key", 16),
        ("wiiu_title_key_secret", 10),
        ("wiiu_title_key_password", 6),
        ("psp_kirk7_key_38", 16),
        ("psp_kirk7_key_39", 16),
        ("psp_kirk7_key_63", 16),
        ("psp_amctrl_hash_key_3", 16),
        ("psp_amctrl_hash_key_4", 16),
        ("psp_amctrl_hash_key_5", 16),
        ("psp_pops_multidisc_table", 64),
        ("psp_pkg_key", 16),
        ("ps3_pkg_key", 16),
        ("vita_pkg_key_2", 16),
        ("vita_pkg_key_3", 16),
        ("vita_pkg_key_4", 16),
        ("vita_pfs_hmac_key", 20),
        ("vita_pfs_contract_key", 16),
        ("ps4_pkg_entry_key_3", 256),
        ("ps4_pkg_image_key", 256),
        ("xbox360_xex_retail_key", 16),
    ];

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn all_names_are_unique_and_match_the_spec_table() {
        let actual: Vec<_> = ConsoleKey::ALL
            .iter()
            .copied()
            .map(|k| (k.name(), k.len()))
            .collect();
        let names: HashSet<_> = actual.iter().map(|(name, _)| *name).collect();

        assert_eq!(names.len(), actual.len());
        assert_eq!(actual.len(), EXPECTED.len());
        for expected in EXPECTED {
            assert!(
                actual.contains(expected),
                "missing or wrong length: {expected:?}"
            );
        }
    }

    #[test]
    fn key_file_with_only_unknown_names_is_ok_and_empty() {
        let dir = tempdir().unwrap();
        let text = format!("header_key = {ZEROS_32}\nmaster_key_00 = {ZEROS_32}\n");
        let path = write(dir.path(), "prod.keys", text.as_bytes());

        assert!(load_key_file(&path).unwrap().is_empty());
    }

    #[test]
    fn wrong_length_value_is_bad_value() {
        let dir = tempdir().unwrap();
        let path = write(dir.path(), "wii.keys", b"# c\nwii_common_key = 0011\n");

        let err = load_key_file(&path).unwrap_err();

        assert!(matches!(err, KeysError::BadValue { line: 2, .. }));
    }

    #[test]
    fn right_length_wrong_value_is_wrong_key() {
        let dir = tempdir().unwrap();
        let text = format!("wii_common_key = {ZEROS_32}\n");
        let path = write(dir.path(), "wii.keys", text.as_bytes());

        let err = load_key_file(&path).unwrap_err();

        assert!(matches!(err, KeysError::WrongKey { .. }));
    }

    #[test]
    fn name_match_is_case_insensitive() {
        let dir = tempdir().unwrap();
        let text = format!("WII_COMMON_KEY = {ZEROS_32}\n");
        let path = write(dir.path(), "wii.keys", text.as_bytes());

        let err = load_key_file(&path).unwrap_err();

        assert!(matches!(err, KeysError::WrongKey { .. }));
    }

    #[test]
    fn sixteen_zero_bytes_is_unrecognized() {
        let dir = tempdir().unwrap();
        let path = write(dir.path(), "common.key", &[0u8; 16]);

        let err = load_key_file(&path).unwrap_err();

        assert!(matches!(err, KeysError::Unrecognized(_)));
    }

    #[test]
    fn non_text_binary_of_other_size_is_an_error() {
        let dir = tempdir().unwrap();
        let path = write(dir.path(), "blob.bin", &[0xFF; 100]);

        assert!(load_key_file(&path).is_err());
    }

    #[test]
    fn prepare_explicit_missing_file_is_missing() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("nope.keys");

        let err = prepare(Some(&missing), None, None).unwrap_err();

        assert!(matches!(err, KeysError::Missing(_)));
    }

    #[test]
    fn reroute_disc_key_moves_a_disc_key_only_keys_file_to_key() {
        let dir = tempdir().unwrap();
        let dkey = write(dir.path(), "game.dkey", format!("{ZEROS_32}\n").as_bytes());
        let prod = write(
            dir.path(),
            "prod.keys",
            format!("master_key_00 = {ZEROS_32}\n").as_bytes(),
        );

        let (mut keys, mut key) = (Some(dkey.clone()), None);
        assert!(reroute_disc_key(&mut keys, &mut key).is_some());
        assert_eq!((keys, key), (None, Some(dkey.clone())));

        let (mut keys, mut key) = (Some(prod.clone()), None);
        assert!(reroute_disc_key(&mut keys, &mut key).is_none());
        assert_eq!((keys, key), (Some(prod), None));

        let other = dir.path().join("other.key");
        let (mut keys, mut key) = (Some(dkey.clone()), Some(other.clone()));
        assert!(reroute_disc_key(&mut keys, &mut key).is_none());
        assert_eq!((keys, key), (Some(dkey), Some(other)));
    }

    #[test]
    fn reroute_disc_key_keeps_key_files_and_missing_paths_as_keys() {
        let dir = tempdir().unwrap();
        let hex = "00112233445566778899aabbccddeeff";
        let cases = [
            (
                "prod.keys",
                format!("header_key = 0000\n").into_bytes(),
                false,
            ),
            ("wii.keys", b"wii_common_key = 00\n".to_vec(), false),
            (
                "aes_keys.txt",
                format!("slot0x3DKeyX = {hex}\nbroken\n").into_bytes(),
                false,
            ),
            (
                "keys.txt",
                format!("# Wii U\nstray\n{hex}\n").into_bytes(),
                true,
            ),
            ("game.dkey", hex.as_bytes().to_vec(), true),
            ("raw.key", vec![0x5a; 16], true),
            (
                "ps3_disc.keys",
                format!("Game = {hex}\n").into_bytes(),
                true,
            ),
        ];
        for (name, contents, rerouted) in cases {
            let path = write(dir.path(), name, &contents);
            let (mut keys, mut key) = (Some(path.clone()), None);
            assert_eq!(
                reroute_disc_key(&mut keys, &mut key).is_some(),
                rerouted,
                "{name}"
            );
            let want = if rerouted {
                (None, Some(path))
            } else {
                (Some(path), None)
            };
            assert_eq!((keys, key), want, "{name}");
        }
        let missing = dir.path().join("missing.keys");
        let (mut keys, mut key) = (Some(missing.clone()), None);
        assert!(reroute_disc_key(&mut keys, &mut key).is_none());
        assert_eq!((keys, key), (Some(missing), None));
    }

    #[test]
    fn prepare_explicit_wrong_key_propagates() {
        let dir = tempdir().unwrap();
        let text = format!("wii_common_key = {ZEROS_32}\n");
        let path = write(dir.path(), "wii.keys", text.as_bytes());

        assert!(prepare(Some(&path), None, None).is_err());
    }

    #[test]
    fn prepare_discovered_problems_only_warn() {
        let dir = tempdir().unwrap();
        let text = format!("wii_common_key = {ZEROS_32}\n");
        write(dir.path(), "wii.keys", text.as_bytes());
        let input = dir.path().join("game.iso");

        assert!(prepare(None, Some(&input), None).is_ok());
    }

    #[test]
    fn prepare_explicit_file_without_any_known_key_is_ignored_with_a_note() {
        let dir = tempdir().unwrap();
        let path = write(dir.path(), "notes.keys", b"something_else = 00\n");

        let notes = prepare_noted(Some(&path), None, None).unwrap();

        assert!(notes[0].contains("notes.keys"), "{notes:?}");
        // Every caller gets it, and the logging prepare stays quiet after.
        assert_eq!(prepare_noted(Some(&path), None, None).unwrap(), notes);
        assert!(!first_time(&notes[0]));
    }

    #[test]
    fn prepare_explicit_switch_keys_file_is_used_only_where_prod_keys_is() {
        let dir = tempdir().unwrap();
        let text = format!("header_key = {ZEROS_32}{ZEROS_32}\nmaster_key_00 = {ZEROS_32}\n");
        let path = write(dir.path(), "prod.keys", text.as_bytes());

        assert!(prepare_any_noted(Some(&path), None).unwrap().is_empty());
        for console in [None, Some(Console::N3ds)] {
            let notes = prepare_noted(Some(&path), None, console).unwrap();
            assert!(notes[0].contains("prod.keys"), "{notes:?}");
        }
    }

    #[test]
    fn prepare_explicit_disc_key_file_is_ignored_with_a_note() {
        let dir = tempdir().unwrap();
        let dkey = write(dir.path(), "game.dkey", format!("{ZEROS_32}\n").as_bytes());
        let raw = write(dir.path(), "game.key", &[0x5a; 16]);
        let list = format!("header\nGame = {ZEROS_32}\n");
        let list = write(dir.path(), "ps3_disc.keys", list.as_bytes());

        for path in [dkey, raw, list] {
            assert!(!prepare_noted(Some(&path), None, None).unwrap().is_empty());
        }
        // A key file with a broken line still names the line.
        let text = format!("slot0x3DKeyX = {ZEROS_32}\nbroken\n");
        let path = write(dir.path(), "aes_keys.txt", text.as_bytes());
        assert!(matches!(
            prepare(Some(&path), None, None),
            Err(KeysError::Syntax { .. })
        ));
    }

    #[test]
    fn keys_for_passes_unreadable_files_and_drops_other_files_without_a_console() {
        let dir = tempdir().unwrap();
        let prod = write(
            dir.path(),
            "prod.keys",
            format!("header_key = {ZEROS_32}{ZEROS_32}\n").as_bytes(),
        );
        let missing = dir.path().join("missing.keys");

        assert_eq!(keys_for(Some(&prod), Some(Console::Wii)), None);
        assert_eq!(
            keys_for(Some(&missing), Some(Console::Wii)),
            Some(missing.as_path())
        );
        assert_eq!(keys_for(Some(&missing), None), None);
        assert_eq!(keys_for(None, Some(Console::Wii)), None);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn keys_for_passes_a_file_only_to_its_console() {
        let dir = tempdir().unwrap();
        let text = format!(
            "psp_kirk7_key_38 = {}\n",
            hex::encode(embedded(ConsoleKey::PspKirk7Key38))
        );
        let psp = write(dir.path(), "psp.keys", text.as_bytes());

        assert_eq!(
            keys_for(Some(&psp), Some(Console::Psp)),
            Some(psp.as_path())
        );
        assert_eq!(keys_for(Some(&psp), Some(Console::N3ds)), None);
    }

    #[test]
    fn common_key_y_without_slot_0x3d_key_x_needs_it() {
        let dir = tempdir().unwrap();
        let text = format!("common0 = {ZEROS_32}\n");
        let path = write(dir.path(), "aes_keys.txt", text.as_bytes());

        let err = load_key_file(&path).unwrap_err();

        assert!(matches!(err, KeysError::Needs { .. }));
    }

    /// The PS4's own package key comes from the user in every build, so a
    /// PS4 operation searches for it, and a bad one is not passed over in
    /// silence.
    #[test]
    fn a_ps4_operation_searches_for_ps4_keys_in_every_build() {
        let dir = tempdir().unwrap();
        let input = dir.path().join("game.pkg");
        let text = format!("ps4_pkg_entry_key_3 = {}\n", "00".repeat(256));
        write(dir.path(), "ps4.keys", text.as_bytes());

        let notes = prepare_noted(None, Some(&input), Some(Console::Ps4)).unwrap();

        assert!(notes[0].contains("ps4_pkg_entry_key_3"), "{notes:?}");
        assert_ne!(get(ConsoleKey::Ps4PkgEntryKey3), Some([0; 256].as_slice()));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn an_operation_with_embedded_keys_searches_for_no_key_file() {
        let dir = tempdir().unwrap();
        let input = dir.path().join("game.iso");
        for name in ["ps4.keys", "wii.keys"] {
            write(dir.path(), name, b"broken\n");
        }

        for console in [None, Some(Console::Wii)] {
            let notes = prepare_noted(None, Some(&input), console).unwrap();
            assert!(notes.is_empty(), "{notes:?}");
        }
    }

    /// Every console key a build with embedded keys carries.
    #[cfg(feature = "embedded-keys")]
    fn embedded_keys() -> impl Iterator<Item = ConsoleKey> {
        ConsoleKey::ALL
            .iter()
            .copied()
            .filter(|&key| key != ConsoleKey::Ps4PkgEntryKey3)
    }

    /// The embedded constant each console key is checked against.
    #[cfg(feature = "embedded-keys")]
    fn embedded(key: ConsoleKey) -> Vec<u8> {
        use crate::nintendo::ctr::constants as ctr;
        use crate::nintendo::{ntr, rvl, wup};
        use crate::sony::{ps4, psp, psx, vita};

        let common = |i: usize| ctr::CTR_COMMON_KEYS_HEX.unwrap()[i].to_vec();
        match key {
            ConsoleKey::CtrCommon0 => common(0),
            ConsoleKey::CtrCommon1 => common(1),
            ConsoleKey::CtrCommon2 => common(2),
            ConsoleKey::CtrCommon3 => common(3),
            ConsoleKey::CtrCommon4 => common(4),
            ConsoleKey::CtrCommon5 => common(5),
            ConsoleKey::CtrKeyX2C => ctr::CTR_KEY_0X2C.to_be_bytes().to_vec(),
            ConsoleKey::CtrKeyX25 => ctr::CTR_KEY_0X25.to_be_bytes().to_vec(),
            ConsoleKey::CtrKeyX18 => ctr::CTR_KEY_0X18.to_be_bytes().to_vec(),
            ConsoleKey::CtrKeyX1B => ctr::CTR_KEY_0X1B.to_be_bytes().to_vec(),
            ConsoleKey::CtrGenerator => ctr::CTR_KEY_SCRAMBLE_C.unwrap().to_be_bytes().to_vec(),
            ConsoleKey::CtrFixedSystemKey => ctr::CTR_FIXED_SYS.to_be_bytes().to_vec(),
            ConsoleKey::CtrTitleKeySecret => {
                hex::decode(ctr::CTR_TITLE_KEY_SECRET.unwrap()).unwrap()
            }
            ConsoleKey::CtrTitleKeyPassword => ctr::CTR_DEFAULT_TITLE_KEY_PASSWORD
                .unwrap()
                .as_bytes()
                .to_vec(),
            ConsoleKey::NdsBlowfishTable => ntr::embedded_keys::blowfish_table().unwrap().to_vec(),
            ConsoleKey::WiiCommonKey => rvl::common_keys::WII_COMMON_KEY.unwrap().to_vec(),
            ConsoleKey::WiiKoreanCommonKey => {
                rvl::common_keys::WII_KOREAN_COMMON_KEY.unwrap().to_vec()
            }
            ConsoleKey::VwiiCommonKey => rvl::common_keys::VWII_COMMON_KEY.unwrap().to_vec(),
            ConsoleKey::WiiUCommonKey => wup::common_keys::WII_U_COMMON_KEY.unwrap().to_vec(),
            ConsoleKey::WiiUTitleKeySecret => {
                hex::decode(wup::title_key_derive::SECRET_HEX.unwrap()).unwrap()
            }
            ConsoleKey::WiiUTitleKeyPassword => wup::title_key_derive::PASSWORD.unwrap().to_vec(),
            ConsoleKey::PspKirk7Key38 => psp::kirk::KIRK7_KEY_0X38.unwrap().to_vec(),
            ConsoleKey::PspKirk7Key39 => psp::kirk::KIRK7_KEY_0X39.unwrap().to_vec(),
            ConsoleKey::PspKirk7Key63 => psp::kirk::KIRK7_KEY_0X63.unwrap().to_vec(),
            ConsoleKey::PspAmctrlHashKey3 => psp::amctrl::AMCTL_HASHKEY_3.unwrap().to_vec(),
            ConsoleKey::PspAmctrlHashKey4 => psp::amctrl::AMCTL_HASHKEY_4.unwrap().to_vec(),
            ConsoleKey::PspAmctrlHashKey5 => psp::amctrl::AMCTL_HASHKEY_5.unwrap().to_vec(),
            ConsoleKey::PspPopsMultidiscTable => {
                psx::pbp::format::POPS_MULTIDISC_TABLE.unwrap().to_vec()
            }
            ConsoleKey::PspPkgKey => vita::pkg::PKG_PSP_KEY.unwrap().to_vec(),
            ConsoleKey::Ps3PkgKey => vita::pkg::PKG_PS3_KEY.unwrap().to_vec(),
            ConsoleKey::VitaPkgKey2 => vita::pkg::PKG_VITA_2.unwrap().to_vec(),
            ConsoleKey::VitaPkgKey3 => vita::pkg::PKG_VITA_3.unwrap().to_vec(),
            ConsoleKey::VitaPkgKey4 => vita::pkg::PKG_VITA_4.unwrap().to_vec(),
            ConsoleKey::VitaPfsHmacKey => vita::pfs::HMAC_KEY0.unwrap().to_vec(),
            ConsoleKey::VitaPfsContractKey => vita::pfs::CONTRACT_KEY0.unwrap().to_vec(),
            ConsoleKey::Ps4PkgEntryKey3 => unreachable!("no build embeds it"),
            ConsoleKey::Ps4PkgImageKey => ps4::crypto::PKG_IMAGE_KEY.unwrap().to_vec(),
            ConsoleKey::Xbox360XexRetailKey => crate::microsoft::xex::basefile::RETAIL_KEY
                .unwrap()
                .to_vec(),
        }
    }

    #[test]
    fn scramble_matches_a_synthetic_vector() {
        let key_x = 0x000102030405060708090a0b0c0d0e0f;
        let key_y = 0xf0e0d0c0b0a090807060504030201000;
        let generator = 0x0123456789abcdeffedcba9876543210;

        assert_eq!(
            scramble(key_x, key_y, generator),
            0x823b342d2679040f1a15302b46279099
        );
        assert_eq!(scramble(0, 0, generator), generator.rotate_left(87));
    }

    #[test]
    fn select_prefers_the_stored_value_over_the_embedded_one() {
        let stored = [0x11; 16];

        assert_eq!(select(Some(&stored), Ok([0x22; 16])), Ok(stored));
        assert_eq!(
            select(Some(&stored), Err(embedded_keys::NoEmbeddedKeys)),
            Ok(stored)
        );
        assert_eq!(select::<16>(None, Ok([0x22; 16])), Ok([0x22; 16]));
        assert_eq!(
            select::<16>(None, Err(embedded_keys::NoEmbeddedKeys)),
            Err(embedded_keys::NoEmbeddedKeys)
        );
    }

    /// The KeyY that [`scramble`] turns into `normal` under `key_x`.
    #[cfg(feature = "embedded-keys")]
    fn key_y_for(normal: &[u8], key_x: u128, generator: u128) -> u128 {
        let normal = u128::from_be_bytes(normal.try_into().unwrap());
        normal.rotate_right(87).wrapping_sub(generator) ^ key_x.rotate_left(2)
    }

    #[cfg(feature = "embedded-keys")]
    const SYNTHETIC_KEY_X: u128 = 0x000102030405060708090a0b0c0d0e0f;

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn every_hash_matches_its_embedded_constant() {
        for key in embedded_keys() {
            let value = embedded(key);
            assert_eq!(value.len(), key.len(), "{}", key.name());
            assert!(
                check(Path::new("embedded"), key, &value).is_ok(),
                "{}",
                key.name()
            );
        }
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn every_embedded_constant_loads_from_its_key_file() {
        let dir = tempdir().unwrap();
        let generator = u128::from_be_bytes(embedded(ConsoleKey::CtrGenerator).try_into().unwrap());
        let text_file = |console| match console {
            Console::N3ds => "aes_keys.txt",
            Console::Wii => "wii.keys",
            Console::WiiU => "wiiu.keys",
            Console::Psp => "psp.keys",
            Console::Ps3 => "ps3.keys",
            Console::Vita => "vita.keys",
            Console::Ps4 => "ps4.keys",
            Console::Xbox360 => "xbox360.keys",
            Console::Nds => unreachable!("the DS table comes from bios7.bin"),
        };
        let mut texts = std::collections::BTreeMap::from([(
            "aes_keys.txt",
            format!(":AES\nslot0x3DKeyX = {SYNTHETIC_KEY_X:032X}\n"),
        )]);
        for key in embedded_keys() {
            if key == ConsoleKey::NdsBlowfishTable {
                continue;
            }
            let value = if key.is_common_key_y() {
                format!(
                    "{:032X}",
                    key_y_for(&embedded(key), SYNTHETIC_KEY_X, generator)
                )
            } else {
                hex::encode(embedded(key))
            };
            let text = texts.entry(text_file(key.console())).or_default();
            text.push_str(&format!("{} = {value}\n", key.name()));
        }
        let mut bios = vec![0u8; BIOS7_LEN];
        bios[BIOS7_BLOWFISH_TABLE].copy_from_slice(&embedded(ConsoleKey::NdsBlowfishTable));

        let mut loaded = Vec::new();
        assert_eq!(texts.len(), TEXT_FILES.len());
        for (name, text) in &texts {
            loaded.extend(load_key_file(&write(dir.path(), name, text.as_bytes())).unwrap());
        }
        loaded.extend(load_key_file(&write(dir.path(), "bios7.bin", &bios)).unwrap());

        assert_eq!(loaded.len(), embedded_keys().count());
        for key in embedded_keys() {
            let value = loaded.iter().find(|(k, _)| *k == key).map(|(_, v)| v);
            assert_eq!(value, Some(&embedded(key)), "{}", key.name());
        }
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn raw_common_key_dumps_load_as_their_key() {
        let dir = tempdir().unwrap();
        for (name, key) in [
            ("common-key.bin", ConsoleKey::WiiCommonKey),
            ("common.key", ConsoleKey::WiiUCommonKey),
        ] {
            let path = write(dir.path(), name, &embedded(key));

            assert_eq!(load_key_file(&path).unwrap(), vec![(key, embedded(key))]);
        }
    }

    #[test]
    fn the_raw_blowfish_table_resource_loads_as_the_ds_table() {
        let dir = tempdir().unwrap();
        let table = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../resources/nds_blowfish.bin"
        ));
        let path = write(dir.path(), "nds_blowfish.bin", table);

        assert_eq!(
            load_key_file(&path).unwrap(),
            vec![(ConsoleKey::NdsBlowfishTable, table.to_vec())]
        );

        let mut other = table.to_vec();
        other[0] ^= 1;
        let path = write(dir.path(), "nds_blowfish.bin", &other);
        assert!(matches!(
            load_key_file(&path),
            Err(KeysError::Unrecognized(_))
        ));

        let mut text = b"unknown_name = 00\n".to_vec();
        text.resize(table.len(), b'#');
        let path = write(dir.path(), "wii.keys", &text);
        assert_eq!(load_key_file(&path).unwrap(), vec![]);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn common_key_y_without_generator_uses_the_embedded_one() {
        let dir = tempdir().unwrap();
        let generator = u128::from_be_bytes(embedded(ConsoleKey::CtrGenerator).try_into().unwrap());
        let normal = embedded(ConsoleKey::CtrCommon1);
        let text = format!(
            "slot0x3DKeyX = {SYNTHETIC_KEY_X:032X}\ncommon1 = {:032X}\n",
            key_y_for(&normal, SYNTHETIC_KEY_X, generator)
        );
        let path = write(dir.path(), "aes_keys.txt", text.as_bytes());

        assert_eq!(
            load_key_file(&path).unwrap(),
            vec![(ConsoleKey::CtrCommon1, normal)]
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn prepare_explicit_file_for_another_console_is_ignored_with_a_note() {
        let dir = tempdir().unwrap();
        let text = format!(
            "wii_common_key = {}\n",
            hex::encode(embedded(ConsoleKey::WiiCommonKey))
        );
        let path = write(dir.path(), "wii.keys", text.as_bytes());

        let notes = prepare_noted(Some(&path), None, Some(Console::Psp)).unwrap();

        assert!(notes[0].contains("PSP"), "{notes:?}");
    }
}
