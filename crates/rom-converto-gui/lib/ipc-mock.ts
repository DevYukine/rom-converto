import type { InvokeArgs } from "@tauri-apps/api/core";
import type { Event, EventCallback, UnlistenFn } from "@tauri-apps/api/event";
import type { OpenDialogOptions, SaveDialogOptions } from "@tauri-apps/plugin-dialog";
import type { PlanEntry, PlanStatus, RunOutcome } from "~/types";

// Dev-browser stand-in for the Tauri IPC: a command handler table plus a fake
// event emitter so every UI path is exercisable without a Tauri window. Canned
// responses are shape-correct for each consumer; names are neutral placeholders.

const FAKE_DIR = "~/roms/switch";
const FAKE_LIB = "~/roms/library";
const HEX40 = "3a7bd3e2360a3d29eea436fcfb7e44c735d117c4";
const HEX64 = "9f2c41d7e8b05a6338c1f4de7702ba59c6e81d3fa4570b92ee16c3d8475fa02b";
const HEX40B = "9f1c0b7ad5e84462b1c3f0a29d6e5471c8b2a3f0";

type Listener = (event: Event<unknown>) => void;

const listeners = new Map<string, Set<Listener>>();
let nextEventId = 0;

function emit(name: string, payload: unknown) {
	const set = listeners.get(name);
	if (!set) return;
	const event = { event: name, id: nextEventId++, payload } as Event<unknown>;
	set.forEach((cb) => cb(event));
}

const delay = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

// Per-task cancel flags. A task is cancelled by cmd_cancel({ taskId }); the fake
// progress loop throws the same message the real backend uses so callers route
// it to the cancelled state instead of the failed state. Progress and row
// events go out on the separate progress key, exactly as the backend does.
const cancelled = new Set<string>();

async function fakeProgress(taskId: string, progressKey: string, ms = 1500, total = 100, message = "") {
	cancelled.delete(taskId);
	emit("progress", { task_id: progressKey, kind: "start", total, current: 0, message });
	const steps = 10;
	for (let i = 1; i <= steps; i++) {
		await delay(ms / steps);
		if (cancelled.has(taskId)) {
			cancelled.delete(taskId);
			throw "operation cancelled";
		}
		emit("progress", { task_id: progressKey, kind: "inc", total, current: (i / steps) * total, message: "" });
	}
	emit("progress", { task_id: progressKey, kind: "finish", total, current: total, message: "" });
}

function baseName(path: string): string {
	const norm = path.replace(/\\/g, "/");
	return norm.slice(norm.lastIndexOf("/") + 1);
}

function extOf(path: string): string {
	const name = baseName(path);
	const dot = name.lastIndexOf(".");
	return dot === -1 ? "" : name.slice(dot + 1).toLowerCase();
}

// Image, ROM and archive extensions the mock treats as files.
const FILE_EXTS = new Set([
	"chd", "cso", "zso", "dax", "cia", "3ds", "cci", "cxi", "ncch", "zcia", "zcci", "zcxi", "bcia", "bcci", "bcxi",
	"z3dsx", "3dsx", "nsp", "nsz", "xci", "xcz", "dnsp", "dxci", "nca", "ncz", "nup", "nx", "wud", "wux", "wua",
	"gcm", "wbfs", "gcz", "wia", "xiso", "zar", "x1z", "cue", "bin", "iso", "rvz", "nds", "dsi", "pbp", "vpk", "pkg", "nes",
	"sfc", "smc", "z64", "n64", "v64", "gb", "gbc", "gba", "md", "gen", "smd", "32x", "sms", "gg", "vb", "ws", "wsc",
	"ngp", "ngc", "lnx", "lyx", "a78", "fds", "gdi", "avi", "wad", "m3u", "zip", "7z", "rar", "tar", "tgz", "gz",
	"wbf1", "wbf2", "wbf3", "wbf4", "wbf5", "wbf6", "wbf7", "wbf8", "wbf9",
]);

// A path containing "fail", or setting `__mockFailNext = true` on window,
// rejects the next invoke so the queue's failed state and Retry flow are
// exercisable in the browser.
function maybeFail(a: Record<string, unknown>): void {
	const w = globalThis as Record<string, unknown>;
	if (w.__mockFailNext) {
		w.__mockFailNext = false;
		throw new Error("mock failure: simulated backend error");
	}
	const p = String(a.input ?? a.inputPath ?? a.cuePath ?? "");
	if (p.includes("fail")) throw new Error("mock failure: simulated backend error");
}

function runOutcome(): RunOutcome {
	const inputBytes = 12_400_000_000;
	const outputBytes = 4_600_000_000;
	return {
		message: "Done",
		status: 0,
		records: [],
		input_bytes: inputBytes,
		output_bytes: outputBytes,
		comparison: {
			input_bytes: inputBytes,
			output_bytes: outputBytes,
			ratio_pct: 37.1,
			input_format: "iso",
			output_format: "chd",
			output_sha1: HEX40,
		},
		data: null,
		entries: [],
	};
}

// Alternating pass/fail so a batch of staged files shows a mix of verdicts.
const flips = new Map<string, number>();
function nextIsPass(command: string): boolean {
	const n = flips.get(command) ?? 0;
	flips.set(command, n + 1);
	return n % 2 === 0;
}

// --- info samples (mirror types/generated/info.ts InfoOutput, neutral placeholder names) ---

const NX_CONTROL = {
	titles: [{ language: "AmericanEnglish", name: "Sample Switch Title", publisher: "Sample Publisher" }],
	display_version: "1.0.0",
	startup_user_account: 0,
	startup_user_account_name: "None",
	screenshot: 0,
	video_capture: 0,
	video_capture_name: "Disabled",
	attribute_flag: 0,
	attributes: [],
	supported_language_bitmask: 1,
	supported_languages: ["AmericanEnglish"],
	parental_control_flag: 0,
	parental_control_flags: [],
	user_account_save: 0,
	user_account_save_journal: 0,
	device_save: 0,
	device_save_journal: 0,
	bcat_save: 0,
	rating_age: [],
	age_ratings: [],
	addon_install_policy: 0,
	addon_install_policy_name: "",
	screen_orientation: 0,
	screen_orientation_name: "Both",
	icon: null,
	icon_language: null,
};

const NX_INFO = {
	kind: "nx",
	container_kind: "nsp",
	is_compressed: false,
	is_decrypted: false,
	distribution: "digital",
	structure: "scene",
	physical_bytes: 12_400_000_000,
	files: [
		{ partition: null, name: "program.nca", abs_offset: 1024, size: 11_800_000_000 },
		{ partition: null, name: "control.nca", abs_offset: 11_800_100_000, size: 2_000_000 },
		{ partition: null, name: "meta.cnmt.nca", abs_offset: 11_802_200_000, size: 16_384 },
	],
	nca_names: ["program.nca", "control.nca", "meta.cnmt.nca"],
	cnmt_nca_names: ["meta.cnmt.nca"],
	tickets: [],
	xci_partitions: null,
	ncz_files: [],
	compression_ratio: null,
	xci_header: null,
	full: {
		application_title_id: 0x0100aaaa00bbb000,
		application_title_id_hex: "0100AAAA00BBB000",
		title_version: 0,
		title_kind: "application",
		storage_id: 0,
		attributes: 0,
		required_system_version: 0,
		required_application_version: null,
		base_application_id: null,
		base_application_id_hex: null,
		content_count: 3,
		total_content_size: 12_400_000_000,
		contents: [{ content_id: HEX40.slice(0, 32), content_type: "program", size: 11_800_000_000 }],
		related_titles: [],
		control: NX_CONTROL,
	},
	display: { title: "Sample Switch Title", publisher: "Sample Publisher", description: null, icon: null, background: null },
};

const CTR_INFO = {
	kind: "ctr",
	format: "cia",
	physical_bytes: 512_000_000,
	title_id: "0004000000123400",
	program_id: "0004000000123400",
	product_code: "CTR-P-SMPL",
	maker_code: "01",
	maker_name: "Sample",
	cartridge_size: null,
	ncch_encrypted: false,
	seed_crypto: false,
	seed_found: null,
	seed_keyy: null,
	content_kind: "game",
	smdh: {
		titles: [
			// Japanese comes first in SMDH layout order; the card must still pick English.
			{ language: "Japanese", short_description: "サンプルタイトル", long_description: "サンプルタイトル", publisher: "サンプル" },
			{ language: "English", short_description: "Sample 3DS Title", long_description: "Sample 3DS Title", publisher: "Sample Publisher" },
		],
		region_lock: 0,
		region_names: ["USA", "Europe"],
		flags: 0,
		eula_version_major: 0,
		eula_version_minor: 0,
		age_ratings: [],
	},
	icon: null,
	small_icon: null,
	compressed: false,
	ncsd_partitions: [],
	cia_contents: [
		{ index: 0, content_id: "00000000", size: 500_000_000, encrypted: false },
		{ index: 1, content_id: "00000001", size: 12_000_000, encrypted: false },
	],
	bundle_kind: null,
	bundled_titles: [],
	bundled_titles_truncated: false,
	display: { title: "Sample 3DS Title", publisher: "Sample Publisher", description: null, icon: null, background: null },
};

// Same primary as CTR_INFO but reached through a .bcci bundle: the card reads
// the bundle container rows plus the member list instead of CIA contents.
const CTR_BUNDLE_INFO = {
	...CTR_INFO,
	format: "ncsd",
	physical_bytes: 513_000_000,
	ncsd_partitions: [{ index: 0, name: "Game", offset: 0x4000, size: 511_000_000 }],
	cia_contents: [],
	bundle_kind: "cci",
	bundled_titles: [
		{
			name: "Sample 3DS Title.cci",
			size: 512_000_000,
			main: true,
			format: "ncsd",
			compressed: false,
			encrypted: false,
			title_id: "0004000000123400",
			content_kind: "game",
			title: "Sample 3DS Title",
			title_version: null,
			product_code: "CTR-P-SMPL",
			region_names: ["RegionFree"],
			cia_contents: [],
		},
		{
			name: "Update.cia",
			size: 12_000_000,
			main: false,
			format: "cia",
			compressed: false,
			encrypted: false,
			title_id: "0004000E00123400",
			content_kind: "update",
			title: null,
			title_version: 16,
			product_code: "CTR-U-SMPL",
			region_names: ["RegionFree"],
			cia_contents: [{ index: 0, content_id: "00000000", size: 12_000_000, encrypted: false }],
		},
	],
};

const DOL_INFO = {
	kind: "dol",
	physical_bytes: 1_459_978_240,
	container: "iso",
	game_id: "GSMPLE",
	maker_code: "01",
	maker_name: "Sample",
	disc_number: 0,
	disc_version: 0,
	audio_streaming: false,
	game_name: "Sample GameCube Title",
	region: "NTSC-U",
	apploader_date: null,
	banner: {
		format: "Bnr2",
		titles: [
			// Non-English first; the card must still pick English.
			{ language: "German", short_game_name: "Beispieltitel", short_maker: "Beispiel", long_game_name: "Beispiel GameCube Titel", long_maker: "Beispiel", description: "" },
			{ language: "English", short_game_name: "Sample GC Title", short_maker: "Sample", long_game_name: "Sample GameCube Banner Title", long_maker: "Sample Publisher", description: "" },
		],
	},
	banner_image: null,
	fst_root: [
		{ name: "opening.bnr", size: 98_304, is_dir: false },
		{ name: "audio", size: 0, is_dir: true },
		{ name: "scenes", size: 0, is_dir: true },
	],
	fst_file_count: 812,
	fst_dir_count: 46,
	display: { title: "Sample GameCube Banner Title", publisher: "Sample Publisher", description: null, icon: null, background: null },
};

const RVL_INFO = {
	kind: "rvl",
	physical_bytes: 4_699_979_776,
	container: "iso",
	game_id: "RSMPLE",
	maker_code: "01",
	maker_name: "Sample",
	disc_number: 0,
	disc_version: 0,
	game_name: "Sample Wii Title",
	region: "NTSC-U",
	partitions: [
		{ offset: 0x50000, partition_type: 1, group: 0, kind: "UPDATE" },
		{ offset: 0xf800000, partition_type: 0, group: 0, kind: "DATA" },
	],
	tmd: {
		title_id: 0x0000000152534d50,
		title_id_hex: "0000000152534D50",
		title_version: 0,
		system_version: 0,
		ios_slot: null,
		region_name: "NTSC-U",
		content_count: 1,
		access_rights: 0,
	},
	imet_names: {
		entries: [
			["japanese", "サンプルタイトル"],
			["english", "Sample Wii IMET Title"],
		],
	},
	image: null,
	display: { title: "Sample Wii IMET Title", publisher: "Sample", description: null, icon: null, background: null },
};

const WUP_INFO = {
	kind: "wup",
	title_id: 0x0005000010112200,
	title_id_hex: "0005000010112200",
	title_type: "application",
	content_kind: "game",
	title_version: 0,
	group_id: 0,
	access_rights: 0,
	content_count: 5,
	total_content_size: 22_800_000_000,
	os_version: null,
	sdk_version: null,
	source_kind: "nus",
	bundled_titles: [
		{ title_id: 0x0005000010112200, title_id_hex: "0005000010112200", title_type: "Game", title_version: 0 },
		{ title_id: 0x000500001e112200, title_id_hex: "000500001E112200", title_type: "Update", title_version: 16 },
		{ title_id: 0x0005000c10112200, title_id_hex: "0005000C10112200", title_type: "DLC", title_version: 0 },
	],
	update_version: 16,
	image: null,
	background: null,
	meta: {
		long_names: { entries: [["english", "Sample Wii U Title"]] },
		short_names: { entries: [["english", "Sample Title"]] },
		publishers: { entries: [["english", "Sample Publisher"]] },
		product_code: "WUP-P-SMPL",
		company_code: null,
		company_name: null,
		region: null,
		region_names: ["USA"],
		title_id: null,
		os_version: null,
		app_size: null,
		group_id: null,
		boss_id: null,
		mastering_date: null,
		content_platform: null,
		logo_type: null,
		app_launch_type: null,
		invisible_flag: null,
		no_managed_flag: null,
		eula_version: null,
		drc_use: null,
		e_manual: null,
		e_manual_version: null,
		ext_dev_nunchaku: null,
		ext_dev_classic: null,
		ext_dev_urcc: null,
		ext_dev_board: null,
		ext_dev_usb_keyboard: null,
		ext_dev_etc: null,
		ext_dev_etc_name: null,
		save_size: null,
		common_save_size: null,
		account_save_size: null,
		boss_size: null,
		common_boss_size: null,
		account_boss_size: null,
		network_use: null,
		online_account_use: null,
		age_ratings: {},
	},
	disc_partitions: [],
	warnings: [],
	wux: null,
	display: { title: "Sample Wii U Title", publisher: "Sample Publisher", description: null, icon: null, background: null },
};

const CHD_INFO = {
	kind: "chd",
	version: 5,
	compressors: ["cdlz", "cdzl", "cdfl"],
	hunk_bytes: 19_584,
	unit_bytes: 2_448,
	hunk_count: 50_000,
	logical_bytes: 734_003_200,
	physical_bytes: 280_000_000,
	compression_ratio: 38.1,
	raw_sha1: HEX40,
	sha1: HEX40B,
	parent_sha1: null,
	media: "cd",
	tracks: [{ number: 1, track_type: "MODE1_RAW", frames: 330_000, pad_frames: 0, pregap: 0, subtype: null, pgtype: null, pgsub: null, postgap: null, lba: null }],
	metadata_tags: [],
	version_string: "MAME compress 0.264",
	dvd: null,
	display: { title: null, publisher: null, description: null, icon: null, background: null },
};

const CSO_INFO = {
	kind: "cso",
	format: "cso",
	version: 1,
	block_size: 2_048,
	index_shift: 0,
	uncompressed_size: 1_500_000_000,
	physical_bytes: 900_000_000,
	compression_ratio: 40.0,
	block_count: 732_000,
	raw_block_count: 20_000,
	display: { title: null, publisher: null, description: null, icon: null, background: null },
};

const XBOX_INFO = {
	kind: "xbox",
	partition_kind: "trimmed",
	base: 0x10000,
	root_sector: 0x108,
	root_size: 16_384,
	file_count: 420,
	dir_count: 38,
	total_file_bytes: 6_800_000_000,
	image_size: 6_810_000_000,
	xbe: {
		title_id: 0x4d5a0058,
		title_id_hex: "4D5A0058",
		title_id_code: "MZ-058",
		title_name: "Halo 2",
		alternate_title_ids: [],
		allowed_media: 0xffffffff,
		allowed_media_names: ["DVD", "HardDisk"],
		region: 0x00000001,
		region_names: ["North America"],
		ratings: 0,
		disc_number: 1,
		version: 1,
		cert_timestamp: 0,
	},
	xex: null,
	root_entries: [
		{ name: "default.xbe", size: 4_100_000, is_dir: false },
		{ name: "media", size: 0, is_dir: true },
	],
	display: { title: "Halo 2", publisher: null, description: null, icon: null, background: null },
};

const XENON_ICON = {
	png_base64: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==",
	width: 64,
	height: 64,
};

const XENON_INFO = {
	kind: "xenon",
	file_count: 512,
	dir_count: 44,
	logical_size: 7_200_000_000,
	compressed_size: 4_100_000_000,
	block_count: 28_100,
	has_default_xex: true,
	xbe: null,
	xex: {
		title_id: 0x4d5308e3,
		title_id_hex: "4D5308E3",
		media_id: 0x4a3c1f02,
		version: "1.0.0.0",
		version_raw: 0,
		base_version: "1.0.0.0",
		base_version_raw: 0,
		disc_number: 1,
		disc_count: 1,
		platform: 0,
		original_pe_name: "default.xex",
		region: 0x000000ff,
		region_names: ["North America", "Europe"],
		allowed_media: 0xffffffff,
		title_name: "Gears of War",
		icon: XENON_ICON,
	},
	root_entries: [
		{ name: "default.xex", size: 9_400_000, is_file: true },
		{ name: "data", size: 0, is_file: false },
	],
	display: { title: "Gears of War", publisher: null, description: null, icon: XENON_ICON, background: null },
};

const X1Z_FOLDER_INFO = {
	kind: "x1z",
	content: "base",
	platform: "Xbox One",
	display_name: "Racer",
	identity_name: "Racer",
	publisher: "CN=Sample Studio",
	version: "1.0.0.20",
	package_full_name: "Racer_1.0.0.20_x64__zjr0dfhgjwvde",
	title_id: "4D5308E3",
	scid: "00000000-0000-0000-0000-00004d5308e3",
	executable: "Racer.exe",
	file_count: 1_240,
	total_file_bytes: 42_000_000_000,
	icon: XENON_ICON,
	container: null,
	display: { title: "Racer", publisher: "CN=Sample Studio", description: null, icon: XENON_ICON, background: null },
};

const X1Z_INFO = {
	...X1Z_FOLDER_INFO,
	container: { format_version: "1.1", compressed_size: 29_000_000_000, block_size: 131_072, content_id: HEX64 },
};

const XBOX_FOLDER_INFO = {
	kind: "xbox_folder",
	platform: "Xbox 360",
	total_file_bytes: 7_200_000_000,
	xbe: null,
	xex: XENON_INFO.xex,
	display: XENON_INFO.display,
};

const GOD_INFO = {
	kind: "god",
	title_id: 0x4d5308e3,
	media_id: 0x4a3c1f02,
	title_name: "Gears of War",
	icon: XENON_ICON,
	physical_bytes: 7_300_000_000,
	display: XENON_INFO.display,
};

const NTR_INFO = {
	kind: "ntr",
	physical_bytes: 33_554_432,
	game_title: "SAMPLE GAME",
	game_code: "ASME",
	maker_code: "01",
	unit_code: 0,
	unit_code_name: "NDS",
	region: 0,
	rom_version: 0,
	device_capacity: 9,
	capacity_bytes: 33_554_432,
	ntr_rom_size: 33_554_432,
	arm9: { rom_offset: 0x4000, entry_address: 0x2000000, load_address: 0x2000000, size: 0x40000 },
	arm7: { rom_offset: 0x8000, entry_address: 0x2380000, load_address: 0x2380000, size: 0x30000 },
	fnt_offset: 0x50000,
	fnt_size: 4_096,
	fat_offset: 0x54000,
	fat_size: 2_048,
	header_crc16: 0xabcd,
	header_crc16_computed: 0xabcd,
	header_crc16_valid: true,
	secure_area: "decrypted",
	banner: {
		banner_version: 1,
		titles: { entries: [["english", "Sample NDS Title"]] },
		banner_crc16: 0x1234,
		banner_crc16_computed: 0x1234,
		banner_crc16_valid: true,
		icon: null,
	},
	display: { title: "Sample NDS Title", publisher: "Nintendo", description: null, icon: null, background: null },
};

const RETRO_INFO = {
	kind: "retro",
	file_size: 1_048_576,
	details: {
		system: "nes",
		nes2: false,
		prg_rom_bytes: 131_072,
		chr_rom_bytes: 8_192,
		mapper: 1,
		submapper: null,
		mirroring: "Horizontal",
		battery: false,
		trainer: false,
		four_screen: false,
		console_type: "NES",
		timing: "NTSC",
		prg_ram_bytes: null,
		prg_nvram_bytes: null,
		chr_ram_bytes: null,
		chr_nvram_bytes: null,
	},
	display: { title: null, publisher: null, description: null, icon: null, background: null },
};

const PBP_INFO = {
	kind: "pbp",
	physical_bytes: 180_000_000,
	version: 0x00000100,
	title: "Sample PSP Title",
	disc_id: "ULUS10000",
	disc_version: "1.00",
	category: "MG",
	category_label: "Game",
	content_kind: "game",
	psp_system_ver: "6.61",
	parental_level: 1,
	region: null,
	icon: null,
	background: null,
	segments: [
		{ name: "PARAM.SFO", offset: 0, size: 1_024, present: true },
		{ name: "ICON0.PNG", offset: 1_024, size: 20_000, present: true },
		{ name: "DATA.PSAR", offset: 21_024, size: 179_900_000, present: true },
	],
	psar_kind: { kind: "npumdimg" },
	discs: [],
	extracted: false,
	display: { title: "Sample PSP Title", publisher: null, description: null, icon: null, background: null },
};

const VPK_INFO = {
	kind: "vpk",
	title: "Sample Vita Title",
	title_id: "PCSE00001",
	content_id: "EP0001-PCSE00001_00-SAMPLEVITA000001",
	app_ver: "01.00",
	category: "gd",
	category_label: "Game",
	content_kind: "game",
	icon: null,
	file_count: 420,
	total_size: 900_000_000,
	extracted: false,
	display: { title: "Sample Vita Title", publisher: null, description: null, icon: null, background: null },
};

const PKG_INFO = {
	kind: "pkg",
	content_id: "EP0001-PCSE00001_00-SAMPLEVITA000001",
	pkg_revision: 1,
	pkg_type: 1,
	platform: "vita",
	content_type: 21,
	content_type_label: "Game",
	content_kind: "game",
	category: "gd",
	title: "Sample Vita Title",
	title_id: "PCSE00001",
	app_ver: "01.00",
	version: "01.00",
	system_ver: "03.570",
	icon: null,
	item_count: 420,
	total_size: 900_000_000,
	data_offset: 0x1000,
	data_size: 899_990_000,
	key_type: 2,
	drm_type: 1,
	package_flags: 0,
	meta_ids: [1, 2, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15, 16, 17, 18],
	display: { title: "Sample Vita Title", publisher: null, description: null, icon: null, background: null },
};

const PS3_FOLDER_INFO = {
	kind: "ps3",
	source: "folder",
	title: "Sample PS3 Title",
	title_id: "BLES00000",
	region: "Europe",
	version: "01.00",
	app_ver: "01.00",
	resolution: "480, 720",
	sound_format: "LPCM 2.0, Dolby Digital 5.1",
	firmware: "03.5500",
	parental_level: 5,
	category: "DG",
	content_kind: "game",
	region_count: 0,
	total_sectors: 0,
	encrypted_sectors: 0,
	encrypted: null,
	size_bytes: 12_400_000_000,
	icon: null,
	background: null,
	root_files: [
		{ name: "PS3_DISC.SFB", size: 1_536, is_dir: false },
		{ name: "PS3_GAME", size: 0, is_dir: true },
		{ name: "PS3_UPDATE", size: 0, is_dir: true },
	],
	display: { title: "Sample PS3 Title", publisher: null, description: null, icon: null, background: null },
};

const PS4_PKG_INFO = {
	kind: "ps4_pkg",
	source: "package",
	content_id: "UP9000-CUSA00001_00-SAMPLEPS4GAME000",
	finalized: true,
	drm_type: 0xf,
	content_type: 0x1a,
	content_type_label: "PS4 game data",
	content_flags: 0,
	content_flag_labels: [],
	content_kind: "game",
	version_date: 0x20240115,
	title: "Sample PS4 Title",
	title_id: "CUSA00001",
	category: "gd",
	category_label: "Game",
	app_ver: "01.00",
	version: "01.00",
	system_ver: "09.00",
	app_type: 1,
	app_type_label: "Paid standalone full",
	parental_level: 5,
	ps2_classic: false,
	emu_version: null,
	icon: null,
	background: null,
	entry_count: 2,
	entries: [
		{ id: 0x1000, name: "param.sfo", offset: 0x2000, size: 4_096, encrypted: false, key_index: 0 },
		{ id: 0x1200, name: "icon0.png", offset: 0x3000, size: 20_000, encrypted: false, key_index: 0 },
	],
	pfs_image_offset: 0x100000,
	pfs_image_size: 6_800_000_000,
	package_size: 6_800_100_000,
	file_size: 6_800_100_000,
	display: { title: "Sample PS4 Title", publisher: null, description: null, icon: null, background: null },
};

// A title folder and a .zar of one have no package header.
const PS4_FILES_INFO = {
	...PS4_PKG_INFO,
	finalized: false,
	drm_type: 0,
	content_type: 0,
	content_type_label: null,
	version_date: 0,
	entry_count: 0,
	entries: [],
	pfs_image_offset: 0,
	pfs_image_size: 0,
	package_size: 7_400_000_000,
	file_size: 7_400_000_000,
};

const PS5_PKG_INFO = {
	kind: "ps5_pkg",
	source: "package",
	content_id: "UP9000-PPSA00001_00-SAMPLEPS5GAME000",
	image: "cnt",
	signed: true,
	finalized: true,
	drm_type: 0xf,
	content_type: 0x20,
	content_type_label: "PS5 game data",
	content_flags: 0,
	content_flag_labels: [],
	content_kind: "game",
	version_date: 0x20240115,
	title: "Sample PS5 Title",
	title_id: "PPSA00001",
	default_language: "en-US",
	content_version: "01.000.000",
	target_content_version: null,
	master_version: "01.000.000",
	required_system_version: "05.00",
	sdk_version: "07.00",
	application_category_type: 0,
	application_category_label: "Native game",
	application_drm_type: "standard",
	creation_date: "2024-01-15",
	icon: null,
	background: null,
	entry_count: 2,
	entries: [
		{ id: 0x2000, name: "param.json", offset: 0x2000, size: 8_192, encrypted: false, key_index: 0 },
		{ id: 0x1200, name: "icon0.png", offset: 0x4000, size: 24_000, encrypted: false, key_index: 0 },
	],
	pfs_image_offset: 0x100000,
	pfs_image_size: 9_200_000_000,
	package_size: 9_200_100_000,
	file_size: 9_200_100_000,
	display: { title: "Sample PS5 Title", publisher: null, description: null, icon: null, background: null },
};

// A game folder and a .zar of one have no package header.
const PS5_FILES_INFO = {
	...PS5_PKG_INFO,
	signed: null,
	finalized: false,
	drm_type: 0,
	content_type: 0,
	content_type_label: null,
	version_date: 0,
	entry_count: 0,
	entries: [],
	pfs_image_offset: 0,
	pfs_image_size: 0,
	package_size: 9_600_000_000,
	file_size: 9_600_000_000,
};

const NX_FIRMWARE_INFO = {
	kind: "nx_firmware",
	version: "23.0.1",
	major: 23,
	minor: 0,
	micro: 1,
	nca_count: 238,
	title_count: 121,
	decrypted: false,
	display: { title: null, publisher: null, description: null, icon: null, background: null },
};

const NUP_INFO = {
	kind: "nup",
	platform: "Switch 1",
	file_size: 4_100_000_000,
	packages: [
		{
			kind: "base",
			program_id: "0100AAAA00BBB000",
			addon_id: null,
			version: 0,
			display_version: "1.0.0",
			name: "Sample Switch Title",
			publisher: "Sample Publisher",
			file_count: 412,
			logical_size: 9_800_000_000,
			raw_files: 12,
			zstd_files: 400,
			control: NX_CONTROL,
		},
		{
			kind: "update",
			program_id: "0100AAAA00BBB800",
			addon_id: null,
			version: 65536,
			display_version: "1.1.0",
			name: "Sample Switch Title",
			publisher: "Sample Publisher",
			file_count: 415,
			logical_size: 9_900_000_000,
			raw_files: 12,
			zstd_files: 403,
			control: null,
		},
		{
			kind: "addon",
			program_id: null,
			addon_id: "0100aaaa00bbb001",
			version: 0,
			display_version: null,
			name: null,
			publisher: null,
			file_count: 9,
			logical_size: 120_000_000,
			raw_files: 1,
			zstd_files: 8,
			control: null,
		},
	],
	icon: null,
	display: { title: "Sample Switch Title", publisher: "Sample Publisher", description: null, icon: null, background: null },
};

const NXAR_INFO = {
	kind: "nxar",
	platform: "Switch 2",
	file_size: 6_300_000_000,
	apps: [
		{
			id: "0400AAAA00BBB000",
			platform: "Switch 2",
			title: "Sample Switch 2 Title",
			publisher: "Sample Publisher",
			control: NX_CONTROL,
		},
	],
	snapshots: [
		{
			kind: "base",
			app_id: "0400AAAA00BBB000",
			program_id: "0400AAAA00BBB000",
			addon_id: null,
			version: 0,
			display_version: "1.0.0",
			file_count: 530,
			logical_size: 14_000_000_000,
			storage: "tree",
		},
		{
			kind: "dlc",
			app_id: "0400AAAA00BBB000",
			program_id: null,
			addon_id: "0400aaaa00bbb001",
			version: 0,
			display_version: null,
			file_count: 20,
			logical_size: 300_000_000,
			storage: "tree",
		},
	],
	icon: null,
	display: { title: "Sample Switch 2 Title", publisher: "Sample Publisher", description: null, icon: null, background: null },
};

const DISC_INFO = {
	kind: "disc",
	format: "CUE/BIN",
	tracks: [
		{ number: 1, mode: "MODE1/2352", sector_size: 2352, sectors: 300_000, file: "Sample Disc (Track 1).bin" },
		{ number: 2, mode: "AUDIO", sector_size: 2352, sectors: 20_000, file: "Sample Disc (Track 2).bin" },
	],
	physical_bytes: 752_640_000,
	volume: {
		system_id: "WIN32",
		volume_id: "SAMPLE_DISC",
		publisher: null,
		application_id: null,
		creation_date: "1998-11-20 12:00:00",
		volume_sectors: 300_000,
	},
	display: { title: null, publisher: null, description: null, icon: null, background: null },
};

const PLAYLIST_INFO = {
	kind: "playlist",
	entries: [
		{
			path: "Sample Game (Disc 1).cue",
			info: {
				kind: "psx",
				console: "PS1",
				media: "CD",
				boot_executable: "cdrom:\\SLUS_000.01;1",
				title_id: "SLUS-00001",
				volume_id: "SAMPLE_DISC_1",
				version: null,
				region: "NTSC-U",
				total_sectors: 300_000,
				size_bytes: 614_400_000,
			},
			error: null,
		},
		{ path: "Sample Game (Disc 2).cue", info: null, error: "cannot read Sample Game (Disc 2).bin" },
	],
	truncated: false,
	display: { title: null, publisher: null, description: null, icon: null, background: null },
};

const NX_RAW_INFO = {
	kind: "nx_raw",
	platform: "Switch 1",
	physical_bytes: 9_900_000_000,
	packages: [
		{
			kind: "base",
			program_id: "0100AAAA00BBB000",
			addon_id: null,
			version: 0,
			display_version: "1.0.0",
			name: "Sample Switch Title",
			publisher: "Sample Publisher",
			file_count: 412,
			logical_size: 9_600_000_000,
			raw_files: 412,
			zstd_files: 0,
			control: NX_CONTROL,
		},
		{
			kind: "update",
			program_id: "0100AAAA00BBB000",
			addon_id: null,
			version: 65536,
			display_version: "1.1.0",
			name: "Sample Switch Title",
			publisher: "Sample Publisher",
			file_count: 30,
			logical_size: 300_000_000,
			raw_files: 30,
			zstd_files: 0,
			control: NX_CONTROL,
		},
	],
	icon: null,
	display: { title: "Sample Switch Title", publisher: "Sample Publisher", description: null, icon: null, background: null },
};

const WAD_INFO = {
	kind: "wad",
	physical_bytes: 12_582_976,
	container: "WAD",
	title_id: "0001000152414241",
	title_version: 513,
	system_version: 0x0000000100000023,
	ios_slot: 35,
	region: "USA",
	common_key_index: 0,
	contents: [
		{ content_id: "00000000", index: 0, content_type: 1, size: 196_608 },
		{ content_id: "00000001", index: 1, content_type: 1, size: 12_288_000 },
	],
	imet_names: { entries: [["english", "Sample Wii Channel"]] },
	image: null,
	missing_key: null,
	display: { title: "Sample Wii Channel", publisher: null, description: null, icon: null, background: null },
};

const INFO_SAMPLES: Record<string, unknown> = {
	nx: NX_INFO,
	nx_firmware: NX_FIRMWARE_INFO,
	nup: NUP_INFO,
	nxar: NXAR_INFO,
	nx_raw: NX_RAW_INFO,
	ctr: CTR_INFO,
	"ctr-bundle": CTR_BUNDLE_INFO,
	dol: DOL_INFO,
	rvl: RVL_INFO,
	wad: WAD_INFO,
	wup: WUP_INFO,
	chd: CHD_INFO,
	cso: CSO_INFO,
	xbox: XBOX_INFO,
	xenon: XENON_INFO,
	x1z: X1Z_INFO,
	x1z_folder: X1Z_FOLDER_INFO,
	xbox_folder: XBOX_FOLDER_INFO,
	god: GOD_INFO,
	ntr: NTR_INFO,
	retro: RETRO_INFO,
	pbp: PBP_INFO,
	vpk: VPK_INFO,
	pkg: PKG_INFO,
	ps3_folder: PS3_FOLDER_INFO,
	ps3_zar: { ...PS3_FOLDER_INFO, source: "zar", size_bytes: 9_800_000_000 },
	ps4_pkg: PS4_PKG_INFO,
	ps4_folder: { ...PS4_FILES_INFO, source: "folder" },
	ps4_zar: { ...PS4_FILES_INFO, source: "zar" },
	ps5_pkg: PS5_PKG_INFO,
	ps5_folder: { ...PS5_FILES_INFO, source: "folder" },
	ps5_zar: { ...PS5_FILES_INFO, source: "zar" },
	disc: DISC_INFO,
	playlist: PLAYLIST_INFO,
};

const PS3_TITLE = /^B[CL][A-Z]{2}\d{5}/i;
const PS4_TITLE = /^CUSA\d{5}/i;
const PS5_TITLE = /^PPSA\d{5}/i;

function infoKindFor(path: string): string {
	if (baseName(path).toLowerCase().includes("firmware")) return "nx_firmware";
	if (/\braw\b/i.test(baseName(path))) return "nx_raw";
	const e = extOf(path);
	// PS3, PS4 and PS5 titles are named after their title ID in the docs examples.
	if (PS3_TITLE.test(baseName(path))) return e === "zar" ? "ps3_zar" : "ps3_folder";
	if (PS4_TITLE.test(baseName(path))) return e === "zar" ? "ps4_zar" : e === "pkg" ? "ps4_pkg" : "ps4_folder";
	if (PS5_TITLE.test(baseName(path))) return e === "zar" ? "ps5_zar" : e === "pkg" ? "ps5_pkg" : "ps5_folder";
	if (["nsp", "xci", "nsz", "xcz"].includes(e)) return "nx";
	if (e === "nup") return "nup";
	if (e === "nx") return "nxar";
	if (["bcia", "bcci", "bcxi"].includes(e)) return "ctr-bundle";
	if (["cia", "3ds", "cci", "cxi", "ncch", "3dsx", "zcia", "zcci", "zcxi", "z3dsx"].includes(e)) return "ctr";
	if (["gcm", "gcz"].includes(e)) return "dol";
	if (["wbfs", "wia"].includes(e)) return "rvl";
	if (e === "wad") return "wad";
	if (["wud", "wux"].includes(e)) return "wup";
	if (["chd"].includes(e)) return "chd";
	if (["cso", "zso", "dax"].includes(e)) return "cso";
	if (["xiso"].includes(e)) return "xbox";
	if (["zar"].includes(e)) return "xenon";
	if (e === "x1z") return "x1z";
	// A dump folder named by its package full name.
	if (/_(x64|neutral)__[a-z0-9]{13}$/i.test(baseName(path))) return "x1z_folder";
	// A GoD title folder, its 00007000 folder and its header are all named by 8 hex digits.
	if (/^[0-9a-f]{8}$/i.test(baseName(path))) return "god";
	// What `xenon extract` writes in the docs example.
	if (baseName(path).toLowerCase().endsWith("_files")) return "xbox_folder";
	if (["nds", "dsi"].includes(e)) return "ntr";
	if (["pbp"].includes(e)) return "pbp";
	if (["vpk"].includes(e)) return "vpk";
	if (["pkg"].includes(e)) return "pkg";
	if (["cue", "iso"].includes(e)) return "disc";
	if (e === "m3u") return "playlist";
	if (
		[
			"nes", "sfc", "smc", "z64", "n64", "v64", "gb", "gbc", "gba", "md", "gen", "smd", "32x", "sms", "gg", "vb", "ws",
			"wsc", "ngp", "ngc", "lnx", "lyx", "a78", "fds", "gdi",
		].includes(e)
	)
		return "retro";
	return "nx";
}

// --- verify samples (one variant per call, mixed pass/fail), keyed by console ---

function verifyResult(console: string): unknown {
	const pass = nextIsPass(console);
	switch (console) {
		case "ctr":
			return pass
				? { format: "Cia", legitimacy: "Legitimate", content_hashes_valid: true, title_id: "0004000000123400", details: ["Signature: valid", "Ticket: present"] }
				: { format: "Cia", legitimacy: "Illegitimate", content_hashes_valid: false, title_id: "0004000000123400", details: ["Signature: INVALID", "Content hash mismatch at index 2"] };
		case "dol":
			return pass
				? { ok: true, rvz_structure: { file_head_hash_ok: true, disc_hash_ok: true, part_hash_ok: null, disc_type: 1, iso_size: 1459970432, n_part: 1 }, disc_sha1: HEX40, structural: { notes: [] } }
				: { ok: false, rvz_structure: { file_head_hash_ok: true, disc_hash_ok: false, part_hash_ok: null, disc_type: 1, iso_size: 1459970432, n_part: 1 }, disc_sha1: HEX40, structural: { notes: ["Block 42 checksum mismatch"] } };
		case "rvl":
			return pass
				? { ok: true, rvz_structure: { file_head_hash_ok: true, disc_hash_ok: true, part_hash_ok: true, disc_type: 2, iso_size: 4699979776, n_part: 2 }, partitions: [{ ok: true, mismatched_clusters: 0, offset: 0, note: null }] }
				: { ok: false, rvz_structure: { file_head_hash_ok: true, disc_hash_ok: true, part_hash_ok: false, disc_type: 2, iso_size: 4699979776, n_part: 2 }, partitions: [{ ok: false, mismatched_clusters: 12, offset: 0x100000, note: null }] };
		case "wup":
			return pass
				? { ok: true, kind: "NUS", titles: [{ title_id_hex: "0005000010112200", ok: true, verified_content: 5, mismatched_content: 0, skipped_content: 0 }] }
				: { ok: false, kind: "NUS", titles: [{ title_id_hex: "0005000010112200", ok: false, verified_content: 3, mismatched_content: 2, skipped_content: 0 }] };
		case "nx":
			return pass
				? { ok: true, kind: "NSP", ncas: [{ ok: true, name: "program.nca", partition: null, mismatched_sections: 0 }] }
				: { ok: false, kind: "NSP", ncas: [{ ok: false, name: "program.nca", partition: null, mismatched_sections: 1 }] };
		case "nx2":
			return pass
				? { ok: true, kind: "Nup", ncas: [] }
				: { ok: false, kind: "Nup", ncas: [{ ok: false, name: "base/romfs/data.bin: hash mismatch", partition: "package 0", mismatched_sections: 1 }] };
		case "cso":
			return pass ? { ok: true, mismatches: 0 } : { ok: false, mismatches: 3 };
		case "ps3":
		case "ps4":
		case "ps5":
		case "xenon":
			return { blocks: 28_100, logical_bytes: 7_200_000_000, hash_ok: pass };
		case "x1z":
			// The runner fails a damaged file instead of returning a result.
			if (!pass) throw new Error("mock failure: Racer.exe does not match its stored hash");
			return { files: 1_240, blocks: 320_000, logical_bytes: 42_000_000_000, content_id: HEX64 };
		default:
			return { ok: pass };
	}
}

// --- DAT samples ---

type ScanRow = {
	path: string;
	status: string;
	game_name: string | null;
	game_id: string | null;
	match_algo: string | null;
	canonical_stem: string | null;
	error: string | null;
};

const BLANK_ROW = { game_name: null, game_id: null, match_algo: null, canonical_stem: null, error: null };

// A folder whose path mentions "cdn" mimics a title-server layout: hundreds of
// small identically named content files under per-title directories.
function scanFixture(dir: string): ScanRow[] {
	if (!/cdn/i.test(dir)) {
		return [
			{ ...BLANK_ROW, path: `${dir}/title-a.chd`, status: "matched", game_name: "Sample Title A", game_id: "g-1", match_algo: "crc32" },
			{ ...BLANK_ROW, path: `${dir}/title-b.chd`, status: "misnamed", game_name: "Sample Title B", game_id: "g-2", match_algo: "crc32", canonical_stem: "Sample Title B (USA)" },
			{ ...BLANK_ROW, path: `${dir}/title-c.iso`, status: "hint", game_name: "Sample Title C", game_id: "g-3" },
			{ ...BLANK_ROW, path: `${dir}/title-d.bin`, status: "unknown" },
			{ ...BLANK_ROW, path: `${dir}/notes.txt`, status: "unsupported" },
			{ ...BLANK_ROW, path: `${dir}/title-e.chd`, status: "failed", error: "Hash read error" },
		];
	}
	const rows: ScanRow[] = [];
	for (let t = 0; t < 40; t++) {
		const title = `${dir}/000400000${(0x1000 + t * 0x100).toString(16)}`;
		rows.push(
			{ ...BLANK_ROW, path: `${title}/tmd`, status: "unsupported" },
			{ ...BLANK_ROW, path: `${title}/cetk`, status: "unsupported" },
		);
		for (let c = 0; c < 8; c++) {
			const path = `${title}/${c.toString(16).padStart(8, "0")}`;
			if (c === 0)
				rows.push({ ...BLANK_ROW, path, status: "matched", game_name: `Sample Title ${t + 1}`, game_id: `g-${t + 1}`, match_algo: "crc32" });
			else if (c === 7 && t % 5 === 0) rows.push({ ...BLANK_ROW, path, status: "failed", error: "Hash read error" });
			else rows.push({ ...BLANK_ROW, path, status: "unknown" });
		}
	}
	return rows;
}

// Mirrors the real scan's progress protocol: an outer file counter on the
// progress key, per-file bytes on `<progressKey>-file`, and zero-total starts
// for the indeterminate network phases.
async function datScan(taskId: string, progressKey: string, dir: string): Promise<unknown> {
	const rows = scanFixture(dir);
	const many = rows.length > 20;
	const progress = (task_id: string, kind: string, total: number, current: number, message = "") =>
		emit("progress", { task_id, kind, total, current, message });
	const checkCancel = () => {
		if (cancelled.has(taskId)) {
			cancelled.delete(taskId);
			throw "operation cancelled";
		}
	};
	const row = (r: ScanRow) => emit(`${progressKey}-row`, { kind: "dat_scan", ...r });
	cancelled.delete(taskId);
	progress(progressKey, "phase", 0, 0, "Collecting files");
	await delay(400);
	progress(progressKey, "start", rows.length, 0, "Hashing files");
	for (let i = 0; i < rows.length; i++) {
		const r = rows[i]!;
		const size = many ? 16_384 : 700_000_000;
		const steps = many ? 1 : 4;
		progress(`${progressKey}-file`, "start", size, 0, `Hashing ${baseName(r.path)}`);
		for (let s = 1; s <= steps; s++) {
			await delay(many ? 12 : 60);
			checkCancel();
			progress(`${progressKey}-file`, "inc", 0, (size / steps) * s);
		}
		progress(`${progressKey}-file`, "finish", 0, 0);
		const settled = r.status === "unsupported" || r.status === "failed";
		row(settled ? r : { ...r, ...BLANK_ROW, status: "pending" });
		progress(progressKey, "inc", 0, i + 1);
	}
	progress(progressKey, "start", 0, 0, `Matching ${rows.length} files`);
	await delay(many ? 1500 : 600);
	checkCancel();
	for (const r of rows) row(r);
	progress(progressKey, "finish", 0, 0);
	const tally = (status: string) => rows.filter((r) => r.status === status).length;
	return {
		matched: tally("matched"),
		misnamed: tally("misnamed"),
		hint: tally("hint"),
		unknown: tally("unknown"),
		unsupported: tally("unsupported"),
		failed: tally("failed"),
		rows,
	};
}

// Streams one row per unit on `<progressKey>-row`, driving the progress bar
// alongside it, the way the runner streams a directory job.
async function streamRows<T>(
	taskId: string,
	progressKey: string,
	rows: T[],
	toRow: (row: T) => unknown,
): Promise<void> {
	cancelled.delete(taskId);
	emit("progress", { task_id: progressKey, kind: "start", total: rows.length, current: 0, message: "" });
	for (let i = 0; i < rows.length; i++) {
		await delay(220);
		if (cancelled.has(taskId)) {
			cancelled.delete(taskId);
			throw "operation cancelled";
		}
		emit(`${progressKey}-row`, toRow(rows[i]!));
		emit("progress", { task_id: progressKey, kind: "inc", total: rows.length, current: i + 1, message: "" });
	}
	emit("progress", { task_id: progressKey, kind: "finish", total: rows.length, current: rows.length, message: "" });
}

function datMatch(path: string): Record<string, unknown> {
	const pass = nextIsPass("dat.verify");
	return {
		kind: "verify",
		path,
		verdict: pass ? "verified" : "failed",
		match_algo: "sha1",
		game_name: "Sample Title",
		platform: "Sample Platform",
		signature_group: null,
		dat_file: "Sample - Games.dat",
		dat_file_id: "1",
		dat_version: "2024-01",
		external_ids: [],
		tracks: [],
		size_bytes: 734_003_200,
		match: null,
		error: pass ? null : "Full hash does not match the database entry.",
	};
}

// A directory input settles as one DatVerifyData, streaming a row per unit as
// it goes; a file input as the single DatMatchData, exactly as the runner
// returns them.
async function datVerify(taskId: string, progressKey: string, input: string): Promise<unknown> {
	if (extOf(input)) {
		await fakeProgress(taskId, progressKey, 900);
		return datMatch(input);
	}
	const rows = [datMatch(`${input}/title-a.chd`), datMatch(`${input}/title-b.chd`)];
	await streamRows(taskId, progressKey, rows, (row) => ({ kind: "dat_match", ...row }));
	const failed = rows.filter((r) => r.verdict === "failed").length;
	return { verified: rows.length - failed, hint: 0, unknown: 0, unsupported: 0, failed, rows };
}

function datRename(dir: string, dry: boolean): unknown {
	const rows = [
		{ from: `${dir}/title-a.chd`, to: `${dir}/Sample Title A (USA).chd`, action: dry ? "would_rename" : "renamed", detail: null },
		{ from: `${dir}/title-b.chd`, to: `${dir}/Sample Title B (USA).chd`, action: dry ? "would_rename" : "renamed", detail: null },
		{ from: `${dir}/Sample Title C (USA).chd`, to: null, action: "already_canonical", detail: null },
		{ from: `${dir}/unmatched.bin`, to: null, action: "skip_unmatched", detail: "No DAT match" },
	];
	return { rows, dry_run: dry, renamed: 2, skipped: 2, failed: 0 };
}

// --- organize samples ---

// One organized library: conversions, a zip, a copy, one skip and one failure
// so every status chip has something to show.
async function organizeRun(taskId: string, progressKey: string, input: string): Promise<unknown> {
	const out = "~/roms/organized";
	const unit = (
		input: string,
		output: string | null,
		label: string | null,
		action: string,
		status: string,
		detail: string | null,
	) => ({
		input,
		output,
		console: label,
		action,
		status,
		detail,
		planned: false,
		input_bytes: 734_003_200,
		output_bytes: status === "ok" ? 366_000_000 : 0,
		elapsed_ms: 1_250,
	});
	const rows = [
		unit(`${input}/Zelda Four Swords.gcm`, `${out}/GameCube/Zelda Four Swords.rvz`, "GameCube", "dol.compress", "ok", null),
		unit(`${input}/Panzer Dragoon.cue`, `${out}/Saturn/Panzer Dragoon.chd`, "Saturn", "chd.compress", "ok", null),
		unit(`${input}/Pokemon Emerald.gba`, `${out}/Game Boy Advance/Pokemon Emerald.zip`, "Game Boy Advance", "zip", "ok", null),
		unit(`${input}/Sample Game.rvz`, `${out}/GameCube/Sample Game.rvz`, "GameCube", "copy", "ok", null),
		unit(`${input}/Nintendo - Game Boy Advance/1G1R - No-Intro (2026-10-02)/Pokemon - Emerald Version (USA, Europe) (Rev 1).gba`, `${out}/Game Boy Advance/Pokemon - Emerald Version (USA, Europe) (Rev 1).zip`, "Game Boy Advance", "zip", "ok", null),
		unit(`${input}/readme.txt`, null, null, "skip", "skipped", "unrecognized"),
		unit(`${input}/Already In Place.chd`, `${out}/PS1/Already In Place.chd`, "PS1", "copy", "skipped", "already in place"),
		unit(`${input}/Broken Disc.iso`, null, "PS2", "chd.compress", "failed", "Disc read error"),
		// The runner reports each playlist as a row keyed by its folder; `playlists` is the summary list.
		unit(`${out}/Saturn`, `${out}/Saturn/Panzer Dragoon.m3u`, null, "playlist", "ok", null),
	];
	await streamRows(taskId, progressKey, rows, (row) => ({ kind: "organize", ...row }));
	return {
		rows,
		dry_run: false,
		ok: rows.filter((r) => r.status === "ok").length,
		skipped: rows.filter((r) => r.status === "skipped").length,
		failed: rows.filter((r) => r.status === "failed").length,
		playlists: [
			{
				base_title: "Panzer Dragoon",
				output: `${out}/Saturn/Panzer Dragoon.m3u`,
				contents: "Panzer Dragoon.chd",
				disc_count: 1,
				has_duplicate_numbers: false,
			},
		],
	};
}

// One file's digests, holding only the algorithms the request asked for.
function hashDigests(algo: string): Record<string, unknown> {
	const values: Record<string, string> = {
		crc32: "1a2b3c4d",
		md5: "d41d8cd98f00b204e9800998ecf8427e",
		sha1: HEX40,
		sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
	};
	const asked = (algo || "crc32,sha1").split(",");
	const digests: Record<string, unknown> = { size_bytes: 12_400_000_000 };
	for (const name of asked) if (values[name]) digests[name] = values[name];
	return digests;
}

// --- dry-run samples ---

// Folder, source extension, result extension, action and titles per console.
const PLAN_LIBRARY: [string, string, string, string, string[]][] = [
	["3ds", "cci", "zcci", "Decrypt and compress to .zcci", [
		"Animal Crossing - New Leaf (USA)", "Fire Emblem - Awakening (USA)", "Kid Icarus - Uprising (Europe) (En,Fr,De,Es,It)",
		"Luigi's Mansion - Dark Moon (Europe) (En,Fr,De,Es,It)", "Mario Kart 7 (USA) (Rev 1)", "Metroid - Samus Returns (World)",
		"Monster Hunter 4 Ultimate (USA) (En,Fr,Es)", "Pokemon X (World) (En,Ja,Fr,De,Es,It,Ko)", "Super Mario 3D Land (USA)",
		"The Legend of Zelda - A Link Between Worlds (USA)", "Xenoblade Chronicles 3D (USA)",
	]],
	["gc", "iso", "rvz", "Compress to .rvz", [
		"F-Zero GX (USA)", "Luigi's Mansion (USA)", "Metroid Prime (USA) (Rev 2)", "Paper Mario - The Thousand-Year Door (USA)",
		"Pikmin 2 (USA)", "Resident Evil 4 (USA) (Disc 1)", "Resident Evil 4 (USA) (Disc 2)", "Soulcalibur II (USA)",
		"Super Mario Sunshine (USA)", "Super Smash Bros. Melee (USA) (En,Ja) (Rev 2)", "The Legend of Zelda - The Wind Waker (USA)",
	]],
	["gba", "gba", "zip", "Zip", [
		"Advance Wars 2 - Black Hole Rising (USA, Australia)", "Castlevania - Aria of Sorrow (USA)", "Golden Sun (USA, Europe)",
		"Kirby & The Amazing Mirror (USA)", "Mario & Luigi - Superstar Saga (USA, Australia)", "Metroid Fusion (USA)",
		"Pokemon - Emerald Version (USA, Europe)", "Super Mario Advance 4 - Super Mario Bros. 3 (USA, Australia) (Rev 1)",
		"The Legend of Zelda - The Minish Cap (USA)", "WarioWare, Inc. - Mega Microgames! (USA)", "Wario Land 4 (USA, Europe)",
	]],
	["psx", "cue", "chd", "Compress to .chd", [
		"Castlevania - Symphony of the Night (USA)", "Chrono Cross (USA) (Disc 1)", "Crash Bandicoot - Warped (USA)",
		"Final Fantasy VII (USA) (Disc 1)", "Final Fantasy VII (USA) (Disc 2)", "Final Fantasy VII (USA) (Disc 3)",
		"Metal Gear Solid (USA) (Disc 1) (Rev 1)", "Silent Hill (USA)", "Spyro - Year of the Dragon (USA) (Rev 1)",
		"Tekken 3 (USA)", "Vagrant Story (USA)",
	]],
	["wiiu", "wua", "wua", "Copy", [
		"Bayonetta 2 (USA) (En,Fr,Es)", "Donkey Kong Country - Tropical Freeze (USA) (En,Fr,Es)",
		"Pikmin 3 (USA) (En,Fr,Es)", "Splatoon (USA) (En,Fr,Es)", "Super Mario 3D World (USA) (En,Fr,Es)",
		"The Legend of Zelda - Breath of the Wild (USA) (En,Fr,Es)", "Xenoblade Chronicles X (USA) (En,Fr,Es)",
	]],
];

function organizePlan(input: string, out: string): PlanEntry[] {
	const entry = (
		status: PlanStatus,
		label: string,
		source: string,
		output: string | null,
		note: string | null = null,
		files: number | null = null,
	): PlanEntry => ({ status, label, source: `${input}/${source}`, files, output: output && `${out}/${output}`, note });
	const games = PLAN_LIBRARY.flatMap(([folder, from, to, label, titles]) =>
		titles.map((title) => entry("write", label, `${folder}/${title}.${from}`, `${folder}/${title}.${to}`)),
	);
	const bundle = "3ds/Super Smash Bros. for Nintendo 3DS (USA).bcci";
	return [
		...games,
		entry(
			"write",
			"Convert CDN files to .zcia",
			"3ds/0004000000125600",
			"3ds/0004000000125600 The Legend of Zelda - Majora's Mask 3D (CTR-P-AJRP) (v0.0.0) (E).legit.decrypted.zcia",
			"3 files are not needed and stay where they are",
			12,
		),
		entry(
			"write",
			"Convert CDN files to .zcia",
			"3ds/00040000000EE000",
			"3ds/00040000000EE000 Super Mario Maker for Nintendo 3DS (CTR-P-AJHE) (v0.0.0) (U).legit.decrypted.zcia",
			null,
			9,
		),
		entry("skip", "Extracted game folder", "wiiu/Mario Kart 8 (USA) [AMKE01]", null, "Organize does not convert extracted games", 1834),
		entry("skip", "Duplicate", "gc/Metroid Prime (USA) (Rev 2) copy.iso", null, "Same game as Metroid Prime (USA) (Rev 2).iso"),
		entry("skip", "Duplicate", "gba/metroid_fusion.gba", null, "Same game as Metroid Fusion (USA).gba"),
		entry("skip", "Already there", "psx/Ridge Racer Type 4 (USA).chd", "psx/Ridge Racer Type 4 (USA).chd"),
		entry("skip", "Already there", "gc/Star Fox Adventures (USA).rvz", "gc/Star Fox Adventures (USA).rvz"),
		entry("skip", "Not recognized", "readme.txt", null),
		entry("skip", "Not recognized", "gba/saves/backup.sav", null),
		entry("attention", "Compress to .rvz", "gc/Mario Kart - Double Dash!! (USA).iso", "gc/Mario Kart - Double Dash!! (USA).rvz", "Replaces the existing file"),
		entry("attention", "Fails", "psx/Gran Turismo 2 (USA) (Disc 1).cue", null, "Cannot read Gran Turismo 2 (USA) (Disc 1).bin"),
		entry("write", "Bundle to .bcci", "3ds/Super Smash Bros. for Nintendo 3DS (USA).cci", bundle),
		entry("write", "Bundle to .bcci", "3ds/Super Smash Bros. for Nintendo 3DS (USA) (Update).cia", bundle),
		entry("write", "Bundle to .bcci", "3ds/Super Smash Bros. for Nintendo 3DS (USA) (DLC).cia", bundle),
		entry("write", "Playlist", "psx", "psx/Final Fantasy VII (USA).m3u", "Lists 3 discs"),
	];
}

async function organizeDryRun(taskId: string, progressKey: string, entries: PlanEntry[]): Promise<void> {
	const total = entries.length;
	const progress = (kind: string, current: number, message = "") =>
		emit("progress", { task_id: progressKey, kind, total, current, message });
	const step = async (ms: number) => {
		await delay(ms);
		if (cancelled.has(taskId)) {
			cancelled.delete(taskId);
			throw "operation cancelled";
		}
	};
	cancelled.delete(taskId);
	progress("start", 0, "Reading games");
	for (let i = 1; i <= total; i++) {
		await step(2400 / total);
		progress("inc", i);
	}
	progress("phase", total, "Checking the output folder");
	await step(600);
	progress("finish", total);
}

const PLAN_VERBS: Record<string, string> = {
	cdn_to_cia: "Convert CDN files",
	gba_to_cia: "Convert to a Virtual Console title",
};

// Every op but organize plans one result from its first input.
async function dryRun(op: string, a: Record<string, unknown>): Promise<RunOutcome> {
	const options = (a.options ?? {}) as Record<string, unknown>;
	const inputs = Array.isArray(options.inputs) ? options.inputs.map((i) => String(i?.path ?? i)) : [];
	const source = String(a.input ?? inputs[0] ?? FAKE_LIB);
	maybeFail({ input: [source, ...inputs].join("\n") });
	const taskId = String(a.taskId);
	const progressKey = String(a.progressKey);
	const outDir = options.output_dir ? String(options.output_dir) : "";
	let entries: PlanEntry[];
	if (op === "organize") {
		entries = organizePlan(source, outDir || "~/roms/organized");
		await organizeDryRun(taskId, progressKey, entries);
	} else {
		await fakeProgress(taskId, progressKey, 700, 10, "Reading the input");
		const stem = source.replace(/\.[^./\\]*$/, "");
		const output = String(a.output ?? `${outDir ? `${outDir}/${baseName(stem)}` : stem}_converted`);
		const name = op.slice(op.lastIndexOf(".") + 1);
		const verb = PLAN_VERBS[name] ?? `${name.charAt(0).toUpperCase()}${name.slice(1).replace(/_/g, " ")}`;
		const ext = extOf(output);
		entries = [
			{
				status: "write",
				label: ext ? `${verb} to .${ext}` : verb,
				source,
				files: name === "cdn_to_cia" ? 12 : null,
				output,
				note: null,
			},
		];
	}
	return { ...runOutcome(), message: "Dry run planned.", comparison: null, entries };
}

// --- handler table ---

type Handler = (args: Record<string, unknown>) => Promise<unknown>;

export const handlers: Record<string, Handler> = {
	app_display_version: async () => "1.4.0",
	cmd_update_check: async () => null,
	cmd_update_install: async () => null,
	cmd_install_source: async () => null,
	cmd_nx_keys_resolve: async (a) => (a.keys ? String(a.keys) : "~/.switch/prod.keys"),
	cmd_config_path: async () => "~/.config/rom-converto/rom-converto.toml",
	cmd_load_config: async () => ({
		presets: {
			"archive-max": { chd: { hunk_size: null, on_conflict: "overwrite", output_dir: "~/roms/chd", report: false } },
			"switch-fast": { nx: { level: 12, mode: "solid", on_conflict: "overwrite" } },
		},
		dat: { input_checksum_min: null, input_checksum_max: null },
	}),
	cmd_save_preset: async () => null,
	cmd_delete_preset: async () => null,
	cmd_save_icon: async () => null,
	cmd_write_report: async () => null,
	cmd_file_size: async (a) => {
		// Only a PS3, PS4 or PS5 title folder holds the files its page looks for.
		const path = String(a.path ?? "");
		for (const [marker, title] of [["/PS3_DISC.SFB", PS3_TITLE], ["/sce_sys/param.sfo", PS4_TITLE], ["/eboot.bin", PS5_TITLE], ["/sce_sys/param.json", PS5_TITLE]] as const) {
			if (path.endsWith(marker) && !title.test(baseName(path.slice(0, -marker.length)))) return 0;
		}
		return 12_400_000_000;
	},
	cmd_scan_dir: async (a) => {
		const dir = typeof a.dir === "string" ? a.dir : FAKE_DIR;
		// A file, which the Tauri command rejects. A folder name may hold a dot ("Game v1.0").
		if (FILE_EXTS.has(extOf(dir))) throw new Error(`${dir} is not a directory`);
		// An empty extension list matches nothing, as the Tauri command does,
		// so folder-input ops (dat, organize) stage the directory itself.
		if (Array.isArray(a.exts) && a.exts.length === 0) return [];
		// What the PS3 page looks for in a folder of games.
		if (Array.isArray(a.exts) && a.exts.includes("sfb")) return [1, 2].map((n) => `${dir}/BLES0000${n}/PS3_DISC.SFB`);
		// What the PS5 page looks for in a folder of games.
		if (Array.isArray(a.exts) && a.exts.includes("bin")) return [1, 2].map((n) => `${dir}/PPSA0000${n}/eboot.bin`);
		// Two files sit in subfolders so Merge Switch game folders has games to stage.
		return [`${dir}/a.nsp`, `${dir}/Game A/b.nsp`, `${dir}/Game B/c.nsp`];
	},
	cmd_cancel: async (a) => {
		if (typeof a.taskId === "string") cancelled.add(a.taskId);
		return null;
	},

	cmd_read_info: async (a) => {
		const path = typeof a.input === "string" ? a.input : `${FAKE_DIR}/sample.nsp`;
		// An archive is read through the member info picks, which it names.
		const archive = ["zip", "7z", "rar", "tar", "tgz", "gz"].includes(extOf(path))
			? { archive_member: { name: "Game.nsp", candidates: 2 } }
			: {};
		return JSON.stringify({ ...(INFO_SAMPLES[infoKindFor(path)] as object), ...archive });
	},

	cmd_run: async (a) => runRun(a),
};

// The unified runner shim. The request is flattened so the fallbacks below read
// the same flat payload the per-op mocks always did.
async function runRun(a: Record<string, unknown>): Promise<unknown> {
	const req = (a.request ?? {}) as Record<string, unknown>;
	const op = String(req.operation ?? "");
	const taskId = typeof a.taskId === "string" ? a.taskId : op;
	const progressKey = typeof a.progressKey === "string" ? a.progressKey : taskId;
	const flat = { ...req, taskId, progressKey };
	if (op.startsWith("dat.")) {
		maybeFail(flat);
		const input = String(req.input ?? FAKE_LIB);
		if (op === "dat.scan") {
			return { ...runOutcome(), comparison: null, data: await datScan(taskId, progressKey, input) };
		}
		if (op === "dat.verify") {
			return { ...runOutcome(), comparison: null, data: await datVerify(taskId, progressKey, input) };
		}
		await fakeProgress(taskId, progressKey, 600);
		return { ...runOutcome(), comparison: null, data: datRename(input, req.dry_run !== false) };
	}
	if (req.dry_run === true) return dryRun(op, flat);
	if (op === "organize") {
		maybeFail(flat);
		const input = String(req.input ?? FAKE_LIB);
		return { ...runOutcome(), comparison: null, data: await organizeRun(taskId, progressKey, input) };
	}
	if (op.endsWith(".verify")) {
		maybeFail(flat);
		await fakeProgress(taskId, progressKey, 900);
		return { ...runOutcome(), comparison: null, data: verifyResult(op.split(".")[0]!) };
	}
	if (op === "hash") {
		maybeFail(flat);
		const options = (req.options ?? {}) as Record<string, unknown>;
		await fakeProgress(taskId, progressKey, 600);
		const digests = hashDigests(String(options.algo ?? ""));
		const input = String(req.input ?? `${FAKE_DIR}/sample.nsp`);
		const data = options.recursive
			? [
					{ path: `${input}/a.nsp`, digests },
					{ path: `${input}/b.nsp`, digests },
				]
			: digests;
		return { ...runOutcome(), comparison: null, data };
	}
	return convertRun(flat);
}

// Convert-family fallback: emit fake progress on the job's key, then resolve a
// plausible RunOutcome so savings tally.
async function convertRun(a: Record<string, unknown>): Promise<RunOutcome> {
	maybeFail(a);
	if (typeof a.taskId === "string") {
		await fakeProgress(a.taskId, typeof a.progressKey === "string" ? a.progressKey : a.taskId);
	}
	return runOutcome();
}

export async function invoke<T = unknown>(cmd: string, args?: InvokeArgs): Promise<T> {
	const a = (args ?? {}) as Record<string, unknown>;
	const handler = handlers[cmd];
	if (handler) return handler(a) as Promise<T>;
	return convertRun(a) as Promise<T>;
}

export function listen<T>(event: string, handler: EventCallback<T>): Promise<UnlistenFn> {
	const set = listeners.get(event) ?? new Set<Listener>();
	set.add(handler as Listener);
	listeners.set(event, set);
	return Promise.resolve(() => {
		set.delete(handler as Listener);
	});
}

export function open(options?: OpenDialogOptions): Promise<string | string[] | null> {
	// One-shot path override so browser-driven tests can pick any fake file.
	const w = globalThis as Record<string, unknown>;
	if (typeof w.__mockOpenPath === "string") {
		const p = w.__mockOpenPath;
		w.__mockOpenPath = undefined;
		return Promise.resolve(options?.multiple === true ? [p] : p);
	}
	if (options?.directory === true) {
		return Promise.resolve(options?.multiple === true ? [FAKE_LIB] : FAKE_LIB);
	}
	const exts = options?.filters?.[0]?.extensions ?? [];
	const archive = new Set(["zip", "7z", "rar", "tar", "tgz", "gz"]);
	const ext = exts.find((e) => e !== "*" && !archive.has(e)) ?? "bin";
	const path = `${FAKE_DIR}/sample.${ext}`;
	return Promise.resolve(options?.multiple === true ? [path] : path);
}

export function save(options?: SaveDialogOptions): Promise<string | null> {
	if (options?.defaultPath) return Promise.resolve(options.defaultPath);
	const ext = options?.filters?.[0]?.extensions?.[0] ?? "bin";
	return Promise.resolve(`${FAKE_DIR}/out.${ext}`);
}
