import {
	basename,
	deriveChdPath,
	deriveCompressedPath,
	deriveCsoPath,
	deriveFolderZarPath,
	deriveNszPath,
	deriveRvzPath,
	deriveWuaPath,
	deriveX1zPath,
	deriveZarPath,
	hasArchiveExt,
	withOutputDir,
} from "~/composables/useDerivedPath";
import { useChdCompressStore } from "~/stores/chd-compress";
import { useCsoCompressStore } from "~/stores/cso-compress";
import { useCtrCompressStore } from "~/stores/ctr-compress";
import { useDolCompressStore } from "~/stores/dol-compress";
import { isXciInput, useNxCompressStore } from "~/stores/nx-compress";
import { usePs3CompressStore } from "~/stores/ps3-compress";
import { usePs5CompressStore } from "~/stores/ps5-compress";
import { useRvlCompressStore } from "~/stores/rvl-compress";
import { useWupCompressStore } from "~/stores/wup-compress";
import { useXenonCompressStore } from "~/stores/xenon-compress";
import { useX1zCompressStore } from "~/stores/x1z-compress";
import { nxKeysColor, nxKeysDisplay } from "./nx-keys";
import { nxPackDef } from "./nx-archive";
import {
	NX_KEYS_AUTO,
	NX_KEYS_TOOLTIP,
	commonOptions,
	deleteSourceField,
	recursiveFields,
	runArgs,
	runnerDerivedOutput,
	templateIsActive,
	templateRow,
	withTemplate,
	type OpDef,
	type OpStore,
	type OutputRow,
} from "./types";

const ARCHIVE_EXTS = ["zip", "7z", "rar", "tar", "tgz", "gz"];

function outDir(store: OpStore): string {
	return typeof store.outputDir === "string" ? store.outputDir : "";
}

function outPath(store: OpStore, derived: string): string | null {
	if (templateIsActive(store)) return null;
	return withOutputDir(derived, outDir(store)) || null;
}

const CHUNK_LABELS: Record<number, string> = {
	32768: "32 KiB",
	65536: "64 KiB",
	131072: "128 KiB (default)",
	262144: "256 KiB",
	524288: "512 KiB",
	1048576: "1 MiB",
	2097152: "2 MiB",
};

function chunkLabel(bytes: number): string {
	return CHUNK_LABELS[bytes] ?? `${bytes} B`;
}

function pow2Label(exp: number): string {
	const bytes = 2 ** exp;
	return bytes >= 1048576 ? `${bytes / 1048576} MiB` : `${bytes / 1024} KiB`;
}

// Shared Output-card rows. `template`/`report` opt in per console since not
// every compress store carries those fields.
function outputRows(opts: { template?: boolean; report?: "field" | "static" }): OutputRow[] {
	const rows: OutputRow[] = [
		{
			kind: "directory",
			label: "Directory",
			color: "blue",
			tooltip: "Write output into this directory using the derived filename. Created automatically if missing.",
			display: (s) => s.outputDir || "",
			placeholder: "Same as source",
			set: (s, v) => {
				s.outputDir = v;
			},
		},
	];
	if (opts.template) rows.push(templateRow("", "blue"));
	if (opts.report === "field") {
		rows.push({
			kind: "report",
			label: "Run report",
			tooltip:
				"Write a run report to this file. The format is inferred from the extension (.csv, .json, .html or .htm); anything else defaults to JSON.",
			display: (s) => (s.reportFile ? basename(s.reportFile) : ""),
			placeholder: "None",
			set: (s, v) => {
				s.reportFile = v;
			},
		});
	} else if (opts.report === "static") {
		rows.push({
			kind: "text",
			label: "Run report",
			tooltip: "Run reports aren't available for this command.",
			display: () => "",
			placeholder: "None",
		});
	}
	return rows;
}

export const CHD_CODEC_OPTIONS = [
	{ value: "cdlz", label: "CD LZMA" },
	{ value: "cdzl", label: "CD Deflate" },
	{ value: "cdfl", label: "CD FLAC" },
	{ value: "cdzs", label: "CD Zstandard" },
	{ value: "lzma", label: "LZMA" },
	{ value: "zlib", label: "Deflate" },
	{ value: "zstd", label: "Zstandard" },
	{ value: "huff", label: "Huffman" },
	{ value: "flac", label: "FLAC" },
];
export const CHD_DVD_CODEC_OPTIONS = CHD_CODEC_OPTIONS.filter((o) => !o.value.startsWith("cd"));
export const CHD_CODEC_PLACEHOLDER = "Automatic (cdlz, cdzl, cdfl for CD / lzma, zlib, huff, flac for DVD)";
export const CHD_DVD_ZSTD_HINT =
	"Consider adding Zstandard (zstd) for DVD images: better compression and faster decode, but rejected by AetherSX2/NetherSX2.";
export const CHD_LEVEL_HINT = "1-22; zstd uses it directly, zlib/lzma cap at 9. Automatic picks zstd 19, lzma 8, and zlib 9.";

const discFields = (hint: string) => [
	{
		kind: "slider" as const,
		key: "level",
		label: "Zstd level",
		min: 1,
		max: 22,
		hint,
		tooltip: "Negative levels are allowed for extra speed at the cost of ratio. Defaults to 22, archive quality.",
	},
	{
		kind: "select" as const,
		key: "chunkSize",
		label: "Chunk size",
		tooltip:
			"RVZ chunk size, a power of two between 32 KiB and 2 MiB. Defaults to 128 KiB, matching Dolphin's RVZ default. Chunks above 1 MiB can stutter on weaker hardware.",
		options: Object.entries(CHUNK_LABELS).map(([value, label]) => ({ value: Number(value), label })),
	},
	...recursiveFields(),
	deleteSourceField(),
];

export const compressOps: OpDef[] = [
	{
		op: "compress",
		console: "nx",
		opLabel: "nx compress",
		storeId: "nx-compress",
		useStore: useNxCompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Compress to NSZ / XCZ",
		optionsTitle: "Compression",
		subtitle: "Output is nsz-compatible. Requires prod.keys.",
		dropText: "Drop NSP or XCI files or folders. Archives (.zip, .7z, .rar) work too",
		acceptedExts: ["nsp", "xci", "nca", ...ARCHIVE_EXTS],
		browseFilters: [{ name: "Switch", extensions: ["nsp", "xci", "nca", ...ARCHIVE_EXTS] }],
		fields: [
			{
				kind: "slider",
				key: "level",
				label: "Zstd level",
				min: 1,
				max: 22,
				hint: "nsz default is 18. 22 is max but needs >1 GiB RAM to decompress on a Switch and may break installers.",
				tooltip: "How hard zstd works to shrink each file. Higher levels produce smaller output but take longer to compress.",
			},
			{
				kind: "segmented",
				key: "mode",
				label: "Mode",
				options: [
					{ label: "Solid", value: "solid" },
					{ label: "Block", value: "block" },
				],
				onSet: (s) => {
					s.userPickedMode = true;
				},
				hint: "Solid: one zstd frame per NCA (NSP default). Block: random-read friendly (XCI default).",
				tooltip:
					"Solid packs each NCA as one zstd stream for the smallest file. Block compresses fixed-size blocks so the Switch can seek without unpacking everything.",
			},
			{
				kind: "slider",
				key: "blockSizeExp",
				label: "Block size",
				min: 14,
				max: 32,
				visible: (s) => s.mode === "block",
				formatValue: (v) => `2^${v} = ${pow2Label(v)}`,
				tooltip: "Size of each independently compressed block, as a power of two. Defaults to 20 (1 MiB), matching nsz.",
			},
			{
				kind: "file",
				key: "keys",
				label: "prod.keys",
				tooltip: NX_KEYS_TOOLTIP,
				filters: [{ name: "Keys", extensions: ["keys", "txt", "dat"] }],
				display: nxKeysDisplay,
				placeholder: NX_KEYS_AUTO,
				color: nxKeysColor,
			},
			...recursiveFields(),
			deleteSourceField(),
		],
		outputRows: outputRows({ template: true, report: "field" }),
		showVerify: true,
		verifyLabel: "Verify after conversion",
		actionNote:
			"Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		// The reference compressor defaults to block mode for XCI; honor that
		// unless the user picked a mode.
		onStaged: (store, items) => {
			if (!store.userPickedMode && items.some((i) => isXciInput(i.path))) store.mode = "block";
		},
		deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveNszPath(input)),
		buildArgs: (store, item, taskId) => {
			const derived = runnerDerivedOutput(store, item.path, deriveNszPath);
			return runArgs(
				"nx.compress",
				item.path,
				derived.output,
				{
					keys: store.keys || null,
					level: store.level,
					mode: store.mode,
					block_size_exp: store.blockSizeExp,
					...derived.options,
					...commonOptions(store),
				},
				false,
				taskId,
				store.reportFile || null,
			);
		},
		chips: (s) =>
			`level ${s.level} · ${s.mode}${s.mode === "block" ? ` · 2^${s.blockSizeExp}` : ""}`,
	},

	{
		op: "compress",
		console: "dol",
		opLabel: "dol compress",
		storeId: "dol-compress",
		useStore: useDolCompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Compress to RVZ",
		optionsTitle: "Compression",
		subtitle: "Output is byte-identical to Dolphin at matching settings.",
		dropText: "Drop .iso, .gcm, .gcz or NKit files or folders",
		acceptedExts: ["iso", "gcm", "gcz", ...ARCHIVE_EXTS],
		browseFilters: [{ name: "GameCube", extensions: ["iso", "gcm", "gcz", ...ARCHIVE_EXTS] }],
		fields: discFields("1 is fastest, 22 is max ratio. Dolphin's documented suggestion is 5."),
		outputRows: outputRows({ template: true, report: "field" }),
		showVerify: true,
		verifyLabel: "Verify after conversion",
		actionNote:
			"Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		deriveOutput: (input) => deriveRvzPath(input),
		buildArgs: (store, item, taskId) =>
			runArgs(
				"dol.compress",
				item.path,
				outPath(store, deriveRvzPath(item.path)),
				{ level: store.level, chunk_size: store.chunkSize, ...commonOptions(store) },
				false,
				taskId,
				store.reportFile || null,
			),
		chips: (s) => `level ${s.level} · ${chunkLabel(s.chunkSize).split(" (")[0]}`,
	},

	{
		op: "compress",
		console: "rvl",
		opLabel: "rvl compress",
		storeId: "rvl-compress",
		useStore: useRvlCompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Compress to RVZ",
		optionsTitle: "Compression",
		subtitle: "Output is byte-identical to Dolphin at matching settings.",
		dropText: "Drop .iso, .wbfs, .wia or .gcz files or folders",
		acceptedExts: ["iso", "wbfs", "wia", "gcz", ...ARCHIVE_EXTS],
		browseFilters: [{ name: "Wii", extensions: ["iso", "wbfs", "wia", "gcz", ...ARCHIVE_EXTS] }],
		fields: discFields("1 is fastest, 22 is max ratio. Dolphin's documented suggestion is 5."),
		outputRows: outputRows({ template: true, report: "field" }),
		showVerify: true,
		verifyLabel: "Verify after conversion",
		actionNote:
			"Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		deriveOutput: (input) => deriveRvzPath(input),
		buildArgs: (store, item, taskId) =>
			runArgs(
				"rvl.compress",
				item.path,
				outPath(store, deriveRvzPath(item.path)),
				{ level: store.level, chunk_size: store.chunkSize, ...commonOptions(store) },
				false,
				taskId,
				store.reportFile || null,
			),
		chips: (s) => `level ${s.level} · ${chunkLabel(s.chunkSize).split(" (")[0]}`,
	},

	{
		op: "compress",
		console: "ctr",
		opLabel: "ctr compress",
		storeId: "ctr-compress",
		useStore: useCtrCompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Compress to Z3DS",
		optionsTitle: "Compression",
		subtitle: "Output loads in Azahar.",
		dropText: "Drop .3ds, .cci or .cia files or folders",
		acceptedExts: ["cia", "cci", "3ds", "cxi", "3dsx", ...ARCHIVE_EXTS],
		browseFilters: [{ name: "3DS", extensions: ["cia", "cci", "3ds", "cxi", "3dsx", ...ARCHIVE_EXTS] }],
		fields: [
			{
				kind: "slider",
				key: "level",
				label: "Zstd level",
				min: 0,
				max: 22,
				hint: "0 uses the library default. 1 is fastest, 22 is max ratio.",
				tooltip: "How much effort zstd spends shrinking the ROM. Higher produces smaller output at the cost of compression time.",
				formatValue: (v) => (v === 0 ? "Default (0)" : String(v)),
			},
			{
				kind: "toggle",
				key: "decrypt",
				label: "Decrypt encrypted ROMs",
				tooltip:
					"Decrypts an encrypted ROM into a temporary file next to the output, then compresses it. Needs free space for one more copy of the ROM while it runs. Already decrypted ROMs are compressed directly. Seeds resolve locally from seeddb.bin, falling back to Nintendo's API.",
			},
			{
				kind: "toggle",
				key: "allowEncrypted",
				label: "Allow encrypted input",
				tooltip:
					"Lets you compress a ROM that still looks encrypted, even though encrypted data barely compresses. Turn on Decrypt encrypted ROMs for real savings. With both on, a ROM that cannot be decrypted is compressed as is instead of failing.",
				note: (s) =>
					s.allowEncrypted &&
					!s.decrypt &&
					"Compresses even if the ROM looks encrypted. Encrypted 3DS ROMs barely compress; turn on Decrypt encrypted ROMs for real savings.",
			},
			...recursiveFields(),
			deleteSourceField(),
		],
		outputRows: outputRows({ template: true, report: "static" }),
		actionNote:
			"Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveCompressedPath(input)),
		buildArgs: (store, item, taskId) => {
			const derived = runnerDerivedOutput(store, item.path, deriveCompressedPath);
			return runArgs(
				"ctr.compress",
				item.path,
				derived.output,
				{
					level: store.level,
					allow_encrypted: store.allowEncrypted,
					decrypt: store.decrypt,
					...derived.options,
					...commonOptions(store),
				},
				false,
				taskId,
			);
		},
		chips: (s) =>
			`level ${s.level}${s.decrypt ? " · decrypt" : ""}${s.allowEncrypted ? " · allow-encrypted" : ""}`,
	},

	{
		op: "compress",
		console: "chd",
		opLabel: "chd compress",
		storeId: "chd-compress",
		useStore: useChdCompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Compress to CHD",
		optionsTitle: "Compression",
		subtitle: "Output matches chdman createcd/createdvd/createld.",
		dropText: "Drop .cue+.bin pairs, .gdi sets, .iso or .avi files or folders",
		acceptedExts: ["cue", "gdi", "iso", "avi", ...ARCHIVE_EXTS],
		browseFilters: [{ name: "Disc image", extensions: ["cue", "gdi", "iso", "avi", ...ARCHIVE_EXTS] }],
		browseAlsoDirectory: true,
		fields: [
			{
				kind: "segmented",
				key: "mode",
				label: "Disc mode",
				options: [
					{ label: "Auto", value: "auto" },
					{ label: "CD", value: "cd" },
					{ label: "DVD", value: "dvd" },
					{ label: "LD", value: "ld" },
				],
				hint: "Auto picks CD for .cue and .gdi, probes CD vs DVD from an .iso, or LD for .avi input. Override only when detection is wrong.",
				tooltip:
					"CD mode writes CD-style CHDs: every track of a .cue, a GD-ROM layout from a .gdi or a Redump Dreamcast .cue, or a single MODE1/2048 track from a CD-media .iso (PS1, PS2 CD). DVD mode writes DVD-style CHDs (PS2 DVD, PSP, PS3). LD mode writes a LaserDisc CHD from an .avi rip.",
			},
			{
				kind: "number",
				key: "hunkSize",
				label: "Hunk size",
				placeholder: "Automatic",
				visible: (s) => s.mode !== "ld",
				tooltip:
					"DVD hunk size in bytes, a multiple of 2048. Defaults to 4096, or 2048 for detected PSP images since PPSSPP reads 2048-byte blocks. Not used in LD mode.",
			},
			{
				kind: "multiselect",
				key: "codecs",
				label: "Codecs",
				options: CHD_CODEC_OPTIONS,
				max: 4,
				placeholder: CHD_CODEC_PLACEHOLDER,
				visible: (s) => s.mode !== "dvd" && s.mode !== "ld",
				tooltip:
					"Up to 4 compressor slots stored in the CHD header. Left empty, this defaults to cdlz, cdzl, cdfl. cdlz: CD-specific LZMA, best ratio. cdzl: CD-specific deflate, fast. cdzs: CD-specific zstd, good ratio and speed. cdfl: CD-specific FLAC, used for audio tracks. lzma: generic LZMA, best ratio but slow. zlib: generic deflate, fast. zstd: generic zstd, fast with a good ratio. huff: Huffman coding, very fast but a low ratio. flac: generic FLAC, for audio-like data.",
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
					"Up to 4 compressor slots stored in the CHD header. Left empty, this defaults to lzma, zlib, huff, flac. lzma: best ratio but slowest. zlib: fast with a moderate ratio. zstd: fast with a good ratio, see the note above. huff: Huffman coding, very fast but a low ratio. flac: for audio-like data.",
			},
			{
				kind: "number",
				key: "level",
				label: "Level",
				placeholder: "Automatic",
				hint: CHD_LEVEL_HINT,
				visible: (s) => s.mode !== "ld",
				tooltip:
					"How hard each selected codec works to compress. Higher is smaller but slower, and only applies to the codecs chosen above. Not used in LD mode.",
			},
			{
				kind: "toggle",
				key: "decrypt",
				label: "Decrypt PS3",
				tooltip:
					"Decrypts an encrypted PS3 ISO while compressing it. Needs the disc key from a .dkey or .key file next to the ISO, a ps3_disc.keys file, or the built-in database. Does nothing for other consoles.",
			},
			...recursiveFields(),
			deleteSourceField(),
		],
		outputRows: outputRows({ template: true, report: "field" }),
		showVerify: true,
		verifyLabel: "Verify after conversion",
		actionNote:
			"Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		deriveOutput: (input) => deriveChdPath(input),
		buildArgs: (store, item, taskId) =>
			runArgs(
				"chd.compress",
				item.path,
				outPath(store, deriveChdPath(item.path)),
				{
					codecs: store.codecs.length ? store.codecs : null,
					level: store.level,
					mode: store.mode === "auto" ? null : store.mode,
					hunk_size: store.hunkSize || null,
					decrypt: store.decrypt,
					...commonOptions(store),
				},
				false,
				taskId,
				store.reportFile || null,
			),
		chips: (s) =>
			`${s.mode}${s.codecs.length ? ` · ${s.codecs.join(", ")}` : ""}${s.level ? ` · level ${s.level}` : ""}${s.hunkSize ? ` · hunk ${s.hunkSize}` : ""}${s.decrypt ? " · decrypt" : ""}`,
	},

	{
		op: "compress",
		console: "cso",
		opLabel: "cso compress",
		storeId: "cso-compress",
		useStore: useCsoCompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Compress to CSO / ZSO",
		optionsTitle: "Compression",
		subtitle: "Output is maxcso-compatible.",
		dropText: "Drop .iso files or folders",
		acceptedExts: ["iso", ...ARCHIVE_EXTS],
		browseFilters: [{ name: "ISO", extensions: ["iso", ...ARCHIVE_EXTS] }],
		fields: [
			{
				kind: "segmented",
				key: "format",
				label: "Format",
				options: [
					{ label: "CSO", value: "cso" },
					{ label: "ZSO", value: "zso" },
				],
				hint: "CSO for PSP hardware and PPSSPP. ZSO for PS2 via Open PS2 Loader.",
				tooltip: "CSO uses deflate compression. ZSO uses LZ4, which decodes faster at a lower compression ratio.",
			},
			{
				kind: "number",
				key: "blockSize",
				label: "Block size",
				placeholder: "Default",
				tooltip:
					"Block size in bytes, a power of two. Defaults to 2048, or 16384 for inputs of 2 GiB and beyond, matching maxcso.",
			},
			...recursiveFields(),
			deleteSourceField(),
		],
		outputRows: outputRows({ template: true, report: "field" }),
		showVerify: true,
		verifyLabel: "Verify after conversion",
		actionNote:
			"Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		deriveOutput: (input, store) => deriveCsoPath(input, store.format),
		buildArgs: (store, item, taskId) =>
			runArgs(
				"cso.compress",
				item.path,
				outPath(store, deriveCsoPath(item.path, store.format)),
				{
					format: store.format,
					block_size: store.blockSize || null,
					...commonOptions(store),
				},
				false,
				taskId,
				store.reportFile || null,
			),
		chips: (s) => `${s.format}${s.blockSize ? ` · block ${s.blockSize}` : ""}`,
	},

	{
		op: "compress",
		console: "xenon",
		opLabel: "xenon compress",
		storeId: "xenon-compress",
		useStore: useXenonCompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Compress to ZAR",
		subtitle: "Packs a full disc image or a directory of extracted files into a ZArchive Xenia can mount directly.",
		dropText: "Drop .iso files or folders",
		acceptedExts: ["iso", ...ARCHIVE_EXTS],
		browseFilters: [{ name: "Xbox 360", extensions: ["iso"] }],
		browseAlsoDirectory: true,
		fields: [...recursiveFields(), deleteSourceField(true)],
		outputRows: outputRows({ template: true, report: "field" }),
		showVerify: true,
		verifyLabel: "Compute output hash",
		actionNote:
			"Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		deriveOutput: (input) => deriveZarPath(input),
		buildArgs: (store, item, taskId) =>
			runArgs(
				"xenon.compress",
				item.path,
				outPath(store, deriveZarPath(item.path)),
				commonOptions(store, true),
				false,
				taskId,
				store.reportFile || null,
			),
		chips: () => "",
	},

	{
		op: "compress",
		console: "x1z",
		opLabel: "x1z compress",
		storeId: "x1z-compress",
		useStore: useX1zCompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Compress to X1Z",
		optionsTitle: "Compression",
		subtitle:
			"Packs a decrypted dump folder of one base game or DLC into one .x1z file. Mezcal runs it without unpacking.",
		dropText:
			"Drop decrypted dump folders, each of one base game or DLC. Mezcal runs the result without unpacking",
		acceptedExts: [],
		browseDirectory: true,
		fields: [
			{
				kind: "slider",
				key: "level",
				label: "Zstd level",
				min: 1,
				max: 22,
				hint: "Default is 19. Higher levels shrink the output and take longer.",
				tooltip: "How hard zstd works to shrink each block.",
			},
			deleteSourceField(),
		],
		outputRows: outputRows({ template: true }),
		showVerify: true,
		verifyLabel: "Verify after conversion",
		actionNote:
			"Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		deriveOutput: (input) => deriveX1zPath(input),
		buildArgs: (store, item, taskId) =>
			runArgs(
				"x1z.compress",
				item.path,
				outPath(store, deriveX1zPath(item.path)),
				{ level: store.level, ...commonOptions(store) },
				false,
				taskId,
			),
		chips: (s) => `level ${s.level}`,
	},

	{
		op: "compress",
		console: "ps3",
		opLabel: "ps3 compress",
		storeId: "ps3-compress",
		useStore: usePs3CompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Compress to ZAR",
		subtitle: "Packs the folder of an unpacked PS3 disc into one .zar.",
		dropText: "Drop PS3 game folders, or a folder of them",
		acceptedExts: [],
		browseDirectory: true,
		folderMarker: "PS3_DISC.SFB",
		fields: [...recursiveFields("game folder"), deleteSourceField(true)],
		note: "No RPCS3 release opens a .zar yet, so keep the original folder. A game folder is the one that holds PS3_DISC.SFB and PS3_GAME, from a decrypted disc. For an ISO, use the CD / DVD page. It writes a CHD, which RPCS3 0.0.44-20801 and newer opens.",
		outputRows: outputRows({ template: true, report: "field" }),
		showVerify: true,
		verifyLabel: "Compute output hash",
		actionNote:
			"Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		deriveOutput: (input) => deriveFolderZarPath(input),
		buildArgs: (store, item, taskId) =>
			runArgs(
				"ps3.compress",
				item.path,
				outPath(store, deriveFolderZarPath(item.path)),
				commonOptions(store, true),
				false,
				taskId,
				store.reportFile || null,
			),
		chips: () => "",
	},

	{
		op: "compress",
		console: "ps5",
		opLabel: "ps5 compress",
		storeId: "ps5-compress",
		useStore: usePs5CompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Compress to ZAR",
		subtitle: "Packs the folder of an unpacked PS5 game into one .zar.",
		dropText: "Drop PS5 game folders, or a folder of them",
		acceptedExts: [],
		browseDirectory: true,
		folderMarker: "eboot.bin",
		folderAlsoHolds: "sce_sys/param.json",
		fields: [...recursiveFields("game folder"), deleteSourceField(true)],
		note: "SharpEmu opens the .zar without unpacking it. A game folder is the one that holds eboot.bin and sce_sys/param.json, from a decrypted dump. PS5 .pkg files are not converted.",
		outputRows: outputRows({ template: true, report: "field" }),
		showVerify: true,
		verifyLabel: "Compute output hash",
		actionNote:
			"Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		deriveOutput: (input) => deriveFolderZarPath(input),
		buildArgs: (store, item, taskId) =>
			runArgs(
				"ps5.compress",
				item.path,
				outPath(store, deriveFolderZarPath(item.path)),
				commonOptions(store, true),
				false,
				taskId,
				store.reportFile || null,
			),
		chips: () => "",
	},

	// Rendered by BundleView (see pages/[op]/[console].vue), not OpPage: Wii U
	// bundles are N inputs to one .wua, grouped by title ID.
	{
		op: "compress",
		console: "wup",
		opLabel: "wup compress",
		storeId: "wup-compress",
		useStore: useWupCompressStore,
		command: "cmd_run",
		resultKind: "convert",
		title: "Bundle to WUA",
		subtitle:
			"Packs base game, update and DLC into one Cemu-ready .wua archive. One bundle, one job.",
		dropText:
			"Drop NUS or loadiine title folders, or .wud / .wux disc images. Base, update and DLC are detected by title ID. Disc master keys are optional: the built-in key database is used if none is set",
		acceptedExts: ["wud", "wux"],
		browseFilters: [{ name: "Disc image", extensions: ["wud", "wux"] }],
		browseAlsoDirectory: true,
		progressKey: "wup-compress",
		fields: [],
		outputRows: [templateRow("Replaces each bundle's Output file.")],
		actionNote:
			"Each bundle is one queue job producing one .wua. The orphan DLC stays staged until you add its base or remove it.",
		// BundleView builds the real per-bundle payload; this only backs the CLI
		// echo for a single staged title.
		buildArgs: (store, item, taskId) =>
			withTemplate(store, runArgs(
				"wup.compress",
				null,
				deriveWuaPath(item.path),
				{
					level: store.level,
					inputs: [item.path],
					on_conflict: store.onConflict,
					skip_space_check: store.skipSpaceCheck,
					delete_source: store.deleteSource,
				},
				false,
				taskId,
			)),
		chips: (s) => `level ${s.level}`,
	},
	nxPackDef("nx"),
	nxPackDef("nx2"),
];
