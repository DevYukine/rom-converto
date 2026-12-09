import { NX_KEYS_AUTO, NX_KEYS_TOOLTIP, commonOptions, deleteSourceField, directoryConflict, recursiveFields, runArgs, runnerDerivedOutput, templateIsActive, type OpDef } from "./types";
import { nxKeysColor, nxKeysDisplay } from "./nx-keys";
import { useCtrDecryptStore } from "~/stores/ctr-decrypt";
import { useWupDecryptStore } from "~/stores/wup-decrypt";
import { usePs3DecryptStore } from "~/stores/ps3-decrypt";
import { useNtrDecryptStore } from "~/stores/ntr-decrypt";
import { useNxDecryptStore } from "~/stores/nx-decrypt";
import { useNxFirmwareDecryptStore } from "~/stores/nx-firmware-decrypt";
import { basename, deriveDecryptedPath, deriveDnspPath, hasArchiveExt, withOutputDir } from "~/composables/useDerivedPath";

const ARCHIVE_EXTS = ["zip", "7z", "rar", "tar", "tgz", "gz"];

function deriveDecryptedWupPath(input: string): string {
	const trimmed = input.replace(/[\\/]+$/, "");
	return `${trimmed}_decrypted`;
}

const ctr: OpDef = {
	op: "decrypt",
	console: "ctr",
	opLabel: "Decrypt",
	storeId: "ctr-decrypt",
	useStore: useCtrDecryptStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decrypt 3DS ROMs",
	subtitle: "Removes encryption for emulator use.",
	dropText: "Drop encrypted .3ds, .cci or .cia files or folders. Encryption state is detected automatically",
	acceptedExts: ["cia", "3ds", "cci", "cxi", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "3DS", extensions: ["cia", "3ds", "cci", "cxi"] }],
	fields: [
		{
			kind: "kv",
			key: "accepts",
			label: "Accepts",
			display: () => ".cia .3ds .cci .cxi",
			tooltip: "The format is auto detected from the file contents, so any of these can be dropped in.",
		},
		...recursiveFields(),
	],
	note: "Format and encryption state are detected automatically. Seeds resolve locally from seeddb.bin, falling back to Nintendo's API.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.outputDir || "",
			placeholder: "Same as source",
			value: (s) => s.outputDir,
			set: (s, v) => { s.outputDir = v; },
			tooltip: "Where the decrypted file is written. Leave empty to write it next to the source file.",
		},
		{
			kind: "text",
			label: "Filename",
			display: () => "{name}.decrypted.{ext}",
			tooltip: "The suffix keeps the output from colliding with the source.",
		},
	],
	actionNote: "Already-decrypted files are skipped automatically and never queued.",
	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveDecryptedPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveDecryptedPath);
		return runArgs(
			"ctr.decrypt",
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

const wup: OpDef = {
	op: "decrypt",
	console: "wup",
	opLabel: "Decrypt",
	storeId: "wup-decrypt",
	useStore: useWupDecryptStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decrypt NUS title",
	subtitle:
		"Decrypts a Wii U NUS directory into a loadiine-shaped meta/code/content tree Cemu can install or load directly.",
	dropText: "Drop a NUS title directory (title.tmd + title.tik + .app, or the tmd.<N> community layout)",
	acceptedExts: [],
	singleInput: true,
	browseDirectory: true,
	progressKey: "wup-decrypt",
	fields: [
		{
			kind: "kv",
			key: "titleKey",
			label: "Title key",
			display: () => "derived when no ticket",
			tooltip: "Title key is derived from the title id when no ticket is present.",
		},
	],
	note: "Canonical NUS layouts (title.tmd + title.tik + {id}.app) and community layouts (tmd.<N> + optional cetk.<N>) both work.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.output || "",
			placeholder: "<input>_decrypted",
			value: (s) => s.output,
			set: (s, v) => { s.output = v; },
			tooltip: "Where the decrypted folder tree is written. Created if missing. Leave empty to use the input name with a _decrypted suffix.",
		},
		{
			kind: "text",
			label: "Layout",
			display: () => "meta / code / content",
			tooltip: "The output is split into meta, code, and content folders, the layout Cemu expects.",
		},
	],
	renameDisabled: true,
	actionNote: "Already-decrypted files are skipped automatically and never queued.",
	buildArgs: (store, item, taskId) =>
		runArgs(
			"wup.decrypt",
			item.path,
			store.output || deriveDecryptedWupPath(item.path),
			{ on_conflict: directoryConflict(store.onConflict), skip_space_check: store.skipSpaceCheck },
			false,
			taskId,
		),
	chips: () => "",
};

const ps3: OpDef = {
	op: "decrypt",
	console: "ps3",
	opLabel: "Decrypt",
	storeId: "ps3-decrypt",
	useStore: usePs3DecryptStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decrypt PS3 ISO",
	subtitle: "Removes disc encryption for emulator use.",
	dropText: "Drop encrypted .iso files or folders. Without a key file, uses a sibling .dkey or .key, then ps3_disc.keys, then the built-in database",
	acceptedExts: ["iso", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "PS3 ISO", extensions: ["iso"] }],
	fields: [
		{
			kind: "file",
			key: "key",
			label: "Disc key",
			filters: [{ name: "Disc key", extensions: ["dkey", "key", "keys"] }],
			display: (s) => (s.key ? `${basename(s.key)} ✓` : ""),
			placeholder: "Automatic (sibling .dkey or .key, ps3_disc.keys, database)",
			tooltip: "A .dkey, a raw 16-byte .key, or a disc key list such as ps3_disc.keys. Only this file is used, and each disc takes the key from it that decrypts the disc. When left empty, a sibling <input>.dkey or <input>.key is tried, then ps3_disc.keys beside the ISO, the app, the current folder or the config folder, then the built-in database by the disc's title ID.",
		},
		{
			kind: "toggle",
			key: "skipProbe",
			label: "Skip verification probe",
			tooltip:
				"Skips the encryption and disc-key check before converting. Use if a correct key is rejected because the disc's sampled sectors are all compressed data.",
		},
		...recursiveFields(),
		deleteSourceField(),
	],
	note: "The data key comes from the key field above, else a sibling <input>.dkey or <input>.key, else ps3_disc.keys, else the built-in database by title ID.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.outputDir || "",
			placeholder: "Same as source",
			value: (s) => s.outputDir,
			set: (s, v) => { s.outputDir = v; },
			tooltip: "Where the decrypted file is written. Leave empty to write it next to the source file.",
		},
		{
			kind: "text",
			label: "Filename",
			display: () => "{name}.decrypted.{ext}",
			tooltip: "The suffix keeps the output from colliding with the source.",
		},
	],
	actionNote: "Already-decrypted files are detected and skipped during conversion.",
	deriveOutput: (input) => deriveDecryptedPath(input, "iso"),
	buildArgs: (store, item, taskId) =>
		runArgs(
			"ps3.decrypt",
			item.path,
			templateIsActive(store)
				? null
				: withOutputDir(deriveDecryptedPath(item.path, "iso"), store.outputDir || ""),
			{ key: store.key || null, skip_probe: store.skipProbe, ...commonOptions(store) },
			false,
			taskId,
		),
	chips: (store) => (store.key ? "key set" : "no key"),
};

const ntr: OpDef = {
	op: "decrypt",
	console: "ntr",
	opLabel: "Decrypt",
	storeId: "ntr-decrypt",
	useStore: useNtrDecryptStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decrypt Nintendo DS ROMs",
	subtitle: "Removes encryption for emulator use.",
	dropText: "Drop encrypted .nds files or folders. Encryption state is detected automatically",
	acceptedExts: ["nds", "dsi", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "Nintendo DS", extensions: ["nds", "dsi"] }],
	fields: [...recursiveFields()],
	note: "Only the KEY1 secure area is rewritten; homebrew ROMs without a secure area are skipped.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.outputDir || "",
			placeholder: "Same as source",
			value: (s) => s.outputDir,
			set: (s, v) => { s.outputDir = v; },
			tooltip: "Where the decrypted file is written. Leave empty to write it next to the source file.",
		},
		{
			kind: "text",
			label: "Filename",
			display: () => "{name}.decrypted.{ext}",
			tooltip: "The suffix keeps the output from colliding with the source.",
		},
	],
	actionNote: "Already-decrypted files are skipped automatically and never queued.",
	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveDecryptedPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveDecryptedPath);
		return runArgs(
			"ntr.decrypt",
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

const nx: OpDef = {
	op: "decrypt",
	console: "nx",
	opLabel: "Decrypt",
	storeId: "nx-decrypt",
	useStore: useNxDecryptStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decrypt for NxEmu",
	subtitle: "Writes DNSP / DXCI files with every NCA in plaintext.",
	dropText: "Drop .nsp or .xci files or folders",
	acceptedExts: ["nsp", "xci", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "NSP/XCI", extensions: ["nsp", "xci"] }],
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
	],
	note: "Needs prod.keys. Bundled tickets supply title keys. NSZ / XCZ must be decompressed first.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.outputDir || "",
			placeholder: "Same as source",
			value: (s) => s.outputDir,
			set: (s, v) => { s.outputDir = v; },
			tooltip: "Where the decrypted file is written. Leave empty to write it next to the source file.",
		},
		{
			kind: "template",
			label: "Template",
			display: (s) => s.outputTemplate || "",
			placeholder: "None",
			set: (s, v) => { s.outputTemplate = v; },
			tooltip:
				"Optional filename pattern built from tokens like {title}, {titleId}, {region}, {console}, {serial}, {version}, {displayVersion}, {contentType}, {baseTitleId}, {disc}, {contentId}, {ext}, and {basename}. Values come from the file's extracted metadata; a token that can't be resolved falls back to the input's plain filename. Combined with the output directory above.",
		},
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
	actionNote: "Output only loads in NxEmu; other emulators keep using the encrypted NSP / XCI.",
	// An archive's member decides between .dnsp and .dxci, so no hint is
	// shown for it; the runner names the file.
	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveDnspPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveDnspPath);
		return runArgs(
			"nx.decrypt",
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

const nxFirmware: OpDef = {
	op: "decrypt",
	console: "nx-firmware",
	opLabel: "Decrypt",
	storeId: "nx-firmware-decrypt",
	useStore: useNxFirmwareDecryptStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Decrypt Switch firmware for NxEmu",
	subtitle: "Writes a DNSP with every firmware NCA in plaintext.",
	dropText: "Drop a firmware folder or .zip",
	acceptedExts: [],
	browseFilters: [{ name: "Firmware", extensions: ["zip"] }],
	browseAlsoDirectory: true,
	singleInput: true,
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
	],
	note: "Needs prod.keys. Takes a firmware folder or .zip of .nca files.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.outputDir || "",
			placeholder: "Same as source",
			value: (s) => s.outputDir,
			set: (s, v) => { s.outputDir = v; },
			tooltip: "Where the decrypted firmware is written. Leave empty to write it next to the source. The file is named after the firmware folder or zip.",
		},
	],
	showConflict: true,
	actionNote: "Output only loads in NxEmu.",
	buildArgs: (store, item, taskId) =>
		runArgs(
			"nx.decrypt_firmware",
			item.path,
			null,
			{
				keys: store.keys || null,
				output_dir: store.outputDir || null,
				on_conflict: store.onConflict,
				skip_space_check: store.skipSpaceCheck,
			},
			false,
			taskId,
		),
	chips: (store) => (store.keys ? "keys" : ""),
};

export const decryptOps: OpDef[] = [ctr, wup, ps3, ntr, nx, nxFirmware];
