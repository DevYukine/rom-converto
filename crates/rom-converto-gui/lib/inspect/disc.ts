import { add, formatBytes, volumeRom } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";

export const disc: KindModule<"disc"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		add(container, "Format", info.format);
		add(container, "Size", formatBytes(info.physical_bytes));
		return {
			container,
			rom: info.volume ? volumeRom(info.volume) : [],
			innerTitle: "Tracks",
			innerFiles: info.tracks.map((t) => {
				let detail = `${t.mode} · ${t.sector_size} B/sector`;
				if (t.sectors != null) detail += ` · ${t.sectors} sectors`;
				return { name: `Track ${t.number}`, detail: `${detail} · ${t.file}` };
			}),
		};
	},
	title: (info) => info.volume?.volume_id || "Disc image",
	size: (info) => info.physical_bytes,
	console: () => "Disc",
	format: (info) => info.format,
	meta: (info) => [info.volume?.system_id, info.tracks.length ? `${info.tracks.length} tracks` : null],
};
