import { describe, expect, it, vi } from "vitest";
import type { UpdateEvent } from "~/types";
import { createUpdater, promptOpen, type UpdateState } from "./updater";

const flatpak = { manager: "Flatpak", command: "flatpak update io.github.devyukine.rom-converto" };

describe("updater", () => {
	it("is safe outside Tauri", async () => {
		const updater = createUpdater(false);
		await updater.checkForUpdate();
		expect(updater.state).toMatchObject({
			phase: "error",
			error: "Update checks require the desktop app.",
		});
	});

	it("reports when the current version is up to date", async () => {
		const updater = createUpdater(true, undefined, {
			check: async () => null,
			install: vi.fn(),
			source: async () => null,
		});
		await updater.checkForUpdate();
		expect(updater.state.phase).toBe("up-to-date");
	});

	it("downloads and installs an available update", async () => {
		const seen: number[] = [];
		const install = vi.fn(async (onEvent: (event: UpdateEvent) => void) => {
			onEvent({ kind: "progress", downloaded: 100, total: 400 });
			// An understated Content-Length must not push the bar past full.
			onEvent({ kind: "progress", downloaded: 500, total: 400 });
			onEvent({ kind: "installing" });
		});
		const updater = createUpdater(true, (s) => seen.push(s.progress), {
			check: async () => "2.0.0",
			install,
			source: async () => null,
		});

		await updater.checkForUpdate();
		expect(updater.state).toMatchObject({ phase: "available", availableVersion: "2.0.0" });
		await updater.installUpdate();
		expect(install).toHaveBeenCalledOnce();
		expect(updater.state.phase).toBe("installing");
		expect(seen.filter((p, i) => p >= 0 && p !== seen[i - 1])).toEqual([0.25, 1]);
	});

	it("reports an install failure", async () => {
		const updater = createUpdater(true, undefined, {
			check: async () => "2.0.0",
			source: async () => null,
			install: async () => {
				throw new Error("signature mismatch");
			},
		});
		await updater.checkForUpdate();
		await updater.installUpdate();
		expect(updater.state).toMatchObject({ phase: "error", error: "Error: signature mismatch" });
	});

	it("prevents duplicate checks", async () => {
		const check = vi.fn(async () => null);
		const updater = createUpdater(true, undefined, { check, install: vi.fn(), source: async () => null });
		await Promise.all([updater.checkForUpdate(), updater.checkForUpdate()]);
		expect(check).toHaveBeenCalledOnce();
	});

	it("never checks a managed install", async () => {
		const check = vi.fn(async () => null);
		const updater = createUpdater(true, undefined, { check, install: vi.fn(), source: async () => flatpak });
		await updater.checkForUpdate();
		expect(check).not.toHaveBeenCalled();
		expect(updater.state.phase).toBe("managed");
		expect(updater.state.managed).toEqual(flatpak);
	});

	it("treats a failed source lookup as a direct install", async () => {
		const check = vi.fn(async () => null);
		const source = vi.fn(async () => {
			throw new Error("detect failed");
		});
		const updater = createUpdater(true, undefined, { check, install: vi.fn(), source });
		await updater.checkForUpdate();
		expect(check).toHaveBeenCalledOnce();
		expect(updater.state.phase).toBe("up-to-date");
	});

	it("resolves the install source once", async () => {
		const check = vi.fn(async () => null);
		const source = vi.fn(async () => flatpak);
		const updater = createUpdater(true, undefined, { check, install: vi.fn(), source });
		await updater.loadSource();
		expect(updater.state.phase).toBe("managed");
		await updater.loadSource();
		expect(source).toHaveBeenCalledOnce();
		expect(check).not.toHaveBeenCalled();
	});
});

describe("promptOpen", () => {
	const at = (phase: UpdateState["phase"], availableVersion = "2.0.0"): UpdateState => ({
		phase,
		availableVersion,
		progress: -1,
		error: "",
		managed: null,
	});

	it("opens for a found version the user has not hidden", () => {
		expect(promptOpen(at("available"), ["", ""], false)).toBe(true);
	});

	it("stays closed for a dismissed or skipped version", () => {
		expect(promptOpen(at("available"), ["2.0.0", ""], false)).toBe(false);
		expect(promptOpen(at("available"), ["", "2.0.0"], false)).toBe(false);
		expect(promptOpen(at("available", "2.1.0"), ["2.0.0", ""], false)).toBe(true);
	});

	it("stays open through an install and its failure, but not a failed check", () => {
		expect(promptOpen(at("downloading"), ["2.0.0"], true)).toBe(true);
		expect(promptOpen(at("installing"), ["2.0.0"], true)).toBe(true);
		expect(promptOpen(at("error"), [], true)).toBe(true);
		expect(promptOpen(at("error"), [], false)).toBe(false);
	});

	it("holds still during a re-check and closes once up to date", () => {
		expect(promptOpen(at("checking"), [], false)).toBe(true);
		expect(promptOpen(at("checking", ""), [], false)).toBe(false);
		expect(promptOpen(at("up-to-date", ""), [], false)).toBe(false);
	});

	it("never treats an empty version as found", () => {
		expect(promptOpen(at("available", ""), ["", ""], false)).toBe(false);
	});

	it("stays closed for a managed install", () => {
		expect(promptOpen({ ...at("managed"), managed: flatpak }, [], false)).toBe(false);
	});
});
