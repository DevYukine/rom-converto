import { enumDisplayName } from "../display";
import { add, formatBytes, nxArchiveControlRows, nxOtherControlRows, versionLabel } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";

export const nxar: KindModule<"nxar"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const rom: InspectField[] = [];
		const app = info.apps[0];
		add(container, "Container", "NX");
		add(container, "Compression", "zstd");
		add(container, "Archive size", formatBytes(info.file_size));
		add(container, "Applications", info.apps.length);
		add(container, "Snapshots", info.snapshots.length);
		add(rom, "Title", app?.title);
		add(rom, "Platform", info.platform);
		add(rom, "Title ID", app?.id);
		add(rom, "Publisher", app?.publisher);
		add(rom, "Size", formatBytes(info.snapshots.reduce((n, s) => n + s.logical_size, 0)));
		if (app?.control) nxArchiveControlRows(rom, app.control);
		for (const a of info.apps.slice(1)) {
			if (a.control) nxOtherControlRows(rom, `Application ${a.id}`, a.control);
		}
		return {
			container,
			rom,
			innerTitle: "Snapshots",
			innerFiles: info.snapshots.map((s) => ({
				name: `${enumDisplayName(s.kind)} ${s.program_id ?? s.addon_id ?? s.app_id}`,
				detail: [
					versionLabel(s.version, s.display_version),
					`${s.file_count} files`,
					formatBytes(s.logical_size),
					s.storage,
				].join(" · "),
			})),
		};
	},
	title: (info) => info.apps[0]?.title || "NX",
	size: (info) => info.file_size,
	console: (info) => (info.platform === "Unknown" ? "Switch" : info.platform),
	format: () => "NX",
	meta: (info) => [info.apps[0]?.publisher],
	stats: (info) => [
		{ label: "Applications", value: String(info.apps.length) },
		{ label: "Snapshots", value: String(info.snapshots.length) },
	],
	titleId: (info) => info.apps[0]?.id ?? "",
};
