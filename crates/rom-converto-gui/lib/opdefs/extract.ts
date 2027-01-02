import type { RunOptions } from "~/types";
import { nxKeysColor, nxKeysDisplay } from "./nx-keys";
import { nxUnpackDef } from "./nx-archive";
import {
	NX_KEYS_AUTO,
	NX_KEYS_TOOLTIP,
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
	type OutputRow,
	type RunPayload,
} from "./types";
import { useCtrDecompressStore } from "~/stores/ctr-decompress";
import { useDolDecompressStore } from "~/stores/dol-decompress";
import { useRvlDecompressStore } from "~/stores/rvl-decompress";
import { useNxDecompressStore } from "~/stores/nx-decompress";
import { useNxExtractStore } from "~/stores/nx-extract";
import { useChdExtractStore } from "~/stores/chd-extract";
import { useCsoDecompressStore } from "~/stores/cso-decompress";
import { useXboxExtractStore } from "~/stores/xbox-extract";
import { useXenonExtractStore } from "~/stores/xenon-extract";
import { useX1zExtractStore } from "~/stores/x1z-extract";
import { usePs3ExtractStore } from "~/stores/ps3-extract";
import { usePs4ExtractStore } from "~/stores/ps4-extract";
import { usePs5ExtractStore } from "~/stores/ps5-extract";
import { usePspExtractStore } from "~/stores/psp-extract";
import { useVitaExtractStore } from "~/stores/vita-extract";
import {
	basename,
	deriveDecompressedPath,
	deriveDiscPath,
	deriveDiscIsoPath,
	deriveExtractDir,
	deriveNspPath,
	deriveNxExtractDir,
	dirName,
	hasArchiveExt,
	withOutputDir,
} from "~/composables/useDerivedPath";

function outputRows(): OutputRow[] {
	return [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.outputDir || "",
			placeholder: "Same as source",
			value: (s) => s.outputDir,
			set: (s, v) => { s.outputDir = v; },
			tooltip: "Where extracted files are written. Leave empty to write each output next to its source file.",
		},
		templateRow(),
	];
}

function outputRowsWithReport(): OutputRow[] {
	return [
		...outputRows(),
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

const EXTRACT_DIR_TOOLTIP =
	"Where the extracted files are written. Leave empty to create a folder next to the input file.";

const ARCHIVE_EXTS = ["zip", "7z", "rar", "tar", "tgz", "gz"];

const ctr: OpDef = {
	op: "extract",
	console: "ctr",
	opLabel: "Extract",
	storeId: "ctr-decompress",
	useStore: useCtrDecompressStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decompress / Extract",
	subtitle: "Restores the raw image from a compressed container.",
	dropText: "Drop compressed files or folders",
	acceptedExts: ["zcia", "zcci", "zcxi", "z3dsx", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "Compressed 3DS", extensions: ["zcia", "zcci", "zcxi", "z3dsx"] }],
	fields: [
		{
			kind: "kv",
			key: "accepts",
			label: "Accepts",
			display: () => ".zcia .zcci .zcxi .z3dsx",
			tooltip: "Restores a Z3DS compressed CIA, CCI, CXI, or 3DSX file to its original format.",
		},
		...recursiveFields(),
		deleteSourceField(),
	],
	note: "Restores the original ROM byte-identically.",
	outputRows: outputRows(),
	actionNote: "Extraction never overwrites the compressed source.",
	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveDecompressedPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveDecompressedPath);
		return runArgs(
			"ctr.decompress",
			item.path,
			derived.output,
			{
				...derived.options,
				...commonOptions(store),
			},
			false,
			taskId,
		);
	},
	chips: () => "",
};

const dol: OpDef = {
	op: "extract",
	console: "dol",
	opLabel: "Extract",
	storeId: "dol-decompress",
	useStore: useDolDecompressStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decompress / Extract",
	subtitle: "Restores the raw image from a compressed container.",
	dropText: "Drop compressed files or folders",
	acceptedExts: ["rvz", "gcz", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "GameCube discs", extensions: ["rvz", "gcz"] }],
	progressKey: "dol-decompress",
	fields: [
		{
			kind: "toggle",
			key: "skipVerify",
			label: "Skip verify",
			tooltip: "Skip the integrity check before converting GCZ or NKit input.",
		},
		...recursiveFields(),
		deleteSourceField(),
	],
	note: "RVZ input restores the decoded disc byte-identically. NKit GCZ rebuilds omitted data. Use Convert for NKit ISO input.",
	outputRows: outputRows(),
	actionNote: "Extraction never overwrites the compressed source.",
	deriveOutput: deriveDiscIsoPath,
	buildArgs: (store, item, taskId) =>
		runArgs(
			"dol.decompress",
			item.path,
			templateIsActive(store) ? null : withOutputDir(deriveDiscIsoPath(item.path), store.outputDir || ""),
			{ ...(store.skipVerify ? { skip_verify: true } : {}), ...commonOptions(store) },
			false,
			taskId,
			store.reportFile || null,
		),
	chips: () => "",
};

const rvl: OpDef = {
	op: "extract",
	console: "rvl",
	opLabel: "Extract",
	storeId: "rvl-decompress",
	useStore: useRvlDecompressStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decompress / Extract",
	subtitle: "Restores the raw image from a compressed container.",
	dropText: "Drop compressed files or folders",
	acceptedExts: ["rvz", "gcz", "wia", "wbfs", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "Wii discs", extensions: ["rvz", "gcz", "wia", "wbfs"] }],
	progressKey: "rvl-decompress",
	fields: [
		{
			kind: "segmented",
			key: "format",
			label: "Output format",
			options: [
				{ label: "ISO", value: "iso" },
				{ label: "WBFS", value: "wbfs" },
			],
			tooltip: "WBFS is the format Wii disc loaders and USB drives expect; ISO is a plain, unwrapped disc image.",
		},
		{
			kind: "toggle",
			key: "skipVerify",
			label: "Skip verify",
			tooltip: "Skip the integrity check before converting GCZ, WIA, or NKit input.",
		},
		...recursiveFields(),
		deleteSourceField(),
	],
	note: "RVZ input restores the decoded disc byte-identically. WBFS and NKit GCZ rebuild omitted data. Use Convert for NKit ISO input.",
	outputRows: outputRows(),
	actionNote: "Extraction never overwrites the compressed source.",
	deriveOutput: (input, store) => deriveDiscPath(input, store.format),
	buildArgs: (store, item, taskId) =>
		runArgs(
			"rvl.decompress",
			item.path,
			templateIsActive(store) ? null : withOutputDir(deriveDiscPath(item.path, store.format), store.outputDir || ""),
			{ ...(store.skipVerify ? { skip_verify: true } : {}), ...commonOptions(store) },
			false,
			taskId,
			store.reportFile || null,
		),
	chips: (store) => (store.format === "wbfs" ? "wbfs" : ""),
};

const nx: OpDef = {
	op: "extract",
	console: "nx",
	opLabel: "Extract",
	storeId: "nx-decompress",
	useStore: useNxDecompressStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decompress / Extract",
	subtitle: "Restores the raw image from a compressed container.",
	dropText: "Drop compressed files or folders",
	acceptedExts: ["nsz", "xcz", "ncz", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "NSZ/XCZ", extensions: ["nsz", "xcz", "ncz"] }],
	fields: [
		{
			kind: "file",
			key: "keys",
			label: "prod.keys",
			tooltip: NX_KEYS_TOOLTIP,
			filters: [{ name: "prod.keys", extensions: ["keys", "txt"] }],
			display: nxKeysDisplay,
			placeholder: NX_KEYS_AUTO,
			color: nxKeysColor,
		},
		...recursiveFields(),
		deleteSourceField(),
	],
	note: "Output is byte-identical to the original installable NSP / XCI.",
	outputRows: outputRows(),
	actionNote: "Extraction never overwrites the compressed source.",
	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveNspPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveNspPath);
		return runArgs(
			"nx.decompress",
			item.path,
			derived.output,
			{
				keys: store.keys || null,
				...derived.options,
				...commonOptions(store),
			},
			false,
			taskId,
			store.reportFile || null,
		);
	},
	chips: (store) => (store.keys ? "keys" : ""),
};

// Both toggles on is the runner's default, so it sends neither option.
function extractParts(store: OpStore): Partial<RunOptions> {
	if (store.romfs === store.exefs) return {};
	return store.romfs ? { romfs: true } : { exefs: true };
}

const NX_EXTRACT_NO_PARTS = "Turn on RomFS or ExeFS to extract.";

function extractBlocked(store: OpStore): string | null {
	return store.romfs || store.exefs ? null : NX_EXTRACT_NO_PARTS;
}

const nxExtract: OpDef = {
	op: "extract",
	console: "nx-extract",
	opLabel: "Extract",
	storeId: "nx-extract",
	useStore: () => useNxExtractStore(),
	command: "cmd_run",
	resultKind: "text",

	title: "Extract Switch RomFS/ExeFS",
	subtitle: "Extracts RomFS and ExeFS from base games, updates and DLC.",
	dropText: "Drop NSP, XCI, NSZ or XCZ files to extract",
	acceptedExts: ["nsp", "xci", "nsz", "xcz", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "Switch container", extensions: ["nsp", "xci", "nsz", "xcz", ...ARCHIVE_EXTS] }],
	progressKey: "nx-extract",

	fields: [
		{
			kind: "toggle",
			key: "romfs",
			label: "RomFS",
			tooltip: "Extract the RomFS of each title into <TITLE ID>/romfs.",
		},
		{
			kind: "toggle",
			key: "exefs",
			label: "ExeFS",
			tooltip: "Extract the ExeFS of each title into <TITLE ID>/exefs. DLC has no ExeFS.",
			note: (store) => extractBlocked(store) ?? false,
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
	],
	note: "Add a base game with its update and DLC to extract them together. A lone update has no RomFS.",
	outputRows: [
		{
			kind: "directory",
			label: "Output directory",
			display: (store) => store.outputDir || "",
			placeholder: "<input>",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip:
				"Where the <TITLE ID> folders are written. Leave empty to use a folder named after the first input, next to it. With a template, this is the parent folder the template's folder goes into.",
		},
		templateRow(),
	],

	renameDisabled: true,
	showConflict: true,
	showDryRun: true,
	actionNote: "All staged files extract in one queue job.",
	runBlocked: extractBlocked,

	deriveOutput: (input, store) => store.outputDir || deriveNxExtractDir(input),
	buildArgs: (store, item, taskId) => extractArgs(store, [item.path], taskId),
	buildArgsAll: (store, items, taskId) =>
		extractArgs(store, items.map((i) => i.path), taskId),
	chips: () => "",
};

// Every staged file extracts in one job, so the first input names the job and
// the rest travel in `options.inputs`.
function extractArgs(store: OpStore, inputs: string[], taskId: string): RunPayload {
	return withTemplate(store, runArgs(
		"nx.extract",
		inputs[0] ?? null,
		store.outputDir || (inputs[0] ? deriveNxExtractDir(inputs[0]) : ""),
		{
			inputs,
			...extractParts(store),
			keys: store.keys || null,
			on_conflict: directoryConflict(store.onConflict),
			skip_space_check: store.skipSpaceCheck,
		},
		false,
		taskId,
	));
}

const chd: OpDef = {
	op: "extract",
	console: "chd",
	opLabel: "Extract",
	storeId: "chd-extract",
	useStore: useChdExtractStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decompress / Extract",
	subtitle: "Restores the raw image from a compressed container.",
	dropText: "Drop compressed files or folders",
	acceptedExts: ["chd", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "CHD", extensions: ["chd"] }],
	fields: [
		{
			kind: "file",
			key: "parent",
			label: "Parent CHD",
			filters: [{ name: "CHD", extensions: ["chd"] }],
			display: (s) => (s.parent ? basename(s.parent) : ""),
			placeholder: "None",
			tooltip:
				"Some CHDs are delta files that only store the differences against a base image. Pick that base CHD here so the full data can be rebuilt.",
		},
		...recursiveFields(),
	],
	note: "CD-mode CHDs extract to .cue plus one .bin per track, DVD-mode (PS2/PSP) to .iso. The mode is read from the file.",
	outputRows: outputRowsWithReport(),
	actionNote: "Extraction never overwrites the compressed source.",
	// No explicit output: only the backend can read the CHD's mode and name a
	// .cue (CD) or .iso (DVD). The input folder is the default directory so the
	// config's [chd] output_dir cannot redirect it, and so the echoed CLI gets
	// the --output-dir it requires.
	buildArgs: (store, item, taskId) =>
		runArgs(
			"chd.extract",
			item.path,
			null,
			{
				parent: store.parent || null,
				...commonOptions(store),
				// Spread before output_dir so a template keeps the input folder
				// instead of the template's null wiping the echoed --output-dir
				// the CLI requires here.
				output_dir: store.outputDir || dirName(item.path) || null,
			},
			false,
			taskId,
			store.reportFile || null,
		),
	chips: (store) => (store.parent ? "parent" : ""),
};

const cso: OpDef = {
	op: "extract",
	console: "cso",
	opLabel: "Extract",
	storeId: "cso-decompress",
	useStore: useCsoDecompressStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decompress / Extract",
	subtitle: "Restores the raw image from a compressed container.",
	dropText: "Drop compressed files or folders",
	acceptedExts: ["cso", "zso", "dax", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "CSO/ZSO/DAX", extensions: ["cso", "zso", "dax"] }],
	fields: [
		{
			kind: "kv",
			key: "accepts",
			label: "Accepts",
			display: () => ".cso .zso .dax",
			tooltip:
				"Restores a CSO, ZSO, or DAX compressed disc image to a plain ISO. The container type is detected by its contents, not its extension.",
		},
		...recursiveFields(),
		deleteSourceField(),
	],
	note: "Container detected by magic, not extension. DAX (PSP legacy) is decode-only.",
	outputRows: outputRowsWithReport(),
	actionNote: "Extraction never overwrites the compressed source.",
	deriveOutput: deriveDiscIsoPath,
	buildArgs: (store, item, taskId) =>
		runArgs(
			"cso.decompress",
			item.path,
			templateIsActive(store) ? null : withOutputDir(deriveDiscIsoPath(item.path), store.outputDir || ""),
			commonOptions(store),
			false,
			taskId,
			store.reportFile || null,
		),
	chips: () => "",
};

const xbox: OpDef = {
	op: "extract",
	console: "xbox",
	opLabel: "Extract",
	storeId: "xbox-extract",
	useStore: useXboxExtractStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Extract XISO",
	subtitle: "Walks the disc's file tree and writes every file to a folder.",
	dropText: "Drop .xiso or .iso files or folders",
	acceptedExts: ["xiso", "iso", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "XISO", extensions: ["xiso", "iso"] }],
	fields: recursiveFields(),
	outputRows: directoryOutputRows(EXTRACT_DIR_TOOLTIP),
	renameDisabled: true,
	actionNote: "Extraction never overwrites the source image.",
	deriveOutput: deriveExtractDir,
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"xbox.extract",
			item.path,
			withOutputDir(deriveExtractDir(item.path), store.outputDir || ""),
			{ on_conflict: directoryConflict(store.onConflict), skip_space_check: store.skipSpaceCheck },
			false,
			taskId,
		)),
	chips: () => "",
};

const xenon: OpDef = {
	op: "extract",
	console: "xenon",
	opLabel: "Extract",
	storeId: "xenon-extract",
	useStore: useXenonExtractStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Extract ZArchive",
	subtitle: "Writes every file in the archive to a folder.",
	dropText: "Drop .zar files or folders",
	acceptedExts: ["zar", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "ZArchive", extensions: ["zar"] }],
	fields: recursiveFields(),
	outputRows: directoryOutputRows(EXTRACT_DIR_TOOLTIP),
	renameDisabled: true,
	actionNote: "Extraction never overwrites the source archive.",
	deriveOutput: deriveExtractDir,
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"xenon.extract",
			item.path,
			withOutputDir(deriveExtractDir(item.path), store.outputDir || ""),
			{ on_conflict: directoryConflict(store.onConflict), skip_space_check: store.skipSpaceCheck },
			false,
			taskId,
		)),
	chips: () => "",
};

const x1z: OpDef = {
	op: "extract",
	console: "x1z",
	opLabel: "Extract",
	storeId: "x1z-extract",
	useStore: useX1zExtractStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Extract X1Z",
	subtitle: "Writes every file of a base game or DLC to a folder.",
	dropText: "Drop .x1z files or folders",
	acceptedExts: ["x1z", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "X1Z", extensions: ["x1z"] }],
	fields: recursiveFields(),
	outputRows: directoryOutputRows(EXTRACT_DIR_TOOLTIP),
	renameDisabled: true,
	actionNote: "Extraction never overwrites the source file.",
	deriveOutput: deriveExtractDir,
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"x1z.extract",
			item.path,
			withOutputDir(deriveExtractDir(item.path), store.outputDir || ""),
			{ on_conflict: directoryConflict(store.onConflict), skip_space_check: store.skipSpaceCheck },
			false,
			taskId,
		)),
	chips: () => "",
};

const ps3: OpDef = {
	op: "extract",
	console: "ps3",
	opLabel: "Extract",
	storeId: "ps3-extract",
	useStore: usePs3ExtractStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Extract ZArchive",
	subtitle: "Writes every file and folder in a PS3 archive to a game folder.",
	dropText: "Drop .zar files or folders",
	acceptedExts: ["zar", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "ZArchive", extensions: ["zar"] }],
	fields: recursiveFields(),
	outputRows: directoryOutputRows(EXTRACT_DIR_TOOLTIP),
	renameDisabled: true,
	actionNote: "Extraction never overwrites the source archive.",
	deriveOutput: deriveExtractDir,
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"ps3.extract",
			item.path,
			withOutputDir(deriveExtractDir(item.path), store.outputDir || ""),
			{ on_conflict: directoryConflict(store.onConflict), skip_space_check: store.skipSpaceCheck },
			false,
			taskId,
		)),
	chips: () => "",
};

const ps4: OpDef = {
	op: "extract",
	console: "ps4",
	opLabel: "Extract",
	storeId: "ps4-extract",
	useStore: usePs4ExtractStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Extract ZArchive",
	subtitle: "Writes every file and folder in a PS4 archive to a game folder.",
	dropText: "Drop .zar files or folders",
	acceptedExts: ["zar", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "ZArchive", extensions: ["zar"] }],
	fields: recursiveFields(),
	outputRows: directoryOutputRows(EXTRACT_DIR_TOOLTIP),
	renameDisabled: true,
	actionNote: "Extraction never overwrites the source archive.",
	deriveOutput: deriveExtractDir,
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"ps4.extract",
			item.path,
			withOutputDir(deriveExtractDir(item.path), store.outputDir || ""),
			{ on_conflict: directoryConflict(store.onConflict), skip_space_check: store.skipSpaceCheck },
			false,
			taskId,
		)),
	chips: () => "",
};

const ps5: OpDef = {
	op: "extract",
	console: "ps5",
	opLabel: "Extract",
	storeId: "ps5-extract",
	useStore: usePs5ExtractStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Extract ZArchive",
	subtitle: "Writes every file and folder in a PS5 archive to a game folder.",
	dropText: "Drop .zar files or folders",
	acceptedExts: ["zar", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "ZArchive", extensions: ["zar"] }],
	fields: recursiveFields(),
	outputRows: directoryOutputRows(EXTRACT_DIR_TOOLTIP),
	renameDisabled: true,
	actionNote: "Extraction never overwrites the source archive.",
	deriveOutput: deriveExtractDir,
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"ps5.extract",
			item.path,
			withOutputDir(deriveExtractDir(item.path), store.outputDir || ""),
			{ on_conflict: directoryConflict(store.onConflict), skip_space_check: store.skipSpaceCheck },
			false,
			taskId,
		)),
	chips: () => "",
};

const psp: OpDef = {
	op: "extract",
	console: "psp",
	opLabel: "Extract",
	storeId: "psp-extract",
	useStore: usePspExtractStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Extract EBOOT.PBP",
	subtitle: "Writes every segment (SFO, icons, DATA.PSAR, ...) to a folder.",
	dropText: "Drop EBOOT.PBP files or folders",
	acceptedExts: ["pbp", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "PBP", extensions: ["pbp"] }],
	fields: recursiveFields(),
	note: "DATA.PSAR is written as stored: still encrypted for PSN (NPUMDIMG) images.",
	outputRows: directoryOutputRows(EXTRACT_DIR_TOOLTIP),
	renameDisabled: true,
	actionNote: "Extraction never overwrites the source file.",
	deriveOutput: deriveExtractDir,
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"psp.extract",
			item.path,
			withOutputDir(deriveExtractDir(item.path), store.outputDir || ""),
			{ on_conflict: directoryConflict(store.onConflict), skip_space_check: store.skipSpaceCheck },
			false,
			taskId,
		)),
	chips: () => "",
};

const vita: OpDef = {
	op: "extract",
	console: "vita",
	opLabel: "Extract",
	storeId: "vita-extract",
	useStore: useVitaExtractStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Extract PKG",
	subtitle: "Decrypts the item table and writes every file to a folder.",
	dropText: "Drop .pkg files or folders",
	acceptedExts: ["pkg", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "PKG", extensions: ["pkg"] }],
	fields: recursiveFields(),
	outputRows: directoryOutputRows(EXTRACT_DIR_TOOLTIP),
	renameDisabled: true,
	actionNote: "Extraction never overwrites the source file.",
	deriveOutput: deriveExtractDir,
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"vita.extract",
			item.path,
			withOutputDir(deriveExtractDir(item.path), store.outputDir || ""),
			{ on_conflict: directoryConflict(store.onConflict), skip_space_check: store.skipSpaceCheck },
			false,
			taskId,
		)),
	chips: () => "",
};

export const extractOps: OpDef[] = [ctr, dol, rvl, nx, nxExtract, nxUnpackDef("nx"), nxUnpackDef("nx2"), chd, cso, xbox, xenon, x1z, ps3, ps4, ps5, psp, vita];
