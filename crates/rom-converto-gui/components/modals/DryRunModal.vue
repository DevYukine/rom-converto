<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import ModalShell from "~/components/modals/ModalShell.vue";
import CliChip from "~/components/ui/CliChip.vue";
import FilterChip from "~/components/ui/FilterChip.vue";
import PrimaryButton from "~/components/ui/PrimaryButton.vue";
import Segmented from "~/components/ui/Segmented.vue";
import VirtualList from "~/components/ui/VirtualList.vue";
import { basename, dirName } from "~/composables/useDerivedPath";
import type { DryRunResult } from "~/composables/useDryRun";
import { groupByLabel, layoutRows, planCounts } from "~/lib/dry-run";
import { relativePath } from "~/lib/scan-stats";
import type { PlanEntry, PlanStatus } from "~/types";

// One wrapping piece of text. `tail` is drawn apart (a changed extension, a
// count) without changing the metrics, so a block measures as plain text.
interface Block {
	cls: string;
	text: string;
	tail: string;
	folder: boolean;
}

type Kind = "head" | "group" | "game" | "folder" | "result";

interface Row {
	kind: Kind;
	indent: number;
	// Blocks per column, and the width each column gets.
	cols: Block[][];
	widths: number[];
	height: number;
	// The collapse key of a layout folder.
	fold?: string;
	open?: boolean;
	// How a layout result gets there: "skip" when it is there already.
	mark?: PlanStatus;
}

const GAP = 24;
const MID = 240;
// Below this list width the action shares the column of the result.
const WIDE = 900;
const GUTTER = 24;
const STEP = 20;
const PAD: Record<Kind, number> = { head: 12, group: 8, game: 9, folder: 6, result: 6 };

const VIEWS = [
	{ label: "Games", value: "games" },
	{ label: "Final layout", value: "layout" },
];
const CHIPS = [
	{ value: "all", label: "All", color: "neutral" },
	{ value: "write", label: "To write", color: "green" },
	{ value: "attention", label: "Needs attention", color: "yellow" },
	{ value: "skip", label: "Skipped", color: "neutral" },
] as const;
const SECTIONS: [PlanStatus, string][] = [
	["attention", "Needs attention"],
	["write", "To write"],
	["skip", "Skipped"],
];
const EMPTY = {
	all: "Nothing is planned.",
	write: "Nothing to write.",
	attention: "Nothing needs attention.",
	skip: "Nothing was skipped.",
	layout: "This run adds nothing to the output folder.",
};
const NONE: ReadonlySet<string> = new Set();

const props = defineProps<{ result: DryRunResult }>();

const emit = defineEmits<{ close: [] }>();

const { show: showToast } = useToast();

const view = ref("games");
const filter = ref<(typeof CHIPS)[number]["value"]>("all");
const collapsed = ref(new Set<string>());
const root = ref<HTMLElement | null>(null);
const sizer = ref<HTMLElement | null>(null);
const list = ref<HTMLElement | null>(null);
const width = ref(0);
// The tallest the plan has been at this width. A shorter filter or view keeps
// that height, so the modal does not resize under the pointer.
const floor = ref(0);
let observer: ResizeObserver | null = null;

const counts = computed(() => planCounts(props.result.entries));
const wide = computed(() => width.value >= WIDE);

const gameWidths = computed(() => {
	if (wide.value) {
		const side = Math.floor((width.value - MID - 2 * GAP) / 2);
		return [side, MID, side];
	}
	const half = Math.floor((width.value - GAP) / 2);
	return [half, half];
});

const heads = computed(() => {
	const { inputRoot, outputRoot } = props.result;
	const from = { label: inputRoot ? "Now in" : "Now", path: inputRoot };
	const to = { label: outputRoot ? "After the run in" : "After the run", path: outputRoot };
	return wide.value ? [from, { label: "What happens", path: "" }, to] : [from, to];
});

const results = computed(() => layoutRows(props.result.entries, props.result.outputRoot, NONE).filter((row) => !row.folder));
const legend = computed(() => {
	const marks = { write: 0, attention: 0, skip: 0 };
	for (const row of results.value) marks[markOf(row.entries)]++;
	const texts: [PlanStatus, string][] = [
		["write", `${marks.write} new`],
		["attention", `${marks.attention} ${marks.attention === 1 ? "needs" : "need"} attention`],
		["skip", `${marks.skip} already there`],
	];
	return texts.filter(([mark]) => marks[mark]);
});

function block(kind: string, text: string, tail = "", folder = false): Block {
	return { cls: `rc-t rc-t--${kind}${folder ? " rc-t--folder" : ""}`, text, tail, folder };
}

function count(n: number, noun: string): string {
	return `${n} ${noun}${n === 1 ? "" : "s"}`;
}

function markOf(entries: PlanEntry[]): PlanStatus {
	if (entries.every((entry) => entry.status === "skip")) return "skip";
	return entries.some((entry) => entry.status === "attention") ? "attention" : "write";
}

function place(path: string, base: string): { name: string; dir: string } {
	const relative = relativePath(path, base, "path");
	return { name: basename(relative), dir: dirName(relative) };
}

function stem(name: string): string {
	const dot = name.lastIndexOf(".");
	return dot > 0 ? name.slice(0, dot) : name;
}

function before(entry: PlanEntry): Block[] {
	const { name, dir } = place(entry.source, props.result.inputRoot);
	if (entry.files === null) return dir ? [block("name", name), block("quiet", `In ${dir}`)] : [block("name", name)];
	const folder = `Game folder with ${count(entry.files, "file")}`;
	return [block("name", name, "", true), block("quiet", dir ? `${folder}, in ${dir}` : folder)];
}

// An unchanged name stays quiet, and a name that only gets a new extension
// keeps its quiet stem, so the part that changes is the part that stands out.
function after(entry: PlanEntry): Block[] {
	if (!entry.output) return [];
	const { name, dir } = place(entry.output, props.result.outputRoot);
	const old = basename(entry.source);
	const same = stem(name);
	const renamed = name === old ? block("kept", name) : same === stem(old) ? block("kept", same, name.slice(same.length)) : block("name", name);
	return dir ? [renamed, block("quiet", `In ${dir}`)] : [renamed];
}

// A skipped entry sits under its reason, so only its own detail is left to
// say. The note of an entry that needs attention is the reason it does.
function action(entry: PlanEntry): Block[] {
	if (entry.status === "skip") return entry.note ? [block("text", entry.note)] : [];
	const label = block("text", entry.label);
	return entry.note ? [label, block(entry.status === "attention" ? "warn" : "quiet", entry.note)] : [label];
}

function game(entry: PlanEntry): Row {
	const from = before(entry);
	const what = action(entry);
	const to = after(entry);
	const row = { kind: "game" as const, indent: 0, height: 0 };
	if (!wide.value) {
		const joined = what.length && to.length ? [...what, block("gap", ""), ...to] : [...what, ...to];
		return { ...row, cols: [from, joined], widths: gameWidths.value };
	}
	if (to.length) return { ...row, cols: [from, what, to], widths: gameWidths.value };
	// With no result to show, what happens gets the room of both columns.
	return { ...row, cols: [from, what], widths: [gameWidths.value[0]!, width.value - gameWidths.value[0]! - GAP] };
}

function head(kind: Kind, style: string, title: string, size: number): Row {
	return { kind, indent: 0, cols: [[block(style, title, ` ${size}`)]], widths: [width.value], height: 0 };
}

function gameRows(): Row[] {
	const rows: Row[] = [];
	for (const [status, title] of SECTIONS) {
		if (filter.value !== "all" && filter.value !== status) continue;
		const entries = props.result.entries.filter((entry) => entry.status === status);
		if (!entries.length) continue;
		if (filter.value === "all" && props.result.entries.length > 1) rows.push(head("head", `head rc-t--${status}`, title, entries.length));
		if (status !== "skip") {
			for (const entry of entries) rows.push(game(entry));
			continue;
		}
		for (const group of groupByLabel(entries)) {
			rows.push(head("group", "group", group.label, group.entries.length));
			for (const entry of group.entries) rows.push(game(entry));
		}
	}
	return rows;
}

function treeRows(): Row[] {
	return layoutRows(props.result.entries, props.result.outputRoot, collapsed.value).map((row) => {
		const indent = row.depth * STEP + GUTTER;
		const room = width.value - indent - GAP;
		const name = Math.floor(room * 0.55);
		const widths = [name, room - name];
		if (row.folder) {
			const cols = [[block("dir", row.name)], [block("quiet", count(row.results, "item"))]];
			return { kind: "folder", indent, cols, widths, height: 0, fold: row.path, open: !collapsed.value.has(row.path) };
		}
		// Keyed by text: sources that share an action say it once.
		const how = new Map<string, string>();
		for (const entry of row.entries) how.set(entry.label, "text");
		for (const entry of row.entries) if (entry.note) how.set(entry.note, entry.status === "attention" ? "warn" : "quiet");
		for (const entry of row.entries) {
			const source = relativePath(entry.source, props.result.inputRoot, "path");
			how.set(entry.files === null ? `From ${source}` : `From ${source}, a folder with ${count(entry.files, "file")}`, "quiet");
		}
		const mark = markOf(row.entries);
		const cols = [[block(mark === "skip" ? "kept" : "name", row.name)], [...how].map(([text, kind]) => block(kind, text))];
		return { kind: "result", indent, cols, widths, height: 0, mark };
	});
}

// Height of a block by its class, width and text. VirtualList needs every row
// height before it renders, and a wrapping name has no height until it is laid
// out, so each new text is laid out once in the hidden sizer.
const heights = new Map<string, number>();

function heightKey(item: Block, column: number): string {
	return `${item.cls}\n${column}\n${item.text}${item.tail}`;
}

function measure(rows: Row[]) {
	const fresh = new Map<string, HTMLElement>();
	for (const row of rows) {
		row.cols.forEach((col, index) => {
			for (const item of col) {
				const key = heightKey(item, row.widths[index]!);
				if (heights.has(key) || fresh.has(key)) continue;
				const element = document.createElement("div");
				element.className = item.cls;
				element.style.width = `${row.widths[index]}px`;
				element.textContent = item.text + item.tail;
				fresh.set(key, element);
			}
		});
	}
	const host = sizer.value!;
	const batch = document.createDocumentFragment();
	for (const element of fresh.values()) batch.append(element);
	host.append(batch);
	for (const [key, element] of fresh) heights.set(key, element.offsetHeight);
	host.replaceChildren();
	for (const row of rows) {
		const tallest = Math.max(...row.cols.map((col, index) => col.reduce((sum, item) => sum + heights.get(heightKey(item, row.widths[index]!))!, 0)));
		row.height = tallest + 2 * PAD[row.kind] + 1;
	}
}

const rows = computed(() => {
	if (!width.value) return [];
	const built = view.value === "games" ? gameRows() : treeRows();
	measure(built);
	return built;
});

function resize() {
	const next = sizer.value!.clientWidth;
	if (next === width.value) return;
	heights.clear();
	floor.value = 0;
	width.value = next;
}

function toggle(path: string) {
	if (!collapsed.value.delete(path)) collapsed.value.add(path);
}

// A focused folder that scrolls out of the list leaves the page, and the
// focus with it, out of reach of the modal's keys.
function keepFocus({ el }: { el: unknown }) {
	if (el === document.activeElement) list.value?.focus({ preventScroll: true });
}

function copied() {
	showToast("Copied");
}

// The modal body scrolls; a new filter or view starts at its top.
watch([view, filter], () => root.value?.parentElement?.scrollTo(0, 0));

watch(rows, () => (floor.value = Math.max(floor.value, root.value!.offsetHeight)), { flush: "post" });

onMounted(() => {
	resize();
	observer = new ResizeObserver(resize);
	observer.observe(sizer.value!);
});

onBeforeUnmount(() => observer?.disconnect());
</script>

<template>
	<ModalShell title="Dry run" :width="1240" @close="emit('close')">
		<template #header-extra>
			<div class="rc-cli">
				<CliChip :command="result.command" @copy="copied" />
			</div>
		</template>

		<div ref="root" class="rc-plan" :style="{ '--floor': `${floor}px` }">
			<div class="rc-bar">
				<div class="rc-bar__top">
					<Segmented v-model="view" :options="VIEWS" aria-label="View" />
					<div v-if="view === 'layout' && results.length" class="rc-legend">
						<span v-for="[mark, text] in legend" :key="mark"><span class="rc-mark" :class="`rc-mark--${mark}`" aria-hidden="true" />{{ text }}</span>
					</div>
					<div v-else-if="view === 'games' && result.entries.length > 1" class="rc-chips" role="group" aria-label="Show">
						<FilterChip
							v-for="chip in CHIPS"
							:key="chip.value"
							:label="chip.label"
							:count="chip.value === 'all' ? result.entries.length : counts[chip.value]"
							:color="chip.color"
							:active="filter === chip.value"
							:aria-pressed="filter === chip.value"
							@click="filter = chip.value"
						/>
					</div>
				</div>
				<div v-if="view === 'games'" class="rc-heads">
					<div v-for="(column, index) in heads" :key="column.label" :style="{ width: `${gameWidths[index]}px` }">
						{{ column.label }} <span class="rc-path">{{ column.path }}</span>
					</div>
				</div>
				<div v-else-if="results.length" class="rc-root">
					<div v-if="result.outputRoot" class="rc-path rc-t--folder">
						<svg class="rc-folder" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
							<path d="M4 4h5l2 3h9v11a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z" />
						</svg>{{ result.outputRoot }}
					</div>
					<p>Files already in the folder that this run does not touch are not listed.</p>
				</div>
			</div>

			<div v-if="rows.length" ref="list" role="region" tabindex="0" :aria-label="view === 'games' ? 'Planned changes' : 'Final layout'">
				<VirtualList :items="rows" :row-height="(row) => row.height" :key-of="(_, index) => String(index)">
					<template #default="{ item: row }">
						<div
							class="rc-row"
							:class="`rc-row--${row.kind}`"
							:style="{ '--pad': `${PAD[row.kind]}px`, '--indent': `${row.indent}px` }"
							@click="row.fold !== undefined && toggle(row.fold)"
						>
							<button v-if="row.fold !== undefined" type="button" class="rc-fold" :aria-expanded="row.open" :aria-label="row.cols[0]![0]!.text" @vue:before-unmount="keepFocus">
								<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
									<path d="m9 6 6 6-6 6" />
								</svg>
							</button>
							<span v-else-if="row.mark" class="rc-mark" :class="`rc-mark--${row.mark}`" aria-hidden="true" />
							<div v-for="(col, index) in row.cols" :key="index" class="rc-col" :style="{ width: `${row.widths[index]}px` }">
								<div v-for="(item, line) in col" :key="line" :class="item.cls">
									<svg v-if="item.folder" class="rc-folder" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
										<path d="M4 4h5l2 3h9v11a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z" />
									</svg>{{ item.text }}<span v-if="item.tail" class="rc-tail">{{ item.tail }}</span>
								</div>
							</div>
						</div>
					</template>
				</VirtualList>
			</div>
			<p v-else-if="width" class="rc-empty">{{ EMPTY[view === "games" ? filter : "layout"] }}</p>

			<div ref="sizer" class="rc-sizer" aria-hidden="true" />
		</div>

		<template #footer>
			<span class="rc-hint">Nothing was written.</span>
			<div class="rc-footer-actions">
				<PrimaryButton variant="outlined" @click="emit('close')">Close</PrimaryButton>
			</div>
		</template>
	</ModalShell>
</template>

<style scoped>
/* Takes the room left in the header, so the title stays on one line. */
.rc-cli {
	display: flex;
	flex: 1 1 0;
	min-width: 0;
}

.rc-cli :deep(.rc-cli-chip) {
	font-size: var(--fs-sm);
}

.rc-plan {
	position: relative;
	min-width: 0;
	/* Over the padding of the scrolling modal body, so the bar starts at its
	   edge and stays there when the list begins to scroll. */
	margin-top: -16px;
	/* At most the room the modal has: the window height less the overlay
	   padding and the modal's borders, header, footer and bottom padding. */
	min-height: min(var(--floor), calc(100vh - 176px));
}

.rc-bar {
	position: sticky;
	/* Sticky offsets count from inside the body's padding. */
	top: -16px;
	z-index: 1;
	padding: 16px 0 8px;
	display: flex;
	flex-direction: column;
	gap: 12px;
	background: var(--card);
	border-bottom: 1px solid var(--a16);
}

/* A short window keeps its few lines for the list. */
@media (height < 620px) {
	.rc-bar {
		position: static;
	}
}

.rc-bar__top {
	display: flex;
	flex-wrap: wrap;
	align-items: center;
	gap: 10px 16px;
}

.rc-chips,
.rc-legend {
	display: flex;
	flex-wrap: wrap;
	gap: 8px;
	margin-left: auto;
}

.rc-legend {
	gap: 6px 20px;
	color: var(--t2);
	font-variant-numeric: tabular-nums;
}

.rc-heads {
	display: flex;
	gap: 24px;
	color: var(--t4);
}

.rc-root {
	display: flex;
	flex-direction: column;
	gap: 4px;
	color: var(--t4);
}

.rc-path {
	font-family: var(--font-mono);
	color: var(--t1);
}

.rc-row {
	position: relative;
	display: flex;
	align-items: flex-start;
	gap: 24px;
	box-sizing: border-box;
	/* Fills the wrapper VirtualList sizes from the measured height. */
	height: 100%;
	padding: var(--pad) 0 var(--pad) var(--indent);
	border-bottom: 1px solid transparent;
}

.rc-row--game,
.rc-row--result {
	border-bottom-color: var(--a10);
}

.rc-row--folder {
	cursor: pointer;
}

.rc-row--folder:hover {
	background: var(--a04);
}

.rc-col {
	flex: none;
	min-width: 0;
}

/* :deep because the sizer's blocks are created outside the template. Lines
   are a whole number of pixels tall, so the measured heights add up exactly. */
.rc-plan :deep(.rc-t) {
	overflow-wrap: anywhere;
	font-size: var(--fs-md);
	line-height: calc(1em + 6px);
}

.rc-plan :deep(.rc-t--name),
.rc-plan :deep(.rc-t--kept),
.rc-plan :deep(.rc-t--dir),
.rc-plan :deep(.rc-t--head) {
	font-size: var(--fs-lg);
}

.rc-plan :deep(.rc-t--name),
.rc-plan :deep(.rc-t--dir),
.rc-plan :deep(.rc-t--head),
.rc-plan :deep(.rc-t--group),
.rc-plan :deep(.rc-t--warn) {
	font-weight: 600;
}

.rc-plan :deep(.rc-t--name),
.rc-plan :deep(.rc-t--dir) {
	color: var(--t0);
}

.rc-plan :deep(.rc-t--kept),
.rc-plan :deep(.rc-t--skip) {
	color: var(--t3);
}

.rc-plan :deep(.rc-t--text) {
	color: var(--t1);
}

.rc-plan :deep(.rc-t--group) {
	color: var(--t2);
}

.rc-plan :deep(.rc-t--quiet) {
	color: var(--t4);
}

.rc-plan :deep(.rc-t--warn),
.rc-plan :deep(.rc-t--attention) {
	color: var(--yellow);
}

.rc-plan :deep(.rc-t--write) {
	color: var(--green);
}

/* Sets the result apart from the action where they share a column. */
.rc-plan :deep(.rc-t--gap) {
	height: 6px;
}

.rc-plan :deep(.rc-t--folder) {
	position: relative;
	padding-left: 22px;
}

.rc-folder {
	position: absolute;
	left: 0;
	top: 2px;
	color: var(--t4);
}

.rc-tail {
	color: var(--t4);
}

/* The new extension of a name that is otherwise unchanged. */
.rc-t--kept > .rc-tail {
	border-radius: 2px;
	background: var(--tint-blue);
	box-shadow: 0 0 0 1px var(--tint-blue);
	color: var(--blue);
}

.rc-fold {
	position: absolute;
	left: calc(var(--indent) - 26px);
	top: calc(var(--pad) - 2px);
	display: flex;
	align-items: center;
	justify-content: center;
	width: 24px;
	height: 24px;
	background: none;
	border: none;
	border-radius: var(--r-sm);
	color: var(--t4);
	cursor: pointer;
	/* Clears the sticky bar when the keyboard brings a folder into view. */
	scroll-margin-top: 128px;
}

.rc-fold > svg {
	transition: transform 0.12s;
}

.rc-fold[aria-expanded="true"] > svg {
	transform: rotate(90deg);
}

/* Filled for a new result, a diamond for one that needs attention, and hollow
   for one that is already there. */
.rc-mark {
	display: inline-block;
	box-sizing: border-box;
	width: 8px;
	height: 8px;
	margin-right: 8px;
	border: 2px solid var(--green);
	border-radius: 50%;
	background: var(--green);
}

.rc-mark--attention {
	border-color: var(--yellow);
	border-radius: 1px;
	background: var(--yellow);
	transform: rotate(45deg);
}

.rc-mark--skip {
	border-color: var(--t4);
	background: none;
}

.rc-row > .rc-mark {
	position: absolute;
	left: calc(var(--indent) - 18px);
	top: calc(var(--pad) + 6px);
	margin: 0;
}

.rc-empty {
	padding: 24px 0;
	color: var(--t4);
}

/* As wide as the plan and never taller, so its observer only fires when
   the width changes, not when the rows it sizes change the height. */
.rc-sizer {
	position: absolute;
	inset: 0 0 auto;
	height: 0;
	overflow: hidden;
	visibility: hidden;
}

.rc-hint {
	flex: 1 1 260px;
	min-width: 0;
	font-size: var(--fs-sm);
	line-height: var(--lh-body);
	color: var(--t5);
	text-wrap: pretty;
}

.rc-footer-actions {
	margin-left: auto;
}
</style>
