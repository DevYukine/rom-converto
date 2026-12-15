import { useNxPackStore } from "~/stores/nx-pack";
import { useNxUnpackStore } from "~/stores/nx-unpack";
import { useNx2PackStore } from "~/stores/nx2-pack";
import { useNx2UnpackStore } from "~/stores/nx2-unpack";
import { basename, dirName, stripArchiveExt, withOutputDir } from "~/composables/useDerivedPath";
import { nxKeysColor, nxKeysDisplay } from "./nx-keys";
import {
	NX_KEYS_AUTO,
	NX_KEYS_TOOLTIP,
	directoryConflict,
	directoryOutputRows,
	runArgs,
	templateIsActive,
	templateRow,
	withTemplate,
	type FieldDef,
	type OpDef,
	type OpStore,
	type RunPayload,
} from "./types";

const ARCHIVE_EXTS = ["zip", "7z", "rar", "tar", "tgz", "gz"];
const SWITCH_1_PACK_EXTS = ["nsp", "nsz", "xci", "xcz", "dnsp", "dxci", "nup", "nx"];

type Family = "nx" | "nx2";

const FAMILIES = {
	nx: {
		console: { pack: "nx-pack", unpack: "nx-unpack" },
		usePack: useNxPackStore,
		useUnpack: useNxUnpackStore,
		packExts: SWITCH_1_PACK_EXTS,
		filterName: "Switch",
	},
	nx2: {
		console: { pack: "nx2", unpack: "nx2" },
		usePack: useNx2PackStore,
		useUnpack: useNx2UnpackStore,
		packExts: ["nup", "nx"],
		filterName: "Switch 2",
	},
} as const;

// Mirrors the runner's default pack output: a file swaps its extension, a
// folder (anything without an input extension) gets the format appended.
function packPath(input: string, format: string, packExts: readonly string[]): string {
	const base = input.replace(/[\\/]+$/, "");
	const ext = /\.([^./\\]+)$/.exec(base);
	const stem = ext && packExts.includes(ext[1]!.toLowerCase()) ? base.slice(0, -ext[0].length) : base;
	return `${stem}.${format}`;
}

// Mirrors the runner's default unpack folder: the name without the archive
// wrapper and the .nup or .nx extension, beside the input. A name with
// nothing left once trailing dots and spaces go (`...nx`, `.nx`) keeps its
// full name plus `_unpacked`.
export function unpackDir(input: string): string {
	const base = basename(input);
	const parent = input.slice(0, input.lastIndexOf(base));
	const name = stripArchiveExt(base).replace(/\.(nup|nx)$/i, "");
	return name.replace(/[. ]+$/, "") === "" ? `${parent}${base}_unpacked` : `${parent}${name}`;
}

function setSavedFile(store: OpStore, value: string): void {
	store.output = value.replace(/^.*[\\/]/, "");
	store.outputDir = dirName(value);
}

export function nxPackDef(family: Family): OpDef {
	const f = FAMILIES[family];
	const s1 = family === "nx";
	const exts = [...f.packExts];

	const pack = (store: OpStore, inputs: string[], taskId: string): RunPayload => {
		const first = inputs[0] ?? "";
		return withTemplate(store, runArgs(
			`${family}.pack`,
			first || null,
			first ? withOutputDir(store.output || packPath(first, store.format, f.packExts), store.outputDir || dirName(first)) : null,
			{
				...(s1 ? { inputs } : {}),
				format: store.format,
				level: store.level,
				...(s1 ? { keys: store.keys || null } : {}),
				on_conflict: store.onConflict,
				skip_space_check: store.skipSpaceCheck,
			},
			false,
			taskId,
		));
	};

	const fields: FieldDef[] = [
		{
			kind: "segmented",
			key: "format",
			label: "Format",
			options: [
				{ label: "NUP", value: "nup" },
				{ label: "NX", value: "nx" },
			],
			tooltip: s1
				? "NUP stores each title as exefs and romfs trees. NX keeps the decrypted NCAs of NSP and XCI inputs with a recipe to rebuild the DNSP or DXCI, and stores dump folders as trees."
				: "NUP stores each title as exefs and romfs trees. NX stores the same trees in the block-based archive.",
		},
		{
			kind: "slider",
			key: "level",
			label: "Zstd level",
			min: 1,
			max: 22,
			hint: "Default is 3. Higher levels shrink the output and take longer.",
			tooltip: "How hard zstd works to shrink each file.",
		},
		...(s1
			? [
					{
						kind: "file",
						key: "keys",
						label: "prod.keys",
						tooltip: `${NX_KEYS_TOOLTIP} Only needed for NSP, XCI, NSZ and XCZ inputs that are not already decrypted.`,
						filters: [{ name: "Keys", extensions: ["keys", "txt", "dat"] }],
						display: nxKeysDisplay,
						placeholder: NX_KEYS_AUTO,
						color: nxKeysColor,
					} satisfies FieldDef,
				]
			: []),
	];

	return {
		op: "compress",
		console: f.console.pack,
		opLabel: `${family} pack`,
		storeId: `${family}-pack`,
		useStore: f.usePack,
		command: "cmd_run",
		resultKind: "convert",
		title: "Pack to NUP / NX",
		subtitle: s1
			? "Packs one Switch game into a decrypted, compressed NUP or NX archive."
			: "Packs one Switch 2 dump into a compressed NUP or NX archive.",
		dropText: s1
			? "Drop the NSP, XCI, NSZ, XCZ, DNSP or DXCI files of one game, a dump folder, or one NUP or NX file"
			: "Drop a Switch 2 dump folder or one NUP or NX file",
		acceptedExts: exts,
		browseFilters: [{ name: f.filterName, extensions: exts }],
		browseAlsoDirectory: true,
		singleInput: !s1,
		fields,
		note: s1
			? "Put the base game, updates and DLC of one game in one job. Switch 2 content goes to the Switch 2 page."
			: "Switch 1 content goes to the Switch page.",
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
				tooltip: "Directory the archive is written into.",
			},
			templateRow(),
			{
				kind: "save",
				label: "File",
				display: (store) => (templateIsActive(store) ? "" : store.output),
				placeholder: "Automatic",
				set: setSavedFile,
				filters: [{ name: "NUP / NX", extensions: ["nup", "nx"] }],
				tooltip: "Filename for the archive. Leave empty to name it after the first input. Ignored while a template is set.",
			},
		],
		showConflict: true,
		actionNote: s1
			? "Staged files pack into one queue job."
			: "Jobs start automatically. Parameters can't be changed after queuing. Remove it and add it again.",
		deriveOutput: (input, store) =>
			withOutputDir(store.output || packPath(input, store.format, f.packExts), store.outputDir || dirName(input)),
		buildArgs: (store, item, taskId) => pack(store, [item.path], taskId),
		...(s1 ? { buildArgsAll: (store: OpStore, items: { path: string }[], taskId: string) => pack(store, items.map((i) => i.path), taskId) } : {}),
		chips: (store) => `${store.format} · level ${store.level}`,
	};
}

export function nxUnpackDef(family: Family): OpDef {
	const f = FAMILIES[family];
	const exts = ["nup", "nx", ...ARCHIVE_EXTS];
	return {
		op: "extract",
		console: f.console.unpack,
		opLabel: `${family} unpack`,
		storeId: `${family}-unpack`,
		useStore: f.useUnpack,
		command: "cmd_run",
		resultKind: "convert",
		title: "Unpack NUP / NX",
		subtitle: "Writes the exefs and romfs trees of every title to a folder.",
		dropText: "Drop NUP or NX files or folders",
		acceptedExts: exts,
		browseFilters: [{ name: "NUP / NX", extensions: exts }],
		fields: [],
		outputRows: directoryOutputRows("Where the unpacked folder is written. Leave empty to create a folder next to the input file."),
		renameDisabled: true,
		actionNote: "Unpacking never overwrites the archive.",
		deriveOutput: (input, store) => withOutputDir(unpackDir(input), store.outputDir || ""),
		buildArgs: (store, item, taskId) =>
			withTemplate(store, runArgs(
				`${family}.unpack`,
				item.path,
				withOutputDir(unpackDir(item.path), store.outputDir || ""),
				{ on_conflict: directoryConflict(store.onConflict), skip_space_check: store.skipSpaceCheck },
				false,
				taskId,
			)),
		chips: () => "",
	};
}
