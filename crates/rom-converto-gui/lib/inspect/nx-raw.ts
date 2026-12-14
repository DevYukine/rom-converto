import { add, formatBytes, nupPackageName, nxArchiveControlRows, nxOtherControlRows, versionLabel } from "./shared";
import type { InfoOf, InspectBuild, InspectField, KindModule } from "./types";

const main = (info: InfoOf<"nx_raw">) => info.packages.find((p) => p.kind === "base") ?? info.packages[0];

export const nxRaw: KindModule<"nx_raw"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		const rom: InspectField[] = [];
		const base = main(info);
		add(container, "Container", "RAW dump folder");
		add(container, "Packages", info.packages.length);
		add(rom, "Title", base?.name);
		add(rom, "Platform", info.platform);
		add(rom, "Title ID", base?.program_id);
		if (base) add(rom, "Version", versionLabel(base.version, base.display_version));
		add(rom, "Publisher", base?.publisher);
		add(rom, "Size", formatBytes(info.physical_bytes));
		if (base?.control) nxArchiveControlRows(rom, base.control);
		for (const p of info.packages) {
			if (p !== base && p.control) nxOtherControlRows(rom, `${nupPackageName(p)} v${p.version}`, p.control);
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
				].join(" · "),
			})),
		};
	},
	title: (info) => main(info)?.name || "RAW dump",
	size: (info) => info.physical_bytes,
	console: (info) => (info.platform === "Unknown" ? "Switch" : info.platform),
	format: () => "RAW",
	meta(info) {
		const base = main(info);
		return [base?.publisher, base?.display_version && `v${base.display_version}`];
	},
	stats: (info) => [
		{ label: "Packages", value: String(info.packages.length) },
		{ label: "Files", value: String(info.packages.reduce((n, p) => n + p.file_count, 0)) },
	],
	titleId: (info) => main(info)?.program_id ?? "",
};
