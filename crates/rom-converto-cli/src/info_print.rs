use anyhow::Result;
use rom_converto_lib::info::{ArchiveMemberInfo, DiscContent, InfoOutput, InfoResult};
use rom_converto_lib::microsoft::xex::XexInfo;
use rom_converto_lib::sony::ps3::Ps3Source;
use rom_converto_lib::sony::ps4::Ps4Source;
use rom_converto_lib::sony::ps5::Ps5Source;
use std::fmt::Write;

pub struct KeyValueTable {
    rows: Vec<(String, String)>,
    longest_key: usize,
}

impl KeyValueTable {
    pub fn new() -> Self {
        Self {
            rows: Vec::new(),
            longest_key: 0,
        }
    }

    pub fn push<K: Into<String>, V: Into<String>>(&mut self, key: K, value: V) -> &mut Self {
        let k = key.into();
        let v = value.into();
        if k.len() > self.longest_key {
            self.longest_key = k.len();
        }
        self.rows.push((k, v));
        self
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for (k, v) in &self.rows {
            let _ = writeln!(
                &mut out,
                "{:<width$}  {}",
                format!("{}:", k),
                v,
                width = self.longest_key + 1
            );
        }
        out
    }
}

impl Default for KeyValueTable {
    fn default() -> Self {
        Self::new()
    }
}

/// Leading field order shared by every ROM section; keys outside it keep
/// the order the renderer pushed them in.
const ROM_KEY_ORDER: [&str; 6] = [
    "Title",
    "Title ID",
    "Content type",
    "Version",
    "Region",
    "Size",
];

fn order_rom(t: &mut KeyValueTable) {
    t.rows.sort_by_key(|(k, _)| {
        ROM_KEY_ORDER
            .iter()
            .position(|c| c == k)
            .unwrap_or(ROM_KEY_ORDER.len())
    });
}

fn section(out: &mut String, name: &str, t: &KeyValueTable) {
    if t.rows.is_empty() {
        return;
    }
    nested(out, name, &t.render());
}

fn nested(out: &mut String, name: &str, body: &str) {
    out.push_str(&format!("{}:\n", name));
    for line in body.lines() {
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&format!("  {}\n", line));
        }
    }
    out.push('\n');
}

fn format_maker(code: &str, name: Option<&str>) -> String {
    match name {
        Some(n) if !n.is_empty() => format!("{} ({})", code, n),
        _ => code.to_string(),
    }
}

pub fn print(result: &InfoResult, json: bool) -> Result<()> {
    print_input(result, None, json)
}

/// [`print`] that also names the archive member the result was read from.
pub fn print_input(
    result: &InfoResult,
    member: Option<&ArchiveMemberInfo>,
    json: bool,
) -> Result<()> {
    if json {
        let output = InfoOutput {
            archive_member: member.cloned().map(Box::new),
            ..InfoOutput::from(result.clone())
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }
    print!("{}", render(result));
    if let Some(member) = member {
        print!("{}", render_archive_member(member));
    }
    Ok(())
}

fn render_archive_member(member: &ArchiveMemberInfo) -> String {
    let mut t = KeyValueTable::new();
    t.push("Member", member.name.clone());
    t.push("Matching members", format!("{}", member.candidates));
    let mut out = String::new();
    section(&mut out, "Archive", &t);
    out
}

fn render(result: &InfoResult) -> String {
    match result {
        InfoResult::Chd(info) => render_chd(info),
        InfoResult::Cso(info) => render_cso(info),
        InfoResult::Ctr(info) => render_ctr(info),
        InfoResult::Dol(info) => render_dol(info),
        InfoResult::Rvl(info) => render_rvl(info),
        InfoResult::Wad(info) => render_wad(info),
        InfoResult::Wup(info) => render_wup(info),
        InfoResult::Nx(info) => render_nx(info),
        InfoResult::NxFirmware(info) => render_nx_firmware(info),
        InfoResult::Nup(info) => render_nup(info),
        InfoResult::Nxar(info) => render_nxar(info),
        InfoResult::NxRaw(info) => render_nx_raw(info),
        InfoResult::Xbox(info) => render_xbox(info),
        InfoResult::Xenon(info) => render_xenon(info),
        InfoResult::XboxFolder(info) => render_xbox_folder(info),
        InfoResult::God(info) => render_god(info),
        InfoResult::X1z(info) => render_x1z(info),
        InfoResult::Ps3(info) => render_ps3(info),
        InfoResult::Psx(info) => render_psx(info),
        InfoResult::Psp(info) => render_psp(info),
        InfoResult::LaserDisc(info) => render_laserdisc(info),
        InfoResult::Ntr(info) => render_ntr(info),
        InfoResult::Retro(info) => render_retro(info),
        InfoResult::Pbp(info) => render_pbp(info),
        InfoResult::Vpk(info) => render_vpk(info),
        InfoResult::Pkg(info) => render_pkg(info),
        InfoResult::Ps4Pkg(info) => render_ps4_pkg(info),
        InfoResult::Ps5Pkg(info) => render_ps5_pkg(info),
        InfoResult::Disc(info) => render_disc(info),
        InfoResult::Playlist(info) => render_playlist(info),
    }
}

fn render_playlist(info: &rom_converto_lib::info::PlaylistInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push("Format", "M3U playlist");
    c.push(
        "Entries",
        if info.truncated {
            format!("{} read, more not read", info.entries.len())
        } else {
            format!("{}", info.entries.len())
        },
    );

    let mut out = String::new();
    section(&mut out, "Container", &c);
    for (n, entry) in info.entries.iter().enumerate() {
        let body = match (&entry.info, &entry.error) {
            (Some(inner), _) => render(inner),
            (None, error) => format!("Error: {}\n", error.as_deref().unwrap_or("unreadable")),
        };
        nested(
            &mut out,
            &format!("Entry {}: {}", n + 1, entry.path),
            body.trim_end(),
        );
    }
    out
}

fn render_cso(info: &rom_converto_lib::info::CsoInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push("Format", format!("{} v{}", info.format, info.version));
    c.push("Block size", format!("{} bytes", info.block_size));
    c.push("Index shift", format!("{}", info.index_shift));
    c.push(
        "Blocks",
        format!("{} ({} stored raw)", info.block_count, info.raw_block_count),
    );
    c.push("Uncompressed bytes", format!("{}", info.uncompressed_size));
    c.push("Physical bytes", format!("{}", info.physical_bytes));
    c.push(
        "Compression ratio",
        format!("{:.2}%", info.compression_ratio),
    );

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &disc_rom_table(info.content.as_ref()));
    if let Some(DiscContent::Ps3(ps3)) = &info.content {
        ps3_root_files(&mut out, ps3);
    }
    out
}

fn render_chd(info: &rom_converto_lib::info::ChdInfo) -> String {
    use rom_converto_lib::disc::chd::info::ChdMedia;

    let mut c = KeyValueTable::new();
    c.push("Format", format!("CHD v{}", info.version));
    if let Some(media) = info.media {
        c.push(
            "Media",
            match media {
                ChdMedia::Cd => "CD",
                ChdMedia::GdRom => "GD-ROM",
                ChdMedia::Dvd => "DVD",
                ChdMedia::LaserDisc => "LaserDisc",
                ChdMedia::HardDisk => "Hard disk",
            },
        );
    }
    if info.compressors.is_empty() {
        c.push("Compressors", "(none)");
    } else {
        c.push("Compressors", info.compressors.join(", "));
    }
    c.push("Hunk size", format!("{} bytes", info.hunk_bytes));
    c.push("Unit size", format!("{} bytes", info.unit_bytes));
    c.push("Hunks", format!("{}", info.hunk_count));
    c.push("Logical bytes", format!("{}", info.logical_bytes));
    c.push("Physical bytes", format!("{}", info.physical_bytes));
    c.push(
        "Compression ratio",
        format!("{:.2}%", info.compression_ratio),
    );
    if let Some(raw_sha1) = &info.raw_sha1 {
        c.push("Raw SHA1", raw_sha1.clone());
    }
    if let Some(sha1) = &info.sha1 {
        c.push("SHA1", sha1.clone());
    }
    if let Some(md5) = &info.md5 {
        c.push("MD5", md5.clone());
    }
    if let Some(parent) = &info.parent_sha1 {
        c.push("Parent SHA1", parent.clone());
    }
    if let Some(parent_md5) = &info.parent_md5 {
        c.push("Parent MD5", parent_md5.clone());
    }
    if let Some(vers) = &info.version_string {
        c.push("chdman version", vers.clone());
    }
    if let Some(dvd) = &info.dvd {
        let layer = match dvd.layer_class {
            rom_converto_lib::disc::chd::info::DvdLayerClass::SingleLayer => {
                "single-layer (4.7 GB)"
            }
            rom_converto_lib::disc::chd::info::DvdLayerClass::DualLayer => "dual-layer (8.5 GB)",
        };
        c.push(
            "DVD geometry",
            format!("{} sectors, {}", dvd.total_sectors, layer),
        );
    }
    if let Some(hd) = &info.hard_disk {
        c.push(
            "Hard disk",
            format!(
                "{} cyl, {} heads, {} sectors, {} bytes/sector",
                hd.cylinders, hd.heads, hd.sectors, hd.sector_bytes
            ),
        );
    }

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &disc_rom_table(info.content.as_ref()));
    if let Some(DiscContent::Ps3(ps3)) = &info.content {
        ps3_root_files(&mut out, ps3);
    }

    if let Some(ld) = &info.ld {
        out.push_str("\nLaserDisc:\n");
        let mut l = KeyValueTable::new();
        l.push("FPS", format!("{:.3}", ld.frame_rate));
        l.push("Duration", format!("{:.1}s", ld.duration_seconds));
        l.push("Field size", format!("{}x{}", ld.width, ld.height));
        l.push("Interlaced", if ld.interlaced { "yes" } else { "no" });
        l.push(
            "Audio",
            format!("{} ch, {} Hz", ld.channels, ld.sample_rate),
        );
        l.push("Fields", format!("{}", ld.frame_count));
        out.push_str(&l.render());

        if let Some(vbi) = &ld.vbi {
            use rom_converto_lib::disc::chd::info::LdDiscType;
            out.push_str("\nVBI:\n");
            let mut v = KeyValueTable::new();
            v.push(
                "Disc type",
                match vbi.disc_type {
                    LdDiscType::Cav => "CAV",
                    LdDiscType::Clv => "CLV",
                    LdDiscType::Unknown => "unknown",
                },
            );
            if let (Some(min), Some(max)) = (vbi.cav_picture_min, vbi.cav_picture_max) {
                v.push("CAV picture range", format!("{}-{}", min, max));
            }
            if let (Some(start), Some(end)) = (&vbi.clv_start_time, &vbi.clv_end_time) {
                v.push(
                    "CLV time range",
                    format!(
                        "{}:{:02}-{}:{:02}",
                        start.hours, start.minutes, end.hours, end.minutes
                    ),
                );
            }
            if let (Some(min), Some(max)) = (vbi.chapter_min, vbi.chapter_max) {
                v.push("Chapters", format!("{}-{}", min, max));
            }
            v.push("White flags", format!("{}", vbi.white_flag_count));
            v.push(
                "Lead-in / lead-out",
                format!("{} / {}", vbi.lead_in, vbi.lead_out),
            );
            out.push_str(&v.render());
        }
    }

    if !info.tracks.is_empty() {
        let mut inner = String::from("Tracks:\n");
        for tr in &info.tracks {
            let postgap = tr
                .postgap
                .map(|p| format!(" postgap={}", p))
                .unwrap_or_default();
            let subtype = tr
                .subtype
                .as_deref()
                .map(|s| format!(" subcode={}", s))
                .unwrap_or_default();
            let pgtype = tr
                .pgtype
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|s| format!(" pgtype={}", s))
                .unwrap_or_default();
            let pgsub = tr
                .pgsub
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|s| format!(" pgsub={}", s))
                .unwrap_or_default();
            let pad = if tr.pad_frames > 0 {
                format!(" pad={}", tr.pad_frames)
            } else {
                String::new()
            };
            let lba = tr.lba.map(|l| format!(" lba={}", l)).unwrap_or_default();
            inner.push_str(&format!(
                "  {:>2}  {:<12}  frames={:<8} pregap={}{}{}{}{}{}{}\n",
                tr.number,
                tr.track_type,
                tr.frames,
                tr.pregap,
                pgtype,
                pgsub,
                pad,
                lba,
                subtype,
                postgap
            ));
        }
        nested(&mut out, "Inner files", &inner);
    }

    if !info.metadata_tags.is_empty() {
        out.push_str("Metadata tags:\n");
        for tag in &info.metadata_tags {
            out.push_str(&format!("  {}  ({} bytes)\n", tag.tag, tag.length));
        }
        out.push('\n');
    }

    out
}

/// ROM table for the PlayStation-family or Sega disc a CHD or CSO carries.
fn disc_rom_table(content: Option<&DiscContent>) -> KeyValueTable {
    match content {
        Some(DiscContent::Psx(psx)) => psx_rom_table(psx),
        Some(DiscContent::Psp(psp)) => psp_rom_table(psp),
        Some(DiscContent::Ps3(ps3)) => ps3_rom_table(ps3, "Size"),
        Some(DiscContent::Retro(details)) => {
            let mut t = retro_rom_table(details);
            order_rom(&mut t);
            t
        }
        Some(DiscContent::Volume(volume)) => volume_table(volume),
        None => KeyValueTable::new(),
    }
}

/// The ISO9660 primary volume fields of a disc no console reader claims.
fn volume_table(volume: &rom_converto_lib::util::iso9660::IsoVolumeInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    for (key, value) in [
        ("System ID", &volume.system_id),
        ("Volume ID", &volume.volume_id),
        ("Publisher", &volume.publisher),
        ("Application ID", &volume.application_id),
        ("Created", &volume.creation_date),
    ] {
        if let Some(value) = value {
            t.push(key, value.clone());
        }
    }
    t.push(
        "Volume size",
        format!(
            "{} sectors ({} bytes)",
            volume.volume_sectors,
            u64::from(volume.volume_sectors) * 2048
        ),
    );
    t
}

fn render_disc(info: &rom_converto_lib::info::DiscImageInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push("Format", info.format.clone());
    c.push("Size", format!("{}", info.physical_bytes));

    let mut out = String::new();
    section(&mut out, "Container", &c);
    if let Some(volume) = &info.volume {
        section(&mut out, "Volume", &volume_table(volume));
    }
    if !info.tracks.is_empty() {
        let mut inner = String::from("Tracks:\n");
        for tr in &info.tracks {
            let sectors = tr
                .sectors
                .map(|s| format!(" sectors={s}"))
                .unwrap_or_default();
            inner.push_str(&format!(
                "  {:>2}  {:<12}  sector={}{}  {}\n",
                tr.number, tr.mode, tr.sector_size, sectors, tr.file
            ));
        }
        nested(&mut out, "Inner files", &inner);
    }
    out
}

fn ctr_format_label(format: rom_converto_lib::nintendo::ctr::info::CtrFormat) -> &'static str {
    use rom_converto_lib::nintendo::ctr::info::CtrFormat;
    match format {
        CtrFormat::Cia => "3DS CIA",
        CtrFormat::Ncsd => "3DS NCSD/CCI",
        CtrFormat::Ncch => "3DS NCCH/CXI",
        CtrFormat::Unknown => "3DS",
        CtrFormat::Threedsx => "3DSX homebrew",
        CtrFormat::Cdn => "3DS CDN title",
    }
}

fn z3ds_table(z3ds: &rom_converto_lib::nintendo::ctr::info::CtrZ3dsInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Underlying format", z3ds.underlying_magic.clone());
    t.push("Z3DS version", z3ds.version.to_string());
    t.push("Compressed size", format!("{} bytes", z3ds.compressed_size));
    t.push("Original size", format!("{} bytes", z3ds.uncompressed_size));
    for item in &z3ds.metadata {
        t.push(item.name.clone(), item.value.clone());
    }
    t
}

/// One line per CIA content, each starting with `indent`.
fn push_contents(
    out: &mut String,
    indent: &str,
    contents: &[rom_converto_lib::nintendo::ctr::info::CtrContentEntry],
) {
    for c in contents {
        let encrypted = if c.encrypted { "  encrypted" } else { "" };
        out.push_str(&format!(
            "{indent}{}  {}  {} bytes{}\n",
            c.index, c.content_id, c.size, encrypted
        ));
    }
}

fn render_ctr(info: &rom_converto_lib::info::CtrInfo) -> String {
    use rom_converto_lib::nintendo::ctr::info::CtrFormat;
    let fmt = ctr_format_label(info.format);

    let mut t = KeyValueTable::new();
    let bundle_fmt = info
        .bundle_kind
        .map(|k| format!("Bundle ({}), {}", k.ext().to_uppercase(), fmt));
    t.push("Format", bundle_fmt.as_deref().unwrap_or(fmt));
    t.push("Title ID", info.title_id.clone());
    t.push(
        "Content type",
        info.content_kind
            .map(|k| k.display_name().to_string())
            .unwrap_or_else(|| fmt.to_string()),
    );
    if let Some(v) = info.title_version {
        t.push("Title version", format!("{v}"));
    }
    t.push("Program ID", info.program_id.clone());
    t.push("Product code", info.product_code.clone());
    t.push(
        "Maker code",
        format_maker(&info.maker_code, info.maker_name.as_deref()),
    );
    if let Some(s) = &info.smdh
        && !s.region_names.is_empty()
    {
        t.push("Region", s.region_names.join(", "));
    }
    if let Some(sz) = info.cartridge_size {
        t.push("Cartridge size", format!("{} bytes", sz));
    }
    t.push("Physical bytes", format!("{}", info.physical_bytes));
    // An unread boot content leaves a false `ncch_encrypted` unknown.
    let ncch_encrypted = if info.ncch_encrypted {
        "yes"
    } else if info.content_unread {
        "unknown"
    } else {
        "no"
    };
    t.push("NCCH encrypted", ncch_encrypted);
    if let Some(key) = &info.missing_key {
        t.push("Missing key", key.clone());
    }
    if info.compressed {
        t.push("Compressed", "yes");
    }
    if info.seed_crypto {
        t.push("Seed crypto", "yes");
        t.push(
            "Seed (local seeddb)",
            if info.seed_found == Some(true) {
                "found & verified"
            } else {
                "not found"
            },
        );
        if let Some(keyy) = &info.seed_keyy {
            t.push("Derived KeyY", keyy.clone());
        }
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "ROM", &t);
    if let Some(z3ds) = &info.z3ds {
        section(&mut out, "Z3DS", &z3ds_table(z3ds));
    }

    if let Some(banner) = &info.srl_banner {
        push_banner(&mut out, banner);
    }
    if let Some(s) = &info.smdh {
        out.push_str(&format!("Flags: 0x{:08X}\n\n", s.flags));

        if !s.titles.is_empty() {
            out.push_str("Titles:\n");
            for t in &s.titles {
                out.push_str(&format!(
                    "  {:<22}  {} ({})\n",
                    t.language,
                    t.long_description.replace('\n', " "),
                    t.publisher
                ));
            }
            out.push('\n');
        }
        if !s.age_ratings.is_empty() {
            out.push_str("Age ratings:\n");
            for r in &s.age_ratings {
                let banned = if r.banned { " banned" } else { "" };
                let pending = if r.pending { " pending" } else { "" };
                out.push_str(&format!(
                    "  {:<10}  age {}{}{}\n",
                    r.region, r.age, banned, pending
                ));
            }
            out.push('\n');
        }
    }

    let mut inner = String::new();
    if !info.bundled_titles.is_empty() {
        inner.push_str("Bundled titles:\n");
        for bt in &info.bundled_titles {
            let role = if bt.main {
                "main"
            } else if bt.format == CtrFormat::Cia {
                "cia"
            } else {
                "other"
            };
            let mut line = format!(
                "  {}  {} bytes  {}  {}",
                bt.name,
                bt.size,
                role,
                ctr_format_label(bt.format)
            );
            if bt.compressed {
                line.push_str(" zstd");
            }
            if bt.encrypted {
                line.push_str(" encrypted");
            }
            if !bt.title_id.is_empty() {
                line.push_str(&format!("  {}", bt.title_id));
            }
            if let Some(kind) = bt.content_kind {
                line.push_str(&format!("  {}", kind.display_name()));
            }
            if let Some(title) = &bt.title {
                line.push_str(&format!("  {title}"));
            }
            inner.push_str(&line);
            inner.push('\n');
            let mut member = KeyValueTable::new();
            if let Some(v) = bt.title_version {
                member.push("Title version", format!("{v}"));
            }
            if !bt.product_code.is_empty() {
                member.push("Product code", bt.product_code.clone());
            }
            if !bt.region_names.is_empty() {
                member.push("Region", bt.region_names.join(", "));
            }
            if let Some(z3ds) = &bt.z3ds {
                for (k, v) in z3ds_table(z3ds).rows {
                    member.push(k, v);
                }
            }
            for row in member.render().lines() {
                inner.push_str(&format!("    {row}\n"));
            }
            if !bt.cia_contents.is_empty() {
                inner.push_str("    Contents:\n");
                push_contents(&mut inner, "      ", &bt.cia_contents);
            }
        }
        if info.bundled_titles_truncated {
            inner.push_str(&format!(
                "  ... listing capped at {} members; the bundle holds more\n",
                rom_converto_lib::nintendo::ctr::bundle::MAX_MEMBERS
            ));
        }
    }
    if !info.ncsd_partitions.is_empty() {
        if !inner.is_empty() {
            inner.push('\n');
        }
        inner.push_str("Partitions:\n");
        for p in &info.ncsd_partitions {
            inner.push_str(&format!(
                "  {}  {}  {} bytes @ 0x{:X}\n",
                p.index, p.name, p.size, p.offset
            ));
        }
    }
    if !info.cia_contents.is_empty() {
        if !inner.is_empty() {
            inner.push('\n');
        }
        inner.push_str("Contents:\n");
        push_contents(&mut inner, "  ", &info.cia_contents);
    }
    if !inner.is_empty() {
        nested(&mut out, "Inner files", &inner);
    }

    if let Some(img) = &info.icon {
        out.push_str(&format!(
            "Icon: {}x{} PNG ({} bytes)\n\n",
            img.width,
            img.height,
            img.png_bytes.len()
        ));
    }

    out
}

fn render_dol(info: &rom_converto_lib::info::DolInfo) -> String {
    let mut t = KeyValueTable::new();
    t.push("Format", format!("GameCube ({})", info.container));
    t.push("Content type", "Game");
    t.push("Game ID", info.game_id.clone());
    t.push(
        "Maker code",
        format_maker(&info.maker_code, info.maker_name.as_deref()),
    );
    t.push("Disc number", format!("{}", info.disc_number));
    t.push("Disc version", format!("{}", info.disc_version));
    t.push(
        "Audio streaming",
        if info.audio_streaming { "yes" } else { "no" },
    );
    t.push("Game name", info.game_name.clone());
    t.push("Region", info.region.clone());
    if let Some(date) = &info.apploader_date {
        t.push("Apploader date", date.clone());
    }
    t.push("Physical bytes", format!("{}", info.physical_bytes));
    order_rom(&mut t);

    let mut out = String::new();
    if let Some(details) = &info.container_details {
        section(&mut out, "Container", &disc_container_table(details));
    }
    section(&mut out, "ROM", &t);

    if !info.fst_root.is_empty() {
        let mut inner = String::new();
        for e in &info.fst_root {
            if e.is_dir {
                inner.push_str(&format!("  {}/\n", e.name));
            } else {
                inner.push_str(&format!("  {}  {} bytes\n", e.name, e.size));
            }
        }
        let total = info.fst_file_count as usize + info.fst_dir_count as usize;
        if total > info.fst_root.len() {
            inner.push_str(&format!(
                "  {} files, {} dirs\n",
                info.fst_file_count, info.fst_dir_count
            ));
        }
        nested(&mut out, "Inner files", &inner);
    }

    if let Some(banner) = &info.banner {
        out.push_str(&format!("Banner format: {}\n\n", banner.format));
        if !banner.titles.is_empty() {
            out.push_str("Banner titles:\n");
            for t in &banner.titles {
                out.push_str(&format!(
                    "  {:<10}  {} ({})\n    {}\n",
                    t.language,
                    t.long_game_name,
                    t.long_maker,
                    t.description.replace('\n', " ")
                ));
            }
            out.push('\n');
        }
    }

    if let Some(img) = &info.banner_image {
        out.push_str(&format!(
            "Banner image: {}x{} PNG ({} bytes)\n\n",
            img.width,
            img.height,
            img.png_bytes.len()
        ));
    }

    out
}

fn render_rvl(info: &rom_converto_lib::info::RvlInfo) -> String {
    let mut t = KeyValueTable::new();
    t.push("Format", format!("Wii ({})", info.container));
    t.push("Content type", "Game");
    t.push("Game ID", info.game_id.clone());
    t.push(
        "Maker code",
        format_maker(&info.maker_code, info.maker_name.as_deref()),
    );
    t.push("Disc number", format!("{}", info.disc_number));
    t.push("Disc version", format!("{}", info.disc_version));
    t.push("Game name", info.game_name.clone());
    t.push("Region", info.region.clone());
    t.push("Physical bytes", format!("{}", info.physical_bytes));
    if let Some(tmd) = &info.tmd {
        t.push("Title ID", format!("{:016X}", tmd.title_id));
        t.push("Title version", format!("{}", tmd.title_version));
        t.push("System version", format!("{:016X}", tmd.system_version));
        if let Some(ios) = tmd.ios_slot {
            t.push("IOS slot", format!("IOS{}", ios));
        }
        t.push("TMD region", tmd.region_name.clone());
        t.push("Content count", format!("{}", tmd.content_count));
        t.push("Access rights", format!("0x{:08X}", tmd.access_rights));
    }
    order_rom(&mut t);

    let mut out = String::new();
    if let Some(details) = &info.container_details {
        section(&mut out, "Container", &disc_container_table(details));
    }
    section(&mut out, "ROM", &t);

    if !info.partitions.is_empty() {
        let mut inner = String::from("Partitions:\n");
        for p in &info.partitions {
            inner.push_str(&format!(
                "  group={} type={} ({:<7})  offset=0x{:X}\n",
                p.group, p.partition_type, p.kind, p.offset
            ));
        }
        nested(&mut out, "Inner files", &inner);
    }

    if let Some(names) = &info.imet_names
        && !names.is_empty()
    {
        out.push_str("IMET banner names:\n");
        for (lang, name) in &names.entries {
            out.push_str(&format!("  {:<10?}  {}\n", lang, name));
        }
        out.push('\n');
    }

    out
}

/// The header fields of a GameCube or Wii disc container.
fn disc_container_table(
    details: &rom_converto_lib::nintendo::disc::input::DiscContainerDetails,
) -> KeyValueTable {
    let mut c = KeyValueTable::new();
    if let Some(method) = &details.compression {
        c.push("Compression", method.clone());
    }
    if let Some(level) = details.compression_level {
        c.push("Compression level", format!("{level}"));
    }
    if let Some(size) = details.chunk_size {
        c.push("Chunk size", format!("{size} bytes"));
    }
    if let Some(size) = details.block_size {
        c.push("Block size", format!("{size} bytes"));
    }
    if let Some(parts) = details.part_count {
        c.push("Parts", format!("{parts}"));
    }
    if let Some(nkit) = &details.nkit {
        c.push("NKit source CRC", format!("{:08X}", nkit.source_crc));
        c.push("NKit image size", format!("{} bytes", nkit.image_size));
        if let Some(id) = &nkit.forced_junk_id {
            c.push("NKit junk ID", id.clone());
        }
        if let Some(crc) = nkit.update_partition_crc {
            c.push("NKit update partition CRC", format!("{crc:08X}"));
        }
    }
    c
}

fn render_wad(info: &rom_converto_lib::info::WadInfo) -> String {
    let mut t = KeyValueTable::new();
    if let Some(title) = info.imet_names.as_ref().and_then(|names| names.primary()) {
        t.push("Title", title);
    }
    t.push("Format", format!("Wii ({})", info.container));
    t.push("Title ID", info.title_id.clone());
    t.push("Version", format!("{}", info.title_version));
    t.push("Region", info.region.clone());
    t.push("Physical bytes", format!("{}", info.physical_bytes));
    t.push("System version", format!("{:016X}", info.system_version));
    if let Some(ios) = info.ios_slot {
        t.push("IOS slot", format!("IOS{}", ios));
    }
    t.push(
        "Common key",
        match info.common_key_index {
            Some(index) => format!("{index}"),
            None => "none (title key derived from the title ID)".to_string(),
        },
    );
    if let Some(key) = &info.missing_key {
        t.push("Missing key", key.clone());
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "ROM", &t);

    if !info.contents.is_empty() {
        let mut inner = String::new();
        for c in &info.contents {
            inner.push_str(&format!(
                "  {}  index={} type=0x{:04X}  {} bytes\n",
                c.content_id, c.index, c.content_type, c.size
            ));
        }
        nested(&mut out, "Contents", &inner);
    }

    if let Some(names) = &info.imet_names
        && !names.is_empty()
    {
        out.push_str("IMET banner names:\n");
        for (lang, name) in &names.entries {
            out.push_str(&format!("  {:<10?}  {}\n", lang, name));
        }
        out.push('\n');
    }

    out
}

/// "disc"/"nus" sources ship encrypted; "loadiine"/"wua" are already
/// decrypted extractions.
fn wup_encryption(source_kind: &str) -> Option<&'static str> {
    if source_kind.starts_with("disc") || source_kind.starts_with("nus") {
        Some("encrypted")
    } else if source_kind.starts_with("loadiine") || source_kind.starts_with("wua") {
        Some("decrypted")
    } else {
        None
    }
}

fn render_wup(info: &rom_converto_lib::info::WupInfo) -> String {
    let mut t = KeyValueTable::new();
    t.push("Format", format!("Wii U ({})", info.source_kind));
    t.push("Title ID", info.title_id_hex.clone());
    t.push(
        "Content type",
        match info.content_kind {
            Some(kind) => format!("{} ({})", kind.display_name(), info.title_type),
            None => info.title_type.clone(),
        },
    );
    if let Some(e) = wup_encryption(&info.source_kind) {
        t.push("Encryption", e);
    }
    if let Some(uv) = info.update_version {
        t.push(
            "Title version",
            format!("v{} (base v{})", uv, info.title_version),
        );
    } else {
        t.push("Title version", format!("v{}", info.title_version));
    }
    if let Some(meta) = &info.meta
        && !meta.region_names.is_empty()
    {
        t.push("Region", meta.region_names.join(", "));
    }
    // Only a TMD carries these fields, and a TMD lists at least one content.
    if info.content_count > 0 {
        t.push("Group ID", format!("0x{:04X}", info.group_id));
        t.push("Access rights", format!("0x{:08X}", info.access_rights));
        t.push("Content count", format!("{}", info.content_count));
        t.push(
            "Total content size",
            format!("{} bytes", info.total_content_size),
        );
    }
    if let Some(os) = info.os_version {
        t.push("OS version", format!("{:016X}", os));
    }
    if let Some(sdk) = info.sdk_version {
        t.push("SDK version", format!("{}", sdk));
    }
    for warning in &info.warnings {
        t.push("Warning", warning.clone());
    }
    order_rom(&mut t);

    let mut out = String::new();
    if let Some(wux) = &info.wux {
        let mut c = KeyValueTable::new();
        c.push("Format", "WUX");
        c.push("Sector size", format!("{} bytes", wux.sector_size));
        c.push("Logical bytes", format!("{}", wux.logical_size));
        c.push("Stored bytes", format!("{}", wux.stored_size));
        section(&mut out, "Container", &c);
    }
    section(&mut out, "ROM", &t);

    let mut inner = String::new();
    if !info.bundled_titles.is_empty() {
        inner.push_str("Bundled titles:\n");
        for bt in &info.bundled_titles {
            let line = format!(
                "  {}  {:<8}  v{}",
                bt.title_id_hex, bt.title_type, bt.title_version
            );
            match &bt.name {
                Some(name) => inner.push_str(&format!("{line}  {name}\n")),
                None => inner.push_str(&format!("{line}\n")),
            }
        }
    }
    if !info.disc_partitions.is_empty() {
        if !inner.is_empty() {
            inner.push('\n');
        }
        inner.push_str("Disc partitions:\n");
        for p in &info.disc_partitions {
            inner.push_str(&format!(
                "  {}  {}  sector {}\n",
                p.name, p.kind, p.start_sector
            ));
        }
    }
    if !inner.is_empty() {
        nested(&mut out, "Inner files", &inner);
    }

    if let Some(meta) = &info.meta {
        if let Some(code) = &meta.product_code {
            out.push_str(&format!("Product code: {}\n", code));
        }
        if let Some(code) = &meta.company_code {
            out.push_str(&format!(
                "Company code: {}\n",
                format_maker(code, meta.company_name.as_deref())
            ));
        }
        if let Some(s) = meta.save_size {
            out.push_str(&format!("Save data size: {} bytes\n", s));
        }
        if let Some(s) = meta.common_save_size {
            out.push_str(&format!("Common save size: {} bytes\n", s));
        }
        if let Some(s) = meta.account_save_size {
            out.push_str(&format!("Account save size: {} bytes\n", s));
        }
        if let Some(b) = meta.network_use {
            out.push_str(&format!("Network use: {}\n", b));
        }
        if let Some(b) = meta.online_account_use {
            out.push_str(&format!("Online account use: {}\n", b));
        }
        if let Some(d) = &meta.mastering_date {
            out.push_str(&format!("Mastering date: {}\n", d));
        }
        if let Some(b) = meta.drc_use {
            out.push_str(&format!("GamePad required (drc_use): {}\n", b));
        }
        if let Some(os) = meta.os_version {
            out.push_str(&format!("OS version (meta): {:016X}\n", os));
        }
        if let Some(sz) = meta.app_size.filter(|s| *s > 0) {
            out.push_str(&format!("App size (meta): {} bytes\n", sz));
        }
        if let Some(g) = meta.group_id {
            out.push_str(&format!("Group ID (meta): 0x{:08X}\n", g));
        }
        let mut accessories: Vec<&'static str> = Vec::new();
        if meta.ext_dev_nunchaku == Some(true) {
            accessories.push("Nunchuk");
        }
        if meta.ext_dev_classic == Some(true) {
            accessories.push("Classic Controller");
        }
        if meta.ext_dev_urcc == Some(true) {
            accessories.push("URCC");
        }
        if meta.ext_dev_board == Some(true) {
            accessories.push("Balance Board");
        }
        if meta.ext_dev_usb_keyboard == Some(true) {
            accessories.push("USB Keyboard");
        }
        if !accessories.is_empty() {
            out.push_str(&format!("Accessories: {}\n", accessories.join(", ")));
        }
        out.push('\n');
        if !meta.long_names.is_empty() {
            out.push_str("Long names:\n");
            for (lang, name) in &meta.long_names.entries {
                out.push_str(&format!("  {:<22?}  {}\n", lang, name));
            }
            out.push('\n');
        }
        if !meta.publishers.is_empty() {
            out.push_str("Publishers:\n");
            for (lang, name) in &meta.publishers.entries {
                out.push_str(&format!("  {:<22?}  {}\n", lang, name));
            }
            out.push('\n');
        }
        if !meta.age_ratings.is_empty() {
            out.push_str("Age ratings:\n");
            let mut keys: Vec<&String> = meta.age_ratings.keys().collect();
            keys.sort();
            for k in keys {
                out.push_str(&format!("  {:<10}  {}\n", k, meta.age_ratings[k]));
            }
            out.push('\n');
        }
    }

    out
}

fn render_nx_firmware(info: &rom_converto_lib::info::NxFirmwareInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push("Format", "Switch firmware");
    c.push("NCA files", format!("{}", info.nca_count));
    c.push("Titles", format!("{}", info.title_count));
    c.push("Decrypted", yes_no(info.decrypted));

    let mut t = KeyValueTable::new();
    t.push("Version", info.version.clone());

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);
    out
}

fn render_nup(info: &rom_converto_lib::info::NupInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push("Format", "NUP (decrypted Switch package)");
    c.push("Platform", info.platform.clone());
    c.push("File size", format!("{} bytes", info.file_size));
    c.push("Packages", format!("{}", info.packages.len()));

    let mut out = String::new();
    section(&mut out, "Container", &c);
    for p in &info.packages {
        let mut t = nup_package_table(p);
        t.push(
            "Codecs",
            format!("{} raw, {} zstd", p.raw_files, p.zstd_files),
        );
        out.push('\n');
        section(&mut out, &format!("Package ({})", p.kind), &t);
        if let Some(ctrl) = &p.control {
            nested(&mut out, "Control", &nx_control_text(ctrl));
        }
    }
    out
}

fn render_nx_raw(info: &rom_converto_lib::info::NxRawInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push("Format", "RAW dump folder (decrypted Switch package)");
    c.push("Platform", info.platform.clone());
    c.push("Size", format!("{} bytes", info.physical_bytes));
    c.push("Packages", format!("{}", info.packages.len()));

    let mut out = String::new();
    section(&mut out, "Container", &c);
    for p in &info.packages {
        out.push('\n');
        section(
            &mut out,
            &format!("Package ({})", p.kind),
            &nup_package_table(p),
        );
        if let Some(ctrl) = &p.control {
            nested(&mut out, "Control", &nx_control_text(ctrl));
        }
    }
    out
}

/// The rows a NUP and a RAW dump package share.
fn nup_package_table(p: &rom_converto_lib::nintendo::nup::info::NupPackageInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    if let Some(name) = &p.name {
        t.push("Title", name.clone());
    }
    if let Some(publisher) = &p.publisher {
        t.push("Publisher", publisher.clone());
    }
    if let Some(id) = &p.program_id {
        t.push("Title ID", id.clone());
    }
    if let Some(id) = &p.addon_id {
        t.push("Add-on ID", id.clone());
    }
    t.push(
        "Version",
        version_text(p.version, p.display_version.as_deref()),
    );
    t.push("Files", format!("{}", p.file_count));
    t.push("Logical size", format!("{} bytes", p.logical_size));
    t
}

fn xci_header_table(h: &rom_converto_lib::nintendo::nx::info::XciHeaderSummary) -> KeyValueTable {
    let mut g = KeyValueTable::new();
    g.push("Card size", h.card_size.clone());
    g.push("Package ID", h.package_id.clone());
    g.push("Header version", format!("{}", h.header_version));
    let names = if h.flag_names.is_empty() {
        String::new()
    } else {
        format!(" ({})", h.flag_names.join(", "))
    };
    g.push("Flags", format!("0x{:02X}{names}", h.flags));
    g.push("KEK index", format!("{}", h.kek_index));
    g.push("Title key index", format!("{}", h.title_key_dec_index));
    g.push("ROM area start", format!("0x{:X}", h.rom_area_start));
    g.push("Valid data end", format!("0x{:X}", h.valid_data_end));
    g.push("Limited area", format!("0x{:X}", h.lim_area));
    g.push("SelSec", format!("{}", h.sel_sec));
    if let Some(ci) = &h.card_info {
        let v = ci.cup_version;
        g.push("Card firmware", format!("{}", ci.fw_version));
        g.push("Bus speed", ci.bus_speed.clone());
        g.push("Firmware mode", format!("0x{:08X}", ci.fw_mode));
        g.push(
            "Bundled update",
            format!(
                "{}.{}.{} ({v}), title {}",
                v >> 26,
                (v >> 20) & 0x3F,
                (v >> 16) & 0xF,
                ci.cup_id
            ),
        );
        g.push("Compatibility", ci.compatibility.clone());
    } else if let Some(note) = &h.card_info_note {
        g.push("CardInfo", note.clone());
    }
    g
}

fn render_nxar(info: &rom_converto_lib::info::NxarInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push("Format", "NX archive (decrypted Switch snapshots)");
    c.push("Platform", info.platform.clone());
    c.push("File size", format!("{} bytes", info.file_size));
    c.push("Applications", format!("{}", info.apps.len()));
    c.push("Snapshots", format!("{}", info.snapshots.len()));

    let mut out = String::new();
    section(&mut out, "Container", &c);
    for app in &info.apps {
        let mut t = KeyValueTable::new();
        if let Some(title) = &app.title {
            t.push("Title", title.clone());
        }
        if let Some(publisher) = &app.publisher {
            t.push("Publisher", publisher.clone());
        }
        t.push("Title ID", app.id.clone());
        t.push("Platform", app.platform.clone());
        out.push('\n');
        section(&mut out, "Application", &t);
        if let Some(ctrl) = &app.control {
            nested(&mut out, "Control", &nx_control_text(ctrl));
        }
    }
    for s in &info.snapshots {
        let mut t = KeyValueTable::new();
        t.push("Application", s.app_id.clone());
        if let Some(id) = &s.program_id {
            t.push("Title ID", id.clone());
        }
        if let Some(id) = &s.addon_id {
            t.push("Add-on ID", id.clone());
        }
        t.push(
            "Version",
            version_text(s.version, s.display_version.as_deref()),
        );
        t.push("Files", format!("{}", s.file_count));
        t.push("Logical size", format!("{} bytes", s.logical_size));
        t.push("Storage", s.storage.clone());
        out.push('\n');
        section(&mut out, &format!("Snapshot ({})", s.kind), &t);
    }
    out
}

fn version_text(version: u32, display: Option<&str>) -> String {
    match display {
        Some(d) => format!("{d} ({version})"),
        None => format!("{version}"),
    }
}

fn render_nx(info: &rom_converto_lib::info::NxInfo) -> String {
    use rom_converto_lib::nintendo::nx::info::NxContainerKind;

    let kind_str = match info.container_kind {
        NxContainerKind::Nsp => "NSP",
        NxContainerKind::Nsz => "NSZ",
        NxContainerKind::Xci => "XCI",
        NxContainerKind::Xcz => "XCZ",
    };

    let mut c = KeyValueTable::new();
    c.push("Format", format!("Switch {}", kind_str));
    c.push(
        "Compressed",
        if info.is_compressed {
            "yes (zstd)"
        } else {
            "no"
        },
    );
    if let Some(ratio) = info.compression_ratio {
        c.push("Compression ratio", format!("{ratio:.2}%"));
    }
    c.push("Distribution", info.distribution.display_name());
    c.push("Structure", info.structure.display_name());
    c.push("Physical bytes", format!("{}", info.physical_bytes));
    c.push("Files", format!("{}", info.files.len()));
    c.push("NCA files", format!("{}", info.nca_names.len()));
    c.push("CNMT NCAs", format!("{}", info.cnmt_nca_names.len()));
    c.push("Tickets", format!("{}", info.tickets.len()));
    c.push(
        "Encryption",
        match info.container_kind {
            // NCZ crypto sections are stored decrypted; the AES-CTR is
            // re-applied on read.
            NxContainerKind::Nsz | NxContainerKind::Xcz => "decrypted (ncz sections)",
            NxContainerKind::Nsp | NxContainerKind::Xci => {
                if info.is_decrypted {
                    "decrypted (plaintext NCAs)"
                } else if info.tickets.is_empty() {
                    "encrypted (standard keys)"
                } else {
                    "encrypted (titlekey)"
                }
            }
        },
    );

    let mut t = KeyValueTable::new();
    if let Some(full) = &info.full {
        t.push("Title ID", format!("{:016X}", full.application_title_id));
        t.push("Content type", full.title_kind.display_name());
        t.push(
            "Title version",
            format!("{} (0x{:x})", full.title_version, full.title_version),
        );
        t.push(
            "Required system version",
            format!(
                "{} (0x{:x})",
                full.required_system_version, full.required_system_version
            ),
        );
        if let Some(rav) = full.required_application_version {
            t.push("Required application version", format!("{}", rav));
        }
        if let Some(base) = full.base_application_id {
            t.push("Base game", format!("{:016X}", base));
        }
        t.push("Storage ID", format!("{}", full.storage_id));
        t.push("Attributes", format!("0x{:02x}", full.attributes));
        t.push("Content count", format!("{}", full.content_count));
        t.push(
            "Total content size",
            format!("{} bytes", full.total_content_size),
        );
    } else {
        t.push(
            "Decryption",
            "limited (prod.keys not loaded or not provided)".to_string(),
        );
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    if let Some(h) = &info.xci_header {
        section(&mut out, "Gamecard", &xci_header_table(h));
    }
    section(&mut out, "ROM", &t);

    let mut inner = String::new();
    if let Some(parts) = &info.xci_partitions {
        inner.push_str("XCI partitions:\n");
        for p in parts {
            inner.push_str(&format!(
                "  {:<8} {} files, {} bytes\n",
                p.name, p.file_count, p.total_size
            ));
        }
    }
    if let Some(full) = &info.full
        && !full.contents.is_empty()
    {
        if !inner.is_empty() {
            inner.push('\n');
        }
        inner.push_str("CNMT contents:\n");
        for c in &full.contents {
            inner.push_str(&format!(
                "  {:<10}  {:>12} bytes  id={}\n",
                c.content_type, c.size, c.content_id
            ));
        }
    }
    if !info.ncz_files.is_empty() {
        if !inner.is_empty() {
            inner.push('\n');
        }
        inner.push_str("NCZ files:\n");
        for n in &info.ncz_files {
            let mode = match n.block_size {
                Some(size) => format!("{} ({size} byte blocks)", n.mode),
                None => n.mode.clone(),
            };
            inner.push_str(&format!(
                "  {:<40}  {:<26}  {} of {} bytes\n",
                n.name, mode, n.stored_size, n.original_size
            ));
        }
    }
    if !info.cnmt_nca_names.is_empty() {
        if !inner.is_empty() {
            inner.push('\n');
        }
        inner.push_str("CNMT NCAs:\n");
        for n in &info.cnmt_nca_names {
            inner.push_str(&format!("  {}\n", n));
        }
    }
    if !inner.is_empty() {
        nested(&mut out, "Inner files", &inner);
    }

    if !info.tickets.is_empty() {
        out.push_str("Tickets:\n");
        for tk in &info.tickets {
            out.push_str(&format!(
                "  {:<40}  rights_id={}  master_key_rev={}\n",
                tk.file_name, tk.rights_id, tk.master_key_revision
            ));
        }
        out.push('\n');
    }

    if let Some(full) = &info.full {
        if !full.related_titles.is_empty() {
            out.push_str("Related titles:\n");
            for r in &full.related_titles {
                let name = match r.control.as_ref().and_then(|c| c.titles.first()) {
                    Some(t) if t.publisher.is_empty() => format!("  {}", t.name),
                    Some(t) => format!("  {} ({})", t.name, t.publisher),
                    None => String::new(),
                };
                out.push_str(&format!(
                    "  {:016X}  {:<14}  v{}{name}\n",
                    r.title_id,
                    r.kind.display_name(),
                    r.version
                ));
            }
            out.push('\n');
        }
        if let Some(ctrl) = &full.control {
            out.push_str(&nx_control_text(ctrl));
        }
    }

    out
}

/// The NACP fields and icon of a Switch title, as `info` prints them for
/// an NSP, XCI, NUP package or NX application.
fn nx_control_text(ctrl: &rom_converto_lib::nintendo::nx::info::NxControl) -> String {
    let mut out = String::new();
    out.push_str(&format!("Display version: {}\n", ctrl.display_version));
    out.push_str(&format!(
        "Startup user account: {}\n",
        ctrl.startup_user_account_name
    ));
    out.push_str(&format!("Video capture: {}\n", ctrl.video_capture_name));
    out.push_str(&format!(
        "Screen orientation: {}\n",
        ctrl.screen_orientation_name
    ));
    out.push_str(&format!(
        "Add-on install policy: {}\n",
        ctrl.addon_install_policy_name
    ));
    if !ctrl.attributes.is_empty() {
        out.push_str(&format!("Attributes: {}\n", ctrl.attributes.join(", ")));
    }
    if !ctrl.parental_control_flags.is_empty() {
        out.push_str(&format!(
            "Parental control: {}\n",
            ctrl.parental_control_flags.join(", ")
        ));
    }
    if !ctrl.supported_languages.is_empty() {
        out.push_str(&format!(
            "Languages: {}\n",
            ctrl.supported_languages.join(", ")
        ));
    }
    out.push('\n');
    if !ctrl.age_ratings.is_empty() {
        out.push_str("Age ratings:\n");
        for r in &ctrl.age_ratings {
            out.push_str(&format!("  {:<14}  {}\n", r.organization, r.age));
        }
        out.push('\n');
    }
    if !ctrl.titles.is_empty() {
        out.push_str("Titles:\n");
        for t in &ctrl.titles {
            out.push_str(&format!(
                "  {:<22}  {}  ({})\n",
                t.language, t.name, t.publisher
            ));
        }
        out.push('\n');
    }
    out.push_str("Save data sizes (bytes):\n");
    out.push_str(&format!("  user             {}\n", ctrl.user_account_save));
    out.push_str(&format!(
        "  user journal     {}\n",
        ctrl.user_account_save_journal
    ));
    out.push_str(&format!("  device           {}\n", ctrl.device_save));
    out.push_str(&format!(
        "  device journal   {}\n",
        ctrl.device_save_journal
    ));
    out.push_str(&format!("  bcat             {}\n", ctrl.bcat_save));
    out.push('\n');
    if let Some(lang) = &ctrl.icon_language
        && let Some(img) = &ctrl.icon
    {
        out.push_str(&format!(
            "Icon: {}x{} PNG ({} bytes, language {})\n\n",
            img.width,
            img.height,
            img.png_bytes.len(),
            lang
        ));
    }
    out
}

fn render_xbox(info: &rom_converto_lib::info::XisoInfo) -> String {
    use rom_converto_lib::microsoft::xdvdfs::PartitionKind;
    let kind = match info.kind {
        PartitionKind::Trimmed => "trimmed".to_string(),
        PartitionKind::Xgd1 => "XGD1".to_string(),
        PartitionKind::Xgd2 => "XGD2".to_string(),
        PartitionKind::Xgd3 => "XGD3".to_string(),
        PartitionKind::X360Extra(base) => format!("X360 extra (base 0x{:X})", base),
    };

    let mut c = KeyValueTable::new();
    c.push("Format", "Xbox XISO");
    c.push("Partition kind", kind);
    c.push("Base offset", format!("0x{:X}", info.base));
    c.push("Root sector", format!("{}", info.root_sector));
    c.push("Root size", format!("{} bytes", info.root_size));
    c.push("Files", format!("{}", info.file_count));
    c.push("Directories", format!("{}", info.dir_count));
    c.push("Total file bytes", format!("{}", info.total_file_bytes));
    c.push("Image size", format!("{} bytes", info.image_size));

    let mut t = KeyValueTable::new();
    if info.xbe.is_some() || info.xex.is_some() {
        t.push("Content type", "Game");
    }
    if let Some(xbe) = &info.xbe {
        push_xbe_rows(&mut t, xbe);
    }
    if let Some(xex) = &info.xex {
        push_xex_rows(&mut t, xex, info.xbe.is_none());
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);

    if !info.root_entries.is_empty() {
        let mut inner = String::new();
        for e in &info.root_entries {
            if e.is_dir {
                inner.push_str(&format!("  {}/\n", e.name));
            } else {
                inner.push_str(&format!("  {}  {} bytes\n", e.name, e.size));
            }
        }
        nested(&mut out, "Inner files", &inner);
    }

    out
}

fn push_xbe_rows(t: &mut KeyValueTable, xbe: &rom_converto_lib::microsoft::xbox::XbeInfo) {
    t.push("Title name", xbe.title_name.clone());
    t.push(
        "Title ID",
        format!("{} ({})", xbe.title_id_hex, xbe.title_id_code),
    );
    t.push("Version", format!("{}", xbe.version));
    t.push("Disc number", format!("{}", xbe.disc_number));
    t.push(
        "Region",
        if xbe.region_names.is_empty() {
            format!("0x{:08X}", xbe.region)
        } else {
            xbe.region_names.join(", ")
        },
    );
    t.push("Allowed media", xbe.allowed_media_names.join(", "));
    if let Some(img) = &xbe.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    t.push("Ratings", format!("0x{:08X}", xbe.ratings));
    t.push("Cert timestamp", format!("{}", xbe.cert_timestamp));
    if !xbe.alternate_title_ids.is_empty() {
        t.push(
            "Alternate title IDs",
            xbe.alternate_title_ids
                .iter()
                .map(|id| format!("{:08X}", id))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
}

/// `size_label` keeps the ISO's historic "Physical bytes" row apart from
/// the "Size" a CHD or CSO shows for the disc inside.
fn ps3_rom_table(info: &rom_converto_lib::info::Ps3Info, size_label: &str) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push(
        "Format",
        match info.source {
            Ps3Source::Disc => "PS3 ISO",
            Ps3Source::Folder => "PS3 disc folder",
            Ps3Source::Zar => "PS3 ZArchive",
        },
    );
    let is_disc = info.source == Ps3Source::Disc;
    t.push(
        "Content type",
        match (info.content_kind, &info.category) {
            (Some(kind), Some(raw)) => format!("{} ({})", kind.display_name(), raw),
            (None, Some(raw)) => raw.clone(),
            _ => "Game".to_string(),
        },
    );
    if let Some(v) = &info.title {
        t.push("Title", v.clone());
    }
    if let Some(v) = &info.title_id {
        t.push("Title ID", v.clone());
    }
    if let Some(v) = &info.region {
        t.push("Region", v.clone());
    }
    if let Some(v) = &info.version {
        t.push("Version", v.clone());
    }
    if let Some(v) = &info.app_ver {
        t.push("App version", v.clone());
    }
    t.push(size_label, format!("{}", info.size_bytes));
    if is_disc {
        t.push("Regions", format!("{}", info.region_count));
        t.push("Total sectors", format!("{}", info.total_sectors));
    }
    if let Some(encrypted) = info.encrypted {
        t.push(
            "Encryption",
            if encrypted { "encrypted" } else { "decrypted" },
        );
    }
    if is_disc {
        t.push("Encrypted sectors", format!("{}", info.encrypted_sectors));
    }
    if let Some(v) = &info.resolution {
        t.push("Resolution", v.clone());
    }
    if let Some(v) = &info.sound_format {
        t.push("Sound format", v.clone());
    }
    if let Some(v) = &info.firmware {
        t.push("Firmware", v.clone());
    }
    if let Some(p) = info.parental_level {
        t.push("Parental level", format!("{}", p));
    }
    if let Some(img) = &info.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    if let Some(img) = &info.background {
        t.push(
            "Background",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    order_rom(&mut t);
    t
}

fn render_ps3(info: &rom_converto_lib::info::Ps3Info) -> String {
    let mut out = String::new();
    let size_label = match info.source {
        Ps3Source::Disc => "Physical bytes",
        Ps3Source::Folder | Ps3Source::Zar => "Size",
    };
    section(&mut out, "ROM", &ps3_rom_table(info, size_label));
    ps3_root_files(&mut out, info);
    out
}

/// The root listing of a PS3 disc as its "Inner files" section.
fn ps3_root_files(out: &mut String, info: &rom_converto_lib::info::Ps3Info) {
    if info.root_files.is_empty() {
        return;
    }
    let mut inner = String::new();
    for e in &info.root_files {
        if e.is_dir {
            inner.push_str(&format!("  {}/\n", e.name));
        } else {
            inner.push_str(&format!("  {}  {} bytes\n", e.name, e.size));
        }
    }
    nested(out, "Inner files", &inner);
}

fn psx_rom_table(info: &rom_converto_lib::info::PsxInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Format", format!("{} disc", info.console));
    t.push("Media", info.media.clone());
    t.push("Content type", "Game");
    if let Some(v) = &info.title_id {
        t.push("Title ID", v.clone());
    }
    if let Some(v) = &info.boot_executable {
        t.push("Boot executable", v.clone());
    }
    if let Some(v) = &info.volume_id {
        t.push("Volume ID", v.clone());
    }
    if let Some(v) = &info.version {
        t.push("Version", v.clone());
    }
    if let Some(v) = &info.region {
        t.push("Region", v.clone());
    }
    t.push("Sectors", format!("{}", info.total_sectors));
    t.push("Size", format!("{}", info.size_bytes));
    order_rom(&mut t);
    t
}

fn render_psx(info: &rom_converto_lib::info::PsxInfo) -> String {
    let mut out = String::new();
    section(&mut out, "ROM", &psx_rom_table(info));
    out
}

fn psp_rom_table(info: &rom_converto_lib::info::PspInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Format", "PSP UMD");
    t.push(
        "Content type",
        match info.content_kind {
            Some(kind) => match &info.category {
                Some(raw) => format!("{} ({})", kind.display_name(), raw),
                None => kind.display_name().to_string(),
            },
            None => info.category.clone().unwrap_or_else(|| "Game".to_string()),
        },
    );
    if let Some(v) = &info.title {
        t.push("Title", v.clone());
    }
    if let Some(v) = &info.title_id {
        t.push("Title ID", v.clone());
    }
    if let Some(v) = &info.version {
        t.push("Version", v.clone());
    }
    if let Some(v) = &info.firmware {
        t.push("Firmware", v.clone());
    }
    t.push("Sectors", format!("{}", info.total_sectors));
    t.push("Size", format!("{}", info.size_bytes));
    if let Some(img) = &info.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    if let Some(img) = &info.background {
        t.push(
            "Background",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    order_rom(&mut t);
    t
}

fn render_psp(info: &rom_converto_lib::info::PspInfo) -> String {
    let mut out = String::new();
    section(&mut out, "ROM", &psp_rom_table(info));
    out
}

fn render_laserdisc(info: &rom_converto_lib::info::LdAviInfo) -> String {
    use rom_converto_lib::disc::laserdisc::info::LdDiscType;

    let mut t = KeyValueTable::new();
    t.push("Format", format!("LaserDisc AVI ({})", info.video_fourcc));
    t.push(
        "Video",
        format!(
            "{}x{} @ {:.3} fps, {} frames",
            info.video_width, info.video_height, info.fps, info.frame_count
        ),
    );
    t.push("Duration", format!("{:.1}s", info.duration_seconds));
    t.push(
        "Audio",
        format!(
            "{} ch, {} Hz, {}-bit, {} samples",
            info.audio_channels, info.audio_rate, info.audio_bits, info.audio_sample_count
        ),
    );
    t.push("Size", format!("{}", info.file_size_bytes));
    let mut out = t.render();

    out.push_str("\nCHD projection:\n");
    let mut p = KeyValueTable::new();
    p.push("Interlaced", if info.interlaced { "yes" } else { "no" });
    p.push(
        "Field size",
        format!("{}x{}", info.video_width, info.field_height),
    );
    p.push("Fields", format!("{}", info.fields));
    p.push(
        "Max samples/field",
        format!("{}", info.max_samples_per_field),
    );
    p.push("Hunk bytes", format!("{}", info.bytes_per_frame));
    p.push("AVAV metadata", info.av_metadata.clone());
    out.push_str(&p.render());

    if let Some(vbi) = &info.vbi {
        out.push_str("\nVBI:\n");
        let mut v = KeyValueTable::new();
        v.push("Fields scanned", format!("{}", vbi.fields_scanned));
        v.push("White flags", format!("{}", vbi.white_flag_count));
        v.push(
            "Lead-in / lead-out",
            format!("{} / {}", vbi.lead_in, vbi.lead_out),
        );
        v.push(
            "Disc type",
            match vbi.disc_type {
                LdDiscType::Cav => "CAV",
                LdDiscType::Clv => "CLV",
                LdDiscType::Unknown => "unknown",
            },
        );
        if let (Some(min), Some(max)) = (vbi.cav_picture_min, vbi.cav_picture_max) {
            v.push("CAV picture range", format!("{}-{}", min, max));
        }
        if let (Some(start), Some(end)) = (&vbi.clv_start, &vbi.clv_end) {
            v.push(
                "CLV timecode range",
                format!(
                    "{:02}:{:02}-{:02}:{:02}",
                    start.hours, start.minutes, end.hours, end.minutes
                ),
            );
        }
        if let (Some(min), Some(max)) = (vbi.chapter_min, vbi.chapter_max) {
            v.push("Chapters", format!("{}-{}", min, max));
        }
        v.push(
            "Fields without code",
            format!("{}", vbi.fields_without_code),
        );
        out.push_str(&v.render());
    }

    out
}

fn render_xenon(info: &rom_converto_lib::info::ZarInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push("Format", "Xbox 360 ZArchive");
    c.push("Files", format!("{}", info.file_count));
    c.push("Directories", format!("{}", info.dir_count));
    c.push("Logical bytes", format!("{}", info.logical_size));
    c.push("Compressed bytes", format!("{}", info.compressed_size));
    c.push("Blocks", format!("{}", info.block_count));
    c.push(
        "default.xex",
        if info.has_default_xex {
            "present"
        } else {
            "not found"
        },
    );

    let mut t = KeyValueTable::new();
    if info.xbe.is_some() || info.xex.is_some() {
        t.push("Content type", "Game");
    }
    if let Some(xbe) = &info.xbe {
        push_xbe_rows(&mut t, xbe);
    }
    if let Some(xex) = &info.xex {
        push_xex_rows(&mut t, xex, info.xbe.is_none());
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);

    if !info.root_entries.is_empty() {
        let mut inner = String::new();
        for e in &info.root_entries {
            if e.is_file {
                inner.push_str(&format!("  {}  {} bytes\n", e.name, e.size));
            } else {
                inner.push_str(&format!("  {}/\n", e.name));
            }
        }
        nested(&mut out, "Inner files", &inner);
    }

    out
}

fn render_xbox_folder(info: &rom_converto_lib::info::XboxFolderInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push("Format", format!("{} game folder", info.platform));
    c.push("Total file bytes", format!("{}", info.total_file_bytes));

    let mut t = KeyValueTable::new();
    if info.xbe.is_some() || info.xex.is_some() {
        t.push("Content type", "Game");
    }
    if let Some(xbe) = &info.xbe {
        push_xbe_rows(&mut t, xbe);
    }
    if let Some(xex) = &info.xex {
        push_xex_rows(&mut t, xex, info.xbe.is_none());
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);
    out
}

fn render_god(info: &rom_converto_lib::info::GodInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push("Format", "Xbox 360 Games on Demand");
    c.push("Size", format!("{} bytes", info.physical_bytes));

    let mut t = KeyValueTable::new();
    t.push("Content type", "Game");
    if let Some(name) = &info.title_name {
        t.push("Title name", name.clone());
    }
    t.push("Title ID", format!("{:08X}", info.title_id));
    t.push("Media ID", format!("{:08X}", info.media_id));
    if let Some(img) = &info.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);
    out
}

fn render_x1z(info: &rom_converto_lib::info::X1zInfo) -> String {
    use rom_converto_lib::info::X1zContent;

    let mut c = KeyValueTable::new();
    match &info.container {
        Some(container) => {
            c.push("Format", format!("X1Z v{}", container.format_version));
        }
        None => {
            c.push("Format", "Xbox One / Series X|S dump folder");
        }
    }
    if let Some(files) = info.file_count {
        c.push("Files", format!("{files}"));
    }
    if let Some(bytes) = info.total_file_bytes {
        c.push("Total file bytes", format!("{bytes}"));
    }
    if let Some(container) = &info.container {
        c.push("Compressed bytes", format!("{}", container.compressed_size));
        c.push("Block size", format!("{} bytes", container.block_size));
        c.push("Content ID", container.content_id.clone());
    }

    let mut t = KeyValueTable::new();
    t.push(
        "Content type",
        match info.content {
            X1zContent::Base => "Game",
            X1zContent::Update => "Update",
            X1zContent::Dlc => "DLC",
            X1zContent::Bundle => "Bundle",
        },
    );
    t.push("Version", info.version.clone());
    t.push("Platform", info.platform.clone());
    for (key, value) in [
        ("Title", &info.display_name),
        ("Title ID", &info.title_id),
        ("Publisher", &info.publisher),
        ("Identity name", &info.identity_name),
        ("Package full name", &info.package_full_name),
        ("Service config ID", &info.scid),
        ("Executable", &info.executable),
    ] {
        if let Some(value) = value {
            t.push(key, value.clone());
        }
    }
    if let Some(img) = &info.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);
    out
}

fn push_xex_rows(t: &mut KeyValueTable, xex: &XexInfo, include_shared: bool) {
    if let Some(name) = &xex.title_name {
        t.push("Title name", name.clone());
    }
    if include_shared {
        t.push("Title ID", xex.title_id_hex.clone());
    }
    t.push("Media ID", format!("{:08X}", xex.media_id));
    if include_shared {
        t.push("Version", xex.version.clone());
    }
    t.push("Base version", xex.base_version.clone());
    t.push("Disc", format!("{}/{}", xex.disc_number, xex.disc_count));
    t.push("Platform", format!("{}", xex.platform));
    if let Some(pe) = &xex.original_pe_name {
        t.push("Original PE name", pe.clone());
    }
    if include_shared {
        t.push("Region", xex.region_names.join(", "));
    }
    t.push("Allowed media", format!("0x{:08X}", xex.allowed_media));
    if include_shared && let Some(img) = &xex.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
}

fn render_ntr(info: &rom_converto_lib::info::NtrInfo) -> String {
    use rom_converto_lib::nintendo::ntr::info::NtrSecureAreaState;

    let mut c = KeyValueTable::new();
    c.push("Physical bytes", format!("{}", info.physical_bytes));
    c.push(
        "Cartridge capacity",
        format!(
            "{} bytes (code {})",
            info.capacity_bytes, info.device_capacity
        ),
    );
    c.push("NTR ROM size", format!("{}", info.ntr_rom_size));
    c.push(
        "ARM9",
        format!(
            "rom=0x{:X} entry=0x{:08X} load=0x{:08X} size={}",
            info.arm9.rom_offset, info.arm9.entry_address, info.arm9.load_address, info.arm9.size
        ),
    );
    c.push(
        "ARM7",
        format!(
            "rom=0x{:X} entry=0x{:08X} load=0x{:08X} size={}",
            info.arm7.rom_offset, info.arm7.entry_address, info.arm7.load_address, info.arm7.size
        ),
    );
    c.push(
        "File name table",
        format!("offset=0x{:X} size={}", info.fnt_offset, info.fnt_size),
    );
    c.push(
        "File allocation table",
        format!("offset=0x{:X} size={}", info.fat_offset, info.fat_size),
    );
    c.push(
        "Header CRC16",
        format!(
            "0x{:04X} (computed 0x{:04X}, {})",
            info.header_crc16,
            info.header_crc16_computed,
            if info.header_crc16_valid {
                "valid"
            } else {
                "invalid"
            }
        ),
    );
    c.push(
        "Secure area",
        match info.secure_area {
            NtrSecureAreaState::NotPresent => "not present",
            NtrSecureAreaState::Encrypted => "encrypted",
            NtrSecureAreaState::Decrypted => "decrypted",
        },
    );

    let mut t = KeyValueTable::new();
    t.push("Format", format!("Nintendo DS ({})", info.unit_code_name));
    t.push("Content type", "Game");
    if let Some(name) = info.banner.as_ref().and_then(|b| b.titles.primary()) {
        t.push("Title", name.replace('\n', " "));
    }
    t.push("Game title", info.game_title.clone());
    t.push("Title ID", info.game_code.clone());
    t.push("Maker code", info.maker_code.clone());
    t.push("Region", format!("0x{:02X}", info.region));
    t.push("Version", format!("{}", info.rom_version));
    t.push("Size", format!("{}", info.physical_bytes));
    if let Some(banner) = &info.banner {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                banner.icon.width,
                banner.icon.height,
                banner.icon.png_bytes.len()
            ),
        );
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);
    if let Some(dsi) = &info.dsi {
        section(&mut out, "DSi", &dsi_table(dsi));
    }
    if let Some(banner) = &info.banner {
        push_banner(&mut out, banner);
    }

    out
}

fn dsi_table(dsi: &rom_converto_lib::nintendo::ntr::info::NtrDsiInfo) -> KeyValueTable {
    let arm = |a: &rom_converto_lib::nintendo::ntr::info::NtrDsiArmInfo| {
        format!(
            "rom=0x{:X} load=0x{:08X} size={}",
            a.rom_offset, a.load_address, a.size
        )
    };
    let mut t = KeyValueTable::new();
    t.push("DSi title ID", dsi.title_id.clone());
    t.push("Region flags", format!("0x{:08X}", dsi.region_flags));
    t.push("TWL ROM size", format!("{}", dsi.twl_rom_size));
    t.push("ARM9i", arm(&dsi.arm9i));
    t.push("ARM7i", arm(&dsi.arm7i));
    t.push(
        "Public save size",
        format!("{} bytes", dsi.public_save_size),
    );
    t.push(
        "Private save size",
        format!("{} bytes", dsi.private_save_size),
    );
    t
}

fn push_banner(out: &mut String, banner: &rom_converto_lib::nintendo::ntr::info::NtrBannerInfo) {
    out.push_str(&format!(
        "Banner version: {} (CRC16 0x{:04X}, computed 0x{:04X}, {})\n\n",
        banner.banner_version,
        banner.banner_crc16,
        banner.banner_crc16_computed,
        if banner.banner_crc16_valid {
            "valid"
        } else {
            "invalid"
        }
    ));
    if !banner.titles.is_empty() {
        out.push_str("Banner titles:\n");
        for (lang, name) in &banner.titles.entries {
            out.push_str(&format!("  {:<10?}  {}\n", lang, name.replace('\n', " ")));
        }
        out.push('\n');
    }
}

fn push_checksum(t: &mut KeyValueTable, stored: String, computed: String, valid: bool) {
    t.push("Checksum", stored);
    t.push("Computed checksum", computed);
    t.push("Checksum valid", if valid { "yes" } else { "no" });
}

fn yes_no(v: bool) -> &'static str {
    if v { "yes" } else { "no" }
}

fn render_retro(info: &rom_converto_lib::info::RetroInfo) -> String {
    let mut t = retro_rom_table(&info.details);
    t.push("Size", format!("{}", info.file_size));
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "ROM", &t);
    out
}

/// Header rows of a cartridge or Sega disc, with its system as the format.
fn retro_rom_table(details: &rom_converto_lib::info::retro::RetroDetails) -> KeyValueTable {
    use rom_converto_lib::info::retro::RetroDetails;

    let (system, mut t) = match details {
        RetroDetails::Nes(n) => ("NES", retro_nes(n)),
        RetroDetails::Snes(s) => ("SNES", retro_snes(s)),
        RetroDetails::N64(n) => ("Nintendo 64", retro_n64(n)),
        RetroDetails::GameBoy(g) => ("Game Boy", retro_gb(g)),
        RetroDetails::Gba(g) => ("Game Boy Advance", retro_gba(g)),
        RetroDetails::MegaDrive(m) => ("Mega Drive", retro_md(m)),
        RetroDetails::MasterSystem(s) => ("Master System", retro_sms(s)),
        RetroDetails::GameGear(s) => ("Game Gear", retro_sms(s)),
        RetroDetails::VirtualBoy(v) => ("Virtual Boy", retro_vb(v)),
        RetroDetails::WonderSwan(w) => ("WonderSwan", retro_ws(w)),
        RetroDetails::NeoGeoPocket(n) => ("Neo Geo Pocket", retro_ngp(n)),
        RetroDetails::Lynx(l) => ("Atari Lynx", retro_lynx(l)),
        RetroDetails::Atari7800(a) => ("Atari 7800", retro_a78(a)),
        RetroDetails::Sega32x(m) => ("Sega 32X", retro_md(m)),
        RetroDetails::Fds(f) => ("Famicom Disk System", retro_fds(f)),
        RetroDetails::SegaSaturn(s) => ("Sega Saturn", retro_saturn(s)),
        RetroDetails::SegaCd(s) => ("Sega CD", retro_segacd(s)),
        RetroDetails::Dreamcast(d) => ("Dreamcast", retro_dreamcast(d)),
        RetroDetails::NesHeaderless => ("NES", retro_headerless()),
        RetroDetails::LynxHeaderless => ("Atari Lynx", retro_headerless()),
        RetroDetails::Atari7800Headerless => ("Atari 7800", retro_headerless()),
    };
    t.push("Format", system);
    t.push("Content type", "Game");
    t
}

/// A dump stripped of its console header carries no header fields.
fn retro_headerless() -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Header", "none (headerless)");
    t
}

fn retro_nes(info: &rom_converto_lib::nintendo::hvc::HvcInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Header", if info.nes2 { "NES 2.0" } else { "iNES" });
    t.push(
        "Mapper",
        match info.submapper {
            Some(sub) => format!("{} (submapper {})", info.mapper, sub),
            None => format!("{}", info.mapper),
        },
    );
    t.push("PRG ROM", format!("{} bytes", info.prg_rom_bytes));
    t.push("CHR ROM", format!("{} bytes", info.chr_rom_bytes));
    t.push("Mirroring", info.mirroring.clone());
    t.push("Battery", yes_no(info.battery));
    t.push("Trainer", yes_no(info.trainer));
    t.push("Four screen", yes_no(info.four_screen));
    t.push("Console type", info.console_type.clone());
    t.push("Timing", info.timing.clone());
    for (key, value) in [
        ("PRG RAM", info.prg_ram_bytes),
        ("PRG NVRAM", info.prg_nvram_bytes),
        ("CHR RAM", info.chr_ram_bytes),
        ("CHR NVRAM", info.chr_nvram_bytes),
    ] {
        if let Some(bytes) = value {
            t.push(key, format!("{} bytes", bytes));
        }
    }
    t
}

fn retro_snes(info: &rom_converto_lib::nintendo::shvc::ShvcInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.title.clone());
    t.push("Mapping", info.mapping.clone());
    t.push("Copier header", yes_no(info.copier_header));
    t.push("Header offset", format!("0x{:X}", info.header_offset));
    t.push("Map mode", format!("0x{:02X}", info.map_mode));
    t.push("FastROM", yes_no(info.fastrom));
    t.push("Chipset", format!("0x{:02X}", info.chipset));
    if let Some(co) = &info.coprocessor {
        t.push("Coprocessor", co.clone());
    }
    t.push("ROM size", format!("{} KiB", info.rom_size_kb));
    t.push("SRAM size", format!("{} KiB", info.sram_size_kb));
    t.push(
        "Region",
        match &info.region {
            Some(r) => format!("{} (0x{:02X})", r, info.country),
            None => format!("0x{:02X}", info.country),
        },
    );
    t.push("Licensee", format!("0x{:02X}", info.licensee));
    if let Some(maker) = &info.maker_code {
        t.push("Maker code", maker.clone());
    }
    if let Some(game_code) = &info.game_code {
        t.push("Game code", game_code.clone());
    }
    t.push("Version", format!("{}", info.version));
    push_checksum(
        &mut t,
        format!(
            "0x{:04X} (complement 0x{:04X})",
            info.checksum, info.checksum_complement
        ),
        format!("0x{:04X}", info.computed_checksum),
        info.checksum_valid,
    );
    t
}

fn retro_n64(info: &rom_converto_lib::nintendo::nus::NusInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.internal_name.clone());
    t.push("Title ID", info.game_id.clone());
    t.push("Byte order", info.byte_order.clone());
    t.push("Media", info.media.clone());
    t.push(
        "Region",
        match &info.region {
            Some(r) => format!("{} ({})", r, info.region_code),
            None => info.region_code.clone(),
        },
    );
    t.push("Version", format!("{}", info.version));
    t.push("CRC1", info.crc1.clone());
    t.push("CRC2", info.crc2.clone());
    t.push("Boot code CRC32", info.bootcode_crc32.clone());
    if let Some(cic) = &info.cic {
        t.push("CIC", cic.clone());
    }
    t
}

fn retro_gb(info: &rom_converto_lib::nintendo::dmg::DmgInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.title.clone());
    if let Some(code) = &info.manufacturer_code {
        t.push("Manufacturer code", code.clone());
    }
    t.push(
        "CGB",
        match &info.cgb {
            Some(c) => format!("{} (0x{:02X})", c, info.cgb_flag),
            None => format!("0x{:02X}", info.cgb_flag),
        },
    );
    t.push("SGB flag", format!("0x{:02X}", info.sgb_flag));
    t.push(
        "Cartridge type",
        match &info.cart_type_name {
            Some(n) => format!("{} (0x{:02X})", n, info.cart_type),
            None => format!("0x{:02X}", info.cart_type),
        },
    );
    if let Some(bytes) = info.rom_bytes {
        t.push("ROM size", format!("{} bytes", bytes));
    }
    if let Some(bytes) = info.ram_bytes {
        t.push("RAM size", format!("{} bytes", bytes));
    }
    t.push(
        "Destination",
        match &info.destination_name {
            Some(n) => format!("{} (0x{:02X})", n, info.destination),
            None => format!("0x{:02X}", info.destination),
        },
    );
    t.push("Licensee", info.licensee.clone());
    t.push("Version", format!("{}", info.version));
    t.push("Logo valid", yes_no(info.logo_valid));
    t.push(
        "Header checksum",
        format!(
            "0x{:02X} (computed 0x{:02X}, {})",
            info.header_checksum,
            info.computed_header_checksum,
            if info.header_checksum_valid {
                "valid"
            } else {
                "invalid"
            }
        ),
    );
    push_checksum(
        &mut t,
        format!("0x{:04X}", info.global_checksum),
        format!("0x{:04X}", info.computed_global_checksum),
        info.global_checksum_valid,
    );
    t
}

fn retro_gba(info: &rom_converto_lib::nintendo::agb::AgbInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.title.clone());
    t.push("Title ID", info.game_code.clone());
    if let Some(region) = &info.region {
        t.push("Region", region.clone());
    }
    t.push("Maker code", info.maker_code.clone());
    t.push("Version", format!("{}", info.version));
    if let Some(save) = &info.save_type {
        t.push("Save type", save.clone());
    }
    t.push("Logo valid", yes_no(info.logo_valid));
    push_checksum(
        &mut t,
        format!("0x{:02X}", info.header_checksum),
        format!("0x{:02X}", info.computed_header_checksum),
        info.header_checksum_valid,
    );
    t
}

fn retro_md(info: &rom_converto_lib::sega::md::MdInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.overseas_title.clone());
    t.push("Domestic title", info.domestic_title.clone());
    t.push("Title ID", info.serial.clone());
    t.push("Layout", info.format.clone());
    t.push("Console", info.console.clone());
    t.push("Copyright", info.copyright.clone());
    t.push("Device support", info.device_support.join(", "));
    t.push("Region", info.region.join(", "));
    t.push(
        "ROM range",
        format!("0x{:X}..0x{:X}", info.rom_start, info.rom_end),
    );
    push_checksum(
        &mut t,
        format!("0x{:04X}", info.checksum),
        format!("0x{:04X}", info.computed_checksum),
        info.checksum_valid,
    );
    t
}

fn retro_sms(info: &rom_converto_lib::sega::sms::SmsInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title ID", format!("{}", info.product_code));
    t.push("Header offset", format!("0x{:X}", info.header_offset));
    t.push("Version", format!("{}", info.version));
    t.push(
        "Region",
        match &info.region {
            Some(r) => format!("{} (0x{:X})", r, info.region_code),
            None => format!("0x{:X}", info.region_code),
        },
    );
    t.push(
        "ROM size",
        match info.rom_size_kb {
            Some(kb) => format!("{} KiB (code 0x{:X})", kb, info.rom_size_code),
            None => format!("code 0x{:X}", info.rom_size_code),
        },
    );
    push_checksum(
        &mut t,
        format!("0x{:04X}", info.checksum),
        format!("0x{:04X}", info.computed_checksum),
        info.checksum_valid,
    );
    t
}

fn retro_vb(info: &rom_converto_lib::nintendo::vue::VueInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.title.clone());
    t.push("Title ID", info.game_code.clone());
    t.push("Maker code", info.maker_code.clone());
    t.push("Version", format!("{}", info.version));
    t
}

fn retro_ws(info: &rom_converto_lib::bandai::ws::WsInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title ID", format!("0x{:02X}", info.game_id));
    t.push("Publisher ID", format!("0x{:02X}", info.publisher_id));
    t.push("Color", yes_no(info.color));
    t.push(
        "Save",
        match &info.save {
            Some(s) => format!("{} (0x{:02X})", s, info.save_type),
            None => format!("0x{:02X}", info.save_type),
        },
    );
    t.push("Version", format!("{}", info.version));
    push_checksum(
        &mut t,
        format!("0x{:04X}", info.checksum),
        format!("0x{:04X}", info.computed_checksum),
        info.checksum_valid,
    );
    t
}

fn retro_ngp(info: &rom_converto_lib::snk::ngp::NgpInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.title.clone());
    t.push("License", info.license.clone());
    t.push("Startup address", format!("0x{:08X}", info.startup_address));
    t.push("Catalog ID", format!("{}", info.catalog_id));
    t.push("Subcatalog ID", format!("{}", info.subcatalog_id));
    t.push(
        "Machine",
        match &info.machine_name {
            Some(n) => format!("{} (0x{:02X})", n, info.machine),
            None => format!("0x{:02X}", info.machine),
        },
    );
    t
}

fn retro_lynx(info: &rom_converto_lib::atari::handy::HandyInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.cart_name.clone());
    t.push("Manufacturer", info.manufacturer.clone());
    t.push("Version", format!("{}", info.version));
    t.push("Bank 0 page size", format!("{}", info.bank0_page_size));
    t.push("Bank 1 page size", format!("{}", info.bank1_page_size));
    t.push(
        "Rotation",
        match &info.rotation_name {
            Some(n) => format!("{} ({})", n, info.rotation),
            None => format!("{}", info.rotation),
        },
    );
    t
}

fn retro_a78(info: &rom_converto_lib::atari::a78::A78Info) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.title.clone());
    t.push("Version", format!("{}", info.version));
    t.push("Cart size", format!("{} bytes", info.cart_size));
    t.push("Cart type", format!("0x{:04X}", info.cart_type));
    t.push("Cart features", info.cart_features.join(", "));
    t.push(
        "Controller 1",
        match &info.controller1_name {
            Some(n) => format!("{} ({})", n, info.controller1),
            None => format!("{}", info.controller1),
        },
    );
    t.push(
        "Controller 2",
        match &info.controller2_name {
            Some(n) => format!("{} ({})", n, info.controller2),
            None => format!("{}", info.controller2),
        },
    );
    t.push("TV type", info.tv_type.clone());
    t.push("Save device", format!("{}", info.save_device));
    t
}

fn retro_fds(info: &rom_converto_lib::nintendo::fds::FdsInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    if let Some(first) = info.sides.first() {
        t.push("Title", first.game_name.clone());
        t.push("Version", format!("{}", first.version));
        t.push("Licensee code", format!("0x{:02X}", first.licensee_code));
        t.push(
            "Game type",
            match &first.game_type {
                Some(g) => format!("{} (0x{:02X})", g, first.game_type_code),
                None => format!("0x{:02X}", first.game_type_code),
            },
        );
        t.push(
            "Disk type",
            match &first.disk_type {
                Some(d) => format!("{} ({})", d, first.disk_type_code),
                None => format!("{}", first.disk_type_code),
            },
        );
        t.push(
            "Boot read file code",
            format!("{}", first.boot_read_file_code),
        );
        t.push(
            "Manufacture date",
            match &first.manufacture_date {
                Some(d) => format!("{} ({})", d, first.manufacture_date_raw),
                None => first.manufacture_date_raw.clone(),
            },
        );
    }
    t.push(
        "Header",
        if info.wrapper_header {
            "FDS header"
        } else {
            "none"
        },
    );
    t.push("Sides", format!("{}", info.side_count));
    for side in &info.sides {
        t.push(
            format!("Disk {} side {}", side.disk_number, side.side_number),
            side.game_name.clone(),
        );
    }
    t
}

fn retro_saturn(info: &rom_converto_lib::sega::saturn::SaturnInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.title.clone());
    t.push("Title ID", info.product_number.clone());
    t.push("Version", info.version.clone());
    t.push(
        "Region",
        format!("{} ({})", info.regions.join(", "), info.area_symbols),
    );
    t.push("Hardware ID", info.hardware_id.clone());
    t.push("Maker ID", info.maker_id.clone());
    t.push("Release date", info.release_date.clone());
    t.push("Device info", info.device_info.clone());
    t.push(
        "Peripherals",
        format!(
            "{} ({})",
            info.peripherals.join(", "),
            info.peripheral_symbols
        ),
    );
    t.push("Sector size", format!("{} bytes", info.sector_size));
    t
}

fn retro_segacd(info: &rom_converto_lib::sega::mcd::McdInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.overseas_title.clone());
    t.push("Domestic title", info.domestic_title.clone());
    t.push("Title ID", info.serial.clone());
    t.push("Region", info.region.join(", "));
    t.push("Hardware ID", info.hardware_id.clone());
    t.push("Console", info.console.clone());
    t.push("Copyright", info.copyright.clone());
    t.push("Device support", info.device_support.join(", "));
    t.push("Sector size", format!("{} bytes", info.sector_size));
    t
}

fn retro_dreamcast(info: &rom_converto_lib::sega::katana::KatanaInfo) -> KeyValueTable {
    let mut t = KeyValueTable::new();
    t.push("Title", info.title.clone());
    t.push("Title ID", info.product_number.clone());
    t.push("Version", info.version.clone());
    t.push(
        "Region",
        format!("{} ({})", info.regions.join(", "), info.area_symbols),
    );
    t.push("Hardware ID", info.hardware_id.clone());
    t.push("Maker ID", info.maker_id.clone());
    t.push("Maker name", info.maker_name.clone());
    t.push("Release date", info.release_date.clone());
    t.push("Device info", info.device_info.clone());
    t.push("Boot file", info.boot_filename.clone());
    t.push(
        "Peripherals",
        format!(
            "{} (0x{})",
            info.peripherals.join(", "),
            info.peripherals_raw
        ),
    );
    t.push("Sector size", format!("{} bytes", info.sector_size));
    if let Some(gdi) = &info.gdi {
        t.push("Tracks", format!("{}", gdi.track_count));
        for track in &gdi.tracks {
            t.push(
                format!("Track {}", track.number),
                format!(
                    "lba={} type={} sector={} {}",
                    track.lba, track.track_type, track.sector_size, track.filename
                ),
            );
        }
    }
    t
}

/// Spells out what the `DATA.PSAR` magic means, including that an
/// `NPUMDIMG` payload is an encrypted PSN UMD image.
fn psar_kind_label(kind: &rom_converto_lib::sony::psp::PsarKind) -> String {
    use rom_converto_lib::sony::psp::PsarKind;
    match kind {
        PsarKind::Npumdimg => "NPUMDIMG (encrypted PSN UMD image)".to_string(),
        PsarKind::Psisoimg => "PSISOIMG (PS1 Classic disc image)".to_string(),
        PsarKind::Pstitleimg => "PSTITLEIMG (PS1 Classic multi-disc container)".to_string(),
        PsarKind::Unknown { magic } => format!("unknown (magic {})", magic),
    }
}

fn render_pbp(info: &rom_converto_lib::info::PbpInfo) -> String {
    let mut c = KeyValueTable::new();
    if info.extracted {
        c.push("Format", "PSP PBP segments, extracted");
    } else {
        c.push("Format", format!("PSP PBP v0x{:X}", info.version));
    }
    c.push("Physical bytes", format!("{}", info.physical_bytes));
    c.push(
        "DATA.PSAR",
        match &info.psar_kind {
            Some(kind) => psar_kind_label(kind),
            None => "absent".to_string(),
        },
    );
    if !info.discs.is_empty() {
        c.push("Discs", format!("{}", info.discs.len()));
    }

    let mut t = KeyValueTable::new();
    if let Some(v) = &info.title {
        t.push("Title", v.clone());
    }
    if let Some(v) = &info.disc_id {
        t.push("Title ID", v.clone());
    }
    if let Some(v) = &info.disc_version {
        t.push("Version", v.clone());
    }
    if let Some(v) = &info.category {
        t.push(
            "Content type",
            match info.content_kind {
                Some(kind) => format!("{} ({})", kind.display_name(), v),
                None => match &info.category_label {
                    Some(label) => format!("{} ({})", label, v),
                    None => v.clone(),
                },
            },
        );
    }
    if let Some(v) = &info.psp_system_ver {
        t.push("Firmware", v.clone());
    }
    if let Some(v) = info.region {
        t.push("Region", format!("0x{:X}", v));
    }
    if let Some(v) = info.parental_level {
        t.push("Parental level", format!("{}", v));
    }
    if let Some(img) = &info.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    if let Some(img) = &info.background {
        t.push(
            "Background",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);

    if !info.discs.is_empty() {
        let mut inner = String::new();
        for (n, d) in info.discs.iter().enumerate() {
            inner.push_str(&format!(
                "  Disc {}  {}  {}  offset=0x{:X}  {} bytes\n",
                n + 1,
                d.serial.as_deref().unwrap_or("(no serial)"),
                d.title.as_deref().unwrap_or("(no title)"),
                d.offset,
                d.size
            ));
        }
        nested(&mut out, "Discs", &inner);
    }

    if !info.segments.is_empty() {
        let mut inner = String::new();
        for s in &info.segments {
            if s.present && info.extracted {
                inner.push_str(&format!("  {:<10}  {} bytes\n", s.name, s.size));
            } else if s.present {
                inner.push_str(&format!(
                    "  {:<10}  offset=0x{:X}  {} bytes\n",
                    s.name, s.offset, s.size
                ));
            } else {
                inner.push_str(&format!("  {:<10}  absent\n", s.name));
            }
        }
        nested(&mut out, "Inner files", &inner);
    }

    out
}

fn render_vpk(info: &rom_converto_lib::info::VpkInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push(
        "Format",
        if info.extracted {
            "PS Vita title folder"
        } else {
            "PS Vita VPK"
        },
    );
    c.push("Files", format!("{}", info.file_count));
    c.push("Total size", format!("{} bytes", info.total_size));

    let mut t = KeyValueTable::new();
    if let Some(v) = &info.title {
        t.push("Title", v.clone());
    }
    if let Some(v) = &info.title_id {
        t.push("Title ID", v.clone());
    }
    if let Some(v) = &info.content_id {
        t.push("Content ID", v.clone());
    }
    if let Some(v) = &info.app_ver {
        t.push("Version", v.clone());
    }
    if let Some(v) = &info.category {
        t.push(
            "Content type",
            match info.content_kind {
                Some(kind) => format!("{} ({})", kind.display_name(), v),
                None => match &info.category_label {
                    Some(label) => format!("{} ({})", label, v),
                    None => v.clone(),
                },
            },
        );
    }
    if let Some(img) = &info.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    if let Some(img) = &info.background {
        t.push(
            "Background",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);
    out
}

fn render_pkg(info: &rom_converto_lib::info::PkgInfo) -> String {
    use rom_converto_lib::sony::vita::pkg::PkgPlatform;

    let mut c = KeyValueTable::new();
    c.push("Format", "PSN PKG");
    c.push(
        "Platform",
        match info.platform {
            PkgPlatform::Ps3 => "PS3",
            PkgPlatform::Psp => "PSP",
            PkgPlatform::Vita => "PS Vita",
        },
    );
    c.push("Revision", format!("0x{:04X}", info.pkg_revision));
    c.push("Package type", format!("{}", info.pkg_type));
    c.push("Key type", format!("{}", info.key_type));
    c.push("Items", format!("{}", info.item_count));
    c.push("Total size", format!("{} bytes", info.total_size));
    c.push(
        "Data region",
        format!("offset=0x{:X} size={}", info.data_offset, info.data_size),
    );
    if let Some(v) = info.drm_type {
        c.push("DRM type", format!("{}", v));
    }
    if let Some(v) = info.package_flags {
        c.push("Package flags", format!("0x{:08X}", v));
    }
    if !info.meta_ids.is_empty() {
        c.push(
            "Metadata entries",
            info.meta_ids
                .iter()
                .map(|id| format!("0x{:X}", id))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }

    let mut t = KeyValueTable::new();
    if let Some(v) = &info.title {
        t.push("Title", v.clone());
    }
    if let Some(v) = &info.title_id {
        t.push("Title ID", v.clone());
    }
    t.push("Content ID", info.content_id.clone());
    t.push(
        "Content type",
        match &info.content_type_label {
            Some(label) => format!("{} ({})", label, info.content_type),
            None => format!("{}", info.content_type),
        },
    );
    if let Some(v) = &info.category {
        t.push(
            "Category",
            match info.content_kind {
                Some(kind) => format!("{} ({})", kind.display_name(), v),
                None => v.clone(),
            },
        );
    }
    if let Some(v) = &info.version {
        t.push("Version", v.clone());
    }
    if let Some(v) = &info.app_ver {
        t.push("App version", v.clone());
    }
    if let Some(v) = &info.system_ver {
        t.push("System version", v.clone());
    }
    if let Some(img) = &info.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    if let Some(img) = &info.background {
        t.push(
            "Background",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);
    out
}

/// Formats a BCD `yyyymmdd` version date, e.g. `0x20240115` -> `2024-01-15`.
/// A zero date means the field is unset.
fn format_version_date(v: u32) -> Option<String> {
    if v == 0 {
        return None;
    }
    let s = format!("{v:08X}");
    Some(format!("{}-{}-{}", &s[0..4], &s[4..6], &s[6..8]))
}

fn content_flags_row(flags: u32, labels: &[String]) -> String {
    if labels.is_empty() {
        format!("0x{flags:08X}")
    } else {
        format!("0x{:08X} ({})", flags, labels.join(", "))
    }
}

fn content_type_row(label: &Option<String>, content_type: u32) -> String {
    match label {
        Some(l) => format!("{l} (0x{content_type:X})"),
        None => format!("0x{content_type:X}"),
    }
}

fn cnt_entries_inner(entries: &[rom_converto_lib::sony::ps4::cnt::CntEntry]) -> String {
    let mut inner = String::new();
    for e in entries {
        let name = e.name.clone().unwrap_or_else(|| format!("0x{:04X}", e.id));
        let suffix = if e.encrypted { " [encrypted]" } else { "" };
        inner.push_str(&format!("  {}  {} bytes{}\n", name, e.size, suffix));
    }
    inner
}

fn render_ps4_pkg(info: &rom_converto_lib::info::Ps4PkgInfo) -> String {
    let mut c = KeyValueTable::new();
    c.push(
        "Format",
        match info.source {
            Ps4Source::Package => "PS4 PKG",
            Ps4Source::Folder => "PS4 title folder",
            Ps4Source::Zar => "PS4 ZArchive",
        },
    );
    if info.source == Ps4Source::Package {
        c.push("Finalized", if info.finalized { "yes" } else { "no" });
        c.push("DRM type", format!("{}", info.drm_type));
        c.push(
            "Content type",
            content_type_row(&info.content_type_label, info.content_type),
        );
        c.push(
            "Content flags",
            content_flags_row(info.content_flags, &info.content_flag_labels),
        );
        if let Some(date) = format_version_date(info.version_date) {
            c.push("Version date", date);
        }
        c.push("Entries", format!("{}", info.entry_count));
        c.push(
            "PFS image",
            format!(
                "offset=0x{:X} size={}",
                info.pfs_image_offset, info.pfs_image_size
            ),
        );
        c.push("Package size", format!("{} bytes", info.package_size));
    } else {
        c.push("Size", format!("{} bytes", info.file_size));
    }

    let mut t = KeyValueTable::new();
    if let Some(v) = &info.title {
        t.push("Title", v.clone());
    }
    if let Some(v) = &info.title_id {
        t.push("Title ID", v.clone());
    }
    if !info.content_id.is_empty() {
        t.push("Content ID", info.content_id.clone());
    }
    if let Some(cat) = &info.category {
        t.push(
            "Category",
            match &info.category_label {
                Some(label) => format!("{} ({})", label, cat),
                None => cat.clone(),
            },
        );
    }
    if let Some(v) = info.app_type {
        t.push(
            "App type",
            match &info.app_type_label {
                Some(label) => format!("{} ({})", label, v),
                None => format!("{}", v),
            },
        );
    }
    if let Some(v) = &info.app_ver {
        t.push("App version", v.clone());
    }
    if let Some(v) = &info.version {
        t.push("Version", v.clone());
    }
    if let Some(v) = &info.system_ver {
        t.push("System version", v.clone());
    }
    if let Some(v) = info.parental_level {
        t.push("Parental level", format!("{}", v));
    }
    if info.ps2_classic {
        t.push(
            "PS2 Classic",
            match info.emu_version {
                Some(ev) => format!("yes (EMU_VERSION {ev})"),
                None => "yes".to_string(),
            },
        );
    }
    if let Some(img) = &info.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    if let Some(img) = &info.background {
        t.push(
            "Background",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);
    if !info.entries.is_empty() {
        nested(&mut out, "Inner files", &cnt_entries_inner(&info.entries));
    }
    out
}

fn render_ps5_pkg(info: &rom_converto_lib::info::Ps5PkgInfo) -> String {
    use rom_converto_lib::sony::ps5::pkg::Ps5PkgImage;

    let image_label = match info.image {
        Ps5PkgImage::Cnt => "CNT",
        Ps5PkgImage::Fih => "FIH",
        Ps5PkgImage::Lih => "LIH",
    };

    let mut c = KeyValueTable::new();
    c.push(
        "Format",
        match info.source {
            Ps5Source::Package => "PS5 PKG",
            Ps5Source::Folder => "PS5 game folder",
            Ps5Source::Zar => "PS5 ZArchive",
        },
    );
    if info.source == Ps5Source::Package {
        c.push(
            "Image",
            match info.signed {
                Some(true) => format!("{image_label} (retail)"),
                Some(false) => format!("{image_label} (debug)"),
                None => image_label.to_string(),
            },
        );
        c.push("Finalized", if info.finalized { "yes" } else { "no" });
        c.push("DRM type", format!("{}", info.drm_type));
        c.push(
            "Content type",
            content_type_row(&info.content_type_label, info.content_type),
        );
        c.push(
            "Content flags",
            content_flags_row(info.content_flags, &info.content_flag_labels),
        );
        if let Some(date) = format_version_date(info.version_date) {
            c.push("Version date", date);
        }
        c.push("Entries", format!("{}", info.entry_count));
        c.push(
            "PFS image",
            format!(
                "offset=0x{:X} size={}",
                info.pfs_image_offset, info.pfs_image_size
            ),
        );
        c.push("Package size", format!("{} bytes", info.package_size));
    } else {
        c.push("Size", format!("{} bytes", info.file_size));
    }

    let mut t = KeyValueTable::new();
    if let Some(v) = &info.title {
        t.push("Title", v.clone());
    }
    if let Some(v) = &info.title_id {
        t.push("Title ID", v.clone());
    }
    if !info.content_id.is_empty() {
        t.push("Content ID", info.content_id.clone());
    }
    if let Some(v) = &info.content_version {
        t.push("Content version", v.clone());
    }
    if let Some(v) = &info.target_content_version {
        t.push("Target content version", v.clone());
    }
    if let Some(v) = &info.master_version {
        t.push("Master version", v.clone());
    }
    if let Some(v) = &info.required_system_version {
        t.push("Required firmware", v.clone());
    }
    if let Some(v) = &info.sdk_version {
        t.push("SDK", v.clone());
    }
    if let Some(v) = info.application_category_type {
        t.push(
            "Application category",
            match &info.application_category_label {
                Some(label) => format!("{} ({})", label, v),
                None => format!("{}", v),
            },
        );
    }
    if let Some(v) = &info.application_drm_type {
        t.push("DRM", v.clone());
    }
    if let Some(v) = &info.default_language {
        t.push("Default language", v.clone());
    }
    if let Some(v) = &info.creation_date {
        t.push("Created", v.clone());
    }
    if let Some(img) = &info.icon {
        t.push(
            "Icon",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    if let Some(img) = &info.background {
        t.push(
            "Background",
            format!(
                "{}x{} PNG ({} bytes)",
                img.width,
                img.height,
                img.png_bytes.len()
            ),
        );
    }
    order_rom(&mut t);

    let mut out = String::new();
    section(&mut out, "Container", &c);
    section(&mut out, "ROM", &t);
    if !info.entries.is_empty() {
        nested(&mut out, "Inner files", &cnt_entries_inner(&info.entries));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_field(out: &str, key: &str, value: &str) -> bool {
        out.lines()
            .any(|l| l.trim_start().starts_with(&format!("{key}:")) && l.contains(value))
    }

    #[test]
    fn table_aligns_to_longest_key() {
        let mut t = KeyValueTable::new();
        t.push("Short", "1").push("Much longer key", "2");
        let out = t.render();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2);
        // Both colons should be at the same column.
        let col1 = lines[0].find(':').unwrap();
        let col2 = lines[1].find(':').unwrap();
        assert_eq!(col1, "Short".len());
        assert_eq!(col2, "Much longer key".len());
    }

    #[test]
    fn render_chd_writes_format_line() {
        let info = rom_converto_lib::info::ChdInfo {
            version: 5,
            physical_bytes: 42,
            ..Default::default()
        };
        let out = render_chd(&info);
        assert!(has_field(&out, "Format", "CHD v5"));
        assert!(has_field(&out, "Physical bytes", "42"));
    }

    #[test]
    fn render_chd_writes_laserdisc_block() {
        use rom_converto_lib::disc::chd::info::{ChdLdInfo, ChdLdVbiInfo, LdClvTime, LdDiscType};

        let info = rom_converto_lib::info::ChdInfo {
            version: 5,
            ld: Some(ChdLdInfo {
                fps: "59.940058".to_string(),
                width: 720,
                height: 240,
                interlaced: true,
                channels: 2,
                sample_rate: 48000,
                frame_count: 1000,
                frame_rate: 29.970029,
                duration_seconds: 16.683,
                vbi: Some(ChdLdVbiInfo {
                    disc_type: LdDiscType::Clv,
                    white_flag_count: 12,
                    clv_start_time: Some(LdClvTime {
                        hours: 0,
                        minutes: 5,
                    }),
                    clv_end_time: Some(LdClvTime {
                        hours: 1,
                        minutes: 10,
                    }),
                    chapter_min: Some(1),
                    chapter_max: Some(9),
                    lead_in: true,
                    lead_out: false,
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        let out = render_chd(&info);
        assert!(out.contains("LaserDisc:"));
        assert!(out.contains("FPS:         29.970"), "{out}");
        assert!(out.contains("Duration:    16.7s"), "{out}");
        assert!(out.contains("Fields:      1000"), "{out}");
        assert!(out.contains("720x240"));
        assert!(out.contains("VBI:"));
        assert!(out.contains("CLV"));
        assert!(out.contains("0:05-1:10"));
        assert!(out.contains("Chapters"));
        assert!(out.contains("1-9"));
    }

    fn xiso_info(
        xbe: Option<rom_converto_lib::microsoft::xbox::XbeInfo>,
        xex: Option<XexInfo>,
    ) -> rom_converto_lib::info::XisoInfo {
        rom_converto_lib::info::XisoInfo {
            kind: rom_converto_lib::microsoft::xdvdfs::PartitionKind::Xgd2,
            base: 0,
            root_sector: 0,
            root_size: 0,
            file_count: 1,
            dir_count: 1,
            total_file_bytes: 100,
            image_size: 200,
            xbe,
            xex,
            root_entries: Vec::new(),
        }
    }

    fn xbe_info() -> rom_converto_lib::microsoft::xbox::XbeInfo {
        rom_converto_lib::microsoft::xbox::XbeInfo {
            title_id: 0x4D530539,
            title_id_hex: "4D530539".to_string(),
            title_id_code: "MS-1337".to_string(),
            title_name: "Test Game".to_string(),
            alternate_title_ids: vec![0x11223344],
            allowed_media: 1,
            allowed_media_names: vec!["Hard Disk".to_string()],
            region: 1,
            region_names: vec!["North America".to_string()],
            ratings: 0,
            disc_number: 1,
            version: 1,
            cert_timestamp: 0,
            icon: Some(rom_converto_lib::info::Image::new(
                vec![0x89, b'P', b'N', b'G'],
                128,
                128,
            )),
        }
    }

    fn xex_info() -> XexInfo {
        XexInfo {
            title_id: 0x4D5307E6,
            title_id_hex: "4D5307E6".to_string(),
            media_id: 0x12345678,
            version: "1.0.0.0".to_string(),
            version_raw: 0,
            base_version: "1.0.0.0".to_string(),
            base_version_raw: 0,
            disc_number: 1,
            disc_count: 1,
            platform: 0,
            original_pe_name: Some("default.exe".to_string()),
            region: 0xFFFFFFFF,
            region_names: vec!["World".to_string()],
            allowed_media: 0xFF,
            title_name: Some("Test Xenon Game".to_string()),
            icon: None,
        }
    }

    #[test]
    fn render_xbox_shows_xbe_section_when_present() {
        let info = xiso_info(Some(xbe_info()), None);
        let out = render_xbox(&info);
        assert!(has_field(&out, "Title name", "Test Game"));
        assert!(has_field(&out, "Title ID", "4D530539 (MS-1337)"));
        assert!(has_field(&out, "Region", "North America"));
        assert!(has_field(&out, "Allowed media", "Hard Disk"));
        assert!(has_field(&out, "Ratings", "0x00000000"));
        assert!(has_field(&out, "Cert timestamp", "0"));
        assert!(has_field(&out, "Alternate title IDs", "11223344"));
        assert!(has_field(&out, "Icon", "128x128 PNG (4 bytes)"));
    }

    #[test]
    fn render_xbox_omits_xbe_section_when_absent() {
        let info = xiso_info(None, None);
        let out = render_xbox(&info);
        assert!(!out.contains("Title name:"));
        assert!(!out.contains("Alternate title IDs:"));
    }

    #[test]
    fn render_xbox_shows_xex_section_when_present() {
        let info = xiso_info(None, Some(xex_info()));
        let out = render_xbox(&info);
        assert!(has_field(&out, "Title name", "Test Xenon Game"));
        assert!(has_field(&out, "Media ID", "12345678"));
        assert!(has_field(&out, "Disc", "1/1"));
    }

    #[test]
    fn render_xbox_does_not_duplicate_shared_keys_when_xbe_and_xex_present() {
        let info = xiso_info(Some(xbe_info()), Some(xex_info()));
        let out = render_xbox(&info);
        let count = |key: &str| {
            out.lines()
                .filter(|l| l.trim_start().starts_with(&format!("{key}:")))
                .count()
        };
        assert_eq!(count("Title ID"), 1);
        assert_eq!(count("Version"), 1);
        assert_eq!(count("Region"), 1);
        assert_eq!(count("Icon"), 1);
        assert!(has_field(&out, "Media ID", "12345678"));
    }

    #[test]
    fn render_xbox_omits_rom_section_when_no_xbe_or_xex() {
        let info = xiso_info(None, None);
        let out = render_xbox(&info);
        assert!(!out.contains("ROM:"));
        assert!(!out.contains("Content type:"));
    }

    #[test]
    fn render_xenon_shows_xex_section_when_present() {
        let info = rom_converto_lib::info::ZarInfo {
            file_count: 1,
            dir_count: 1,
            logical_size: 100,
            compressed_size: 50,
            block_count: 1,
            has_default_xex: true,
            xbe: None,
            xex: Some(xex_info()),
            root_entries: Vec::new(),
        };
        let out = render_xenon(&info);
        assert!(has_field(&out, "Title name", "Test Xenon Game"));
        assert!(has_field(&out, "Original PE name", "default.exe"));
    }

    #[test]
    fn render_xenon_shows_xbe_section_for_an_xbox_game() {
        let info = rom_converto_lib::info::ZarInfo {
            file_count: 1,
            dir_count: 0,
            logical_size: 100,
            compressed_size: 50,
            block_count: 1,
            has_default_xex: false,
            xbe: Some(xbe_info()),
            xex: None,
            root_entries: Vec::new(),
        };
        let out = render_xenon(&info);
        let xbe = xbe_info();
        assert!(has_field(&out, "Title name", &xbe.title_name));
        assert!(has_field(&out, "Content type", "Game"));
    }

    #[test]
    fn render_xbox_folder_shows_the_executable_title() {
        let info = rom_converto_lib::info::XboxFolderInfo {
            platform: "Xbox 360".to_string(),
            total_file_bytes: 100,
            xbe: None,
            xex: Some(xex_info()),
        };
        let out = render_xbox_folder(&info);
        assert!(has_field(&out, "Format", "Xbox 360 game folder"));
        assert!(has_field(&out, "Title name", "Test Xenon Game"));
        assert!(has_field(&out, "Title ID", "4D5307E6"));
    }

    #[test]
    fn render_god_shows_the_header_ids_and_title() {
        let info = rom_converto_lib::info::GodInfo {
            title_id: 0x4D53_07E6,
            media_id: 0x1122_3344,
            title_name: Some("Test GoD Game".to_string()),
            icon: None,
            physical_bytes: 100,
        };
        let out = render_god(&info);
        assert!(has_field(&out, "Title name", "Test GoD Game"));
        assert!(has_field(&out, "Title ID", "4D5307E6"));
        assert!(has_field(&out, "Media ID", "11223344"));
    }

    #[test]
    fn render_x1z_shows_the_package_and_its_container() {
        use rom_converto_lib::info::{X1zContainerInfo, X1zContent, X1zInfo};

        let mut info = X1zInfo {
            content: X1zContent::Dlc,
            platform: "Xbox Series X|S".to_string(),
            display_name: Some("Track Pack".to_string()),
            identity_name: None,
            publisher: Some("CN=Publisher".to_string()),
            version: "1.0.0.20".to_string(),
            package_full_name: None,
            title_id: Some("1A2B3C4D".to_string()),
            scid: None,
            executable: None,
            file_count: Some(8),
            total_file_bytes: Some(1000),
            icon: None,
            container: Some(X1zContainerInfo {
                format_version: "1.1".to_string(),
                compressed_size: 500,
                block_size: 131_072,
                content_id: "ab".repeat(32),
            }),
        };
        let out = render_x1z(&info);
        assert!(has_field(&out, "Format", "X1Z v1.1"));
        assert!(has_field(&out, "Files", "8"));
        assert!(has_field(&out, "Compressed bytes", "500"));
        assert!(has_field(&out, "Title", "Track Pack"));
        assert!(has_field(&out, "Title ID", "1A2B3C4D"));
        assert!(has_field(&out, "Content type", "DLC"));
        assert!(has_field(&out, "Platform", "Xbox Series X|S"));
        assert!(!out.contains("Executable:"));

        info.container = None;
        let out = render_x1z(&info);
        assert!(has_field(
            &out,
            "Format",
            "Xbox One / Series X|S dump folder"
        ));
        assert!(!out.contains("Compressed bytes:"));

        info.content = X1zContent::Update;
        info.file_count = None;
        let out = render_x1z(&info);
        assert!(has_field(&out, "Content type", "Update"));
        assert!(!out.contains("Files:"));
    }

    #[test]
    fn render_xenon_omits_xex_section_when_absent() {
        let info = rom_converto_lib::info::ZarInfo {
            file_count: 1,
            dir_count: 1,
            logical_size: 100,
            compressed_size: 50,
            block_count: 1,
            has_default_xex: false,
            xbe: None,
            xex: None,
            root_entries: Vec::new(),
        };
        let out = render_xenon(&info);
        assert!(!out.contains("Title name:"));
        assert!(!out.contains("ROM:"));
        assert!(!out.contains("Content type:"));
    }

    #[test]
    fn render_ctr_shows_ncsd_partitions_and_cia_contents() {
        let info = rom_converto_lib::info::CtrInfo {
            ncsd_partitions: vec![rom_converto_lib::nintendo::ctr::info::CtrPartitionEntry {
                index: 0,
                name: "Main".to_string(),
                offset: 0x4000,
                size: 0x1000,
            }],
            cia_contents: vec![rom_converto_lib::nintendo::ctr::info::CtrContentEntry {
                index: 0,
                content_id: "00000000".to_string(),
                size: 100,
                encrypted: true,
            }],
            ..Default::default()
        };
        let out = render_ctr(&info);
        assert!(out.contains("0  Main  4096 bytes @ 0x4000"));
        assert!(out.contains("0  00000000  100 bytes  encrypted"));
    }

    #[test]
    fn render_ctr_shows_normalized_content_type() {
        let info = rom_converto_lib::info::CtrInfo {
            title_id: "0004000000030800".to_string(),
            content_kind: Some(rom_converto_lib::info::ContentKind::Game),
            ..Default::default()
        };
        let out = render_ctr(&info);
        assert!(has_field(&out, "Content type", "Game"));
    }

    #[test]
    fn render_ctr_shows_the_cia_title_version() {
        let info = rom_converto_lib::info::CtrInfo {
            title_version: Some(1042),
            ..Default::default()
        };
        assert!(has_field(&render_ctr(&info), "Title version", "1042"));
        let cart = rom_converto_lib::info::CtrInfo::default();
        assert!(!render_ctr(&cart).contains("Title version"));
    }

    #[test]
    fn render_ctr_labels_a_cdn_folder() {
        let info = rom_converto_lib::info::CtrInfo {
            format: rom_converto_lib::nintendo::ctr::info::CtrFormat::Cdn,
            ..Default::default()
        };
        assert!(has_field(&render_ctr(&info), "Format", "3DS CDN title"));
    }

    #[test]
    fn render_ctr_names_the_missing_key_of_a_cia() {
        let info = rom_converto_lib::info::CtrInfo {
            missing_key: Some("common1".to_string()),
            content_unread: true,
            ..Default::default()
        };
        let out = render_ctr(&info);
        assert!(has_field(&out, "Missing key", "common1"));
        assert!(has_field(&out, "NCCH encrypted", "unknown"));
        let absent_content = render_ctr(&rom_converto_lib::info::CtrInfo {
            content_unread: true,
            ..Default::default()
        });
        assert!(!absent_content.contains("Missing key"));
        assert!(has_field(&absent_content, "NCCH encrypted", "unknown"));
        let decrypted = render_ctr(&rom_converto_lib::info::CtrInfo::default());
        assert!(!decrypted.contains("Missing key"));
        assert!(has_field(&decrypted, "NCCH encrypted", "no"));
        let keyless_icon = render_ctr(&rom_converto_lib::info::CtrInfo {
            ncch_encrypted: true,
            missing_key: Some("slot0x2CKeyX".to_string()),
            ..Default::default()
        });
        assert!(has_field(&keyless_icon, "NCCH encrypted", "yes"));
        assert!(has_field(&keyless_icon, "Missing key", "slot0x2CKeyX"));
    }

    #[test]
    fn render_ctr_shows_system_content_type() {
        let info = rom_converto_lib::info::CtrInfo {
            title_id: "0004001000030800".to_string(),
            content_kind: Some(rom_converto_lib::info::ContentKind::System),
            ..Default::default()
        };
        let out = render_ctr(&info);
        assert!(has_field(&out, "Content type", "System"));
    }

    fn z3ds_fixture() -> rom_converto_lib::nintendo::ctr::info::CtrZ3dsInfo {
        use rom_converto_lib::nintendo::ctr::info::{CtrZ3dsInfo, CtrZ3dsMetadataItem};
        CtrZ3dsInfo {
            underlying_magic: "CIA".to_string(),
            version: 1,
            compressed_size: 600,
            uncompressed_size: 1200,
            metadata: vec![CtrZ3dsMetadataItem {
                name: "zstdlevel".to_string(),
                value: "3".to_string(),
            }],
        }
    }

    #[test]
    fn render_ctr_shows_the_z3ds_header_and_metadata() {
        let info = rom_converto_lib::info::CtrInfo {
            compressed: true,
            z3ds: Some(z3ds_fixture()),
            ..Default::default()
        };
        let out = render_ctr(&info);
        assert!(out.contains("Z3DS:\n"));
        assert!(has_field(&out, "Underlying format", "CIA"));
        assert!(has_field(&out, "Compressed size", "600 bytes"));
        assert!(has_field(&out, "Original size", "1200 bytes"));
        assert!(has_field(&out, "zstdlevel", "3"));
        assert!(!render_ctr(&rom_converto_lib::info::CtrInfo::default()).contains("Z3DS:"));
    }

    #[test]
    fn render_ctr_shows_bundle_format_and_bundled_titles() {
        use rom_converto_lib::nintendo::ctr::bundle::BundleKind;
        use rom_converto_lib::nintendo::ctr::info::CtrBundledTitle;
        use rom_converto_lib::nintendo::ctr::info::CtrFormat;
        let info = rom_converto_lib::info::CtrInfo {
            format: CtrFormat::Ncsd,
            bundle_kind: Some(BundleKind::Cci),
            bundled_titles: vec![
                CtrBundledTitle {
                    name: "game.cci".to_string(),
                    size: 536870912,
                    main: true,
                    format: CtrFormat::Ncsd,
                    compressed: false,
                    encrypted: false,
                    title_id: "0004000000030800".to_string(),
                    content_kind: Some(rom_converto_lib::info::ContentKind::Game),
                    title: Some("Test Game".to_string()),
                    z3ds: None,
                    title_version: None,
                    product_code: "CTR-P-TEST".to_string(),
                    region_names: vec!["Europe".to_string()],
                    cia_contents: Vec::new(),
                },
                CtrBundledTitle {
                    name: "update.cia".to_string(),
                    size: 1234,
                    main: false,
                    format: CtrFormat::Cia,
                    compressed: true,
                    encrypted: true,
                    title_id: String::new(),
                    content_kind: None,
                    title: None,
                    z3ds: Some(z3ds_fixture()),
                    title_version: Some(1042),
                    product_code: String::new(),
                    region_names: Vec::new(),
                    cia_contents: vec![rom_converto_lib::nintendo::ctr::info::CtrContentEntry {
                        index: 0,
                        content_id: "00000000".to_string(),
                        size: 100,
                        encrypted: true,
                    }],
                },
            ],
            ..Default::default()
        };
        let out = render_ctr(&info);
        assert!(has_field(&out, "Format", "Bundle (BCCI), 3DS NCSD/CCI"));
        assert!(out.contains("      Underlying format:"));
        assert!(has_field(&out, "zstdlevel", "3"));
        assert!(out.contains("Bundled titles:"));
        assert!(out.contains(
            "game.cci  536870912 bytes  main  3DS NCSD/CCI  0004000000030800  Game  Test Game"
        ));
        assert!(out.contains("update.cia  1234 bytes  cia  3DS CIA zstd encrypted"));
        assert!(has_field(&out, "Product code", "CTR-P-TEST"));
        assert!(has_field(&out, "Region", "Europe"));
        assert!(has_field(&out, "Title version", "1042"));
        assert!(out.contains("        0  00000000  100 bytes  encrypted"));

        // A capped listing carries one extra line over the uncapped render,
        // without pinning its wording.
        let mut capped = info;
        capped.bundled_titles_truncated = true;
        let capped_out = render_ctr(&capped);
        assert_eq!(capped_out.lines().count(), out.lines().count() + 1);
    }

    #[test]
    fn render_dol_shows_fst_root_and_totals_when_truncated() {
        let info = rom_converto_lib::info::DolInfo {
            fst_root: vec![
                rom_converto_lib::nintendo::dol::info::DolFstEntry {
                    name: "boot.dol".to_string(),
                    size: 123,
                    is_dir: false,
                },
                rom_converto_lib::nintendo::dol::info::DolFstEntry {
                    name: "files".to_string(),
                    size: 0,
                    is_dir: true,
                },
            ],
            fst_file_count: 5,
            fst_dir_count: 2,
            ..Default::default()
        };
        let out = render_dol(&info);
        assert!(out.contains("boot.dol  123 bytes"));
        assert!(out.contains("files/"));
        assert!(out.contains("5 files, 2 dirs"));
    }

    #[test]
    fn render_wup_shows_disc_partitions() {
        let info = rom_converto_lib::info::WupInfo {
            disc_partitions: vec![rom_converto_lib::nintendo::wup::info::WupDiscPartition {
                name: "GM_DISC".to_string(),
                kind: "Game".to_string(),
                start_sector: 100,
            }],
            ..Default::default()
        };
        let out = render_wup(&info);
        assert!(out.contains("GM_DISC  Game  sector 100"));
    }

    #[test]
    fn render_wup_names_bundled_titles() {
        let title = |title_id_hex: &str, title_type: &str, name: Option<&str>| {
            rom_converto_lib::nintendo::wup::info::BundledTitle {
                title_id: 0,
                title_id_hex: title_id_hex.to_string(),
                title_type: title_type.to_string(),
                title_version: 48,
                name: name.map(str::to_string),
            }
        };
        let info = rom_converto_lib::info::WupInfo {
            bundled_titles: vec![
                title("0005000010102000", "Game", Some("Test Game")),
                title("0005000E10102000", "Update", None),
            ],
            ..Default::default()
        };
        let out = render_wup(&info);
        assert!(
            out.contains("0005000010102000  Game      v48  Test Game"),
            "{out}"
        );
        assert!(out.contains("0005000E10102000  Update    v48\n"), "{out}");
    }

    #[test]
    fn wup_encryption_derives_from_source_kind() {
        assert_eq!(wup_encryption("disc (Test Game)"), Some("encrypted"));
        assert_eq!(wup_encryption("nus"), Some("encrypted"));
        assert_eq!(wup_encryption("loadiine"), Some("decrypted"));
        assert_eq!(wup_encryption("wua (Test Game)"), Some("decrypted"));
        assert_eq!(wup_encryption("something else"), None);
    }

    #[test]
    fn render_wup_shows_encryption_row() {
        let info = rom_converto_lib::info::WupInfo {
            source_kind: "disc (Test Game)".to_string(),
            ..Default::default()
        };
        let out = render_wup(&info);
        assert!(has_field(&out, "Encryption", "encrypted"));
    }

    #[test]
    fn render_wup_shows_tmd_fields_only_with_a_tmd() {
        let loadiine = rom_converto_lib::info::WupInfo {
            source_kind: "loadiine".to_string(),
            ..Default::default()
        };
        let out = render_wup(&loadiine);
        assert!(!out.contains("Group ID:"), "{out}");
        assert!(!out.contains("Access rights:"), "{out}");

        let nus = rom_converto_lib::info::WupInfo {
            source_kind: "nus".to_string(),
            group_id: 0x1234,
            content_count: 2,
            warnings: vec!["meta/meta.xml: parse fst: bad magic".to_string()],
            ..Default::default()
        };
        let out = render_wup(&nus);
        assert!(has_field(&out, "Group ID", "0x1234"), "{out}");
        assert!(has_field(&out, "Access rights", "0x00000000"), "{out}");
        assert!(has_field(&out, "Warning", "meta/meta.xml"), "{out}");
    }

    #[test]
    fn render_wup_shows_wux_container() {
        let info = rom_converto_lib::info::WupInfo {
            wux: Some(rom_converto_lib::nintendo::wup::info::WuxContainerInfo {
                sector_size: 0x8000,
                logical_size: 327_680,
                stored_size: 131_104,
            }),
            ..Default::default()
        };
        let out = render_wup(&info);
        assert!(has_field(&out, "Sector size", "32768 bytes"), "{out}");
        assert!(has_field(&out, "Logical bytes", "327680"), "{out}");
        assert!(has_field(&out, "Stored bytes", "131104"), "{out}");

        let out = render_wup(&rom_converto_lib::info::WupInfo::default());
        assert!(!out.contains("Container:"), "{out}");
    }

    #[test]
    fn render_ps3_shows_icon_and_root_files() {
        let info = rom_converto_lib::info::Ps3Info {
            icon: Some(rom_converto_lib::info::Image {
                png_bytes: vec![0u8; 10],
                width: 128,
                height: 128,
            }),
            root_files: vec![rom_converto_lib::sony::ps3::info::Ps3RootEntry {
                name: "PS3_GAME".to_string(),
                size: 0,
                is_dir: true,
            }],
            encrypted: Some(false),
            ..Default::default()
        };
        let out = render_ps3(&info);
        assert!(has_field(&out, "Icon", "128x128 PNG (10 bytes)"));
        assert!(has_field(&out, "Encryption", "decrypted"));
        assert!(out.contains("PS3_GAME/"));
    }

    #[test]
    fn render_ps3_shows_background() {
        let info = rom_converto_lib::info::Ps3Info {
            background: Some(rom_converto_lib::info::Image {
                png_bytes: vec![0u8; 20],
                width: 1920,
                height: 1080,
            }),
            ..Default::default()
        };
        let out = render_ps3(&info);
        assert!(has_field(&out, "Background", "1920x1080 PNG (20 bytes)"));
    }

    #[test]
    fn disc_rom_table_shows_ps3_content() {
        let ps3 = rom_converto_lib::info::Ps3Info {
            title: Some("Test Game".to_string()),
            title_id: Some("BLUS30001".to_string()),
            ..Default::default()
        };
        let out = disc_rom_table(Some(&DiscContent::Ps3(ps3))).render();
        assert!(has_field(&out, "Title", "Test Game"));
        assert!(has_field(&out, "Title ID", "BLUS30001"));
        assert!(has_field(&out, "Format", "PS3 ISO"));
    }

    #[test]
    fn render_psx_shows_the_region() {
        let out = render_psx(&rom_converto_lib::info::PsxInfo {
            console: "PS1".to_string(),
            title_id: Some("SLPS-01567".to_string()),
            region: Some("NTSC-J".to_string()),
            ..Default::default()
        });
        assert!(has_field(&out, "Region", "NTSC-J"));
    }

    #[test]
    fn render_playlist_lists_each_entry_with_its_info_or_error() {
        use rom_converto_lib::playlist::info::{PlaylistEntry, PlaylistInfo};

        let disc = |serial: &str| rom_converto_lib::info::PsxInfo {
            console: "PS1".to_string(),
            title_id: Some(serial.to_string()),
            ..Default::default()
        };
        let entry = |path: &str, info: Option<InfoResult>, error: Option<&str>| PlaylistEntry {
            path: path.to_string(),
            info: info.map(Box::new),
            error: error.map(str::to_string),
        };
        let out = render_playlist(&PlaylistInfo {
            entries: vec![
                entry("a.cue", Some(InfoResult::Psx(disc("SLUS-99998"))), None),
                entry("b.cue", Some(InfoResult::Psx(disc("SLUS-99997"))), None),
                entry("c.cue", None, Some("cannot read c.cue")),
            ],
            truncated: false,
        });
        assert!(has_field(&out, "Entries", "3"));
        assert!(out.contains("Entry 1: a.cue:"), "{out}");
        assert!(has_field(&out, "Title ID", "SLUS-99998"));
        assert!(has_field(&out, "Title ID", "SLUS-99997"));
        assert!(out.contains("Entry 3: c.cue:"), "{out}");
        assert!(has_field(&out, "Error", "cannot read c.cue"));
    }

    #[test]
    fn render_chd_prints_ps3_content_like_a_ps3_iso() {
        let ps3 = rom_converto_lib::info::Ps3Info {
            title_id: Some("BLUS30001".to_string()),
            size_bytes: 4096,
            encrypted_sectors: 2,
            encrypted: Some(false),
            root_files: vec![rom_converto_lib::sony::ps3::info::Ps3RootEntry {
                name: "PS3_GAME".to_string(),
                size: 0,
                is_dir: true,
            }],
            ..Default::default()
        };
        let iso = render_ps3(&ps3);
        let chd = render_chd(&rom_converto_lib::info::ChdInfo {
            content: Some(DiscContent::Ps3(ps3)),
            ..Default::default()
        });
        for (key, value) in [
            ("Format", "PS3 ISO"),
            ("Encryption", "decrypted"),
            ("Encrypted sectors", "2"),
        ] {
            assert!(has_field(&iso, key, value), "{key} in {iso}");
            assert!(has_field(&chd, key, value), "{key} in {chd}");
        }
        assert!(has_field(&iso, "Physical bytes", "4096"), "{iso}");
        assert!(has_field(&chd, "Size", "4096"), "{chd}");
        assert!(chd.contains("Inner files:\n    PS3_GAME/"), "{chd}");
        assert!(!has_field(&chd, "Physical bytes", "4096"), "{chd}");
    }

    #[test]
    fn render_ps3_omits_the_encryption_row_when_undetermined() {
        let info = rom_converto_lib::info::Ps3Info::default();
        let out = render_ps3(&info);
        assert!(!out.contains("Encryption"));
    }

    #[test]
    fn render_ps3_leaves_the_sector_rows_out_without_a_disc_image() {
        for (source, format) in [
            (Ps3Source::Folder, "PS3 disc folder"),
            (Ps3Source::Zar, "PS3 ZArchive"),
        ] {
            let info = rom_converto_lib::info::Ps3Info {
                source,
                size_bytes: 4096,
                ..Default::default()
            };
            let out = render_ps3(&info);
            assert!(has_field(&out, "Format", format), "{out}");
            assert!(has_field(&out, "Size", "4096"), "{out}");
            for row in ["Regions", "sectors", "Encryption", "Physical bytes"] {
                assert!(!out.contains(row), "{out}");
            }
        }
    }

    #[test]
    fn render_ps3_shows_raw_category_when_content_kind_is_unknown() {
        let info = rom_converto_lib::info::Ps3Info {
            category: Some("XX".to_string()),
            ..Default::default()
        };
        let out = render_ps3(&info);
        assert!(has_field(&out, "Content type", "XX"));
    }

    #[test]
    fn render_nup_shows_platform_and_packages() {
        let info = rom_converto_lib::info::NupInfo {
            platform: "Switch 2".to_string(),
            file_size: 1234,
            packages: vec![rom_converto_lib::nintendo::nup::info::NupPackageInfo {
                kind: "base".to_string(),
                program_id: Some("0400000000001000".to_string()),
                version: 0,
                display_version: Some("1.2.0".to_string()),
                name: Some("Game".to_string()),
                publisher: Some("Pub".to_string()),
                file_count: 3,
                logical_size: 99,
                raw_files: 1,
                zstd_files: 2,
                ..Default::default()
            }],
            icon: None,
        };
        let out = render_nup(&info);
        assert!(has_field(&out, "Platform", "Switch 2"));
        assert!(out.contains("Package (base):"));
        assert!(has_field(&out, "Title", "Game"));
        assert!(has_field(&out, "Title ID", "0400000000001000"));
        assert!(has_field(&out, "Version", "1.2.0 (0)"));
        assert!(has_field(&out, "Codecs", "1 raw, 2 zstd"));
    }

    #[test]
    fn render_nup_and_nxar_show_the_control() {
        use rom_converto_lib::nintendo::nup::info::NupPackageInfo;
        use rom_converto_lib::nintendo::nx::info::{NxControl, NxNacpTitle};
        use rom_converto_lib::nintendo::nxar::info::NxarAppInfo;

        let control = NxControl {
            titles: vec![NxNacpTitle {
                language: "French".to_string(),
                name: "Jeu".to_string(),
                publisher: "Editeur".to_string(),
            }],
            video_capture_name: "Manual".to_string(),
            user_account_save: 4096,
            ..Default::default()
        };
        let nup = render_nup(&rom_converto_lib::info::NupInfo {
            packages: vec![NupPackageInfo {
                kind: "base".to_string(),
                control: Some(control.clone()),
                ..Default::default()
            }],
            ..Default::default()
        });
        let nxar = render_nxar(&rom_converto_lib::info::NxarInfo {
            apps: vec![NxarAppInfo {
                control: Some(control),
                ..Default::default()
            }],
            ..Default::default()
        });
        for out in [nup, nxar] {
            assert!(out.contains("Control:"), "{out}");
            assert!(has_field(&out, "Video capture", "Manual"), "{out}");
            assert!(
                out.contains("French") && out.contains("Jeu  (Editeur)"),
                "{out}"
            );
            assert!(out.contains("user             4096"), "{out}");
        }
    }

    #[test]
    fn render_nxar_shows_apps_and_snapshots() {
        use rom_converto_lib::nintendo::nxar::info::{NxarAppInfo, NxarSnapshotInfo};

        let info = rom_converto_lib::info::NxarInfo {
            platform: "Switch 1".to_string(),
            file_size: 10,
            apps: vec![NxarAppInfo {
                id: "0100000000010000".to_string(),
                platform: "Switch 1".to_string(),
                title: Some("Sample".to_string()),
                publisher: None,
                control: None,
            }],
            snapshots: vec![NxarSnapshotInfo {
                kind: "update".to_string(),
                app_id: "0100000000010000".to_string(),
                version: 65536,
                storage: "tree".to_string(),
                file_count: 4,
                ..Default::default()
            }],
            icon: None,
        };
        let out = render_nxar(&info);
        assert!(has_field(&out, "Platform", "Switch 1"));
        assert!(has_field(&out, "Title", "Sample"));
        assert!(out.contains("Snapshot (update):"));
        assert!(has_field(&out, "Version", "65536"));
        assert!(has_field(&out, "Storage", "tree"));
    }

    #[test]
    fn render_nx_shows_encryption_row() {
        let info = rom_converto_lib::info::NxInfo::default();
        let out = render_nx(&info);
        assert!(has_field(&out, "Encryption", "encrypted (standard keys)"));

        let info = rom_converto_lib::info::NxInfo {
            tickets: vec![rom_converto_lib::nintendo::nx::info::TicketSummary {
                file_name: "01020304.tik".to_string(),
                rights_id: "deadbeef".to_string(),
                master_key_revision: 0,
            }],
            ..Default::default()
        };
        let out = render_nx(&info);
        assert!(has_field(&out, "Encryption", "encrypted (titlekey)"));

        let info = rom_converto_lib::info::NxInfo {
            is_decrypted: true,
            tickets: vec![rom_converto_lib::nintendo::nx::info::TicketSummary {
                file_name: "01020304.tik".to_string(),
                rights_id: "deadbeef".to_string(),
                master_key_revision: 0,
            }],
            ..Default::default()
        };
        let out = render_nx(&info);
        assert!(has_field(&out, "Encryption", "decrypted (plaintext NCAs)"));
    }

    #[test]
    fn render_nx_shows_the_gamecard_header() {
        use rom_converto_lib::nintendo::nx::info::{XciCardInfo, XciHeaderSummary};

        let header = XciHeaderSummary {
            card_size: "4 GB".to_string(),
            package_id: "8750F4C0A9C5A966".to_string(),
            flags: 0x03,
            flag_names: vec!["AutoBoot".to_string(), "HistoryErase".to_string()],
            card_info_note: Some("CardInfo needs xci_header_key in prod.keys".to_string()),
            ..Default::default()
        };
        let mut info = rom_converto_lib::info::NxInfo {
            xci_header: Some(header.clone()),
            ..Default::default()
        };
        let out = render_nx(&info);
        assert!(has_field(&out, "Card size", "4 GB"), "{out}");
        assert!(has_field(&out, "Package ID", "8750F4C0A9C5A966"), "{out}");
        assert!(
            has_field(&out, "Flags", "0x03 (AutoBoot, HistoryErase)"),
            "{out}"
        );
        assert!(
            has_field(
                &out,
                "CardInfo",
                "CardInfo needs xci_header_key in prod.keys"
            ),
            "{out}"
        );

        info.xci_header = Some(XciHeaderSummary {
            card_info: Some(XciCardInfo {
                fw_version: 2,
                bus_speed: "50 MHz".to_string(),
                cup_version: 0x0C00_0000,
                cup_id: "0100000000000816".to_string(),
                compatibility: "Global".to_string(),
                ..Default::default()
            }),
            card_info_note: None,
            ..header
        });
        let out = render_nx(&info);
        assert!(has_field(&out, "Card firmware", "2"), "{out}");
        assert!(
            has_field(
                &out,
                "Bundled update",
                "3.0.0 (201326592), title 0100000000000816"
            ),
            "{out}"
        );
        assert!(has_field(&out, "Compatibility", "Global"), "{out}");
    }

    #[test]
    fn render_nx_names_related_titles() {
        use rom_converto_lib::nintendo::nx::info::{
            CnmtTitleKind, NxControl, NxFullInfo, NxNacpTitle, RelatedTitleSummary,
        };

        let related = |title_id, control| RelatedTitleSummary {
            title_id,
            title_id_hex: format!("{title_id:016X}"),
            kind: CnmtTitleKind::Patch,
            version: 65536,
            control,
        };
        let control = NxControl {
            titles: vec![NxNacpTitle {
                language: "AmericanEnglish".to_string(),
                name: "Game Plus".to_string(),
                publisher: "Pub".to_string(),
            }],
            ..Default::default()
        };
        let info = rom_converto_lib::info::NxInfo {
            full: Some(NxFullInfo {
                related_titles: vec![related(0x800, Some(control)), related(0x1001, None)],
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = render_nx(&info);
        assert!(out.contains("v65536  Game Plus (Pub)\n"), "{out}");
        assert!(
            out.contains("0000000000001001  Update          v65536\n"),
            "{out}"
        );
    }

    #[test]
    fn render_nx_firmware_shows_version_counts_and_decrypted() {
        let info = rom_converto_lib::info::NxFirmwareInfo {
            version: "23.0.1".to_string(),
            major: 23,
            minor: 0,
            micro: 1,
            nca_count: 238,
            title_count: 121,
            decrypted: true,
        };
        let out = render_nx_firmware(&info);
        assert!(has_field(&out, "Version", "23.0.1"));
        assert!(has_field(&out, "NCA files", "238"));
        assert!(has_field(&out, "Titles", "121"));
        assert!(has_field(&out, "Decrypted", "yes"));
    }

    #[test]
    fn render_nx_reports_ncz_containers_as_decrypted() {
        use rom_converto_lib::nintendo::nx::info::NxContainerKind;

        for kind in [NxContainerKind::Nsz, NxContainerKind::Xcz] {
            let info = rom_converto_lib::info::NxInfo {
                container_kind: kind,
                tickets: vec![rom_converto_lib::nintendo::nx::info::TicketSummary {
                    file_name: "01020304.tik".to_string(),
                    rights_id: "deadbeef".to_string(),
                    master_key_revision: 0,
                }],
                ..Default::default()
            };
            let out = render_nx(&info);
            assert!(has_field(&out, "Encryption", "decrypted (ncz sections)"));
        }

        let info = rom_converto_lib::info::NxInfo {
            container_kind: NxContainerKind::Nsz,
            ncz_files: vec![rom_converto_lib::nintendo::nx::info::NczFileSummary {
                name: "a.ncz".to_string(),
                mode: "block".to_string(),
                block_size: Some(1 << 20),
                stored_size: 100,
                original_size: 400,
            }],
            compression_ratio: Some(25.0),
            ..Default::default()
        };
        let out = render_nx(&info);
        assert!(has_field(&out, "Compression ratio", "25.00%"), "{out}");
        assert!(
            out.contains("block (1048576 byte blocks)") && out.contains("100 of 400 bytes"),
            "{out}"
        );

        let info = rom_converto_lib::info::NxInfo {
            container_kind: NxContainerKind::Xci,
            ..Default::default()
        };
        let out = render_nx(&info);
        assert!(has_field(&out, "Encryption", "encrypted (standard keys)"));
    }

    #[test]
    fn render_psp_shows_icon_and_background() {
        let info = rom_converto_lib::info::PspInfo {
            icon: Some(rom_converto_lib::info::Image {
                png_bytes: vec![0u8; 10],
                width: 144,
                height: 80,
            }),
            background: Some(rom_converto_lib::info::Image {
                png_bytes: vec![0u8; 20],
                width: 480,
                height: 272,
            }),
            ..Default::default()
        };
        let out = render_psp(&info);
        assert!(has_field(&out, "Icon", "144x80 PNG (10 bytes)"));
        assert!(has_field(&out, "Background", "480x272 PNG (20 bytes)"));
    }

    #[test]
    fn render_psp_shows_normalized_content_type() {
        let info = rom_converto_lib::info::PspInfo {
            category: Some("UG".to_string()),
            content_kind: Some(rom_converto_lib::info::ContentKind::Game),
            ..Default::default()
        };
        let out = render_psp(&info);
        assert!(has_field(&out, "Content type", "Game (UG)"));
    }

    #[test]
    fn render_chd_appends_pgtype_and_pgsub_to_track_line() {
        let info = rom_converto_lib::info::ChdInfo {
            version: 5,
            tracks: vec![rom_converto_lib::disc::chd::info::ChdTrack {
                number: 1,
                track_type: "MODE1/2048".to_string(),
                frames: 100,
                pad_frames: 0,
                pregap: 0,
                subtype: None,
                pgtype: Some("MODE1".to_string()),
                pgsub: Some("RW".to_string()),
                postgap: None,
                lba: None,
            }],
            ..Default::default()
        };
        let out = render_chd(&info);
        assert!(out.contains("pgtype=MODE1"));
        assert!(out.contains("pgsub=RW"));
    }

    #[test]
    fn render_chd_shows_gd_rom_pad_only_when_present() {
        let track = |pad_frames| rom_converto_lib::disc::chd::info::ChdTrack {
            number: 2,
            track_type: "AUDIO".to_string(),
            frames: 44550,
            pad_frames,
            ..Default::default()
        };
        let info = rom_converto_lib::info::ChdInfo {
            version: 5,
            tracks: vec![track(44350)],
            ..Default::default()
        };
        assert!(render_chd(&info).contains("pad=44350"));
        let info = rom_converto_lib::info::ChdInfo {
            version: 5,
            tracks: vec![track(0)],
            ..Default::default()
        };
        assert!(!render_chd(&info).contains("pad="));
    }

    #[test]
    fn render_chd_shows_the_sega_disc_header_it_carries() {
        use rom_converto_lib::info::retro::RetroDetails;
        use rom_converto_lib::sega::saturn::SaturnInfo;

        let saturn = SaturnInfo {
            sector_size: 2048,
            hardware_id: "SEGA SEGASATURN".to_string(),
            maker_id: "SEGA TP T-000".to_string(),
            product_number: "T-0001G".to_string(),
            version: "V1.000".to_string(),
            release_date: "19950301".to_string(),
            device_info: "CD-1/1".to_string(),
            area_symbols: "JU".to_string(),
            regions: vec!["Japan".to_string(), "North America".to_string()],
            peripheral_symbols: "J".to_string(),
            peripherals: vec!["Control pad".to_string()],
            title: "TEST GAME".to_string(),
        };
        let info = rom_converto_lib::info::ChdInfo {
            version: 5,
            content: Some(DiscContent::Retro(RetroDetails::SegaSaturn(saturn))),
            ..Default::default()
        };
        let out = render_chd(&info);
        assert!(has_field(&out, "Format", "Sega Saturn"));
        assert!(has_field(&out, "Title", "TEST GAME"));
        assert!(has_field(&out, "Title ID", "T-0001G"));
        assert!(has_field(&out, "Region", "Japan, North America (JU)"));
    }

    #[test]
    fn render_disc_lists_the_tracks_and_volume_fields() {
        use rom_converto_lib::disc::info::DiscTrack;
        use rom_converto_lib::util::iso9660::IsoVolumeInfo;

        let track = |number, mode: &str, sector_size| DiscTrack {
            number,
            mode: mode.to_string(),
            sector_size,
            sectors: Some(300),
            file: "game.bin".to_string(),
        };
        let info = rom_converto_lib::info::DiscImageInfo {
            format: "CUE/BIN".to_string(),
            tracks: vec![track(1, "MODE1/2352", 2352), track(2, "AUDIO", 2352)],
            physical_bytes: 600 * 2352,
            volume: Some(IsoVolumeInfo {
                volume_id: Some("GAME_DISC".to_string()),
                volume_sectors: 300,
                ..Default::default()
            }),
        };
        let out = render_disc(&info);
        assert!(has_field(&out, "Format", "CUE/BIN"));
        assert!(has_field(&out, "Volume ID", "GAME_DISC"));
        assert!(has_field(&out, "Volume size", "300 sectors"));
        assert!(out.contains("MODE1/2352") && out.contains("AUDIO"));
        assert!(out.contains("sectors=300"));
    }

    #[test]
    fn render_chd_names_the_media_and_gd_rom_track_lbas() {
        use rom_converto_lib::disc::chd::info::{ChdMedia, ChdTrack};

        let info = rom_converto_lib::info::ChdInfo {
            version: 5,
            media: Some(ChdMedia::GdRom),
            tracks: vec![ChdTrack {
                number: 3,
                track_type: "MODE1_RAW".to_string(),
                frames: 350,
                lba: Some(45000),
                ..Default::default()
            }],
            ..Default::default()
        };
        let out = render_chd(&info);
        assert!(has_field(&out, "Media", "GD-ROM"));
        assert!(out.contains("lba=45000"));
    }

    #[test]
    fn render_wad_shows_the_title_and_the_missing_key() {
        use rom_converto_lib::info::{LanguageCode, MultilingualString};
        use rom_converto_lib::nintendo::rvl::info::WadContent;

        let info = rom_converto_lib::info::WadInfo {
            container: "CDN".to_string(),
            title_id: "0001000152414241".to_string(),
            title_version: 513,
            ios_slot: Some(35),
            contents: vec![WadContent {
                content_id: "0000000A".to_string(),
                index: 1,
                content_type: 1,
                size: 4147,
            }],
            imet_names: Some(MultilingualString::from_pairs([(
                LanguageCode::English,
                "Test Channel".to_string(),
            )])),
            missing_key: Some("wii_common_key".to_string()),
            ..Default::default()
        };
        let out = render_wad(&info);
        assert!(has_field(&out, "Title", "Test Channel"));
        assert!(has_field(&out, "Title ID", "0001000152414241"));
        assert!(has_field(&out, "Version", "513"));
        assert!(has_field(&out, "IOS slot", "IOS35"));
        assert!(has_field(&out, "Missing key", "wii_common_key"));
        assert!(out.contains("0000000A  index=1"));
    }

    #[test]
    fn render_rvl_shows_system_version() {
        let info = rom_converto_lib::info::RvlInfo {
            tmd: Some(rom_converto_lib::nintendo::rvl::info::RvlTmdInfo {
                title_id: 0x0001000012345678,
                title_id_hex: "0001000012345678".to_string(),
                title_version: 1,
                system_version: 0x0000000100000021,
                ios_slot: None,
                region_name: "NTSC-U".to_string(),
                content_count: 1,
                access_rights: 0,
            }),
            ..Default::default()
        };
        let out = render_rvl(&info);
        assert!(has_field(&out, "System version", "0000000100000021"));
    }

    #[test]
    fn render_dol_and_rvl_show_the_container_details() {
        use rom_converto_lib::info::{DolInfo, RvlInfo};
        use rom_converto_lib::nintendo::disc::input::{DiscContainerDetails, NkitDetails};

        let rvz = DolInfo {
            container: "RVZ".to_string(),
            container_details: Some(DiscContainerDetails {
                compression: Some("zstd".to_string()),
                compression_level: Some(5),
                chunk_size: Some(0x20000),
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = render_dol(&rvz);
        assert!(has_field(&out, "Compression", "zstd"));
        assert!(has_field(&out, "Compression level", "5"));
        assert!(has_field(&out, "Chunk size", "131072 bytes"));

        let nkit = DolInfo {
            container: "NKit".to_string(),
            container_details: Some(DiscContainerDetails {
                nkit: Some(NkitDetails {
                    source_crc: 0x1234_ABCD,
                    image_size: 0x5705_8000,
                    forced_junk_id: Some("GALE".to_string()),
                    update_partition_crc: None,
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = render_dol(&nkit);
        assert!(has_field(&out, "NKit source CRC", "1234ABCD"));
        assert!(has_field(&out, "NKit junk ID", "GALE"));
        assert!(!out.contains("NKit update partition CRC"));

        let wbfs = RvlInfo {
            container: "WBFS".to_string(),
            container_details: Some(DiscContainerDetails {
                block_size: Some(0x20_0000),
                part_count: Some(3),
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = render_rvl(&wbfs);
        assert!(has_field(&out, "Block size", "2097152 bytes"));
        assert!(has_field(&out, "Parts", "3"));

        let iso = RvlInfo {
            container: "ISO".to_string(),
            ..Default::default()
        };
        assert!(!render_rvl(&iso).contains("Container:"));
    }

    #[test]
    fn render_ntr_shows_secure_area_crc_and_banner_titles() {
        use rom_converto_lib::info::{LanguageCode, MultilingualString};
        use rom_converto_lib::nintendo::ntr::info::{NtrBannerInfo, NtrSecureAreaState};

        let info = rom_converto_lib::info::NtrInfo {
            game_code: "ARCE".to_string(),
            secure_area: NtrSecureAreaState::Encrypted,
            header_crc16: 0x1234,
            header_crc16_computed: 0x1234,
            header_crc16_valid: true,
            banner: Some(NtrBannerInfo {
                banner_version: 1,
                titles: MultilingualString::from_pairs([(
                    LanguageCode::English,
                    "Test Game".to_string(),
                )]),
                banner_crc16: 0xABCD,
                banner_crc16_computed: 0xABCD,
                banner_crc16_valid: true,
                icon: rom_converto_lib::info::Image {
                    png_bytes: vec![0u8; 10],
                    width: 32,
                    height: 32,
                },
            }),
            ..Default::default()
        };
        let out = render_ntr(&info);
        assert!(has_field(&out, "Secure area", "encrypted"));
        assert!(has_field(
            &out,
            "Header CRC16",
            "0x1234 (computed 0x1234, valid)"
        ));
        assert!(has_field(&out, "Title", "Test Game"));
        assert!(has_field(&out, "Icon", "32x32 PNG (10 bytes)"));
        assert!(out.contains("Banner titles:"));
    }

    #[test]
    fn render_ntr_shows_the_dsi_header() {
        use rom_converto_lib::nintendo::ntr::info::{NtrDsiArmInfo, NtrDsiInfo};

        let info = rom_converto_lib::info::NtrInfo {
            dsi: Some(NtrDsiInfo {
                title_id: "000300044B415245".to_string(),
                region_flags: 2,
                twl_rom_size: 0x18000,
                arm9i: NtrDsiArmInfo {
                    rom_offset: 0xC000,
                    load_address: 0x0280_0000,
                    size: 0x1000,
                },
                arm7i: NtrDsiArmInfo::default(),
                public_save_size: 0x4000,
                private_save_size: 0,
            }),
            ..Default::default()
        };
        let out = render_ntr(&info);
        assert!(out.contains("DSi:"));
        assert!(has_field(&out, "DSi title ID", "000300044B415245"));
        assert!(has_field(&out, "Region flags", "0x00000002"));
        assert!(has_field(&out, "TWL ROM size", "98304"));
        assert!(has_field(
            &out,
            "ARM9i",
            "rom=0xC000 load=0x02800000 size=4096"
        ));
        assert!(has_field(&out, "Public save size", "16384 bytes"));
        assert!(!render_ntr(&Default::default()).contains("DSi:"));
    }

    #[test]
    fn render_ctr_shows_the_srl_banner_of_a_dsiware_cia() {
        use rom_converto_lib::info::{LanguageCode, MultilingualString};

        let info = rom_converto_lib::info::CtrInfo {
            srl_banner: Some(rom_converto_lib::nintendo::ntr::info::NtrBannerInfo {
                banner_version: 3,
                titles: MultilingualString::from_pairs([(
                    LanguageCode::English,
                    "DSi Game\nPublisher".to_string(),
                )]),
                banner_crc16: 0xABCD,
                banner_crc16_computed: 0xABCD,
                banner_crc16_valid: true,
                icon: rom_converto_lib::info::Image {
                    png_bytes: vec![0u8; 10],
                    width: 32,
                    height: 32,
                },
            }),
            ..Default::default()
        };
        let out = render_ctr(&info);
        assert!(out.contains("Banner titles:"));
        assert!(out.contains("DSi Game Publisher"));
    }

    #[test]
    fn render_retro_shows_checksum_lines() {
        use rom_converto_lib::info::retro::RetroDetails;
        use rom_converto_lib::nintendo::agb::AgbInfo;

        let info = rom_converto_lib::info::RetroInfo {
            file_size: 4096,
            details: RetroDetails::Gba(AgbInfo {
                title: "TEST GAME".to_string(),
                game_code: "AXVE".to_string(),
                region: Some("Europe".to_string()),
                maker_code: "01".to_string(),
                version: 1,
                header_checksum: 0x5A,
                computed_header_checksum: 0x5B,
                header_checksum_valid: false,
                logo_valid: true,
                save_type: Some("SRAM".to_string()),
            }),
        };
        let out = render_retro(&info);
        assert!(has_field(&out, "Save type", "SRAM"));
        assert!(has_field(&out, "Format", "Game Boy Advance"));
        assert!(has_field(&out, "Title", "TEST GAME"));
        assert!(has_field(&out, "Checksum", "0x5A"));
        assert!(has_field(&out, "Computed checksum", "0x5B"));
        assert!(has_field(&out, "Checksum valid", "no"));
        assert!(has_field(&out, "Size", "4096"));
    }

    #[test]
    fn render_retro_shows_the_snes_extended_header() {
        use rom_converto_lib::info::retro::RetroDetails;
        use rom_converto_lib::nintendo::shvc::ShvcInfo;

        let out = render_retro(&rom_converto_lib::info::RetroInfo {
            file_size: 0x10000,
            details: RetroDetails::Snes(ShvcInfo {
                mapping: "HiROM".to_string(),
                copier_header: false,
                header_offset: 0xFFC0,
                title: "TEST".to_string(),
                map_mode: 0x31,
                fastrom: true,
                chipset: 0,
                coprocessor: None,
                rom_size_kb: 512,
                sram_size_kb: 0,
                country: 1,
                region: None,
                licensee: 0x33,
                version: 0,
                checksum: 0,
                checksum_complement: 0xFFFF,
                computed_checksum: 0,
                checksum_valid: true,
                maker_code: Some("01".to_string()),
                game_code: Some("ARWE".to_string()),
            }),
        });
        assert!(has_field(&out, "Maker code", "01"), "{out}");
        assert!(has_field(&out, "Game code", "ARWE"), "{out}");
    }

    #[test]
    fn render_archive_member_names_the_member_and_its_matches() {
        let out = render_archive_member(&ArchiveMemberInfo {
            name: "roms/a.gba".to_string(),
            candidates: 2,
        });
        assert!(out.starts_with("Archive:"), "{out}");
        assert!(has_field(&out, "Member", "roms/a.gba"), "{out}");
        assert!(has_field(&out, "Matching members", "2"), "{out}");
    }

    #[test]
    fn render_retro_marks_headerless_dumps() {
        use rom_converto_lib::info::retro::RetroDetails;

        for (details, system) in [
            (RetroDetails::NesHeaderless, "NES"),
            (RetroDetails::LynxHeaderless, "Atari Lynx"),
            (RetroDetails::Atari7800Headerless, "Atari 7800"),
        ] {
            let out = render_retro(&rom_converto_lib::info::RetroInfo {
                file_size: 32768,
                details,
            });
            assert!(has_field(&out, "Format", system), "{out}");
            assert!(has_field(&out, "Header", "headerless"), "{out}");
            assert!(has_field(&out, "Size", "32768"), "{out}");
        }
    }

    #[test]
    fn render_pbp_states_npumdimg_is_encrypted_and_lists_segments() {
        use rom_converto_lib::sony::psp::{PbpSegmentInfo, PsarKind};

        let info = rom_converto_lib::info::PbpInfo {
            physical_bytes: 1024,
            version: 0x10000,
            title: Some("Test EBOOT".to_string()),
            disc_id: Some("NPUH10041".to_string()),
            disc_version: Some("1.02".to_string()),
            category: Some("UG".to_string()),
            category_label: Some("UMD game".to_string()),
            content_kind: Some(rom_converto_lib::info::ContentKind::Game),
            psp_system_ver: Some("6.20".to_string()),
            parental_level: Some(5),
            region: Some(0x8000),
            icon: None,
            background: Some(rom_converto_lib::info::Image {
                png_bytes: vec![0u8; 20],
                width: 480,
                height: 272,
            }),
            segments: vec![
                PbpSegmentInfo {
                    name: "PARAM.SFO".to_string(),
                    offset: 0x28,
                    size: 100,
                    present: true,
                },
                PbpSegmentInfo {
                    name: "PIC0.PNG".to_string(),
                    offset: 0x8C,
                    size: 0,
                    present: false,
                },
            ],
            psar_kind: Some(PsarKind::Npumdimg),
            discs: Vec::new(),
            extracted: false,
        };
        let out = render_pbp(&info);
        assert!(has_field(
            &out,
            "DATA.PSAR",
            "NPUMDIMG (encrypted PSN UMD image)"
        ));
        assert!(has_field(&out, "Content type", "Game (UG)"));
        assert!(has_field(&out, "Background", "480x272 PNG (20 bytes)"));
        assert!(out.contains("PARAM.SFO"));
        assert!(out.contains("absent"));
        assert!(!out.contains("Discs"));
    }

    #[test]
    fn render_pbp_lists_every_disc_of_a_ps1_eboot() {
        use rom_converto_lib::sony::psp::{PsarKind, info::PbpDiscInfo};

        let disc = |serial: &str, offset| PbpDiscInfo {
            serial: Some(serial.to_string()),
            title: Some("Game".to_string()),
            offset,
            size: 0x10_0400,
        };
        let info = rom_converto_lib::info::PbpInfo {
            physical_bytes: 0x30_0000,
            version: 0x10000,
            title: Some("Game".to_string()),
            disc_id: Some("SLPS99998".to_string()),
            disc_version: None,
            category: None,
            category_label: None,
            content_kind: None,
            psp_system_ver: None,
            parental_level: None,
            region: None,
            icon: None,
            background: None,
            segments: Vec::new(),
            psar_kind: Some(PsarKind::Pstitleimg),
            discs: vec![disc("SLPS99998", 0x8000), disc("SLPS99997", 0x11_0000)],
            extracted: false,
        };
        let out = render_pbp(&info);
        assert!(has_field(&out, "Discs", "2"));
        assert!(out.contains("Disc 1  SLPS99998  Game  offset=0x8000"));
        assert!(out.contains("Disc 2  SLPS99997  Game  offset=0x110000"));
    }

    #[test]
    fn render_vpk_shows_category_label_and_totals() {
        let info = rom_converto_lib::info::VpkInfo {
            title: Some("Example Game".to_string()),
            title_id: Some("PCSF00001".to_string()),
            category: Some("gd".to_string()),
            category_label: Some("Application".to_string()),
            file_count: 3,
            total_size: 4096,
            ..Default::default()
        };
        let out = render_vpk(&info);
        assert!(has_field(&out, "Content type", "Application (gd)"));
        assert!(has_field(&out, "Files", "3"));
        assert!(has_field(&out, "Total size", "4096 bytes"));
    }

    #[test]
    fn render_vpk_shows_normalized_content_type() {
        let info = rom_converto_lib::info::VpkInfo {
            category: Some("gp".to_string()),
            category_label: Some("Patch".to_string()),
            content_kind: Some(rom_converto_lib::info::ContentKind::Update),
            ..Default::default()
        };
        let out = render_vpk(&info);
        assert!(has_field(&out, "Content type", "Update (gp)"));
    }

    #[test]
    fn render_vpk_names_a_title_folder() {
        let info = rom_converto_lib::info::VpkInfo {
            extracted: true,
            ..Default::default()
        };
        assert!(has_field(
            &render_vpk(&info),
            "Format",
            "PS Vita title folder"
        ));
    }

    #[test]
    fn render_pbp_of_extracted_segments_shows_no_version_or_offsets() {
        use rom_converto_lib::sony::psp::PbpSegmentInfo;

        let info = rom_converto_lib::info::PbpInfo {
            physical_bytes: 100,
            version: 0,
            title: Some("Test EBOOT".to_string()),
            disc_id: None,
            disc_version: None,
            category: None,
            category_label: None,
            content_kind: None,
            psp_system_ver: None,
            parental_level: None,
            region: None,
            icon: None,
            background: None,
            segments: vec![PbpSegmentInfo {
                name: "PARAM.SFO".to_string(),
                offset: 0,
                size: 100,
                present: true,
            }],
            psar_kind: None,
            discs: Vec::new(),
            extracted: true,
        };
        let out = render_pbp(&info);
        assert!(has_field(&out, "Format", "PSP PBP segments, extracted"));
        assert!(out.contains("PARAM.SFO   100 bytes"), "{out}");
        assert!(!out.contains("offset="), "{out}");
    }

    #[test]
    fn render_pkg_shows_content_type_and_key_type() {
        let info = rom_converto_lib::info::PkgInfo {
            content_id: "EP9000-PCSF00001_00-EXAMPLE000000000".to_string(),
            content_type_label: Some("PS Vita application".to_string()),
            content_type: 0x15,
            key_type: 2,
            item_count: 4,
            ..Default::default()
        };
        let out = render_pkg(&info);
        assert!(has_field(&out, "Format", "PSN PKG"));
        assert!(has_field(&out, "Content type", "PS Vita application (21)"));
        assert!(has_field(&out, "Key type", "2"));
        assert!(has_field(
            &out,
            "Content ID",
            "EP9000-PCSF00001_00-EXAMPLE000000000"
        ));
    }

    #[test]
    fn render_pkg_shows_platform_row() {
        use rom_converto_lib::sony::vita::pkg::PkgPlatform;

        let info = rom_converto_lib::info::PkgInfo {
            platform: PkgPlatform::Psp,
            content_id: "UP9000-NPUG80001_00-EXAMPLE000000000".to_string(),
            ..Default::default()
        };
        let out = render_pkg(&info);
        assert!(has_field(&out, "Platform", "PSP"));
    }

    #[test]
    fn render_pkg_shows_versions() {
        let info = rom_converto_lib::info::PkgInfo {
            app_ver: Some("01.03".to_string()),
            version: Some("01.00".to_string()),
            system_ver: Some("04.8100".to_string()),
            ..Default::default()
        };
        let out = render_pkg(&info);
        assert!(has_field(&out, "Version", "01.00"));
        assert!(has_field(&out, "App version", "01.03"));
        assert!(has_field(&out, "System version", "04.8100"));
    }

    #[test]
    fn format_version_date_decodes_bcd() {
        assert_eq!(
            format_version_date(0x20240115),
            Some("2024-01-15".to_string())
        );
        assert_eq!(format_version_date(0), None);
    }

    #[test]
    fn render_ps4_pkg_shows_content_type_and_entries() {
        let info = rom_converto_lib::info::Ps4PkgInfo {
            content_id: "UP9000-CUSA00001_00-EXAMPLE0000000000".to_string(),
            content_type: 0x1A,
            content_type_label: Some("PS4 game data".to_string()),
            title: Some("Example Game".to_string()),
            entry_count: 1,
            entries: vec![rom_converto_lib::sony::ps4::cnt::CntEntry {
                id: 0x1000,
                name: Some("param.sfo".to_string()),
                offset: 0,
                size: 512,
                encrypted: false,
                key_index: 0,
            }],
            ..Default::default()
        };
        let out = render_ps4_pkg(&info);
        assert!(has_field(&out, "Format", "PS4 PKG"));
        assert!(has_field(&out, "Content type", "PS4 game data (0x1A)"));
        assert!(has_field(&out, "Title", "Example Game"));
        assert!(has_field(
            &out,
            "Content ID",
            "UP9000-CUSA00001_00-EXAMPLE0000000000"
        ));
        assert!(out.contains("param.sfo") && out.contains("512 bytes"));
    }

    #[test]
    fn render_ps4_leaves_the_header_rows_out_without_a_package() {
        for (source, format) in [
            (Ps4Source::Folder, "PS4 title folder"),
            (Ps4Source::Zar, "PS4 ZArchive"),
        ] {
            let info = rom_converto_lib::info::Ps4PkgInfo {
                source,
                title: Some("Example Game".to_string()),
                ..Default::default()
            };
            let out = render_ps4_pkg(&info);
            assert!(has_field(&out, "Format", format), "{out}");
            assert!(has_field(&out, "Title", "Example Game"), "{out}");
            for row in ["DRM type", "PFS image", "Finalized"] {
                assert!(!out.contains(row), "{out}");
            }
        }
    }

    #[test]
    fn render_ps5_pkg_shows_content_type_and_entries() {
        let info = rom_converto_lib::info::Ps5PkgInfo {
            content_id: "PPSA00001_00-EXAMPLE0000000000".to_string(),
            content_type: 0x20,
            content_type_label: Some("PS5 game data".to_string()),
            title: Some("Example Game".to_string()),
            entries: vec![rom_converto_lib::sony::ps4::cnt::CntEntry {
                id: 0x1200,
                name: Some("icon0.png".to_string()),
                offset: 0,
                size: 1024,
                encrypted: true,
                key_index: 0,
            }],
            ..Default::default()
        };
        let out = render_ps5_pkg(&info);
        assert!(has_field(&out, "Format", "PS5 PKG"));
        assert!(has_field(&out, "Content type", "PS5 game data (0x20)"));
        assert!(has_field(&out, "Title", "Example Game"));
        assert!(has_field(
            &out,
            "Content ID",
            "PPSA00001_00-EXAMPLE0000000000"
        ));
        assert!(
            out.contains("icon0.png") && out.contains("1024 bytes") && out.contains("[encrypted]")
        );
    }

    #[test]
    fn render_ps5_leaves_the_header_rows_out_without_a_package() {
        for (source, format) in [
            (Ps5Source::Folder, "PS5 game folder"),
            (Ps5Source::Zar, "PS5 ZArchive"),
        ] {
            let info = rom_converto_lib::info::Ps5PkgInfo {
                source,
                title: Some("Example Game".to_string()),
                file_size: 4096,
                ..Default::default()
            };
            let out = render_ps5_pkg(&info);
            assert!(has_field(&out, "Format", format), "{out}");
            assert!(has_field(&out, "Title", "Example Game"), "{out}");
            assert!(has_field(&out, "Size", "4096 bytes"), "{out}");
            for row in ["Image", "DRM type", "PFS image", "Content ID"] {
                assert!(!out.contains(row), "{out}");
            }
        }
    }
}
