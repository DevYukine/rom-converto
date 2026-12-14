import { ageRatingDisplayName, contentTypeDisplayName, languageDisplayName } from "../display";
import { add, crcField, englishFirst, formatBytes, formatMaker, hex } from "./shared";
import type { InfoOf, InspectBuild, InnerFile, InspectField, KindModule } from "./types";

// One label for the container row and the stats row: a listing capped at
// the member limit shows a trailing "+".
function membersLabel(info: { bundled_titles: unknown[]; bundled_titles_truncated: boolean }): string {
	return `${info.bundled_titles.length}${info.bundled_titles_truncated ? "+" : ""}`;
}

// A DSiWare CIA has no SMDH, so its SRL banner names it: the name on the
// first lines of the banner title and, with two or more lines, the
// publisher on the last one.
function srlBanner(info: InfoOf<"ctr">): { title?: string; name?: string; publisher?: string } {
	const title = englishFirst(info.srl_banner?.titles.entries, (e) => e[0])?.[1];
	const lines = (title ?? "")
		.split("\n")
		.map((line) => line.trim())
		.filter(Boolean);
	const publisher = lines.length > 1 ? lines.pop() : undefined;
	return { title, name: lines.join(" ") || undefined, publisher };
}

function ctrTitle(info: InfoOf<"ctr">): string {
	return (
		englishFirst(info.smdh?.titles, (t) => t.language)?.long_description ||
		srlBanner(info).name ||
		info.product_code ||
		info.title_id
	);
}

export const ctr: KindModule<"ctr"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const rom: InspectField[] = [];
		let innerTitle: string | undefined;
		let innerFiles: InnerFile[] | undefined;
		if (info.bundle_kind) {
			add(container, "Container", `Bundle (B${info.bundle_kind.toUpperCase()})`);
			add(container, "Members", membersLabel(info));
		} else if (info.compressed) {
			add(container, "Container", "Z3DS");
			add(container, "Compression", "zstd");
			add(container, "Compressed size", formatBytes(info.physical_bytes));
			if (info.z3ds) {
				add(container, "Original size", formatBytes(info.z3ds.uncompressed_size));
				add(container, "Underlying format", info.z3ds.underlying_magic);
				add(container, "Z3DS version", info.z3ds.version);
				for (const item of info.z3ds.metadata) add(container, item.name, item.value);
			}
		}
		const smdh = info.smdh;
		const title = englishFirst(smdh?.titles, (t) => t.language);
		add(rom, "Title", ctrTitle(info));
		add(rom, "Title ID", info.title_id);
		add(rom, "Content type", info.content_kind ? contentTypeDisplayName(info.content_kind) : info.format.toUpperCase());
		if (info.title_version != null) add(rom, "Version", `v${info.title_version}`);
		if (smdh) {
			add(rom, "Region", smdh.region_names.join(", "));
			add(rom, "Languages", smdh.titles.map((t) => languageDisplayName(t.language)).join(", "));
		}
		add(rom, "Publisher", title?.publisher || srlBanner(info).publisher || formatMaker(info.maker_code, info.maker_name));
		if (smdh) {
			add(
				rom,
				"Age ratings",
				smdh.age_ratings
					.map(
						(r) =>
							`${ageRatingDisplayName(r.region)} ${r.age}+${r.pending ? " (pending)" : ""}${r.banned ? " (banned)" : ""}`,
					)
					.join(", "),
			);
		}
		add(rom, "Size", formatBytes(info.physical_bytes));
		add(rom, "Program ID", info.program_id);
		add(rom, "Product code", info.product_code);
		add(rom, "Maker", formatMaker(info.maker_code, info.maker_name));
		if (info.cartridge_size) add(rom, "Cartridge", formatBytes(info.cartridge_size));
		add(rom, "Encryption", info.ncch_encrypted ? "encrypted" : info.content_unread ? "unknown" : "decrypted");
		add(rom, "Missing key", info.missing_key);
		if (smdh) {
			add(rom, "EULA", `v${smdh.eula_version_major}.${smdh.eula_version_minor}`);
			add(rom, "Flags", `0x${hex(smdh.flags, 8)}`);
		}
		if (info.srl_banner) {
			add(rom, "Banner title", srlBanner(info).title);
			add(rom, "Banner languages", info.srl_banner.titles.entries.map((e) => languageDisplayName(e[0])).join(", "));
			crcField(
				rom,
				"Banner CRC16",
				info.srl_banner.banner_crc16,
				info.srl_banner.banner_crc16_computed,
				info.srl_banner.banner_crc16_valid,
				4,
			);
		}
		if (info.bundled_titles.length) {
			innerTitle = "Bundled Titles";
			innerFiles = info.bundled_titles.map((t) => ({
				name: t.name,
				detail: [
					t.format.toUpperCase(),
					formatBytes(t.size),
					t.main && "main",
					t.z3ds ? `zstd of ${formatBytes(t.z3ds.uncompressed_size)}` : t.compressed && "zstd",
					t.encrypted && "encrypted",
					t.title_id,
					t.content_kind && contentTypeDisplayName(t.content_kind),
					t.title,
					t.title_version != null && `v${t.title_version}`,
					t.product_code,
					t.region_names.join(", "),
					t.cia_contents.length > 0 && `${t.cia_contents.length} content${t.cia_contents.length === 1 ? "" : "s"}`,
				]
					.filter(Boolean)
					.join(" · "),
			}));
		} else if (info.ncsd_partitions.length) {
			innerTitle = "Partitions";
			innerFiles = info.ncsd_partitions.map((p) => ({
				name: p.name,
				detail: `${formatBytes(p.size)} · 0x${p.offset.toString(16).toUpperCase()}`,
			}));
		} else if (info.cia_contents.length) {
			innerTitle = "Contents";
			innerFiles = info.cia_contents.map((c) => ({
				name: `Content ${c.index}`,
				detail: `${c.content_id} · ${formatBytes(c.size)}${c.encrypted ? " · encrypted" : ""}`,
			}));
		}
		return { container, rom, innerTitle, innerFiles };
	},
	title: ctrTitle,
	size: (info) => info.physical_bytes,
	console: () => "3DS",
	format: (info) => (info.bundle_kind ? `B${info.bundle_kind.toUpperCase()}` : info.format.toUpperCase()),
	meta: (info) => [formatMaker(info.maker_code, info.maker_name), info.smdh?.region_names.join(", ")],
	stats: (info) => [
		{ label: "Title ID", value: info.title_id },
		{
			label: "Encryption",
			value: info.ncch_encrypted ? "encrypted" : info.content_unread ? "unknown" : "decrypted ✓",
		},
		...(info.compressed ? [{ label: "Compressed", value: "zstd" }] : []),
		...(info.bundle_kind ? [{ label: "Members", value: membersLabel(info) }] : []),
	],
	titleId: (info) => info.title_id,
};
