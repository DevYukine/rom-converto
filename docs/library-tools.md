# Patch, hash, verify and rename ROMs

These `rom-converto` commands work on ROM files without converting them: `patch` applies a patch file to a ROM, `hash` prints checksums, `dat` identifies, verifies and renames ROMs against the Playmatch database, `playlist` writes `.m3u` playlists, and `info` shows what a ROM file contains. To sort and convert a whole library in one run, see [Organize a ROM library](organize.md).

| Task | CLI command | In the app |
|---|---|---|
| Apply a patch | [`patch`](#patch-command) | Tools > Apply patch |
| Hash files | [`hash`](#hash-command) | Tools > Hash files |
| Identify, verify, or rename against a DAT | [`dat`](#dat-command) | DAT > Scan library, Verify library, Rename to canonical (no `identify` or `fixdat`) |
| Write `.m3u` playlists | [`playlist`](#playlist-command) | Tools > Generate playlists (.m3u) |
| Inspect a ROM | [`info`](#info-command) | Inspect (no JSON output) |

## Common tasks

### Apply an IPS, BPS, UPS, or xdelta patch

`rom-converto patch apply` applies one patch file to one ROM and writes the patched copy. It reads `.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, and `.vcdiff`, `.xdelta`, `.xdelta3`, or `.xd3` files. The ROM and the patch are never overwritten.

```sh
# Patch a ROM, writing hack.sfc beside it
rom-converto patch apply game.sfc hack.ips

# Patch a ROM and choose the output name
rom-converto patch apply game.sfc hack.bps patched.sfc

# Check the patch and print the planned output without writing it
rom-converto patch apply game.sfc hack.bps --dry-run
```

See [`patch` command](#patch-command) for the default output name and the checks each format runs.

### Hash files

`rom-converto hash` prints plain checksums (CRC32 and SHA-1 by default) for a file, or for every file in a folder with `-R`. It reads bytes only and looks nothing up.

```sh
# Hash one file
rom-converto hash game.iso

# Choose the digests
rom-converto hash game.iso --algo sha1,sha256

# Hash a whole folder and write a CSV report
rom-converto hash -R ./roms --report hashes.csv
```

### Identify and verify ROMs against a DAT

`rom-converto dat` compares ROMs with the online Playmatch database of known dumps. The comparison uses the hash of the decoded content, so a `.chd` or `.rvz` verifies the same as the raw disc image it holds.

```sh
# Verify one ROM against the database
rom-converto dat verify game.sfc

# Verify a whole folder
rom-converto dat verify ./roms -R

# Summarize a library: matched, misnamed, and unknown files
rom-converto dat scan ./roms

# Look up one file and print everything the database knows about it
rom-converto dat identify game.sfc

# Build a fixdat of the entries your library is missing
rom-converto dat fixdat ./roms -o missing.dat --platform "<platform name>"
```

`verify` reports a file as verified only on a hash match. A filename-and-size match is a hint and counts as not verified. See [`dat` command](#dat-command) for hash settings and limits.

### Rename ROMs against a DAT

`rom-converto dat rename` renames ROMs to their canonical database names. It renames only on a hash-verified match, so a hint never renames a file.

```sh
# Preview the renames
rom-converto dat rename ./roms -R --dry-run

# Rename every ROM under the folder
rom-converto dat rename ./roms -R
```

To rename while sorting a library, use [`organize --dat`](organize.md#rename-against-a-dat).

### Write `.m3u` playlists

`rom-converto playlist` scans a folder for disc images and writes one `.m3u` per multi-disc game, so emulators can swap discs. Grouping uses file names only.

```sh
# Write a playlist for every multi-disc game under ./roms
rom-converto playlist ./roms

# Also write a playlist for single-disc games
rom-converto playlist ./roms --playlist-mode always

# Only scan cue and chd files
rom-converto playlist ./roms --ext cue,chd
```

### Inspect any ROM with info

`rom-converto info` detects the console of a ROM or disc image from its extension, and from header data for shared disc extensions, then prints its metadata. Console commands such as `rom-converto ctr info` read the same data.

```sh
# Print the metadata of one file
rom-converto info game.cia

# Save the embedded icon
rom-converto info game.cia --save-icon ./icons

# Get the same data as JSON
rom-converto info game.cia --json

# Inspect every supported file under a folder
rom-converto info --batch ./roms --json

# Inspect the paths listed in a text file
rom-converto info --paths-file games.txt --json
```

See [Inspection support](formats.md#inspection-support) for the formats `info` reads.

## Desktop app

### Apply patch

Under Tools, **Apply patch** takes one ROM. Drop the ROM and use the Patch file picker to choose one patch: `.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, `.vcdiff`, `.xd3`, `.xdelta`, or `.xdelta3` (VCDIFF). Archives are not accepted; extract the ROM first. xdelta3 patches with LZMA or DJW secondary compression apply; FGK is not supported. BLAKE3 digests in an xdelta3 patch are checked as in the CLI: a wrong source or output fails and writes nothing.

The Directory and Template rows choose the output location and name. Template tokens describe the ROM, not the patch, so pair a template with a different Directory. The default output is `<patch stem>.<ROM extension>` beside the ROM. Dots in the patch stem stay unchanged. If that name equals the ROM's file name (ignoring case), it becomes `<patch stem> (patched).<ROM extension>`. A ROM with no extension uses the bare patch stem.

The page supports On conflict and Dry run. It never writes over the ROM or the patch. The CLI equivalent is `rom-converto patch apply`.

### Hash, playlists, DAT and Inspect

The app has pages for the other tools too:

- **Tools > Hash files** is [`hash`](#hash-command). It hashes the file inside an archive that holds a known image, and the archive's own bytes otherwise. With Recursive on, dropping a folder hashes every file in it.
- **Tools > Generate playlists (.m3u)** is [`playlist`](#playlist-command).
- **DAT > Scan library**, **Verify library** and **Rename to canonical** are `dat scan`, `dat verify` and `dat rename`.
- **Inspect** reads supported files through the same path as `rom-converto info`. It has no JSON output.

`dat identify` and `dat fixdat` are CLI only.

## Command reference

### `dat` command

```sh
rom-converto dat <SUBCOMMAND> ...
```

| Subcommand | Description |
|---|---|
| `verify <INPUT>` | Verify a ROM's decoded content hashes against the Playmatch database |
| `scan <DIR>` | Batch-identify a library and summarize matched, misnamed, and unknown files |
| `rename <INPUT>` | Rename ROMs to their canonical database names |
| `identify <INPUT>` | Look up one file and print everything the database knows about it |
| `fixdat <DIR> -o <FILE>` | Build a Logiqx fixdat of the database entries missing from a local library |

A **hash tier** is one checksum type: `crc32`, `md5`, `sha1`, or `sha256`. The **floor** is the tier `verify` and `identify` always compute first (`--input-checksum-min`). The **ceiling** is the strongest tier they may use when the floor alone does not resolve a match (`--input-checksum-max`).

| Flag | Applies to | Description |
|---|---|---|
| `--algo <ALGOS>` | `verify`, `identify` | Comma-separated digests: `crc32`, `sha1`, `md5`, `sha256`. Default `crc32,sha1` |
| `--algo <ALGOS>` | `scan` | Same values. Default `crc32`. See the notes below |
| `--input-checksum-min <ALGO>` | `verify`, `identify` | The floor: the tier always computed first, before Playmatch is consulted. `crc32`, `md5`, `sha1`, or `sha256`. Default `crc32` |
| `--input-checksum-max <ALGO>` | `verify`, `identify` | The ceiling: how far escalation may go past the floor. Default `sha256` |
| `-R`, `--recursive` | `verify`, `rename` | Process every file under INPUT, descending into subdirectories |
| `--max-depth <N>` | `verify`, `scan`, `rename`, `fixdat` | Limit recursion depth. `1` = top level only. See the notes below |
| `--report <FILE>` | `verify`, `scan`, `rename` | Write a run report. See [Run reports](cli.md#run-reports) |
| `--on-conflict <POLICY>`, `-f` | `rename`, `fixdat` | What to do when an output already exists. See [Conflict policy](cli.md#conflict-policy) |
| `--quick` | `verify`, `scan` | Trust a zip's own CRC32 for an eligible cartridge image instead of extracting and hashing it. See the notes below |
| `--api-base <URL>` | all | Playmatch API base URL for this run. Defaults to the public instance |
| `--keys <FILE>` | `verify`, `scan`, `rename`, `identify`, `fixdat` | Console key file for images that need one, such as NKit Wii images. See [Key files](keys.md) |
| `-o, --output <FILE>` | `fixdat` | Path for the generated Logiqx fixdat. Required |
| `--platform <NAME>` | `fixdat` | Select the source DAT by platform name. Required unless `--dat-id` is given |
| `--dat-id <UUID>` | `fixdat` | Select the source DAT by exact id, skipping the platform lookup |
| `--dat-name <NAME>` | `fixdat` | Narrow the candidate DATs by name substring. Requires `--platform` |
| `--subset <SUBSET>` | `fixdat` | Narrow the candidate DATs by subset. Requires `--platform` |

**Notes**

- `--algo` on `scan` defaults to `crc32` because size plus CRC32 identifies almost everything, so scans stay fast. Raise it when a match needs a stronger digest.
- `--algo` widens the digest set on `verify` and `identify` only. `scan` and `rename` hash with `crc32` and `sha1`, while `fixdat` indexes the local library with all four digests.
- `--max-depth` on `verify` and `rename` requires `-R`. `scan` and `fixdat` always walk the whole directory.
- `--quick` falls back automatically when the archive checksum alone does not verify.
- `fixdat` needs either `--platform` or `--dat-id` to pick a source DAT. `--dat-name` and `--subset` narrow an ambiguous platform match, and more than one remaining candidate stops the run with each candidate listed.
- `--api-base` points every subcommand at a different Playmatch instance and defaults to the public one at `https://playmatch.retrorealm.dev/api/v2`.

**What gets hashed**

Every file is hashed on its decoded inner stream, not the compressed container bytes, so a `.chd`, `.rvz`, `.wbfs`, `.cso`, `.zso`, `.gcz`, `.wia`, NKit, or Z3DS file verifies the same as the raw ROM or disc image it holds. GCZ, WIA, and NKit containers are detected by content, so a renamed file still verifies correctly. Multi-track discs check every track. `.nsz` and `.xcz` have no inner hasher and are reported as `unsupported` while the run continues.

`verify` and `scan` print a warning once per run when any file reports `unsupported`, explaining that compressed Switch containers (`.nsz`, `.xcz`) need `nx decompress` first, which needs a `prod.keys` file.

**Cue and GDI sheets**

- In a recursive walk, each `.cue` or `.gdi` sheet is grouped with the track files it lists, and those tracks are hashed. `verify` and `scan` do not hash the sheet itself.
- A `.cue` file passed directly is rejected. A `.gdi` file passed directly is hashed by its own bytes, so it verifies against DATs that list the sheet.
- `fixdat` records a set's sheet digest beside its track digests for both formats, so DATs that list either the sheet or the tracks match. A set with an unreadable track still records the files that are there.
- In a recursive walk, `rename` leaves a sheet's set untouched so its file references stay consistent. A `.gdi` file passed directly can be renamed on a hash match.

**Matches and names**

- `verify` treats a filename-and-size match as a hint and reports it as not verified. `identify` shows the same match as a weak result, so a near-miss is still informative.
- `rename` renames only on a hash-verified match. A hint never renames a file.
- The target name is the game's canonical file name when the match resolves to exactly one database file entry with the same extension as the local file, and the game name otherwise.
- `scan` is always recursive over its directory.

**Escalation**

`verify` and `identify` compute the floor first (`crc32` by default). They compute the rest of the `--algo` digest set only if the floor alone does not resolve a verified match, and never go past the ceiling.

- This is skipped for compressed containers (`.chd`, `.rvz`, `.wbfs`, `.cso`, `.zso`, GCZ, WIA, NKit, Z3DS). Their decode already dominates cost, so all requested digests are computed together in the one pass instead of risking a second decode.
- Raw files and cue-set `.bin` tracks benefit the most, since a confident `crc32` match skips the extra digests entirely.
- The hash cache remembers whichever tier was last computed, so escalation happens at most once per file across a run.
- `--algo` may not request a digest stronger than `--input-checksum-max`. That combination is rejected at startup instead of silently skipping the digest.

### `patch` command

```sh
rom-converto patch apply <ROM> <PATCH> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `apply <ROM> <PATCH> [OUTPUT]` | Apply one patch file to one ROM and write the patched copy |

| Flag | Applies to | Description |
|---|---|---|
| `-o`, `--output <PATH>` | `apply` | Alias for the positional `OUTPUT` argument |
| `--output-dir <DIR>` | `apply` | See [Common output and batch flags](cli.md#common-output-and-batch-flags) |
| `--output-template <TEMPLATE>` | `apply` | See [Common output and batch flags](cli.md#common-output-and-batch-flags) |
| `--on-conflict <POLICY>`, `-f`, `--force` | `apply` | See [Conflict policy](cli.md#conflict-policy) |

`apply` has no `-R`.

**Patch formats**

- Supported patches are `.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, and `.vcdiff` / `.xdelta` / `.xdelta3` / `.xd3` (VCDIFF). Format detection uses the extension and magic.
- xdelta3 patches with LZMA (its default) or DJW secondary compression apply. FGK is not supported.
- When an xdelta3 patch carries BLAKE3 digests of its source and output, the source is checked before patching and the output after. A mismatch fails and writes nothing.

**Output name**

- The default output is `<patch stem>.<ROM extension>` beside the ROM. Dots in the patch stem stay unchanged, so `Hack v1.2.bps` applied to `Game.sfc` produces `Hack v1.2.sfc`.
- If that name equals the ROM's file name (ignoring case), the output becomes `<patch stem> (patched).<ROM extension>`.
- A ROM with no extension produces the bare patch stem.
- `--output-template` tokens describe the source ROM, so `{basename}` is the ROM's name. Pair a template with a different `--output-dir`, because a name that lands on the ROM itself is refused.

**Checks and safety**

- BPS and UPS verify the source CRC32 before writing and the target CRC32 after.
- `.rup` verifies the source and target MD5.
- APS and PPF 2.0 check the source size, and N64 APS also checks the cartridge id.
- IPS has no source check.
- The output is written through a temporary sibling and renamed into place.
- The command reads plain files only. An archive is rejected; extract the ROM first.
- It never writes over the ROM or the patch.
- `--dry-run` opens the patch (checking its format and, for BPS and UPS, its checksum) and prints the planned output without writing it.

### `hash` command

```sh
rom-converto hash <INPUT> [--algo crc32,sha1,md5,sha256] [-R] [--max-depth N] [--report FILE] [--keys FILE]
```

Computes plain checksums for a file, or for every file in a directory with `-R`. This is a digest tool only: it reads the bytes and prints the hashes, with no DAT or database lookup. An archive that holds a known image is hashed by that member (see [Archive input](cli.md#archive-input)). Any other archive is hashed as a file.

| Flag | Description |
|---|---|
| `<INPUT>` | A file, or a directory with `-R` |
| `--algo <ALGOS>` | Comma-separated digests: `crc32`, `sha1`, `md5`, `sha256`. Default `crc32,sha1` |
| `-R`, `--recursive` | Hash every file under INPUT, descending into subdirectories. Archives holding a known image are opened |
| `--max-depth <N>` | Limit recursion depth when `-R` is set. `1` = top level only. Requires `-R` |
| `--report <FILE>` | Write a run report. See [Run reports](cli.md#run-reports) |
| `--keys <FILE>` | `wii.keys`, `common-key.bin`, or another console key file for NKit Wii images. See [Key files](keys.md) |

All digests are computed in a single streaming pass per file, so memory stays constant no matter how large the input is. Hashes print as lowercase hex. Unreadable files are reported and skipped without aborting the batch.

### `playlist` command

```sh
rom-converto playlist <DIR> [--playlist-mode multiple|always] [--ext EXTS] [--output-dir DIR] [--max-depth N] [--on-conflict POLICY] [-f]
```

Scans a directory for disc images and writes one `.m3u` per multi-disc game so emulators can swap discs. Grouping is filename-based only, and no DAT lookup is done. The scan is recursive by default.

| Flag | Description |
|---|---|
| `<DIR>` | Directory to scan for disc images |
| `--playlist-mode <MODE>` | `multiple` (default) or `always`. See the notes below |
| `--ext <EXTS>` | Comma-separated disc image extensions to scan. Default `cue,chd,iso,cso,zso` |
| `--output-dir <DIR>` | Write the `.m3u` files here instead of beside the disc files |
| `--max-depth <N>` | Limit scan depth. `1` = top level only. Omit for unlimited |
| `--on-conflict <POLICY>`, `-f` | What to do when an `.m3u` already exists. See the notes below |

**Notes**

- `--playlist-mode multiple` writes an `.m3u` only for sets with more than one disc. `always` also writes a single-entry `.m3u` for single-disc games.
- `--on-conflict overwrite-invalid` has no integrity check for plain text, so it behaves as `skip`. See [Conflict policy](cli.md#conflict-policy) for the other policies.

**How discs are grouped**

The grouping matches the Redump and TOSEC disc-token conventions. The base title is the file name with the disc token and its surrounding parentheses removed, and the `.m3u` is named after that base title. The match is case-insensitive on the word "Disc" and requires a preceding `(` or whitespace, so titles that genuinely contain it are never mis-grouped. Disc numbers sort numerically, mixed extensions in one set are grouped together, and entries are relative paths with forward slashes.

A set that mixes more than one track format (for example `.cue` and `.chd` in the same game) prints a warning, since emulators expect every disc in a playlist to use the same format.

### `info` command

```sh
rom-converto <console> info <INPUT> [--json] [--save-icon DIR] [--keys FILE] [--key FILE] [--seeddb FILE]
rom-converto info <INPUT> [--json] [--save-icon DIR] [--keys FILE] [--key FILE] [--seeddb FILE]
```

Inspects embedded metadata. The generic `info` command auto-detects the format from the extension and, for shared disc extensions, header data. Console-specific `info` commands read the same metadata directly.

Text output uses `Container`, `ROM`, and `Inner files` sections when relevant. `--json` returns the same data as structured JSON. Encrypted 3DS CIA headers are read in memory.

| Flag | Description |
|---|---|
| `--json` | Emit a machine-readable payload instead of the formatted report |
| `--batch` | Generic `info` only. Recursively inspect every supported file under directory `INPUT` instead of reading it as one title. Archives holding a supported file are opened |
| `--paths-file <FILE>` | Generic `info` only. Read one input path per line; skip blank lines and `#` comments. Conflicts with `INPUT` |
| `--save-icon <DIR>` | Write embedded artwork to `DIR`. See the notes below |
| `--keys <FILE>` | `prod.keys` for `nx info`, or a console key file for other consoles that need one (optional). See [Key files](keys.md) |
| `--key <FILE>` | PS3 or Wii U disc key file or disc key list (optional) |
| `--seeddb <FILE>` | 3DS `seeddb.bin`. `info` stays offline and never fetches a seed |

**Notes**

- `--save-icon` is supported for `ctr`, `dol`, `rvl`, `nx`, `wup`, `xbox`, `xenon`, `ps3`, PSP images, VPK, and PKG files (PSP, PS3, Vita, PS4, PS5). It is unavailable for CHD, CSO, PS1, PS2, retro cartridge, and LaserDisc inputs.
- `--keys`: a disc key here still works on `info`, `ps3 info`, and `wup info`, but is deprecated. Use `--key`.

**Supported inputs**

Supported inputs include every console and format listed in [Formats](formats.md), plus common cartridge ROMs: NES, FDS, SNES, Nintendo 64, Game Boy, Game Boy Color, Game Boy Advance, Mega Drive, 32X, Master System, Game Gear, Virtual Boy, WonderSwan, Neo Geo Pocket, Atari Lynx, and Atari 7800. It also reads PS1, PS2, and PSP discs, PSP, PS3, Vita, PS4, and PS5 PKG files, `.3dsx` and `.z3dsx`, and LaserDisc AVI files. NFS and TGC are unsupported. See [Inspection support](formats.md#inspection-support).

A Switch firmware folder, firmware `.zip`, or firmware `.dnsp` shows its version, its NCA and title counts, and whether it is decrypted. A folder must hold the NCAs at its top level. An encrypted dump needs `prod.keys`; a decrypted `.dnsp` does not.

`chd info` and `cso info` probe an inner PS1, PS2, PSP, or PS3 disc when possible. A failed probe does not hide the outer container details.
