import { add, formatBytes } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";
import type { X1zInfo } from "~/types";

const CONTENT_NAMES: Record<X1zInfo["content"], string> = {
	base: "Base game",
	dlc: "DLC",
	update: "Update",
	bundle: "Bundle",
};

// Null for a dump folder, and for updates and bundles, whose file data is not counted.
function ratio(info: X1zInfo): string | null {
	if (!info.container || !info.total_file_bytes) return null;
	return `${((1 - info.container.compressed_size / info.total_file_bytes) * 100).toFixed(1)}%`;
}

export const x1z: KindModule<"x1z"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const rom: InspectField[] = [];
		const file = info.container;
		add(container, "Container", file ? "X1Z" : "Dump folder");
		if (file) {
			add(container, "Format version", file.format_version);
			add(container, "Compressed size", formatBytes(file.compressed_size));
			add(container, "Ratio", ratio(info));
			add(container, "Content ID", file.content_id);
		}
		add(rom, "Title", info.display_name);
		add(rom, "Content type", CONTENT_NAMES[info.content]);
		add(rom, "Platform", info.platform);
		add(rom, "Version", info.version);
		add(rom, "Title ID", info.title_id);
		add(rom, "Publisher", info.publisher);
		add(rom, "Package full name", info.package_full_name);
		add(rom, "SCID", info.scid);
		add(rom, "Executable", info.executable);
		add(rom, "Files", info.file_count);
		if (info.total_file_bytes != null) add(rom, "Size", formatBytes(info.total_file_bytes));
		return { container, rom };
	},
	title: (info) => info.display_name || info.identity_name || "Xbox One / Series X|S package",
	size: (info) => info.container?.compressed_size ?? info.total_file_bytes ?? 0,
	console: () => "Xbox One / Series X|S",
	format: (info) => (info.container ? "X1Z" : "FOLDER"),
	stats(info) {
		const saved = ratio(info);
		return [
			...(info.title_id ? [{ label: "Title ID", value: info.title_id }] : []),
			...(saved ? [{ label: "Ratio", value: saved, color: "green" as const }] : []),
		];
	},
	titleId: (info) => info.title_id ?? null,
};
