import { add, formatBytes, nupPackageName, nxArchiveControlRows, nxOtherControlRows, versionLabel } from "./shared";
import type { InspectBuild, InspectField, KindModule } from "./types";

export const nup: KindModule<"nup"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const rom: InspectField[] = [];
		const main = info.packages.find((p) => p.kind === "base") ?? info.packages[0];
		add(container, "Container", "NUP");
		add(container, "Compression", "zstd");
		add(container, "Archive size", formatBytes(info.file_size));
		add(container, "Packages", info.packages.length);
		add(rom, "Title", main?.name);
		add(rom, "Platform", info.platform);
		add(rom, "Title ID", main?.program_id);
		if (main) add(rom, "Version", versionLabel(main.version, main.display_version));
		add(rom, "Publisher", main?.publisher);
		add(rom, "Size", formatBytes(info.packages.reduce((n, p) => n + p.logical_size, 0)));
		if (main?.control) nxArchiveControlRows(rom, main.control);
		for (const p of info.packages) {
			if (p !== main && p.control) nxOtherControlRows(rom, `${nupPackageName(p)} v${p.version}`, p.control);
		}
		return {
			container,
			rom,
			innerTitle: "Packages",
			innerFiles: info.packages.map((p) => ({
				name: nupPackageName(p),
				detail: [
					versionLabel(p.version, p.display_version),
					`${p.file_count} files`,
					formatBytes(p.logical_size),
					`${p.raw_files} raw, ${p.zstd_files} zstd`,
				].join(" · "),
			})),
		};
	},
	title: (info) => (info.packages.find((p) => p.kind === "base") ?? info.packages[0])?.name || "NUP",
	size: (info) => info.file_size,
	console: (info) => (info.platform === "Unknown" ? "Switch" : info.platform),
	format: () => "NUP",
	meta(info) {
		const main = info.packages.find((p) => p.kind === "base") ?? info.packages[0];
		return [main?.publisher, main?.display_version && `v${main.display_version}`];
	},
	stats: (info) => [
		{ label: "Packages", value: String(info.packages.length) },
		{ label: "Files", value: String(info.packages.reduce((n, p) => n + p.file_count, 0)) },
	],
	titleId: (info) => (info.packages.find((p) => p.kind === "base") ?? info.packages[0])?.program_id ?? "",
};
