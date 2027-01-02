import type { ResultKind } from "~/stores/queue";
import type { RunOptions, RunRequest } from "~/types";
import { hasArchiveExt, withOutputDir } from "~/composables/useDerivedPath";

// A store field is bound live to a control; the concrete op stores are
// heterogeneous Pinia setup stores, so binding is keyed by field name.
export type OpStore = Record<string, any>;

export interface StagedItem {
	id: string;
	path: string;
	name: string;
	size: number;
	outExt: string;
	// Staged as a folder (an op with a folder picker whose directory held no eligible files).
	dir?: boolean;
	// The dropped or picked folder this file was scanned from; unset for files added one by one.
	sourceRoot?: string;
}

export type FieldKind =
	| "slider"
	| "segmented"
	| "select"
	| "toggle"
	| "kv"
	| "number"
	| "text"
	| "file"
	| "multiselect";

export type KvColor = "t3" | "blue" | "green" | "yellow" | "red";

interface FieldBase {
	kind: FieldKind;
	key: string;
	label: string;
	section?: string;
	hint?: string;
	tooltip?: string;
	visible?: (store: OpStore) => boolean;
}

export interface SliderField extends FieldBase {
	kind: "slider";
	min: number;
	max: number;
	formatValue?: (value: number) => string;
}

export interface SegmentedField extends FieldBase {
	kind: "segmented";
	options: { label: string; value: string }[];
	// Runs after the user picks a segment (not on programmatic writes).
	onSet?: (store: OpStore) => void;
}

export interface SelectField extends FieldBase {
	kind: "select";
	options: { label: string; value: string | number }[];
}

export interface ToggleField extends FieldBase {
	kind: "toggle";
	description?: string;
	note?: (store: OpStore) => string | false;
	disabled?: (store: OpStore) => boolean;
}

export interface KvField extends FieldBase {
	kind: "kv";
	display: (store: OpStore) => string;
	color?: KvColor;
	onClick?: (store: OpStore) => void;
}

export interface NumberField extends FieldBase {
	kind: "number";
	placeholder?: string;
	// Inclusive bounds the input validates against.
	min?: number;
	max?: number;
}

export interface TextField extends FieldBase {
	kind: "text";
	placeholder?: string;
	// Renders a textarea; the value is one entry per line.
	multiline?: boolean;
}

export interface FileField extends FieldBase {
	kind: "file";
	filters?: { name: string; extensions: string[] }[];
	placeholder?: string;
	directory?: boolean;
	display: (store: OpStore) => string;
	// Overrides the clickable-blue value color, e.g. found/missing state.
	color?: (store: OpStore) => KvColor | undefined;
}

// Store value is a string[]; selection order is preserved and doubles as
// priority. Default [] means "auto".
export interface MultiselectField extends FieldBase {
	kind: "multiselect";
	options: { value: string; label: string }[];
	max?: number;
	placeholder?: string;
}

export type FieldDef =
	| SliderField
	| SegmentedField
	| SelectField
	| ToggleField
	| KvField
	| NumberField
	| TextField
	| FileField
	| MultiselectField;

export interface OutputRow {
	kind: "directory" | "template" | "text" | "report" | "save";
	label: string;
	display: (store: OpStore) => string;
	placeholder?: string;
	// kind "directory" only: an empty value is invalid, so the picker offers
	// no row that clears back to the placeholder.
	required?: boolean;
	// kind "directory" only: the stored path (empty when unset), which the
	// picker compares against its entries to mark the selection.
	value?: (store: OpStore) => string;
	set?: (store: OpStore, value: string) => void;
	color?: "t3" | "blue" | "green" | "yellow";
	tooltip?: string;
	// kind "save" only: save-dialog filters and suggested filename.
	filters?: { name: string; extensions: string[] }[];
	defaultPath?: string;
}

export interface OpDef {
	op: string;
	console: string;
	opLabel: string;
	storeId: string;
	useStore: () => OpStore;
	command: string | ((store: OpStore) => string);
	resultKind: ResultKind;

	title: string;
	// Heading of the main options card; "Options" when unset.
	optionsTitle?: string;
	subtitle: string;
	dropText: string;
	acceptedExts: string[];
	browseFilters?: { name: string; extensions: string[] }[];
	singleInput?: boolean;
	// Input is a directory; DropZone offers a folder-picker instead of a file dialog.
	browseDirectory?: boolean;
	// Input can be a file or a directory; DropZone offers both pickers.
	browseAlsoDirectory?: boolean;
	// A file that makes a dropped folder one input, even when the folder also
	// holds files the scan would pick up. An op that takes folders only also
	// looks for it below a dropped folder, and stages each folder that holds it.
	folderMarker?: string;
	// A second file such a folder must hold, for a marker that another
	// console's game folder has too.
	folderAlsoHolds?: string;
	// false: a dropped folder is ignored instead of scanned for inputs.
	scanFolders?: boolean;
	// True while the input is a base folder (Merge Switch game folders): a
	// dropped or browsed folder stages each immediate subfolder holding a
	// matching file as one folder item, DropZone picks folders, and every item
	// runs as its own job even when the def sets `buildArgsAll`.
	subfolderItems?: (store: OpStore) => boolean;

	// Fixed progress/cancel key for commands that hardcode one (cue, hash,
	// dat, cdn). When absent each job gets a unique `job-<uuid>` key.
	progressKey?: string | ((store: OpStore) => string);

	fields: FieldDef[];
	note?: string;
	// Prominent callout shown between the page head and the drop zone.
	warning?: string;
	outputRows: OutputRow[];

	showConflict?: boolean;
	renameDisabled?: boolean;
	showVerify?: boolean;
	verifyLabel?: string;
	// Replaces the generic verify-toggle tooltip when the op's check differs.
	verifyTooltip?: string;
	showDryRun?: boolean;
	actionNote: string;
	// A message disables Run and Dry run; the op shows it itself (e.g. as a field note). null lets them run.
	runBlocked?: (store: OpStore, items?: StagedItem[]) => string | null;
	// The action row shows the runBlocked message in place of actionNote.
	showBlockedReason?: boolean;

	// Runs after new items are staged (e.g. to adapt defaults to the input kind).
	onStaged?: (store: OpStore, items: StagedItem[]) => void;

	// Output path shown in the staged-row meta and the dry-run plan. `dir` is
	// set for a folder that is the input itself.
	deriveOutput?: (input: string, store: OpStore, dir?: boolean) => string;
	buildArgs: (store: OpStore, item: StagedItem, taskId: string) => RunPayload;
	// When set, all staged items build a single spec instead of one per item
	// (e.g. merge, which combines every dropped file into one output). Read it
	// through `combinedArgs`, which honours `subfolderItems`.
	buildArgsAll?: (store: OpStore, items: StagedItem[], taskId: string) => RunPayload;
	chips: (store: OpStore) => string;
}

// Ops that write a whole directory instead of deriving a single output
// file, so they have no report row. With a template the Directory is the
// parent of the folder the template names, unless `templateNote` says the
// template names files inside it. A row that names the output
// folder itself (not its parent) passes that folder's default, such as
// "<input>_unbundled", as the placeholder.
export function directoryOutputRows(tooltip: string, placeholder = "Same as source", templateNote = ""): OutputRow[] {
	return [
		{
			kind: "directory",
			label: "Directory",
			display: (s) => s.outputDir || "",
			placeholder,
			value: (s) => s.outputDir,
			set: (s, v) => { s.outputDir = v; },
			tooltip: templateNote ? tooltip : `${tooltip} With a template, this is the parent folder the template's folder goes into.`,
		},
		templateRow(templateNote),
	];
}

// One `cmd_run` payload: the RunRequest the library runner deserialises, plus
// the task id and report flag the shim reads beside it. Only the options an op
// actually sets travel; the runner defaults the rest.
// A type alias, not an interface: it has to stay assignable to the
// `Record<string, unknown>` the Tauri `invoke` shim takes.
export type RunPayload = {
	taskId: string;
	report: boolean;
	// Read by the queue, which writes one report per finished group.
	reportFile: string | null;
	request: Omit<RunRequest, "options"> & { options: Partial<RunOptions> };
};

// Rename writes a numbered sibling name, which the runner refuses for
// directory outputs. A rename inherited from the app default becomes error,
// which is what a queued rename would have ended in anyway.
export function directoryConflict(onConflict: string): string {
	return onConflict === "rename" ? "error" : onConflict;
}

// Option keys are the runner's own snake_case names; unknown keys are rejected
// by the backend.
export function runArgs(
	operation: string,
	input: string | null,
	output: string | null,
	options: Partial<RunOptions>,
	dryRun: boolean,
	taskId: string,
	report: string | null = null,
): RunPayload {
	return {
		taskId,
		report: !!report,
		reportFile: report,
		request: {
			schema: null,
			operation,
			input,
			output,
			config: null,
			preset: null,
			options,
			dry_run: dryRun,
		},
	};
}

// One path out of the RunRequest inside a `cmd_run` payload, for job names,
// plan lines and result rows.
export function requestPath(args: RunPayload, field: "input" | "output"): string {
	return args.request[field] ?? "";
}

// Why the delete toggle is off, or "" when it is usable. `noOutputCheck` marks
// pages whose verify toggle only hashes the output: the runner keeps every
// original when verify_after runs on a format it cannot check.
function deleteSourceBlock(store: OpStore, noOutputCheck: boolean): string {
	if (noOutputCheck && store.verifyAfter) {
		return "This format has no output check, so with Compute output hash on every original is kept. Turn it off to delete originals.";
	}
	return "";
}

export const deleteSourceField = (noOutputCheck = false): ToggleField => ({
	kind: "toggle",
	key: "deleteSource",
	label: "Delete originals after success",
	tooltip:
		"Deletes each input, its track files, and a folder it leaves empty, after the output was written. Failed and skipped items keep their sources.",
	disabled: (store) => !!deleteSourceBlock(store, noOutputCheck),
	note: (store) => deleteSourceBlock(store, noOutputCheck),
});

// The scan root of a staged item travels with delete_source so the runner
// prunes emptied folders only up to the folder the user dropped.
export function withSourceRoot(args: RunPayload, item: StagedItem): RunPayload {
	if (!args.request.options.delete_source || !item.sourceRoot) return args;
	return { ...args, request: { ...args.request, options: { ...args.request.options, source_root: item.sourceRoot } } };
}

// The output/safety tail every write op puts in its RunOptions. `verify_after`
// travels only for the ops that show the toggle, which are exactly the stores
// carrying the field. `delete_source` follows the same rule.
export function commonOptions(store: OpStore, noOutputCheck = false): Partial<RunOptions> {
	return {
		on_conflict: store.onConflict,
		skip_space_check: store.skipSpaceCheck,
		...templateOptions(store),
		...("verifyAfter" in store ? { verify_after: store.verifyAfter } : {}),
		...("deleteSource" in store ? { delete_source: store.deleteSource && !deleteSourceBlock(store, noOutputCheck) } : {}),
	};
}

// Turns a payload into its dry-run twin.
export function dryRunArgs(args: RunPayload): RunPayload {
	return { ...args, request: { ...args.request, dry_run: true } };
}

// The single spec every staged item folds into, or null when each item runs
// as its own job.
export function combinedArgs(def: OpDef, store: OpStore, items: StagedItem[], taskId: string): RunPayload | null {
	if (!def.buildArgsAll || def.subfolderItems?.(store)) return null;
	return def.buildArgsAll(store, items, taskId);
}

// The page's CLI echo has to match what queuing sends: a def with
// `buildArgsAll` folds every staged item into one spec, so the echo is built
// from the same list. `sample` is the first staged item, or a placeholder
// when nothing is staged yet.
export function pageEchoArgs(
	def: OpDef,
	store: OpStore,
	items: StagedItem[],
	sample: StagedItem,
	taskId: string,
): RunPayload {
	return combinedArgs(def, store, items.length ? items : [sample], taskId) ?? def.buildArgs(store, sample, taskId);
}

export function templateIsActive(store: OpStore): boolean {
	return typeof store.outputTemplate === "string" && store.outputTemplate.length > 0;
}

export const OUTPUT_TEMPLATE_TOOLTIP =
	"Optional name pattern built from tokens like {title}, {titleId}, {region}, {console}, {serial}, {version}, {displayVersion}, {latestVersion}, {contentType}, {contentCounts}, {baseTitleId}, {disc}, {contentId}, {ext}, and {basename}. Values come from the file's extracted metadata; a token that can't be resolved falls back to the input's plain name. Add :lower to a token to lowercase its value, such as {title:lower}. With a Directory set, the name goes inside it.";

// The Template row every page that writes output shows. `note` adds a
// page-specific sentence after the shared token list.
export function templateRow(note = "", color?: OutputRow["color"]): OutputRow {
	return {
		kind: "template",
		label: "Template",
		color,
		display: (s) => s.outputTemplate || "",
		placeholder: "None",
		set: (s, v) => { s.outputTemplate = v; },
		tooltip: note ? `${OUTPUT_TEMPLATE_TOOLTIP} ${note}` : OUTPUT_TEMPLATE_TOOLTIP,
	};
}

// With a template set the runner names the output, so the chosen directory
// becomes the folder the name goes into. `dir` is the page's directory value
// when it is not `outputDir`.
export function templateOptions(store: OpStore, dir: string = store.outputDir): Partial<RunOptions> {
	return {
		output_template: store.outputTemplate || null,
		...(templateIsActive(store) ? { output_dir: dir || null } : {}),
	};
}

// For hand-built payloads: an active template drops the explicit output.
export function withTemplate(store: OpStore, args: RunPayload, dir?: string): RunPayload {
	if (!templateIsActive(store)) return args;
	return { ...args, request: { ...args.request, output: null, options: { ...args.request.options, ...templateOptions(store, dir) } } };
}

// Shared body for buildArgs on pages whose output the runner derives: an
// archive input keeps the name with the backend (output null plus the output
// directory), an active template hands both to the runner through
// commonOptions, and otherwise the page derives the name itself.
export function runnerDerivedOutput(
	store: OpStore,
	path: string,
	derive: (p: string) => string,
): { output: string | null; options: Partial<RunOptions> } {
	const dir = store.outputDir || "";
	if (hasArchiveExt(path)) return { output: null, options: { output_dir: dir || null } };
	if (templateIsActive(store)) return { output: null, options: {} };
	return { output: withOutputDir(derive(path), dir), options: {} };
}

export function opCommand(def: OpDef, store: OpStore): string {
	return typeof def.command === "function" ? def.command(store) : def.command;
}

export function opProgressKey(def: OpDef, store: OpStore): string | undefined {
	return typeof def.progressKey === "function" ? def.progressKey(store) : def.progressKey;
}

// Mirrors default_candidate_paths() in rom-converto-lib nintendo/nx/keys.rs.
export const NX_KEYS_AUTO = "Automatic (~/.switch/prod.keys)";
export const NX_KEYS_TOOLTIP =
	"Path to prod.keys, used to decrypt Switch content. When unset, the app looks in ~/.switch (the same location nsz uses), then next to the rom-converto executable.";

export function recursiveFields(input = "file"): FieldDef[] {
	return [
		{
			kind: "toggle",
			key: "recursive",
			label: "Recursive",
			description: `Scan the dropped folder and process every ${input} inside it`,
			tooltip:
				`Processes every matching ${input} inside a dropped folder, skipping junk files, instead of only the folder itself.`,
		},
		{
			kind: "number",
			key: "maxDepth",
			label: "Max depth (optional)",
			placeholder: "Unlimited",
			visible: (s) => s.recursive !== false,
			tooltip: "How many folder levels deep the scan goes. Empty means unlimited.",
		},
	];
}

const registry = new Map<string, Map<string, OpDef>>();

export function registerOps(defs: OpDef[]): void {
	for (const def of defs) {
		let consoles = registry.get(def.op);
		if (!consoles) {
			consoles = new Map();
			registry.set(def.op, consoles);
		}
		consoles.set(def.console, def);
	}
}

export function allOpDefs(): OpDef[] {
	return [...registry.values()].flatMap((consoles) => [...consoles.values()]);
}

export function opDef(op: string, console: string): OpDef | undefined {
	return registry.get(op)?.get(console);
}

export function opConsoles(op: string): string[] {
	return [...(registry.get(op)?.keys() ?? [])];
}
