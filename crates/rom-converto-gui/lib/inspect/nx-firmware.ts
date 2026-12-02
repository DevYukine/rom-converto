import { add } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";

export const nxFirmware: KindModule<"nx_firmware"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const rom: InspectField[] = [];
		add(container, "Container", "Switch firmware");
		add(container, "NCAs", info.nca_count);
		add(container, "Titles", info.title_count);
		add(container, "Decrypted", info.decrypted ? "yes" : "no");
		add(rom, "Version", info.version);
		return { container, rom };
	},
	title: (info) => `Firmware ${info.version}`,
	// The info carries no byte count, so the card shows no size for it.
	size: () => 0,
	console: () => "Switch",
	format: () => "FIRMWARE",
	stats: (info) => [
		{ label: "NCA files", value: String(info.nca_count) },
		{ label: "Titles", value: String(info.title_count) },
		...(info.decrypted ? [{ label: "Decrypted", value: "yes", color: "green" as const }] : []),
	],
	titleId: () => null,
};
