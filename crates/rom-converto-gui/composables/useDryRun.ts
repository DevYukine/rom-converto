import { computed, onBeforeUnmount, ref } from "vue";
import { invoke } from "~/lib/ipc";
import { buildCliCommand } from "~/composables/useCliEcho";
import { useProgress } from "~/composables/useProgress";
import { commonFolder } from "~/lib/dry-run";
import { dryRunArgs, type RunPayload } from "~/lib/opdefs/types";
import type { PlanEntry, RunOutcome } from "~/types";

export interface DryRunJob {
	command: string;
	args: RunPayload;
	// Names the item in an error entry.
	source: string;
}

export interface DryRunResult {
	command: string;
	entries: PlanEntry[];
	inputRoot: string;
	outputRoot: string;
}

let instances = 0;

export function useDryRun() {
	// Its own channel: an op's progress key would drive the live page too, and
	// a shared one would mix in a run that is still stopping on another page.
	const progressKey = `dry-run-${++instances}`;
	const state = useProgress(progressKey);
	const running = ref(false);
	const result = ref<DryRunResult | null>(null);
	const jobCount = ref(0);
	const jobNumber = ref(0);
	const aborted = ref(false);
	let taskId = "";

	const progress = computed(() => {
		if (aborted.value) return "Stopping";
		const message = state.message.value;
		const job = jobCount.value > 1 ? `Checking ${jobNumber.value} of ${jobCount.value}` : "";
		if (!message) return job || "Getting started";
		const phase = job ? `${job}: ${message}` : message;
		const { current, total, percent } = state;
		if (current.value >= total.value) return phase;
		// A large total counts bytes.
		return `${phase}, ${total.value < 100_000 ? `${current.value} of ${total.value}` : `${percent.value}%`}`;
	});

	function outputRoot(jobs: DryRunJob[], entries: PlanEntry[]): string {
		const dir = jobs[0]!.args.request.options.output_dir;
		if (dir && jobs.every((job) => job.args.request.options.output_dir === dir)) return dir;
		return commonFolder(entries.flatMap((entry) => entry.output ?? []));
	}

	async function start(jobs: DryRunJob[]) {
		if (running.value || !jobs.length) return;
		running.value = true;
		aborted.value = false;
		result.value = null;
		jobCount.value = jobs.length;
		const entries: PlanEntry[] = [];
		try {
			for (const [index, job] of jobs.entries()) {
				jobNumber.value = index + 1;
				taskId = `job-${crypto.randomUUID()}`;
				state.reset();
				const { source } = job;
				try {
					const outcome = await invoke<RunOutcome>(job.command, {
						...dryRunArgs(job.args),
						taskId,
						progressKey,
					});
					if (aborted.value) return;
					if (outcome.entries.length) {
						for (const entry of outcome.entries) entries.push(entry);
					} else {
						const status = outcome.status !== 0 ? "attention" : "skip";
						entries.push({ status, label: "Nothing planned", source, files: null, output: null, note: outcome.message });
					}
				} catch (e) {
					const note = String(e);
					if (aborted.value || note.includes("operation cancelled")) return;
					entries.push({ status: "attention", label: "Fails", source, files: null, output: null, note });
				}
			}
			const first = jobs[0]!.args;
			const library = jobs.length === 1 && first.request.operation === "organize" ? first.request.input : null;
			result.value = {
				command: `${buildCliCommand(first)} --dry-run`,
				entries,
				inputRoot: library ?? commonFolder(jobs.map((job) => job.source)),
				outputRoot: outputRoot(jobs, entries),
			};
		} finally {
			running.value = false;
		}
	}

	function cancel() {
		if (!running.value || aborted.value) return;
		aborted.value = true;
		void invoke("cmd_cancel", { taskId });
	}

	function close() {
		result.value = null;
	}

	onBeforeUnmount(cancel);

	return { running, progress, result, start, cancel, close };
}
