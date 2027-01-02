import {
	commonOptions,
	deleteSourceField,
	directoryConflict,
	directoryOutputRows,
	recursiveFields,
	runArgs,
	runnerDerivedOutput,
	templateIsActive,
	templateRow,
	withTemplate,
	type OpDef,
	type OpStore,
} from "./types";
import {
	CHD_CODEC_OPTIONS,
	CHD_CODEC_PLACEHOLDER,
	CHD_DVD_CODEC_OPTIONS,
	CHD_DVD_ZSTD_HINT,
	CHD_LEVEL_HINT,
} from "./compress";
import { useChdMigrateStore } from "~/stores/chd-migrate";
import { useCtrConvertStore } from "~/stores/ctr-convert";
import { useCtrGbaToCiaStore } from "~/stores/ctr-gba-to-cia";
import { useCsoToChdStore } from "~/stores/cso-to-chd";
import { useChdToCsoStore } from "~/stores/chd-to-cso";
import { useCueConvertStore } from "~/stores/cue-convert";
import { useXboxConvertStore } from "~/stores/xbox-convert";
import { usePs4ToZarStore } from "~/stores/ps4-to-zar";
import { usePspToIsoStore } from "~/stores/psp-to-iso";
import { usePsxToPbpStore } from "~/stores/psx-to-pbp";
import { useXenonConvertStore } from "~/stores/xenon-convert";
import { useWupConvertStore } from "~/stores/wup-convert";
import { useDolConvertStore } from "~/stores/dol-convert";
import { useRvlConvertStore } from "~/stores/rvl-convert";
import { basename, deriveConvertedPath, deriveGbaCiaPath, deriveChdPath, deriveCsoPath, deriveDiscPath, deriveDiscIsoPath, deriveGodDir, derivePbpDir, deriveWupDiscPath, deriveXisoPath, deriveFolderZarPath, deriveZarPath, hasArchiveExt, withOutputDir } from "~/composables/useDerivedPath";

const ARCHIVE_EXTS = ["zip", "7z", "rar", "tar", "tgz", "gz"];
const IMAGE_FILTERS = [{ name: "PNG or JPEG", extensions: ["png", "jpg", "jpeg"] }];

function templateOutputRows(): OpDef["outputRows"] {
	return [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.outputDir || "",
			placeholder: "Same as source",
			value: (s) => s.outputDir,
			set: (s, v) => { s.outputDir = v; },
			tooltip: "Where converted files are written. Leave empty to write each output next to its source file.",
		},
		templateRow(),
	];
}

function templateOutputRowsWithReport(): OpDef["outputRows"] {
	return [
		...templateOutputRows(),
		{
			kind: "report",
			label: "Run report",
			display: (s) => (s.reportFile ? basename(s.reportFile) : ""),
			placeholder: "None",
			set: (s, v) => { s.reportFile = v; },
			tooltip:
				"Saves a summary of the run to this file when set. The format is chosen from the file extension (csv, json, html, or htm); any other extension defaults to json.",
		},
	];
}

const ctr: OpDef = {
	op: "convert",
	console: "ctr",
	opLabel: "Convert",
	storeId: "ctr-convert",
	useStore: useCtrConvertStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert CIA ↔ CCI",
	subtitle: "Converts between the installable CIA container and the raw CCI cart image.",
	dropText: "Drop .cia or .cci/.3ds files or folders",
	acceptedExts: ["cia", "3ds", "cci", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "3DS", extensions: ["cia", "3ds", "cci"] }],
	fields: [
		{
			kind: "kv",
			key: "direction",
			label: "Direction",
			display: () => "Automatic (CIA ↔ CCI)",
			tooltip:
				"Detected from the input file: a CIA converts to a 3DS/CCI cart image, while a 3DS or CCI file converts to a CIA.",
		},
		{
			kind: "toggle",
			key: "trim",
			label: "Trim 3DS output",
			tooltip:
				"Ends the 3DS/CCI image after the last partition instead of padding it with 0xFF to the next cartridge size, the same shape as a trimmed cart dump. Off by default to match a full dump. Ignored when converting to CIA.",
		},
		...recursiveFields(),
	],
	note: "Produces an unsigned CIA with a zero title key: works on CFW and emulators, not installable on stock hardware.",
	outputRows: templateOutputRows(),
	showVerify: true,
	verifyLabel: "Compute output hash",
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveConvertedPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveConvertedPath);
		return runArgs(
			"ctr.convert",
			item.path,
			derived.output,
			{
				trim: store.trim,
				...derived.options,
				...commonOptions(store),
			},
			false,
			taskId,
		);
	},
	chips: (store) => (store.trim ? "trim 3ds" : ""),
};

const gba: OpDef = {
	op: "convert",
	console: "gba",
	opLabel: "Convert",
	storeId: "ctr-gba-to-cia",
	useStore: useCtrGbaToCiaStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert GBA → 3DS CIA",
	subtitle: "Builds a Game Boy Advance title that installs to the 3DS HOME Menu and runs on the console's GBA hardware.",
	dropText: "Drop .gba files or folders",
	acceptedExts: ["gba", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "Game Boy Advance", extensions: ["gba"] }],
	fields: [
		{
			kind: "select",
			key: "saveType",
			label: "Save type",
			options: [
				{ label: "Automatic", value: "" },
				{ label: "None", value: "none" },
				{ label: "EEPROM 512 bytes", value: "eeprom-4k" },
				{ label: "EEPROM 8 KiB", value: "eeprom-64k" },
				{ label: "SRAM 32 KiB", value: "sram" },
				{ label: "Flash 64 KiB", value: "flash-512k" },
				{ label: "Flash 128 KiB", value: "flash-1m" },
			],
			tooltip:
				"The save memory the game expects, detected from the ROM. Change it if the game cannot save or reports a damaged save. An existing save may not work with another save type.",
		},
		{
			kind: "segmented",
			key: "rtc",
			label: "Clock (RTC)",
			options: [
				{ label: "Automatic", value: "auto" },
				{ label: "On", value: "on" },
				{ label: "Off", value: "off" },
			],
			tooltip:
				"Gives the game a real-time clock, which needs a Flash save type. Automatic detects it from the ROM. Change it if time based events do not work.",
		},
		{
			kind: "text",
			key: "title",
			label: "Title (optional)",
			placeholder: "File name",
			tooltip: "Name the HOME Menu shows. Set it when the file name is not the name you want.",
		},
		{
			kind: "text",
			key: "titleId",
			label: "Title ID (optional)",
			placeholder: "From the ROM",
			tooltip:
				"The same ROM always gets the same ID. A changed ROM gets another one and installs as a separate title. Enter the old ID to replace the installed title. Back up its save first, because FBI deletes the save with the old title.",
		},
		{
			kind: "file",
			key: "icon",
			label: "Icon",
			section: "Images",
			filters: IMAGE_FILTERS,
			display: (s) => (s.icon ? basename(s.icon) : ""),
			placeholder: "Built-in",
			tooltip: "PNG or JPEG the HOME Menu shows as the game's icon, such as its cover, fitted to 48 by 48 pixels.",
		},
		{
			kind: "file",
			key: "banner",
			label: "Banner",
			section: "Images",
			filters: IMAGE_FILTERS,
			display: (s) => (s.banner ? basename(s.banner) : ""),
			placeholder: "Built-in",
			tooltip: "PNG or JPEG the HOME Menu shows on the top screen for the game, fitted to 256 by 128 pixels.",
		},
		...recursiveFields(),
	],
	note: "The CIA needs a 3DS with custom firmware.",
	outputRows: templateOutputRowsWithReport(),
	showVerify: true,
	verifyLabel: "Compute output hash",
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	// A dropped folder stages its files one by one, so this also covers Recursive.
	runBlocked: (store, items = []) =>
		items.length > 1 && (store.title || store.titleId)
			? "Title and Title ID apply to one file. Clear them or stage a single file."
			: null,
	showBlockedReason: true,
	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveGbaCiaPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveGbaCiaPath);
		return runArgs(
			"ctr.gba_to_cia",
			item.path,
			derived.output,
			{
				save_type: store.saveType || null,
				rtc: store.rtc === "auto" ? null : store.rtc === "on",
				title: store.title || null,
				title_id: store.titleId || null,
				icon: store.icon || null,
				banner: store.banner || null,
				...derived.options,
				...commonOptions(store),
			},
			false,
			taskId,
			store.reportFile || null,
		);
	},
	chips: (store) => store.saveType,
};

const wup: OpDef = {
	op: "convert",
	console: "wup",
	opLabel: "Convert",
	storeId: "wup-convert",
	useStore: useWupConvertStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert WUD ↔ WUX",
	subtitle:
		"Converts between the raw WUD disc image and a WUX that deduplicates identical 32 KiB sectors, losslessly in both directions.",
	dropText: "Drop .wud or .wux files or folders",
	acceptedExts: ["wud", "wux", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "WUD/WUX", extensions: ["wud", "wux"] }],
	fields: [
		{
			kind: "segmented",
			key: "direction",
			label: "Direction",
			options: [
				{ label: "WUD → WUX", value: "wux" },
				{ label: "WUX → WUD", value: "wud" },
			],
			tooltip:
				"WUD → WUX packs the disc image into a WUX that stores each unique 32 KiB sector once. WUX → WUD unpacks it back to the raw image. For a split dump, keep every game_partN.wud next to game_part1.wud: only game_part1.wud converts and the other parts are skipped.",
		},
		...recursiveFields(),
		deleteSourceField(true),
	],
	outputRows: templateOutputRowsWithReport(),
	showVerify: true,
	verifyLabel: "Compute output hash",
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	// Follow the dropped files' kind; mixed and archive drops leave the direction alone.
	onStaged: (store, items) => {
		if (items.every((i) => i.path.toLowerCase().endsWith(".wux"))) store.direction = "wud";
		else if (items.every((i) => i.path.toLowerCase().endsWith(".wud"))) store.direction = "wux";
	},
	deriveOutput: (input, store) => deriveWupDiscPath(input, store.direction),
	buildArgs: (store, item, taskId) =>
		runArgs(
			`wup.to_${store.direction}`,
			item.path,
			templateIsActive(store)
				? null
				: withOutputDir(deriveWupDiscPath(item.path, store.direction), store.outputDir || ""),
			commonOptions(store, true),
			false,
			taskId,
			store.reportFile || null,
		),
	chips: (store) => (store.direction === "wud" ? "wux → wud" : "wud → wux"),
};

function discConvert(console: "dol" | "rvl"): OpDef {
	const wii = console === "rvl";
	const formats = wii ? ["iso", "wbfs", "gcz", "wia", "rvz"] : ["iso", "gcz", "rvz"];
	const acceptedExts = wii ? ["iso", "wbfs", "rvz", "gcz", "wia"] : ["iso", "gcm", "rvz", "gcz"];
	return {
		op: "convert",
		console,
		opLabel: "Convert",
		storeId: `${console}-convert`,
		useStore: wii ? useRvlConvertStore : useDolConvertStore,
		command: "cmd_run",
		resultKind: "convert",
		title: wii ? "Convert Wii discs" : "Convert GameCube discs",
		subtitle: "Convert a disc image to the selected format, restoring omitted data from NKit inputs.",
		dropText: `Drop ${acceptedExts.map((ext) => `.${ext}`).join(", ")} files or folders`,
		acceptedExts: [...acceptedExts, ...ARCHIVE_EXTS],
		browseFilters: [{ name: wii ? "Wii discs" : "GameCube discs", extensions: acceptedExts }],
		fields: [
			{
				kind: "segmented",
				key: "format",
				label: "Format",
				options: formats.map((value) => ({ label: value.toUpperCase(), value })),
				onSet: (store) => { store.level = null; },
				tooltip: "The target disc format. An input already in this format needs another output path, such as an output directory.",
			},
			...(wii ? [{
				kind: "select" as const,
				key: "compression",
				label: "Compression",
				section: "Conversion",
				options: [
					{ label: "LZMA2 (default)", value: "" },
					{ label: "None", value: "none" },
					{ label: "bzip2", value: "bzip2" },
					{ label: "LZMA", value: "lzma" },
					{ label: "LZMA2", value: "lzma2" },
				],
				visible: (s: OpStore) => s.format === "wia",
				tooltip: "WIA compression method. LZMA2 is the default; WIA always uses 2 MiB chunks.",
			}] : []),
			{
				kind: "number",
				key: "level",
				label: "Level",
				section: "Conversion",
				placeholder: "22",
				visible: (s) => s.format === "rvz",
				tooltip: "Zstandard compression level. Leave empty to use the configured value or the default of 22.",
			},
			...(wii ? [{
				kind: "number" as const,
				key: "level",
				label: "Level",
				section: "Conversion",
				placeholder: "6",
				visible: (s: OpStore) => s.format === "wia",
				tooltip: "WIA level: 0 through 9 for LZMA/LZMA2, or 1 through 9 for bzip2. None ignores level. Leave empty for the default of 6.",
			}] : []),
			{
				kind: "number",
				key: "chunkSize",
				label: "Chunk size",
				section: "Conversion",
				placeholder: "131072",
				visible: (s) => s.format === "rvz",
				tooltip: "RVZ chunk size in bytes, a power of two from 32768 through 2097152. Defaults to 131072.",
			},
			{
				kind: "number",
				key: "blockSize",
				label: "Block size",
				section: "Conversion",
				placeholder: "131072",
				visible: (s) => s.format === "gcz",
				tooltip: "GCZ block size in bytes, a power of two from 32768 through 2097152. Defaults to 131072.",
			},
			{
				kind: "toggle",
				key: "skipVerify",
				label: "Skip verify",
				section: "Conversion",
				tooltip: "Skip the integrity check before converting GCZ, WIA, or NKit input.",
			},
			...(wii ? [
				{
					kind: "toggle" as const,
					key: "removeUpdate",
					label: "Remove update partition",
					section: "Conversion",
					tooltip: "Leaves out the system update stored on the disc. This cannot be undone. Makes every format except ISO smaller.",
				},
				{
					kind: "toggle" as const,
					key: "removeChannel",
					label: "Remove channel partition",
					section: "Conversion",
					tooltip: "Leaves out the channel that some discs install on the console. This cannot be undone. Makes every format except ISO smaller.",
					note: (s: OpStore) => (s.removeUpdate || s.removeChannel)
						&& "Removed partitions cannot be restored, and the output does not match Redump.",
				},
			] : []),
			...recursiveFields(),
		],
		note: "An input already in the selected format needs another output path, such as an output directory. NKit inputs rebuild omitted data; NKit output is not supported.",
		outputRows: templateOutputRowsWithReport(),
		actionNote: "Jobs start automatically. Parameters lock once queued.",
		deriveOutput: (input, store) => deriveDiscPath(input, store.format),
		buildArgs: (store, item, taskId) => {
			const derived = runnerDerivedOutput(store, item.path, (input) => deriveDiscPath(input, store.format));
			const removed = [
				...(store.removeUpdate ? ["update"] : []),
				...(store.removeChannel ? ["channel"] : []),
			];
			return runArgs(
				`${console}.convert`,
				item.path,
				derived.output,
				{
					format: store.format,
					...((store.format === "rvz" || store.format === "wia") && store.level != null ? { level: store.level } : {}),
					...(store.format === "rvz" && store.chunkSize != null ? { chunk_size: store.chunkSize } : {}),
					...(store.format === "gcz" && store.blockSize != null ? { block_size: store.blockSize } : {}),
					...(store.format === "wia" && store.compression ? { compression: store.compression } : {}),
					...(store.skipVerify ? { skip_verify: true } : {}),
					...(removed.length ? { remove_partitions: removed } : {}),
					...derived.options,
					...commonOptions(store),
				},
				false,
				taskId,
				store.reportFile || null,
			);
		},
		chips: (store) => store.format,
	};
}

const cso: OpDef = {
	op: "convert",
	console: "cso",
	opLabel: "Convert",
	storeId: "cso-to-chd",
	useStore: useCsoToChdStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert CSO/ISO → CHD",
	subtitle: "Decodes a CSO/ZSO/DAX disc image, or takes a plain ISO, and builds a CHD from it.",
	dropText: "Drop .cso, .zso, .dax or .iso files or folders",
	acceptedExts: ["cso", "zso", "dax", "iso", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "CSO/ZSO/DAX/ISO", extensions: ["cso", "zso", "dax", "iso"] }],
	fields: [
		{
			kind: "segmented",
			key: "mode",
			label: "Disc mode",
			options: [
				{ label: "Auto", value: "auto" },
				{ label: "CD", value: "cd" },
				{ label: "DVD", value: "dvd" },
			],
			tooltip:
				"How the CHD is structured: CD mode for PS1 and PS2-CD games, DVD mode for PS2-DVD and PSP games. Auto detects this from the disc image.",
		},
		{
			kind: "number",
			key: "hunkSize",
			label: "Hunk size",
			placeholder: "Automatic",
			tooltip:
				"Size of each compressed block in bytes, a multiple of 2048. Automatically uses 4096, or 2048 for detected PSP images since PPSSPP reads 2048 byte blocks.",
		},
		{
			kind: "multiselect",
			key: "codecs",
			label: "Codecs",
			options: CHD_CODEC_OPTIONS,
			max: 4,
			placeholder: CHD_CODEC_PLACEHOLDER,
			visible: (s) => s.mode !== "dvd",
			tooltip:
				"Compressors tried in order for each block, up to 4. CD deflate (cdzl), CD zstd (cdzs), CD lzma (cdlz), and CD flac (cdfl, for audio tracks) are built for CD-mode discs; deflate (zlib), zstd, lzma, huffman (huff), and flac work generically. Leave empty for the automatic CD-mode set (cdlz, cdzl, cdfl).",
		},
		{
			kind: "multiselect",
			key: "codecs",
			label: "Codecs",
			options: CHD_DVD_CODEC_OPTIONS,
			max: 4,
			placeholder: CHD_CODEC_PLACEHOLDER,
			hint: CHD_DVD_ZSTD_HINT,
			visible: (s) => s.mode === "dvd",
			tooltip:
				"Compressors tried in order for each block, up to 4: deflate (zlib), zstd, lzma, huffman (huff), and flac. Leave empty for the automatic DVD-mode set (lzma, zlib, huff, flac).",
		},
		{
			kind: "number",
			key: "level",
			label: "Level",
			placeholder: "Automatic",
			hint: CHD_LEVEL_HINT,
			tooltip:
				"Compression strength from 1 to 22. Zstandard uses the value directly; deflate and lzma cap at 9. Leave empty to use each codec's default (zstd 19, lzma 8, zlib 9).",
		},
		...recursiveFields(),
	],
	note: "A CSO, ZSO or DAX is decoded to a temporary ISO next to the output; the temporary ISO is always removed on success, failure or cancel. A plain ISO is compressed directly. For .cue/.bin dumps and archives that hold an ISO, use CD / DVD under Compress.",
	outputRows: templateOutputRowsWithReport(),
	showVerify: true,
	verifyLabel: "Verify after conversion",
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	deriveOutput: deriveChdPath,
	// An archive is decoded as CSO/ZSO/DAX; the page cannot see its member.
	buildArgs: (store, item, taskId) =>
		runArgs(
			item.path.toLowerCase().endsWith(".iso") ? "chd.compress" : "cso.to_chd",
			item.path,
			templateIsActive(store) ? null : withOutputDir(deriveChdPath(item.path), store.outputDir || ""),
			{
				codecs: store.codecs.length ? store.codecs : null,
				level: store.level,
				mode: store.mode === "auto" ? null : store.mode,
				hunk_size: store.hunkSize || null,
				...commonOptions(store),
			},
			false,
			taskId,
			store.reportFile || null,
		),
	chips: (store) =>
		[
			store.mode !== "auto" ? store.mode : "",
			store.codecs.length ? store.codecs.join(", ") : "",
			store.level ? `level ${store.level}` : "",
		]
			.filter(Boolean)
			.join(" · "),
};

const chd: OpDef = {
	op: "convert",
	console: "chd",
	opLabel: "Convert",
	storeId: "chd-to-cso",
	useStore: useChdToCsoStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert CHD → CSO/ZSO",
	subtitle: "Decodes a DVD-mode CHD and re-encodes it as CSO or ZSO.",
	dropText: "Drop .chd files or folders",
	acceptedExts: ["chd", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "CHD", extensions: ["chd"] }],
	fields: [
		{
			kind: "segmented",
			key: "format",
			label: "Format",
			options: [
				{ label: "CSO", value: "cso" },
				{ label: "ZSO", value: "zso" },
			],
			tooltip:
				"CSO (CISO v1, deflate) targets PSP hardware with custom firmware and PPSSPP. ZSO (ZISO, LZ4) targets Open PS2 Loader on real PS2 hardware and ARK-4 on PSP.",
		},
		{
			kind: "number",
			key: "blockSize",
			label: "Block size",
			placeholder: "Default",
			tooltip:
				"Block size in bytes, a power of two. Defaults to 2048, or 16384 for inputs 2 GiB and larger, matching maxcso.",
		},
		...recursiveFields(),
	],
	note: "DVD-mode CHDs only: a CD-mode CHD has no flat ISO for CSO/ZSO to hold, and is rejected up front.",
	outputRows: templateOutputRowsWithReport(),
	showVerify: true,
	verifyLabel: "Verify after conversion",
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	deriveOutput: (input, store) => deriveCsoPath(input, store.format),
	buildArgs: (store, item, taskId) =>
		runArgs(
			"chd.to_cso",
			item.path,
			templateIsActive(store)
				? null
				: withOutputDir(deriveCsoPath(item.path, store.format), store.outputDir || ""),
			{
				format: store.format,
				block_size: store.blockSize || null,
				...commonOptions(store),
			},
			false,
			taskId,
			store.reportFile || null,
		),
	chips: (store) => store.format,
};

// A migrated CHD keeps the .chd extension, so the output is a distinct sibling
// and the source is never silently overwritten.
function deriveChdV5Path(input: string): string {
	return deriveChdPath(input).replace(/\.chd$/i, ".v5.chd");
}

const chdMigrate: OpDef = {
	op: "convert",
	console: "chd-migrate",
	opLabel: "chd migrate",
	storeId: "chd-migrate",
	useStore: useChdMigrateStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Migrate CHD to v5",
	subtitle:
		"Rewrites a CHD in format version 1 to 4 as a version 5 CHD. The raw data and every metadata entry are copied through unchanged.",
	dropText: "Drop .chd files or folders",
	acceptedExts: ["chd", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "CHD", extensions: ["chd"] }],
	browseAlsoDirectory: true,
	fields: [
		{
			kind: "number",
			key: "hunkSize",
			label: "Hunk size",
			placeholder: "Source",
			tooltip:
				"Size of each compressed block in bytes. Left empty, the migrated CHD keeps the source's hunk size.",
		},
		{
			kind: "multiselect",
			key: "codecs",
			label: "Codecs",
			options: CHD_CODEC_OPTIONS,
			max: 4,
			placeholder: "Automatic (CD or DVD set, from the source's unit size)",
			tooltip:
				"Up to 4 compressor slots stored in the CHD header. Left empty, this follows the source's unit size: cdlz, cdzl, cdfl for a CD, lzma, zlib, huff, flac for a DVD. cdlz: CD-specific LZMA, best ratio. cdzl: CD-specific deflate, fast. cdzs: CD-specific zstd, good ratio and speed. cdfl: CD-specific FLAC, used for audio tracks. lzma: generic LZMA, best ratio but slow. zlib: generic deflate, fast. zstd: generic zstd, fast with a good ratio. huff: Huffman coding, very fast but a low ratio. flac: generic FLAC, for audio-like data.",
		},
		{
			kind: "number",
			key: "level",
			label: "Level",
			placeholder: "Automatic",
			hint: CHD_LEVEL_HINT,
			tooltip:
				"How hard each selected codec works to compress. Higher is smaller but slower, and only applies to the codecs chosen above.",
		},
		...recursiveFields(),
		deleteSourceField(),
	],
	note: "A CHD that is already version 5 is rejected: there is nothing to migrate.",
	outputRows: [
		...templateOutputRowsWithReport(),
		{
			kind: "text",
			label: "Name",
			display: () => "<name>.v5.chd",
			tooltip:
				"The migrated CHD keeps the .chd extension, so it is written next to the source as <name>.v5.chd rather than over it.",
		},
	],
	showVerify: true,
	verifyLabel: "Verify after conversion",
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	deriveOutput: deriveChdV5Path,
	buildArgs: (store, item, taskId) =>
		runArgs(
			"chd.migrate",
			item.path,
			templateIsActive(store) ? null : withOutputDir(deriveChdV5Path(item.path), store.outputDir || ""),
			{
				codecs: store.codecs.length ? store.codecs : null,
				level: store.level,
				hunk_size: store.hunkSize || null,
				...commonOptions(store),
			},
			false,
			taskId,
			store.reportFile || null,
		),
	chips: (store) =>
		[
			store.codecs.length ? store.codecs.join(", ") : "",
			store.level ? `level ${store.level}` : "",
			store.hunkSize ? `hunk ${store.hunkSize}` : "",
		]
			.filter(Boolean)
			.join(" · "),
};

// ISO goes through cue.to_iso (no format option); CSO and ZSO share
// cue.to_cso, which takes the container format as an option.
function deriveCueOutput(input: string, format: string): string {
	return format === "iso" ? deriveDiscIsoPath(input) : deriveCsoPath(input, format as "cso" | "zso");
}

const cue: OpDef = {
	op: "convert",
	console: "cue",
	opLabel: "Convert",
	storeId: "cue-convert",
	useStore: useCueConvertStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert CUE/BIN",
	subtitle: "Converts a CUE/BIN disc image's data track to ISO, or to a block-compressed CSO or ZSO.",
	dropText: "Drop .cue files or folders",
	acceptedExts: ["cue", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "CUE", extensions: ["cue"] }],
	browseAlsoDirectory: true,
	progressKey: (s) => (s.format === "iso" ? "cue-to-iso" : "cue-to-cso"),
	fields: [
		{
			kind: "segmented",
			key: "format",
			label: "Format",
			options: [
				{ label: "ISO", value: "iso" },
				{ label: "CSO", value: "cso" },
				{ label: "ZSO", value: "zso" },
			],
			tooltip:
				"ISO extracts the plain data track. CSO (CISO v1, deflate) targets PSP hardware with custom firmware and PPSSPP. ZSO (ZISO, LZ4) targets Open PS2 Loader on real PS2 hardware and ARK-4 on PSP. Audio tracks are always skipped.",
		},
		...recursiveFields(),
	],
	note: "Audio tracks are skipped; only the data track is converted. Mode 2 Form 2 sectors (PlayStation XA audio and video) keep only their first 2048 bytes; compress a 2352-byte CUE to CHD to keep them.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.outputDir || "",
			placeholder: "Same as source",
			value: (s) => s.outputDir,
			set: (s, v) => { s.outputDir = v; },
			tooltip: "Where the converted file is written. Leave empty to write it next to its source file.",
		},
		templateRow(),
	],
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	deriveOutput: (input, store) => deriveCueOutput(input, store.format),
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			store.format === "iso" ? "cue.to_iso" : "cue.to_cso",
			item.path,
			withOutputDir(deriveCueOutput(item.path, store.format), store.outputDir || ""),
			{
				format: store.format,
				on_conflict: store.onConflict,
				skip_space_check: store.skipSpaceCheck,
			},
			false,
			taskId,
		)),
	chips: (store) => store.format,
};

const xbox: OpDef = {
	op: "convert",
	console: "xbox",
	opLabel: "Convert",
	storeId: "xbox-convert",
	useStore: useXboxConvertStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert ISO → XISO",
	subtitle: "Trims a full disc image down to the game partition, or packs a directory of extracted files.",
	dropText: "Drop a full disc image (.iso), or a folder of extracted game files",
	acceptedExts: ["iso", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "Xbox", extensions: ["iso"] }],
	browseAlsoDirectory: true,
	fields: [
		{
			kind: "toggle",
			key: "mediaPatch",
			label: "XBE media patch",
			tooltip:
				"Patches the XDK media-type check in every .xbe so the image boots on BIOSes that need it. Inert on files that do not, so leaving it on is safe.",
		},
		...recursiveFields(),
		deleteSourceField(true),
	],
	note: "The media patch is inert on .xbe files that don't need it, so leaving it on is safe by default.",
	outputRows: templateOutputRowsWithReport(),
	showVerify: true,
	verifyLabel: "Compute output hash",
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	deriveOutput: deriveXisoPath,
	buildArgs: (store, item, taskId) =>
		runArgs(
			"xbox.convert",
			item.path,
			templateIsActive(store) ? null : withOutputDir(deriveXisoPath(item.path), store.outputDir || ""),
			{ media_patch: store.mediaPatch, ...commonOptions(store, true) },
			false,
			taskId,
			store.reportFile || null,
		),
	chips: (store) => (store.mediaPatch ? "" : "no media patch"),
};

const psp: OpDef = {
	op: "convert",
	console: "psp",
	opLabel: "Convert",
	storeId: "psp-to-iso",
	useStore: usePspToIsoStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert EBOOT.PBP → ISO",
	subtitle:
		"Decrypts a PSN-distributed NPUMDIMG EBOOT.PBP, or the one inside a PSN .pkg, and writes the plain disc image.",
	dropText: "Drop an EBOOT.PBP or PSN .pkg file",
	acceptedExts: ["pbp", "pkg", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "PBP or PKG", extensions: ["pbp", "pkg"] }],
	fields: recursiveFields(),
	note: "Only PSN-distributed NPUMDIMG UMD images convert; homebrew and PS1 Classic EBOOTs fail with a clear error.",
	outputRows: templateOutputRowsWithReport(),
	showVerify: true,
	verifyLabel: "Compute output hash",
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	deriveOutput: deriveDiscIsoPath,
	buildArgs: (store, item, taskId) =>
		runArgs(
			"psp.to_iso",
			item.path,
			templateIsActive(store) ? null : withOutputDir(deriveDiscIsoPath(item.path), store.outputDir || ""),
			commonOptions(store),
			false,
			taskId,
			store.reportFile || null,
		),
	chips: () => "",
};

// Mirrors `rom-converto ps4 to-zar`: a folder keeps its whole name.
function ps4ZarPath(input: string, dir?: boolean): string {
	return dir ? deriveFolderZarPath(input) : deriveZarPath(input);
}

const ps4: OpDef = {
	op: "convert",
	console: "ps4",
	opLabel: "Convert",
	storeId: "ps4-to-zar",
	useStore: usePs4ToZarStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert PS4 PKG or folder → ZAR",
	subtitle: "Packs a fake-signed PS4 .pkg, or the folder of an unpacked game, into one .zar, which an emulator mounts without unpacking.",
	dropText: "Drop PS4 .pkg files or game folders",
	acceptedExts: ["pkg", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "PKG", extensions: ["pkg"] }],
	browseAlsoDirectory: true,
	folderMarker: "sce_sys/param.sfo",
	fields: [
		{
			kind: "file",
			key: "keys",
			label: "ps4.keys",
			filters: [{ name: "Keys", extensions: ["keys", "txt"] }],
			display: (s) => (s.keys ? `${basename(s.keys)} ✓` : ""),
			placeholder: "Automatic (beside the package or in the config folder)",
			tooltip: "The key file that holds ps4_pkg_entry_key_3. An encrypted package needs it. A game folder does not. When left empty, ps4.keys is searched for beside the package, then in the config folder.",
		},
		...recursiveFields(),
	],
	note: "An encrypted package needs your own PS4 key in a ps4.keys file. A game, its update and each add-on become separate .zar files. Drop the game folder itself, the one that holds sce_sys. Packages from the PlayStation Store are locked to an account and fail with a clear error.",
	outputRows: templateOutputRowsWithReport(),
	showVerify: true,
	verifyLabel: "Compute output hash",
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	deriveOutput: (input, _store, dir) => ps4ZarPath(input, dir),
	buildArgs: (store, item, taskId) =>
		runArgs(
			"ps4.to_zar",
			item.path,
			templateIsActive(store) ? null : withOutputDir(ps4ZarPath(item.path, item.dir), store.outputDir || ""),
			{ ...commonOptions(store), keys: store.keys || null },
			false,
			taskId,
			store.reportFile || null,
		),
	chips: () => "",
};

const psx: OpDef = {
	op: "convert",
	console: "psx",
	opLabel: "Convert",
	storeId: "psx-to-pbp",
	useStore: usePsxToPbpStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert PS1 disc → EBOOT.PBP",
	subtitle: "Builds the EBOOT.PBP the PSP's built-in PS1 emulator runs on custom firmware, one game folder each.",
	dropText: "Drop a .cue, CD .chd, or .m3u playlist",
	acceptedExts: ["cue", "chd", "m3u", ...ARCHIVE_EXTS],
	scanFolders: false,
	browseFilters: [{ name: "PS1 disc", extensions: ["cue", "chd", "m3u"] }],
	fields: [
		{
			kind: "segmented",
			key: "compression",
			label: "Compression",
			options: [
				{ label: "Deflate", value: "deflate" },
				{ label: "Stored", value: "stored" },
			],
			tooltip:
				"Deflate writes a smaller EBOOT. Stored keeps every sector unchanged, so the EBOOT is about the size of the disc image.",
		},
		{
			kind: "text",
			key: "title",
			label: "Title (optional)",
			placeholder: "File name",
			tooltip: "Name the XMB shows. Leave empty to use the input file name.",
		},
		{
			kind: "text",
			key: "discId",
			label: "Disc ID (optional)",
			placeholder: "From SYSTEM.CNF",
			tooltip:
				"Four letters and five digits, such as SLUS-99999. Needed only for a disc whose SYSTEM.CNF names no ID. The PSP names the game's save folder after it.",
		},
		{
			kind: "file",
			key: "splash",
			label: "Boot image",
			section: "Images",
			filters: IMAGE_FILTERS,
			display: (s) => (s.splash ? basename(s.splash) : ""),
			placeholder: "Built-in",
			tooltip: "PNG or JPEG shown while the game starts, fitted to 480 by 272 pixels.",
		},
		{
			kind: "file",
			key: "icon0",
			label: "Icon",
			section: "Images",
			filters: IMAGE_FILTERS,
			display: (s) => (s.icon0 ? basename(s.icon0) : ""),
			placeholder: "None",
			tooltip:
				"PNG or JPEG the XMB shows as the game's icon, such as its cover, fitted to 144 by 80 pixels.",
		},
		{
			kind: "file",
			key: "pic1",
			label: "Background",
			section: "Images",
			filters: IMAGE_FILTERS,
			display: (s) => (s.pic1 ? basename(s.pic1) : ""),
			placeholder: "None",
			tooltip: "PNG or JPEG the XMB shows behind the game's entry, fitted to 480 by 272 pixels.",
		},
	],
	note:
		"A playlist without in-game disc switching becomes one EBOOT per disc that share a memory card: save before a disc change, then start the next disc's EBOOT.",
	outputRows: [
		...directoryOutputRows(
			"Where the game folders are written, such as PSP/GAME on the Memory Stick. Leave empty to create a <name>_psp folder next to the input file, to copy into PSP/GAME.",
			"<name>_psp",
		),
		{
			kind: "report",
			label: "Run report",
			display: (s) => (s.reportFile ? basename(s.reportFile) : ""),
			placeholder: "None",
			set: (s, v) => { s.reportFile = v; },
			tooltip:
				"Saves a summary of the run to this file when set. The format is chosen from the file extension (csv, json, html, or htm); any other extension defaults to json.",
		},
	],
	renameDisabled: true,
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	// A picked folder takes the game folders directly, as a folder OUTPUT
	// does in the CLI, so PSP/GAME works without nesting.
	deriveOutput: (input, store) => store.outputDir || derivePbpDir(input),
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"psx.to_pbp",
			item.path,
			store.outputDir || derivePbpDir(item.path),
			{
				compression: store.compression,
				title: store.title || null,
				disc_id: store.discId || null,
				splash: store.splash || null,
				icon0: store.icon0 || null,
				pic1: store.pic1 || null,
				on_conflict: directoryConflict(store.onConflict),
				skip_space_check: store.skipSpaceCheck,
			},
			false,
			taskId,
			store.reportFile || null,
		)),
	chips: (store) => (store.compression === "stored" ? "stored" : ""),
};

const xenon: OpDef = {
	op: "convert",
	console: "xenon",
	opLabel: "Convert",
	storeId: "xenon-convert",
	useStore: useXenonConvertStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Convert ISO → GoD",
	subtitle: "Converts a full disc image into a Games on Demand (GoD) container that a console installs.",
	dropText: "Drop a full disc image (.iso)",
	acceptedExts: ["iso", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "Xbox 360", extensions: ["iso"] }],
	fields: [
		{
			kind: "text",
			key: "title",
			label: "Title (optional)",
			placeholder: "Automatic",
			tooltip: "Display name written into the GoD container header.",
		},
		...recursiveFields(),
	],
	note: "The output installs on modified consoles and emulators, not on retail hardware.",
	outputRows: directoryOutputRows(
		"Where the GoD container is written. Leave empty to create a folder next to the input file.",
	),
	renameDisabled: true,
	actionNote: "Jobs start automatically. Parameters lock once queued.",
	deriveOutput: deriveGodDir,
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"xenon.convert",
			item.path,
			withOutputDir(deriveGodDir(item.path), store.outputDir || ""),
			{
				title: store.title || null,
				on_conflict: directoryConflict(store.onConflict),
				skip_space_check: store.skipSpaceCheck,
			},
			false,
			taskId,
		)),
	chips: (store) => (store.title ? "custom title" : ""),
};

export const convertOps: OpDef[] = [ctr, gba, discConvert("dol"), discConvert("rvl"), wup, cso, chd, chdMigrate, cue, xbox, psp, psx, ps4, xenon];
