//! PS1/PS2 disc metadata: the boot executable and normalized title id
//! from `SYSTEM.CNF`, plus the ISO9660 volume identifier. [`pbp`] builds
//! PS1 `EBOOT.PBP` files for the PSP's built-in PS1 emulator.

use std::io;

use serde::{Deserialize, Serialize};

use crate::util::iso9660::{SectorSource, Volume, cnf_lines};

pub mod pbp;

/// Metadata read from a PS1 or PS2 disc image.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct PsxInfo {
    /// Console family, `"PS1"` or `"PS2"`.
    pub console: String,
    /// Physical medium of the source disc, `"CD"` or `"DVD"`.
    pub media: String,
    pub boot_executable: Option<String>,
    pub title_id: Option<String>,
    pub volume_id: Option<String>,
    pub version: Option<String>,
    /// Region named by the serial prefix: `NTSC-U`, `PAL` or `NTSC-J`.
    #[serde(default)]
    pub region: Option<String>,
    pub total_sectors: u64,
    /// Logical size of the disc, not of the file or container it came in.
    pub size_bytes: u64,
}

pub(crate) fn read<S: SectorSource>(src: &mut S, volume: &Volume) -> io::Result<PsxInfo> {
    let cnf = volume.read_file(src, "SYSTEM.CNF")?.unwrap_or_default();
    let cnf = String::from_utf8_lossy(&cnf);
    // PS2 boots through BOOT2, PS1 through BOOT; a disc carries one.
    let boot_executable = cnf_value(&cnf, "BOOT2").or_else(|| cnf_value(&cnf, "BOOT"));
    let title_id = boot_executable.as_deref().and_then(normalize_title_id);

    Ok(PsxInfo {
        console: volume.kind.console_label().to_string(),
        media: volume.kind.media_label().to_string(),
        region: title_id
            .as_deref()
            .and_then(region_from_serial)
            .map(str::to_string),
        title_id,
        boot_executable,
        volume_id: (!volume.volume_id.is_empty()).then(|| volume.volume_id.clone()),
        version: cnf_value(&cnf, "VER"),
        total_sectors: volume.total_sectors,
        size_bytes: volume.size_bytes(),
    })
}

/// Value of a `KEY = VALUE` line in `SYSTEM.CNF`; keys match exactly, so
/// `BOOT` never picks up a `BOOT2` line.
fn cnf_value(text: &str, key: &str) -> Option<String> {
    cnf_lines(text.as_bytes())
        .find_map(|(k, v)| (k == key.as_bytes()).then(|| String::from_utf8_lossy(v).into_owned()))
        .filter(|v| !v.is_empty())
}

/// `cdrom0:\SLUS_203.12;1` becomes `SLUS-20312`, as does the root-relative
/// `cdrom:SLUS_203.12;1`. `None` when the boot path's basename is not the
/// four-letter, three-digit, two-digit serial shape, in which case only the
/// boot path itself is reportable.
fn normalize_title_id(boot: &str) -> Option<String> {
    let base = boot.rsplit(['\\', '/', ':']).next()?;
    let base = base.split(';').next()?;
    let (name, digits) = base.split_once('_')?;
    let (high, low) = digits.split_once('.')?;
    let shaped = name.len() == 4
        && name.bytes().all(|b| b.is_ascii_alphabetic())
        && high.len() == 3
        && low.len() == 2
        && high.bytes().chain(low.bytes()).all(|b| b.is_ascii_digit());
    shaped.then(|| format!("{}-{high}{low}", name.to_ascii_uppercase()))
}

/// Region of a normalized serial, read from its four-letter prefix. `None`
/// for prefixes outside this table.
fn region_from_serial(serial: &str) -> Option<&'static str> {
    match serial.get(..4)? {
        "SLUS" | "SCUS" => Some("NTSC-U"),
        "SLES" | "SCES" | "SLED" | "SCED" => Some("PAL"),
        "SLPS" | "SLPM" | "SCPS" => Some("NTSC-J"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_prefixes_name_their_region() {
        for (serial, region) in [
            ("SLUS-20312", Some("NTSC-U")),
            ("SCUS-94301", Some("NTSC-U")),
            ("SLES-50916", Some("PAL")),
            ("SCES-50916", Some("PAL")),
            ("SLED-00001", Some("PAL")),
            ("SCED-00001", Some("PAL")),
            ("SLPS-01567", Some("NTSC-J")),
            ("SLPM-65001", Some("NTSC-J")),
            ("SCPS-10001", Some("NTSC-J")),
            ("SLKA-25001", None),
            ("SL", None),
        ] {
            assert_eq!(region_from_serial(serial), region, "serial: {serial}");
        }
    }

    #[test]
    fn normalizes_boot_paths_to_title_ids() {
        assert_eq!(
            normalize_title_id("cdrom0:\\SLUS_203.12;1").as_deref(),
            Some("SLUS-20312")
        );
        assert_eq!(
            normalize_title_id("cdrom:\\slps_015.67;1").as_deref(),
            Some("SLPS-01567")
        );
        assert_eq!(
            normalize_title_id("cdrom0:/SCES_509.16").as_deref(),
            Some("SCES-50916")
        );
        assert_eq!(
            normalize_title_id("cdrom:SCUS_943.01;1").as_deref(),
            Some("SCUS-94301")
        );
    }

    #[test]
    fn rejects_paths_that_are_not_serials() {
        for boot in [
            "cdrom0:\\BOOT.ELF;1",
            "cdrom0:\\SLUS_20312;1",
            "cdrom0:\\SLUSX_203.12;1",
            "cdrom0:\\SLUS_20.312;1",
            "cdrom0:\\SL1S_203.12;1",
            "cdrom0:\\SLUS_203.1A;1",
        ] {
            assert_eq!(normalize_title_id(boot), None, "boot: {boot}");
        }
    }

    #[test]
    fn cnf_values_match_keys_exactly() {
        let cnf = "BOOT2 = cdrom0:\\SLUS_203.12;1\r\nVER = 1.01\r\nVMODE = NTSC\r\n";
        assert_eq!(
            cnf_value(cnf, "BOOT2").as_deref(),
            Some("cdrom0:\\SLUS_203.12;1")
        );
        assert_eq!(cnf_value(cnf, "BOOT"), None);
        assert_eq!(cnf_value(cnf, "VER").as_deref(), Some("1.01"));
        assert_eq!(cnf_value("VER =\r\n", "VER"), None);
    }

    #[test]
    fn cnf_values_survive_a_utf8_bom() {
        assert_eq!(
            cnf_value("\u{feff}BOOT = cdrom:\\SLUS_999.99;1\r\n", "BOOT").as_deref(),
            Some("cdrom:\\SLUS_999.99;1")
        );
    }

    #[test]
    fn cnf_values_split_on_a_bare_cr() {
        assert_eq!(
            cnf_value("VER = 1.00\rBOOT = cdrom:\\SLUS_999.99;1\r", "BOOT").as_deref(),
            Some("cdrom:\\SLUS_999.99;1")
        );
    }

    #[test]
    fn cnf_values_drop_nul_padding() {
        assert_eq!(
            cnf_value("BOOT = cdrom:\\SLUS_999.99;1\0\0\0", "BOOT").as_deref(),
            Some("cdrom:\\SLUS_999.99;1")
        );
    }
}
