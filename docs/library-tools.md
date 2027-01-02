# Patch, trim, hash, verify and rename ROMs

These commands work on ROM files without converting them:

- `patch` applies a patch file to a ROM.
- `trim` removes the padding of a GBA or DS ROM, and `untrim` restores it.
- `hash` prints checksums.
- `dat` identifies, verifies and renames ROMs against the Playmatch database.
- `playlist` writes `.m3u` playlists.
- `info` shows what a ROM file contains.

To sort and convert a whole library in one run, see [Organize a ROM library](organize.md).

| Task | CLI command | In the app |
|---|---|---|
| Apply a patch | [`patch`](#patch-command) | Tools > Apply patch |
| Trim or untrim a GBA or DS ROM | [`trim`, `untrim`](#trim-and-untrim-commands) | Tools > Trim GBA / DS ROM, Untrim GBA / DS ROM |
| Hash files | [`hash`](#hash-command) | Tools > Hash files |
| Identify, verify, or rename against a DAT | [`dat`](#dat-command) | DAT > Scan library, Verify library, Rename to canonical (no `identify` or `fixdat`) |
| Write `.m3u` playlists | [`playlist`](#playlist-command) | Tools > Generate playlists (.m3u) |
| Inspect a ROM | [`info`](#info-command) | Inspect (no JSON output) |

## Common tasks

### Apply an IPS, BPS, UPS, or xdelta patch

`rom-converto patch apply` applies one patch file to one ROM and writes the patched copy. It reads `.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, `.vcdiff`, `.xdelta`, `.xdelta3` and `.xd3` files. It never overwrites the ROM or the patch.

```sh
# Patch a ROM, writing hack.sfc beside it
rom-converto patch apply game.sfc hack.ips

# Patch a ROM and choose the output name
rom-converto patch apply game.sfc hack.bps patched.sfc

# Check the patch and print the planned output without writing it
rom-converto patch apply game.sfc hack.bps --dry-run
```

See [`patch` command](#patch-command) for the output name and the checks each format runs.

### Trim GBA and DS ROMs

`rom-converto trim` writes a smaller copy of a `.gba`, `.nds` or `.dsi` ROM without the padding at its end. `rom-converto untrim` turns that copy back into the exact original.

```sh
# Trim a ROM, writing game.trimmed.gba beside it
rom-converto trim game.gba

# Trim every GBA and DS ROM in a folder
rom-converto trim -R ./roms --output-dir ./trimmed

# Restore the original ROM
rom-converto untrim game.trimmed.gba -o restored.gba
```

A trimmed ROM has other checksums than the original, so it does not match a DAT until you untrim it. Untrim a ROM before you patch it too, because patches are made for the original. See [`trim` and `untrim` commands](#trim-and-untrim-commands) for ROMs trimmed by other tools.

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

`verify` reports a file as verified only on a hash match. See [`dat` command](#dat-command) for hash settings, hints and limits.

### Rename ROMs against a DAT

`rom-converto dat rename` renames ROMs to their canonical database names. It renames only files whose hash matches.

```sh
# Preview the renames
rom-converto dat rename ./roms -R --dry-run

# Rename every ROM under the folder
rom-converto dat rename ./roms -R
```

To rename while sorting a library, use [`organize --dat`](organize.md#rename-against-a-dat).

### Write `.m3u` playlists

`rom-converto playlist` scans a folder for disc images and writes one `.m3u` per multi-disc game, so emulators can swap discs. It groups discs by file name only.

```sh
# Write a playlist for every multi-disc game under ./roms
rom-converto playlist ./roms

# Also write a playlist for single-disc games
rom-converto playlist ./roms --playlist-mode always

# Only scan cue and chd files
rom-converto playlist ./roms --ext cue,chd
```

### Inspect any ROM with info

`rom-converto info` detects the console of a ROM or disc image, then prints its metadata. It uses the extension, and header data for shared disc extensions. Console commands such as `rom-converto ctr info` read the same data.

```sh
# Print the metadata of one file
rom-converto info game.cia

# Save the embedded icon
rom-converto info game.cia --save-icon ./icons

# Get the same data as JSON
rom-converto info game.cia --json

# Inspect every supported file and title folder under a folder
rom-converto info --batch ./roms --json

# Inspect the paths listed in a text file
rom-converto info --paths-file games.txt --json
```

See [Inspection support](formats.md#inspection-support) for the formats `info` reads.

## Desktop app

### Apply patch

Under Tools, **Apply patch** takes one ROM. Drop the ROM and use the Patch file picker to choose one patch. Archives are not accepted, so extract the ROM first. The patch formats and checks are the same as in the CLI. See [`patch` command](#patch-command).

The Directory and Template rows choose the output location and name. Template tokens describe the ROM, not the patch, so pair a template with a different Directory. The page also has On conflict and Dry run. The CLI equivalent is `rom-converto patch apply`.

### Trim and untrim

Under Tools, **Trim GBA / DS ROM** and **Untrim GBA / DS ROM** take ROMs, folders and archives. They have the output, conflict and dry-run options of the CLI and follow the same rules as [`trim` and `untrim`](#trim-and-untrim-commands).

### Hash, playlists, DAT and Inspect

The app has pages for the other tools too:

- **Tools > Hash files** is [`hash`](#hash-command). It hashes the file inside an archive that holds a known image, and the archive's own bytes otherwise. With Recursive on, a dropped folder hashes every file in it.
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

Three terms appear below:

- A **hash tier** is one checksum type: `crc32`, `md5`, `sha1`, or `sha256`.
- The **floor** is the tier `verify` and `identify` always compute first (`--input-checksum-min`).
- The **ceiling** is the strongest tier they may use when the floor alone does not resolve a match (`--input-checksum-max`).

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
| `--keys <FILE>` | `verify`, `scan`, `rename`, `identify`, `fixdat` | Console key file for images that need one, such as [NKit](https://github.com/Nanook/NKit) Wii images. See [Key files](keys.md) |
| `-o, --output <FILE>` | `fixdat` | Path for the generated Logiqx fixdat. Required |
| `--platform <NAME>` | `fixdat` | Select the source DAT by platform name. Required unless `--dat-id` is given |
| `--dat-id <UUID>` | `fixdat` | Select the source DAT by exact id, skipping the platform lookup |
| `--dat-name <NAME>` | `fixdat` | Narrow the candidate DATs by name substring. Requires `--platform` |
| `--subset <SUBSET>` | `fixdat` | Narrow the candidate DATs by subset. Requires `--platform` |

**Notes**

- `--algo` on `scan` defaults to `crc32`. Size plus CRC32 identifies almost everything, so scans stay fast. Raise it when a match needs a stronger digest.
- `--algo` widens the digest set on `verify` and `identify` only. `scan` and `rename` hash with `crc32` and `sha1`. `fixdat` indexes the local library with all four digests.
- `--max-depth` on `verify` and `rename` requires `-R`. `scan` and `fixdat` always walk the whole directory.
- `--quick` falls back automatically when the archive checksum alone does not verify.
- `fixdat` needs either `--platform` or `--dat-id` to pick a source DAT. `--dat-name` and `--subset` narrow an ambiguous platform match. If more than one candidate remains, the run stops and lists each one.
- `--api-base` points every subcommand at a different Playmatch instance. The default is the public one at `https://playmatch.retrorealm.dev/api/v2`.

**What gets hashed**

Every file is hashed on its decoded inner stream, not the compressed container bytes. A `.chd`, `.rvz`, `.wbfs`, `.cso`, `.zso`, `.gcz`, `.wia`, NKit, or Z3DS file verifies the same as the raw ROM or disc image it holds.

- GCZ, WIA, and NKit containers are detected by content, so a renamed file still verifies correctly.
- Multi-track discs check every track.
- A GD-ROM CHD made from a [Redump](http://redump.org/) Dreamcast `.cue` moves each pregap to the end of the previous track, so the tracks next to a pregap do not verify one by one. See [Extracting a GD-ROM CHD](consoles/cd-dvd.md#chd).
- `.nsz` and `.xcz` have no inner hasher. They are reported as `unsupported` while the run continues.

When any file reports `unsupported`, `verify` and `scan` print one warning per run. It explains that compressed Switch containers (`.nsz`, `.xcz`) need `nx decompress` first, which needs a `prod.keys` file.

**Cue and GDI sheets**

- In a recursive walk, each `.cue` or `.gdi` sheet is grouped with the track files it lists, and those tracks are hashed. `verify` and `scan` do not hash the sheet itself.
- A `.cue` file passed directly is rejected. A `.gdi` file passed directly is hashed by its own bytes, so it verifies against DATs that list the sheet.
- `fixdat` records a set's sheet digest beside its track digests for both formats, so DATs that list either the sheet or the tracks match. A set with an unreadable track still records the files that are there.
- In a recursive walk, `rename` leaves a sheet's set untouched so its file references stay consistent. A `.gdi` file passed directly can be renamed on a hash match.

**Matches and names**

- `verify` treats a filename-and-size match as a hint and reports it as not verified. `identify` shows the same match as a weak result, so a near-miss is still informative.
- `rename` renames only on a hash-verified match. A hint never renames a file.
- The target name is the game's canonical file name when the match resolves to exactly one database file entry with the local file's extension. Otherwise it is the game name.
- `scan` is always recursive over its directory.

**Escalation**

`verify` and `identify` compute the floor first (`crc32` by default). They compute the rest of the `--algo` digest set only if the floor alone does not resolve a verified match. They never go past the ceiling.

- Compressed containers skip this (`.chd`, `.rvz`, `.wbfs`, `.cso`, `.zso`, GCZ, WIA, NKit, Z3DS). Their decode already dominates cost, so all requested digests are computed together in one pass. This avoids a second decode.
- Raw files and cue-set `.bin` tracks benefit the most, since a confident `crc32` match skips the extra digests entirely.
- The hash cache remembers whichever tier was last computed, so escalation happens at most once per file across a run.
- `--algo` may not request a digest stronger than `--input-checksum-max`. Startup rejects that combination instead of silently skipping the digest.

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

- Supported patches are `.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, and `.vcdiff` / `.xdelta` / `.xdelta3` / `.xd3` (VCDIFF). Detection uses the extension and magic.
- xdelta3 patches with LZMA (its default) or DJW secondary compression apply. FGK is not supported.
- An xdelta3 patch can carry BLAKE3 digests of its source and output. The source is checked before patching and the output after. A mismatch fails and writes nothing.

**Output name**

- The default output is `<patch stem>.<ROM extension>` beside the ROM. Dots in the patch stem stay unchanged, so `Hack v1.2.bps` applied to `Game.sfc` produces `Hack v1.2.sfc`.
- If that name equals the ROM's file name (ignoring case), the output becomes `<patch stem> (patched).<ROM extension>`.
- A ROM with no extension produces the bare patch stem.
- `--output-template` tokens describe the source ROM, so `{basename}` is the ROM's name. Pair a template with a different `--output-dir`. A name that lands on the ROM itself is refused.

**Checks and safety**

- BPS and UPS verify the source CRC32 before writing and the target CRC32 after.
- `.rup` verifies the source and target MD5.
- APS and PPF 2.0 check the source size, and N64 APS also checks the cartridge id.
- IPS has no source check.
- The output is written through a temporary sibling and renamed into place.
- The command reads plain files only. An archive is rejected; extract the ROM first.
- It never writes over the ROM or the patch.
- `--dry-run` opens the patch and prints the planned output without writing it. It checks the patch format and, for BPS and UPS, the checksum.

### `trim` and `untrim` commands

```sh
rom-converto trim <INPUT> [OUTPUT]
rom-converto untrim <INPUT> [OUTPUT]
```

Both commands read `.gba`, `.nds` and `.dsi` files and take the same flags. The default output is the input name with `.trimmed` or `.untrimmed` before the extension.

| Flag | Description |
|---|---|
| `-o`, `--output <PATH>` | Alias for the positional `OUTPUT` argument |
| `-R`, `--recursive` | Process every `.gba`, `.nds` and `.dsi` in `INPUT` and its subdirectories |
| `--output-dir`, `--output-template`, `--max-depth`, `--report`, `--on-conflict`, `-f` | See [Common output and batch flags](cli.md#common-output-and-batch-flags) |

**Trim**

- It removes the run of `0xFF` or `0x00` bytes at the end of the file, up to a 512-byte boundary. It never cuts into the size a DS header gives for its data.
- It then adds a 12-byte restore footer. Every trim restores to the exact original.
- It skips a ROM with no more than 12 bytes to remove, a ROM that already has a footer, and a file without the Nintendo logo in its header.
- `--dry-run` lists the planned outputs without reading each ROM, so a real run can still skip some of them.

**Untrim**

- With a footer, it restores the recorded size and padding.
- Without one, it warns that the size is a guess and pads with `0xFF`. A GBA ROM grows to the next power of two. A DS ROM grows to the chip size in its header, or to the next power of two when that is larger.
- Without one, it skips a ROM that is already full size and a file without the Nintendo logo in its header.
- It refuses a DS ROM without a footer that is shorter than the data size in its header, because part of the game is missing.

Both commands refuse a ROM above 512 MiB, the size of the largest DS cartridge.

**Restore footer**

The footer has the layout [rom-weaver](https://github.com/rom-weaver/rom-weaver) uses, so either tool restores the other's files. Numbers are little-endian.

| Offset | Size | Content |
|---|---|---|
| 0 | 2 | `RW` |
| 2 | 1 | Padding byte |
| 3 | 5 | Number of padding bytes removed |
| 8 | 4 | CRC32 of bytes 0 to 7 |

`untrim` also reads rom-weaver's older 14-byte footer, which starts with `RWT` and the byte `0x01`. A footer with a wrong CRC32 is ignored. The footer records one padding byte, so a ROM that another tool cut through mixed bytes does not restore exactly.

### `hash` command

```sh
rom-converto hash <INPUT> [--algo crc32,sha1,md5,sha256] [-R] [--max-depth N] [--report FILE] [--keys FILE]
```

Computes plain checksums for a file, or for every file in a directory with `-R`. It only reads the bytes and prints the hashes, with no DAT or database lookup. An archive that holds a known image is hashed by that member (see [Which member is read](technical.md#which-member-is-read)). Any other archive is hashed as a file.

| Flag | Description |
|---|---|
| `<INPUT>` | A file, or a directory with `-R` |
| `--algo <ALGOS>` | Comma-separated digests: `crc32`, `sha1`, `md5`, `sha256`. Default `crc32,sha1` |
| `-R`, `--recursive` | Hash every file under INPUT, descending into subdirectories. Archives holding a known image are opened |
| `--max-depth <N>` | Limit recursion depth when `-R` is set. `1` = top level only. Requires `-R` |
| `--report <FILE>` | Write a run report. See [Run reports](cli.md#run-reports) |
| `--keys <FILE>` | `wii.keys`, `common-key.bin`, or another console key file for NKit Wii images. See [Key files](keys.md) |

All digests are computed in one streaming pass per file, so memory stays constant for any input size. Hashes print as lowercase hex. Unreadable files are reported and skipped without aborting the batch.

### `playlist` command

```sh
rom-converto playlist <DIR> [--playlist-mode multiple|always] [--ext EXTS] [--output-dir DIR] [--max-depth N] [--on-conflict POLICY] [-f]
```

Scans a directory for disc images and writes one `.m3u` per multi-disc game so emulators can swap discs. Grouping uses file names only, with no DAT lookup. The scan is recursive by default.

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

Grouping follows the [Redump](http://redump.org/) and [TOSEC](https://www.tosecdev.org/) disc-token conventions.

- The base title is the file name with the disc token and its surrounding parentheses removed. The `.m3u` is named after it.
- The match is case-insensitive on the word "Disc" and needs a preceding `(` or whitespace, so titles that genuinely contain it are never mis-grouped.
- Disc numbers sort numerically.
- Mixed extensions in one set are grouped together.
- Entries are relative paths with forward slashes.

A set that mixes more than one track format (for example `.cue` and `.chd` in the same game) prints a warning. Emulators expect every disc in a playlist to use the same format.

### `info` command

```sh
rom-converto <console> info <INPUT> [--json] [--save-icon DIR] [--keys FILE] [--key FILE] [--seeddb FILE]
rom-converto info <INPUT> [--json] [--save-icon DIR] [--keys FILE] [--key FILE] [--seeddb FILE]
```

Inspects embedded metadata. The generic `info` command auto-detects the format from the extension and, for shared disc extensions, header data. Console-specific `info` commands read the same metadata directly.

Text output uses `Container`, `ROM`, and `Inner files` sections when relevant. `--json` returns the same data as JSON. Encrypted 3DS CIA headers are read in memory.

| Flag | Description |
|---|---|
| `--json` | Emit a machine-readable payload instead of the formatted report |
| `--batch` | Generic `info` only. Recursively inspect every supported file under directory `INPUT` instead of reading it as one title. Archives holding a supported file are opened. Each title folder `info` reads, each Switch firmware folder that holds no other supported file, and each firmware `.zip` is one entry; the walk does not enter those folders or follow links. A folder of game folders, as `psx to-pbp` writes them, is walked, so each game is its own entry |
| `--paths-file <FILE>` | Generic `info` only. Read one input path per line; skip blank lines and `#` comments. Conflicts with `INPUT` |
| `--save-icon <DIR>` | Write embedded artwork to `DIR`. See the notes below |
| `--keys <FILE>` | `prod.keys` for `nx info`, or a console key file for other consoles that need one (optional). See [Key files](keys.md) |
| `--key <FILE>` | PS3 or Wii U disc key file or disc key list (optional) |
| `--seeddb <FILE>` | 3DS `seeddb.bin`. `info` stays offline and never fetches a seed |

**Notes**

- `--save-icon` is supported for `ctr`, `dol`, `rvl`, `nx`, `wup`, `xbox`, `xenon`, `x1z`, `ps3` (a disc image, a game folder or its `.zar`), PSP images, VPK, PKG files (PSP, PS3, Vita, PS4, PS5), a PS4 title folder or `.zar`, and a PS5 game folder or `.zar`. The generic `info` also supports it for CHD and CSO files that hold a PSP or PS3 disc with an icon. It writes the `display.icon` PNG, named after the title id.
- `chd info` and `cso info` reject `--save-icon`. Use the generic `info` for those files.
- `--save-icon` is unavailable for PS1, PS2, retro cartridge, and LaserDisc inputs, including a PS1 or PS2 disc inside a CHD or CSO. A supported file that carries no icon prints a warning and writes nothing.
- `--keys`: a disc key here still works on `info`, `ps3 info`, and `wup info`, but is deprecated. Use `--key`.

**Supported inputs**

[Inspection support](formats.md#inspection-support) lists every file and folder `info` reads. NFS and TGC are unsupported.

A Switch firmware folder, firmware `.zip`, or firmware `.dnsp` shows its version, its NCA and title counts, and whether it is decrypted. A folder holds the NCAs at its top level or in a subfolder one level down. When several subfolders hold them, only the first by name is read. An encrypted dump needs `prod.keys`. A decrypted `.dnsp` does not.

`chd info` and `cso info` probe an inner PS1, PS2, PSP, PS3, Saturn, Sega CD, or Dreamcast disc when possible, and show the ISO9660 volume fields of any other disc. A failed probe does not hide the outer container details.

The generic `info` on an `.m3u` playlist reads each listed entry and shows its info, or why it failed. It reads the first 32 entries and says when there are more. A playlist over 1 MiB is refused. An entry outside the playlist's folder (an absolute path or one that climbs with `..`) and a playlist inside a playlist are listed but not read. Key files are looked up beside each entry. `--batch` skips `.m3u` files, since the discs they list are read on their own. The `display` block and `--save-icon` take the first entry that reads.

The generic `info` on an archive reads one member, picked as [Which member is read](technical.md#which-member-is-read) says. Its `Archive` section names that member and counts the members that match. JSON holds the same as `archive_member` (`name`, `candidates`), which a plain file leaves out. The desktop app shows both in the Container section. An archive with no such member that holds one 3DS, Wii, or Wii U CDN title reads like that title's folder.

#### JSON output

Every info object keeps `kind` and the fields of its own format. It also has a `display` object with the same five keys for every console, so a script needs no per-console code. A key is `null` when the format carries nothing for it.

| Key | Holds |
|---|---|
| `title` | The game name |
| `publisher` | The publisher name |
| `description` | A longer text, when the format has one |
| `icon` | The image the console's own menu shows. GameCube and Wii give their banner, which is wide, not square |
| `background` | A full-screen backdrop |

The same object appears in:

- `info --json` and the console `info --json` commands
- the `info` field of each `--batch` and `--paths-file` row (`{path, ok, info}`)
- the `data` of the [runner and C API](ffi.md) `info` operation
- the desktop app

`ps3 info --json` adds one field for a disc image, `data_key`. It is `{"resolved": true, "error": null}` when the disc key was found. Otherwise `resolved` is `false` and `error` says why. A disc whose region table cannot be read prints no JSON and exits with the error, as `info --json` does.

**Images.** Every image in info JSON, inside `display` and in the fields of the format, is an object. It replaces the former `png_bytes` number array.

```json
{ "png_base64": "iVBORw0KGgo...", "width": 144, "height": 80 }
```

`png_base64` is a PNG file as standard padded base64.

**Where each key comes from**

Text is trimmed, and runs of whitespace and line breaks become one space. The language is English first, then American English, then British English, then the first language present.

| Console or format | `title` and `publisher` | `description` |
|---|---|---|
| Nintendo DS | Banner title. Its last line is the publisher | None |
| GameCube | Banner long title and maker, else the short ones | Banner description |
| Wii | IMET name, publisher from the maker code | None |
| Wii U | `meta.xml` long name and publisher | None |
| Switch | NACP name and publisher (needs the keys, as for the rest of `nx info`) | None |
| 3DS | SMDH short title and publisher | None |
| Xbox, Xbox 360 | XBE title, else XEX title | None |
| X1Z, Xbox One / Series X\|S dump folders | Manifest title, else the identity name. The publisher is the manifest publisher | None |
| PlayStation titles | `PARAM.SFO` or `param.json` title | None |
| CHD and CSO | The nested PSP or PS3 disc | None |

Cartridge and disc header names fill `title` when nothing better exists. These can be short or upper case. When the metadata has no publisher, the header maker code gives one for DS, GameCube, Wii, 3DS, GBA, and Virtual Boy.

**Backgrounds**

| Format | Background |
|---|---|
| PSP disc image | `PSP_GAME/PIC1.PNG` |
| EBOOT.PBP | `PIC1.PNG` |
| PS3 disc, game folder and `.zar` | `PS3_GAME/PIC1.PNG` |
| Vita VPK and Vita PKG | `sce_sys/pic0.png` |
| PSP, PS3, and PS4 PKG | `pic1.png`, else `pic0.png` |
| PS4 title folder and `.zar` | `sce_sys/pic1.png`, else `sce_sys/pic0.png` |
| PS5 PKG, game folder and `.zar` | `pic0.png` (`sce_sys/pic0.png` in a folder or `.zar`) |
| Wii U | `meta/bootTvTex.tga` |

For Wii U, only an uncompressed TGA is read. An input without a readable `meta` folder has no background.
