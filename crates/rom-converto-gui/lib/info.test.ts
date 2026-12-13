import { describe, expect, it } from "vitest";
import { imageToDataUrl } from "./info";

describe("imageToDataUrl", () => {
	it("wraps the base64 PNG in a PNG data URL", () => {
		const png_base64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
		expect(imageToDataUrl({ png_base64, width: 1, height: 1 })).toBe(`data:image/png;base64,${png_base64}`);
	});
});
