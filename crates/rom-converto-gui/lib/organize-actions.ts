// Human labels for `OrganizeRow.action`: plain actions by name, converter
// actions (`dol.compress`, `chd.migrate`, ...) by their suffix. Failed units
// carry the bare `organize` action.
const ACTION_LABELS: Record<string, string> = {
	zip: "Zip", copy: "Copy", move: "Move",
	link: "Link", clean: "Clean", playlist: "Playlist", skip: "", organize: "",
};
const SUFFIX_LABELS: Record<string, string> = {
	migrate: "Migrate", convert: "Convert", decrypt: "Decrypt", compress: "Compress",
};

export function actionLabel(action: string): string {
	return ACTION_LABELS[action] ?? SUFFIX_LABELS[action.slice(action.lastIndexOf(".") + 1)] ?? action;
}
