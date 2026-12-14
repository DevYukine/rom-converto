import { add, formatBytes, hex } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";

export const god: KindModule<"god"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const rom: InspectField[] = [];
		add(container, "Container", "Games on Demand");
		add(container, "Size", formatBytes(info.physical_bytes));
		add(rom, "Title", info.title_name);
		add(rom, "Title ID", hex(info.title_id, 8));
		add(rom, "Content type", "Game");
		add(rom, "Size", formatBytes(info.physical_bytes));
		add(rom, "Media ID", hex(info.media_id, 8));
		return { container, rom };
	},
	title: (info) => info.title_name || "Games on Demand title",
	size: (info) => info.physical_bytes,
	console: () => "Xbox 360",
	format: () => "GOD",
	stats: (info) => [
		{ label: "Title ID", value: hex(info.title_id, 8) },
		{ label: "Media ID", value: hex(info.media_id, 8) },
	],
	titleId: (info) => hex(info.title_id, 8),
};
