import { describe, expect, it } from "vitest";
import { kindModules } from "./index";
import { discContentRom, formatBytes } from "./shared";
import type { InfoKind, InfoOf } from "./types";
import type { DiscContent, NxControl } from "~/types";

function fixture<K extends InfoKind>(info: Partial<InfoOf<K>> & { kind: K }): InfoOf<K> {
	return info as InfoOf<K>;
}

// One minimal fixture per kind whose module functions tolerate a partial
// payload; retro's discriminated per-system payload is exercised directly in
// ../inspect-view.test.ts instead.
const fixtures: Partial<{ [K in InfoKind]: InfoOf<K> }> = {
	x1z: fixture({
		kind: "x1z",
		content: "base",
		platform: "Xbox One",
		display_name: null,
		identity_name: "Racer",
		version: "1.0.0.20",
		total_file_bytes: 2048,
		container: { format_version: "1.1", compressed_size: 1024, block_size: 131072, content_id: "ab" },
	}),
	chd: fixture({
		kind: "chd",
		version: 5,
		version_string: null,
		physical_bytes: 512,
		compression_ratio: 50,
		hunk_count: 1,
		content: null,
	}),
	ctr: fixture({
		kind: "ctr",
		format: "cia",
		physical_bytes: 1024,
		title_id: "0004000000000000",
		product_code: "CTR-P-TEST",
		ncch_encrypted: false,
		smdh: null,
		compressed: false,
	}),
	dol: fixture({
		kind: "dol",
		physical_bytes: 4096,
		container: "ISO",
		game_id: "GALE01",
		game_name: "Test",
		disc_number: 0,
		disc_version: 0,
		banner: null,
	}),
	nx: fixture({
		kind: "nx",
		container_kind: "nsp",
		is_compressed: false,
		physical_bytes: 2048,
		nca_names: ["test.nca"],
		full: null,
	}),
	nup: fixture({
		kind: "nup",
		platform: "Switch 1",
		file_size: 2048,
		packages: [
			{
				kind: "base",
				program_id: "0100AAAA00BBB000",
				addon_id: null,
				version: 0,
				display_version: "1.0.0",
				name: "Test",
				publisher: null,
				file_count: 3,
				logical_size: 4096,
				raw_files: 1,
				zstd_files: 2,
				control: null,
			},
		],
		icon: null,
	}),
	nxar: fixture({
		kind: "nxar",
		platform: "Switch 2",
		file_size: 2048,
		apps: [{ id: "0400AAAA00BBB000", platform: "Switch 2", title: "Test", publisher: null, control: null }],
		snapshots: [],
		icon: null,
	}),
	nx_raw: fixture({
		kind: "nx_raw",
		platform: "Unknown",
		physical_bytes: 4096,
		packages: [
			{
				kind: "base",
				program_id: null,
				addon_id: null,
				version: 0,
				display_version: null,
				name: null,
				publisher: null,
				file_count: 3,
				logical_size: 4096,
				raw_files: 3,
				zstd_files: 0,
				control: null,
			},
		],
		icon: null,
	}),
	wad: fixture({
		kind: "wad",
		physical_bytes: 4096,
		container: "WAD",
		title_id: "0001000152414241",
		title_version: 513,
		region: "USA",
		contents: [],
		imet_names: null,
	}),
	wup: fixture({
		kind: "wup",
		title_id_hex: "0005000010101010",
		source_kind: "disc (Test Game)",
		total_content_size: 1024,
		content_count: 1,
		meta: null,
	}),
	xbox_folder: fixture({
		kind: "xbox_folder",
		platform: "Xbox 360",
		total_file_bytes: 4096,
		xbe: null,
		xex: null,
	}),
	god: fixture({
		kind: "god",
		title_id: 0x4d5307e6,
		media_id: 0x11223344,
		title_name: "Test GoD Game",
		icon: null,
		physical_bytes: 4096,
	}),
	ps3: fixture({
		kind: "ps3",
		source: "disc",
		title: "TEST GAME",
		title_id: "BLES00000",
		size_bytes: 1024,
		encrypted: true,
	}),
	ntr: fixture({
		kind: "ntr",
		game_title: "TEST GAME",
		game_code: "ATSE",
		physical_bytes: 0x200000,
		secure_area: "decrypted",
		banner: null,
	}),
	psp: fixture({
		kind: "psp",
		title: "TEST PSP GAME",
		title_id: "ULUS12345",
		size_bytes: 1024,
	}),
	pbp: fixture({
		kind: "pbp",
		title: "TEST GAME",
		disc_id: "ULUS12345",
		physical_bytes: 4096,
		segments: [],
		discs: [],
	}),
	vpk: fixture({
		kind: "vpk",
		title: "TEST VITA GAME",
		title_id: "PCSE00000",
		total_size: 1024,
		file_count: 3,
	}),
	pkg: fixture({
		kind: "pkg",
		title: "TEST VITA GAME",
		title_id: "PCSE00000",
		total_size: 2048,
		item_count: 10,
		platform: "vita",
	}),
	ps4_pkg: fixture({
		kind: "ps4_pkg",
		source: "package",
		title: "TEST PS4 GAME",
		title_id: "CUSA00000",
		file_size: 4096,
		entry_count: 2,
		entries: [],
	}),
	disc: fixture({
		kind: "disc",
		format: "CUE/BIN",
		physical_bytes: 4096,
		tracks: [],
		volume: null,
	}),
	playlist: fixture({
		kind: "playlist",
		entries: [
			{
				path: "game (Disc 1).cue",
				info: { kind: "psx", console: "PS1", title_id: "SLUS-00001", volume_id: null, size_bytes: 2048 } as never,
				error: null,
			},
			{ path: "game (Disc 2).cue", info: null, error: "missing" },
		],
		truncated: false,
	}),
	ps5_pkg: fixture({
		kind: "ps5_pkg",
		source: "package",
		title: "TEST PS5 GAME",
		title_id: "PPSA00000",
		file_size: 8192,
		entry_count: 2,
		entries: [],
	}),
};

describe("kindModules", () => {
	const kinds = Object.keys(fixtures) as InfoKind[];
	// At least 8 kinds ensures the sweep is not trivially satisfied by one or two.
	expect(kinds.length).toBeGreaterThanOrEqual(8);

	for (const kind of kinds) {
		it(`${kind}: title, badges, and stat row are non-empty strings`, () => {
			const mod = kindModules[kind];
			const info = fixtures[kind] as never;

			const title = mod.title(info);
			expect(title).toBeTypeOf("string");
			expect(title.length).toBeGreaterThan(0);

			const formatBadge = mod.format(info);
			expect(formatBadge).toBeTypeOf("string");
			expect(formatBadge.length).toBeGreaterThan(0);

			const consoleBadge = mod.console(info);
			expect(consoleBadge).toBeTypeOf("string");
			expect(consoleBadge.length).toBeGreaterThan(0);

			const statRow = [{ label: "Size", value: formatBytes(mod.size(info)) }, ...(mod.stats?.(info) ?? [])];
			expect(statRow.length).toBeGreaterThan(0);
			for (const stat of statRow) {
				expect(stat.label).toBeTypeOf("string");
				expect(stat.label.length).toBeGreaterThan(0);
				expect(stat.value).toBeTypeOf("string");
			}
		});
	}
});

describe("ctr", () => {
	it("shows the CIA title version and leaves it out for a cart", () => {
		const ctr = kindModules.ctr!;
		const base = { ...fixtures.ctr!, bundled_titles: [], ncsd_partitions: [], cia_contents: [] };
		const cia = fixture({ ...base, title_version: 1042 });
		expect(ctr.build(cia).rom).toContainEqual({ label: "Version", value: "v1042" });
		const cart = fixture({ ...base, format: "ncsd", title_version: null });
		expect(ctr.build(cart).rom?.map((field) => field.label)).not.toContain("Version");
	});

	it("names the missing key of a CIA it cannot decrypt", () => {
		const ctr = kindModules.ctr!;
		const info = fixture({
			...fixtures.ctr!,
			bundled_titles: [],
			ncsd_partitions: [],
			cia_contents: [],
			missing_key: "common1",
			content_unread: true,
		});
		const rom = ctr.build(info).rom;
		expect(rom).toContainEqual({ label: "Missing key", value: "common1" });
		expect(rom).toContainEqual({ label: "Encryption", value: "unknown" });
		expect(ctr.stats?.(info)).toContainEqual({ label: "Encryption", value: "unknown" });
		const absentContent = fixture({ ...info, missing_key: null });
		expect(ctr.build(absentContent).rom).toContainEqual({ label: "Encryption", value: "unknown" });
		expect(ctr.stats?.(absentContent)).toContainEqual({ label: "Encryption", value: "unknown" });
		const encrypted = fixture({ ...info, ncch_encrypted: true, missing_key: "slot0x2CKeyX" });
		expect(ctr.build(encrypted).rom).toContainEqual({ label: "Encryption", value: "encrypted" });
	});

	it("lists the version, product code, region and contents of each bundle member", () => {
		const ctr = kindModules.ctr!;
		const info = fixture({
			...fixtures.ctr!,
			bundle_kind: "cci",
			bundled_titles: [
				{
					name: "Update.cia",
					size: 2048,
					main: false,
					format: "cia",
					compressed: false,
					encrypted: false,
					title_id: "0004000E00123400",
					content_kind: "update",
					title: null,
					z3ds: null,
					title_version: 1042,
					product_code: "CTR-U-TEST",
					region_names: ["Europe"],
					cia_contents: [{ index: 0, content_id: "00000000", size: 2048, encrypted: false }],
				},
			],
			ncsd_partitions: [],
			cia_contents: [],
		});
		expect(ctr.build(info).innerFiles).toEqual([
			{
				name: "Update.cia",
				detail: `CIA · ${formatBytes(2048)} · 0004000E00123400 · Update · v1042 · CTR-U-TEST · Europe · 1 content`,
			},
		]);
	});

	it("names a DSiWare CIA after its SRL banner", () => {
		const ctr = kindModules.ctr!;
		const info = fixture({
			...fixtures.ctr!,
			bundled_titles: [],
			ncsd_partitions: [],
			cia_contents: [],
			srl_banner: {
				banner_version: 3,
				titles: { entries: [["english", "DSi Game"]] },
				banner_crc16: 0,
				banner_crc16_computed: 0,
				banner_crc16_valid: true,
				icon: { png_base64: "", width: 32, height: 32 },
			},
		});
		expect(ctr.title(info)).toBe("DSi Game");
		expect(ctr.build(info).rom).toContainEqual({ label: "Title", value: "DSi Game" });
	});

	it("lists the SRL banner rows of a DSiWare CIA and takes its publisher line", () => {
		const ctr = kindModules.ctr!;
		const info = fixture({
			...fixtures.ctr!,
			bundled_titles: [],
			ncsd_partitions: [],
			cia_contents: [],
			srl_banner: {
				banner_version: 3,
				titles: {
					entries: [
						["japanese", "DSi Game JP"],
						["english", "DSi Game\nPublisher Co"],
					],
				},
				banner_crc16: 0x1234,
				banner_crc16_computed: 0x1234,
				banner_crc16_valid: true,
				icon: { png_base64: "", width: 32, height: 32 },
			},
		});
		const rom = ctr.build(info).rom;
		expect(ctr.title(info)).toBe("DSi Game");
		expect(rom).toContainEqual({ label: "Publisher", value: "Publisher Co" });
		expect(rom).toContainEqual({ label: "Banner title", value: "DSi Game\nPublisher Co" });
		expect(rom).toContainEqual({ label: "Banner languages", value: "Japanese, English" });
		expect(rom).toContainEqual({ label: "Banner CRC16", value: "0x1234 (valid)" });
	});

	it("lists the Z3DS header and metadata of a compressed ROM", () => {
		const ctr = kindModules.ctr!;
		const info = fixture({
			...fixtures.ctr!,
			bundled_titles: [],
			ncsd_partitions: [],
			cia_contents: [],
			compressed: true,
			z3ds: {
				underlying_magic: "NCSD",
				version: 1,
				compressed_size: 512,
				uncompressed_size: 2048,
				metadata: [{ name: "zstdlevel", value: "3" }],
			},
		});
		const container = ctr.build(info).container;
		expect(container).toContainEqual({ label: "Original size", value: formatBytes(2048) });
		expect(container).toContainEqual({ label: "Underlying format", value: "NCSD" });
		expect(container).toContainEqual({ label: "zstdlevel", value: "3" });
	});
});

describe("Sega disc content", () => {
	const saturn = {
		kind: "retro",
		system: "sega_saturn",
		title: "TEST GAME",
		product_number: "T-0001G",
		version: "V1.000",
		maker_id: "SEGA TP T-000",
		release_date: "19950301",
		device_info: "CD-1/1",
		regions: ["Japan"],
		peripherals: [],
	} as unknown as DiscContent;

	it("names the system and title of a Sega CHD and CSO", () => {
		const chd = fixture({ ...fixtures.chd!, media: "cd", content: saturn });
		expect(kindModules.chd.title(chd)).toBe("TEST GAME");
		expect(kindModules.chd.console(chd)).toBe("Sega Saturn");
		expect(kindModules.chd.media?.(chd)).toBe("CD");
		expect(kindModules.chd.meta?.(chd)).toEqual(["T-0001G", "V1.000"]);
		const cso = fixture({ kind: "cso", format: "cso", block_size: 2048, content: saturn });
		expect(kindModules.cso.console(cso)).toBe("Sega Saturn");
		expect(kindModules.cso.media?.(cso)).toBe("CD");
	});

	it("lists the header rows like a Saturn image", () => {
		expect(discContentRom(saturn)).toEqual(
			expect.arrayContaining([
				{ label: "Title", value: "TEST GAME" },
				{ label: "System", value: "Sega Saturn" },
				{ label: "Product number", value: "T-0001G" },
				{ label: "Region", value: "Japan" },
			]),
		);
	});
});

describe("disc", () => {
	it("lists the tracks and the volume of a generic cue", () => {
		const info = fixture({
			...fixtures.disc!,
			tracks: [
				{ number: 1, mode: "MODE1/2352", sector_size: 2352, sectors: 300, file: "game.bin" },
				{ number: 2, mode: "AUDIO", sector_size: 2352, sectors: null, file: "game.bin" },
			],
			volume: {
				system_id: "WIN32",
				volume_id: "GAME_DISC",
				publisher: null,
				application_id: null,
				creation_date: null,
				volume_sectors: 300,
			},
		});
		const view = kindModules.disc.build(info);
		expect(kindModules.disc.title(info)).toBe("GAME_DISC");
		expect(view.innerFiles).toEqual([
			{ name: "Track 1", detail: "MODE1/2352 · 2352 B/sector · 300 sectors · game.bin" },
			{ name: "Track 2", detail: "AUDIO · 2352 B/sector · game.bin" },
		]);
		expect(view.rom).toContainEqual({ label: "System ID", value: "WIN32" });
	});

	it("titles a CHD after the volume it carries", () => {
		const content = { kind: "volume", volume_id: "GAME_DISC", system_id: "WIN32", volume_sectors: 300 } as DiscContent;
		const chd = fixture({ ...fixtures.chd!, content });
		expect(kindModules.chd.title(chd)).toBe("GAME_DISC");
		expect(discContentRom(content)).toContainEqual({ label: "Volume ID", value: "GAME_DISC" });
	});
});

describe("ntr", () => {
	it("lists the DSi header and the ARM9i and ARM7i binaries", () => {
		const ntr = kindModules.ntr!;
		const info = fixture({
			...fixtures.ntr!,
			header_crc16: 0,
			header_crc16_computed: 0,
			header_crc16_valid: true,
			arm9: { rom_offset: 0x4000, entry_address: 0x2000000, load_address: 0x2000000, size: 0x1000 },
			arm7: { rom_offset: 0x8000, entry_address: 0x2380000, load_address: 0x2380000, size: 0x1000 },
			dsi: {
				title_id: "000300044B415245",
				region_flags: 2,
				twl_rom_size: 0x18000,
				arm9i: { rom_offset: 0xc000, load_address: 0x2800000, size: 0x1000 },
				arm7i: { rom_offset: 0xd000, load_address: 0x2e80000, size: 0x800 },
				public_save_size: 0x4000,
				private_save_size: 0,
			},
		});
		const built = ntr.build(info);
		expect(built.rom).toContainEqual({ label: "DSi title ID", value: "000300044B415245" });
		expect(built.rom).toContainEqual({ label: "Region flags", value: "0x00000002" });
		expect(built.innerFiles).toContainEqual({ name: "ARM9i", detail: `${formatBytes(0x1000)} · load 0x02800000` });
	});
});

describe("nup, nxar and nx_raw", () => {
	it("show the NACP of the main package or application", () => {
		const control = {
			titles: [{ language: "French", name: "Jeu", publisher: "" }],
			supported_languages: ["French"],
			age_ratings: [{ organization: "PEGI", age: 7 }],
			attributes: [],
			parental_control_flags: [],
			video_capture_name: "Manual",
		} as unknown as NxControl;
		const nup = fixtures.nup!;
		const nxar = fixtures.nxar!;
		const raw = fixtures.nx_raw!;
		const roms = [
			kindModules.nup.build(fixture({ ...nup, packages: [{ ...nup.packages[0]!, control }] })).rom,
			kindModules.nxar.build(fixture({ ...nxar, apps: [{ ...nxar.apps[0]!, control }] })).rom,
			kindModules.nx_raw.build(fixture({ ...raw, packages: [{ ...raw.packages[0]!, control }] })).rom,
		];
		for (const rom of roms) {
			expect(rom).toContainEqual({ label: "Titles", value: "French: Jeu" });
			expect(rom).toContainEqual({ label: "Age ratings", value: "PEGI 7+" });
			expect(rom).toContainEqual({ label: "Video capture", value: "Manual" });
		}
	});

	it("label the NACP of every other package or application with its owner", () => {
		const control = (name: string) =>
			({
				titles: [{ language: "AmericanEnglish", name, publisher: "" }],
				supported_languages: [],
				age_ratings: [],
				attributes: [],
				parental_control_flags: [],
			}) as unknown as NxControl;
		const nup = fixtures.nup!;
		const nxar = fixtures.nxar!;
		const raw = fixtures.nx_raw!;
		// Two versions of one update share kind and ID, so only the version
		// keeps their row labels (the Vue keys) apart.
		const updates = (p: (typeof nup.packages)[number]) =>
			[65536, 131072].map((version) => ({
				...p,
				kind: "update",
				program_id: "0100AAAA00BBB800",
				version,
				control: control(`Game Plus ${version}`),
			}));
		const nupRom = kindModules.nup.build(
			fixture({ ...nup, packages: [{ ...nup.packages[0]!, control: control("Game") }, ...updates(nup.packages[0]!)] }),
		).rom;
		const rawRom = kindModules.nx_raw.build(
			fixture({ ...raw, packages: [{ ...raw.packages[0]!, control: control("Game") }, ...updates(raw.packages[0]!)] }),
		).rom;
		for (const rom of [nupRom, rawRom]) {
			expect(rom).toContainEqual({ label: "Titles", value: "English (US): Game" });
			expect(rom).toContainEqual({ label: "Update 0100AAAA00BBB800 v65536: Titles", value: "English (US): Game Plus 65536" });
			expect(rom).toContainEqual({ label: "Update 0100AAAA00BBB800 v131072: Titles", value: "English (US): Game Plus 131072" });
			expect(new Set(rom!.map((r) => r.label)).size).toBe(rom!.length);
		}
		const second = { ...nxar.apps[0]!, id: "0400AAAA00CCC000", control: control("Other") };
		const nxarRom = kindModules.nxar.build(fixture({ ...nxar, apps: [nxar.apps[0]!, second] })).rom;
		expect(nxarRom).toContainEqual({ label: "Application 0400AAAA00CCC000: Titles", value: "English (US): Other" });
	});
});

describe("dol and rvl", () => {
	it("show the container details of an RVZ and a split WBFS", () => {
		const none = { compression: null, compression_level: null, chunk_size: null, block_size: null, part_count: null, nkit: null };
		const rvz = fixture({
			...fixtures.dol!,
			container: "RVZ",
			fst_root: [],
			fst_file_count: 0,
			fst_dir_count: 0,
			container_details: { ...none, compression: "zstd", compression_level: 5, chunk_size: 0x20000 },
		});
		const dolContainer = kindModules.dol!.build(rvz).container;
		expect(dolContainer).toContainEqual({ label: "Compression", value: "zstd" });
		expect(dolContainer).toContainEqual({ label: "Compression level", value: "5" });
		expect(dolContainer).toContainEqual({ label: "Chunk size", value: formatBytes(0x20000) });

		const wbfs = fixture({
			kind: "rvl",
			physical_bytes: 4096,
			container: "WBFS",
			container_details: { ...none, block_size: 0x200000, part_count: 3 },
			game_id: "RTST01",
			game_name: "Test",
			partitions: [],
			tmd: null,
			imet_names: null,
		});
		const rvlContainer = kindModules.rvl!.build(wbfs).container;
		expect(rvlContainer).toContainEqual({ label: "Block size", value: formatBytes(0x200000) });
		expect(rvlContainer).toContainEqual({ label: "Parts", value: "3" });
	});
});

describe("discContentRom", () => {
	it("lists the PS3 disc details of a CHD", () => {
		const content = {
			kind: "ps3",
			title: "TEST GAME",
			title_id: "BLES00000",
			version: "01.00",
			region: "Europe",
			size_bytes: 1024,
			encrypted: null,
		} as unknown as DiscContent;
		expect(discContentRom(content)).toEqual(
			expect.arrayContaining([
				{ label: "Title", value: "TEST GAME" },
				{ label: "Title ID", value: "BLES00000" },
				{ label: "Version", value: "01.00" },
				{ label: "Region", value: "Europe" },
			]),
		);
	});
});

describe("playlist", () => {
	it("lists each entry with the console and title of its own kind", () => {
		const info = fixtures.playlist!;
		const mod = kindModules.playlist;
		expect(mod.build(info).innerFiles).toEqual([
			{ name: "game (Disc 1).cue", detail: "PS1 · SLUS-00001" },
			{ name: "game (Disc 2).cue", detail: "missing" },
		]);
		expect(mod.title(info)).toBe("SLUS-00001");
		expect(mod.console(info)).toBe("PS1");
		expect(mod.size(info)).toBe(2048);
	});
});

describe("extracted folders", () => {
	it("labels PSP segment files as a folder and drops their offsets", () => {
		const info = fixture({
			kind: "pbp",
			title: "Test EBOOT",
			segments: [{ name: "PARAM.SFO", offset: 0, size: 1024, present: true }],
			discs: [],
			extracted: true,
		});
		const mod = kindModules.pbp;
		expect(mod.format(info)).toBe("FOLDER");
		expect(mod.build(info).innerFiles).toEqual([{ name: "PARAM.SFO", detail: "1.0 KiB" }]);
	});

	it("labels a Vita title folder as a folder", () => {
		expect(kindModules.vpk.format(fixture({ kind: "vpk", extracted: true }))).toBe("FOLDER");
		expect(kindModules.vpk.format(fixture({ kind: "vpk", extracted: false }))).toBe("VPK");
	});
});

describe("wad", () => {
	it("lists the IMET title, IOS, common key and contents, and names a missing key", () => {
		const wad = kindModules.wad;
		const info = fixture({
			...fixtures.wad!,
			system_version: 0x100000038,
			ios_slot: 56,
			common_key_index: 0,
			missing_key: null,
			imet_names: {
				entries: [
					["japanese", "テストチャンネル"],
					["english", "Test Channel"],
				],
			},
			contents: [{ content_id: "00000000", index: 0, content_type: 1, size: 2048 }],
		});
		const view = wad.build(info);
		expect(view.rom).toContainEqual({ label: "Title", value: "Test Channel" });
		expect(view.rom).toContainEqual({ label: "IOS", value: "IOS56" });
		expect(view.rom).toContainEqual({ label: "Common key", value: "0" });
		expect(view.rom?.map((field) => field.label)).not.toContain("Missing key");
		expect(view.innerFiles).toEqual([{ name: "00000000", detail: "index 0 · type 0x0001 · 2.0 KiB" }]);

		const keyless = wad.build(fixture({ ...info, common_key_index: null, missing_key: "wii_common_key" }));
		expect(keyless.rom).toContainEqual({ label: "Common key", value: "none (derived title key)" });
		expect(keyless.rom).toContainEqual({ label: "Missing key", value: "wii_common_key" });
	});
});
