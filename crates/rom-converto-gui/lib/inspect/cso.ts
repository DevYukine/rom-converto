import { retroTitle, systemDef } from "./retro";
import { add, discContentId, discContentMeta, discContentRom, formatBytes, ps3RootFiles } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";

export const cso: KindModule<"cso"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		add(container, "Container", `${info.format} v${info.version}`);
		add(container, "Compressed size", formatBytes(info.physical_bytes));
		add(container, "Logical size", formatBytes(info.uncompressed_size));
		add(container, "Ratio", `${info.compression_ratio.toFixed(1)}%`);
		add(container, "Block size", formatBytes(info.block_size));
		add(container, "Blocks", `${info.block_count} (${info.raw_block_count} raw)`);
		add(container, "Index shift", info.index_shift);
		return {
			container,
			rom: info.content ? discContentRom(info.content) : [],
			...(info.content?.kind === "ps3" ? { innerTitle: "Disc files", innerFiles: ps3RootFiles(info.content) } : {}),
		};
	},
	title(info) {
		const fallback = `${info.format} image`;
		if (info.content?.kind === "psp" || info.content?.kind === "ps3") {
			return info.content.title || info.content.title_id || fallback;
		}
		if (info.content?.kind === "psx") return info.content.volume_id || info.content.title_id || fallback;
		if (info.content?.kind === "retro") return retroTitle(info.content) || fallback;
		if (info.content?.kind === "volume") return info.content.volume_id || fallback;
		return fallback;
	},
	size: (info) => info.physical_bytes,
	console(info) {
		if (info.content?.kind === "psx") return info.content.console;
		if (info.content?.kind === "psp") return "PSP";
		if (info.content?.kind === "ps3") return "PS3";
		if (info.content?.kind === "retro") return systemDef(info.content).name;
		return "CSO";
	},
	format: (info) => info.format.toUpperCase(),
	media(info) {
		if (info.content?.kind === "psx") return info.content.media;
		if (info.content?.kind === "psp") return "UMD";
		if (info.content?.kind === "ps3") return "BD";
		if (info.content?.kind === "retro") return systemDef(info.content).media ?? null;
		return null;
	},
	meta: (info) => (info.content ? discContentMeta(info.content) : [`block ${info.block_size}`]),
	stats(info) {
		const id = info.content && discContentId(info.content);
		return [
			...(id ? [{ label: "Title ID", value: id }] : []),
			{ label: "Ratio", value: `${info.compression_ratio.toFixed(1)}%`, color: "green" as const },
			{ label: "Blocks", value: String(info.block_count) },
		];
	},
};
