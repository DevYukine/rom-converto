import { useOrganizeStore } from "~/stores/organize";
import { nxKeysColor, nxKeysDisplay } from "./nx-keys";
import { NX_KEYS_AUTO, NX_KEYS_TOOLTIP, runArgs, type FieldDef, type OpDef } from "./types";

const OUTPUT_TEMPLATE_DEFAULT = "{console}/{basename}.{ext}";

// Code lists are one comma-separated text input in the store; this splits
// them into the runner's `string[]`. Globs and regexes never go through
// here: they are one entry per line (splitLines), so a comma inside a
// pattern survives.
function splitList(value: string): string[] | undefined {
	const items = value.split(",").map((v) => v.trim()).filter(Boolean);
	return items.length ? items : undefined;
}

// Regex, path, and glob values may contain commas, so they are one entry per
// line.
function splitLines(value: string): string[] | undefined {
	const items = value.split(/\r?\n/).map((v) => v.trim()).filter(Boolean);
	return items.length ? items : undefined;
}

const fields: FieldDef[] = [
	{
		kind: "text",
		key: "outputTemplate",
		label: "Layout",
		placeholder: OUTPUT_TEMPLATE_DEFAULT,
		hint: "Blank uses the config file's layout.",
		tooltip: "Path layout under the output directory. Tokens: {console} {title} {titleId} {region} {serial} {version} {displayVersion} {latestVersion} {contentType} {contentCounts} {baseTitleId} {disc} {contentId} {basename} {ext} {language} {type} {dat} {game} {input_dir}, plus frontend tokens {adam} {batocera} {crossmix} {es} {funkeyos} {minui} {mister} {miyoocfw} {onion} {pocket} {retrodeck} {rocknix} {romm} {spruce} {twmenu}. Add :lower to a token to lowercase its value, such as {basename:lower}.",
	},
	{
		kind: "toggle",
		key: "dat",
		label: "Rename with DAT (online)",
		tooltip:
			"Matches each file against the online Playmatch database and renames it to the canonical name before filing. Even a dry run hashes every file and queries the API.",
	},
	{
		kind: "toggle",
		key: "moveSource",
		label: "Move files (delete sources after success)",
		tooltip: "Deletes each source file after its organized copy was written successfully. Skipped or failed files keep their sources, and so do multi-entry archives (only single-entry archives and archives holding exactly one 3DS CDN title are released), patch-only runs, and, with Verify-after on, conversions whose format has no output check. The exception: an existing archive, copy, or hardlink (never a symlink) that verifies valid under Overwrite if invalid counts as written and its source is deleted.",
	},
	{
		kind: "toggle",
		key: "playlists",
		label: "Write .m3u playlists",
		tooltip: "Writes an .m3u for every multi-disc set in the output folders. Playlists are written on real runs only, never on a dry run.",
	},
	{
		kind: "toggle",
		key: "allowEncrypted",
		label: "Compress encrypted 3DS ROMs",
		tooltip:
			"Encrypted 3DS ROMs are decrypted before compressing when 3DS keys are available. With this on, a ROM that cannot be decrypted is compressed still encrypted instead of being refused.",
	},
	{
		kind: "toggle",
		key: "bundle",
		label: "Bundle 3DS updates and DLC",
		disabled: (s) => !!s.noDecrypt || !!s.noCompress,
		note: (s) =>
			(!!s.noDecrypt && "Bundles need decrypted members. Turn off “Keep 3DS, PS3, and Wii U dumps encrypted” first.") ||
			(!!s.noCompress && "Bundles need compressed members. Turn off “Keep files in their current format” first."),
		tooltip:
			"Packs each 3DS base game with its newest update and DLC into one bundle that Azahar loads: .bcci for a cartridge base, .bcia for a CIA base, .bcxi for a CXI base. A newer update or DLC is merged into a bundle already in the output.",
	},
	{
		kind: "toggle",
		key: "noTrim",
		label: "Keep Xbox disc images untrimmed",
		tooltip: "Copies Xbox full disc images as they are instead of trimming them to XISO.",
	},
	{
		kind: "toggle",
		key: "noMigrate",
		label: "Keep old CHD, GCZ, and WIA files as they are",
		tooltip:
			"Copies CHD v1-4, GameCube GCZ, and Wii GCZ or WIA images as they are instead of migrating them to CHD v5 or RVZ.",
	},
	{
		kind: "toggle",
		key: "noDecrypt",
		label: "Keep 3DS, PS3, and Wii U dumps encrypted",
		tooltip:
			"Never decrypts: encrypted 3DS ROMs are compressed as they are, 3DS CDN titles become encrypted .cia files, encrypted PS3 ISOs are copied instead of converted to decrypted CHDs, and Wii U .wud or .wux images are copied instead of converted to WUA. Decrypted PS3 ISOs still become CHDs. Wii U CDN titles and split .wud sets are skipped. Bundling 3DS updates and DLC is off while this is on.",
	},
	{
		kind: "toggle",
		key: "noCompress",
		label: "Keep files in their current format",
		tooltip:
			"Copies files as they are instead of compressing them: NSP stays NSP, cartridge ROMs stay unzipped, Wii U .wud or .wux images are copied, and cue or gdi sets are copied with their tracks renamed to match the sheet. Files inside archives are extracted and copied uncompressed. Encrypted 3DS ROMs and PS3 ISOs are only decrypted, and 3DS CDN titles become .cia files. Wii U CDN titles and split .wud sets are skipped. Bundling 3DS updates and DLC is off while this is on.",
	},
	{
		kind: "number",
		key: "maxDepth",
		label: "Max depth",
		placeholder: "Unlimited",
		tooltip: "Folder levels to descend when scanning the dropped library. Leave empty for unlimited.",
	},
	{
		kind: "file",
		key: "keys",
		label: "prod.keys",
		tooltip: NX_KEYS_TOOLTIP,
		filters: [{ name: "Keys", extensions: ["keys", "txt", "dat"] }],
		display: nxKeysDisplay,
		placeholder: NX_KEYS_AUTO,
		color: nxKeysColor,
	},

	{
		kind: "text",
		key: "inputExclude",
		section: "Choosing what gets organized",
		label: "Exclude files",
		placeholder: "One per line, e.g. **/*.{txt,pdf}",
		multiline: true,
		tooltip:
			"Globs matched against each file's path relative to the scanned folder (absolute globs work too), one per line. Matching files are dropped before anything else happens, and an excluded file is never cleaned or moved. A cue sheet with its bins, or a split .wud set, is dropped whole when any member matches. `*` stops at `/`, so a recursive match needs `**/`.",
	},
	{
		kind: "text",
		key: "filterRegex",
		section: "Choosing what gets organized",
		label: "Name matches (regex)",
		placeholder: "One per line, e.g. (USA|Europe)",
		multiline: true,
		tooltip:
			"Keep only files whose DAT game name, or filename stem without a DAT match, matches one of these regular expressions, one per line. The /pattern/flags form is accepted.",
	},
	{
		kind: "text",
		key: "filterRegexExclude",
		section: "Choosing what gets organized",
		label: "Name excludes (regex)",
		placeholder: "One per line, e.g. \\(Demo\\)",
		multiline: true,
		tooltip:
			"Drop files whose DAT game name, or filename stem without a DAT match, matches one of these regular expressions, one per line.",
	},
	{
		kind: "text",
		key: "filterLanguage",
		section: "Choosing what gets organized",
		label: "Languages",
		placeholder: "EN, FR",
		tooltip:
			"Comma-separated two-letter language codes. Files whose DAT languages include none of these are skipped; a game with no language tag falls back to its region's primary language, and without a DAT match the tags are read from the file name.",
	},
	{
		kind: "text",
		key: "filterRegion",
		section: "Choosing what gets organized",
		label: "Regions",
		placeholder: "USA, EUR, JPN, WORLD",
		tooltip:
			"Comma-separated region codes (USA, EUR, JPN, WORLD, …). Files whose DAT regions include none of these are skipped; without a DAT match the tags are read from the file name.",
	},
	{
		kind: "text",
		key: "noType",
		section: "Choosing what gets organized",
		label: "Exclude types",
		placeholder: "bios, demo, beta",
		tooltip:
			"Skip files tagged as one of these DAT types: bios, device, unlicensed, debug, demo, beta, sample, prototype, program, aftermarket, homebrew, alpha, bootleg, cracked, fixed, hacked, overdump, pendingdump, pirated, trained, translated, bad, unverified. `unverified` matches names that lack the classic `[!]` marker, and `device` never matches anything.",
	},
	{
		kind: "text",
		key: "onlyType",
		section: "Choosing what gets organized",
		label: "Only types",
		placeholder: "program, bios",
		tooltip: "Keep only files tagged as one of these DAT types (same names and semantics as the exclude field above).",
	},
	{
		kind: "toggle",
		key: "onlyRetail",
		section: "Choosing what gets organized",
		label: "Retail only",
		tooltip:
			"Keeps only retail releases. Drops bios, device, alpha, bad, beta, bootleg, cracked, debug, demo, fixed, hacked, homebrew, overdump, pendingdump, pirated, program, prototype, sample, trained, translated, and aftermarket releases; unlicensed stays retail.",
	},

	{
		kind: "toggle",
		key: "single",
		section: "One release per game",
		label: "One game per set",
		description: "Keeps a single ROM per parent/clone group; the rest are skipped.",
		disabled: (s) => !s.dat,
		note: (s) => !s.dat && "Enable “Rename with DAT (online)” first.",
		tooltip:
			"Uses the online DAT match to group clones under their parent and keeps one ROM per group.",
	},
	{
		kind: "text",
		key: "preferRegion",
		section: "One release per game",
		label: "Region priority",
		placeholder: "USA, EUR, JPN",
		visible: (s) => !!s.single && !!s.dat,
		tooltip: "Priority order of region codes (USA, EUR, JPN, …); the first match wins its group.",
	},
	{
		kind: "text",
		key: "preferLanguage",
		section: "One release per game",
		label: "Language priority",
		placeholder: "EN, FR",
		visible: (s) => !!s.single && !!s.dat,
		tooltip: "Priority order of two-letter language codes; the first match wins its group.",
	},
	{
		kind: "segmented",
		key: "preferRevision",
		section: "One release per game",
		label: "Revision",
		options: [
			{ label: "Any", value: "" },
			{ label: "Older", value: "older" },
			{ label: "Newer", value: "newer" },
		],
		hint: "Any (default): the revision does not matter.",
		visible: (s) => !!s.single && !!s.dat,
		tooltip: "Prefer the older or newer revision within each group.",
	},
	{
		kind: "toggle",
		key: "preferRetail",
		section: "One release per game",
		label: "Prefer retail",
		visible: (s) => !!s.single && !!s.dat,
		tooltip: "Prefers retail releases over demos, betas, prototypes, hacks and other non-retail marks (unlicensed counts as retail).",
	},
	{
		kind: "toggle",
		key: "preferParent",
		section: "One release per game",
		label: "Prefer parent",
		visible: (s) => !!s.single && !!s.dat,
		tooltip: "Prefers the parent ROM of a clone group over any clone.",
	},
	{
		kind: "toggle",
		key: "preferVerified",
		section: "One release per game",
		label: "Prefer verified",
		visible: (s) => !!s.single && !!s.dat,
		tooltip:
			"Prefers dumps whose game name carries the classic `[!]` verified-dump marker; a name check, not hash verification.",
	},
	{
		kind: "toggle",
		key: "preferGood",
		section: "One release per game",
		label: "Prefer good",
		visible: (s) => !!s.single && !!s.dat,
		tooltip:
			"Prefers dumps whose game name lacks the classic `[b]` bad-dump marker when a clean copy exists.",
	},
	{
		kind: "text",
		key: "preferGameRegex",
		section: "One release per game",
		label: "Prefer DAT names matching",
		placeholder: "One per line, e.g. Rev A",
		multiline: true,
		visible: (s) => !!s.single && !!s.dat,
		tooltip:
			"Regular expressions over the DAT game name, one per line; a game matching an earlier pattern wins its group.",
	},
	{
		kind: "text",
		key: "preferFilenameRegex",
		section: "One release per game",
		label: "Prefer file names matching",
		placeholder: "One per line, e.g. \\(v1\\.1\\)",
		multiline: true,
		hint: "Breaks ties even when One game per set is off.",
		tooltip:
			"Regular expressions over the filename, one per line; a file matching an earlier pattern wins. Breaks ties between inputs for the same game or the same output path, after the already-placed and format preferences, and works without One game per set or a DAT match.",
	},

	{
		kind: "toggle",
		key: "dirLetter",
		section: "Zip, links, and output layout",
		label: "First-letter folders",
		tooltip:
			"Files land in a subfolder named after their leading characters, like the letter folders other ROM managers build.",
	},
	{
		kind: "number",
		key: "dirLetterCount",
		section: "Zip, links, and output layout",
		label: "Characters per folder",
		placeholder: "1",
		min: 1,
		max: 26,
		visible: (s) => !!s.dirLetter,
		tooltip: "How many leading characters form the folder name (1 through 26).",
	},
	{
		kind: "number",
		key: "dirLetterLimit",
		section: "Zip, links, and output layout",
		label: "Folder limit",
		placeholder: "Unlimited",
		hint: "Blank follows the config file.",
		min: 1,
		visible: (s) => !!s.dirLetter,
		tooltip:
			"Caps how many items a letter folder holds; a letter that exceeds the cap is split into numbered folders (A1, A2, …). Blank follows the config file.",
	},
	{
		kind: "toggle",
		key: "dirLetterGroup",
		section: "Zip, links, and output layout",
		label: "Range grouping",
		visible: (s) => !!s.dirLetter,
		tooltip:
			"Merges adjacent under-full letter folders into ranges sized by the folder limit, such as A-C and D-F. Requires the folder limit.",
	},
	{
		kind: "toggle",
		key: "multiDiscDirs",
		section: "Zip, links, and output layout",
		label: "Folder per multi-disc game",
		tooltip:
			"Places every multi-disc set in its own folder named after the game. With playlists on, the .m3u is written inside that folder.",
	},
	{
		kind: "segmented",
		key: "archiveFormat",
		section: "Zip, links, and output layout",
		label: "Archive format",
		options: [
			{ label: "Config default", value: "" },
			{ label: "Zip", value: "zip" },
			{ label: "7z", value: "7z" },
			{ label: "tar", value: "tar" },
			{ label: "tar.gz", value: "tar.gz" },
		],
		hint: "Config default (zip when unset) follows the config file. Sets the archive format for cartridge ROMs and Nintendo DS. Input archives in another format are repacked.",
		tooltip:
			"Archive format for the outputs organize archives: cartridge ROMs and Nintendo DS. An input archive in a different format is repacked; rar can be read but not written. 7z uses LZMA2, tar stores the ROM uncompressed, tar.gz uses gzip. Config default follows the config file (zip when unset).",
	},
	{
		kind: "segmented",
		key: "zipFormat",
		section: "Zip, links, and output layout",
		label: "Zip format",
		options: [
			{ label: "Config default", value: "" },
			{ label: "TorrentZip", value: "torrentzip" },
			{ label: "RVZSTD", value: "rvzstd" },
		],
		hint: "Applies to zip output only. Config default (TorrentZip when unset) follows the config file. TorrentZip writes deterministic zips; RVZSTD writes a zstd-compressed structured zip.",
		tooltip:
			"Applies to zip output only. TorrentZip is the torrent-standard deterministic zip. RVZSTD is a zstd-compressed structured zip: smaller, but far fewer tools read it. Not the RVZ disc format. Config default follows the config file (TorrentZip when unset).",
	},
	{
		kind: "text",
		key: "zipExclude",
		section: "Zip, links, and output layout",
		label: "Don't zip matching",
		placeholder: "NDS/**",
		tooltip:
			"Glob matched against the planned archive path, whatever its extension (for example 'NDS/Game.zip' or '**/*.7z'); matching files are placed as a plain copy (or a link when a link mode is set) instead of zipped. `*` stops at `/`, so a recursive match needs `**/`.",
	},

	{
		kind: "segmented",
		key: "linkMode",
		section: "Zip, links, and output layout",
		label: "Link mode",
		options: [
			{ label: "Config default", value: "" },
			{ label: "Hardlink", value: "hardlink" },
			{ label: "Symlink", value: "symlink" },
			{ label: "Reflink", value: "reflink" },
		],
		hint: "Config default follows the config file (plain copy when unset). Link modes replace the copy for files already in their best format.",
		tooltip:
			"Instead of copying files that need no conversion, hardlink, symlink, or reflink them. Hardlinks and reflinks need the source and the output on the same filesystem, and reflinks also need a filesystem with copy-on-write clones (for example APFS, Btrfs, XFS, ReFS); elsewhere the item fails. A symlink never replaces an existing file on another filesystem; that item fails too. Links are placed for plain, unpatched sources, and for input archives that need no repacking (already in the chosen archive format, with a single member of the planned name; a zip must be a valid TorrentZip or RVZSTD matching the zip format); other archive members, patched variants and header-stripped/padded payloads are repacked or copied instead (the row detail of a copy says so). Symlinks can't be combined with move mode.",
	},
	{
		kind: "toggle",
		key: "symlinkRelative",
		section: "Zip, links, and output layout",
		label: "Relative symlinks",
		visible: (s) => s.linkMode === "symlink",
		tooltip: "Writes symlinks with relative target paths instead of absolute ones.",
	},

	{
		kind: "text",
		key: "removeHeaders",
		section: "Headers, trimming, and patching",
		label: "Strip headers",
		placeholder: "nes, smc, or “all”",
		tooltip:
			"Comma-separated extensions whose copier headers are stripped when writing (nes, fds, a78, lnx→lyx, smc/sfc→sfc). Use “all” to strip every detected header. With a DAT match, a file that matches only once its header is removed is written headerless whatever this field says; a match in a “(Headered)” DAT keeps the header.",
	},
	{
		kind: "toggle",
		key: "trimAddPadding",
		section: "Headers, trimming, and patching",
		label: "Re-pad trimmed dumps",
		tooltip:
			"Restores trimmed GBA and DS ROMs. A ROM with a restore footer comes back exactly as it was. Without one the size is a guess: DS ROMs use the chip size in their header, GBA ROMs the next power of two. A verified DAT match corrects the guess.",
	},
	{
		kind: "text",
		key: "patch",
		section: "Headers, trimming, and patching",
		label: "Patch files",
		placeholder: "~/patches, one path per line",
		multiline: true,
		tooltip:
			"Patch files or folders, one per line (.aps, .bps, .ebp, .ips, .ips32, .ppf, .rup, .ups, or .vcdiff/.xdelta/.xdelta3/.xd3 (VCDIFF)). BPS and UPS carry the source CRC32; every other format pairs through the CRC32 in the patch file name: [XXXXXXXX], (XXXXXXXX), 0xXXXXXXXX, or a bare 8-hex run containing a letter A-F. The APS declared size and the .rup source and target MD5 are checked when the patch is applied.",
	},
	{
		kind: "toggle",
		key: "patchOnly",
		section: "Headers, trimming, and patching",
		label: "Only patched copies",
		visible: (s) => !!s.patch.trim(),
		tooltip:
			"Writes only the patched variants; ROMs without a matching patch are skipped. The unpatched original always stays, even with Move files.",
	},

	{
		kind: "toggle",
		key: "clean",
		section: "Cleaning up",
		label: "Remove stale files",
		tooltip:
			"After writing, deletes files in the written output folders that this run didn't produce. Never deletes files under INPUT, and a dry run only previews the deletions.",
	},
	{
		kind: "text",
		key: "cleanExclude",
		section: "Cleaning up",
		label: "Keep files matching",
		placeholder: "One per line, e.g. **/*.txt or **/covers/**",
		multiline: true,
		visible: (s) => !!s.clean,
		tooltip:
			"Globs, relative to the output folder, whose matches are never deleted by clean. One per line. `*` stops at `/`, so a recursive match needs `**/`. Matching ignores letter case.",
	},
	{
		kind: "file",
		key: "cleanBackup",
		section: "Cleaning up",
		label: "Clean backup folder",
		directory: true,
		display: (store) => store.cleanBackup || "",
		placeholder: "Config default",
		visible: (s) => !!s.clean,
		tooltip:
			"When set, files removed by Remove stale files are moved here (flat, “ (n)” suffix on name collisions) instead of being deleted. Blank follows the config file. Dry runs preview what would be moved.",
	},
	{
		kind: "segmented",
		key: "moveDeleteDirs",
		section: "Cleaning up",
		label: "Empty folders",
		options: [
			{ label: "Config default", value: "" },
			{ label: "Never", value: "never" },
			{ label: "Auto", value: "auto" },
			{ label: "Always", value: "always" },
		],
		hint: "Config default follows the config file (auto when unset). Always also removes empty folders that were already there.",
		visible: (s) => !!s.moveSource,
		tooltip:
			"With Move files, when emptied source folders are deleted: never, auto (only the folders this run emptied), or always (every empty folder under INPUT, including ones that were already empty). Config default follows the config file (auto when unset). Needs Move files.",
	},
];

export const organizeOps: OpDef[] = [
	{
		op: "organize",
		console: "library",
		opLabel: "organize",
		storeId: "organize",
		useStore: useOrganizeStore,
		command: "cmd_run",
		resultKind: "organize",
		progressKey: "organize",
		title: "Organize a library",
		subtitle:
			"Sort a ROM folder into per-console folders and compress every file into its best format",
		dropText: "Drop a library folder to organize",
		acceptedExts: [],
		singleInput: true,
		browseDirectory: true,
		fields,
		outputRows: [
			{
				kind: "directory",
				label: "Output directory",
				display: (store) => store.outputDir || "",
				placeholder: "Choose a folder (required)",
				required: true,
				value: (store) => store.outputDir,
				set: (store, value) => {
					store.outputDir = value;
				},
				tooltip: "Root folder that receives the per-console subfolders.",
			},
		],
		showConflict: true,
		showVerify: true,
		verifyLabel: "Verify after organize",
		verifyTooltip:
			"Re-verifies each written archive, copy, or converted output right after writing it: size and CRC32 for archives and copies plus TorrentZip or RVZSTD structure for zips, and the format's own verify for conversions. A failed check fails that item. Conversions whose format has no output check (3DS, Wii U, Xbox, Xbox 360, and PS3 ISOs that are only decrypted) fail as unverified and keep their source.",
		showDryRun: true,
		actionNote: "Runs in the global queue. Rows appear below as they stream in.",
		buildArgs: (store, item, taskId) =>
			runArgs(
				"organize",
				item.path,
				null,
				{
					output_dir: store.outputDir || null,
					output_template: store.outputTemplate || null,
					// Every shown field sends an explicit value so a config
					// file cannot quietly apply behind the form: false for
					// off toggles, [] for empty lists, "any" for no revision
					// preference. The exceptions are deliberate: the
					// "Config default" options and a blank folder limit,
					// backup folder, or layout follow the config file, and
					// the hints say so.
					dat: store.dat,
					move_source: store.moveSource,
					playlists: store.playlists,
					multi_disc_dirs: store.multiDiscDirs,
					// Bundles need decrypted, compressed members, so no_decrypt and
					// no_compress gate bundle off.
					bundle: store.bundle && !store.noDecrypt && !store.noCompress,
					no_trim: store.noTrim,
					no_migrate: store.noMigrate,
					no_decrypt: store.noDecrypt,
					no_compress: store.noCompress,
					allow_encrypted: store.allowEncrypted,
					max_depth: store.maxDepth ?? undefined,
					keys: store.keys || null,
					// Always explicit: organize ignores the global default policy.
					on_conflict: store.onConflict,
					skip_space_check: store.skipSpaceCheck,
					verify_after: store.verifyAfter,
					input_exclude: splitLines(store.inputExclude) ?? [],
					filter_regex: splitLines(store.filterRegex) ?? [],
					filter_regex_exclude: splitLines(store.filterRegexExclude) ?? [],
					filter_language: splitList(store.filterLanguage) ?? [],
					filter_region: splitList(store.filterRegion) ?? [],
					no_type: splitList(store.noType) ?? [],
					only_type: splitList(store.onlyType) ?? [],
					only_retail: store.onlyRetail,
					// The best-release fields only apply when single and dat are on;
					// gated-off values still send their explicit no-op.
					single: store.single && store.dat,
					prefer_game_regex:
						store.single && store.dat ? (splitLines(store.preferGameRegex) ?? []) : [],
					prefer_verified: store.single && store.dat && store.preferVerified,
					prefer_good: store.single && store.dat && store.preferGood,
					prefer_language:
						store.single && store.dat ? (splitList(store.preferLanguage) ?? []) : [],
					prefer_region:
						store.single && store.dat ? (splitList(store.preferRegion) ?? []) : [],
					prefer_revision:
						store.single && store.dat ? store.preferRevision || "any" : "any",
					prefer_retail: store.single && store.dat && store.preferRetail,
					prefer_parent: store.single && store.dat && store.preferParent,
					prefer_filename_regex: splitLines(store.preferFilenameRegex) ?? [],
					dir_letter: store.dirLetter,
					// Letter folders on: a blank count is the documented
					// default of 1; a blank limit follows the config file.
					dir_letter_count: store.dirLetter ? (store.dirLetterCount ?? 1) : undefined,
					dir_letter_limit: store.dirLetter ? (store.dirLetterLimit ?? undefined) : undefined,
					dir_letter_group: store.dirLetter && store.dirLetterGroup,
					archive_format: store.archiveFormat || undefined,
					zip_format: store.zipFormat || undefined,
					zip_exclude: store.zipExclude.trim(),
					link_mode: store.linkMode || undefined,
					// Only an explicitly chosen symlink mode can carry the
					// relative flag; Config default leaves both to the config.
					symlink_relative: store.linkMode === "symlink" ? store.symlinkRelative : undefined,
					// [] is the bare-flag form: strip every detected header.
					// "none" matches no header extension, so an empty field
					// strips nothing instead of taking the config value.
					remove_headers:
						store.removeHeaders.trim().toLowerCase() === "all"
							? []
							: (splitList(store.removeHeaders) ?? ["none"]),
					trim_add_padding: store.trimAddPadding,
					patch: splitLines(store.patch) ?? [],
					patch_only: store.patch.trim() !== "" && store.patchOnly,
					clean: store.clean,
					clean_exclude: splitLines(store.cleanExclude) ?? [],
					clean_backup: (store.clean && store.cleanBackup) || undefined,
					move_delete_dirs: (store.moveSource && store.moveDeleteDirs) || undefined,
				},
				false,
				taskId,
			),
		chips: () => "TorrentZip · RVZ · CHD · NSZ · CSO · Best release",
	},
];
