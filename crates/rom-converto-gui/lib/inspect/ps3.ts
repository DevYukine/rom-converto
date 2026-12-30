import type { Ps3Source } from "../../types/generated/info";
import { ps3RootFiles, ps3Rom } from "./shared";
import type { InspectBuild, KindModule } from "./types";

const FORMATS: Record<Ps3Source, string> = { disc: "DISC", folder: "FOLDER", zar: "ZAR" };

export const ps3: KindModule<"ps3"> = {
	build(info): InspectBuild {
		return {
			rom: ps3Rom(info),
			innerTitle: "Disc files",
			innerFiles: ps3RootFiles(info),
		};
	},
	title: (info) => info.title || info.title_id || "PS3 disc",
	size: (info) => info.size_bytes,
	console: () => "PS3",
	format: (info) => FORMATS[info.source],
	media: (info) => (info.source === "disc" ? "BD" : null),
	meta: (info) => [info.region, info.version && `v${info.version}`],
	stats: (info) => [
		...(info.title_id ? [{ label: "Title ID", value: info.title_id }] : []),
		...(info.encrypted !== null
			? [{ label: "Encryption", value: info.encrypted ? "encrypted" : "decrypted ✓" }]
			: []),
	],
	titleId: (info) => info.title_id ?? "",
};
