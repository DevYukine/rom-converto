import { commonOptions, recursiveFields, runArgs, runnerDerivedOutput, templateRow, type OpDef } from "./types";
import { useCtrEncryptStore } from "~/stores/ctr-encrypt";
import { useNtrEncryptStore } from "~/stores/ntr-encrypt";
import { deriveEncryptedPath, hasArchiveExt } from "~/composables/useDerivedPath";

const ARCHIVE_EXTS = ["zip", "7z", "rar", "tar", "tgz", "gz"];

const ctr: OpDef = {
	op: "encrypt",
	console: "ctr",
	opLabel: "Encrypt",
	storeId: "ctr-encrypt",
	useStore: useCtrEncryptStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Encrypt 3DS ROMs",
	subtitle: "Restores standard encryption on decrypted dumps.",
	dropText: "Drop decrypted .3ds, .cci or .cia files or folders. Encryption state is detected automatically",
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
	note: "CIA TMD hashes and content flags are rewritten as content is wrapped with the ticket title key, so encrypted bytes may differ from the original source, though decrypting still returns the same plaintext.",
	outputRows: [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.outputDir || "",
			placeholder: "Same as source",
			value: (s) => s.outputDir,
			set: (s, v) => { s.outputDir = v; },
			tooltip: "Where the encrypted file is written. Leave empty to write it next to the source file.",
		},
		templateRow(),
		{
			kind: "text",
			label: "Filename",
			display: () => "{name}.encrypted.{ext}",
			tooltip: "The suffix keeps the output from colliding with the source, same as {name}.decrypted.{ext} for decryption.",
		},
	],
	actionNote: "Already-encrypted files are skipped automatically and never queued.",
	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveEncryptedPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveEncryptedPath);
		return runArgs(
			"ctr.encrypt",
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

const ntr: OpDef = {
	op: "encrypt",
	console: "ntr",
	opLabel: "Encrypt",
	storeId: "ntr-encrypt",
	useStore: useNtrEncryptStore,
	command: "cmd_run",
	resultKind: "convert",
	title: "Encrypt Nintendo DS ROMs",
	subtitle: "Restores standard encryption on decrypted dumps.",
	dropText: "Drop decrypted .nds files or folders. Encryption state is detected automatically",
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
			tooltip: "Where the encrypted file is written. Leave empty to write it next to the source file.",
		},
		templateRow(),
		{
			kind: "text",
			label: "Filename",
			display: () => "{name}.encrypted.{ext}",
			tooltip: "The suffix keeps the output from colliding with the source, same as {name}.decrypted.{ext} for decryption.",
		},
	],
	actionNote: "Already-encrypted files are skipped automatically and never queued.",
	deriveOutput: (input) => (hasArchiveExt(input) ? "" : deriveEncryptedPath(input)),
	buildArgs: (store, item, taskId) => {
		const derived = runnerDerivedOutput(store, item.path, deriveEncryptedPath);
		return runArgs(
			"ntr.encrypt",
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

export const encryptOps: OpDef[] = [ctr, ntr];
