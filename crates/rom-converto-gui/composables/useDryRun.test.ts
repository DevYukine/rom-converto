import { beforeEach, describe, expect, it, vi } from "vitest";
import { useDryRun, type DryRunJob } from "./useDryRun";
import { useProgress } from "./useProgress";
import { runArgs } from "~/lib/opdefs/types";

const ipc = vi.hoisted(() => ({
	invoke: vi.fn(),
	emit: (_payload: Record<string, unknown>) => {},
}));

vi.mock("~/lib/ipc", () => ({
	invoke: ipc.invoke,
	listen: async (_event: string, handler: (event: { payload: unknown }) => void) => {
		ipc.emit = (payload) => handler({ payload });
		return () => {};
	},
}));

const job: DryRunJob = {
	command: "cmd_run",
	args: runArgs("chd.compress", "/lib/a.iso", "/lib/a.chd", {}, false, "t"),
	source: "/lib/a.iso",
};

describe("useDryRun", () => {
	let reject: (reason: string) => void;

	beforeEach(() => {
		ipc.invoke.mockReset();
		ipc.invoke.mockImplementation((cmd: string) =>
			cmd === "cmd_run" ? new Promise((_, r) => { reject = r; }) : Promise.resolve(),
		);
	});

	it("ignores a second start, and cancel stops the loop without a result", async () => {
		const { start, cancel, running, result } = useDryRun();
		const run = start([job, job]);
		expect(running.value).toBe(true);
		await start([job]);
		expect(ipc.invoke).toHaveBeenCalledTimes(1);

		cancel();
		const { taskId } = ipc.invoke.mock.calls[0]![1];
		expect(ipc.invoke).toHaveBeenLastCalledWith("cmd_cancel", { taskId });
		reject("operation cancelled");
		await run;
		expect(ipc.invoke).toHaveBeenCalledTimes(2);
		expect(result.value).toBeNull();
		expect(running.value).toBe(false);
	});

	it("words the progress of one job and of several", async () => {
		const { start, progress } = useDryRun();
		const one = start([job]);
		expect(progress.value).toBe("Getting started");
		const key = ipc.invoke.mock.calls[0]![1].progressKey;
		ipc.emit({ task_id: key, kind: "start", total: 214, current: 0, message: "Reading games" });
		ipc.emit({ task_id: key, kind: "inc", total: 214, current: 12, message: "" });
		expect(progress.value).toBe("Reading games, 12 of 214");
		ipc.emit({ task_id: key, kind: "inc", total: 214, current: 214, message: "" });
		ipc.emit({ task_id: key, kind: "phase", total: 0, current: 0, message: "Checking the output folder" });
		expect(progress.value).toBe("Checking the output folder");
		reject("boom");
		await one;

		const two = start([job, job]);
		expect(useProgress(key).message.value).toBe("");
		expect(progress.value).toBe("Checking 1 of 2");
		ipc.emit({ task_id: key, kind: "start", total: 4_000_000, current: 0, message: "Verifying" });
		ipc.emit({ task_id: key, kind: "inc", total: 4_000_000, current: 1_000_000, message: "" });
		expect(progress.value).toBe("Checking 1 of 2: Verifying, 25%");
		reject("operation cancelled");
		await two;
	});

	it("turns a rejected job into a failing entry and goes on", async () => {
		ipc.invoke.mockRejectedValueOnce("boom").mockResolvedValueOnce({ status: 0, message: "ok", entries: [] });
		const { start, result } = useDryRun();
		await start([job, job]);
		expect(result.value!.entries.map((e) => [e.status, e.label, e.note])).toEqual([
			["attention", "Fails", "boom"],
			["skip", "Nothing planned", "ok"],
		]);
		expect(result.value!.command.endsWith(" --dry-run")).toBe(true);
		expect(result.value!.inputRoot).toBe("/lib");
	});
});
