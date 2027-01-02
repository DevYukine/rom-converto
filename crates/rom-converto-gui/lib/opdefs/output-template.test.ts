import { beforeEach, describe, expect, it } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { buildCliCommand, setWindowsQuoting } from "~/composables/useCliEcho";
import manifest from "~/types/generated/cli_echo.json";
import { allOpDefs } from "./index";
import type { StagedItem } from "./types";

const TEMPLATE = "{title}.{ext}";

const ITEM: StagedItem = {
	id: "item-1",
	path: "/roms/sample.iso",
	name: "sample.iso",
	size: 1024,
	outExt: "chd",
};

// Pages with no template row, grouped by why nothing they write is named by a template.
const TEMPLATE_EXEMPT = new Set([
	// Verify pages check an input and write no file.
	"ctr-verify", "dol-verify", "rvl-verify", "wup-verify", "nx-verify",
	"nx2-verify", "chd-verify", "cso-verify", "xenon-verify", "x1z-verify", "ps3-verify", "ps4-verify", "ps5-verify",
	// DAT pages match against the DAT database and do not name output from a template.
	"dat-scan", "dat-verify", "dat-rename",
	// Hash prints checksums and writes no output file.
	"hash",
	// Playlist names each .m3u after its disc set.
	"playlist",
	// Cue merge names its pair after the cue and keeps its own File row.
	"cue-merge",
	// Organize has its own template field.
	"organize",
]);

const defs = allOpDefs();
const writingDefs = defs.filter((def) => !TEMPLATE_EXEMPT.has(def.storeId));

beforeEach(() => {
	setWindowsQuoting(false);
	setActivePinia(createPinia());
});

describe("output template rows", () => {
	it("gives every output-writing page a template row", () => {
		const missing = writingDefs
			.filter((def) => !def.outputRows.some((row) => row.kind === "template"))
			.map((def) => def.storeId);
		expect(missing).toEqual([]);
	});

	it("names only storeIds that exist, so a renamed page cannot hide behind its exemption", () => {
		const known = new Set(defs.map((def) => def.storeId));
		expect([...TEMPLATE_EXEMPT].filter((id) => !known.has(id))).toEqual([]);
	});
});

describe("output template rows against the CLI manifest", () => {
	const opFlags: Record<string, readonly string[]> = manifest.op_flags;

	it("gives every def whose CLI op takes --output-template a template row", () => {
		const mismatches: string[] = [];
		for (const def of writingDefs) {
			const { request } = def.buildArgs(def.useStore(), ITEM, "task-1");
			const flags = opFlags[request.operation] ?? [];
			const hasRow = def.outputRows.some((row) => row.kind === "template");
			if (flags.includes("output_template") && !hasRow) mismatches.push(`${def.storeId} (${request.operation})`);
		}
		expect(mismatches).toEqual([]);
	});
});

describe("output template payloads", () => {
	it("sends the template and leaves the output to the runner on every writing page", () => {
		const failures: string[] = [];
		for (const def of writingDefs) {
			const store = def.useStore();
			store.outputTemplate = TEMPLATE;
			const { request } = def.buildArgs(store, ITEM, "task-1");
			const template = request.options.output_template ?? null;
			if (template !== TEMPLATE) failures.push(`${def.storeId}: output_template is ${JSON.stringify(template)}`);
			if (request.output != null) failures.push(`${def.storeId}: output is ${JSON.stringify(request.output)}`);
		}
		expect(failures).toEqual([]);
	});
});

describe("nx merge output template", () => {
	const def = defs.find((def) => def.storeId === "nx-merge")!;
	const parts: StagedItem[] = [
		{ ...ITEM, id: "a", path: "/lib/Base.nsp", name: "Base.nsp" },
		{ ...ITEM, id: "b", path: "/lib/Update.nsp", name: "Update.nsp" },
	];
	const gameFolder: StagedItem = { ...ITEM, id: "c", path: "/lib/Game A", name: "Game A", dir: true };

	it("names the merged file from the template in Files mode", () => {
		const store = def.useStore();
		store.inputMode = "files";
		store.outputTemplate = TEMPLATE;
		const payload = def.buildArgsAll!(store, parts, "task-1");
		expect(payload.request.options.output_template).toBe(TEMPLATE);
		expect(payload.request.output).toBeNull();
		expect(buildCliCommand(payload)).toContain("--output-template");
	});

	it("names each game folder from the template in Game folders mode", () => {
		const store = def.useStore();
		store.inputMode = "folders";
		store.outputTemplate = TEMPLATE;
		const payload = def.buildArgs(store, gameFolder, "task-1");
		expect(payload.request.options.output_template).toBe(TEMPLATE);
		expect(payload.request.output).toBeNull();
		expect(buildCliCommand(payload)).toContain("--output-template");
	});
});
