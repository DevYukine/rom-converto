import { languageDisplayName } from "../display";
import { add, crcField, englishFirst, formatBytes, hex } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";

export const ntr: KindModule<"ntr"> = {
	build(info): InspectBuild {
		const rom: InspectField[] = [];
		add(rom, "Title", info.game_title);
		add(rom, "Title ID", info.game_code);
		add(rom, "Content type", "Game");
		add(rom, "Version", `v${info.rom_version}`);
		add(rom, "Publisher", info.maker_code);
		add(rom, "Unit code", info.unit_code_name);
		add(rom, "Size", formatBytes(info.physical_bytes));
		add(rom, "Capacity", formatBytes(info.capacity_bytes));
		add(rom, "Encryption", info.secure_area === "not_present" ? "not present" : info.secure_area);
		crcField(rom, "Header CRC16", info.header_crc16, info.header_crc16_computed, info.header_crc16_valid, 4);
		if (info.dsi) {
			add(rom, "DSi title ID", info.dsi.title_id);
			add(rom, "Region flags", `0x${hex(info.dsi.region_flags, 8)}`);
			add(rom, "TWL ROM size", formatBytes(info.dsi.twl_rom_size));
			add(rom, "Public save", formatBytes(info.dsi.public_save_size));
			add(rom, "Private save", formatBytes(info.dsi.private_save_size));
		}
		if (info.banner) {
			const bannerTitle = englishFirst(info.banner.titles.entries, (e) => e[0]);
			add(rom, "Banner title", bannerTitle?.[1]);
			add(rom, "Banner languages", info.banner.titles.entries.map((e) => languageDisplayName(e[0])).join(", "));
			crcField(
				rom,
				"Banner CRC16",
				info.banner.banner_crc16,
				info.banner.banner_crc16_computed,
				info.banner.banner_crc16_valid,
				4,
			);
		}
		return {
			rom,
			innerTitle: "ARM binaries",
			innerFiles: [
				{ name: "ARM9", detail: `${formatBytes(info.arm9.size)} · entry 0x${hex(info.arm9.entry_address, 8)}` },
				{ name: "ARM7", detail: `${formatBytes(info.arm7.size)} · entry 0x${hex(info.arm7.entry_address, 8)}` },
				...(info.dsi
					? [
							{ name: "ARM9i", detail: `${formatBytes(info.dsi.arm9i.size)} · load 0x${hex(info.dsi.arm9i.load_address, 8)}` },
							{ name: "ARM7i", detail: `${formatBytes(info.dsi.arm7i.size)} · load 0x${hex(info.dsi.arm7i.load_address, 8)}` },
						]
					: []),
			],
		};
	},
	title: (info) => englishFirst(info.banner?.titles.entries, (e) => e[0])?.[1] || info.game_title,
	size: (info) => info.physical_bytes,
	console: () => "DS",
	format: () => "NDS",
	meta: (info) => [info.maker_code, info.unit_code_name],
	stats: (info) => [
		{ label: "Game code", value: info.game_code },
		{
			label: "Encryption",
			value:
				info.secure_area === "not_present" ? "not present" : info.secure_area === "decrypted" ? "decrypted ✓" : "encrypted",
		},
	],
	titleId: (info) => info.game_code,
};
