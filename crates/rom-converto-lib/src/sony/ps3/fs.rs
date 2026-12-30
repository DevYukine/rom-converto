//! Minimal ISO9660 reader for the PS3 disc plain region: fetches
//! `/PS3_DISC.SFB` and `/PS3_GAME/PARAM.SFO` in plaintext (no key), and
//! locates files deeper in the tree by path. Walks the PVD and the named
//! directories only; every read is bounded.

use crate::sony::ps3::error::Ps3Result;
use crate::sony::ps3::region::SECTOR_SIZE;
use crate::util::iso9660::{self, SectorSource};

const PVD_SECTOR: u32 = 16;
const MAX_DIR_BYTES: u32 = 1 << 20;
pub(super) const MAX_FILE_BYTES: u32 = 4 << 20;

pub(super) const DISC_SFB: &str = "PS3_DISC.SFB";
pub(super) const PS3_GAME: &str = "PS3_GAME";
pub(super) const PARAM_SFO: &str = "PARAM.SFO";
pub(super) const ICON0_PNG: &str = "ICON0.PNG";
pub(super) const PIC1_PNG: &str = "PIC1.PNG";
pub(super) const MAX_ROOT_ENTRIES: usize = 64;

pub struct PlainFiles {
    pub disc_sfb: Option<Vec<u8>>,
    pub param_sfo: Option<Vec<u8>>,
    pub icon0: Option<Vec<u8>>,
    pub pic1: Option<Vec<u8>>,
    /// `(name, size, is_dir)` for each root directory entry, dot entries
    /// skipped, capped at [`MAX_ROOT_ENTRIES`].
    pub root_entries: Vec<(String, u32, bool)>,
}

#[derive(Clone, Copy)]
struct Entry {
    lba: u32,
    size: u32,
    is_dir: bool,
}

pub fn read_plain_files<S: SectorSource>(reader: &mut S) -> Ps3Result<PlainFiles> {
    let Some(root) = read_root(reader)? else {
        return Ok(PlainFiles {
            disc_sfb: None,
            param_sfo: None,
            icon0: None,
            pic1: None,
            root_entries: Vec::new(),
        });
    };
    let root_dir = read_extent(reader, &root, MAX_DIR_BYTES)?;

    let disc_sfb = match find_in_dir(&root_dir, DISC_SFB) {
        Some(e) if !e.is_dir => Some(read_extent(reader, &e, MAX_FILE_BYTES)?),
        _ => None,
    };

    let (param_sfo, icon0, pic1) = match find_in_dir(&root_dir, PS3_GAME) {
        Some(e) if e.is_dir => {
            let game_dir = read_extent(reader, &e, MAX_DIR_BYTES)?;
            let sfo = match find_in_dir(&game_dir, PARAM_SFO) {
                Some(f) if !f.is_dir => Some(read_extent(reader, &f, MAX_FILE_BYTES)?),
                _ => None,
            };
            // Decorative assets: a corrupt/out-of-range record must not fail
            // the whole info read, and an oversized one is skipped rather
            // than cut to a prefix that still looks like a PNG.
            let icon = match find_in_dir(&game_dir, ICON0_PNG) {
                Some(f) if !f.is_dir && f.size <= MAX_FILE_BYTES => {
                    read_extent(reader, &f, MAX_FILE_BYTES).ok()
                }
                _ => None,
            };
            let pic1 = match find_in_dir(&game_dir, PIC1_PNG) {
                Some(f) if !f.is_dir && f.size <= MAX_FILE_BYTES => {
                    read_extent(reader, &f, MAX_FILE_BYTES).ok()
                }
                _ => None,
            };
            (sfo, icon, pic1)
        }
        _ => (None, None, None),
    };

    let root_entries = dir_entries(&root_dir, MAX_ROOT_ENTRIES);

    Ok(PlainFiles {
        disc_sfb,
        param_sfo,
        icon0,
        pic1,
        root_entries,
    })
}

/// First LBA of the non-empty file at `path`, a `/`-separated path from
/// the root such as `PS3_GAME/USRDIR/EBOOT.BIN`. `Ok(None)` when the image
/// is not ISO9660 or the file is missing or empty.
pub(crate) fn file_start_lba<S: SectorSource>(
    reader: &mut S,
    path: &str,
) -> Ps3Result<Option<u32>> {
    let Some(mut dir) = read_root(reader)? else {
        return Ok(None);
    };
    let mut names = path.split('/');
    let file = names.next_back().unwrap_or_default();
    for name in names {
        match find_in_dir(&read_extent(reader, &dir, MAX_DIR_BYTES)?, name) {
            Some(e) if e.is_dir => dir = e,
            _ => return Ok(None),
        }
    }
    Ok(
        match find_in_dir(&read_extent(reader, &dir, MAX_DIR_BYTES)?, file) {
            Some(e) if !e.is_dir && e.size > 0 => Some(e.lba),
            _ => None,
        },
    )
}

/// `Ok(None)` when the image is not ISO9660.
fn read_root<S: SectorSource>(reader: &mut S) -> Ps3Result<Option<Entry>> {
    let mut pvd = [0u8; SECTOR_SIZE];
    reader.read_sector(PVD_SECTOR, &mut pvd)?;
    if &pvd[1..6] != b"CD001" {
        return Ok(None);
    }
    Ok(record_fields(&pvd[156..190]))
}

fn read_extent<S: SectorSource>(reader: &mut S, entry: &Entry, cap: u32) -> Ps3Result<Vec<u8>> {
    Ok(iso9660::read_extent(reader, entry.lba, entry.size, cap)?)
}

fn record_fields(rec: &[u8]) -> Option<Entry> {
    if rec.len() < 34 {
        return None;
    }
    Some(Entry {
        lba: u32::from_le_bytes(rec[2..6].try_into().expect("4-byte slice")),
        size: u32::from_le_bytes(rec[10..14].try_into().expect("4-byte slice")),
        is_dir: rec[25] & 0x02 != 0,
    })
}

fn find_in_dir(dir: &[u8], name: &str) -> Option<Entry> {
    let mut off = 0usize;
    while off < dir.len() {
        let rec_len = dir[off] as usize;
        if rec_len == 0 {
            // A zero length byte pads out the rest of the logical sector.
            off = (off / SECTOR_SIZE + 1) * SECTOR_SIZE;
            continue;
        }
        if rec_len < 34 || off + rec_len > dir.len() {
            break;
        }
        let rec = &dir[off..off + rec_len];
        let name_len = rec[32] as usize;
        if 33 + name_len <= rec_len && name_matches(&rec[33..33 + name_len], name) {
            return record_fields(rec);
        }
        off += rec_len;
    }
    None
}

fn name_matches(raw: &[u8], name: &str) -> bool {
    let end = raw.iter().position(|&b| b == b';').unwrap_or(raw.len());
    raw[..end].eq_ignore_ascii_case(name.as_bytes())
}

/// Lists `(name, size, is_dir)` for a directory's records, skipping the two
/// dot entries and stopping at `cap` entries.
fn dir_entries(dir: &[u8], cap: usize) -> Vec<(String, u32, bool)> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off < dir.len() && out.len() < cap {
        let rec_len = dir[off] as usize;
        if rec_len == 0 {
            // A zero length byte pads out the rest of the logical sector.
            off = (off / SECTOR_SIZE + 1) * SECTOR_SIZE;
            continue;
        }
        if rec_len < 34 || off + rec_len > dir.len() {
            break;
        }
        let rec = &dir[off..off + rec_len];
        let name_len = rec[32] as usize;
        if 33 + name_len <= rec_len {
            let raw = &rec[33..33 + name_len];
            if raw != [0u8]
                && raw != [1u8]
                && let Some(entry) = record_fields(rec)
            {
                let end = raw.iter().position(|&b| b == b';').unwrap_or(raw.len());
                let name = String::from_utf8_lossy(&raw[..end]).into_owned();
                out.push((name, entry.size, entry.is_dir));
            }
        }
        off += rec_len;
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::sony::ps3::crypto::encrypt_sector;

    /// An in-memory image read as 2048-byte sectors.
    pub struct MemSectors(pub Vec<u8>);

    impl SectorSource for MemSectors {
        fn read_sector(&mut self, lba: u32, buf: &mut [u8; SECTOR_SIZE]) -> std::io::Result<()> {
            let at = lba as usize * SECTOR_SIZE;
            let sector = self
                .0
                .get(at..at + SECTOR_SIZE)
                .ok_or(std::io::ErrorKind::UnexpectedEof)?;
            buf.copy_from_slice(sector);
            Ok(())
        }

        fn total_sectors(&self) -> u64 {
            (self.0.len() / SECTOR_SIZE) as u64
        }
    }

    fn both_endian_u32(buf: &mut [u8], off: usize, v: u32) {
        buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
        buf[off + 4..off + 8].copy_from_slice(&v.to_be_bytes());
    }

    fn dir_record(out: &mut Vec<u8>, name: &[u8], lba: u32, size: u32, is_dir: bool) {
        let rec_len = (33 + name.len() + 1) & !1;
        let mut rec = vec![0u8; rec_len];
        rec[0] = rec_len as u8;
        both_endian_u32(&mut rec, 2, lba);
        both_endian_u32(&mut rec, 10, size);
        rec[25] = if is_dir { 0x02 } else { 0 };
        rec[32] = name.len() as u8;
        rec[33..33 + name.len()].copy_from_slice(name);
        out.extend_from_slice(&rec);
    }

    fn put(iso: &mut [u8], lba: u32, data: &[u8]) {
        let at = lba as usize * SECTOR_SIZE;
        iso[at..at + data.len()].copy_from_slice(data);
    }

    /// A real, minimal (1x1) PNG so `Image::from_png` parses it as a valid image.
    pub const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0x64,
        0xF8, 0xCF, 0x50, 0x0F, 0x00, 0x03, 0x86, 0x01, 0x80, 0x5A, 0x34, 0x7D, 0x6B, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    /// Sector of `PS3_GAME/LICDIR/LIC.DAT`.
    pub const LIC_LBA: u32 = 24;
    /// Sector of `PS3_GAME/USRDIR/EBOOT.BIN`, right after `LIC.DAT`.
    pub const EBOOT_LBA: u32 = 25;

    /// Root + PS3_DISC.SFB + PS3_GAME/PARAM.SFO plus the magic files
    /// across fixed sectors.
    pub fn build_ps3_iso(sfb: &[u8], sfo: &[u8]) -> Vec<u8> {
        build_ps3_iso_with_icon(sfb, sfo, &[])
    }

    /// Same as [`build_ps3_iso`] but also writes `PS3_GAME/ICON0.PNG` when
    /// `icon` is non-empty. `PS3_GAME/LICDIR/LIC.DAT` and
    /// `PS3_GAME/USRDIR/EBOOT.BIN` hold one sector each, starting with
    /// their clear magic.
    pub fn build_ps3_iso_with_icon(sfb: &[u8], sfo: &[u8], icon: &[u8]) -> Vec<u8> {
        build_ps3_iso_with_art(sfb, sfo, icon, &[])
    }

    /// Same as [`build_ps3_iso_with_icon`] but also writes
    /// `PS3_GAME/PIC1.PNG` in one extra trailing sector when `pic1` is
    /// non-empty, so every other sector keeps its place.
    pub fn build_ps3_iso_with_art(sfb: &[u8], sfo: &[u8], icon: &[u8], pic1: &[u8]) -> Vec<u8> {
        const ROOT_LBA: u32 = 17;
        const SFB_LBA: u32 = 18;
        const GAME_LBA: u32 = 19;
        const SFO_LBA: u32 = 20;
        const ICON_LBA: u32 = 21;
        const LICDIR_LBA: u32 = 22;
        const USRDIR_LBA: u32 = 23;
        const PIC1_LBA: u32 = EBOOT_LBA + 1;
        let sector = SECTOR_SIZE as u32;
        let sectors = if pic1.is_empty() {
            PIC1_LBA
        } else {
            PIC1_LBA + 1
        };
        let mut iso = vec![0u8; sectors as usize * SECTOR_SIZE];

        let pvd = &mut iso[16 * SECTOR_SIZE..17 * SECTOR_SIZE];
        pvd[0] = 1;
        pvd[1..6].copy_from_slice(b"CD001");
        let root = &mut pvd[156..190];
        root[0] = 34;
        both_endian_u32(root, 2, ROOT_LBA);
        both_endian_u32(root, 10, sector);
        root[25] = 0x02;
        root[32] = 1;

        let mut rd = Vec::new();
        dir_record(&mut rd, &[0], ROOT_LBA, sector, true);
        dir_record(&mut rd, &[1], ROOT_LBA, sector, true);
        dir_record(&mut rd, b"PS3_DISC.SFB;1", SFB_LBA, sfb.len() as u32, false);
        dir_record(&mut rd, b"PS3_GAME", GAME_LBA, sector, true);
        put(&mut iso, ROOT_LBA, &rd);

        let mut gd = Vec::new();
        dir_record(&mut gd, &[0], GAME_LBA, sector, true);
        dir_record(&mut gd, &[1], ROOT_LBA, sector, true);
        dir_record(&mut gd, b"PARAM.SFO;1", SFO_LBA, sfo.len() as u32, false);
        if !icon.is_empty() {
            dir_record(&mut gd, b"ICON0.PNG;1", ICON_LBA, icon.len() as u32, false);
        }
        if !pic1.is_empty() {
            dir_record(&mut gd, b"PIC1.PNG;1", PIC1_LBA, pic1.len() as u32, false);
        }
        dir_record(&mut gd, b"LICDIR", LICDIR_LBA, sector, true);
        dir_record(&mut gd, b"USRDIR", USRDIR_LBA, sector, true);
        put(&mut iso, GAME_LBA, &gd);

        let mut ld = Vec::new();
        dir_record(&mut ld, &[0], LICDIR_LBA, sector, true);
        dir_record(&mut ld, &[1], GAME_LBA, sector, true);
        dir_record(&mut ld, b"LIC.DAT;1", LIC_LBA, sector, false);
        put(&mut iso, LICDIR_LBA, &ld);

        let mut ud = Vec::new();
        dir_record(&mut ud, &[0], USRDIR_LBA, sector, true);
        dir_record(&mut ud, &[1], GAME_LBA, sector, true);
        dir_record(&mut ud, b"EBOOT.BIN;1", EBOOT_LBA, sector, false);
        put(&mut iso, USRDIR_LBA, &ud);

        put(&mut iso, SFB_LBA, sfb);
        put(&mut iso, SFO_LBA, sfo);
        put(&mut iso, ICON_LBA, icon);
        put(&mut iso, PIC1_LBA, pic1);
        for (lba, magic) in [(LIC_LBA, &b"PS3LICDA"[..]), (EBOOT_LBA, b"SCE\0")] {
            let mut data: Vec<u8> = (0..SECTOR_SIZE).map(|i| (i % 251) as u8).collect();
            data[..magic.len()].copy_from_slice(magic);
            put(&mut iso, lba, &data);
        }
        iso
    }

    /// [`build_ps3_iso`] plus one trailing sector and a sector 0 region
    /// table whose one encrypted region is `LIC.DAT` and `EBOOT.BIN`,
    /// encrypted with `key` when given.
    pub fn build_ps3_game_iso(key: Option<&[u8; 16]>) -> Vec<u8> {
        let mut iso = build_ps3_iso(b"sfb-bytes", b"sfo-bytes");
        iso.resize(iso.len() + SECTOR_SIZE, 0);
        let last = (iso.len() / SECTOR_SIZE) as u32 - 1;
        iso[0..4].copy_from_slice(&2u32.to_be_bytes());
        for (i, v) in [LIC_LBA - 1, EBOOT_LBA + 1, last].iter().enumerate() {
            iso[0x0C + i * 4..0x10 + i * 4].copy_from_slice(&v.to_be_bytes());
        }
        if let Some(key) = key {
            for lba in LIC_LBA..=EBOOT_LBA {
                let at = lba as usize * SECTOR_SIZE;
                encrypt_sector(key, lba, &mut iso[at..at + SECTOR_SIZE]);
            }
        }
        iso
    }

    #[test]
    fn fetches_both_plain_files() {
        let iso = build_ps3_iso(b"sfb-bytes", b"sfo-bytes");
        let files = read_plain_files(&mut MemSectors(iso)).unwrap();
        assert_eq!(files.disc_sfb.unwrap(), b"sfb-bytes");
        assert_eq!(files.param_sfo.unwrap(), b"sfo-bytes");
    }

    #[test]
    fn fetches_icon_and_root_entries() {
        let iso = build_ps3_iso_with_icon(b"sfb-bytes", b"sfo-bytes", TINY_PNG);
        let files = read_plain_files(&mut MemSectors(iso)).unwrap();
        assert_eq!(files.icon0.unwrap(), TINY_PNG);
        let names: Vec<&str> = files
            .root_entries
            .iter()
            .map(|(name, _, _)| name.as_str())
            .collect();
        assert!(names.contains(&"PS3_DISC.SFB"));
        assert!(names.contains(&"PS3_GAME"));
    }

    #[test]
    fn skips_an_oversized_pic1_instead_of_truncating_it() {
        let mut iso = build_ps3_iso_with_art(b"sfb-bytes", b"sfo-bytes", TINY_PNG, TINY_PNG);
        // Room for a capped read to succeed, so only the size check keeps
        // a truncated PIC1 out.
        iso.resize(iso.len() + MAX_FILE_BYTES as usize, 0);
        let game_dir = 19 * SECTOR_SIZE..20 * SECTOR_SIZE;
        let name = iso[game_dir.clone()]
            .windows(10)
            .position(|w| w == b"PIC1.PNG;1")
            .expect("PIC1 record")
            + game_dir.start;
        both_endian_u32(&mut iso, name - 33 + 10, MAX_FILE_BYTES + 1);

        let files = read_plain_files(&mut MemSectors(iso)).unwrap();
        assert!(files.pic1.is_none());
        assert_eq!(files.icon0.unwrap(), TINY_PNG);
        assert_eq!(files.param_sfo.unwrap(), b"sfo-bytes");
    }

    #[test]
    fn locates_files_two_directories_deep() {
        let mut src = MemSectors(build_ps3_iso(b"x", b"y"));
        assert_eq!(
            file_start_lba(&mut src, "PS3_GAME/LICDIR/LIC.DAT").unwrap(),
            Some(LIC_LBA)
        );
        assert_eq!(
            file_start_lba(&mut src, "PS3_GAME/USRDIR/EBOOT.BIN").unwrap(),
            Some(EBOOT_LBA)
        );
        assert_eq!(
            file_start_lba(&mut src, "PS3_GAME/USRDIR/MISSING.BIN").unwrap(),
            None
        );
        assert_eq!(file_start_lba(&mut src, "PS3_GAME/LICDIR").unwrap(), None);
        assert_eq!(
            file_start_lba(&mut src, "PS3_GAME/PARAM.SFO/LIC.DAT").unwrap(),
            None
        );
    }

    #[test]
    fn non_iso_has_no_plain_files() {
        let mut junk = MemSectors(vec![0u8; 21 * SECTOR_SIZE]);
        let files = read_plain_files(&mut junk).unwrap();
        assert!(files.disc_sfb.is_none() && files.param_sfo.is_none());
        assert_eq!(
            file_start_lba(&mut junk, "PS3_GAME/USRDIR/EBOOT.BIN").unwrap(),
            None
        );
    }

    #[test]
    fn malformed_records_do_not_panic() {
        let mut iso = build_ps3_iso(b"x", b"y");
        // Fill the root directory sector with garbage record lengths.
        for b in iso[17 * SECTOR_SIZE..18 * SECTOR_SIZE].iter_mut() {
            *b = 0xFF;
        }
        let files = read_plain_files(&mut MemSectors(iso)).unwrap();
        assert!(files.disc_sfb.is_none() && files.param_sfo.is_none());
    }
}
