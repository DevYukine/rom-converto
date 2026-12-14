import { languageDisplayName } from "../display";
import { add, englishFirst, formatBytes, hex } from "./shared";
import type { InfoOf, InspectBuild, InspectField, KindModule } from "./types";

function wadTitle(info: InfoOf<"wad">): string | undefined {
	return englishFirst(info.imet_names?.entries, (e) => e[0])?.[1];
}

export const wad: KindModule<"wad"> = {
	build(info): InspectBuild {
		const rom: InspectField[] = [];
		add(rom, "Title", wadTitle(info) || info.title_id);
		add(rom, "Title ID", info.title_id);
		add(rom, "Version", `v${info.title_version}`);
		add(rom, "Region", info.region);
		add(rom, "Languages", info.imet_names?.entries.map((e) => languageDisplayName(e[0])).join(", "));
		add(rom, "Size", formatBytes(info.physical_bytes));
		if (info.ios_slot != null) add(rom, "IOS", `IOS${info.ios_slot}`);
		add(rom, "System version", `0x${info.system_version.toString(16).toUpperCase()}`);
		add(rom, "Common key", info.common_key_index ?? "none (derived title key)");
		add(rom, "Missing key", info.missing_key);
		return {
			rom,
			innerTitle: "Contents",
			innerFiles: info.contents.map((c) => ({
				name: c.content_id,
				detail: `index ${c.index} · type 0x${hex(c.content_type, 4)} · ${formatBytes(c.size)}`,
			})),
		};
	},
	title: (info) => wadTitle(info) || info.title_id,
	size: (info) => info.physical_bytes,
	console: () => "Wii",
	format: (info) => info.container,
	meta: (info) => [info.region],
	stats: (info) => [{ label: "Title ID", value: info.title_id }],
	titleId: (info) => info.title_id,
};
