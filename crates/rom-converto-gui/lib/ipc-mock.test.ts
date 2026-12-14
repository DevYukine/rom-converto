import { describe, expect, it } from "vitest";
import { handlers } from "./ipc-mock";
import { registeredCommands } from "./source-parsers";

describe("ipc-mock", () => {
	it("covers every command the Tauri backend registers", () => {
		const registered = registeredCommands();
		expect(registered.length).toBeGreaterThan(0);
		const uncovered = registered.filter((cmd) => !(cmd in handlers));
		expect(uncovered).toEqual([]);
	});

	it("scans a folder whose name holds a dot and rejects an image file", async () => {
		const scan = handlers.cmd_scan_dir!;
		await expect(scan({ dir: "~/roms/Game v1.0", exts: ["nsp"] })).resolves.not.toEqual([]);
		await expect(scan({ dir: "~/roms/game.nsp", exts: ["nsp"] })).rejects.toThrow("not a directory");
		await expect(scan({ dir: "~/roms/game.ZIP", exts: ["nsp"] })).rejects.toThrow("not a directory");
		await expect(scan({ dir: "~/roms/game.wbf1", exts: ["wbfs"] })).rejects.toThrow("not a directory");
	});
});
