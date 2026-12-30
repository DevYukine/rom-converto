import { ageRatingDisplayName, contentTypeDisplayName, enumDisplayName, languageDisplayName } from "../display";
import type {
	DiscContainerDetails,
	DiscContent,
	IsoVolumeInfo,
	LdClvTime,
	NupPackageInfo,
	NxControl,
	Ps3Info,
} from "~/types";
import { retroRom } from "./retro";
import type { InnerFile, InspectField } from "./types";

export function add(list: InspectField[], label: string, value: string | number | null | undefined) {
	if (value === null || value === undefined || value === "") return;
	list.push({ label, value: String(value) });
}

export function hex(n: number, width: number): string {
	return n.toString(16).padStart(width, "0").toUpperCase();
}

export function formatBytes(n: number): string {
	if (n < 1024) return `${n} B`;
	const units = ["KiB", "MiB", "GiB", "TiB"];
	let value = n / 1024;
	let unit = 0;
	while (value >= 1024 && unit < units.length - 1) {
		value /= 1024;
		unit += 1;
	}
	return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[unit]}`;
}

export function formatMaker(code: string, name: string | null): string {
	return name ? `${code} (${name})` : code;
}

// Header fields of a GameCube or Wii disc container (RVZ, WIA, GCZ, WBFS, NKit).
export function discContainerFields(container: InspectField[], details: DiscContainerDetails | null | undefined) {
	if (!details) return;
	add(container, "Compression", details.compression);
	add(container, "Compression level", details.compression_level);
	if (details.chunk_size != null) add(container, "Chunk size", formatBytes(details.chunk_size));
	if (details.block_size != null) add(container, "Block size", formatBytes(details.block_size));
	add(container, "Parts", details.part_count);
	const nkit = details.nkit;
	if (nkit) {
		add(container, "NKit source CRC", `0x${hex(nkit.source_crc, 8)}`);
		add(container, "NKit image size", formatBytes(nkit.image_size));
		add(container, "NKit junk ID", nkit.forced_junk_id);
		if (nkit.update_partition_crc != null) add(container, "NKit update partition CRC", `0x${hex(nkit.update_partition_crc, 8)}`);
	}
}

// PS4/PS5 CNT container helpers, shared by lib/inspect/ps4-pkg.ts and ps5-pkg.ts.
export function contentFlagsLabel(flags: number, labels: string[]): string {
	return `0x${hex(flags, 8)}${labels.length ? ` (${labels.join(", ")})` : ""}`;
}

// version_date is BCD yyyymmdd, so its hex digits already read as the date.
export function versionDateLabel(v: number): string | null {
	if (v === 0) return null;
	const s = hex(v, 8);
	return `${s.slice(0, 4)}-${s.slice(4, 6)}-${s.slice(6, 8)}`;
}

// "1.2.0 (v65536)" when the package carries a display version, else "v65536".
export function versionLabel(version: number, display: string | null): string {
	return display ? `${display} (v${version})` : `v${version}`;
}

// Language tags differ per format ("AmericanEnglish", "english", "american_english");
// normalize before comparing. Falls back to the first entry.
export function englishFirst<T>(items: T[] | undefined, lang: (item: T) => string): T | undefined {
	if (!items?.length) return undefined;
	for (const pref of ["americanenglish", "english", "britishenglish"]) {
		const hit = items.find((item) => lang(item).replace(/[_\s]/g, "").toLowerCase() === pref);
		if (hit) return hit;
	}
	return items[0];
}

// NACP rows the Switch modules share, from attributes to save sizes.
export function nxControlRows(rom: InspectField[], ctrl: NxControl) {
	add(rom, "Attributes", ctrl.attributes.join(", "));
	add(rom, "Startup account", ctrl.startup_user_account_name);
	add(rom, "Screenshot", ctrl.screenshot === 0 ? "Allowed" : "Blocked");
	add(rom, "Video capture", ctrl.video_capture_name);
	add(rom, "Screen orientation", ctrl.screen_orientation_name);
	add(rom, "Parental control", ctrl.parental_control_flags.join(", "));
	add(rom, "Add-on policy", ctrl.addon_install_policy_name);
	add(
		rom,
		"Save data",
		[
			ctrl.user_account_save && `${formatBytes(ctrl.user_account_save)} user`,
			ctrl.device_save && `${formatBytes(ctrl.device_save)} device`,
			ctrl.bcat_save && `${formatBytes(ctrl.bcat_save)} bcat`,
		]
			.filter(Boolean)
			.join(" · "),
	);
}

// The NACP of a NUP package or NX application: its languages, ratings and
// per-language titles, then the rows NSP and XCI show.
export function nxArchiveControlRows(rom: InspectField[], ctrl: NxControl) {
	add(rom, "Languages", ctrl.supported_languages.map((l) => languageDisplayName(l)).join(", "));
	add(rom, "Age ratings", ctrl.age_ratings.map((r) => `${ageRatingDisplayName(r.organization)} ${r.age}+`).join(", "));
	add(rom, "Titles", ctrl.titles.map((t) => `${languageDisplayName(t.language)}: ${t.name}`).join("; "));
	nxControlRows(rom, ctrl);
}

// A NUP or RAW dump package by kind and ID.
export function nupPackageName(p: NupPackageInfo): string {
	return `${enumDisplayName(p.kind)} ${p.program_id ?? p.addon_id ?? ""}`.trim();
}

// The NACP of a package or application besides the main one, each row
// labelled with the package it belongs to.
export function nxOtherControlRows(rom: InspectField[], owner: string, ctrl: NxControl) {
	const rows: InspectField[] = [];
	nxArchiveControlRows(rows, ctrl);
	for (const r of rows) rom.push({ label: `${owner}: ${r.label}`, value: r.value });
}

export function crcField(
	rom: InspectField[],
	label: string,
	stored: number,
	computed: number,
	valid: boolean,
	width: number,
) {
	add(rom, label, `0x${hex(stored, width)} (${valid ? "valid" : `invalid, computed 0x${hex(computed, width)}`})`);
}

export function ldClvTime(t: LdClvTime): string {
	return `${t.hours}:${String(t.minutes).padStart(2, "0")}`;
}

export function ldDiscTypeLabel(discType: "cav" | "clv" | "unknown"): string {
	return discType === "unknown" ? "unknown" : discType.toUpperCase();
}

export function ps3Rom(info: Ps3Info): InspectField[] {
	const rom: InspectField[] = [];
	add(rom, "Title", info.title);
	add(rom, "Title ID", info.title_id);
	add(rom, "Content type", info.content_kind ? contentTypeDisplayName(info.content_kind) : "Game");
	add(rom, "Version", info.version);
	add(rom, "Region", info.region);
	add(rom, "Size", formatBytes(info.size_bytes));
	add(rom, "App version", info.app_ver);
	add(rom, "Resolution", info.resolution);
	add(rom, "Sound format", info.sound_format);
	add(rom, "Firmware", info.firmware);
	add(rom, "Parental level", info.parental_level);
	// A disc folder and a .zar of one have no sectors.
	const isDisc = info.source === "disc";
	if (isDisc) add(rom, "Regions", info.region_count);
	if (isDisc) add(rom, "Total sectors", info.total_sectors);
	if (info.encrypted !== null) add(rom, "Encryption", info.encrypted ? "encrypted" : "decrypted");
	if (isDisc) add(rom, "Encrypted sectors", info.encrypted_sectors);
	return rom;
}

export function ps3RootFiles(info: Ps3Info): InnerFile[] {
	return info.root_files.map((e) => ({ name: e.name, detail: e.is_dir ? "dir" : formatBytes(e.size) }));
}

// The title ID of the disc a CHD or CSO carries; a Sega header calls it the
// product number or serial.
export function discContentId(content: DiscContent): string | null | undefined {
	if (content.kind === "volume") return null;
	if (content.kind !== "retro") return content.title_id;
	if (content.system === "sega_cd") return content.serial;
	if (content.system === "sega_saturn" || content.system === "dreamcast") return content.product_number;
	return null;
}

// The title ID and version badges of a CHD or CSO's disc; a Sega version
// already reads "V1.000".
export function discContentMeta(content: DiscContent): (string | null | undefined)[] {
	if (content.kind === "volume") return [content.system_id];
	if (content.kind !== "retro") return [content.title_id, content.version && `v${content.version}`];
	const version = content.system === "sega_saturn" || content.system === "dreamcast" ? content.version : null;
	return [discContentId(content), version];
}

// The ISO9660 volume fields of a disc no console reader claims.
export function volumeRom(volume: IsoVolumeInfo): InspectField[] {
	const rom: InspectField[] = [];
	add(rom, "Volume ID", volume.volume_id);
	add(rom, "System ID", volume.system_id);
	add(rom, "Publisher", volume.publisher);
	add(rom, "Application ID", volume.application_id);
	add(rom, "Created", volume.creation_date);
	add(rom, "Volume size", `${volume.volume_sectors} sectors`);
	return rom;
}

export function discContentRom(content: DiscContent): InspectField[] {
	if (content.kind === "ps3") return ps3Rom(content);
	if (content.kind === "retro") return retroRom(content);
	if (content.kind === "volume") return volumeRom(content);
	const rom: InspectField[] = [];
	if (content.kind === "psx") {
		add(rom, "Title", content.volume_id);
		add(rom, "Title ID", content.title_id);
		add(rom, "Content type", "Game");
		add(rom, "Version", content.version);
		add(rom, "Region", content.region);
		add(rom, "Size", formatBytes(content.size_bytes));
		add(rom, "Media", content.media);
		add(rom, "Boot executable", content.boot_executable);
		add(rom, "Total sectors", content.total_sectors);
	} else {
		add(rom, "Title", content.title);
		add(rom, "Title ID", content.title_id);
		add(rom, "Content type", content.content_kind ? contentTypeDisplayName(content.content_kind) : "Game");
		add(rom, "Version", content.version);
		add(rom, "Size", formatBytes(content.size_bytes));
		add(rom, "Firmware", content.firmware);
		add(rom, "Total sectors", content.total_sectors);
	}
	return rom;
}
