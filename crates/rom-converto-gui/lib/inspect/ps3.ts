import { formatBytes, ps3Rom } from "./shared";
import type { InspectBuild, KindModule } from "./types";

export const ps3: KindModule<"ps3"> = {
	build(info): InspectBuild {
		return {
			rom: ps3Rom(info),
			innerTitle: "Disc files",
			innerFiles: info.root_files.map((e) => ({ name: e.name, detail: e.is_dir ? "dir" : formatBytes(e.size) })),
		};
	},
	title: (info) => info.title || info.title_id || "PS3 disc",
	size: (info) => info.size_bytes,
	console: () => "PS3",
	format: () => "DISC",
	media: () => "BD",
	meta: (info) => [info.region, info.version && `v${info.version}`],
	stats: (info) => [
		...(info.title_id ? [{ label: "Title ID", value: info.title_id }] : []),
		...(info.encrypted !== null
			? [{ label: "Encryption", value: info.encrypted ? "encrypted" : "decrypted ✓" }]
			: []),
	],
	titleId: (info) => info.title_id ?? "",
};
