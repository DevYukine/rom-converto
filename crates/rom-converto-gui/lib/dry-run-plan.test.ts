import { describe, expect, it } from "vitest";
import { commonFolder, groupByLabel, layoutRows, planCounts, type LayoutRow } from "./dry-run";
import type { PlanEntry } from "~/types";

function entry(overrides: Partial<PlanEntry> & Pick<PlanEntry, "source">): PlanEntry {
	return { status: "write", label: "Compress to .rvz", files: null, output: null, note: null, ...overrides };
}

function shape(rows: LayoutRow[]) {
	return rows.map(({ depth, name, path, folder, results }) => ({ depth, name, path, folder, results }));
}

describe("planCounts", () => {
	it("counts each status", () => {
		const entries = [
			entry({ source: "/lib/a.iso", status: "write" }),
			entry({ source: "/lib/b.iso", status: "write" }),
			entry({ source: "/lib/c.iso", status: "attention" }),
			entry({ source: "/lib/d.iso", status: "skip" }),
		];
		expect(planCounts(entries)).toEqual({ write: 2, attention: 1, skip: 1 });
	});

	it("reports zero for a status that does not occur", () => {
		expect(planCounts([entry({ source: "/lib/a.iso" })])).toEqual({ write: 1, attention: 0, skip: 0 });
	});

	it("returns zeros for an empty plan", () => {
		expect(planCounts([])).toEqual({ write: 0, attention: 0, skip: 0 });
	});
});

describe("groupByLabel", () => {
	it("keeps labels and the entries under them in first-seen order", () => {
		const unrecognized = entry({ source: "/lib/readme.txt", label: "Not recognized", status: "skip" });
		const first = entry({ source: "/lib/a.iso", label: "Compress to .rvz" });
		const second = entry({ source: "/lib/b.iso", label: "Compress to .rvz" });
		expect(groupByLabel([unrecognized, first, second])).toEqual([
			{ label: "Not recognized", entries: [unrecognized] },
			{ label: "Compress to .rvz", entries: [first, second] },
		]);
	});

	it("returns no groups for an empty plan", () => {
		expect(groupByLabel([])).toEqual([]);
	});
});

describe("layoutRows", () => {
	const none = new Set<string>();
	const zelda = entry({ source: "/lib/zelda.3ds", output: "/out/3ds/Games/Zelda.cia" });
	const mario = entry({ source: "/lib/mario.3ds", output: "/out/3ds/Games/Mario.cia" });
	const other = entry({ source: "/lib/other.3ds", output: "/out/3ds/Other.cia" });
	const wii = entry({ source: "/lib/wii.wbfs", output: "/out/wii/Wii.rvz" });

	it("returns no rows for an empty plan", () => {
		expect(layoutRows([], "/out", none)).toEqual([]);
	});

	it("leaves out entries without an output", () => {
		const rows = layoutRows([entry({ source: "/lib/blank.iso", status: "attention" }), wii], "/out", none);
		expect(shape(rows)).toEqual([
			{ depth: 0, name: "wii", path: "wii", folder: true, results: 1 },
			{ depth: 1, name: "Wii.rvz", path: "wii/Wii.rvz", folder: false, results: 1 },
		]);
	});

	it("lists nested folders depth-first, with depth, path and results", () => {
		const rows = layoutRows([zelda, mario, other, wii], "/out", none);
		expect(shape(rows)).toEqual([
			{ depth: 0, name: "3ds", path: "3ds", folder: true, results: 3 },
			{ depth: 1, name: "Games", path: "3ds/Games", folder: true, results: 2 },
			{ depth: 2, name: "Mario.cia", path: "3ds/Games/Mario.cia", folder: false, results: 1 },
			{ depth: 2, name: "Zelda.cia", path: "3ds/Games/Zelda.cia", folder: false, results: 1 },
			{ depth: 1, name: "Other.cia", path: "3ds/Other.cia", folder: false, results: 1 },
			{ depth: 0, name: "wii", path: "wii", folder: true, results: 1 },
			{ depth: 1, name: "Wii.rvz", path: "wii/Wii.rvz", folder: false, results: 1 },
		]);
		expect(rows.map((row) => row.entries.map((item) => item.source))).toEqual([
			[],
			[],
			["/lib/mario.3ds"],
			["/lib/zelda.3ds"],
			["/lib/other.3ds"],
			[],
			["/lib/wii.wbfs"],
		]);
	});

	it("lists folders before results, each sorted by name ignoring case", () => {
		const rows = layoutRows(
			[
				entry({ source: "/lib/z.iso", output: "/out/Zeta.cia" }),
				entry({ source: "/lib/a.iso", output: "/out/apple.cia" }),
				entry({ source: "/lib/b.iso", output: "/out/Banana.cia" }),
				entry({ source: "/lib/c.iso", output: "/out/Banana/c.cia" }),
				entry({ source: "/lib/d.iso", output: "/out/apple/d.cia" }),
			],
			"/out",
			none,
		);
		expect(rows.filter((row) => row.depth === 0).map((row) => row.name)).toEqual([
			"apple",
			"Banana",
			"apple.cia",
			"Banana.cia",
			"Zeta.cia",
		]);
	});

	it("keeps a collapsed folder's row and count and hides the rows below it", () => {
		const rows = layoutRows([zelda, mario, other, wii], "/out", new Set(["3ds"]));
		expect(shape(rows)).toEqual([
			{ depth: 0, name: "3ds", path: "3ds", folder: true, results: 3 },
			{ depth: 0, name: "wii", path: "wii", folder: true, results: 1 },
			{ depth: 1, name: "Wii.rvz", path: "wii/Wii.rvz", folder: false, results: 1 },
		]);
	});

	it("collapses by path, so a nested folder hides only what lies under it", () => {
		const rows = layoutRows([zelda, mario, other, wii], "/out", new Set(["3ds/Games"]));
		expect(shape(rows)).toEqual([
			{ depth: 0, name: "3ds", path: "3ds", folder: true, results: 3 },
			{ depth: 1, name: "Games", path: "3ds/Games", folder: true, results: 2 },
			{ depth: 1, name: "Other.cia", path: "3ds/Other.cia", folder: false, results: 1 },
			{ depth: 0, name: "wii", path: "wii", folder: true, results: 1 },
			{ depth: 1, name: "Wii.rvz", path: "wii/Wii.rvz", folder: false, results: 1 },
		]);
	});

	it("gives a bundle built from two files one result row with both entries", () => {
		const first = entry({ source: "/lib/Game (Track 1).bin", output: "/out/3ds/Game.cia" });
		const second = entry({ source: "/lib/Game (Track 2).bin", output: "/out/3ds/Game.cia" });
		const rows = layoutRows([first, second], "/out", none);
		expect(shape(rows)).toEqual([
			{ depth: 0, name: "3ds", path: "3ds", folder: true, results: 1 },
			{ depth: 1, name: "Game.cia", path: "3ds/Game.cia", folder: false, results: 1 },
		]);
		const entries = rows.flatMap((row) => row.entries);
		expect(entries).toHaveLength(2);
		expect(entries).toEqual(expect.arrayContaining([first, second]));
	});

	it("includes a skip entry whose output is already in place", () => {
		const existing = entry({
			source: "/lib/Game.cia",
			output: "/out/3ds/Game.cia",
			status: "skip",
			label: "Already in place",
		});
		const rows = layoutRows([existing], "/out", none);
		expect(shape(rows)).toEqual([
			{ depth: 0, name: "3ds", path: "3ds", folder: true, results: 1 },
			{ depth: 1, name: "Game.cia", path: "3ds/Game.cia", folder: false, results: 1 },
		]);
		expect(rows.flatMap((row) => row.entries)).toEqual([existing]);
	});

	it("reads Windows paths and joins the path below the root with slashes", () => {
		const rows = layoutRows(
			[entry({ source: "F:\\lib\\Game.iso", output: "F:\\out\\3ds\\Game.zcia" })],
			"F:\\out",
			none,
		);
		expect(shape(rows)).toEqual([
			{ depth: 0, name: "3ds", path: "3ds", folder: true, results: 1 },
			{ depth: 1, name: "Game.zcia", path: "3ds/Game.zcia", folder: false, results: 1 },
		]);
	});

	it.each([
		["/out/", "/out/3ds/Game.cia"],
		["F:\\out\\", "F:\\out\\3ds\\Game.cia"],
	])("accepts a root with a trailing separator (%s)", (root, output) => {
		const rows = layoutRows([entry({ source: "/lib/Game.iso", output })], root, none);
		expect(shape(rows)).toEqual([
			{ depth: 0, name: "3ds", path: "3ds", folder: true, results: 1 },
			{ depth: 1, name: "Game.cia", path: "3ds/Game.cia", folder: false, results: 1 },
		]);
	});

	it.each(["/elsewhere/Game.cia", "/outer/Game.cia"])(
		"shows %s as one depth-0 row named by its full path",
		(output) => {
			const rows = layoutRows([entry({ source: "/lib/Game.iso", output })], "/out", none);
			expect(rows).toEqual([expect.objectContaining({ depth: 0, name: output, folder: false, results: 1 })]);
		},
	);
});

describe("commonFolder", () => {
	it("returns the deepest folder that holds every path", () => {
		expect(commonFolder(["/r/a/x.cso", "/r/b/y.cso"])).toBe("/r");
		expect(commonFolder(["/r/a/x.cso", "/r/a/sub/y.cso"])).toBe("/r/a");
	});

	it("returns the folder of a single path", () => {
		expect(commonFolder(["/r/a/x.cso"])).toBe("/r/a");
	});

	it("keeps the Windows separator", () => {
		expect(commonFolder(["F:\\out\\a\\x", "F:\\out\\b\\y"])).toBe("F:\\out");
	});

	it("compares whole path segments, not name prefixes", () => {
		expect(commonFolder(["/r/ab/x", "/r/abc/y"])).toBe("/r");
	});

	it("returns an empty string when the paths share no folder", () => {
		expect(commonFolder(["F:\\out\\x", "G:\\out\\y"])).toBe("");
	});
});
