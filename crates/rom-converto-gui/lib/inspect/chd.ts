import type { ChdLdInfo, ChdMedia } from "~/types";
import { retroTitle, systemDef } from "./retro";
import { add, discContentId, discContentMeta, discContentRom, formatBytes, ldClvTime, ldDiscTypeLabel, ps3RootFiles } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";

const MEDIA_LABELS: Record<ChdMedia, string> = {
	cd: "CD",
	gd_rom: "GD-ROM",
	dvd: "DVD",
	laser_disc: "LaserDisc",
	hard_disk: "Hard disk",
};

function ldVbiSummary(vbi: NonNullable<ChdLdInfo["vbi"]>): string {
	const parts = [ldDiscTypeLabel(vbi.disc_type)];
	if (vbi.cav_picture_min != null && vbi.cav_picture_max != null) {
		parts.push(`pic ${vbi.cav_picture_min}-${vbi.cav_picture_max}`);
	}
	if (vbi.clv_start_time && vbi.clv_end_time) {
		parts.push(`${ldClvTime(vbi.clv_start_time)}-${ldClvTime(vbi.clv_end_time)}`);
	}
	if (vbi.chapter_min != null && vbi.chapter_max != null) {
		parts.push(`ch ${vbi.chapter_min}-${vbi.chapter_max}`);
	}
	parts.push(`${vbi.white_flag_count} white flags`);
	return parts.join(" · ");
}

export const chd: KindModule<"chd"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const hashes: InspectField[] = [];
		add(container, "Container", `CHD v${info.version}`);
		add(container, "Compression", info.compressors.join(", ") || "none");
		add(container, "Compressed size", formatBytes(info.physical_bytes));
		add(container, "Logical size", formatBytes(info.logical_bytes));
		add(container, "Ratio", `${info.compression_ratio.toFixed(1)}%`);
		add(container, "Hunk", `${formatBytes(info.hunk_bytes)} × ${info.hunk_count}`);
		add(container, "Unit", formatBytes(info.unit_bytes));
		if (info.dvd) add(container, "DVD", `${info.dvd.total_sectors} sectors · ${info.dvd.layer_class}`);
		if (info.hard_disk) {
			const hd = info.hard_disk;
			add(container, "Hard disk", `${hd.cylinders}/${hd.heads}/${hd.sectors} · ${hd.sector_bytes} B/sector`);
		}
		if (info.ld) {
			add(container, "LD FPS", info.ld.frame_rate.toFixed(3));
			add(container, "LD duration", `${info.ld.duration_seconds.toFixed(1)}s`);
			add(container, "LD field size", `${info.ld.width}x${info.ld.height}`);
			add(container, "LD interlaced", info.ld.interlaced ? "yes" : "no");
			add(container, "LD audio", `${info.ld.channels} ch · ${info.ld.sample_rate} Hz`);
			add(container, "LD fields", info.ld.frame_count);
			if (info.ld.vbi) add(container, "LD VBI", ldVbiSummary(info.ld.vbi));
		}
		add(container, "Metadata", info.metadata_tags.map((t) => t.tag).join(", "));
		add(hashes, "Raw SHA-1", info.raw_sha1);
		add(hashes, "SHA-1", info.sha1);
		add(hashes, "MD5", info.md5);
		add(hashes, "Parent SHA-1", info.parent_sha1);
		add(hashes, "Parent MD5", info.parent_md5);
		// A PS3 CHD is a DVD, so it has no tracks to list in place of its files.
		if (info.content?.kind === "ps3") {
			return { container, rom: discContentRom(info.content), hashes, innerTitle: "Disc files", innerFiles: ps3RootFiles(info.content) };
		}
		return {
			container,
			rom: info.content ? discContentRom(info.content) : [],
			hashes,
			innerTitle: "Tracks",
			innerFiles: info.tracks.map((t) => {
				let detail = `${t.track_type} · ${t.frames} frames`;
				if (t.lba != null) detail += ` · LBA ${t.lba}`;
				if (t.pregap > 0) {
					detail += ` · pregap ${t.pregap}`;
					if (t.pgtype) detail += ` (${t.pgtype}${t.pgsub ? `/${t.pgsub}` : ""})`;
				}
				if (t.pad_frames > 0) detail += ` · pad ${t.pad_frames}`;
				if (t.postgap) detail += ` · postgap ${t.postgap}`;
				if (t.subtype) detail += ` · sub ${t.subtype}`;
				return { name: `Track ${t.number}`, detail };
			}),
		};
	},
	title(info) {
		const fallback = info.version_string || `CHD v${info.version}`;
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
		return "CHD";
	},
	format: () => "CHD",
	media(info) {
		if (info.content?.kind === "psx") return info.content.media;
		if (info.content?.kind === "psp") return "UMD";
		if (info.content?.kind === "ps3") return "BD";
		return info.media ? MEDIA_LABELS[info.media] : null;
	},
	meta: (info) => (info.content ? discContentMeta(info.content) : [info.compressors.join(", ")]),
	stats(info) {
		const id = info.content && discContentId(info.content);
		return [
			...(id ? [{ label: "Title ID", value: id }] : []),
			{ label: "Ratio", value: `${info.compression_ratio.toFixed(1)}%`, color: "green" as const },
			{ label: "Hunks", value: String(info.hunk_count) },
		];
	},
};
