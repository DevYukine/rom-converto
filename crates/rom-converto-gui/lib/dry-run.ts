import { dirName } from "~/composables/useDerivedPath";
import { relativePath } from "~/lib/scan-stats";
import type { PlanEntry, PlanStatus } from "~/types";

export function planCounts(entries: PlanEntry[]): Record<PlanStatus, number> {
	const counts = { write: 0, attention: 0, skip: 0 };
	for (const entry of entries) counts[entry.status]++;
	return counts;
}

export interface PlanGroup {
	label: string;
	entries: PlanEntry[];
}

export function groupByLabel(entries: PlanEntry[]): PlanGroup[] {
	const groups = new Map<string, PlanEntry[]>();
	for (const entry of entries) {
		const group = groups.get(entry.label);
		if (group) group.push(entry);
		else groups.set(entry.label, [entry]);
	}
	return [...groups].map(([label, entries]) => ({ label, entries }));
}

export interface LayoutRow {
	depth: number;
	name: string;
	// Relative to the root with "/" separators; the collapse key of a folder.
	path: string;
	folder: boolean;
	results: number;
	entries: PlanEntry[];
}

interface Folder {
	folders: Map<string, Folder>;
	results: Map<string, PlanEntry[]>;
}

const newFolder = (): Folder => ({ folders: new Map(), results: new Map() });

function resultCount(folder: Folder): number {
	let count = folder.results.size;
	for (const sub of folder.folders.values()) count += resultCount(sub);
	return count;
}

function byName<T>(map: Map<string, T>): [string, T][] {
	return [...map].sort(([a], [b]) => a.localeCompare(b, undefined, { sensitivity: "base" }));
}

export function layoutRows(entries: PlanEntry[], root: string, collapsed: ReadonlySet<string>): LayoutRow[] {
	const top = newFolder();
	for (const entry of entries) {
		if (!entry.output) continue;
		const relative = relativePath(entry.output, root, "path");
		const outside = relative === relativePath(entry.output, "", "path");
		const parts = outside ? [entry.output] : relative.split("/");
		const name = parts.pop()!;
		let folder = top;
		for (const part of parts) {
			let sub = folder.folders.get(part);
			if (!sub) folder.folders.set(part, (sub = newFolder()));
			folder = sub;
		}
		const shared = folder.results.get(name);
		if (shared) shared.push(entry);
		else folder.results.set(name, [entry]);
	}

	const rows: LayoutRow[] = [];
	function walk(folder: Folder, depth: number, prefix: string) {
		const pathOf = (name: string) => (prefix ? `${prefix}/${name}` : name).replace(/\\/g, "/");
		for (const [name, sub] of byName(folder.folders)) {
			const path = pathOf(name);
			rows.push({ depth, name, path, folder: true, results: resultCount(sub), entries: [] });
			if (!collapsed.has(path)) walk(sub, depth + 1, path);
		}
		for (const [name, shared] of byName(folder.results)) {
			rows.push({ depth, name, path: pathOf(name), folder: false, results: 1, entries: shared });
		}
	}
	walk(top, 0, "");
	return rows;
}

function holds(folder: string, path: string): boolean {
	return path.startsWith(folder) && (/[\\/]$/.test(folder) || /^[\\/]/.test(path.slice(folder.length)));
}

export function commonFolder(paths: string[]): string {
	let folder = dirName(paths[0] ?? "");
	while (folder && !paths.every((path) => holds(folder, path))) {
		const parent = dirName(folder);
		folder = parent === folder ? "" : parent;
	}
	return folder;
}
