import { beforeEach, describe, expect, it } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { buildCliCommand, setWindowsQuoting } from "~/composables/useCliEcho";
import { toolOps } from "./tools";
import { combinedArgs, type OpDef, type OpStore, type StagedItem } from "./types";

// The POSIX-quote expectations below must not depend on the host OS.
beforeEach(() => {
	setWindowsQuoting(false);
	setActivePinia(createPinia());
});

const defByStoreId = Object.fromEntries(toolOps.map((def) => [def.storeId, def])) as Record<string, OpDef>;

function item(path: string): StagedItem {
	return { id: "t1", path, name: path.slice(path.lastIndexOf("/") + 1), size: 0, outExt: "", dir: false };
}

function argsFor(storeId: string, input: string, mutate: (store: OpStore) => void) {
	const def = defByStoreId[storeId]!;
	const store = def.useStore();
	mutate(store);
	return def.buildArgs(store, item(input), "t1");
}

describe("tool output rows", () => {
	it("falls back to the runner defaults when neither file nor directory is set", () => {
		const merge = argsFor("cue-merge", "/lib/game.cue", () => {});
		expect(merge.request.output).toBe("/lib/game (merged).cue");

		const cdn = argsFor("ctr-cdn-to-cia", "/lib/title", () => {});
		expect(cdn.request.output).toBeNull();
		expect(cdn.request.options.output_dir).toBeNull();

		const ticket = argsFor("ctr-generate-ticket", "/lib/title", () => {});
		expect(ticket.request.output).toBe("/lib/title/ticket.tik");

		const nx = argsFor("nx-merge", "/lib/first.nsp", () => {});
		expect(nx.request.output).toBe("/lib/first (Merged).nsp");
	});

	it("splits a save-dialog pick into file name and folder", () => {
		const row = defByStoreId["ctr-cdn-to-cia"]!.outputRows.find((r) => r.kind === "save")!;
		const store = defByStoreId["ctr-cdn-to-cia"]!.useStore();
		row.set!(store, "/other/picked.cia");
		expect(store.output).toBe("picked.cia");
		expect(store.outputDir).toBe("/other");
	});

	it("keeps the derived base name when only a directory is picked", () => {
		const merge = argsFor("cue-merge", "/lib/game.cue", (s) => {
			s.outputDir = "/out";
		});
		expect(merge.request.output).toBe("/out/game (merged).cue");

		const cdn = argsFor("ctr-cdn-to-cia", "/lib/title", (s) => {
			s.outputDir = "/out";
		});
		expect(cdn.request.output).toBeNull();
		expect(cdn.request.options.output_dir).toBe("/out");

		const ticket = argsFor("ctr-generate-ticket", "/lib/title", (s) => {
			s.outputDir = "/out";
		});
		expect(ticket.request.output).toBe("/out/ticket.tik");

		const nx = argsFor("nx-merge", "/lib/first.nsp", (s) => {
			s.outputDir = "/out";
		});
		expect(nx.request.output).toBe("/out/first (Merged).nsp");
	});

	it("roots a saved file in its dialog folder", () => {
		const cdn = argsFor("ctr-cdn-to-cia", "/lib/title", (s) => {
			s.output = "picked.cia";
			s.outputDir = "/other";
		});
		expect(cdn.request.output).toBe("/other/picked.cia");
		expect(cdn.request.options.output_dir).toBeNull();

		const nx = argsFor("nx-merge", "/lib/first.nsp", (s) => {
			s.output = "picked.nsp";
			s.outputDir = "/other";
		});
		expect(nx.request.output).toBe("/other/picked.nsp");
	});

	it("re-roots a saved file when a directory is picked afterwards", () => {
		const merge = argsFor("cue-merge", "/lib/game.cue", (s) => {
			s.output = "picked.cue";
			s.outputDir = "/out";
		});
		expect(merge.request.output).toBe("/out/picked.cue");

		const ticket = argsFor("ctr-generate-ticket", "/lib/title", (s) => {
			s.output = "picked.tik";
			s.outputDir = "/out";
		});
		expect(ticket.request.output).toBe("/out/picked.tik");

		const nx = argsFor("nx-merge", "/lib/first.nsp", (s) => {
			s.output = "picked.nsp";
			s.outputDir = "/out";
		});
		expect(nx.request.output).toBe("/out/picked.nsp");
	});

	it("echoes the directory and file through the CLI flags", () => {
		const cdnDir = buildCliCommand(argsFor("ctr-cdn-to-cia", "/lib/title", (s) => {
			s.outputDir = "/out";
		}));
		expect(cdnDir).toContain("--output-dir /out");
		expect(cdnDir).not.toContain("picked");

		const ticketDir = buildCliCommand(argsFor("ctr-generate-ticket", "/lib/title", (s) => {
			s.outputDir = "/out";
		}));
		expect(ticketDir).toContain("/out/ticket.tik");

		const ticketFile = buildCliCommand(argsFor("ctr-generate-ticket", "/lib/title", (s) => {
			s.output = "picked.tik";
			s.outputDir = "";
		}));
		expect(ticketFile).toContain("/lib/title/picked.tik");

		const cdnFile = buildCliCommand(argsFor("ctr-cdn-to-cia", "/lib/title", (s) => {
			s.output = "picked.cia";
			s.outputDir = "/other";
		}));
		expect(cdnFile).toContain("/other/picked.cia");

		const nx = buildCliCommand(argsFor("nx-merge", "/lib/first.nsp", (s) => {
			s.outputDir = "/out";
		}));
		expect(nx).toContain("--output '/out/first (Merged).nsp'");

		const merge = buildCliCommand(argsFor("cue-merge", "/lib/game.cue", (s) => {
			s.outputDir = "/out";
		}));
		expect(merge).toContain("'/out/game (merged).cue'");
	});

	it("sends recursive cdn runs to the directory without an explicit file", () => {
		const dirOnly = argsFor("ctr-cdn-to-cia", "/lib/title", (s) => {
			s.recursive = true;
			s.outputDir = "/out";
		});
		expect(dirOnly.request.output).toBeNull();
		expect(dirOnly.request.options.output_dir).toBe("/out");
		const dirEcho = buildCliCommand(dirOnly);
		expect(dirEcho).toContain("--output-dir /out");
		expect(dirEcho).toContain("--recursive");

		const filePicked = argsFor("ctr-cdn-to-cia", "/lib/title", (s) => {
			s.recursive = true;
			s.output = "picked.cia";
			s.outputDir = "/other";
		});
		expect(filePicked.request.output).toBeNull();
		expect(filePicked.request.options.output_dir).toBe("/other");
		const fileRow = defByStoreId["ctr-cdn-to-cia"]!.outputRows.find((r) => r.kind === "save")!;
		expect(fileRow.display!(defByStoreId["ctr-cdn-to-cia"]!.useStore())).toBe("");
		const store = defByStoreId["ctr-cdn-to-cia"]!.useStore();
		store.recursive = false;
		expect(fileRow.display!(store)).toBe("picked.cia");
	});
});

describe("patch apply page", () => {
	it("sends the selected patch and names the copy beside the ROM", () => {
		const payload = argsFor("patch-apply", "/roms/Game.sfc", (store) => {
			store.patchFile = "/patches/Hack v1.2.bps";
			store.onConflict = "overwrite";
		});
		expect(payload.request.operation).toBe("patch.apply");
		expect(payload.request.input).toBe("/roms/Game.sfc");
		expect(payload.request.output).toBe("/roms/Hack v1.2.sfc");
		expect(payload.request.options.patch_file).toBe("/patches/Hack v1.2.bps");
		expect(payload.request.options.on_conflict).toBe("overwrite");
	});

	it("keeps the patch name inside the selected output directory", () => {
		const payload = argsFor("patch-apply", "/roms/Game.sfc", (store) => {
			store.patchFile = "/patches/Hack v1.2.bps";
			store.outputDir = "/out";
		});
		expect(payload.request.output).toBe("/out/Hack v1.2.sfc");
		const def = defByStoreId["patch-apply"]!;
		expect(def.deriveOutput!("/roms/Game.sfc", def.useStore())).toBe("/out/Hack v1.2.sfc");
	});

	it("leaves the output unset until a patch is selected", () => {
		const payload = argsFor("patch-apply", "/roms/Game.sfc", (store) => {
			store.patchFile = "";
		});
		expect(payload.request.output).toBeNull();
	});

	// An explicit output beside a template is rejected by the runner, so a
	// templated job must leave the name to it.
	it("hands a templated name to the runner instead of sending an output", () => {
		const payload = argsFor("patch-apply", "/roms/Game.sfc", (store) => {
			store.patchFile = "/patches/Hack v1.2.bps";
			store.outputDir = "/out";
			store.outputTemplate = "{basename}.{ext}";
		});
		expect(payload.request.output).toBeNull();
		expect(payload.request.options.output_template).toBe("{basename}.{ext}");
		expect(payload.request.options.output_dir).toBe("/out");
	});

	it("offers xdelta3 and xd3 patches in the picker", () => {
		const def = defByStoreId["patch-apply"]!;
		const field = def.fields.find((f) => f.key === "patchFile")!;
		if (field.kind !== "file") throw new Error("Expected a file field");
		expect(field.filters?.[0]?.extensions).toEqual(expect.arrayContaining(["xdelta3", "xd3"]));
	});
});

describe("ctr bundle pages", () => {
	const items = [item("/roms/update.cia"), { ...item("/roms/game.cci"), id: "t2" }];

	function bundleArgsAll(mutate: (store: OpStore) => void) {
		const def = defByStoreId["ctr-bundle"]!;
		const store = def.useStore();
		mutate(store);
		return def.buildArgsAll!(store, items, "t1");
	}

	it("derives the name from the main member beside it by default", () => {
		const payload = bundleArgsAll(() => {});
		expect(payload.request.output).toBe("/roms/game.bcci");
		expect(payload.request.options.inputs).toEqual(["/roms/update.cia", "/roms/game.cci"]);
	});

	it("keeps the derived name when only a directory is picked", () => {
		expect(bundleArgsAll((s) => { s.outputDir = "/out"; }).request.output).toBe("/out/game.bcci");
	});

	it("roots a saved file in its dialog folder and re-roots it for a later directory", () => {
		const row = defByStoreId["ctr-bundle"]!.outputRows.find((r) => r.kind === "save")!;
		const store = defByStoreId["ctr-bundle"]!.useStore();
		row.set!(store, "/other/pack.bcci");
		expect(store.output).toBe("pack.bcci");
		expect(store.outputDir).toBe("/other");
		expect(defByStoreId["ctr-bundle"]!.buildArgsAll!(store, items, "t1").request.output).toBe("/other/pack.bcci");
		store.outputDir = "/out";
		expect(defByStoreId["ctr-bundle"]!.buildArgsAll!(store, items, "t1").request.output).toBe("/out/pack.bcci");
	});

	it("shows placeholders instead of fixed text so a chosen folder can be cleared", () => {
		for (const id of ["ctr-bundle", "ctr-unbundle"]) {
			const def = defByStoreId[id]!;
			const store = def.useStore();
			for (const row of def.outputRows) {
				expect(row.display(store), `${id}/${row.label}`).toBe("");
				expect(row.placeholder, `${id}/${row.label}`).toBeTruthy();
			}
		}
	});

	it("derives the unbundle folder beside an archived bundle and honours a chosen one", () => {
		const def = defByStoreId["ctr-unbundle"]!;
		expect(def.buildArgs(def.useStore(), item("/roms/game.bcci.zip"), "t1").request.output).toBe("/roms/game_unbundled");
		const store = def.useStore();
		store.outputDir = "/out";
		expect(def.buildArgs(store, item("/roms/game.bcci"), "t1").request.output).toBe("/out");
	});
});


describe("nx merge input modes", () => {
	const def = defByStoreId["nx-merge"]!;

	function gameFolders(store: OpStore) {
		const field = def.fields.find((f) => f.key === "inputMode")!;
		if (field.kind !== "segmented") throw new Error("Expected a segmented field");
		store.inputMode = "folders";
		field.onSet?.(store);
	}

	it("merges every staged file into one job in Files mode", () => {
		const store = def.useStore();
		const items = [item("/lib/base.nsp"), { ...item("/lib/update.nsp"), id: "t2" }];
		const payload = combinedArgs(def, store, items, "t1")!;
		expect(payload.request.input).toBe("/lib/base.nsp");
		expect(payload.request.output).toBe("/lib/base (Merged).nsp");
		expect(payload.request.options.inputs).toEqual(["/lib/base.nsp", "/lib/update.nsp"]);
	});

	it("runs each game folder as its own job named after the folder", () => {
		const store = def.useStore();
		store.output = "picked.nsp";
		store.onConflict = "overwrite";
		gameFolders(store);
		expect(store.onConflict).toBe("skip");
		expect(combinedArgs(def, store, [item("/base/Game A"), { ...item("/base/Game B"), id: "t2" }], "t1")).toBeNull();

		const beside = def.buildArgs(store, item("/base/Game A"), "t1").request;
		expect(beside.operation).toBe("nx.merge");
		expect(beside.input).toBe("/base/Game A");
		expect(beside.output).toBeNull();
		expect(beside.options).not.toHaveProperty("inputs");
		expect(beside.options.output_dir).toBeNull();
		expect(beside.options.on_conflict).toBe("skip");
		expect(def.deriveOutput!("/base/Game A", store)).toBe("/base/Game A (Merged).nsp");

		store.outputDir = "/out";
		const placed = def.buildArgs(store, item("/base/Game A"), "t1");
		expect(placed.request.options.output_dir).toBe("/out");
		expect(def.deriveOutput!("/base/Game A", store)).toBe("/out/Game A (Merged).nsp");
		expect(def.outputRows.find((r) => r.kind === "save")!.display(store)).toBe("");

		const echo = buildCliCommand(placed);
		expect(echo).toContain("nx merge '/base/Game A'");
		expect(echo).toContain("--on-conflict skip");
		expect(echo).not.toContain("--output ");
	});
});

describe("nx extract", () => {
	function extract(mutate: (store: OpStore) => void) {
		const def = defByStoreId["nx-extract"]!;
		const store = def.useStore();
		mutate(store);
		return def.buildArgsAll!(store, [item("/lib/a.nsp"), item("/lib/b.nsp")], "t1");
	}

	it("sends neither romfs nor exefs when both toggles are on", () => {
		const { request } = extract(() => {});
		expect(request.operation).toBe("nx.extract");
		expect(request.input).toBe("/lib/a.nsp");
		expect(request.output).toBe("/lib/a");
		expect(request.options.inputs).toEqual(["/lib/a.nsp", "/lib/b.nsp"]);
		expect(request.options).not.toHaveProperty("romfs");
		expect(request.options).not.toHaveProperty("exefs");
	});

	it("sends only the toggle that is on", () => {
		const romfs = extract((s) => {
			s.romfs = true;
			s.exefs = false;
		}).request.options;
		expect(romfs).toMatchObject({ romfs: true });
		expect(romfs).not.toHaveProperty("exefs");

		const exefs = extract((s) => {
			s.romfs = false;
			s.exefs = true;
		}).request.options;
		expect(exefs).toMatchObject({ exefs: true });
		expect(exefs).not.toHaveProperty("romfs");
	});

	it("passes keys, output directory and a non-rename conflict", () => {
		const { request } = extract((s) => {
			s.keys = "/k/prod.keys";
			s.outputDir = "/out";
			s.onConflict = "rename";
		});
		expect(request.output).toBe("/out");
		expect(request.options.keys).toBe("/k/prod.keys");
		expect(request.options.on_conflict).toBe("error");
	});

	it("blocks the run only when both toggles are off", () => {
		const def = defByStoreId["nx-extract"]!;
		const store = def.useStore();
		store.romfs = false;
		store.exefs = false;
		expect(def.runBlocked!(store)).toBe("Turn on RomFS or ExeFS to extract.");
		store.exefs = true;
		expect(def.runBlocked!(store)).toBeNull();
		store.romfs = true;
		expect(def.runBlocked!(store)).toBeNull();
	});

	it("explains the empty selection once, under the last toggle", () => {
		const def = defByStoreId["nx-extract"]!;
		const store = def.useStore();
		store.romfs = false;
		store.exefs = false;
		const notes = () => def.fields.map((f) => (f.kind === "toggle" ? f.note?.(store) || null : undefined));
		expect(notes().filter((n) => n !== undefined)).toEqual([null, "Turn on RomFS or ExeFS to extract."]);
		store.exefs = true;
		expect(notes().filter(Boolean)).toEqual([]);
	});

	it("accepts archives like the other Switch tools", () => {
		const def = defByStoreId["nx-extract"]!;
		expect(def.acceptedExts).toEqual(expect.arrayContaining(["nsp", "xci", "nsz", "xcz", "zip", "7z"]));
		expect(def.browseFilters?.[0]?.extensions).toEqual(def.acceptedExts);
	});
});

describe("cdn to cia page archive input", () => {
	const cdn = defByStoreId["ctr-cdn-to-cia"]!;

	it("offers archives in the browse filters but keeps a dropped folder one item", () => {
		const extensions = (cdn.browseFilters ?? []).flatMap((filter) => filter.extensions);
		expect(extensions).toEqual(expect.arrayContaining(["zip", "7z", "rar", "tar"]));
		expect(cdn.acceptedExts).toEqual([]);
	});

	it("sends an archive as a single title even with Recursive on", () => {
		const payload = argsFor("ctr-cdn-to-cia", "/lib/Game.zip", (s) => {
			s.recursive = true;
		});
		expect(payload.request.operation).toBe("ctr.cdn_to_cia");
		expect(payload.request.input).toBe("/lib/Game.zip");
		expect(payload.request.options.recursive).toBe(false);
	});

	it("derives the archive stem output even with Recursive on", () => {
		const store = cdn.useStore();
		store.recursive = true;
		expect(cdn.deriveOutput!("/lib/Game.zip", store)).toMatch(/\/lib\/Game\.cia$/);
	});

	it("keeps Recursive for a folder", () => {
		const payload = argsFor("ctr-cdn-to-cia", "/lib/titles", (s) => {
			s.recursive = true;
		});
		expect(payload.request.options.recursive).toBe(true);
	});

	it("names the output after the archive stem", () => {
		const store = cdn.useStore();
		store.recursive = false;
		expect(cdn.deriveOutput!("/lib/Game.zip", store)).toMatch(/\/lib\/Game\.cia$/);
	});
});

describe("cdn to wua page", () => {
	const wua = defByStoreId["wup-cdn-to-wua"]!;

	it("offers archives in the browse filters but keeps a dropped folder one item", () => {
		const extensions = (wua.browseFilters ?? []).flatMap((filter) => filter.extensions);
		expect(extensions).toEqual(expect.arrayContaining(["zip", "7z", "rar", "tar"]));
		expect(wua.acceptedExts).toEqual([]);
	});

	it("sends an archive as a single title even with Recursive on", () => {
		const payload = argsFor("wup-cdn-to-wua", "/lib/Game.zip", (s) => {
			s.recursive = true;
		});
		expect(payload.request.operation).toBe("wup.cdn_to_wua");
		expect(payload.request.input).toBe("/lib/Game.zip");
		expect(payload.request.options.recursive).toBe(false);
	});

	it("names the output after the archive stem even with Recursive on", () => {
		const store = wua.useStore();
		store.recursive = true;
		expect(wua.deriveOutput!("/lib/Game.zip", store)).toMatch(/\/lib\/Game\.wua$/);
	});

	it("echoes the wup cdn-to-wua command with the flags that are set", () => {
		const folder = buildCliCommand(argsFor("wup-cdn-to-wua", "/lib/titles", (s) => {
			s.recursive = true;
			s.cleanup = true;
			s.outputDir = "/out";
		}));
		expect(folder).toContain("rom-converto wup cdn-to-wua");
		expect(folder).toMatch(/ (-R|--recursive)( |$)/);
		expect(folder).toMatch(/ (-C|--cleanup)( |$)/);
		expect(folder).toContain("--output-dir /out");

		const archive = buildCliCommand(argsFor("wup-cdn-to-wua", "/lib/Game.zip", (s) => {
			s.recursive = true;
		}));
		expect(archive).toContain("rom-converto wup cdn-to-wua");
		expect(archive).not.toMatch(/ (-R|--recursive)( |$)/);
	});

	it("keeps Recursive for a folder", () => {
		const payload = argsFor("wup-cdn-to-wua", "/lib/titles", (s) => {
			s.recursive = true;
		});
		expect(payload.request.operation).toBe("wup.cdn_to_wua");
		expect(payload.request.options.recursive).toBe(true);
	});
});

describe("cdn to wad page", () => {
	const wad = defByStoreId["rvl-cdn-to-wad"]!;

	it("offers archives in the browse filters but keeps a dropped folder one item", () => {
		const extensions = (wad.browseFilters ?? []).flatMap((filter) => filter.extensions);
		expect(extensions).toEqual(expect.arrayContaining(["zip", "7z", "rar", "tar"]));
		expect(wad.acceptedExts).toEqual([]);
	});

	it("sends an archive as a single title even with Recursive on", () => {
		const payload = argsFor("rvl-cdn-to-wad", "/lib/Game.zip", (s) => {
			s.recursive = true;
		});
		expect(payload.request.operation).toBe("rvl.cdn_to_wad");
		expect(payload.request.input).toBe("/lib/Game.zip");
		expect(payload.request.options.recursive).toBe(false);
	});

	it("names the output after the archive stem even with Recursive on", () => {
		const store = wad.useStore();
		store.recursive = true;
		expect(wad.deriveOutput!("/lib/Game.zip", store)).toMatch(/\/lib\/Game\.wad$/);
	});

	it("echoes the rvl cdn-to-wad command with the flags that are set", () => {
		const folder = buildCliCommand(argsFor("rvl-cdn-to-wad", "/lib/titles", (s) => {
			s.recursive = true;
			s.cleanup = true;
			s.outputDir = "/out";
		}));
		expect(folder).toContain("rom-converto rvl cdn-to-wad");
		expect(folder).toMatch(/ (-R|--recursive)( |$)/);
		expect(folder).toMatch(/ (-C|--cleanup)( |$)/);
		expect(folder).toContain("--output-dir /out");

		const archive = buildCliCommand(argsFor("rvl-cdn-to-wad", "/lib/Game.zip", (s) => {
			s.recursive = true;
		}));
		expect(archive).toContain("rom-converto rvl cdn-to-wad");
		expect(archive).not.toMatch(/ (-R|--recursive)( |$)/);
	});

	it("keeps Recursive for a folder", () => {
		const payload = argsFor("rvl-cdn-to-wad", "/lib/titles", (s) => {
			s.recursive = true;
		});
		expect(payload.request.operation).toBe("rvl.cdn_to_wad");
		expect(payload.request.options.recursive).toBe(true);
	});
});
