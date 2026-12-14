import { add, formatBytes, hex } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";
import { xboxTitleRows } from "./xbox";

function xenonRatio(logicalSize: number, compressedSize: number): number {
	return logicalSize > 0 ? (1 - compressedSize / logicalSize) * 100 : 0;
}

export const xenon: KindModule<"xenon"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const rom: InspectField[] = [];
		add(container, "Container", "ZArchive");
		add(container, "Compressed size", formatBytes(info.compressed_size));
		add(container, "Logical size", formatBytes(info.logical_size));
		add(container, "Ratio", `${xenonRatio(info.logical_size, info.compressed_size).toFixed(1)}%`);
		add(container, "Blocks", info.block_count);
		add(container, "Files", `${info.file_count} (${info.dir_count} dirs)`);
		const xex = info.xex;
		if (info.xbe) {
			xboxTitleRows(rom, info.xbe, xex, info.logical_size);
		} else {
			add(rom, "Title", xex?.title_name);
			add(rom, "Title ID", xex?.title_id_hex);
			add(rom, "Content type", "Game");
			add(rom, "Version", xex?.version);
			add(rom, "Region", xex?.region_names.join(", "));
			add(rom, "Size", formatBytes(info.logical_size));
			add(rom, "Media ID", xex && xex.media_id.toString(16).padStart(8, "0").toUpperCase());
			add(rom, "Disc", xex && `${xex.disc_number}/${xex.disc_count}`);
			add(rom, "Original PE name", xex?.original_pe_name);
			add(rom, "default.xex", info.has_default_xex ? "present" : "missing");
			if (xex) {
				if (xex.platform > 0) add(rom, "Platform", xex.platform);
				add(rom, "Base version", xex.base_version);
				add(rom, "Version raw", `0x${hex(xex.version_raw, 8)}`);
				add(rom, "Allowed media", `0x${hex(xex.allowed_media, 8)}`);
				add(rom, "Region raw", `0x${hex(xex.region, 8)}`);
			}
		}
		const innerFiles = info.root_entries.map((e) => ({ name: e.name, detail: e.is_file ? formatBytes(e.size) : "dir" }));
		if (info.file_count + info.dir_count > info.root_entries.length) {
			innerFiles.push({ name: `${info.file_count} files, ${info.dir_count} dirs`, detail: "" });
		}
		return { container, rom, innerTitle: "Archive files", innerFiles };
	},
	title: (info) => info.xbe?.title_name || info.xex?.title_name || "Xbox 360 image",
	size: (info) => info.compressed_size,
	console: () => "Xbox 360",
	format: () => "ZAR",
	stats(info) {
		const titleIdHex = (info.xbe ?? info.xex)?.title_id_hex;
		return [
			...(titleIdHex ? [{ label: "Title ID", value: titleIdHex }] : []),
			{
				label: "Ratio",
				value: `${xenonRatio(info.logical_size, info.compressed_size).toFixed(1)}%`,
				color: "green" as const,
			},
			{ label: "Blocks", value: String(info.block_count) },
		];
	},
	titleId: (info) => ((info.xbe ?? info.xex)?.title_id_hex ?? null),
};
