import type { Ps4Source } from "../../types/generated/info";
import { contentTypeDisplayName } from "../display";
import { add, contentFlagsLabel, formatBytes, hex, versionDateLabel } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";

const FORMATS: Record<Ps4Source, string> = { package: "PKG", folder: "FOLDER", zar: "ZAR" };

export const ps4Pkg: KindModule<"ps4_pkg"> = {
	build(info): InspectBuild {
		const rom: InspectField[] = [];
		add(rom, "Title", info.title);
		add(rom, "Title ID", info.title_id);
		add(
			rom,
			"Content type",
			info.content_kind
				? contentTypeDisplayName(info.content_kind)
				: (info.category_label ?? info.content_type_label ?? "Game"),
		);
		add(
			rom,
			"Category",
			info.category_label && info.category ? `${info.category_label} (${info.category})` : (info.category_label ?? info.category),
		);
		add(rom, "Content ID", info.content_id);
		add(rom, "App version", info.app_ver);
		add(rom, "Version", info.version);
		add(rom, "System version", info.system_ver);
		add(
			rom,
			"App type",
			info.app_type_label && info.app_type != null ? `${info.app_type_label} (${info.app_type})` : (info.app_type_label ?? info.app_type),
		);
		add(rom, "Parental level", info.parental_level);
		if (info.ps2_classic) add(rom, "PS2 Classic", info.emu_version != null ? `yes (EMU_VERSION ${info.emu_version})` : "yes");
		add(rom, "Size", formatBytes(info.file_size));
		// A title folder and a .zar of one have no package header.
		if (info.source === "package") {
			if (info.package_size !== info.file_size) add(rom, "Package size", formatBytes(info.package_size));
			add(rom, "Entries", info.entry_count);
			add(rom, "DRM type", info.drm_type);
			add(rom, "Content flags", contentFlagsLabel(info.content_flags, info.content_flag_labels));
			add(rom, "Finalized", info.finalized ? "yes" : "no");
			add(rom, "PFS image", `${formatBytes(info.pfs_image_size)} @ 0x${hex(info.pfs_image_offset, 8)}`);
			add(rom, "Version date", versionDateLabel(info.version_date));
		}
		return {
			rom,
			innerTitle: "Package entries",
			innerFiles: info.entries.map((e) => ({
				name: e.name ?? `0x${hex(e.id, 4)}`,
				detail: formatBytes(e.size) + (e.encrypted ? ", encrypted" : ""),
			})),
		};
	},
	title: (info) => info.title || info.title_id || "PS4 title",
	size: (info) => info.file_size,
	console: () => "PS4",
	format: (info) => FORMATS[info.source],
	meta: (info) => [
		info.content_kind ? contentTypeDisplayName(info.content_kind) : (info.category_label ?? info.content_type_label),
	],
	stats: (info) => [
		...(info.title_id ? [{ label: "Title ID", value: info.title_id }] : []),
		...(info.source === "package" ? [{ label: "Entries", value: String(info.entry_count) }] : []),
	],
	titleId: (info) => info.title_id ?? "",
};
