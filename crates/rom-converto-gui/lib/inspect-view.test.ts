import { describe, expect, it } from "vitest";
import { buildInspectView, moduleFor, pkgPlatformBadge, quickActionDef, wupEncryption } from "./inspect-view";
import { chd } from "./inspect/chd";
import { ps5Pkg } from "./inspect/ps5-pkg";
import type { InfoOf } from "./inspect/types";
import type { Ps5Source } from "../types/generated/info";
import type { InfoOutput, InfoResult, NxFullInfo, XciHeaderSummary } from "~/types";

function view(info: Partial<InfoResult> & { kind: InfoResult["kind"] }) {
	return buildInspectView(info as InfoResult);
}

function row(fields: { label: string; value: string }[], label: string) {
	return fields.find((f) => f.label === label)?.value;
}

describe("buildInspectView ctr", () => {
	it("lists NCSD partitions ahead of CIA contents", () => {
		const v = view({
			kind: "ctr",
			format: "ncsd",
			physical_bytes: 1024,
			title_id: "0004000000000000",
			program_id: "",
			product_code: "CTR-P-TEST",
			maker_code: "01",
			maker_name: null,
			cartridge_size: null,
			ncch_encrypted: false,
			smdh: null,
			icon: null,
			small_icon: null,
			compressed: false,
			ncsd_partitions: [{ index: 0, name: "Game", offset: 0x4000, size: 2048 }],
			cia_contents: [{ index: 0, content_id: "0000000a", size: 512, encrypted: true }],
			bundle_kind: null,
			bundled_titles: [],
			bundled_titles_truncated: false,
		});
		expect(v.innerTitle).toBe("Partitions");
		expect(v.innerFiles).toEqual([{ name: "Game", detail: "2.0 KiB · 0x4000" }]);
	});

	it("renders the System content kind for a system title id", () => {
		const v = view({
			kind: "ctr",
			format: "cia",
			physical_bytes: 1024,
			title_id: "0004001000030000",
			program_id: "",
			product_code: "",
			maker_code: "01",
			maker_name: null,
			cartridge_size: null,
			ncch_encrypted: false,
			content_kind: "system",
			smdh: null,
			icon: null,
			small_icon: null,
			compressed: false,
			ncsd_partitions: [],
			cia_contents: [],
			bundle_kind: null,
			bundled_titles: [],
			bundled_titles_truncated: false,
		});
		expect(row(v.rom, "Content type")).toBe("System");
	});

	it("falls back to CIA contents and flags encrypted entries", () => {
		const v = view({
			kind: "ctr",
			format: "cia",
			physical_bytes: 1024,
			title_id: "0004000000000000",
			program_id: "",
			product_code: "",
			maker_code: "01",
			maker_name: null,
			cartridge_size: null,
			ncch_encrypted: true,
			smdh: null,
			icon: null,
			small_icon: null,
			compressed: false,
			ncsd_partitions: [],
			cia_contents: [{ index: 1, content_id: "0000000a", size: 512, encrypted: true }],
			bundle_kind: null,
			bundled_titles: [],
			bundled_titles_truncated: false,
		});
		expect(v.innerTitle).toBe("Contents");
		expect(v.innerFiles).toEqual([{ name: "Content 1", detail: "0000000a · 512 B · encrypted" }]);
	});

	it("renders bundle rows and the BCCI format for a bundled title", () => {
		const info = {
			kind: "ctr",
			format: "ncsd",
			physical_bytes: 513_000,
			title_id: "0004000000123400",
			program_id: "0004000000123400",
			product_code: "CTR-P-TEST",
			maker_code: "01",
			maker_name: null,
			cartridge_size: null,
			ncch_encrypted: false,
			seed_crypto: false,
			seed_found: null,
			seed_keyy: null,
			content_kind: "game",
			title_version: null,
			smdh: null,
			icon: null,
			small_icon: null,
			compressed: false,
			z3ds: null,
			missing_key: null,
			content_unread: false,
			srl_banner: null,
			ncsd_partitions: [{ index: 0, name: "Game", offset: 0x4000, size: 511_000 }],
			cia_contents: [],
			bundle_kind: "cci",
			bundled_titles: [
				{
					name: "Sample 3DS Title.cci",
					size: 700_000,
					main: true,
					format: "ncsd",
					compressed: false,
					encrypted: false,
					title_id: "0004000000123400",
					content_kind: "game",
					title: null,
					z3ds: null,
					title_version: null,
					product_code: "",
					region_names: [],
					cia_contents: [],
				},
				{
					name: "Update.cia",
					size: 12_000,
					main: false,
					format: "cia",
					compressed: true,
					encrypted: false,
					title_id: "0004000E00123400",
					content_kind: "update",
					title: "Sample Update",
					z3ds: null,
					title_version: null,
					product_code: "",
					region_names: [],
					cia_contents: [],
				},
			],
			bundled_titles_truncated: false,
		} as InfoResult;
		const v = view(info);
		expect(row(v.container, "Container")).toBe("Bundle (BCCI)");
		expect(row(v.container, "Members")).toBe("2");
		expect(v.innerTitle).toBe("Bundled Titles");
		expect(v.innerFiles).toEqual([
			{ name: "Sample 3DS Title.cci", detail: "NCSD · 684 KiB · main · 0004000000123400 · Game" },
			{ name: "Update.cia", detail: "CIA · 12 KiB · zstd · 0004000E00123400 · Update · Sample Update" },
		]);
		expect(moduleFor(info).format(info)).toBe("BCCI");
		expect(moduleFor(info).stats?.(info)).toContainEqual({ label: "Members", value: "2" });
	});

	it("marks a capped member listing in both member labels", () => {
		const info = {
			kind: "ctr",
			format: "cia",
			physical_bytes: 1,
			title_id: "0004000000123400",
			program_id: "0004000000123400",
			product_code: "",
			maker_code: "",
			maker_name: null,
			cartridge_size: null,
			ncch_encrypted: false,
			seed_crypto: false,
			seed_found: null,
			seed_keyy: null,
			content_kind: null,
			title_version: null,
			smdh: null,
			icon: null,
			small_icon: null,
			compressed: false,
			z3ds: null,
			missing_key: null,
			content_unread: false,
			srl_banner: null,
			ncsd_partitions: [],
			cia_contents: [],
			bundle_kind: "cia",
			bundled_titles: [],
			bundled_titles_truncated: true,
		} as InfoResult;
		const v = view(info);
		expect(row(v.container, "Members")).toBe("0+");
		expect(moduleFor(info).stats?.(info)).toContainEqual({ label: "Members", value: "0+" });
	});
});

describe("buildInspectView dol", () => {
	it("lists the FST root and summarizes the remainder", () => {
		const v = view({
			kind: "dol",
			physical_bytes: 4096,
			container: "ISO",
			game_id: "GALE01",
			maker_code: "01",
			maker_name: null,
			disc_number: 0,
			disc_version: 0,
			audio_streaming: false,
			game_name: "Test",
			region: "NTSC-U",
			apploader_date: null,
			banner: null,
			banner_image: null,
			fst_root: [
				{ name: "opening.bnr", size: 1024, is_dir: false },
				{ name: "audio", size: 0, is_dir: true },
			],
			fst_file_count: 8,
			fst_dir_count: 3,
		});
		expect(v.innerTitle).toBe("Disc files");
		expect(v.innerFiles).toEqual([
			{ name: "opening.bnr", detail: "1.0 KiB" },
			{ name: "audio", detail: "dir" },
			{ name: "8 files, 3 dirs", detail: "" },
		]);
	});
});

describe("buildInspectView nx", () => {
	it("uses the hex twin for the title id", () => {
		const v = view({
			kind: "nx",
			container_kind: "nsp",
			is_compressed: false,
			distribution: "digital",
			structure: "scene",
			physical_bytes: 2048,
			files: [{ partition: null, name: "test.nca", abs_offset: 0, size: 1024 }],
			nca_names: ["test.nca"],
			cnmt_nca_names: [],
			tickets: [],
			xci_partitions: null,
			ncz_files: [],
			full: {
				application_title_id: 0,
				application_title_id_hex: "01ABCDEF01234801",
				title_version: 0,
				title_kind: "application",
				storage_id: 2,
				attributes: 0,
				required_system_version: 0,
				required_application_version: null,
				base_application_id: null,
				base_application_id_hex: null,
				content_count: 2,
				total_content_size: 2048,
				contents: [{ content_id: "0123456789abcdef0123", content_type: "Program", size: 1024 }],
				related_titles: [],
				control: null,
			},
		});
		expect(row(v.rom, "Title ID")).toBe("01ABCDEF01234801");
		expect(v.innerFiles).toEqual([{ name: "test.nca", detail: "1.0 KiB" }]);
	});

	it("names bundled titles from their control", () => {
		const control = { titles: [{ language: "AmericanEnglish", name: "Game Plus", publisher: "Pub" }] };
		const v = view({
			kind: "nx",
			container_kind: "nsp",
			is_compressed: false,
			distribution: "digital",
			structure: "scene",
			physical_bytes: 2048,
			files: [],
			nca_names: [],
			cnmt_nca_names: [],
			tickets: [],
			xci_partitions: null,
			ncz_files: [],
			full: {
				application_title_id_hex: "0100AAAA00BBB000",
				title_version: 0,
				title_kind: "application",
				required_system_version: 0,
				content_count: 2,
				total_content_size: 2048,
				contents: [],
				related_titles: [
					{ title_id: 0, title_id_hex: "0100AAAA00BBB800", kind: "patch", version: 65536, control },
					{ title_id: 0, title_id_hex: "0100AAAA00BBC001", kind: "add_on_content", version: 0, control: null },
				],
				control: null,
			} as unknown as NxFullInfo,
		});
		expect(row(v.rom, "Bundled")).toBe("Game Plus 0100AAAA00BBB800 (Update v65536), 0100AAAA00BBC001 (DLC v0)");
	});

	it("shows the gamecard header and its CardInfo", () => {
		const header = {
			card_size: "4 GB",
			header_version: 1,
			flags: 1,
			flag_names: ["AutoBoot"],
			kek_index: 0,
			title_key_dec_index: 2,
			package_id: "66A9C5A9C0F45087",
			rom_area_start: 0x10000,
			valid_data_end: 0x2000000,
			lim_area: 0x10000,
			sel_sec: 1,
			card_info: null,
			card_info_note: "CardInfo needs xci_header_key in prod.keys",
		} as unknown as XciHeaderSummary;
		const xci = (xci_header: XciHeaderSummary) =>
			view({
				kind: "nx",
				container_kind: "xci",
				is_compressed: false,
				distribution: "cartridge",
				structure: "scene",
				physical_bytes: 2048,
				files: [],
				nca_names: [],
				cnmt_nca_names: [],
				tickets: [],
				xci_partitions: null,
				ncz_files: [],
				xci_header,
				full: null,
			});
		const keyless = xci(header);
		expect(row(keyless.container, "Card size")).toBe("4 GB");
		expect(row(keyless.container, "Package ID")).toBe("66A9C5A9C0F45087");
		expect(row(keyless.container, "Header version")).toBe("1");
		expect(row(keyless.container, "KEK index")).toBe("0");
		expect(row(keyless.container, "Title key index")).toBe("2");
		expect(row(keyless.container, "ROM area start")).toBe("0x10000");
		expect(row(keyless.container, "Valid data end")).toBe("0x2000000");
		expect(row(keyless.container, "Limited area")).toBe("0x10000");
		expect(row(keyless.container, "SelSec")).toBe("1");
		expect(row(keyless.container, "CardInfo")).toBe("CardInfo needs xci_header_key in prod.keys");
		const card_info = {
			fw_version: 2,
			bus_speed: "50 MHz",
			fw_mode: 0x1a,
			cup_version: 0x0c100000,
			cup_id: "0100000000000816",
			compatibility: "Global",
		};
		const keyed = xci({ ...header, card_info, card_info_note: null });
		expect(row(keyed.container, "Bundled update")).toBe("3.1.0");
		expect(row(keyed.container, "Bundled update ID")).toBe("0100000000000816");
		expect(row(keyed.container, "Firmware mode")).toBe("0x0000001A");
		expect(row(keyed.container, "Compatibility")).toBe("Global");
		expect(row(keyed.container, "CardInfo")).toBeUndefined();
	});

	it("hints at prod.keys when no full metadata was decrypted", () => {
		const v = view({
			kind: "nx",
			container_kind: "xci",
			is_compressed: false,
			distribution: "cartridge",
			structure: "unknown",
			physical_bytes: 2048,
			files: [],
			nca_names: [],
			cnmt_nca_names: [],
			tickets: [],
			xci_partitions: null,
			ncz_files: [],
			full: null,
		});
		expect(row(v.rom, "Keys")).toBe("Provide prod.keys to read title, icon, and content metadata");
	});

	it("flags titlekey encryption when tickets are present", () => {
		const v = view({
			kind: "nx",
			container_kind: "nsp",
			is_compressed: false,
			distribution: "digital",
			structure: "scene",
			physical_bytes: 2048,
			files: [],
			nca_names: [],
			cnmt_nca_names: [],
			tickets: [{ file_name: "01020304.tik", rights_id: "deadbeef", master_key_revision: 0 }],
			xci_partitions: null,
			ncz_files: [],
			full: null,
		});
		expect(row(v.rom, "Encryption")).toBe("encrypted (titlekey)");
	});

	it("reports plaintext NCAs as decrypted", () => {
		const v = view({
			kind: "nx",
			container_kind: "nsp",
			is_compressed: false,
			is_decrypted: true,
			distribution: "digital",
			structure: "scene",
			physical_bytes: 2048,
			files: [],
			nca_names: ["test.nca"],
			cnmt_nca_names: [],
			tickets: [{ file_name: "01020304.tik", rights_id: "deadbeef", master_key_revision: 0 }],
			xci_partitions: null,
			ncz_files: [],
			full: null,
		});
		expect(row(v.rom, "Encryption")).toBe("decrypted (plaintext NCAs)");
	});

	it("reports ncz containers as decrypted", () => {
		for (const container_kind of ["nsz", "xcz"] as const) {
			const v = view({
				kind: "nx",
				container_kind,
				is_compressed: true,
				distribution: "digital",
				structure: "scene",
				physical_bytes: 2048,
				files: [],
				nca_names: [],
				cnmt_nca_names: [],
				tickets: [{ file_name: "01020304.tik", rights_id: "deadbeef", master_key_revision: 0 }],
				xci_partitions: null,
				ncz_files: [],
				full: null,
			});
			expect(row(v.rom, "Encryption")).toBe("decrypted (ncz sections)");
		}
	});

	it("shows the NCZ mode, block size and expanded size", () => {
		const v = view({
			kind: "nx",
			container_kind: "nsz",
			is_compressed: true,
			distribution: "digital",
			structure: "scene",
			physical_bytes: 2048,
			files: [{ partition: null, name: "a.ncz", abs_offset: 0, size: 1024 }],
			nca_names: ["a.ncz"],
			cnmt_nca_names: [],
			tickets: [],
			xci_partitions: null,
			ncz_files: [{ name: "a.ncz", mode: "block", block_size: 1048576, stored_size: 1024, original_size: 4096 }],
			compression_ratio: 25,
			full: null,
		});
		expect(row(v.container, "Ratio")).toBe("25.0%");
		expect(v.innerFiles[0]!.detail).toContain("block, ");
		expect(v.innerFiles[0]!.detail).toContain(" expanded");
	});
});

describe("buildInspectView wup", () => {
	it("derives Encryption from source_kind", () => {
		expect(wupEncryption("disc (Test Game)")).toBe("encrypted");
		expect(wupEncryption("nus")).toBe("encrypted");
		expect(wupEncryption("loadiine")).toBe("decrypted");
		expect(wupEncryption("wua (Test Game)")).toBe("decrypted");
		expect(wupEncryption("something else")).toBeNull();
	});

	it("shows the Encryption row before Version", () => {
		const v = view({
			kind: "wup",
			title_id_hex: "0005000010101010",
			title_type: "Game",
			title_version: 0,
			source_kind: "disc (Test Game)",
			meta: null,
			disc_partitions: [],
			bundled_titles: [],
			access_rights: 0,
			group_id: 0,
			total_content_size: 0,
			content_count: 0,
			warnings: [],
		});
		expect(row(v.rom, "Encryption")).toBe("encrypted");
	});

	it("shows the TMD fields only with a TMD, and each warning", () => {
		const base = {
			kind: "wup" as const,
			title_id_hex: "0005000010101010",
			title_type: "Game",
			title_version: 0,
			meta: null,
			disc_partitions: [],
			bundled_titles: [],
			access_rights: 0,
			group_id: 0x1234,
			total_content_size: 0,
			warnings: [],
		};
		const loadiine = view({ ...base, source_kind: "loadiine", content_count: 0 });
		expect(row(loadiine.rom, "Group ID")).toBeUndefined();
		expect(row(loadiine.rom, "Access rights")).toBeUndefined();

		const nus = view({
			...base,
			source_kind: "nus",
			content_count: 2,
			warnings: ["meta/meta.xml: parse fst: bad magic"],
		});
		expect(row(nus.rom, "Group ID")).toBe("0x1234");
		expect(row(nus.rom, "Access rights")).toBe("0x00000000");
		expect(row(nus.rom, "Warning")).toBe("meta/meta.xml: parse fst: bad magic");
	});

	it("shows the WUX container details", () => {
		const v = view({
			kind: "wup",
			title_id_hex: "0005000010101010",
			title_type: "Game",
			title_version: 0,
			source_kind: "disc (GM0005000010101010)",
			meta: null,
			disc_partitions: [],
			bundled_titles: [],
			access_rights: 0,
			group_id: 0,
			total_content_size: 0,
			content_count: 2,
			warnings: [],
			wux: { sector_size: 0x8000, logical_size: 327_680, stored_size: 131_104 },
		});
		expect(row(v.container, "Container")).toBe("WUX");
		expect(row(v.container, "Sector size")).toBe("32 KiB");
		expect(row(v.container, "Logical size")).toBe("320 KiB");
		expect(row(v.container, "Stored size")).toBe("128 KiB");
	});

	it("names bundled titles that carry a meta.xml", () => {
		const v = view({
			kind: "wup",
			title_id_hex: "0005000010101010",
			title_type: "Game",
			title_version: 0,
			source_kind: "wua (2 titles, showing 0005000010101010_v0)",
			meta: null,
			disc_partitions: [],
			bundled_titles: [
				{ title_id: 0, title_id_hex: "0005000010101010", title_type: "Game", title_version: 0, name: "Test Game" },
				{ title_id: 0, title_id_hex: "0005000E10101010", title_type: "Update", title_version: 48, name: null },
			],
			access_rights: 0,
			group_id: 0,
			total_content_size: 0,
			content_count: 0,
			warnings: [],
		});
		expect(v.innerFiles).toEqual([
			{ name: "Game · Test Game", detail: "0005000010101010 · v0" },
			{ name: "Update", detail: "0005000E10101010 · v48" },
		]);
	});
});

describe("buildInspectView ps3", () => {
	it("shows the Encryption row reflecting the probe verdict", () => {
		const v = view({
			kind: "ps3",
			source: "disc",
			title_id: "BLES00000",
			encrypted: true,
			encrypted_sectors: 10,
			region_count: 1,
			total_sectors: 100,
			root_files: [],
		});
		expect(row(v.rom, "Encryption")).toBe("encrypted");
	});

	it("omits the Encryption row when the probe couldn't decide", () => {
		const v = view({
			kind: "ps3",
			source: "disc",
			title_id: "BLES00000",
			encrypted: null,
			encrypted_sectors: 10,
			region_count: 1,
			total_sectors: 100,
			root_files: [],
		});
		expect(row(v.rom, "Encryption")).toBeUndefined();
	});
});

describe("buildInspectView ps3 folder", () => {
	it("leaves the sector rows out for a disc folder or a .zar of one", () => {
		for (const source of ["disc", "folder", "zar"] as const) {
			const v = view({ kind: "ps3", source, title_id: "BLES00000", encrypted: null, region_count: 0, total_sectors: 0, encrypted_sectors: 0, root_files: [] });
			for (const label of ["Regions", "Total sectors", "Encrypted sectors"]) {
				expect(row(v.rom, label) === undefined, `${source} ${label}`).toBe(source !== "disc");
			}
			expect(row(v.rom, "Title ID")).toBe("BLES00000");
		}
	});
});

describe("buildInspectView ntr", () => {
	it("shows the secure area state and CRC validity", () => {
		const v = view({
			kind: "ntr",
			physical_bytes: 0x200000,
			game_title: "TEST GAME",
			game_code: "ATSE",
			maker_code: "01",
			unit_code: 0,
			unit_code_name: "NDS",
			region: 0,
			rom_version: 0,
			device_capacity: 7,
			capacity_bytes: 0x200000,
			ntr_rom_size: 0x200000,
			arm9: { rom_offset: 0x4000, entry_address: 0x2000000, load_address: 0x2000000, size: 0x40000 },
			arm7: { rom_offset: 0x8000, entry_address: 0x2380000, load_address: 0x2380000, size: 0x30000 },
			fnt_offset: 0,
			fnt_size: 0,
			fat_offset: 0,
			fat_size: 0,
			header_crc16: 0xabcd,
			header_crc16_computed: 0xabcd,
			header_crc16_valid: true,
			secure_area: "decrypted",
			banner: null,
		});
		expect(row(v.rom, "Encryption")).toBe("decrypted");
		expect(row(v.rom, "Header CRC16")).toBe("0xABCD (valid)");
		expect(v.innerTitle).toBe("ARM binaries");
		expect(v.innerFiles).toEqual([
			{ name: "ARM9", detail: "256 KiB · entry 0x02000000" },
			{ name: "ARM7", detail: "192 KiB · entry 0x02380000" },
		]);
	});

	it("flags an invalid CRC with the computed value", () => {
		const v = view({
			kind: "ntr",
			physical_bytes: 0x200000,
			game_title: "TEST GAME",
			game_code: "ATSE",
			maker_code: "01",
			unit_code: 0,
			unit_code_name: "NDS",
			region: 0,
			rom_version: 0,
			device_capacity: 7,
			capacity_bytes: 0x200000,
			ntr_rom_size: 0x200000,
			arm9: { rom_offset: 0, entry_address: 0, load_address: 0, size: 0 },
			arm7: { rom_offset: 0, entry_address: 0, load_address: 0, size: 0 },
			fnt_offset: 0,
			fnt_size: 0,
			fat_offset: 0,
			fat_size: 0,
			header_crc16: 0x0001,
			header_crc16_computed: 0x0002,
			header_crc16_valid: false,
			secure_area: "not_present",
			banner: null,
		});
		expect(row(v.rom, "Encryption")).toBe("not present");
		expect(row(v.rom, "Header CRC16")).toBe("0x0001 (invalid, computed 0x0002)");
	});
});

describe("buildInspectView archive member", () => {
	it("names the member read and how many matched", () => {
		const v = buildInspectView({
			kind: "retro",
			file_size: 0x8000,
			details: { system: "nes_headerless" },
			archive_member: { name: "roms/a.nes", candidates: 2 },
		});
		expect(row(v.container, "Archive member")).toBe("roms/a.nes");
		expect(row(v.container, "Matching members")).toBe("2");
	});

	it("adds no archive rows for a plain file", () => {
		const v = view({ kind: "retro", file_size: 0x8000, details: { system: "nes_headerless" } });
		expect(row(v.container, "Archive member")).toBeUndefined();
	});
});

// The quick actions the inspect page offers for an input.
function quickActions(info: Partial<InfoOutput> & { kind: InfoResult["kind"] }, path: string, dir = false) {
	return (["compress", "verify"] as const).filter((op) => quickActionDef(op, info as InfoOutput, path, dir));
}

describe("buildInspectView ps4_pkg", () => {
	it("leaves the package rows out for a title folder or a .zar of one", () => {
		for (const source of ["folder", "zar"] as const) {
			const v = view({ kind: "ps4_pkg", source, title_id: "CUSA00001", file_size: 4096, package_size: 4096, entry_count: 0, entries: [] });
			for (const label of ["Entries", "DRM type", "Finalized", "PFS image"]) {
				expect(row(v.rom, label)).toBeUndefined();
			}
			expect(row(v.rom, "Title ID")).toBe("CUSA00001");
		}
	});
});

describe("buildInspectView ps5_pkg", () => {
	const ps5 = (source: Ps5Source) =>
		({
			kind: "ps5_pkg",
			source,
			title_id: "PPSA00001",
			image: "cnt",
			signed: null,
			finalized: false,
			drm_type: 0,
			content_flags: 0,
			content_flag_labels: [],
			version_date: 0,
			file_size: 4096,
			package_size: 8192,
			entry_count: 0,
			entries: [],
			pfs_image_offset: 0,
			pfs_image_size: 0,
		}) as unknown as InfoOf<"ps5_pkg">;

	it("labels the format by source", () => {
		for (const [source, format] of [["package", "PKG"], ["folder", "FOLDER"], ["zar", "ZAR"]] as const) {
			expect(ps5Pkg.format(ps5(source))).toBe(format);
		}
	});

	it("leaves the package rows out for a game folder or a .zar of one", () => {
		const labels = ["Image", "Package size", "Entries", "DRM type", "Finalized", "PFS image"];
		for (const source of ["folder", "zar"] as const) {
			const v = view(ps5(source));
			for (const label of labels) {
				expect(row(v.rom, label), `${source} ${label}`).toBeUndefined();
			}
			expect(row(v.rom, "Title ID")).toBe("PPSA00001");
		}
		const pkg = view(ps5("package"));
		for (const label of labels) {
			expect(row(pkg.rom, label), label).toBeDefined();
		}
	});
});

describe("quickActionDef", () => {
	it("offers nothing for a 3DS CDN folder", () => {
		expect(quickActions({ kind: "ctr", bundle_kind: null }, "/roms/0004000000030800", true)).toEqual([]);
	});

	it("offers nothing for a Switch RAW dump folder", () => {
		expect(quickActions({ kind: "nx_raw" }, "/roms/Game raw", true)).toEqual([]);
	});

	it("offers verify for a PS4 .zar only", () => {
		expect(quickActions({ kind: "ps4_pkg" }, "/roms/Game.zar")).toEqual(["verify"]);
		expect(quickActions({ kind: "ps4_pkg" }, "/roms/Game.pkg")).toEqual([]);
		expect(quickActions({ kind: "ps4_pkg" }, "/roms/Game", true)).toEqual([]);
	});

	it("offers compress for a PS3 disc folder and verify for its .zar", () => {
		expect(quickActions({ kind: "ps3" }, "/roms/Game", true)).toEqual(["compress"]);
		expect(quickActions({ kind: "ps3" }, "/roms/Game.zar")).toEqual(["verify"]);
		expect(quickActions({ kind: "ps3" }, "/roms/Game.iso")).toEqual([]);
	});

	it("offers compress for a PS5 game folder and verify for its .zar", () => {
		expect(quickActions({ kind: "ps5_pkg" }, "/roms/Game", true)).toEqual(["compress"]);
		expect(quickActions({ kind: "ps5_pkg" }, "/roms/Game.zar")).toEqual(["verify"]);
		expect(quickActions({ kind: "ps5_pkg" }, "/roms/Game.pkg")).toEqual([]);
	});

	it("offers nothing for a .wbf1 part", () => {
		expect(quickActions({ kind: "rvl" }, "/roms/Game.wbf1")).toEqual([]);
		expect(quickActions({ kind: "rvl" }, "/roms/Game.wbfs")).toEqual(["compress", "verify"]);
	});

	it("keeps both actions for a Wii U title folder", () => {
		expect(quickActions({ kind: "wup" }, "/roms/Game [0005000010101D00]", true)).toEqual(["compress", "verify"]);
		expect(quickActions({ kind: "wup" }, "/roms/Game.wua")).toEqual(["verify"]);
	});

	it("offers no x1z verify for an update or a bundle", () => {
		expect(quickActions({ kind: "x1z", content: "dlc" }, "/roms/Game.x1z")).toEqual(["verify"]);
		expect(quickActions({ kind: "x1z", content: "base" }, "/roms/Game_1.0.0.0_x64__abc", true)).toEqual(["compress"]);
		expect(quickActions({ kind: "x1z", content: "update" }, "/roms/Game.x1z")).toEqual([]);
		expect(quickActions({ kind: "x1z", content: "bundle" }, "/roms/Game.x1z")).toEqual([]);
	});

	it("offers only the op that takes the file's extension", () => {
		expect(quickActions({ kind: "chd" }, "/roms/Game.chd")).toEqual(["verify"]);
		expect(quickActions({ kind: "nx" }, "/roms/Game.nsz")).toEqual(["verify"]);
	});

	it("checks an archive by the member info read", () => {
		const member = { name: "Game.nsp", candidates: 1 };
		expect(quickActions({ kind: "nx", archive_member: member }, "/roms/Game.zip")).toEqual(["compress", "verify"]);
		// An archived CDN title is read as a folder, with no member to hand an op.
		expect(quickActions({ kind: "wup" }, "/roms/Game.zip")).toEqual([]);
	});
});

describe("buildInspectView retro", () => {
	it("reports the SNES checksum and region", () => {
		const v = view({
			kind: "retro",
			file_size: 0x8000,
			details: {
				system: "snes",
				mapping: "LoROM",
				copier_header: false,
				header_offset: 0x7fc0,
				title: "TEST CARTRIDGE",
				map_mode: 0x20,
				fastrom: false,
				chipset: 0,
				coprocessor: null,
				rom_size_kb: 1024,
				sram_size_kb: 8,
				country: 1,
				region: "USA and Canada",
				licensee: 0x33,
				version: 0,
				checksum: 0x1234,
				checksum_complement: 0xedcb,
				computed_checksum: 0x5678,
				checksum_valid: false,
				maker_code: "01",
				game_code: "ARWE",
			},
		});
		expect(row(v.rom, "Title")).toBe("TEST CARTRIDGE");
		expect(row(v.rom, "System")).toBe("SNES");
		expect(row(v.rom, "Checksum")).toBe("0x1234 (invalid, computed 0x5678)");
		expect(row(v.rom, "Maker")).toBe("01");
		expect(row(v.rom, "Game code")).toBe("ARWE");
	});

	it("reports the GBA save type", () => {
		const v = view({
			kind: "retro",
			file_size: 0x400,
			details: {
				system: "gba",
				title: "TESTROM",
				game_code: "ATRP",
				region: "Europe",
				maker_code: "01",
				version: 0,
				header_checksum: 0,
				computed_header_checksum: 0,
				header_checksum_valid: true,
				logo_valid: true,
				save_type: "SRAM",
			},
		});
		expect(row(v.rom, "Save type")).toBe("SRAM");
	});

	it("omits the Title row for systems with no header title", () => {
		const v = view({
			kind: "retro",
			file_size: 0x8000,
			details: {
				system: "nes",
				nes2: false,
				prg_rom_bytes: 32 * 1024,
				chr_rom_bytes: 8 * 1024,
				mapper: 1,
				submapper: null,
				mirroring: "horizontal",
				battery: false,
				trainer: false,
				four_screen: false,
				console_type: "Nintendo Entertainment System",
				timing: "NTSC",
				prg_ram_bytes: null,
				prg_nvram_bytes: null,
				chr_ram_bytes: null,
				chr_nvram_bytes: null,
			},
		});
		expect(row(v.rom, "Title")).toBeUndefined();
		expect(row(v.rom, "System")).toBe("NES");
		expect(row(v.rom, "Format")).toBe("iNES");
	});

	it("marks a dump without its console header as headerless", () => {
		for (const [system, name] of [
			["nes_headerless", "NES"],
			["lynx_headerless", "Atari Lynx"],
			["atari7800_headerless", "Atari 7800"],
		] as const) {
			const v = view({ kind: "retro", file_size: 0x8000, details: { system } });
			expect(row(v.rom, "System")).toBe(name);
			expect(row(v.rom, "Header")).toBe("none (headerless)");
			expect(row(v.rom, "Size")).toBeDefined();
		}
	});

	it("reports the Sega 32X title from the shared Mega Drive header", () => {
		const v = view({
			kind: "retro",
			file_size: 0x8000,
			details: {
				system: "sega32x",
				format: "Raw",
				console: "SEGA 32X",
				copyright: "(C)TEST 1994.NOV",
				domestic_title: "DOMESTIC 32X",
				overseas_title: "OVERSEAS 32X",
				serial: "GM 00001009-00",
				device_support: ["3-button controller"],
				region: ["Japan", "Americas"],
				rom_start: 0,
				rom_end: 0x7fff,
				checksum: 0x1234,
				computed_checksum: 0x1234,
				checksum_valid: true,
			},
		});
		expect(row(v.rom, "Title")).toBe("OVERSEAS 32X");
		expect(row(v.rom, "System")).toBe("Sega 32X");
		expect(row(v.rom, "Console")).toBe("SEGA 32X");
		expect(row(v.rom, "Checksum")).toBe("0x1234 (valid)");
	});

	it("reports the FDS first disk side", () => {
		const v = view({
			kind: "retro",
			file_size: 0x1FDD8,
			details: {
				system: "fds",
				fwnes_header: true,
				side_count: 2,
				sides: [
					{
						licensee_code: 1,
						game_name: "TST",
						game_type_code: 0x20,
						game_type: "Normal disk",
						version: 2,
						side_number: 0,
						disk_number: 0,
						disk_type_code: 0,
						disk_type: "FMC (normal card)",
						boot_read_file_code: 5,
						manufacture_date_raw: "610401",
						manufacture_date: "1986-04-01",
					},
				],
			},
		});
		expect(row(v.rom, "Title")).toBe("TST");
		expect(row(v.rom, "System")).toBe("Famicom Disk System");
		expect(row(v.rom, "Sides")).toBe("2");
		expect(row(v.rom, "Manufacture date")).toBe("1986-04-01");
	});

	it("reports the Sega Saturn IP header", () => {
		const v = view({
			kind: "retro",
			file_size: 0x800,
			details: {
				system: "sega_saturn",
				sector_size: 2048,
				hardware_id: "SEGA SEGASATURN",
				maker_id: "SEGA TP T-000",
				product_number: "T-0001G",
				version: "V1.000",
				release_date: "19950301",
				device_info: "CD-1/1",
				area_symbols: "JTUE",
				regions: ["Japan", "Asia NTSC", "North America", "Europe"],
				peripheral_symbols: "JAM",
				peripherals: ["Control pad", "Analog controller", "Mouse"],
				title: "TEST GAME",
			},
		});
		expect(row(v.rom, "Title")).toBe("TEST GAME");
		expect(row(v.rom, "System")).toBe("Sega Saturn");
		expect(row(v.rom, "Product number")).toBe("T-0001G");
		expect(row(v.rom, "Region")).toBe("Japan, Asia NTSC, North America, Europe");
	});

	it("reports the Sega CD boot sector with no checksum fields", () => {
		const v = view({
			kind: "retro",
			file_size: 0x800,
			details: {
				system: "sega_cd",
				sector_size: 2048,
				hardware_id: "SEGADISCSYSTEM",
				console: "SEGA MEGA DRIVE",
				copyright: "(C)TEST 1993.SEP",
				domestic_title: "DOMESTIC CD",
				overseas_title: "OVERSEAS CD",
				serial: "GM T-00001-00",
				device_support: ["3-button controller", "CD-ROM"],
				region: ["Japan", "Americas", "Europe"],
			},
		});
		expect(row(v.rom, "Title")).toBe("OVERSEAS CD");
		expect(row(v.rom, "System")).toBe("Sega CD");
		expect(row(v.rom, "Serial")).toBe("GM T-00001-00");
		expect(row(v.rom, "Checksum")).toBeUndefined();
	});

	it("reports the Dreamcast IP header and gdi track count", () => {
		const v = view({
			kind: "retro",
			file_size: 0x800,
			details: {
				system: "dreamcast",
				sector_size: 2048,
				hardware_id: "SEGA SEGAKATANA",
				maker_id: "SEGA ENTERPRISES",
				device_info: "1234 GD-ROM1/1",
				area_symbols: "JUE",
				regions: ["Japan", "North America", "Europe"],
				peripherals_raw: "00000E10",
				peripherals: ["VGA box", "Jump pack", "Microphone", "Memory card"],
				product_number: "T-00001N",
				version: "V1.002",
				release_date: "20000317",
				boot_filename: "1ST_READ.BIN",
				maker_name: "TEST PUBLISHER",
				title: "TEST GAME",
				gdi: { track_count: 4, tracks: [] },
			},
		});
		expect(row(v.rom, "Title")).toBe("TEST GAME");
		expect(row(v.rom, "System")).toBe("Dreamcast");
		expect(row(v.rom, "Maker")).toBe("TEST PUBLISHER");
		expect(row(v.rom, "GDI tracks")).toBe("4");
	});
});

describe("buildInspectView psp", () => {
	it("prefers content_kind over the raw category code for Content Type", () => {
		const v = view({
			kind: "psp",
			title: "TEST PSP GAME",
			title_id: "ULUS12345",
			version: "1.00",
			firmware: "6.61",
			category: "UG",
			content_kind: "game",
			total_sectors: 100,
			size_bytes: 1024,
			icon: null,
			background: null,
		});
		expect(row(v.rom, "Content type")).toBe("Game");
		expect(v.contentType).toBe("Game");
	});
});

describe("buildInspectView pbp", () => {
	it("notes the encrypted PSN image for an NPUMDIMG PSAR and lists present segments", () => {
		const v = view({
			kind: "pbp",
			physical_bytes: 4096,
			version: 0x10000,
			title: "TEST GAME",
			disc_id: "ULUS12345",
			disc_version: "1.00",
			category: "MG",
			category_label: "Game",
			psp_system_ver: "6.61",
			parental_level: 1,
			region: null,
			icon: null,
			segments: [
				{ name: "PARAM.SFO", offset: 0, size: 200, present: true },
				{ name: "ICON1.PMF", offset: 200, size: 0, present: false },
				{ name: "DATA.PSAR", offset: 400, size: 2048, present: true },
			],
			psar_kind: { kind: "npumdimg" },
			discs: [],
		});
		expect(row(v.rom, "DATA.PSAR")).toBe("NPUMDIMG (encrypted PSN image; DATA.PSAR is extracted as stored)");
		expect(v.innerTitle).toBe("Segments");
		expect(v.innerFiles).toEqual([
			{ name: "PARAM.SFO", detail: "200 B · 0x00000000" },
			{ name: "DATA.PSAR", detail: "2.0 KiB · 0x00000190" },
		]);
	});

	it("lists each disc of a PS1 EBOOT with its own serial", () => {
		const v = view({
			kind: "pbp",
			physical_bytes: 4096,
			version: 0x10000,
			title: "Game",
			disc_id: "SLPS99998",
			segments: [],
			psar_kind: { kind: "pstitleimg" },
			discs: [
				{ serial: "SLPS99998", title: "Game", offset: 0x8000, size: 2048 },
				{ serial: "SLPS99997", title: "Game", offset: 0x10000, size: 4096 },
			],
		});
		expect(row(v.rom, "Discs")).toBe("2");
		expect(row(v.rom, "Disc 1")).toBe("SLPS99998 · Game · 2.0 KiB");
		expect(row(v.rom, "Disc 2")).toBe("SLPS99997 · Game · 4.0 KiB");
	});
});

describe("buildInspectView vpk", () => {
	it("shows title, category and file count", () => {
		const v = view({
			kind: "vpk",
			title: "TEST VITA GAME",
			title_id: "PCSE00000",
			content_id: "EP0000-PCSE00000_00-0000000000000000",
			app_ver: "01.00",
			category: "gd",
			category_label: "Game",
			icon: null,
			file_count: 42,
			total_size: 1024 * 1024,
		});
		expect(row(v.rom, "Title")).toBe("TEST VITA GAME");
		expect(row(v.rom, "Content type")).toBe("Game");
		expect(row(v.rom, "Files")).toBe("42");
	});

	it("prefers content_kind over category_label for Content Type", () => {
		const v = view({
			kind: "vpk",
			title: "TEST VITA UPDATE",
			title_id: "PCSE00000",
			content_id: "EP0000-PCSE00000_00-0000000000000000",
			app_ver: "01.00",
			category: "gp",
			category_label: "Patch",
			content_kind: "update",
			icon: null,
			file_count: 3,
			total_size: 1024,
		});
		expect(row(v.rom, "Content type")).toBe("Update");
	});

	it("falls back to the raw category code when neither content_kind nor category_label is known", () => {
		const v = view({
			kind: "vpk",
			title: "TEST VITA UNKNOWN",
			title_id: "PCSE00000",
			content_id: "EP0000-PCSE00000_00-0000000000000000",
			app_ver: "01.00",
			category: "gdc",
			category_label: null,
			content_kind: null,
			icon: null,
			file_count: 3,
			total_size: 1024,
		});
		expect(row(v.rom, "Content type")).toBe("gdc");
	});
});

describe("buildInspectView pkg", () => {
	it("shows content type, size and data range", () => {
		const v = view({
			kind: "pkg",
			content_id: "EP0000-PCSE00000_00-0000000000000000",
			pkg_revision: 1,
			pkg_type: 1,
			content_type: 21,
			content_type_label: "Game",
			category: null,
			title: "TEST VITA GAME",
			title_id: "PCSE00000",
			item_count: 10,
			total_size: 2048,
			data_offset: 0x1000,
			data_size: 1024,
			key_type: 2,
			drm_type: null,
			package_flags: null,
			meta_ids: [],
		});
		expect(row(v.rom, "Content type")).toBe("Game");
		expect(row(v.rom, "Data")).toBe("1.0 KiB @ 0x00001000");
	});

	it("shows the package versions", () => {
		const v = view({
			kind: "pkg",
			content_id: "UP0000-NPUB00000_00-0000000000000000",
			platform: "ps3",
			title: "TEST PS3 GAME",
			app_ver: "01.03",
			version: "01.00",
			system_ver: "04.8100",
			total_size: 2048,
			data_offset: 0,
			data_size: 1024,
			meta_ids: [],
		});
		expect(row(v.rom, "Version")).toBe("01.00");
		expect(row(v.rom, "App version")).toBe("01.03");
		expect(row(v.rom, "System version")).toBe("04.8100");
	});
});

describe("buildInspectView psx", () => {
	it("shows the region named by the serial", () => {
		const v = view({
			kind: "psx",
			console: "PS2",
			media: "DVD",
			title_id: "SLES-50916",
			region: "PAL",
			size_bytes: 2048,
		});
		expect(row(v.rom, "Region")).toBe("PAL");
	});
});

describe("pkgPlatformBadge", () => {
	it("badges a PSP pkg as PSP, not Vita", () => {
		expect(pkgPlatformBadge("psp")).toBe("PSP");
	});

	it("badges the other pkg platforms", () => {
		expect(pkgPlatformBadge("ps3")).toBe("PS3");
		expect(pkgPlatformBadge("vita")).toBe("PS Vita");
	});
});

describe("buildInspectView chd", () => {
	it("combines pregap, postgap, and subtype into the track detail", () => {
		const v = view({
			kind: "chd",
			version: 5,
			compressors: ["cdlz"],
			hunk_bytes: 1024,
			unit_bytes: 2448,
			hunk_count: 1,
			logical_bytes: 1024,
			physical_bytes: 512,
			compression_ratio: 50,
			raw_sha1: "",
			sha1: "",
			parent_sha1: null,
			tracks: [
				{
					number: 1,
					track_type: "MODE1_RAW",
					frames: 150,
					pad_frames: 0,
					pregap: 150,
					subtype: "RW",
					pgtype: "MODE1",
					pgsub: "RW_RAW",
					postgap: 75,
					lba: null,
				},
			],
			metadata_tags: [],
			media: "cd",
			version_string: null,
			dvd: null,
			content: null,
		});
		expect(v.innerFiles).toEqual([
			{
				name: "Track 1",
				detail: "MODE1_RAW · 150 frames · pregap 150 (MODE1/RW_RAW) · postgap 75 · sub RW",
			},
		]);
	});

	it("shows a PS3 disc like the PS3 ISO view", () => {
		const content = {
			kind: "ps3",
			title: "TEST GAME",
			title_id: "BLES00000",
			size_bytes: 4096,
			encrypted: false,
			encrypted_sectors: 2,
			region_count: 3,
			total_sectors: 2,
			root_files: [{ name: "PS3_GAME", size: 0, is_dir: true }],
		};
		const info = {
			kind: "chd",
			version: 5,
			compressors: ["lzma"],
			physical_bytes: 512,
			logical_bytes: 4096,
			compression_ratio: 12.5,
			hunk_bytes: 4096,
			hunk_count: 1,
			unit_bytes: 2048,
			tracks: [],
			metadata_tags: [],
			content,
		} as unknown as InfoResult;
		const iso = buildInspectView({ ...content, kind: "ps3" } as unknown as InfoResult);
		const v = buildInspectView(info);
		expect(v.rom).toEqual(iso.rom);
		expect(row(v.rom, "Encryption")).toBe("decrypted");
		expect(v.innerTitle).toBe(iso.innerTitle);
		expect(v.innerFiles).toEqual([{ name: "PS3_GAME", detail: "dir" }]);
		expect(moduleFor(info).console(info)).toBe("PS3");
		expect(moduleFor(info).title(info)).toBe("TEST GAME");
	});

	it("labels a GD-ROM CHD and shows the track pad and LBA", () => {
		const info = {
			kind: "chd" as const,
			version: 5,
			compressors: ["cdlz"],
			hunk_bytes: 19584,
			unit_bytes: 2448,
			hunk_count: 1,
			logical_bytes: 19584,
			physical_bytes: 512,
			compression_ratio: 50,
			raw_sha1: "",
			sha1: "",
			parent_sha1: null,
			tracks: [
				{
					number: 2,
					track_type: "AUDIO",
					frames: 44550,
					pad_frames: 44350,
					pregap: 0,
					subtype: null,
					pgtype: null,
					pgsub: null,
					postgap: null,
					lba: 450,
				},
			],
			metadata_tags: [{ tag: "CHGD", length: 98 }],
			media: "gd_rom",
			version_string: null,
			dvd: null,
			content: null,
		} as InfoOf<"chd">;
		const v = view(info);
		expect(v.innerFiles).toEqual([{ name: "Track 2", detail: "AUDIO · 44550 frames · LBA 450 · pad 44350" }]);
		expect(chd.media?.(info)).toBe("GD-ROM");
		expect(chd.media?.({ ...info, media: null })).toBeNull();
	});

	it("shows the LaserDisc frame rate, duration and field count like the AVI", () => {
		const v = view({
			kind: "chd",
			version: 5,
			compressors: ["avhu"],
			hunk_bytes: 1024,
			unit_bytes: 1024,
			hunk_count: 1000,
			logical_bytes: 1_024_000,
			physical_bytes: 512,
			compression_ratio: 50,
			raw_sha1: "",
			sha1: "",
			parent_sha1: null,
			tracks: [],
			metadata_tags: [],
			media: "laser_disc",
			ld: {
				fps: "59.940058",
				width: 720,
				height: 240,
				interlaced: true,
				channels: 2,
				sample_rate: 48000,
				frame_count: 1000,
				frame_rate: 29.970029,
				duration_seconds: 16.683,
				vbi: null,
			},
			content: null,
		});
		expect(row(v.container, "LD FPS")).toBe("29.970");
		expect(row(v.container, "LD duration")).toBe("16.7s");
		expect(row(v.container, "LD fields")).toBe("1000");
	});
});
