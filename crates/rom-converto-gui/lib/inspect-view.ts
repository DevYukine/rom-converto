import { kindModules } from "./inspect";
import { add } from "./inspect/shared";
import type { ArchiveMemberInfo, InfoResult } from "~/types";
import type { InfoKind, InspectField, InspectView, KindModule } from "./inspect/types";

export * from "./inspect/types";
export { pkgPlatformBadge } from "./inspect/pkg";
export { wupEncryption } from "./inspect/wup";
export { formatBytes } from "./inspect/shared";

/** The kind module for an InfoResult, widened so callers can pass the union. */
export function moduleFor(info: InfoResult): KindModule<InfoKind> {
	// The map is correlated with `kind`; TypeScript can't track that through the union.
	return kindModules[info.kind] as KindModule<InfoKind>;
}

export function buildInspectView(info: InfoResult & { archive_member?: ArchiveMemberInfo }): InspectView {
	const build = moduleFor(info).build(info);
	const rom = build.rom ?? [];
	const archive: InspectField[] = [];
	if (info.archive_member) {
		add(archive, "Archive member", info.archive_member.name);
		add(archive, "Matching members", info.archive_member.candidates);
	}
	return {
		container: [...archive, ...(build.container ?? [])],
		rom,
		innerTitle: build.innerTitle ?? "Inner files",
		innerFiles: build.innerFiles ?? [],
		hashes: build.hashes ?? [],
		contentType: rom.find((f) => f.label === "Content type")?.value ?? null,
	};
}
