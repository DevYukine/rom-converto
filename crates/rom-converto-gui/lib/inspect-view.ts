import { kindModules } from "./inspect";
import { add } from "./inspect/shared";
import { acceptsInput } from "./staging";
import { opDef, type OpDef } from "~/lib/opdefs";
import type { ArchiveMemberInfo, InfoOutput, InfoResult } from "~/types";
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

/**
 * The compress or verify op the inspect page offers for the input at `path`,
 * or undefined when that op would not take it. `dir` is true for a folder.
 */
export function quickActionDef(op: "compress" | "verify", info: InfoOutput, path: string, dir: boolean): OpDef | undefined {
	// A bundle is not an input for the 3DS compress/verify ops, only for unbundle.
	if (info.kind === "ctr" && info.bundle_kind) return undefined;
	// Verify refuses an x1z update or bundle.
	if (info.kind === "x1z" && (info.content === "update" || info.content === "bundle")) return undefined;
	let family: string = info.kind === "ps4_pkg" ? "ps4" : info.kind === "ps5_pkg" ? "ps5" : info.kind;
	// NUP and NX archives verify under the family of the platform they hold.
	if (op === "verify" && (info.kind === "nup" || info.kind === "nxar")) family = info.platform === "Switch 2" ? "nx2" : "nx";
	const def = opDef(op, family);
	return def && acceptsInput(def, path, dir, info.archive_member?.name) ? def : undefined;
}
