import { describe, expect, it } from "vitest";
import { actionLabel } from "./organize-actions";

describe("actionLabel", () => {
	it("labels plain actions and converter suffixes", () => {
		expect(actionLabel("zip")).toBe("Zip");
		expect(actionLabel("clean")).toBe("Clean");
		expect(actionLabel("dol.compress")).toBe("Compress");
		expect(actionLabel("chd.migrate")).toBe("Migrate");
		expect(actionLabel("ctr.convert")).toBe("Convert");
		expect(actionLabel("nx.decrypt")).toBe("Decrypt");
	});

	it("labels no-op actions with an empty string and passes unknown actions through", () => {
		expect(actionLabel("skip")).toBe("");
		expect(actionLabel("organize")).toBe("");
		expect(actionLabel("something.else")).toBe("something.else");
	});
});
