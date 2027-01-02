# CLI reference

This page lists every `rom-converto` command, the global flags, and the behavior most commands share. For any flag, run `rom-converto --help`, `rom-converto <command> --help`, or `rom-converto <command> <subcommand> --help`. Per-console commands live on the console pages. See the [README](../README.md) for a quick start and [Formats](formats.md) for format details.

## Commands

Find your console or task, then follow the command link to its page. To convert whole folders, add `-R` to any conversion command. See [Convert whole folders safely](batch-conversion.md).

| Console or task | Command | Purpose |
|---|---|---|
| PS1, PS2, Saturn, Sega CD, Dreamcast, LaserDisc | [`chd`](consoles/cd-dvd.md#chd-command) | Compress, extract, and verify CD/DVD/LaserDisc images (CHD) |
| CD and DVD games | [`cue`](consoles/cd-dvd.md#cue-command) | Merge a multi-bin `.cue` into one `.bin`/`.cue` pair |
| PSP or PS2 CSO | [`cso`](consoles/playstation.md#cso-command) | Compress and verify PSP/PS2 ISOs (CSO/ZSO) |
| PS1 to PSP | [`psx`](consoles/playstation.md#psx-command) | Convert PS1 disc images to PSP `EBOOT.PBP` files |
| PSP EBOOT | [`psp`](consoles/playstation.md#psp-command) | Inspect and extract PSP `EBOOT.PBP` containers |
| PS3 | [`ps3`](consoles/playstation.md#ps3-command) | Decrypt and inspect PlayStation 3 disc images, pack a game folder into ZAR, and extract and verify a ZAR |
| PS4 | [`ps4`](consoles/playstation.md#ps4-command) | Inspect PS4 packages, convert a fake-signed PKG or a game folder to ZAR, and extract and verify a ZAR |
| PS5 | [`ps5`](consoles/playstation.md#ps5-command) | Inspect PS5 packages and game folders, pack a game folder into ZAR, and extract and verify a ZAR |
| PS Vita | [`vita`](consoles/playstation.md#vita-command) | Inspect PS Vita VPK/PKG packages and extract a PKG |
| GameCube | [`dol`](consoles/gamecube-wii.md#dol-command) | Convert, compress, decompress, migrate, and verify GameCube disc images (ISO/GCZ/RVZ) |
| Wii | [`rvl`](consoles/gamecube-wii.md#rvl-command) | Convert, compress, decompress, migrate, and verify Wii disc images (ISO/WBFS/GCZ/WIA/RVZ) |
| Wii U | [`wup`](consoles/wii-u.md#wup-command) | Bundle and decrypt Wii U titles (WUA); convert WUD and WUX disc images |
| 3DS | [`ctr`](consoles/3ds-ds.md#ctr-command) | Convert, decrypt, compress, and verify Nintendo 3DS ROMs; bundle members for [Azahar](https://azahar-emu.org/); turn GBA ROMs into 3DS titles |
| DS | [`ntr`](consoles/3ds-ds.md#ntr-command) | Encrypt, decrypt, and inspect Nintendo DS ROMs |
| Switch | [`nx`](consoles/switch.md#nx-command) | Compress NSP/XCI to NSZ/XCZ and back; verify and inspect; merge, split, extract, and decrypt NSP/XCI for [NxEmu](https://www.nxemu.com/); pack, unpack, and rebuild `.nup` and `.nx` |
| Switch 2 | [`nx2`](consoles/switch.md#nx2-command) | Pack, unpack, verify, and inspect Switch 2 `.nup` and `.nx` archives |
| Xbox | [`xbox`](consoles/xbox.md#xbox-command) | Convert, extract, and inspect Original Xbox disc images (XISO) |
| Xbox 360 | [`xenon`](consoles/xbox.md#xenon-command) | Compress Xbox 360 images to ZAR, convert ISO to GoD, extract, verify, and inspect |
| Xbox One, Series X\|S | [`x1z`](consoles/xbox.md#x1z-command) | Pack dump folders into X1Z, extract, verify, and inspect |
| Sort a library | [`organize`](organize.md) | Sort a ROM library into per-console folders and convert each file to its best format |
| Identify and rename | [`dat`](library-tools.md#dat-command) | Identify, verify, and rename ROMs against the Playmatch database |
| Patch a ROM | [`patch`](library-tools.md#patch-command) | Apply a ROM patch to a ROM |
| GBA and DS padding | [`trim`, `untrim`](library-tools.md#trim-and-untrim-commands) | Remove the padding of a GBA or DS ROM, and restore it |
| Hashes | [`hash`](library-tools.md#hash-command) | Compute CRC32, SHA-1, MD5, and SHA-256 digests |
| Multi-disc sets | [`playlist`](library-tools.md#playlist-command) | Generate `.m3u` files for multi-disc sets |
| Any ROM or disc image | [`info`](library-tools.md#info-command) | Auto-detect the console and inspect any supported ROM or disc image |
| The tool itself | [`capabilities`](#capabilities) | Print the supported operations and info extensions as JSON |
| The tool itself | [`shell-completions`](#shell-completions) | Print a tab-completion script for your shell |
| The tool itself | [`self-update`](#self-update) | Update the CLI through its package manager, or replace the binary with a newer GitHub release |
| Help | `help [COMMAND]` | Show help for the CLI or a command |

## Global flags

These flags work before or after any subcommand.

| Flag | Description |
|---|---|
| `--dry-run` | Preview what the command would do without writing anything. See [Dry run](#dry-run) |
| `-v`, `--verbose` | Raise console verbosity. Repeatable up to `-vvv`. See [Verbosity](#verbosity) |
| `-q`, `--quiet` | Suppress everything except warnings and errors |
| `--debug-log <FILE>` | Write a full trace log to `FILE` regardless of console verbosity |
| `--config <FILE>` | Use this config file and skip the search order. See [`configuration.md`](configuration.md) |
| `--preset <NAME>` | Apply a named preset from the config |
| `--no-update-check` | Skip the background check for a newer release |
| `--skip-space-check` | Skip the free-space preflight before writing output. See [Disk-space preflight](#disk-space-preflight) |
| `--no-cache` | Ignore the persistent hash and verify cache for this run. See [Hash and verify cache](#hash-and-verify-cache) |
| `--rebuild-cache` | Discard the cache and rebuild it from this run |
| `-h`, `--help` | Show help |

`-V` and `--version` show the version at the top level. Use
`rom-converto help <command>` or `rom-converto <command> --help` for command help.

## Shared behaviors

### Common output and batch flags

These flags appear on most file conversion commands. Each command's `--help` shows the
exact set it accepts.

| Flag | Description |
|---|---|
| `[OUTPUT]` or `-o, --output <PATH>` | Set one output path. The positional and flag forms conflict |
| `--output-dir <DIR>` | Put derived outputs under `DIR`. Conflicts with an explicit output |
| `--output-template <TEMPLATE>` | Build output paths from metadata tokens. Conflicts with an explicit output. Every command that writes output takes it. See [Output-path templates](#output-path-templates) |
| `-R, --recursive` | Process supported files under the input directory |
| `--max-depth <N>` | Limit recursive depth. `1` scans only the input directory. Requires `-R` unless the command is always recursive |
| `--on-conflict <POLICY>` | Choose how to handle an existing output |
| `-f, --force` | Overwrite an existing output. Conflicts with `--on-conflict` |
| `--report <FILE>` | Write a CSV, HTML, or JSON run report |

The `chd`, `cso`, `ctr`, `dol`, `rvl`, `nx`, `nx2`, and `wup` verify commands also accept `-R`
to check supported files under the input directory.
An unreadable archive counts as a failed file.

### Key files

Commands that need a key, a disc key, or a 3DS seed take a flag that names the file:
`--keys <FILE>`, `--key <FILE>`, or `--seeddb <FILE>`. The file replaces the search. Without
the flag, rom-converto searches the input's folder, the executable's folder, the current
directory, and the config folder. See [Key files](keys.md) for names, formats, which commands
take which flag, and the full rules. `--help` on a command shows which of the three it accepts.

### Conflict policy

Most commands that write files take `--on-conflict <POLICY>`:

- `error` (default): refuse and stop.
- `overwrite`: replace the existing output.
- `skip`: keep the existing output and continue.
- `rename`: write to the next free numbered sibling, so `Game.chd` becomes `Game (1).chd`.
- `overwrite-invalid`: keep an existing output that verifies valid or cannot be verified; rewrite one that fails its integrity check.

`-f`, `--force` means `--on-conflict overwrite`. The two flags conflict.

Exceptions:

- `wup decrypt` cannot rename an output directory, so `rename` acts as `error`.
- For `cue merge`, the policy applies to the main path and its sidecars.
- For CD `chd extract`, the cue and every bin name it can write (`<name>.bin` or any `<name> (Track N).bin`) are checked together. Any one that exists occupies the slot.

`overwrite-invalid` runs the same integrity check the `verify` command does before
deciding. What it checks depends on the format:

| Command | What `overwrite-invalid` checks |
|---|---|
| `chd compress`, `cso compress` | Reads the produced file in full, about the cost of a decompression pass |
| `dol compress`, `rvl compress` | Verifies the `.rvz` against its stored SHA-1 structural hashes, fast, no group data decompressed |
| `dol convert`, `rvl convert` with RVZ output | Verifies the `.rvz` stored SHA-1 structural hashes without decompressing group data |
| `dol convert`, `rvl convert` with other output formats | No output integrity check is available, so it falls back to existence-based skip |
| `nx compress` | Decrypts every NCA section and checks the hash hierarchy; needs `prod.keys`. Falls back to existence-based skip when keys are absent |
| `x1z compress` | Runs the `x1z verify` check. An update or bundle at the output path cannot be verified, so it is kept |
| `chd extract`, `cso decompress`, `dol`/`rvl`/`nx decompress` | Raw output has no integrity check, so it falls back to existence-based skip |

### Dry run

`--dry-run` resolves inputs and output paths, detects formats, checks conflicts, and prints
the plan. It does not write converted ROMs or rename source files.

One input prints one plan line, such as `Would compress one.iso -> one.cso (CSO) [new]`.
`organize` and recursive runs print the whole plan at the end, with one entry per ROM or game folder:

```text
Dry run of ./library (nothing was written)

./sorted
  3DS/
    Animal Crossing (Europe).zcia
      Convert CDN files to .zcia, from cdn/Animal Crossing (Europe)/ (17 files)
      14 files are not needed and stay where they are
  Game Boy Advance/
    Metroid Fusion (USA).zip
      Zip, from gba/Metroid Fusion (USA).gba
      Replaces the existing file

Skipped
  Duplicate (1)
    copies/Metroid Fusion (USA).gba
      Would get the same name as Metroid Fusion (USA).gba in gba
  Not recognized (1)
    readme.txt

Needs attention
  Game Boy Advance/Metroid Fusion (USA).zip
    Replaces the existing file

1 to write, 1 needs attention, 2 skipped
Dry run: 2 ok, 2 skipped planned in 0.1s
```

| Part | Shows |
|---|---|
| Folder tree | The final layout: every result under its folder, what happens, and which source it comes from. Results that are already there are marked. Other files in the output folder are not listed, and neither are playlists for disc folders that do not exist yet |
| Skipped | The inputs left alone, grouped by reason. Each group lists up to 20. `--report` lists them all |
| Needs attention | Everything that fails, lacks its keys, replaces or deletes a file, or gets another name |

It can still:

- write a requested `--report` or `--debug-log`;
- rebuild the persistent cache with `--rebuild-cache`;
- contact services used for metadata, DAT lookup, seeds, or update checks.

Add `--no-update-check` when a fully local preview is required.

Details:

- With `overwrite-invalid`, the preview reads and verifies an existing output. It then shows whether the output is valid and stays, is damaged and gets replaced, or is skipped because it cannot be verified.
- `-q` hides the plan. Failed inputs still print a warning.
- A conversion dry run lists an archive without extracting it. Three exceptions read the member to plan the output: `chd extract`, `nx extract`, and any run with an output template. They extract it to a temporary directory that is removed afterward.
- Verification, `hash`, and `info` have no plan to make, so they run normally and extract under `--dry-run` too.
- A `dol`, `rvl`, or `chd` `migrate` dry run reads only the header of a zip, 7z, or tar member. `chd migrate` refuses a v5 or newer CHD and a member that is not a CHD. The others refuse a member that is not a GCZ, WIA, or NKit image.
- A RAR member cannot be read partially, so its check runs after staging and a dry run plans it.
- `chd verify --fix --dry-run` verifies without rewriting the header.

### Delete sources after conversion

`--delete-source` removes each input once its output is written. `--verify-after` deletes a
source only after its output passed its check. The commands that accept them are in
[Delete sources after conversion](batch-conversion.md#delete-sources-after-conversion), and
what stays on disk is in [Source deletion](technical.md#source-deletion). `organize` keeps
its own `--move` flag.

### Verbosity

`-v` shows debug messages, `-vv` shows rom-converto trace messages, and `-vvv` includes
dependency traces. `--quiet` wins over `-v`. `--debug-log <FILE>` always writes a fresh,
timestamped trace log. A log-open failure stops the command.

### Disk-space preflight

Before writing output, the CLI checks that the output filesystem has at least as much free
space as the input size. This is a floor, especially for decompression. A failed free-space
query does not stop the run. `--dry-run` skips this check. Use `--skip-space-check` to
disable it.

### Hash and verify cache

`hash -R`, DAT commands, and `overwrite-invalid` checks cache digests and verification
results in `<config dir>/rom-converto/hash-cache.json.gz`. Entries are invalidated when file
size or modification time changes. DAT commands still query the remote database.
`--no-cache` ignores the cache. `--rebuild-cache` deletes it first and repopulates it. See
[Hash cache limits](technical.md#hash-cache-limits) for its size limits.

### Archive input

Every command that takes one input file can read `.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`,
and `.tgz` archives. That covers:

- conversion, extraction, verification, and info under `ctr`, `dol`, `rvl`, `nx`, `nx2`,
  `chd`, `cso`, `wup`, `ntr`, `cue`, `ps3`, `ps4`, `ps5`, `psp`, `psx`, `vita`, `xbox`, `xenon`, and `x1z`,
  including `nx merge`, `nx split`, `nx extract`, and `xenon convert`
- `trim`, `untrim`, `hash`, `info`, `dat verify`, and `dat identify`

Not supported as archives:

- Commands that take a directory, such as `wup decrypt` and `x1z compress`.
- `ctr bundle`, `patch apply`, `nx pack`, and `nx2 pack`, which require plain files or folders and do not open archives.
- `playlist` and `chd migrate --in-place -R`, which never open archives.

`ctr cdn-to-cia`, `wup cdn-to-wua`, and `rvl cdn-to-wad` are the exceptions to the directory
rule: they also read an archive holding one CDN title. See
[`ctr`](consoles/3ds-ds.md#ctr-command), [`wup`](consoles/wii-u.md#wup-command), and
[`rvl`](consoles/gamecube-wii.md#rvl-command).

See [Archives](technical.md#archives) for which member is read, archive limits, recursive
runs, and inputs that write the same output.

### Run reports

`--report <FILE>` is available on conversion commands, `chd extract`, `ps3 decrypt`,
`ntr encrypt` and `decrypt`, `trim`, `untrim`, `hash`, and `dat verify`, `scan`, and
`rename`. The extension picks the format:

- `.csv` writes CSV.
- `.html` or `.htm` writes HTML. It is self-contained.
- All other extensions write JSON. It contains `files` and `totals`.

Reports overwrite the target directly and ignore `--on-conflict`. CSV has one header and one
row per file.

The conversion report columns are stable and in this order: `input_path`, `output_path`,
`operation`, `status`, `input_bytes`, `output_bytes`, `ratio_pct`, `elapsed_ms`, `error`.

- `status` is `ok`, `skipped`, or `failed`.
- `ratio_pct` is the space saved as a percent, positive when compression shrank the file and negative when decompression expanded it. It is empty or `null` for skipped, failed, or zero-input rows.
- The JSON `totals` and the HTML totals row count every file, but sum `total_input_bytes` and `total_output_bytes` over `ok` rows only.
- Extract rows carry zero byte sizes since extraction writes several files.

Hash reports use `path`, digest columns, `size_bytes`, `status`, `elapsed_ms`, and `error`.

DAT reports use `path`, `verdict`, `game_name`, `game_id`, `platform`, `signature_group`,
`dat_version`, `match_algo`, `detail`, `size_bytes`, `status`, `elapsed_ms`, and `error`.

- `status` is `ok` or `failed`.
- `verdict` is finer: `verified`, `matched`, `hint`, `unknown`, `misnamed`, `renamed`, `skipped`, `unsupported`, or `failed`.
- `unsupported` still counts as `ok`.

### Output-path templates

`--output-template <TEMPLATE>` builds each output path from tokens. rom-converto fills them
from the metadata it already reads, the same data the `info` command shows. One recursive
run turns a flat folder of ROMs into a sorted tree. It uses only in-tool metadata, never an
external DAT.

```sh
# Sort a folder of GameCube images into per-console folders while compressing
rom-converto dol compress -R roms/ --output-dir organized/ --output-template "{console}/{title}.{ext}"
```

The template is a relative path. Tokens are written as `{name}` and any other text is kept
literally, so `/` in the template creates a subdirectory. The result is placed under
`--output-dir`, or the current directory when no output directory is given. The desktop app
places it beside the input when no Directory is chosen.

| Token | Resolves to |
|---|---|
| `{title}` | The title from the ROM metadata. Prefers the English entry. See below |
| `{titleId}` | The title id or game id. See below |
| `{region}` | The region from the ROM metadata. See below |
| `{console}` | The console name, for example `3DS`, `GameCube`, `Wii`, `WiiU`, `Switch`, `NDS`, `Xbox`, `Xbox 360`, `Xbox One / Series X\|S` (`Xbox One _ Series X_S` in a path), `PS1`, `PS2`, `PS3`, `PS4`, `PS5`, `PSP`, `Vita`, `CHD`, `CSO`, or a retro system name |
| `{serial}` | The serial or product code. See below. Falls back to the basename otherwise |
| `{ext}` | The output extension for the operation, for example `rvz`, `iso`, `chd`, `nsz` |
| `{basename}` | The input filename without its extension |
| `{version}` | The title, disc, or header version. See below |
| `{displayVersion}` | Switch NACP display version, 3DS TMD version as `major.minor.micro`, NUP display version. Otherwise the same as `{version}` |
| `{contentType}` | `Game`, `Update`, `DLC`, `Demo`, or `System`. See below |
| `{latestVersion}` | The newest update version among the container's titles (Switch). Otherwise the same as `{version}` |
| `{contentCounts}` | Switch title counts as `<n>G+<n>U+<n>D` (games, updates, DLC). See below. Empty for other consoles |
| `{baseTitleId}` | The base game's title id for a Switch, 3DS, or Wii U update or DLC, else the title's own id, written like `{titleId}` |
| `{disc}` | The disc number counted from 1 for GameCube, Wii, Xbox, and Xbox 360 |
| `{contentId}` | The content id of a PlayStation `.pkg` or a Vita `.vpk`, of a PS4 title folder or `.zar` whose `param.sfo` states one, and of a PS5 game folder or `.zar` whose `param.json` states one |

Add `:lower` to any token to write its value in lowercase:

```sh
# Lowercase the console folders and the file names
rom-converto dol compress -R roms/ --output-dir organized/ --output-template "{console:lower}/{title:lower}.{ext}"
```

- Accented letters are lowercased too, so `É` becomes `é`.
- Only the token's value changes. Text you type in the template keeps its case.
- The track files of a disc take the lowercase name but keep their own ending, such as `game (Track 1).bin`.
- Names that differ only in letter case resolve to the same output. See [Template conflict rules](#template-conflict-rules).
- Windows and macOS usually ignore letter case in names, so a folder or file that exists there in another case can keep its old name. Write to an empty output folder to change the case of a whole library.
- `:lower` is the only modifier. A token with any other one is kept as text, like an unknown token, so `{title:upper}` names the file `{title_upper}`.

Where each token reads from:

- `{title}`: 3DS SMDH short title, GameCube banner or header name, Wii IMET or header name, Wii U meta.xml long name, Switch NACP title, Switch 1 or 2 NUP package name, Xbox XBE or Xbox 360 XEX title, cartridge and Sega disc header titles, and the PlayStation title inside a CHD or CSO. For X1Z and Xbox One / Series X|S dump folders it is the manifest title, else the identity name.
- `{titleId}`: 3DS title id, GameCube/Wii game id, Wii TMD title id (hex), Wii U title id (hex), Switch application id (hex), NUP program id (hex), Xbox XBE or Xbox 360 XEX title id, cartridge game or product codes, Sega disc product numbers, and the PlayStation title id inside a CHD or CSO. X1Z and dump folders give the Xbox title id, also as `{serial}`.
- `{region}`: 3DS SMDH region, GameCube/Wii region, Wii U region list, Xbox and Xbox 360 region list, cartridge and Sega disc header regions, and the PlayStation region inside a CHD or CSO. Empty for Switch.
- `{serial}`: 3DS product code, GameCube/Wii game id, Wii U product code, Xbox and Xbox 360 title id, cartridge game or product codes, Sega disc product numbers, and the PlayStation serial inside a CHD or CSO.
- `{version}`:
  - Switch title version or firmware version, NUP package version
  - 3DS CIA or CDN TMD version (empty for carts), Wii U title version or CDN TMD version, Wii disc version or CDN TMD version, GameCube disc version, DS ROM version
  - the header version of SNES, N64, Game Boy, GBA, Master System, Game Gear, Virtual Boy, WonderSwan, Lynx, Atari 7800, Saturn, and Dreamcast images
  - PS1/PS2 `VER`, PSP `DISC_VERSION`, PS3 and PS4 `APP_VER` (else `VERSION`), Vita `APP_VER`, PS5 content version
  - Xbox XBE version, Xbox and Xbox 360 XEX version
  - X1Z and Xbox One / Series X\|S dump folder package version
- `{contentType}`: set for 3DS, Wii U, NUP, PS3, PSP, Vita, PS4, PS5, and X1Z. Switch also names `Delta` and its system title kinds.
- `{latestVersion}`: the highest update version among the titles a Switch container holds. A container with no update gives the same as `{version}`.
- `{contentCounts}`: games, updates, and DLC in a Switch container, as `1G`, `1G+1U`, or `1G+1U+8D`. A part with a count of zero is left out. Each title counts once, at its newest version. For [`nx merge`](consoles/switch.md#merge-a-base-game-with-updates-and-dlc), `nx split`, and `nx rebuild`, see [Merge and split rules](consoles/switch.md#merge-and-split-rules). Both tokens also work in [`organize`](organize-reference.md#output-tokens).

Fallbacks and naming rules:

- `{title}`, `{titleId}`, and `{serial}` fall back to the input basename when the metadata is missing. `{baseTitleId}` falls back to what `{titleId}` resolves to, and `{displayVersion}` to `{version}`. Every other token resolves to an empty string.
- In `organize`, a Switch, 3DS, or Wii U update or DLC without a title of its own borrows one from the same run. It takes the title of its game, or of an update of that game. It keeps its file name when the borrowed name would land on another output in the same run, or when the template rejects it.
- Add `{titleId}` and `{version}`, or `{basename}`, to the layout so every update and DLC keeps a name of its own across runs too.
- Each resolved path component is sanitized so it works on every platform:
  - `< > : " / \ | ? *` become `_`
  - control characters are stripped
  - trailing dots and spaces are trimmed
  - components are capped at 200 bytes on a UTF-8 boundary
  - Windows reserved names get a trailing `_`
- The template may not escape the output root: a leading separator, a drive prefix, or any `..` component is rejected.

`--output-template` conflicts with an explicit `OUTPUT` positional or `-o`/`--output`. It is
command-line only and not read from the config file. The exception is `organize`, which
reads `[organize] output_template`. Recursive runs apply it to each file.

Every command that writes output takes `--output-template`, in the app as a Template row. These do not, because their names do not come from one input:

- `cue merge`
- `dat fixdat` and `dat rename`
- `playlist`

`organize` takes the flag too and adds its own tokens. See [Output tokens](organize-reference.md#output-tokens).

#### Folder outputs

Some commands write a folder: `nx extract`, `nx unpack`, `nx2 unpack`, `xbox extract`, `xenon extract`, `x1z extract`, `ps3 extract`, `ps4 extract`, `ps5 extract`, `psp extract`, `vita extract`, `ctr unbundle`, `wup decrypt`, `xenon convert`, and `psx to-pbp`. `chd extract` writes files, not a folder.

- The template names the output folder, and `{ext}` is empty.
- `--output-dir` becomes the parent folder, not the folder itself.
- A command that needs an output folder (`xbox extract`, `xenon extract`, `x1z extract`, `ps3 extract`, `ps4 extract`, `ps5 extract`, `psp extract`, `vita extract`, and `wup decrypt`) does not need it when you give a template. The same goes for `wup compress -o`, which writes a file.
- A template that resolves to the input itself is refused.

#### Per-title files

`nx split` and `nx rebuild` write one file per title. The template names each file from that title's own metadata. See [Merge and split rules](consoles/switch.md#merge-and-split-rules).

#### Batch runs

With a template, a batch cannot predict names in advance. Pick a template with a token that is unique per input, such as `{titleId}` or `{basename}`.

#### Template conflict rules

- Two inputs of one run that resolve to the same output: under `overwrite` the later one is refused. Under `skip` it is skipped, under `error` it errors, and under `rename` it gets a numbered name.
- Under `overwrite`, an output that would replace an input of the run is refused.
- A template that names a folder never replaces an existing file at that path. Under `overwrite` it also refuses an existing folder that is not empty. `skip` and `error` behave as usual. To redo a templated extract or unpack, delete the old folder first or pick another template. This covers `nx unpack`, `nx2 unpack`, `xbox extract`, `xenon extract`, `x1z extract`, `ps3 extract`, `ps4 extract`, `ps5 extract`, `psp extract`, `vita extract`, `xenon convert`, `ctr unbundle`, and `wup decrypt`.
- An output inside a folder input, such as a CDN title folder or a merge game folder, is always refused.
- A template whose last part resolves to nothing, for example a title of only dots, is an error. It does not write into the parent folder.

### Cancellation

Pressing Ctrl-C stops the current operation cleanly. The running conversion aborts mid-file
at the next safe point and removes the partial output. It prints a `Cancelled` message and
exits with code 130. This covers every decrypt, encrypt, compress, and decompress operation
across all consoles.

- An existing file chosen for overwrite is left untouched. The conversion writes to a temporary sibling and renames it into place only once it finishes.
- In a batch run the file in progress is cancelled and the loop stops. Files already converted are kept.
- A cancelled run is reported with its own status rather than as a failure.
- On Linux, macOS, and FreeBSD, SIGTERM and SIGHUP cancel the same way. A cancelled run exits with 128 plus the signal number: 130 for Ctrl-C, 143 for SIGTERM, 129 for SIGHUP. A run started with `nohup` keeps ignoring SIGHUP.
- On Windows, Ctrl-Break and closing the console cancel the same way and exit with 149 and 129. Windows ends the process a few seconds after its console closes, so cleanup has that long.
- The run stops at its next safe point. Extracting an archive member stops within one chunk, except a RAR member, which finishes first.
- Further signals change nothing. `kill -9` stops it at once, without cleanup.

Switch split and GoD conversion write multiple output files directly. Overwriting
these outputs is not atomic: failure or cancellation can remove replaced files.
Use a new output directory to retain an existing copy.

### Progress

A recursive `-R` run shows two bars:

- The overall bar, pinned on top, shows files done/total, total size processed, and an ETA for the whole batch.
- The per-file bar below it shows that file's throughput and remaining time.

Single-file runs only show the per-file bar.

### Summaries

After `compress`, `decompress`, and `convert` operations the tool prints a closing summary.
It shows bytes processed and space saved or expanded, for example
`12 files: 12.4 GiB -> 4.1 GiB, saved 8.3 GiB (67%) in 2m14s`. The sizes cover only the files
converted in this run, not skipped or failed ones. Verify and extract operations
print a file count and elapsed time instead.

GoD conversion prints a count summary rather than compression savings.

## Utility commands

### capabilities

```sh
# Print what this build supports as JSON
rom-converto capabilities
```

Print the operations and info extensions the installed binary supports as JSON. Frontends
and scripts use it to learn what this build can do before they call it. The payload carries
the supported operations, the full `info` extension list, and the JSON runner schema.
`embedded_keys` is `false` for a build without embedded console keys, where operations that
need one fail. See [Builds without embedded keys](keys.md#builds-without-embedded-keys).

### shell-completions

```sh
# Usage
rom-converto shell-completions <SHELL> [-o, --out-dir DIR]
```

Generate a tab-completion script. Writes to stdout by default. Pass `--out-dir DIR` (or `-o DIR`) to write
the canonical per-shell filename inside `DIR` and print the resulting path. Supported shells
are bash, zsh, fish, powershell, and elvish, for example:

```sh
# Install bash completions
rom-converto shell-completions bash > ~/.local/share/bash-completion/completions/rom-converto
# Install zsh completions
rom-converto shell-completions zsh > "${fpath[1]}/_rom-converto"
```

### self-update

```sh
# Update the CLI
rom-converto self-update
```

If a package manager installed the CLI, `self-update` runs or prints that package manager's update command. See [Updates](install.md#updates).

A direct download checks GitHub for a newer release and replaces the current binary in place. The download is
checked against the release's `SHA256SUMS`, or the `.sha256` file next to it for releases without
one. The update is refused when the checksum file is missing, does not list the download, or the
hash differs. The release binaries have embedded keys, so on a build without them this installs
one that has them. Releases after 0.26.0 publish only `SHA256SUMS`, so a CLI older than 0.25.0
cannot update itself to them. Download the new build by hand.
