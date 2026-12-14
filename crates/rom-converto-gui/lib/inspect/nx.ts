import { ageRatingDisplayName, contentTypeDisplayName, enumDisplayName, languageDisplayName } from "../display";
import { add, englishFirst, formatBytes, hex, nxControlRows } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";

export const nx: KindModule<"nx"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const rom: InspectField[] = [];
		add(container, "Container", info.container_kind.toUpperCase());
		add(container, "Compression", info.is_compressed ? "zstd" : "none");
		add(container, "Compressed size", formatBytes(info.physical_bytes));
		if (info.compression_ratio != null) add(container, "Ratio", `${info.compression_ratio.toFixed(1)}%`);
		add(container, "Distribution", enumDisplayName(info.distribution));
		add(container, "Structure", enumDisplayName(info.structure));
		add(container, "NCAs", `${info.nca_names.length} (${info.cnmt_nca_names.length} meta)`);
		add(container, "Tickets", info.tickets.length);
		if (info.xci_partitions?.length) {
			add(
				container,
				"XCI partitions",
				info.xci_partitions.map((p) => `${p.name} (${p.file_count} files, ${formatBytes(p.total_size)})`).join("; "),
			);
		}
		const card = info.xci_header;
		if (card) {
			add(container, "Card size", card.card_size);
			add(container, "Package ID", card.package_id);
			add(container, "Header version", card.header_version);
			add(container, "Card flags", card.flag_names.join(", "));
			add(container, "KEK index", card.kek_index);
			add(container, "Title key index", card.title_key_dec_index);
			add(container, "ROM area start", `0x${hex(card.rom_area_start, 0)}`);
			add(container, "Valid data end", `0x${hex(card.valid_data_end, 0)}`);
			add(container, "Limited area", `0x${hex(card.lim_area, 0)}`);
			add(container, "SelSec", card.sel_sec);
			const ci = card.card_info;
			if (ci) {
				const v = ci.cup_version;
				add(container, "Card firmware", ci.fw_version);
				add(container, "Bus speed", ci.bus_speed);
				add(container, "Firmware mode", `0x${hex(ci.fw_mode, 8)}`);
				add(container, "Bundled update", `${v >>> 26}.${(v >> 20) & 0x3f}.${(v >> 16) & 0xf}`);
				add(container, "Bundled update ID", ci.cup_id);
				add(container, "Compatibility", ci.compatibility);
			} else {
				add(container, "CardInfo", card.card_info_note);
			}
		}
		const full = info.full;
		const ctrl = full?.control;
		const title = englishFirst(ctrl?.titles, (t) => t.language);
		add(rom, "Title", title?.name || info.container_kind.toUpperCase());
		if (full) {
			add(rom, "Title ID", full.application_title_id_hex);
			add(rom, "Content type", contentTypeDisplayName(full.title_kind));
			add(
				rom,
				"Version",
				ctrl?.display_version ? `${ctrl.display_version} (v${full.title_version})` : `v${full.title_version}`,
			);
		}
		if (ctrl) add(rom, "Languages", ctrl.supported_languages.map((l) => languageDisplayName(l)).join(", "));
		add(rom, "Publisher", title?.publisher);
		if (ctrl) {
			add(rom, "Age ratings", ctrl.age_ratings.map((r) => `${ageRatingDisplayName(r.organization)} ${r.age}+`).join(", "));
		}
		add(rom, "Size", formatBytes(full?.total_content_size ?? info.physical_bytes));
		add(rom, "Base title", full?.base_application_id_hex);
		add(rom, "Contents", full?.content_count);
		// NCZ crypto sections are stored decrypted; the AES-CTR is re-applied on read.
		add(
			rom,
			"Encryption",
			info.container_kind === "nsz" || info.container_kind === "xcz"
				? "decrypted (ncz sections)"
				: info.is_decrypted
					? "decrypted (plaintext NCAs)"
					: info.tickets.length
						? "encrypted (titlekey)"
						: "encrypted (standard keys)",
		);
		if (full) {
			const req = full.required_system_version;
			if (req > 0) add(rom, "Required system", `${(req >> 26) & 0x3f}.${(req >> 20) & 0x3f}.${(req >> 16) & 0xf}`);
			add(rom, "Storage ID", full.storage_id);
		}
		if (ctrl) nxControlRows(rom, ctrl);
		if (full?.related_titles.length) {
			add(
				rom,
				"Bundled",
				full.related_titles
					.map((r) => {
						const name = englishFirst(r.control?.titles, (t) => t.language)?.name;
						return `${name ? `${name} ` : ""}${r.title_id_hex} (${contentTypeDisplayName(r.kind)} v${r.version})`;
					})
					.join(", "),
			);
		}
		if (!full) add(rom, "Keys", "Provide prod.keys to read title, icon, and content metadata");
		const ncz = new Map(info.ncz_files.map((n) => [n.name, n]));
		return {
			container,
			rom,
			innerTitle: "NCA files",
			innerFiles: info.files.map((f) => {
				const z = ncz.get(f.name);
				const mode = z && (z.block_size ? `${z.mode}, ${formatBytes(z.block_size)} blocks` : z.mode);
				return {
					name: f.name,
					detail: [formatBytes(f.size), z && `${mode}, ${formatBytes(z.original_size)} expanded`, f.partition]
						.filter(Boolean)
						.join(" · "),
				};
			}),
		};
	},
	title: (info) =>
		englishFirst(info.full?.control?.titles, (t) => t.language)?.name || info.container_kind.toUpperCase(),
	size: (info) => info.physical_bytes,
	console: () => "Switch",
	format: (info) => info.container_kind.toUpperCase(),
	meta(info) {
		const ctrl = info.full?.control;
		return [
			englishFirst(ctrl?.titles, (t) => t.language)?.publisher,
			ctrl?.display_version && `v${ctrl.display_version}`,
		];
	},
	stats: (info) => [
		...(info.full ? [{ label: "Title ID", value: info.full.application_title_id_hex }] : []),
		{ label: "NCA files", value: String(info.nca_names.length) },
		...(info.is_compressed ? [{ label: "Compressed", value: "zstd", color: "green" as const }] : []),
	],
	titleId: (info) => info.full?.application_title_id_hex ?? "",
};
