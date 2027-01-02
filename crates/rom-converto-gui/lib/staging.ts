import { ref } from "vue";
import { invoke } from "~/lib/ipc";
import { useFolderScan } from "~/composables/useFolderScan";
import { basename, hasArchiveExt } from "~/composables/useDerivedPath";
import type { OpDef, StagedItem } from "~/lib/opdefs/types";

function extOf(path: string): string {
	const name = basename(path);
	const dot = name.lastIndexOf(".");
	return dot === -1 ? "" : name.slice(dot + 1).toLowerCase();
}

// Ops with a folder picker take a directory (NUS/CDN trees, hash). File-input
// ops must never get one: their commands open the path as a regular file.
function takesFolder(def: OpDef): boolean {
	return !!(def.browseDirectory || def.browseAlsoDirectory);
}

/**
 * True when `def` takes `path` as its input. A folder needs an op that takes
 * folders. A file needs an accepted extension, and an archive also needs its
 * `member` to carry one, since the op picks the member by extension.
 */
export function acceptsInput(def: OpDef, path: string, dir: boolean, member?: string): boolean {
	if (dir) return takesFolder(def);
	const accepted = (p: string) => def.acceptedExts.includes(extOf(p));
	return accepted(path) && (!hasArchiveExt(path) || (member !== undefined && accepted(member)));
}

// The immediate subfolders of `base` that hold at least one of the scanned
// `files`; files directly in `base` belong to none.
function subfoldersOf(base: string, files: string[]): string[] {
	const root = base.replace(/[\\/]+$/, "").length + 1;
	const dirs = new Set<string>();
	for (const f of files) {
		const cut = f.slice(root).search(/[\\/]/);
		if (cut !== -1) dirs.add(f.slice(0, root + cut));
	}
	return [...dirs];
}

// The game folders below `base`: each one that holds the file `marker` and, if
// set, `also`. One inside another belongs to the outer game.
async function markedFolders(base: string, marker: string, also: string | undefined, maxDepth: number | null): Promise<string[]> {
	// The scan counts down to the file, one level below its folder.
	const depth = maxDepth === null ? null : maxDepth + 1;
	const files = await useFolderScan([extOf(marker)], false).expand(base, depth);
	let found = (files ?? []).filter((f) => basename(f) === marker).map((f) => f.slice(0, -marker.length - 1));
	if (also) {
		const sizes = await Promise.all(found.map((dir) => fileSize(`${dir}/${also}`)));
		found = found.filter((_, i) => sizes[i]! > 0);
	}
	const inside = (dir: string, outer: string) => dir.startsWith(outer) && /^[\\/]/.test(dir.slice(outer.length));
	return found.filter((dir) => !found.some((outer) => inside(dir, outer)));
}

async function fileSize(path: string): Promise<number> {
	try {
		return await invoke<number>("cmd_file_size", { path });
	} catch {
		return 0;
	}
}

async function isGameFolder(path: string, marker: string, also: string | undefined): Promise<boolean> {
	return (await fileSize(`${path}/${marker}`)) > 0 && (!also || (await fileSize(`${path}/${also}`)) > 0);
}

export function useStaging(def: OpDef) {
	const staged = ref<StagedItem[]>([]);
	// An op with a conflict picker has file outputs, so an unpacked twin of
	// an archive member would collide with it: skip such archives on scan.
	const scan = useFolderScan(def.acceptedExts, def.showConflict !== false);

	async function add(paths: string[]) {
		const store = def.useStore();
		const recursive = store.recursive !== false;
		const maxDepth = (store.maxDepth as number | null | undefined) ?? null;
		// Ops that take folders get the directory itself when it holds no eligible files.
		const folderInput = takesFolder(def);
		const subfolders = !!def.subfolderItems?.(store);
		const files: string[] = [];
		const dirs = new Set<string>();
		const roots = new Map<string, string>();
		for (const p of paths) {
			if (def.folderMarker && (await isGameFolder(p, def.folderMarker, def.folderAlsoHolds))) {
				dirs.add(p);
				if (!files.includes(p)) files.push(p);
				continue;
			}
			if (def.folderMarker && !def.acceptedExts.length && recursive) {
				const games = await markedFolders(p, def.folderMarker, def.folderAlsoHolds, maxDepth);
				for (const game of games) {
					dirs.add(game);
					if (!roots.has(game)) roots.set(game, p);
					if (!files.includes(game)) files.push(game);
				}
				if (games.length) continue;
			}
			const scanned = await scan.expand(p, recursive ? maxDepth : 1);
			if (scanned !== null && def.scanFolders === false) continue;
			let expanded: string[];
			if (subfolders) {
				// A plain file is no base folder, and an output directory inside
				// it is no game: a rerun would merge every earlier output into one.
				const outDir = String(store.outputDir ?? "").replace(/[\\/]+$/, "");
				expanded = subfoldersOf(p, scanned ?? []).filter((d) => d !== outDir);
				for (const d of expanded) dirs.add(d);
			} else if (scanned === null) expanded = [p];
			else if (scanned.length > 0) {
				expanded = scanned;
				for (const f of scanned) if (!roots.has(f)) roots.set(f, p);
			} else if (folderInput) {
				expanded = [p];
				dirs.add(p);
			} else expanded = [];
			for (const f of expanded) if (!files.includes(f)) files.push(f);
		}
		const added: StagedItem[] = [];
		for (const path of files) {
			if (staged.value.some((s) => s.path === path)) continue;
			if (def.singleInput) staged.value = [];
			const item: StagedItem = {
				id: crypto.randomUUID(),
				path,
				name: basename(path),
				size: 0,
				outExt: def.deriveOutput ? extOf(def.deriveOutput(path, store, dirs.has(path))) : "",
				dir: dirs.has(path),
				...(roots.has(path) ? { sourceRoot: roots.get(path) } : {}),
			};
			staged.value.push(item);
			// `item` is the raw object; only the proxy in `staged.value` is reactive.
			const entry = staged.value[staged.value.length - 1]!;
			added.push(entry);
			// Folder sizes are hidden by StagedList, so skip the IPC round trip.
			if (!dirs.has(path)) {
				void fileSize(path).then((n) => {
					entry.size = n;
				});
			}
		}
		if (!added.length || !def.onStaged) return;
		def.onStaged(store, added);
		// onStaged may switch an option that picks the output extension.
		const derive = def.deriveOutput;
		if (!derive) return;
		const ids = new Set(added.map((item) => item.id));
		for (const item of staged.value) {
			if (ids.has(item.id)) item.outExt = extOf(derive(item.path, store, item.dir));
		}
	}

	function remove(id: string) {
		staged.value = staged.value.filter((s) => s.id !== id);
	}

	function clear() {
		staged.value = [];
	}

	return { staged, add, remove, clear };
}
