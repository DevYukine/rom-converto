import { add, formatBytes } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";
import { xboxTitleRows } from "./xbox";

export const xboxFolder: KindModule<"xbox_folder"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const rom: InspectField[] = [];
		add(container, "Container", "Game folder");
		add(container, "File data", formatBytes(info.total_file_bytes));
		xboxTitleRows(rom, info.xbe, info.xex, info.total_file_bytes);
		return { container, rom };
	},
	title: (info) => info.xbe?.title_name || info.xex?.title_name || `${info.platform} game folder`,
	size: (info) => info.total_file_bytes,
	console: (info) => info.platform,
	format: () => "FOLDER",
	stats(info) {
		const titleIdHex = (info.xbe ?? info.xex)?.title_id_hex;
		return titleIdHex ? [{ label: "Title ID", value: titleIdHex }] : [];
	},
	titleId: (info) => (info.xbe ?? info.xex)?.title_id_hex ?? null,
};
