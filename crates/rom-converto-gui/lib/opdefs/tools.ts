import { watch } from "vue";
import { useHashStore } from "~/stores/hash";
import { usePlaylistStore } from "~/stores/playlist";
import { useCueMergeStore } from "~/stores/cue-merge";
import { usePatchApplyStore } from "~/stores/patch-apply";
import { useCtrCdnToCiaStore } from "~/stores/ctr-cdn-to-cia";
import { useWupCdnToWuaStore } from "~/stores/wup-cdn-to-wua";
import { useRvlCdnToWadStore } from "~/stores/rvl-cdn-to-wad";
import { useCtrGenerateTicketStore } from "~/stores/ctr-generate-ticket";
import { useNxMergeStore } from "~/stores/nx-merge";
import { useNxSplitStore } from "~/stores/nx-split";
import { useNxExtractStore } from "~/stores/nx-extract";
import { useNxRebuildStore } from "~/stores/nx-rebuild";
import { useCtrBundleStore } from "~/stores/ctr-bundle";
import { useCtrUnbundleStore } from "~/stores/ctr-unbundle";
import { useTrimStore } from "~/stores/trim";
import { useUntrimStore } from "~/stores/untrim";
import {
	basename,
	deriveCtrBundlePath,
	deriveCtrUnbundleDir,
	deriveMergedCuePath,
	deriveNxExtractDir,
	deriveNxMergedPath,
	deriveNxSplitDir,
	derivePatchedPath,
	deriveTrimmedPath,
	deriveUntrimmedPath,
	dirName,
	hasArchiveExt,
	stripArchiveExt,
	withOutputDir,
} from "~/composables/useDerivedPath";
import type { RunOptions } from "~/types";
import { nxKeysColor, nxKeysDisplay } from "./nx-keys";
import { NX_KEYS_AUTO, NX_KEYS_TOOLTIP, commonOptions, directoryConflict, directoryOutputRows, recursiveFields, runArgs, runnerDerivedOutput, templateIsActive, templateRow, withTemplate, type OpDef, type OpStore, type RunPayload } from "./types";

const ARCHIVE_EXTS = ["zip", "7z", "rar", "tar", "tgz", "gz"];

// hash.algos is a string[]; the Options card only renders toggle/kv/slider/etc.
// fields, so each algorithm gets a synthetic boolean accessor backed by the
// same array the store already exposes.
const ALGOS = ["crc32", "sha1", "md5", "sha256"] as const;
type Algo = (typeof ALGOS)[number];

function algoKey(algo: Algo): string {
	return `algo${algo.charAt(0).toUpperCase()}${algo.slice(1)}`;
}

function withAlgoToggles(store: OpStore): OpStore {
	for (const algo of ALGOS) {
		const key = algoKey(algo);
		if (Object.prototype.hasOwnProperty.call(store, key)) continue;
		Object.defineProperty(store, key, {
			configurable: true,
			enumerable: true,
			get: () => (store.algos as string[]).includes(algo),
			set: (v: boolean) => {
				const set = new Set(store.algos as string[]);
				if (v) set.add(algo);
				else set.delete(algo);
				store.algos = ALGOS.filter((a) => set.has(a));
			},
		});
	}
	return store;
}

function useHash(): OpStore {
	return withAlgoToggles(useHashStore());
}

// compress always requires decrypted content, so forcing decrypt on mirrors
// the old page's watcher instead of a silently-wrong combination.
function useCdnToCia(): OpStore {
	const store = useCtrCdnToCiaStore();
	watch(
		() => store.compress,
		(v) => {
			if (v) store.decrypt = true;
		},
	);
	return store;
}

const hash: OpDef = {
	op: "tools",
	console: "hash",
	opLabel: "Tools",
	storeId: "hash",
	useStore: useHash,
	command: "cmd_run",
	resultKind: "hash",

	title: "Hash files",
	subtitle: "Computes CRC32, SHA-1, MD5 and SHA-256 digests.",
	dropText: "Drop a file or a folder to hash",
	acceptedExts: [],
	browseAlsoDirectory: true,
	progressKey: "hash",

	fields: [
		{
			kind: "toggle",
			key: algoKey("crc32"),
			label: "CRC32",
			tooltip: "A fast 32-bit checksum, good for catching corruption or duplicates. Just a digest of the file bytes (of the known image inside an archive, else the archive itself), not a database lookup.",
		},
		{
			kind: "toggle",
			key: algoKey("sha1"),
			label: "SHA-1",
			tooltip: "A 160-bit hash, the digest most ROM hash sheets use. Just a digest of the file bytes (of the known image inside an archive, else the archive itself), not a database lookup.",
		},
		{
			kind: "toggle",
			key: algoKey("md5"),
			label: "MD5",
			tooltip: "A 128-bit hash, still common for file verification. Just a digest of the file bytes (of the known image inside an archive, else the archive itself), not a database lookup.",
		},
		{
			kind: "toggle",
			key: algoKey("sha256"),
			label: "SHA-256",
			tooltip: "A 256-bit hash with no known practical collisions, slower to compute than the others. Just a digest of the file bytes (of the known image inside an archive, else the archive itself), not a database lookup.",
		},
		{
			kind: "toggle",
			key: "recursive",
			label: "Recursive",
			tooltip: "Hashes every file inside the dropped folder, including subdirectories, instead of only a single file.",
		},
		{
			kind: "number",
			key: "maxDepth",
			label: "Max depth",
			placeholder: "Unlimited",
			visible: (store) => !!store.recursive,
			tooltip: "How many folder levels deep the scan goes. Leave blank for unlimited.",
		},
	],
	note: "All digests are computed in one streaming pass per file. Plain checksums only, no database lookup.",
	outputRows: [],

	showConflict: false,
	showDryRun: false,
	actionNote: "Runs in the global queue like everything else.",

	buildArgs: (store, item, taskId) =>
		runArgs(
			"hash",
			item.path,
			null,
			{
				algo: (store.algos as string[]).join(","),
				recursive: store.recursive,
				max_depth: store.recursive ? store.maxDepth : null,
			},
			false,
			taskId,
		),
	chips: (store) => `${(store.algos as string[]).join("+")}${store.recursive ? " · recursive" : ""}`,
};

const playlist: OpDef = {
	op: "tools",
	console: "playlist",
	opLabel: "Tools",
	storeId: "playlist",
	useStore: () => usePlaylistStore(),
	command: "cmd_run",
	resultKind: "text",

	title: "Generate playlists (.m3u)",
	subtitle: "Groups multi-disc sets into .m3u playlists.",
	dropText: "Drop a folder to scan for multi-disc sets",
	acceptedExts: [],
	browseDirectory: true,
	progressKey: "playlist",

	fields: [
		{
			kind: "segmented",
			key: "mode",
			label: "Playlist mode",
			hint: "Multiple writes an .m3u only for sets with 2+ discs. Always covers single-disc games too.",
			options: [
				{ label: "Multiple", value: "multiple" },
				{ label: "Always", value: "always" },
			],
		},
		{
			kind: "text",
			key: "extensions",
			label: "Extensions",
			placeholder: "cue,chd,iso,cso,zso",
			tooltip: "Comma-separated list of disc image extensions to scan for, for example cue,chd,iso,cso,zso.",
		},
		{
			kind: "number",
			key: "maxDepth",
			label: "Max depth",
			placeholder: "Unlimited",
			tooltip: "How many folder levels deep the scan goes. Leave blank for unlimited.",
		},
	],
	note: "Grouping follows standard disc-set naming tokens, filename-based only. A set mixing formats gets a warning.",
	outputRows: [
		{
			kind: "directory",
			label: "Output directory",
			display: (store) => store.outputDir || "",
			placeholder: "Same as source",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Write the generated .m3u files here instead of next to the disc images.",
		},
	],

	showConflict: true,
	showDryRun: false,
	actionNote: "Runs in the global queue like everything else.",

	buildArgs: (store, item, taskId) =>
		runArgs(
			"playlist.write",
			item.path,
			null,
			{
				output_dir: store.outputDir || null,
				playlist_mode: store.mode,
				extensions: store.extensions,
				max_depth: store.maxDepth,
				on_conflict: store.onConflict,
			},
			false,
			taskId,
		),
	chips: (store) => `mode:${store.mode}`,
};

// A save-dialog pick carries its own folder; keeping only the basename in
// `output` and the folder in `outputDir` lets a later Directory pick re-root
// the file instead of being silently ignored.
function setSavedFile(store: OpStore, value: string): void {
	store.output = basename(value);
	store.outputDir = dirName(value);
}

const merge: OpDef = {
	op: "tools",
	console: "merge",
	opLabel: "Tools",
	storeId: "cue-merge",
	useStore: () => useCueMergeStore(),
	command: "cmd_run",
	resultKind: "text",

	title: "Merge multi-bin",
	subtitle: "Merges a multi-bin .cue into one .bin/.cue pair.",
	dropText: "Drop a multi-bin .cue file",
	acceptedExts: ["cue"],
	browseFilters: [{ name: "CUE", extensions: ["cue"] }],
	progressKey: "cue-merge",

	fields: [],
	note: "Merges a multi-bin .cue into a single .bin/.cue pair for emulators that can't load split images.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (store) => store.outputDir || "",
			placeholder: "Same as source",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Directory the merged .cue and .bin pair is written into.",
		},
		{
			kind: "text",
			label: "File",
			display: (store) => store.output,
			placeholder: "Automatic",
			tooltip: "Filename for the merged .cue file, the .bin is named to match.",
		},
	],

	showConflict: true,
	showDryRun: true,
	actionNote: "Runs in the global queue like everything else.",

	deriveOutput: (input, store) => withOutputDir(store.output || deriveMergedCuePath(input), store.outputDir || dirName(input)),
	buildArgs: (store, item, taskId) =>
		runArgs(
			"cue.merge",
			item.path,
			withOutputDir(store.output || deriveMergedCuePath(item.path), store.outputDir || dirName(item.path)),
			{ on_conflict: store.onConflict, skip_space_check: store.skipSpaceCheck },
			false,
			taskId,
		),
	chips: (store) => `onConflict:${store.onConflict}`,
};

// Empty until a patch is chosen (and for archives, which the runner refuses),
// so neither the staged row nor the echo shows a bogus output.
function patchedOutput(input: string, store: OpStore): string {
	const name = derivePatchedPath(input, store.patchFile);
	return name ? withOutputDir(name, store.outputDir) : "";
}

const patchApply: OpDef = {
	op: "tools",
	console: "patch",
	opLabel: "Tools",
	storeId: "patch-apply",
	useStore: () => usePatchApplyStore(),
	command: "cmd_run",
	resultKind: "convert",

	title: "Apply patch",
	subtitle: "Applies an IPS, BPS, UPS, PPF, APS, RUP or xdelta patch to a ROM.",
	dropText: "Drop the ROM to patch",
	acceptedExts: [],
	singleInput: true,
	fields: [
		{
			kind: "file",
			key: "patchFile",
			label: "Patch file",
			filters: [{ name: "Patch files", extensions: ["aps", "bps", "ebp", "ips", "ips32", "ppf", "rup", "ups", "vcdiff", "xd3", "xdelta", "xdelta3"] }],
			placeholder: "Choose a patch file",
			display: (store) => store.patchFile ? basename(store.patchFile) : "",
			tooltip: "The patch to apply. BPS, UPS and RUP patches carry a source checksum and refuse a ROM that does not match; APS and PPF 2.0 check the source size; IPS has no source check.",
		},
	],
	note: "The patched copy is named after the patch with the ROM's extension (with a (patched) suffix when the names match) and goes into the chosen directory, or beside the ROM. The ROM itself is never modified. Archives are not accepted. Extract the ROM first.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (store) => store.outputDir || "",
			placeholder: "Same as source",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Where the patched file is written. Leave empty to write it next to the source file.",
		},
		templateRow("The tokens describe the ROM, not the patch, so pair a template with a different Directory: a name that lands on the ROM itself is refused."),
	],
	showConflict: true,
	showDryRun: true,
	actionNote: "Runs in the global queue like everything else.",

	deriveOutput: (input, store) => patchedOutput(input, store),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, (input) => derivePatchedPath(input, store.patchFile));
		return runArgs(
			"patch.apply",
			item.path,
			store.patchFile ? derived.output : null,
			{ ...derived.options, ...commonOptions(store), patch_file: store.patchFile || null },
			false,
			taskId,
		);
	},
	chips: (store) => `${store.patchFile ? basename(store.patchFile) : "no patch"} · onConflict:${store.onConflict}`,
};

const trim: OpDef = {
	op: "tools",
	console: "trim",
	opLabel: "Tools",
	storeId: "trim",
	useStore: () => useTrimStore(),
	command: "cmd_run",
	resultKind: "convert",

	title: "Trim GBA and DS ROMs",
	subtitle: "Removes the unused padding at the end of a ROM. Untrim restores the exact original.",
	dropText: "Drop .gba, .nds or .dsi files or folders",
	acceptedExts: ["gba", "nds", "dsi", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "GBA and DS ROMs", extensions: ["gba", "nds", "dsi"] }],

	fields: [...recursiveFields()],
	note: "A trimmed ROM does not match a DAT until it is untrimmed. Untrim a ROM before you patch it.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (store) => store.outputDir || "",
			placeholder: "Same as source",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Where the trimmed file is written. Leave empty to write it next to the source file.",
		},
		templateRow(),
		{
			kind: "text",
			label: "Filename",
			display: () => "{name}.trimmed.{ext}",
			tooltip: "The suffix keeps the output from colliding with the source.",
		},
	],

	showConflict: true,
	showDryRun: true,
	actionNote: "ROMs without padding and ROMs that are already trimmed are skipped.",

	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveTrimmedPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveTrimmedPath);
		return runArgs(
			"trim",
			item.path,
			derived.output,
			{ ...derived.options, ...commonOptions(store) },
			false,
			taskId,
		);
	},
	chips: () => "",
};

const untrim: OpDef = {
	op: "tools",
	console: "untrim",
	opLabel: "Tools",
	storeId: "untrim",
	useStore: () => useUntrimStore(),
	command: "cmd_run",
	resultKind: "convert",

	title: "Untrim GBA and DS ROMs",
	subtitle: "Restores the padding of a trimmed ROM.",
	dropText: "Drop trimmed .gba, .nds or .dsi files or folders",
	acceptedExts: ["gba", "nds", "dsi", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "GBA and DS ROMs", extensions: ["gba", "nds", "dsi"] }],

	fields: [...recursiveFields()],
	warning:
		"A ROM with a restore footer comes back exactly as it was. Without one the original size is a guess: DS ROMs use the chip size in their header, GBA ROMs the next power of two.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (store) => store.outputDir || "",
			placeholder: "Same as source",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Where the restored file is written. Leave empty to write it next to the source file.",
		},
		templateRow(),
		{
			kind: "text",
			label: "Filename",
			display: () => "{name}.untrimmed.{ext}",
			tooltip: "The suffix keeps the output from colliding with the source.",
		},
	],

	showConflict: true,
	showDryRun: true,
	actionNote: "ROMs that are already full size are skipped.",

	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveUntrimmedPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveUntrimmedPath);
		return runArgs(
			"untrim",
			item.path,
			derived.output,
			{ ...derived.options, ...commonOptions(store) },
			false,
			taskId,
		);
	},
	chips: () => "",
};

const cdn2cia: OpDef = {
	op: "tools",
	console: "cdn2cia",
	opLabel: "Tools",
	storeId: "ctr-cdn-to-cia",
	useStore: useCdnToCia,
	command: "cmd_run",
	resultKind: "text",

	title: "Convert CDN to CIA",
	subtitle: "Builds an installable .cia file from a Nintendo CDN content directory or archive.",
	dropText: "Drop a CDN content directory or archive",
	acceptedExts: [],
	browseAlsoDirectory: true,
	browseFilters: [{ name: "CDN archive", extensions: ARCHIVE_EXTS }],
	progressKey: "cdn-to-cia",

	fields: [
		{
			kind: "toggle",
			key: "decrypt",
			label: "Decrypt",
			disabled: (store) => !!store.compress,
			note: (store) => store.compress && "Forced on: Compress requires decrypted content.",
			tooltip: "Decrypt the CIA file after conversion, useful for emulators like Azahar.",
		},
		{
			kind: "toggle",
			key: "compress",
			label: "Compress",
			tooltip: "Compress into Z3DS .zcia format after conversion, which requires the CIA to be decrypted first.",
		},
		{
			kind: "toggle",
			key: "ensureTicket",
			label: "Generate ticket",
			tooltip: "Generates a ticket file in the CDN directory if one is missing. An archive is left unchanged; the ticket is generated for the conversion only. A generated ticket is not official and will not work on a stock 3DS, but works fine on emulators and custom firmware.",
		},
		{
			kind: "toggle",
			key: "recursive",
			label: "Recursive",
			tooltip: "Converts each title folder and CDN title archive directly inside the folder.",
		},
		{
			kind: "toggle",
			key: "cleanup",
			label: "Cleanup",
			tooltip: "Deletes the original CDN content files after the CIA is created. An archive is removed only when it holds nothing but the title, and a multi-volume rar set is always kept.",
		},
	],
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (store) => store.outputDir || "",
			placeholder: "Same as source",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Directory the CIA file is written into.",
		},
		templateRow(),
		{
			kind: "save",
			label: "File",
			display: (store) => (store.recursive || templateIsActive(store) ? "" : store.output),
			placeholder: "Automatic",
			set: setSavedFile,
			filters: [{ name: "CIA", extensions: ["cia"] }],
			tooltip: "Filename for the output CIA file. With Recursive on, every title folder writes its own CIA. Ignored while a template is set.",
		},
	],

	showConflict: true,
	showDryRun: false,
	actionNote: "Runs in the global queue like everything else.",

	// Recursive runs write one CIA per title folder, so neither an explicit
	// file nor the batch may pin an output path; the directory row is the only
	// placement control then.
	// An archive is always a single title, so Recursive only applies to folders.
	deriveOutput: (input, store) => {
		if (hasArchiveExt(input)) return withOutputDir(store.output || `${stripArchiveExt(input)}.cia`, store.outputDir || dirName(input));
		return store.recursive ? "" : withOutputDir(store.output || `${input}.cia`, store.outputDir || dirName(input));
	},
	buildArgs: (store, item, taskId) => {
		const recursive = store.recursive && !hasArchiveExt(item.path);
		const explicit = !!store.output && !recursive;
		return withTemplate(store, runArgs(
			"ctr.cdn_to_cia",
			item.path,
			explicit ? withOutputDir(store.output, store.outputDir || dirName(item.path)) : null,
			{
				output_dir: explicit ? null : store.outputDir || null,
				decrypt: store.decrypt,
				compress: store.compress,
				cleanup: store.cleanup,
				recursive,
				ensure_ticket_exists: store.ensureTicket,
				on_conflict: store.onConflict,
				skip_space_check: store.skipSpaceCheck,
			},
			false,
			taskId,
		));
	},
	chips: (store) => [store.decrypt && "decrypt", store.compress && "compress", store.ensureTicket && "ticket"]
		.filter(Boolean)
		.join("+"),
};

const cdn2wua: OpDef = {
	op: "tools",
	console: "cdn2wua",
	opLabel: "Tools",
	storeId: "wup-cdn-to-wua",
	useStore: useWupCdnToWuaStore,
	command: "cmd_run",
	resultKind: "text",

	title: "Convert CDN to WUA",
	subtitle: "Builds a .wua file from a Wii U CDN folder or archive.",
	dropText: "Drop a Wii U CDN folder or archive",
	acceptedExts: [],
	browseAlsoDirectory: true,
	browseFilters: [{ name: "CDN archive", extensions: ARCHIVE_EXTS }],
	progressKey: "cdn-to-wua",

	fields: [
		{
			kind: "toggle",
			key: "recursive",
			label: "Recursive",
			tooltip: "Converts each title folder and Wii U CDN title archive directly inside the folder.",
		},
		{
			kind: "toggle",
			key: "cleanup",
			label: "Cleanup",
			tooltip: "Deletes the original Wii U CDN files after the WUA is created. An archive is removed only when it holds nothing but the title, and a multi-volume rar set is always kept.",
		},
	],
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (store) => store.outputDir || "",
			placeholder: "Same as source",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Directory the WUA file is written into.",
		},
		templateRow(),
		{
			kind: "save",
			label: "File",
			display: (store) => (store.recursive || templateIsActive(store) ? "" : store.output),
			placeholder: "Automatic",
			set: setSavedFile,
			filters: [{ name: "WUA", extensions: ["wua"] }],
			tooltip: "Filename for the output WUA file. With Recursive on, every title folder writes its own WUA. Ignored while a template is set.",
		},
	],

	showConflict: true,
	showDryRun: false,
	actionNote: "Runs in the global queue like everything else.",

	// An archive is always a single title, so Recursive only applies to folders.
	deriveOutput: (input, store) => {
		if (hasArchiveExt(input)) return withOutputDir(store.output || `${stripArchiveExt(input)}.wua`, store.outputDir || dirName(input));
		return store.recursive ? "" : withOutputDir(store.output || `${input}.wua`, store.outputDir || dirName(input));
	},
	buildArgs: (store, item, taskId) => {
		const recursive = store.recursive && !hasArchiveExt(item.path);
		const explicit = !!store.output && !recursive;
		return withTemplate(store, runArgs(
			"wup.cdn_to_wua",
			item.path,
			explicit ? withOutputDir(store.output, store.outputDir || dirName(item.path)) : null,
			{
				output_dir: explicit ? null : store.outputDir || null,
				cleanup: store.cleanup,
				recursive,
				on_conflict: store.onConflict,
				skip_space_check: store.skipSpaceCheck,
			},
			false,
			taskId,
		));
	},
	chips: () => "",
};

const cdn2wad: OpDef = {
	op: "tools",
	console: "cdn2wad",
	opLabel: "Tools",
	storeId: "rvl-cdn-to-wad",
	useStore: useRvlCdnToWadStore,
	command: "cmd_run",
	resultKind: "text",

	title: "Convert CDN to WAD",
	subtitle: "Builds a .wad file from a Wii CDN folder or archive.",
	dropText: "Drop a Wii CDN folder or archive",
	acceptedExts: [],
	browseAlsoDirectory: true,
	browseFilters: [{ name: "CDN archive", extensions: ARCHIVE_EXTS }],
	progressKey: "cdn-to-wad",

	fields: [
		{
			kind: "toggle",
			key: "recursive",
			label: "Recursive",
			tooltip: "Converts each title folder and Wii CDN title archive directly inside the folder.",
		},
		{
			kind: "toggle",
			key: "cleanup",
			label: "Cleanup",
			tooltip: "Deletes the original Wii CDN files after the WAD is created. An archive is removed only when it holds nothing but the title, and a multi-volume rar set is always kept.",
		},
	],
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (store) => store.outputDir || "",
			placeholder: "Same as source",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Directory the WAD file is written into.",
		},
		templateRow(),
		{
			kind: "save",
			label: "File",
			display: (store) => (store.recursive || templateIsActive(store) ? "" : store.output),
			placeholder: "Automatic",
			set: setSavedFile,
			filters: [{ name: "WAD", extensions: ["wad"] }],
			tooltip: "Filename for the output WAD file. With Recursive on, every title folder writes its own WAD. Ignored while a template is set.",
		},
	],

	showConflict: true,
	showDryRun: false,
	actionNote: "Runs in the global queue like everything else.",

	// An archive is always a single title, so Recursive only applies to folders.
	deriveOutput: (input, store) => {
		if (hasArchiveExt(input)) return withOutputDir(store.output || `${stripArchiveExt(input)}.wad`, store.outputDir || dirName(input));
		return store.recursive ? "" : withOutputDir(store.output || `${input}.wad`, store.outputDir || dirName(input));
	},
	buildArgs: (store, item, taskId) => {
		const recursive = store.recursive && !hasArchiveExt(item.path);
		const explicit = !!store.output && !recursive;
		return withTemplate(store, runArgs(
			"rvl.cdn_to_wad",
			item.path,
			explicit ? withOutputDir(store.output, store.outputDir || dirName(item.path)) : null,
			{
				output_dir: explicit ? null : store.outputDir || null,
				cleanup: store.cleanup,
				recursive,
				on_conflict: store.onConflict,
				skip_space_check: store.skipSpaceCheck,
			},
			false,
			taskId,
		));
	},
	chips: () => "",
};

const ticket: OpDef = {
	op: "tools",
	console: "ticket",
	opLabel: "Tools",
	storeId: "ctr-generate-ticket",
	useStore: () => useCtrGenerateTicketStore(),
	command: "cmd_run",
	resultKind: "text",

	title: "Generate ticket",
	subtitle: "Synthesizes a .tik ticket from a CDN content directory's title key and metadata.",
	dropText: "Drop a CDN content directory",
	acceptedExts: [],
	browseDirectory: true,

	fields: [],
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (store) => store.outputDir || "",
			placeholder: "Input folder",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Directory the ticket file is written into.",
		},
		templateRow(),
		{
			kind: "save",
			label: "File",
			display: (store) => (templateIsActive(store) ? "" : store.output),
			placeholder: "ticket.tik",
			set: setSavedFile,
			filters: [{ name: "Ticket", extensions: ["tik"] }],
			defaultPath: "ticket.tik",
			tooltip: "Filename for the generated ticket file. Ignored while a template is set.",
		},
	],

	showConflict: false,
	showDryRun: false,
	actionNote: "Runs in the global queue like everything else.",

	deriveOutput: (input, store) => withOutputDir(store.output || `${input}/ticket.tik`, store.outputDir || input),
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"ctr.generate_cdn_ticket",
			item.path,
			withOutputDir(store.output || `${item.path}/ticket.tik`, store.outputDir || item.path),
			{},
			false,
			taskId,
		)),
	chips: () => "ticket",
};

function nxMergedPath(input: string, store: OpStore): string {
	return deriveNxMergedPath(input, String(store.format));
}

function nxGameFolders(store: OpStore): boolean {
	return store.inputMode === "folders";
}

const nxMerge: OpDef = {
	op: "tools",
	console: "nx-merge",
	opLabel: "Tools",
	storeId: "nx-merge",
	useStore: () => useNxMergeStore(),
	command: "cmd_run",
	resultKind: "convert",

	title: "Merge Switch NSP/XCI",
	subtitle: "Combines multiple NSP/XCI parts into one super container.",
	dropText: "Drop NSP or XCI files or folders",
	acceptedExts: ["nsp", "xci", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "Switch container", extensions: ["nsp", "xci", ...ARCHIVE_EXTS] }],
	subfolderItems: nxGameFolders,
	progressKey: "nx-merge",

	fields: [
		{
			kind: "segmented",
			key: "inputMode",
			label: "Input",
			options: [
				{ label: "Files", value: "files" },
				{ label: "Game folders", value: "folders" },
			],
			// A rerun over the same base folder leaves games merged earlier alone.
			onSet: (store) => {
				if (nxGameFolders(store)) store.onConflict = "skip";
			},
			tooltip:
				"Files merges every staged file into one container. Game folders takes a folder where each subfolder is one game (base, updates, and DLC), merges every game into its own container, and ignores files directly in the folder. Picking Game folders sets On conflict to Skip, so games merged earlier are left alone.",
		},
		{
			kind: "segmented",
			key: "format",
			label: "Output format",
			options: [
				{ label: "NSP", value: "nsp" },
				{ label: "XCI", value: "xci" },
			],
			tooltip:
				"Both formats accept any mix of NSP and XCI inputs. XCI produces a bootable cartridge image.",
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
	warning:
		"Merged containers fail signature verification; CFW installers reject them unless signature checks are disabled (not advised). Intended for emulators.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (store) => store.outputDir || "",
			placeholder: "Same as source",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Directory the merged container is written into.",
		},
		templateRow(),
		{
			kind: "save",
			label: "File",
			display: (store) => (nxGameFolders(store) || templateIsActive(store) ? "" : store.output),
			placeholder: "Automatic",
			set: setSavedFile,
			filters: [{ name: "Switch container", extensions: ["nsp", "xci"] }],
			tooltip: "Filename for the merged container. With Game folders, every game is named after its folder. Ignored while a template is set.",
		},
	],

	showConflict: true,
	showDryRun: true,
	actionNote: "Staged files merge into one queue job. Each game folder runs as its own job.",

	deriveOutput: (input, store) =>
		nxGameFolders(store)
			? withOutputDir(`${input} (Merged).${store.format}`, store.outputDir)
			: withOutputDir(store.output || nxMergedPath(input, store), store.outputDir || dirName(input)),
	buildArgs: (store, item, taskId) => mergeArgs(store, [item.path], taskId),
	buildArgsAll: (store, items, taskId) =>
		mergeArgs(store, items.map((i) => i.path), taskId),
	chips: (store) => `format:${store.format}`,
};

// Every staged part merges into one container, so the first input names the
// job and the rest travel in `options.inputs`. A game folder is a single input
// the runner expands and names the output after, so only the directory travels.
function mergeArgs(store: OpStore, inputs: string[], taskId: string): RunPayload {
	const folder = nxGameFolders(store);
	return withTemplate(store, runArgs(
		"nx.merge",
		inputs[0] ?? null,
		folder
			? null
			: withOutputDir(store.output || (inputs[0] ? nxMergedPath(inputs[0], store) : ""), store.outputDir || (inputs[0] ? dirName(inputs[0]) : "")),
		{
			...(folder ? { output_dir: store.outputDir || null } : { inputs }),
			format: store.format,
			keys: store.keys || null,
			on_conflict: store.onConflict,
			skip_space_check: store.skipSpaceCheck,
		},
		false,
		taskId,
	));
}

const nxSplit: OpDef = {
	op: "tools",
	console: "nx-split",
	opLabel: "Tools",
	storeId: "nx-split",
	useStore: () => useNxSplitStore(),
	command: "cmd_run",
	resultKind: "text",

	title: "Split Switch NSP/XCI",
	subtitle: "Splits a merged NSP/XCI back into its per-title parts.",
	dropText: "Drop an NSP or XCI file",
	acceptedExts: ["nsp", "xci", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "Switch container", extensions: ["nsp", "xci", ...ARCHIVE_EXTS] }],
	singleInput: true,
	progressKey: "nx-split",

	fields: [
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
	outputRows: [
		{
			kind: "directory",
			label: "Output directory",
			display: (store) => store.outputDir || "",
			placeholder: "<input>_split",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip:
				"Where the split titles are written. Leave empty to use a <name>_split folder next to the input file.",
		},
		templateRow("The template names each title's file."),
	],

	renameDisabled: true,
	showConflict: true,
	showDryRun: true,
	actionNote: "Runs in the global queue like everything else.",

	deriveOutput: (input, store) => store.outputDir || deriveNxSplitDir(input),
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"nx.split",
			item.path,
			store.outputDir || deriveNxSplitDir(item.path),
			{
				keys: store.keys || null,
				on_conflict: directoryConflict(store.onConflict),
				skip_space_check: store.skipSpaceCheck,
			},
			false,
			taskId,
		)),
	chips: () => "",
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
	op: "tools",
	console: "nx-extract",
	opLabel: "Tools",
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

// A rebuild conflict is per written file and the default folder is never
// empty, so rename has no meaning; it falls back to error like a directory.
function rebuildArgs(store: OpStore, inputs: string[], taskId: string): RunPayload {
	return withTemplate(store, runArgs(
		"nx.rebuild",
		inputs[0] ?? null,
		store.outputDir || null,
		{
			inputs,
			on_conflict: directoryConflict(store.onConflict),
			skip_space_check: store.skipSpaceCheck,
		},
		false,
		taskId,
	));
}

const nxRebuild: OpDef = {
	op: "tools",
	console: "nx-rebuild",
	opLabel: "Tools",
	storeId: "nx-rebuild",
	useStore: () => useNxRebuildStore(),
	command: "cmd_run",
	resultKind: "text",

	title: "Rebuild DNSP / DXCI",
	subtitle: "Writes the original DNSP or DXCI files back from NX archives.",
	dropText: "Drop NX files",
	acceptedExts: ["nx"],
	browseFilters: [{ name: "NX", extensions: ["nx"] }],
	progressKey: "nx-rebuild",

	fields: [],
	note: "An NX needs a rebuild recipe, which only archives packed from Switch containers carry. Tree-only archives are refused.",
	outputRows: directoryOutputRows(
		"Where the DNSP and DXCI files are written. Leave empty to write them next to the input.",
		"Next to the input",
		"The template names each title's file.",
	),

	renameDisabled: true,
	showConflict: true,
	showDryRun: true,
	actionNote: "All staged files rebuild in one queue job. On conflict applies to each rebuilt file.",

	deriveOutput: (input, store) => store.outputDir || dirName(input),
	buildArgs: (store, item, taskId) => rebuildArgs(store, [item.path], taskId),
	buildArgsAll: (store, items, taskId) => rebuildArgs(store, items.map((i) => i.path), taskId),
	chips: () => "",
};

// The extension follows the main member, so the name is derived from the
// staged members and joined with the chosen folder (default: beside the main).
function bundleOutput(store: OpStore, inputs: string[]): string {
	const derived = deriveCtrBundlePath(inputs);
	if (!derived) return store.output;
	return withOutputDir(store.output || derived, store.outputDir || dirName(derived));
}

// All staged files bundle into one container, so the first input names the
// job and the rest travel in `options.inputs`.
function bundleArgs(store: OpStore, inputs: string[], taskId: string): RunPayload {
	return withTemplate(store, runArgs(
		"ctr.bundle",
		inputs[0] ?? null,
		bundleOutput(store, inputs),
		{
			inputs,
			on_conflict: store.onConflict,
			skip_space_check: store.skipSpaceCheck,
		},
		false,
		taskId,
	));
}

const ctrBundle: OpDef = {
	op: "tools",
	console: "ctr-bundle",
	opLabel: "Tools",
	storeId: "ctr-bundle",
	useStore: () => useCtrBundleStore(),
	command: "cmd_run",
	resultKind: "convert",

	title: "Bundle 3DS ROM (Azahar)",
	subtitle: "Packs a CCI/CXI with its CIA updates, DLC and system titles into one Azahar bundle.",
	dropText: "Drop a 3DS ROM and its CIA files",
	acceptedExts: ["cia", "zcia", "3ds", "cci", "zcci", "cxi", "zcxi"],
	browseFilters: [{ name: "3DS ROM or CIA", extensions: ["cia", "zcia", "3ds", "cci", "zcci", "cxi", "zcxi"] }],
	progressKey: "ctr-bundle",

	fields: [],
	warning:
		"Bundle ROMs are for Azahar. Members must be decrypted; Azahar simulates the bundled CIAs as installed and boots the CCI/CXI.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (store) => store.outputDir || "",
			placeholder: "Same as source",
			value: (store) => store.outputDir,
			set: (store, value) => {
				store.outputDir = value;
			},
			tooltip: "Directory the bundle is written into.",
		},
		templateRow(),
		{
			kind: "save",
			label: "File",
			display: (store) => (templateIsActive(store) ? "" : store.output),
			placeholder: "Automatic",
			set: setSavedFile,
			filters: [{ name: "3DS bundle", extensions: ["bcci", "bcxi", "bcia"] }],
			tooltip: "Filename for the bundle. It must end in the extension the members produce. Ignored while a template is set.",
		},
	],

	showConflict: true,
	showDryRun: true,
	actionNote: "All staged files merge into one queue job producing a single output.",

	buildArgs: (store, item, taskId) => bundleArgs(store, [item.path], taskId),
	buildArgsAll: (store, items, taskId) => bundleArgs(store, items.map((i) => i.path), taskId),
	chips: () => "",
};

const ctrUnbundle: OpDef = {
	op: "tools",
	console: "ctr-unbundle",
	opLabel: "Tools",
	storeId: "ctr-unbundle",
	useStore: () => useCtrUnbundleStore(),
	command: "cmd_run",
	resultKind: "text",

	title: "Unbundle 3DS ROM",
	subtitle: "Extracts the members of an Azahar .bcia/.bcci/.bcxi bundle.",
	dropText: "Drop a 3DS bundle",
	acceptedExts: ["bcia", "bcci", "bcxi", ...ARCHIVE_EXTS],
	browseFilters: [{ name: "3DS bundle", extensions: ["bcia", "bcci", "bcxi", ...ARCHIVE_EXTS] }],
	singleInput: true,
	progressKey: "ctr-unbundle",

	fields: [],
	outputRows: directoryOutputRows(
		"Where the bundle members are written. Leave empty to use a <name>_unbundled folder next to the input file.",
		"<input>_unbundled",
	),

	renameDisabled: true,
	showConflict: true,
	showDryRun: true,
	actionNote: "Runs in the global queue like everything else.",

	deriveOutput: (input, store) => store.outputDir || deriveCtrUnbundleDir(input),
	buildArgs: (store, item, taskId) =>
		withTemplate(store, runArgs(
			"ctr.unbundle",
			item.path,
			store.outputDir || deriveCtrUnbundleDir(item.path),
			{
				on_conflict: directoryConflict(store.onConflict),
				skip_space_check: store.skipSpaceCheck,
			},
			false,
			taskId,
		)),
	chips: () => "",
};

export const toolOps: OpDef[] = [
	hash,
	playlist,
	merge,
	patchApply,
	trim,
	untrim,
	cdn2cia,
	cdn2wua,
	cdn2wad,
	ticket,
	nxMerge,
	nxSplit,
	nxExtract,
	nxRebuild,
	ctrBundle,
	ctrUnbundle,
];
