import { beforeEach, describe, expect, it } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { registeredCommands, runOptionKeys } from "../source-parsers";
import { buildCliCommand, setWindowsQuoting } from "~/composables/useCliEcho";
import { acceptsInput } from "~/lib/staging";
import { allOpDefs, opCommand } from "./index";
import { unpackDir } from "./nx-archive";
import { pageEchoArgs, type OpStore, type RunPayload, type StagedItem } from "./types";

const ITEM: StagedItem = {
	id: "item-1",
	path: "/roms/sample.iso",
	name: "sample.iso",
	size: 1024,
	outExt: "chd",
};

function payloadsOf(def: ReturnType<typeof allOpDefs>[number]): RunPayload[] {
	const store = def.useStore();
	const payloads = [def.buildArgs(store, ITEM, "task-1")];
	if (def.buildArgsAll) payloads.push(def.buildArgsAll(store, [ITEM], "task-1"));
	return payloads;
}

const defs = allOpDefs();

describe("op registry", () => {
	beforeEach(() => setActivePinia(createPinia()));

	it("registers every op module", () => {
		expect(defs.length).toBeGreaterThan(0);
	});

	it("lets CHD extraction choose its output format beside the input", () => {
		const def = defs.find((def) => def.storeId === "chd-extract")!;
		const item = { ...ITEM, path: "/roms/Game (USA).chd" };
		const { request } = def.buildArgs(def.useStore(), item, "task-1");
		expect(request.output).toBeNull();
		expect(request.options.output_dir).toBe("/roms");
		// A template leaves the name to the runner, but the input folder must
		// still reach the echo as --output-dir.
		const store = def.useStore();
		store.outputTemplate = "{basename}.cue";
		const templated = def.buildArgs(store, item, "task-1");
		expect(templated.request.options.output_dir).toBe("/roms");
	});

	it("writes PS1 game folders straight into a picked folder, like the CLI", () => {
		const def = defs.find((def) => def.storeId === "psx-to-pbp")!;
		const item = { ...ITEM, path: "/roms/Game.cue.zip" };
		const store = def.useStore();
		expect(def.buildArgs(store, item, "task-1").request.output).toBe("/roms/Game_psp");
		store.outputDir = "/Volumes/PSP/PSP/GAME/";
		expect(def.buildArgs(store, item, "task-1").request.output).toBe("/Volumes/PSP/PSP/GAME/");
		expect(def.deriveOutput?.(item.path, store)).toBe("/Volumes/PSP/PSP/GAME/");
	});

	// Mirrors the CLI: a dot in the folder's name cuts nothing off.
	it("takes a PS4 game folder and keeps its whole name", () => {
		const def = defs.find((def) => def.storeId === "ps4-to-zar")!;
		const store = def.useStore();
		const output = (path: string, dir: boolean) =>
			def.buildArgs(store, { ...ITEM, path, dir }, "task-1").request.output;
		expect(acceptsInput(def, "/roms/Game v1.02", true)).toBe(true);
		for (const name of ["Game v1.02", "Game.pkg", "Game.zip"]) {
			expect(output(`/roms/${name}`, true)).toBe(`/roms/${name}.zar`);
			expect(def.deriveOutput!(`/roms/${name}/`, store, true)).toBe(`/roms/${name}.zar`);
		}
		expect(output("/roms/game.pkg", false)).toBe("/roms/game.zar");
	});

	it("takes a PS3 game folder and keeps its whole name", () => {
		const def = defs.find((def) => def.storeId === "ps3-compress")!;
		const store = def.useStore();
		expect(acceptsInput(def, "/roms/Game v1.02", true)).toBe(true);
		expect(acceptsInput(def, "/roms/Game.iso", false)).toBe(false);
		const args = def.buildArgs(store, { ...ITEM, path: "/roms/Game v1.02", dir: true }, "task-1");
		expect(args.request.output).toBe("/roms/Game v1.02.zar");
		expect(def.deriveOutput!("/roms/Game v1.02/", store, true)).toBe("/roms/Game v1.02.zar");
	});

	it("takes a PS5 game folder and keeps its whole name", () => {
		const def = defs.find((def) => def.storeId === "ps5-compress")!;
		const store = def.useStore();
		expect(acceptsInput(def, "/roms/Game v1.02", true)).toBe(true);
		expect(acceptsInput(def, "/roms/Game.pkg", false)).toBe(false);
		const args = def.buildArgs(store, { ...ITEM, path: "/roms/Game v1.02", dir: true }, "task-1");
		expect(args.request.output).toBe("/roms/Game v1.02.zar");
		expect(def.deriveOutput!("/roms/Game v1.02/", store, true)).toBe("/roms/Game v1.02.zar");
		expect(buildCliCommand(args)).toContain("rom-converto ps5 compress");
	});

	it("sends the picked ps4.keys and echoes it as --keys", () => {
		const def = defs.find((def) => def.storeId === "ps4-to-zar")!;
		const store = def.useStore();
		const args = () => def.buildArgs(store, { ...ITEM, path: "/roms/game.pkg" }, "task-1");
		expect(args().request.options.keys).toBeNull();
		store.keys = "/keys/ps4.keys";
		expect(args().request.options.keys).toBe("/keys/ps4.keys");
		expect(buildCliCommand(args())).toContain("--keys /keys/ps4.keys");
	});

	// A dropped folder holds the playlist and its own cues, which would build each disc twice.
	it("stops the PS1 page from scanning dropped folders", () => {
		const def = defs.find((def) => def.storeId === "psx-to-pbp")!;
		expect(def.scanFolders).toBe(false);
	});

	it("never sends rename for pages whose output is a directory", () => {
		for (const id of [
			"ctr-unbundle",
			"nx-split",
			"nx-extract",
			"wup-decrypt",
			"xenon-convert",
			"xbox-extract",
			"xenon-extract",
			"x1z-extract",
			"ps3-extract",
			"ps4-extract",
			"ps5-extract",
			"psp-extract",
			"vita-extract",
		]) {
			const def = defs.find((def) => def.storeId === id);
			expect(def, id).toBeDefined();
			if (!def) continue;
			const store = def.useStore();
			store.onConflict = "rename";
			const { request } = def.buildArgs(store, ITEM, "task-1");
			expect(request.options.on_conflict).not.toBe("rename");
		}
	});

	// The runner rejects unknown option keys outright, so a typo here would only
	// surface as a failed run.
	it("sends only keys the runner's RunOptions defines", () => {
		const known = new Set(runOptionKeys());
		expect(known.size).toBeGreaterThan(0);
		const unknown: string[] = [];
		for (const def of defs) {
			for (const payload of payloadsOf(def)) {
				for (const key of Object.keys(payload.request.options)) {
					if (!known.has(key)) unknown.push(`${def.op}/${def.console}: ${key}`);
				}
			}
		}
		expect(unknown).toEqual([]);
	});

	it("invokes only commands the Tauri backend registers", () => {
		const registered = new Set(registeredCommands());
		const missing = defs
			.filter((def) => !registered.has(opCommand(def, def.useStore())))
			.map((def) => `${def.op}/${def.console}`);
		expect(missing).toEqual([]);
	});
});

describe("page echo parity", () => {
	// The POSIX-quote expectations below must not depend on the host OS.
	beforeEach(() => setWindowsQuoting(false));

	const items: StagedItem[] = [
		{ ...ITEM, id: "a", path: "/roms/Base.nsp", name: "Base.nsp" },
		{ ...ITEM, id: "b", path: "/roms/Update.nsp", name: "Update.nsp" },
	];

	it("echoes every staged input for defs that enqueue one combined job", () => {
		const combined = defs.filter((def) => def.buildArgsAll);
		expect(combined.length).toBeGreaterThan(0);
		for (const def of combined) {
			const echo = buildCliCommand(pageEchoArgs(def, def.useStore(), items, items[0]!, "task-1"));
			for (const item of items) expect(echo, def.storeId).toContain(item.path);
		}
	});
});

describe("nx decrypt page args", () => {
	// Each test mutates the shared op store, so every one starts from defaults.
	beforeEach(() => setActivePinia(createPinia()));

	function requestOf(path: string, mutate: (store: OpStore) => void = () => {}) {
		const def = defs.find((def) => def.storeId === "nx-decrypt")!;
		const store = def.useStore();
		mutate(store);
		return def.buildArgs(store, { ...ITEM, path }, "task-1").request;
	}

	it("lets the runner name archive outputs inside the chosen directory", () => {
		const plain = requestOf("/roms/Game (USA).zip");
		expect(plain.output).toBeNull();
		expect(plain.options.output_dir).toBeNull();

		const directed = requestOf("/roms/Game (USA).zip", (store) => { store.outputDir = "/out"; });
		expect(directed.output).toBeNull();
		expect(directed.options.output_dir).toBe("/out");
	});

	it("lets the runner place templated outputs in the directory", () => {
		const request = requestOf("/roms/Game (USA).nsp", (store) => {
			store.outputTemplate = "{title}.{ext}";
			store.outputDir = "/out";
		});
		expect(request.output).toBeNull();
		expect(request.options.output_dir).toBe("/out");
	});

	it("keeps the explicit derived output for plain inputs", () => {
		expect(requestOf("/roms/Game (USA).nsp").output).toBe("/roms/Game (USA).dnsp");
		expect(requestOf("/roms/Game (USA).xci").output).toBe("/roms/Game (USA).dxci");

		const directed = requestOf("/roms/Game (USA).xci", (store) => { store.outputDir = "/out"; });
		expect(directed.output).toBe("/out/Game (USA).dxci");
		expect(directed.options.output_dir ?? null).toBeNull();
	});
});

describe("nx firmware decrypt page args", () => {
	beforeEach(() => setActivePinia(createPinia()));

	it("lets the runner name the output and carries keys, directory and conflict", () => {
		const def = defs.find((def) => def.storeId === "nx-firmware-decrypt")!;
		const store = def.useStore();
		store.keys = "/k/prod.keys";
		store.outputDir = "/out";
		store.onConflict = "overwrite";
		const request = def.buildArgs(store, { ...ITEM, path: "/fw/Firmware 23.0.1" }, "task-1").request;
		expect(request.operation).toBe("nx.decrypt_firmware");
		expect(request.output).toBeNull();
		expect(request.options.keys).toBe("/k/prod.keys");
		expect(request.options.output_dir).toBe("/out");
		expect(request.options.on_conflict).toBe("overwrite");
	});
});

describe("archive outputs on runner-derived pages", () => {
	// Each case mutates the shared op store, so every case starts fresh.
	const cases: Array<[string, string, string]> = [
		["ctr-decrypt", "/roms/Game (USA).3ds", "/roms/Game (USA).decrypted.3ds"],
		["ntr-decrypt", "/roms/Game (USA).nds", "/roms/Game (USA).decrypted.nds"],
		["ctr-encrypt", "/roms/Game (USA).3ds", "/roms/Game (USA).encrypted.3ds"],
		["ntr-encrypt", "/roms/Game (USA).nds", "/roms/Game (USA).encrypted.nds"],
		["trim", "/roms/Game (USA).gba", "/roms/Game (USA).trimmed.gba"],
		["untrim", "/roms/Game (USA).nds", "/roms/Game (USA).untrimmed.nds"],
		["ctr-compress", "/roms/Game (USA).3ds", "/roms/Game (USA).zcci"],
		["ctr-convert", "/roms/Game (USA).cia", "/roms/Game (USA).3ds"],
		["ctr-gba-to-cia", "/roms/Game (USA).gba", "/roms/Game (USA).cia"],
		["nx-compress", "/roms/Game (USA).nsp", "/roms/Game (USA).nsz"],
		["nx-decompress", "/roms/Game (USA).nsz", "/roms/Game (USA).nsp"],
		["ctr-decompress", "/roms/Game (USA).zcia", "/roms/Game (USA).cia"],
	];

	it.each(cases)("lets the runner name %s archive outputs inside the chosen directory", (storeId, plainPath, plainOutput) => {
		setActivePinia(createPinia());
		const def = defs.find((def) => def.storeId === storeId)!;

		// Plain inputs keep their derived path and no directory option.
		const plain = def.buildArgs(def.useStore(), { ...ITEM, path: plainPath }, "task-1").request;
		expect(plain.output, storeId).toBe(plainOutput);
		expect(plain.options.output_dir ?? null, storeId).toBeNull();

		// An archive leaves the name to the runner; output_dir carries the
		// chosen directory, or null so the runner defaults beside the input.
		const archive = { ...ITEM, path: "/roms/Game (USA).zip" };
		const bare = def.buildArgs(def.useStore(), archive, "task-1").request;
		expect(bare.output, storeId).toBeNull();
		expect(bare.options.output_dir ?? null, storeId).toBeNull();

		def.useStore().outputDir = "/out";
		const directed = def.buildArgs(def.useStore(), archive, "task-1").request;
		expect(directed.output, storeId).toBeNull();
		expect(directed.options.output_dir, storeId).toBe("/out");
	});
});

describe("ctr compress page args", () => {
	beforeEach(() => setActivePinia(createPinia()));

	it("sends the Decrypt toggle with the compress payload", () => {
		const def = defs.find((def) => def.storeId === "ctr-compress")!;
		const store = def.useStore();
		expect(def.buildArgs(store, ITEM, "task-1").request.options.decrypt).toBe(false);
		store.decrypt = true;
		expect(def.buildArgs(store, ITEM, "task-1").request.options.decrypt).toBe(true);
	});
});

describe("gba to cia page", () => {
	beforeEach(() => setActivePinia(createPinia()));

	const gba = () => defs.find((def) => def.storeId === "ctr-gba-to-cia")!;

	it("sends Automatic as null and an override as its value", () => {
		const def = gba();
		const store = def.useStore();
		const options = () => def.buildArgs(store, { ...ITEM, path: "/roms/game.gba" }, "task-1").request.options;
		expect(options().save_type).toBeNull();
		expect(options().rtc).toBeNull();
		store.saveType = "flash-1m";
		store.rtc = "off";
		expect(options().save_type).toBe("flash-1m");
		expect(options().rtc).toBe(false);
		store.rtc = "on";
		expect(options().rtc).toBe(true);
	});

	it("sends the title, title ID, pictures and report", () => {
		const def = gba();
		const store = def.useStore();
		Object.assign(store, {
			title: "My Game",
			titleId: "0004000000123400",
			icon: "/art/icon.png",
			banner: "/art/banner.png",
			reportFile: "/out/run.csv",
		});
		const { request, reportFile } = def.buildArgs(store, { ...ITEM, path: "/roms/game.gba" }, "task-1");
		expect(reportFile).toBe("/out/run.csv");
		expect(request).toMatchObject({
			operation: "ctr.gba_to_cia",
			output: "/roms/game.cia",
			options: {
				title: "My Game",
				title_id: "0004000000123400",
				icon: "/art/icon.png",
				banner: "/art/banner.png",
			},
		});
	});

	it("refuses one title or title ID for two files", () => {
		const def = gba();
		const store = def.useStore();
		const two = [ITEM, { ...ITEM, id: "item-2" }];
		expect(def.runBlocked!(store, two)).toBeNull();
		for (const key of ["title", "titleId"]) {
			store.$reset();
			store[key] = "0004000000123400";
			expect(def.runBlocked!(store, two)).not.toBeNull();
			expect(def.runBlocked!(store, [ITEM])).toBeNull();
		}
	});
});

describe("templated jobs carry the output directory", () => {
	beforeEach(() => setActivePinia(createPinia()));

	// cso-to-chd nulls its output under a template and adds nothing else, so
	// the directory can only arrive through commonOptions.
	function csoToChdRequest(mutate: (store: OpStore) => void) {
		const def = defs.find((def) => def.storeId === "cso-to-chd")!;
		const store = def.useStore();
		mutate(store);
		return def.buildArgs(store, { ...ITEM, path: "/roms/sample.cso" }, "task-1").request;
	}

	it("sends the chosen directory for a templated output", () => {
		const directed = csoToChdRequest((store) => {
			store.outputTemplate = "{title}.{ext}";
			store.outputDir = "/out";
		});
		expect(directed.output).toBeNull();
		expect(directed.options.output_dir).toBe("/out");
	});

	it("sends a null directory for a templated output without one", () => {
		const bare = csoToChdRequest((store) => {
			store.outputTemplate = "{title}.{ext}";
		});
		expect(bare.output).toBeNull();
		expect(bare.options.output_dir ?? null).toBeNull();
	});
});

describe("the PSP / PS2 convert page routes by extension", () => {
	beforeEach(() => setActivePinia(createPinia()));

	const cases: [string, string, string, string][] = [
		["/roms/game.iso", "chd.compress", "/roms/game.chd", "rom-converto chd compress"],
		["/roms/GAME.ISO", "chd.compress", "/roms/GAME.chd", "rom-converto chd compress"],
		["/roms/game.cso", "cso.to_chd", "/roms/game.chd", "rom-converto cso to-chd"],
		["/roms/game.zso", "cso.to_chd", "/roms/game.chd", "rom-converto cso to-chd"],
		["/roms/game.dax", "cso.to_chd", "/roms/game.chd", "rom-converto cso to-chd"],
		["/roms/game.zip", "cso.to_chd", "/roms/game.chd", "rom-converto cso to-chd"],
		["/roms/game.iso.zip", "cso.to_chd", "/roms/game.chd", "rom-converto cso to-chd"],
	];

	it.each(cases)("runs %s through %s", (path, operation, output, echo) => {
		const def = defs.find((def) => def.storeId === "cso-to-chd")!;
		const payload = def.buildArgs(def.useStore(), { ...ITEM, path }, "task-1");
		expect(payload.request.operation).toBe(operation);
		expect(payload.request.output).toBe(output);
		expect(buildCliCommand(payload)).toMatch(new RegExp(`^${echo}\\b`));
	});
});

describe("disc convert page args", () => {
	beforeEach(() => {
		setActivePinia(createPinia());
		setWindowsQuoting(false);
	});

	it.each(["dol", "rvl"])("defaults %s to ISO without sending unset options", (console) => {
		const def = defs.find((def) => def.storeId === `${console}-convert`)!;
		const store = def.useStore();
		expect(store.format).toBe("iso");
		expect(store.level).toBeNull();
		expect(store.skipVerify).toBe(false);
		const payload = def.buildArgs(store, { ...ITEM, path: "/roms/game.nkit.gcz" }, "task-1");
		expect(payload.request.operation).toBe(`${console}.convert`);
		expect(payload.request.output).toBe("/roms/game.iso");
		expect(payload.request.options.format).toBe("iso");
		for (const key of ["level", "chunk_size", "block_size", "compression", "skip_verify", "remove_partitions"]) {
			expect(payload.request.options).not.toHaveProperty(key);
		}
	});

	it.each([
		["dol", "iso"], ["dol", "gcz"], ["dol", "rvz"],
		["rvl", "iso"], ["rvl", "wbfs"], ["rvl", "gcz"], ["rvl", "wia"], ["rvl", "rvz"],
	])("derives and echoes %s conversion to %s", (console, format) => {
		const def = defs.find((def) => def.storeId === `${console}-convert`)!;
		const store = def.useStore();
		store.format = format;
		const payload = def.buildArgs(store, { ...ITEM, path: "/roms/game.nkit.iso" }, "task-1");
		expect(payload.request.output).toBe(`/roms/game.${format}`);
		expect(payload.request.options.format).toBe(format);
		const echo = buildCliCommand(payload);
		expect(echo).toMatch(new RegExp(`^rom-converto ${console} convert\\b`));
		expect(echo).toContain(`--format ${format}`);
		expect(echo).not.toContain("--level");
	});

	it.each([["dol", "rvz", 22], ["rvl", "rvz", 10], ["rvl", "wia", 0]])(
		"sends a typed level for %s %s",
		(console, format, level) => {
			const def = defs.find((def) => def.storeId === `${console}-convert`)!;
			const store = def.useStore();
			store.format = format;
			expect(def.buildArgs(store, ITEM, "task-1").request.options).not.toHaveProperty("level");
			store.level = level;
			const payload = def.buildArgs(store, ITEM, "task-1");
			expect(payload.request.options.level).toBe(level);
			expect(buildCliCommand(payload)).toContain(`--level ${level}`);
			store.level = null;
			expect(def.buildArgs(store, ITEM, "task-1").request.options).not.toHaveProperty("level");
		},
	);

	it("only sends compression settings that apply to the selected format", () => {
		const def = defs.find((def) => def.storeId === "rvl-convert")!;
		const store = def.useStore();
		store.compression = "lzma2";
		store.level = 6;
		store.chunkSize = 262144;
		store.blockSize = 131072;
		store.skipVerify = true;
		for (const format of ["iso", "wbfs", "gcz", "wia", "rvz"]) {
			store.format = format;
			const payload = def.buildArgs(store, ITEM, "task-1");
			const options = payload.request.options;
			expect("level" in options).toBe(format === "rvz" || format === "wia");
			expect("chunk_size" in options).toBe(format === "rvz");
			expect("block_size" in options).toBe(format === "gcz");
			expect("compression" in options).toBe(format === "wia");
			if (format === "wia") {
				expect(options.compression).toBe("lzma2");
				expect(buildCliCommand(payload)).toContain("--compression lzma2");
			}
			expect(options.skip_verify).toBe(true);
			expect(buildCliCommand(payload)).toContain("--skip-verify");
		}
	});

	it.each([
		["dol", ["iso", "gcm", "rvz", "gcz"]],
		["rvl", ["iso", "wbfs", "rvz", "gcz", "wia"]],
	] as const)("accepts %s disc images and archives", (console, images) => {
		const def = defs.find((def) => def.storeId === `${console}-convert`)!;
		const archives = ["zip", "7z", "rar", "tar", "tgz", "gz"];
		expect(def.acceptedExts).toHaveLength(images.length + archives.length);
		expect(def.acceptedExts).toEqual(expect.arrayContaining([...images, ...archives]));
	});

	it("omits unset WIA compression, including after clearing a selection", () => {
		const def = defs.find((def) => def.storeId === "rvl-convert")!;
		const store = def.useStore();
		store.format = "wia";
		expect(store.compression).toBeNull();
		expect(def.buildArgs(store, ITEM, "task-1").request.options).not.toHaveProperty("compression");
		store.compression = "bzip2";
		expect(def.buildArgs(store, ITEM, "task-1").request.options.compression).toBe("bzip2");
		const field = def.fields.find((field) => field.key === "compression")!;
		expect(field.kind).toBe("select");
		if (field.kind !== "select") throw new Error("Expected a select field");
		store.compression = field.options.find((option) => option.value === "")!.value;
		expect(def.buildArgs(store, ITEM, "task-1").request.options).not.toHaveProperty("compression");
	});

	it.each([
		["dol", "rvz", "gcz"],
		["rvl", "rvz", "wia"],
		["rvl", "wia", "rvz"],
	])("clears the level when changing %s from %s to %s", (console, from, to) => {
		const def = defs.find((def) => def.storeId === `${console}-convert`)!;
		const store = def.useStore();
		store.format = from;
		store.level = 22;
		const field = def.fields.find((field) => field.key === "format")!;
		expect(field.kind).toBe("segmented");
		if (field.kind !== "segmented") throw new Error("Expected a segmented field");
		store.format = to;
		field.onSet?.(store);
		expect(store.level).toBeNull();
		expect(def.buildArgs(store, ITEM, "task-1").request.options).not.toHaveProperty("level");
	});

	it("keeps output templates and directories on the runner-derived path", () => {
		const def = defs.find((def) => def.storeId === "rvl-convert")!;
		const store = def.useStore();
		store.format = "wia";
		store.outputDir = "/out";
		store.outputTemplate = "{title}.{ext}";
		const request = def.buildArgs(store, ITEM, "task-1").request;
		expect(request.output).toBeNull();
		expect(request.options.output_dir).toBe("/out");
		expect(request.options.output_template).toBe("{title}.{ext}");
	});

	it("sends remove_partitions for the update toggle and echoes it", () => {
		const def = defs.find((def) => def.storeId === "rvl-convert")!;
		const store = def.useStore();
		expect(def.buildArgs(store, ITEM, "task-1").request.options).not.toHaveProperty("remove_partitions");
		store.removeUpdate = true;
		const payload = def.buildArgs(store, ITEM, "task-1");
		expect(payload.request.options.remove_partitions).toEqual(["update"]);
		expect(buildCliCommand(payload)).toContain("--remove-partitions update");
	});

	it("sends both removals in update, channel order and echoes them together", () => {
		const def = defs.find((def) => def.storeId === "rvl-convert")!;
		const store = def.useStore();
		store.removeUpdate = true;
		store.removeChannel = true;
		const payload = def.buildArgs(store, ITEM, "task-1");
		expect(payload.request.options.remove_partitions).toEqual(["update", "channel"]);
		expect(buildCliCommand(payload)).toContain("--remove-partitions update,channel");
	});

	it("omits remove_partitions once both removal toggles are off again", () => {
		const def = defs.find((def) => def.storeId === "rvl-convert")!;
		const store = def.useStore();
		store.removeUpdate = true;
		store.removeChannel = true;
		store.removeUpdate = false;
		store.removeChannel = false;
		expect(def.buildArgs(store, ITEM, "task-1").request.options).not.toHaveProperty("remove_partitions");
	});

	it("sends remove_partitions for every Wii output format", () => {
		const def = defs.find((def) => def.storeId === "rvl-convert")!;
		const store = def.useStore();
		store.removeUpdate = true;
		for (const format of ["iso", "wbfs", "gcz", "wia", "rvz"]) {
			store.format = format;
			expect(def.buildArgs(store, ITEM, "task-1").request.options.remove_partitions, format).toEqual(["update"]);
		}
	});

	it("keeps the removal toggles off the GameCube page", () => {
		const def = defs.find((def) => def.storeId === "dol-convert")!;
		const keys = def.fields.map((field) => field.key);
		expect(keys).not.toContain("removeUpdate");
		expect(keys).not.toContain("removeChannel");
	});

	it.each(["removeUpdate", "removeChannel"])("shows %s as a toggle on the Wii page", (key) => {
		const def = defs.find((def) => def.storeId === "rvl-convert")!;
		expect(def.fields.find((field) => field.key === key)?.kind, key).toBe("toggle");
	});
});

describe("disc extract verification options", () => {
	beforeEach(() => {
		setActivePinia(createPinia());
		setWindowsQuoting(false);
	});

	it.each(["dol", "rvl"])("only sends skip_verify for %s when enabled", (console) => {
		const def = defs.find((def) => def.storeId === `${console}-decompress`)!;
		const store = def.useStore();
		const field = def.fields.find((field) => field.key === "skipVerify")!;
		expect(field.kind).toBe("toggle");
		expect(def.buildArgs(store, ITEM, "task-1").request.options).not.toHaveProperty("skip_verify");
		store[field.key] = true;
		const payload = def.buildArgs(store, ITEM, "task-1");
		expect(payload.request.options.skip_verify).toBe(true);
		expect(buildCliCommand(payload)).toContain("--skip-verify");
		store[field.key] = false;
		expect(def.buildArgs(store, ITEM, "task-1").request.options).not.toHaveProperty("skip_verify");
	});
});

describe("NUP / NX pages", () => {
	beforeEach(() => {
		setActivePinia(createPinia());
		setWindowsQuoting(false);
	});

	const def = (storeId: string) => defs.find((def) => def.storeId === storeId)!;

	it("echoes nx pack with every staged file of one game", () => {
		const d = def("nx-pack");
		const store = d.useStore();
		store.format = "nx";
		store.keys = "/k/prod.keys";
		const items = [
			{ ...ITEM, path: "/roms/Game.nsp" },
			{ ...ITEM, path: "/roms/Game [upd].nsp" },
		];
		const payload = pageEchoArgs(d, store, items, items[0]!, "task-1");
		expect(payload.request.operation).toBe("nx.pack");
		expect(payload.request.output).toBe("/roms/Game.nx");
		expect(payload.request.options).toMatchObject({ format: "nx", level: 3, inputs: items.map((i) => i.path) });
		expect(buildCliCommand(payload)).toBe(
			"rom-converto nx pack /roms/Game.nsp '/roms/Game [upd].nsp' --output /roms/Game.nx --format nx --keys /k/prod.keys --level 3 --on-conflict " +
				`${store.onConflict}`,
		);
	});

	it("names a folder input after the folder and honours the chosen file", () => {
		const d = def("nx-pack");
		const store = d.useStore();
		expect(d.buildArgs(store, { ...ITEM, path: "/dumps/Game v1.0", dir: true }, "t").request.output).toBe("/dumps/Game v1.0.nup");
		store.output = "Custom.nup";
		store.outputDir = "/out";
		expect(d.buildArgs(store, { ...ITEM, path: "/dumps/Game" }, "t").request.output).toBe("/out/Custom.nup");
	});

	it("echoes nx2 pack for one input without keys", () => {
		const d = def("nx2-pack");
		const store = d.useStore();
		store.format = "nx";
		const payload = d.buildArgs(store, { ...ITEM, path: "/dumps/Game2" }, "task-1");
		expect(payload.request.operation).toBe("nx2.pack");
		expect(payload.request.options).not.toHaveProperty("keys");
		expect(payload.request.options).not.toHaveProperty("inputs");
		expect(buildCliCommand(payload)).toMatch(/^rom-converto nx2 pack \/dumps\/Game2 --output \/dumps\/Game2\.nx --format nx --level 3 --on-conflict /);
		expect(d.singleInput).toBe(true);
	});

	it.each([
		["nx-unpack", "nx.unpack", "nx unpack"],
		["nx2-unpack", "nx2.unpack", "nx2 unpack"],
	])("echoes %s", (storeId, operation, command) => {
		const d = def(storeId);
		const store = d.useStore();
		const payload = d.buildArgs(store, { ...ITEM, path: "/roms/Game.nx" }, "task-1");
		expect(payload.request.operation).toBe(operation);
		expect(payload.request.output).toBe("/roms/Game");
		expect(buildCliCommand(payload)).toMatch(new RegExp(`^rom-converto ${command} /roms/Game\\.nx --output-dir /roms/Game --on-conflict `));
		store.outputDir = "/out";
		store.onConflict = "rename";
		const placed = d.buildArgs(store, { ...ITEM, path: "/roms/Game.nup.zip" }, "task-1").request;
		expect(placed.output).toBe("/out/Game");
		expect(placed.options.on_conflict).not.toBe("rename");
	});

	it("echoes nx2 verify and lets Switch verify take NUP and NX", () => {
		const d = def("nx2-verify");
		expect(buildCliCommand(d.buildArgs(d.useStore(), { ...ITEM, path: "/roms/Game.nup" }, "task-1"))).toBe("rom-converto nx2 verify /roms/Game.nup");
		expect(def("nx-verify").acceptedExts).toEqual(expect.arrayContaining(["nup", "nx"]));
	});
});

describe("nx rebuild page", () => {
	beforeEach(() => {
		setActivePinia(createPinia());
		setWindowsQuoting(false);
	});

	it("sends every staged file and echoes nx rebuild", () => {
		const d = defs.find((def) => def.storeId === "nx-rebuild")!;
		const store = d.useStore();
		const items = [
			{ ...ITEM, path: "/roms/A.nx" },
			{ ...ITEM, path: "/roms/B.nx" },
		];
		store.onConflict = "skip";
		const payload = pageEchoArgs(d, store, items, items[0]!, "task-1");
		expect(payload.request.operation).toBe("nx.rebuild");
		expect(payload.request.output).toBeNull();
		expect(payload.request.options.inputs).toEqual(["/roms/A.nx", "/roms/B.nx"]);
		expect(buildCliCommand(payload)).toBe("rom-converto nx rebuild /roms/A.nx /roms/B.nx --on-conflict skip");
		store.outputDir = "/out";
		store.onConflict = "rename";
		const placed = d.buildArgsAll!(store, items, "task-1");
		expect(placed.request.output).toBe("/out");
		expect(placed.request.options.on_conflict).not.toBe("rename");
		expect(buildCliCommand(placed)).toContain("--output-dir /out");
	});
});

describe("nx unpackDir", () => {
	it.each([
		["/roms/Game.nx", "/roms/Game"],
		["/roms/Game.nup.zip", "/roms/Game"],
		["/roms/...nx", "/roms/...nx_unpacked"],
		["/roms/..nup", "/roms/..nup_unpacked"],
		["/roms/...nx.zip", "/roms/...nx.zip_unpacked"],
		["/roms/.nx", "/roms/.nx_unpacked"],
		["/roms/.nup.zip", "/roms/.nup.zip_unpacked"],
		["/roms/....nx", "/roms/....nx_unpacked"],
		["/roms/. .nx", "/roms/. .nx_unpacked"],
		["C:\\roms\\Game.nx", "C:\\roms\\Game"],
	])("derives %s", (input, expected) => {
		expect(unpackDir(input)).toBe(expected);
	});
});
