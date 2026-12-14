import type { InfoResult } from "~/types";
import { kindModules } from "./index";
import { add } from "./shared";
import type { InfoKind, InfoOf, InspectBuild, InspectField, KindModule } from "./types";

// Each entry is shown through the module of its own kind.
function moduleOf(info: InfoResult): KindModule<InfoKind> {
	return kindModules[info.kind] as KindModule<InfoKind>;
}

function firstRead(info: InfoOf<"playlist">): InfoResult | null {
	return info.entries.find((e) => e.info)?.info ?? null;
}

function entriesLabel(info: InfoOf<"playlist">): string {
	return `${info.entries.length}${info.truncated ? "+" : ""}`;
}

function entryDetail(info: InfoResult): string {
	const mod = moduleOf(info);
	const title = mod.title(info);
	const titleId = mod.titleId?.(info);
	return [mod.console(info), title, titleId && titleId !== title ? titleId : null].filter(Boolean).join(" · ");
}

export const playlist: KindModule<"playlist"> = {
	build(info): InspectBuild {
		const container: InspectField[] = [];
		add(container, "Container", "M3U playlist");
		add(container, "Entries", entriesLabel(info));
		return {
			container,
			innerTitle: "Entries",
			innerFiles: info.entries.map((e) => ({
				name: e.path,
				detail: e.info ? entryDetail(e.info) : (e.error ?? "unreadable"),
			})),
		};
	},
	title(info) {
		const first = firstRead(info);
		return first ? moduleOf(first).title(first) : "Playlist";
	},
	size: (info) => info.entries.reduce((n, e) => n + (e.info ? moduleOf(e.info).size(e.info) : 0), 0),
	console(info) {
		const first = firstRead(info);
		return first ? moduleOf(first).console(first) : "M3U";
	},
	format: () => "M3U",
	stats: (info) => [{ label: "Entries", value: entriesLabel(info) }],
	titleId(info) {
		const first = firstRead(info);
		return first ? (moduleOf(first).titleId?.(first) ?? null) : null;
	},
};
