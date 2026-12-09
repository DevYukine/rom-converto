# CLI reference

Complete reference for the `rom-converto` command line tool. See the [README](../README.md)
for installation and quick-start examples, or [Formats](formats.md) for format details.

Use `rom-converto --help`, `rom-converto <command> --help`, or
`rom-converto <command> <subcommand> --help` for built-in help.

## Commands

| Command | Purpose |
|---|---|
| `ntr` | Encrypt, decrypt, and inspect Nintendo DS ROMs |
| `ctr` | Convert, decrypt, compress, and verify Nintendo 3DS ROMs; bundle members for Azahar |
| `dol` | Convert, compress, decompress, migrate, and verify GameCube disc images (ISO/GCZ/RVZ) |
| `rvl` | Convert, compress, decompress, migrate, and verify Wii disc images (ISO/WBFS/GCZ/WIA/RVZ) |
| `wup` | Bundle and decrypt Wii U titles (WUA); convert WUD and WUX disc images |
| `nx` | Compress, decompress, verify, and inspect Switch containers; merge or split uncompressed NSP/XCI; decrypt NSP/XCI to NxEmu DNSP/DXCI and firmware dumps to an NxEmu firmware DNSP; pack, unpack, and rebuild `.nup` and `.nx` archives |
| `nx2` | Pack, unpack, verify, and inspect Switch 2 `.nup` and `.nx` archives |
| `chd` | Compress, extract, and verify CD/DVD/LaserDisc images (CHD) |
| `cso` | Compress and verify PSP/PS2 ISOs (CSO/ZSO) |
| `cue` | Merge a multi-bin `.cue` into one `.bin`/`.cue` pair |
| `xbox` | Convert, extract, and inspect Original Xbox disc images (XISO) |
| `xenon` | Compress Xbox 360 images to ZAR, convert ISO to GoD, extract, verify, and inspect |
| `ps3` | Decrypt and inspect PlayStation 3 disc images |
| `psp` | Inspect and extract PSP `EBOOT.PBP` containers |
| `psx` | Convert PS1 disc images to PSP `EBOOT.PBP` files |
| `vita` | Inspect PS Vita VPK/PKG packages and extract a PKG |
| `info` | Auto-detect the console and inspect any supported ROM or disc image |
| `capabilities` | Print the supported operations and info extensions as JSON |
| `dat` | Identify, verify, and rename ROMs against the Playmatch database |
| `patch` | Apply a ROM patch to a ROM |
| `organize` | Sort a ROM library into per-console folders and convert each file to its best format |
| `hash` | Compute CRC32, SHA-1, MD5, and SHA-256 digests |
| `playlist` | Generate `.m3u` files for multi-disc sets |
| `shell-completions` | Print a tab-completion script for your shell |
| `self-update` | Replace the binary with a newer GitHub release |
| `help [COMMAND]` | Show help for the CLI or a command |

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
| `--output-template <TEMPLATE>` | Build output paths from metadata tokens. Conflicts with an explicit output |
| `-R, --recursive` | Process supported files under the input directory |
| `--max-depth <N>` | Limit recursive depth. `1` scans only the input directory. Requires `-R` unless the command is always recursive |
| `--on-conflict <POLICY>` | Choose how to handle an existing output |
| `-f, --force` | Overwrite an existing output. Conflicts with `--on-conflict` |
| `--report <FILE>` | Write a CSV, HTML, or JSON run report |

The `chd`, `cso`, `ctr`, `dol`, `rvl`, `nx`, `nx2`, and `wup` verify commands also accept `-R`
to check supported files under the input directory.
An unreadable archive counts as a failed file.

### Key files

Commands that use a key, a disc key, or a 3DS seed take a flag that names the file. The file
replaces the search. Without the flag, rom-converto searches the input's folder, the
executable's folder, the current directory, and the config folder. Names, formats, and the
full rules are in [Key files](keys.md).

| Flag | Takes | Commands |
|---|---|---|
| `--keys <FILE>` | `prod.keys` for `nx` and Switch inputs, a console key file for the rest | All `nx` commands except `unpack` and `rebuild`; `ctr` `cdn-to-cia`, `generate-cdn-ticket`, `compress`, `decrypt`, `encrypt`, `verify`, `convert`; `ntr encrypt`, `ntr decrypt`; `dol` and `rvl` `compress`, `convert`, `migrate`, `decompress`, `verify`; `rvl cdn-to-wad`; `wup compress`, `cdn-to-wua`, `decrypt`, `verify`; `psp to-iso`; `psx to-pbp`; `vita extract`; `xenon convert`; every `dat` command; `hash`; `organize`; every `info` |
| `--key <FILE>` | A disc key or a disc key list | `ps3 decrypt`, `chd compress` (PS3 `--decrypt`), `wup compress`, `wup verify`, `organize`, every `info` |
| `--seeddb <FILE>` | A 3DS `seeddb.bin` | `ctr cdn-to-cia`, `ctr compress` (with `--decrypt`), `ctr decrypt`, `ctr encrypt`, `organize`, every `info` |

`--help` on a command shows which of the three it accepts. Other commands take none, for example `ctr bundle`, `wup to-wux`, `chd extract`, `xbox extract`, and `xenon extract`. `organize` passes `--keys` to a conversion only when the file holds keys for that console, and passes `--key` and `--seeddb` to every conversion it runs. Outside `nx` and `nx2`, a readable `--keys` file that holds no keys for the command's console is ignored with a warning (once per run), and the search goes on as if no file was given. A missing, unreadable, too large, or malformed file still fails. Commands that load `prod.keys` log which file they use.

### Conflict policy

Most commands that write files take `--on-conflict <POLICY>`:

- `error` (default): refuse and stop.
- `overwrite`: replace the existing output.
- `skip`: keep the existing output and continue.
- `rename`: write to the next free numbered sibling, so `Game.chd` becomes `Game (1).chd`.
- `overwrite-invalid`: keep an existing output that verifies valid or cannot be verified; rewrite one that fails its integrity check.

`-f`, `--force` means `--on-conflict overwrite`. The two flags conflict. `wup decrypt`
cannot rename an output directory, so `rename` acts as `error`. For `cue merge`, the
policy applies to the main path and its sidecars. For CD `chd extract`, the cue and
every bin name it can write (`<name>.bin` or any `<name> (Track N).bin`) are checked
together, so any existing one occupies the slot.

`overwrite-invalid` runs the same integrity check the `verify` command does before
deciding. What it checks depends on the format:

| Command | What `overwrite-invalid` checks |
|---|---|
| `chd compress`, `cso compress` | Reads the produced file in full, about the cost of a decompression pass |
| `dol compress`, `rvl compress` | Verifies the `.rvz` against its stored SHA-1 structural hashes, fast, no group data decompressed |
| `dol convert`, `rvl convert` with RVZ output | Verifies the `.rvz` stored SHA-1 structural hashes without decompressing group data |
| `dol convert`, `rvl convert` with other output formats | No output integrity check is available, so it falls back to existence-based skip |
| `nx compress` | Decrypts every NCA section and checks the hash hierarchy; needs `prod.keys`. Falls back to existence-based skip when keys are absent |
| `chd extract`, `cso decompress`, `dol`/`rvl`/`nx decompress` | Raw output has no integrity check, so it falls back to existence-based skip |

### Dry run

`--dry-run` resolves inputs and output paths, detects formats, checks conflicts, and prints
one plan line per file. It does not write converted ROMs or rename source files. It can
still write a requested `--report` or `--debug-log`, rebuild the persistent cache with
`--rebuild-cache`, and contact services used for metadata, DAT lookup, seeds, or update
checks. Add `--no-update-check` when a fully local preview is required.

With `overwrite-invalid`, the preview reads and verifies an existing output before showing
`keep (valid)`, `rewrite (invalid)`, or `skip` when the output cannot be verified.
Recursive `ctr` batches show resolved output paths;
recursive `ctr cdn-to-cia` also shows each conflict decision.

A conversion dry run lists an archive without extracting it, with three exceptions: `chd extract`,
`nx extract`, and any run with an output template read the member to plan the output, so they
extract it to a temporary directory that is removed afterward. Verification, `hash`, and `info` have no
plan to make, so they run normally and extract under `--dry-run` too. A `dol`, `rvl`, or
`chd` `migrate` dry run reads only the header of a zip, 7z, or tar member:
`chd migrate` refuses a v5 or newer CHD and a member that is not a CHD, the others refuse
a member that is not a GCZ, WIA, or NKit image. A RAR member cannot be read partially, so
its check runs after staging and a dry run plans it. `chd verify --fix --dry-run` verifies
without rewriting the header.

### Delete sources after conversion

`--delete-source` removes each input once its output is written, so converting a library
leaves only the new files. It does not take a value. There is no config or preset key for
it: each run asks for it on the command line. `organize` keeps its own `--move` flag.

| Option | Use it to |
|---|---|
| `--delete-source` | Delete the input after its output was written |
| `--verify-after` | Delete a source only after its output passed its check. Needs `--delete-source` |

These commands accept both flags: `chd compress`, `chd migrate` (not with `--in-place`),
`cso compress` and `decompress`, `dol` and `rvl` `compress` and `decompress`, `ctr compress`
and `decompress`, `nx compress` and `decompress`, `wup compress`, `to-wux`, and `to-wud`,
`xenon compress`, `xbox convert`, and `ps3 decrypt`. Other commands reject the flags.

What counts as the source:

| Input | Deleted with it |
|---|---|
| Plain file | The file |
| `.cue` or `.gdi` | Every track it lists. A track another sheet still uses stays until the last of those sheets is converted. The whole set stays when it lists a file that is not read as whole tracks |
| Split `game_partN.wud` set | All parts, or none |
| `.wbfs` | The `.wbf1` to `.wbf9` parts beside it |
| `ps3 decrypt` `.iso` | The `.iso` and the `<name>.dkey` or `<name>.key` beside it, only when the disc's key came from that file and it holds one key. A sibling the probe rejected stays, and so do a list file such as `ps3_disc.keys`, the `--key` file, and an archive member's key when another file in the folder has the member's name. `--dry-run` lists both siblings, because a dry run resolves no key |
| `wup compress` | Every input of the bundle and the key file a disc was read with when it holds one key: its `<name>.key`, or `game.key` beside `game.wud` or `game_part1.wud`. A key stays while another `.wud` or `.wux` in that folder, or a disc in an archive there, may still read it (every disc reads its own `<name>.key`, then `game.key`). It also stays when the folder, or an archive in it, cannot be read. With `--key`, every key file stays |
| `wup to-wux`, `wup to-wud` | The image only. Key files stay, because the output is still encrypted |
| Folder (Wii U title folder, extracted Xbox or Xbox 360 tree) | The whole folder, unless the output was written inside it. A Wii U title folder stays when it holds anything the WUA does not include (see below) |
| Archive | The archive, when the conversion used every entry in it (a zip with a cue and its bins). OS junk entries do not count. Otherwise it stays. A split `name.part1.rar` goes with all its volumes. A set using the old `.rNN` volume names stays |

A source stays when:

- the file failed or was skipped;
- the output already existed, also under `--on-conflict skip` or `overwrite-invalid` when it kept a valid output;
- the file is already in the target format;
- the source is outside the input folder;
- the folder is a symlink;
- a Wii U title folder holds something the WUA does not include. For a loadiine title that is anything beside `meta`, `code` and `content`. For a NUS title it is an older `tmd.<N>`, a content file the chosen TMD does not list, or any subfolder. The run reports `kept <dir>: it holds <name>, which the output does not include`, and `--dry-run` reports the same;
- a track is reached through a linked folder, or a folder that could hold another sheet
  naming it cannot be listed;
- the folder input is the current folder or one of its parents, your home folder or a folder
  holding it, or a drive root;
- another input in the same run already wrote that output and had its source deleted (the item
  fails, so `--on-conflict overwrite` never replaces the only copy of a game).

With `--verify-after`, the source goes only after the output passed its check. Formats
without an output check (3DS, Wii U, Xbox, Xbox 360, PS3, and decompressed or extracted
outputs: `cso`, `dol`/`rvl`, and `nx decompress`) fail as unverified and keep their source.
A source that cannot be removed fails its row. The output stays.

A track is kept while any other sheet still names it. rom-converto looks for those sheets in
the track's folder and every folder above it, and in a `-R` run also in every sheet the run
collected. A sheet elsewhere that reaches the track only through a symbolic link is not seen.

After the deletion, each folder left empty, or holding only OS junk (`.DS_Store`,
`Thumbs.db`, `desktop.ini`, `._` files), is removed with its junk, walking up. The folder
you passed to `-R`, the folder of an output, and any folder that still holds another file
stay, and a warning names that file. For a single file run, only the file's own folder can go. Your home folder and the folders
directly in it (such as Downloads or Desktop) always stay.

Each deletion prints `Deleted source: <path>`. A dry run prints `Would delete <path>` for
each file and deletes nothing. A kept source prints a warning with the reason.

```sh
# Preview, then convert a PS1 folder and remove the cue/bin sets
rom-converto --dry-run chd compress -R ./ps1 --output-dir ./chd --delete-source
rom-converto chd compress -R ./ps1 --output-dir ./chd --delete-source --verify-after
```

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
`--no-cache` ignores the cache. `--rebuild-cache` deletes it first and repopulates it.

### Archive input

Every command that takes one input file can read `.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`,
and `.tgz` archives: conversion, extraction, verification, and info under `ctr`, `dol`,
`rvl`, `nx`, `nx2`, `chd`, `cso`, `wup`, `ntr`, `cue`, `ps3`, `psp`, `psx`, `vita`, `xbox`, and `xenon`,
including `nx merge`, `nx split`, `nx extract`, and `xenon convert`, plus `hash`, `info`, `dat verify`,
and `dat identify`. Commands that take a directory, such as `wup decrypt`, cannot.
`ctr cdn-to-cia`, `wup cdn-to-wua`, and `rvl cdn-to-wad` are the exceptions: they also read an archive
holding one CDN title (see [ctr](#ctr-nintendo-3ds), [wup](#wup-wii-u), and [rvl](#rvl-wii)). `ctr bundle`, `patch apply`,
`nx pack`, and `nx2 pack` require plain files or folders and do not open archives.

The first matching member in name order is extracted to a temporary directory, with a cue
or gdi sheet first and a `.md` member last. Cue and GDI track files are extracted with
their sheet. Output is named after the member and written next to the archive unless another
output path is set; directory outputs (`nx split`, `nx extract`, `xenon convert`, `ctr unbundle`) and
`nx merge` are named after the archive. An archive holding several matching members
converts only the first and logs a warning, also for the archives a recursive run keeps. Encrypted archives and plain `.gz` files are unsupported. RAR input is read
only. The temp filesystem needs room for the unpacked input. A 7z is refused when its
decoders would need more than 1536 MiB, its header exceeds 4 MiB (roughly 30,000
members), its start header is blank or points past the end of the file, or it chains more
than 4 coders. BCJ2 (multiple packed streams per block), Brotli, Deflate64, and AES
encryption are refused too, as are unsupported coder layouts. 7z members decode on
one thread, which is slower than multithreaded decoding on archives written with multithreaded LZMA2.

Recursive runs (`-R`, `info --batch`) open archives too: an archive counts as an input when
the member picked by name order carries one of the extensions the command scans, and the
report row names the archive. A member with an extension the command does not scan can win
that pick, so an archive holding `a.avi` and `b.iso` is left out of `chd compress -R`.
Archives without such a member and `.part2.rar` and later volumes of a split set are
skipped, except under `hash -R`, which hashes them as raw bytes. A conversion reports an
archive it cannot read as a skipped row with the reason. A verify run and `info --batch`
list it as a failed entry. An archive whose own name carries one of the scanned
extensions (for example `game.iso.zip`) fails as its own row in every run.
Under `hash -R` an unreadable archive is hashed as raw bytes.

A conversion leaves out an archive whose member also sits unpacked beside it, in a folder
named after the archive, or at the member's own path below it, in favor of the plain
file. This is logged but has no report row, and it also applies under
`--on-conflict rename` and `--output-template`. Verification, `hash`, and `info` keep both
the archive and its unpacked twin.

A conversion also skips an input that would write the same output as another one, with a
report row that names that input: the first one that succeeds keeps the output, and a plain
file is decided before an archive. With `--on-conflict overwrite`, an input whose output is
another input of the run waits until that input was processed before replacing it.
A walked input is only replaced by an output with the same extension (`ctr decrypt -R -f`
regenerating `game.decrypted.cia` from `game.cia`); a conversion into another format
never overwrites a walked input and is skipped. A same-extension writer whose
destination input was never read is skipped too. `ctr convert -R` over `game.3ds` and
`game.cia` skips both, since each would produce the other, and it also skips a
`game.cci` whose output is that `game.cia`. An input counts as read once its own
conversion ran, even if it failed or was skipped as already done. With `--output-dir`, the
comparison uses the mirrored output path. Other policies keep or verify an existing output
themselves. Output names compare without regard to case, but not to Unicode normalization.
`--on-conflict rename` turns both checks off, since each input gets its own name, and so
does an `--output-template`: the rendered paths are not known in advance, and a collision
between them follows `--on-conflict`.

`hash` hashes the member of an archive that holds a known image (cue and gdi sheets do not
count) and the archive bytes otherwise; `hash -R` does the same for every file it walks.
`chd verify --fix` needs a plain `.chd`: a recursive `--fix` run walks plain files only,
with or without `--dry-run`, and a single archive input is rejected. The batch disk-space
preflight counts an archive at its packed size; the per-file check before each write uses
the extracted member. `nx merge` opens each of its inputs. `playlist` and
`chd migrate --in-place -R` never open archives.

### Run reports

`--report <FILE>` is available on conversion commands, `chd extract`, `ps3 decrypt`,
`ntr encrypt` and `decrypt`, `hash`, and `dat verify`, `scan`, and `rename`. `.csv` writes
CSV, `.html` or `.htm` writes HTML, and all other extensions write JSON. Reports overwrite
the target directly and ignore `--on-conflict`.

The conversion report columns are stable and in this order: `input_path`, `output_path`,
`operation`, `status`, `input_bytes`, `output_bytes`, `ratio_pct`, `elapsed_ms`, `error`.
`status` is `ok`, `skipped`, or `failed`. `ratio_pct` is the space saved as a percent,
positive when compression shrank the file and negative when decompression expanded it, and
empty or `null` for skipped, failed, or zero-input rows. Extract rows carry zero byte
sizes since extraction writes several files.

JSON contains `files` and `totals`. CSV has one header and one row per file. HTML is
self-contained. Hash reports use `path`, digest columns, `size_bytes`, `status`,
`elapsed_ms`, and `error`.

DAT reports use: `path`, `verdict`, `game_name`, `game_id`,
`platform`, `signature_group`, `dat_version`, `match_algo`, `detail`, `size_bytes`,
`status`, `elapsed_ms`, `error`. `status` is `ok` or `failed`, separate from the finer
`verdict` (`verified`, `matched`, `hint`, `unknown`, `misnamed`, `renamed`, `skipped`,
`unsupported`, or `failed`). `unsupported` still counts as `ok`.

### Output-path templates

`--output-template <STRING>` builds each output path from tokens filled by the metadata
rom-converto already reads (the same data the `info` command shows). It turns a flat folder
of ROMs into a sorted tree in one recursive run and uses only in-tool metadata, never an
external DAT.

```
rom-converto dol compress -R roms/ --output-dir organized/ --output-template "{console}/{title}.{ext}"
```

The template is a relative path. Tokens are written as `{name}` and any other text is kept
literally, so `/` in the template creates a subdirectory. The resolved path is joined under
`--output-dir`, or the current directory when no output directory is given.

| Token | Resolves to |
|---|---|
| `{title}` | 3DS SMDH short title, GameCube banner or header name, Wii IMET or header name, Wii U meta.xml long name, Switch NACP title, Switch 1 or 2 NUP package name, Xbox XBE or Xbox 360 XEX title, cartridge and Sega disc header titles, and the PlayStation title inside a CHD or CSO. Prefers the English entry |
| `{titleId}` | 3DS title id, GameCube/Wii game id, Wii TMD title id (hex), Wii U title id (hex), Switch application id (hex), NUP program id (hex), Xbox XBE or Xbox 360 XEX title id, cartridge game or product codes, Sega disc product numbers, and the PlayStation title id inside a CHD or CSO |
| `{region}` | 3DS SMDH region, GameCube/Wii region, Wii U region list, Xbox and Xbox 360 region list, cartridge and Sega disc header regions, and the PlayStation region inside a CHD or CSO. Empty for Switch |
| `{console}` | The console name, for example `3DS`, `GameCube`, `Wii`, `WiiU`, `Switch`, `NDS`, `Xbox`, `Xbox 360`, `PS1`, `PS2`, `PS3`, `PSP`, `Vita`, `CHD`, `CSO`, or a retro system name |
| `{serial}` | 3DS product code, GameCube/Wii game id, Wii U product code, Xbox and Xbox 360 title id, cartridge game or product codes, Sega disc product numbers, and the PlayStation serial inside a CHD or CSO. Falls back to the basename otherwise |
| `{ext}` | The output extension for the operation, for example `rvz`, `iso`, `chd`, `nsz` |
| `{basename}` | The input filename without its extension |
| `{version}` | Switch title version or firmware version, NUP package version, 3DS CIA or CDN TMD version (empty for carts), Wii U title version or CDN TMD version, Wii disc version or CDN TMD version, GameCube disc version, DS ROM version, the header version of SNES, N64, Game Boy, GBA, Master System, Game Gear, Virtual Boy, WonderSwan, Lynx, Atari 7800, Saturn, and Dreamcast images, PS1/PS2 `VER`, PSP `DISC_VERSION`, PS3 and PS4 `APP_VER` (else `VERSION`), Vita `APP_VER`, PS5 content version, Xbox XBE version, Xbox and Xbox 360 XEX version |
| `{displayVersion}` | Switch NACP display version, 3DS TMD version as `major.minor.micro`, NUP display version. Otherwise the same as `{version}` |
| `{contentType}` | `Game`, `Update`, `DLC`, `Demo`, or `System` for 3DS, Wii U, NUP, PS3, PSP, Vita, PS4, and PS5. Switch also names `Delta` and its system title kinds |
| `{baseTitleId}` | The base game's title id for a Switch, 3DS, or Wii U update or DLC, else the title's own id, written like `{titleId}` |
| `{disc}` | The disc number counted from 1 for GameCube, Wii, Xbox, and Xbox 360 |
| `{contentId}` | The content id of a PlayStation `.pkg`, a Vita `.vpk`, and a PS4 or PS5 package |

`{title}`, `{titleId}`, and `{serial}` fall back to the input basename when the metadata is
missing, `{baseTitleId}` falls back to what `{titleId}` resolves to, and `{displayVersion}`
to `{version}`. In `organize`, a Switch, 3DS, or Wii U update or DLC without a title of its
own takes the title of its game, or of an update of it, from the same run. It keeps its file
name when the borrowed name would land on another output in the same run, or when the
template rejects it. Add `{titleId}` and `{version}`, or `{basename}`, to the layout so every
update and DLC keeps a name of its own across runs too. Every other token resolves to an
empty string. Each resolved path
component is sanitized for cross-platform safety: `< > : " / \ | ? *` become `_`, control
characters are stripped, trailing dots and spaces are trimmed, components are capped at 200
bytes on a UTF-8 boundary, and Windows reserved names get a trailing `_`. The template may
not escape the output root: a leading separator, a drive prefix, or any `..` component is
rejected.

`--output-template` conflicts with an explicit `OUTPUT` positional or `-o`/`--output`, and
is command-line only (not read from the config file), except `organize`, which
reads `[organize] output_template`. These commands accept it: `chd compress`, `migrate`,
`extract`, and `to-cso`; `cso compress`, `decompress`, and `to-chd`; `ctr decrypt`,
`encrypt`, `compress`, `decompress`, and `convert`; `dol` and `rvl` `compress`, `convert`,
and `decompress`; `nx compress`, `decompress`, and `decrypt`; `ntr encrypt` and `decrypt`;
`ps3 decrypt`; `psp to-iso`; `wup to-wux` and `to-wud`; `patch apply`; and `organize`.
Recursive runs apply it to each file.

### Cancellation

Pressing Ctrl-C stops the current operation cleanly. The running conversion aborts mid-file
at the next safe point, the partial output is removed, a `Cancelled` message is printed, and
the process exits with code 130. This covers every decrypt, encrypt, compress, and
decompress operation across all consoles. A pre-existing file chosen for overwrite is left
untouched, since the conversion writes to a temporary sibling and only renames it into place
once it finishes. In a batch run the file in progress is cancelled and the loop stops; files
already converted are kept. A cancelled run is reported with its own status rather than as a
failure. On Linux, macOS, and FreeBSD, SIGTERM and SIGHUP cancel the same way, and a cancelled
run exits with 128 plus the signal number: 130 for Ctrl-C, 143 for SIGTERM, 129 for SIGHUP. A
run started with `nohup` keeps ignoring SIGHUP. On Windows, Ctrl-Break and closing the console
cancel the same way and exit with 149 and 129; Windows ends the process a few seconds after
its console closes, so cleanup has that long. The run stops at its next safe point: extracting
an archive member stops within one chunk, except a RAR member, which finishes first. Further
signals change nothing. `kill -9` stops it at once, without cleanup.

Switch split and GoD conversion write multiple output files directly. Overwriting
these outputs is not atomic: failure or cancellation can remove replaced files.
Use a new output directory to retain an existing copy.

### Progress

A recursive `-R` run shows two bars: an overall one pinned on top with files done/total,
total size processed, and an ETA for the whole batch, and the per-file bar below it with
that file's throughput and remaining time. Single-file runs only show the per-file bar.

### Summaries

After `compress`, `decompress`, and `convert` operations the tool prints a closing summary
of bytes processed and space saved or expanded, for example
`12 files: 12.4 GiB -> 4.1 GiB, saved 8.3 GiB (67%) in 2m14s`. Verify and extract operations
print a file count and elapsed time instead.

GoD conversion prints a count summary rather than compression savings.

---

## ctr (Nintendo 3DS)

```
rom-converto ctr <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `cdn-to-cia <CDN_DIR> [OUTPUT]` | Convert a CDN directory or single-title archive to `.cia` |
| `generate-cdn-ticket <CDN_DIR> [OUTPUT]` | Generate a `.tik` ticket from CDN content |
| `decrypt <INPUT> [OUTPUT]` | Decrypt an encrypted ROM for emulator use |
| `encrypt <INPUT> [OUTPUT]` | Encrypt a decrypted `.cia`, `.3ds`, `.cci`, or `.cxi` |
| `compress <INPUT> [OUTPUT]` | Compress a ROM to Z3DS; with `--decrypt`, an encrypted ROM too |
| `decompress <INPUT> [OUTPUT]` | Decompress a Z3DS file back to the original ROM |
| `convert <INPUT> [OUTPUT]` | Convert between `.cia` and `.cci`/`.3ds`, direction auto-detected |
| `bundle <INPUT>... [-o OUTPUT]` | Pack ROM members into one Azahar `.bcia`/`.bcci`/`.bcxi` bundle |
| `unbundle <INPUT> [--output-dir DIR]` | Extract every member of a bundle into a directory |
| `verify <INPUT>` | Verify `.cia` legitimacy or `.3ds`/`.cci` NCCH integrity |
| `info <INPUT>` | Inspect 3DS metadata. See [info](#info) |

Format-specific flags (shared conflict, recursion, template, and report flags are covered
in [Shared behaviors](#shared-behaviors)):

| Flag | Applies to | Description |
|---|---|---|
| `--output-dir <DIR>` | `cdn-to-cia`, `decrypt`, `encrypt`, `compress`, `decompress`, `convert` | Write outputs under this directory instead of beside each input |
| `-o, --output <FILE>` | `bundle` | Output bundle file path. Defaults to `<main ROM name>.bcci`, `.bcxi`, or `.bcia` next to the main ROM |
| `--output-dir <DIR>` | `unbundle` | Directory to extract members into. Defaults to `<input name>_unbundled` next to the input |
| `-C, --cleanup` | `cdn-to-cia` | Remove original CDN files after conversion. On an archive, delete it only after the CIA was written, and only when it holds nothing but the title. Otherwise keep the archive. A multi-volume rar set is always kept |
| `-T, --ensure-ticket-exists` | `cdn-to-cia` | Generate a ticket file if one is not found. The generated key is checked against the content, and the conversion fails with a clear error when it cannot decrypt instead of writing a broken CIA. On an archive, the ticket is generated for that conversion only, and the archive is never changed |
| `-D, --decrypt` | `cdn-to-cia` | Also decrypt the CIA after creation |
| `-Z, --compress` | `cdn-to-cia` | Also compress the CIA to `.zcia` after creation. Needs `--decrypt`, because an encrypted CIA is refused |
| `-l, --level <LEVEL>` | `compress` | Zstd compression level 0..=22 (0 = library default, 22 = maximum ratio) |
| `--decrypt` | `compress` | Decrypt an encrypted ROM, then compress it. Same output as `ctr decrypt` then `ctr compress`. The decrypted copy goes into a private `.rom-converto-*` folder next to the output, so it needs free space for about one more copy of the ROM, which the free-space check counts. The folder is removed on success, error, and cancel. A ROM that is already decrypted, and `.3dsx`, compress directly with no temp file |
| `--allow-encrypted` | `compress` | Compress even if the input ROM appears encrypted. By default an encrypted ROM is refused; pass `--decrypt` or run `ctr decrypt` first. A DSiWare CIA has no NCCH, so its encryption state cannot be detected and it needs this flag, together with `--decrypt` when it is still encrypted |
| `--trim` | `convert` | End the `.3ds`/`.cci` output after the last partition instead of padding it with `0xFF` to the next cartridge size. The header keeps the full card size, so emulators and loaders still accept the file. Ignored for CIA output |
| `--delete-source` | `compress`, `decompress` | Delete the input after its output was written. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `decompress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--full` | `verify` | Also verify content hashes against the TMD (CIA only, slower). `--verify-content` is an alias |
| `--keys <FILE>` | `cdn-to-cia`, `generate-cdn-ticket`, `compress` (with `--decrypt`), `decrypt`, `encrypt`, `verify`, `convert`, `info` | `aes_keys.txt` or another console key file. See [Key files](keys.md) |
| `--seeddb <FILE>` | `cdn-to-cia`, `compress`, `decrypt`, `encrypt`, `info` | Use only this `seeddb.bin` for seeds, with no CDN fetch. Needs `--decrypt` on `compress`. See [Key files](keys.md#3ds-seeds) |

`CDN_DIR` can also be a `.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, or `.tgz` archive. It must hold exactly one 3DS CDN title, at its root or in one folder. The CIA is named after the archive without its extension, so `Game.zip` and `Game.tar.gz` both give `Game.cia`. An archive with no title or with several titles fails with an error that names it. With `-R`, `cdn-to-cia` converts every title folder and every such archive directly inside `CDN_DIR`. Deeper folders are not scanned. If a title folder and an archive would write the same output, the second one is skipped. An archive that is not a single CDN title fails on its own, and the rest of the batch still converts.

Generated tickets from `generate-cdn-ticket` use placeholder values and only work on modded
consoles and emulators. `cdn-to-cia` checks a generated ticket's key against the content and
fails with a clear error when it cannot decrypt, so supply the real ticket (cetk) for titles
whose key is not derivable. `decrypt` and `encrypt` support `.cia`, `.3ds`, `.cci`, and `.cxi`,
with the format detected automatically; every `seeddb.bin` in the search folders resolves
seeds locally, otherwise the seed is fetched from Nintendo's API. `encrypt` is the
inverse of the tool's decrypted output and rewrites CIA TMD hashes/content flags as it wraps
content with the ticket title key, so encrypted CIA bytes may differ from an original source
even when decrypting back to the same plaintext. `decrypt` sets the NoCrypto flag and clears the
fixed-key and seed flags, keeping every other NCCH flag such as ManualDisclosure. A `.3ds` or
`.cci` decrypted by this version therefore encrypts back byte for byte unless it uses seed or
fixed-key crypto. A `.cxi` does too, except for bytes past its last section, which decrypt drops.
`compress` inspects the crypto flags and refuses an input that still looks encrypted, pointing
you to `--decrypt` or `ctr decrypt`, unless you pass `--allow-encrypted`. With `--decrypt`,
cancel stops both the decrypt and the compress stage, including the initial copy of a `.3ds`
or `.cci`.
`convert` produces an unsigned CIA with a zero title key, compatible with CFW and emulators
but not installable on stock hardware.

### Bundles

`ctr bundle` packs ROM members into a single uncompressed tar archive for
[Azahar 2127.0](https://github.com/azahar-emu/azahar/releases/tag/2127.0) or later:
`.bcci` for a CCI/3DS main, `.bcxi` for a CXI main, `.bcia` when there is no main. A
bundle holds at most 50 members: one CCI/3DS or CXI ROM (or the Z3DS variants
`.zcci`/`.zcxi`) as the bootable main, plus CIA/ZCIA files such as updates, DLC, or
system titles (49 CIAs plus a main, or 50 in a `.bcia`).

Azahar boots the main ROM and simulates the bundled CIAs as installed, so a game and its
update and DLC load from one file with nothing to install, also in Azahar's libretro core.
A `.bcia` has no main; Azahar installs its CIAs in one step. A `.bcci` of Z3DS members
(`.zcci` plus `.zcia`) is the recommended way to keep a 3DS game for emulation: one
compressed file with everything in it. A real 3DS cannot load bundles, so keep the CIA or
`.3ds` for hardware. Every member must be decrypted; an encrypted member is refused, so
run `ctr decrypt` first.

Default outputs:

- Bundle: `<main ROM name>.bcci` (or `.bcxi`/`.bcia`) beside the main ROM.
- Unbundle: a `<input name>_unbundled` directory beside the input.
- An explicit `-o` (bundle) or `--output-dir` (unbundle) overrides both. A bundle `-o`
  must end in the bundle extension the member set produces (`.bcci`, `.bcxi`, or
  `.bcia`); any other output is rejected.

`ctr unbundle` writes every member under its own name into the output directory. Neither
command supports recursion, reports, output templates, or a positional output. Unbundle
rejects `rename` when its output directory already holds files, because the members
have no numbered names to move to. An existing file at the output path needs
`overwrite`, which refuses an output path that is the input itself as an invalid argument.
Unbundle refuses a bundle with more than 50 members. `overwrite-invalid`
acts as `skip` because these commands do not verify existing outputs. With `overwrite`, unbundle writes
into a non-empty directory, replacing members under their own names and leaving
unrelated files in place. `ctr info` reports the bundle kind, the primary member, and
the bundled titles, listed up to the 50-member cap.

```sh
rom-converto ctr bundle game.cci update.cia dlc.cia
rom-converto ctr bundle game.zcci update.zcia -o game.bcci
rom-converto ctr bundle update.cia dlc.cia
rom-converto ctr unbundle game.bcci --output-dir ./members
```

## dol (GameCube)

```
rom-converto dol <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [OUTPUT]` | Compress a `.iso`/`.gcm` to Dolphin's `.rvz` |
| `convert <INPUT> [OUTPUT]` | Convert ISO/GCM, RVZ, GCZ, or NKit to ISO, GCZ, or RVZ |
| `migrate <INPUT> [OUTPUT]` | Migrate a legacy `.gcz`, `.nkit.iso`, or `.nkit.gcz` to `.rvz` with an integrity check first |
| `decompress <INPUT> [OUTPUT]` | Restore RVZ, GCZ, or NKit GCZ to `.iso`. Use `convert` for NKit ISO input |
| `verify <INPUT>` | Verify a `.iso`, `.gcm`, `.rvz`, or legacy `.gcz`/NKit image (checks RVZ container hashes, or a whole-disc SHA-1 with `--full`) |
| `info <INPUT>` | Inspect GameCube disc metadata. See [info](#info) |

| Flag | Applies to | Description |
|---|---|---|
| `-o, --output <PATH>` | `convert`, `compress`, `decompress`, `migrate` | Set the output path instead of positional `OUTPUT` |
| `--format <FORMAT>` | `convert` | Target format: `iso`, `gcz`, or `rvz` (defaults to `iso`) |
| `-l, --level <LEVEL>` | `convert`, `compress`, `migrate` | RVZ Zstandard compression level, -22 through 22 (defaults to 22, Dolphin's max non-extreme) |
| `--chunk-size <BYTES>` | `convert`, `compress`, `migrate` | RVZ chunk size in bytes, power of two between 32 KiB and 2 MiB (defaults to 128 KiB) |
| `--block-size <BYTES>` | `convert` | GCZ block size in bytes, power of two between 32 KiB and 2 MiB (defaults to 128 KiB) |
| `--output-dir <DIR>` | `convert`, `compress`, `decompress` | Write derived outputs under this directory instead of beside each input |
| `--output-template <TEMPLATE>` | `convert`, `compress`, `decompress` | Build output paths from metadata tokens |
| `--on-conflict <POLICY>` | `convert`, `compress`, `decompress` | Choose how to handle existing output. See [Conflict policy](#conflict-policy) |
| `-f, --force` | `convert`, `compress`, `decompress`, `migrate` | Overwrite existing output |
| `--skip-verify` | `convert`, `decompress`, `migrate` | Skip the pre-conversion integrity pass on GCZ and NKit inputs |
| `-R, --recursive` | `convert`, `compress`, `decompress`, `migrate`, `verify` | Scan a folder for supported input files |
| `--max-depth <N>` | `convert`, `compress`, `decompress`, `verify` | Limit recursive scan depth |
| `--report <FILE>` | `convert`, `compress`, `decompress` | Write a CSV, HTML, or JSON run report |
| `--delete-source` | `compress`, `decompress` | Delete the input after its output was written. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `decompress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--full` | `verify` | Decode the whole disc and compute a whole-disc SHA-1 |
| `--keys <FILE>` | `compress`, `convert`, `migrate`, `decompress`, `verify`, `info` | Console key file for NKit Wii images. See [Key files](keys.md) |

`convert` skips a plain input already in the target format when no explicit output
or compression settings are given. Without `--format`, an explicit output extension
selects the target; otherwise the default is ISO. A conflicting `--format` and
explicit output extension is an error. Omit `OUTPUT` to derive the name beside
the input, stripping `.nkit` when restoring NKit.

`dol convert -R` scans `.iso`, `.gcm`, `.rvz`, and `.gcz`.
`dol decompress -R` scans `.rvz` and `.gcz`. Use `dol convert` for NKit ISO input.
GCZ output follows the reference block layout. NKit input is restored to a full
image; NKit output is not supported.

RVZ encoding is byte-identical to Dolphin's own encoder. Restoring WBFS or NKit
rebuilds omitted data rather than preserving the original container's bytes.

`migrate` integrity-checks the source first (GCZ block checksums, NKit whole-file CRC32),
regenerates NKit junk data, and streams the rebuilt disc straight to `.rvz` with no
temporary files. The input format is detected by content, so renamed files still work.
Unlike the other commands, `migrate` overwrites an existing output only with `-f`/`--force`
and does not take `--on-conflict`. Without `--force`, a single-file run stops on an existing
output, while a recursive run skips it and continues.

`dol verify` reads the same legacy GameCube containers as `migrate` (`.gcz`, NKit); a `.wia` holds a Wii disc image and is rejected with a pointer to `rvl verify`.

Advisory warning: `--chunk-size` above 1 MiB on `compress`, `migrate`, or RVZ `convert`
prints a warning that large chunks can stutter on weaker playback hardware, and
suggests re-encoding at 128 KiB. The Wii commands share the same RVZ pipeline and warning.

## rvl (Wii)

```
rom-converto rvl <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [OUTPUT]` | Compress a `.iso`/`.wbfs` to Dolphin's `.rvz` |
| `cdn-to-wad <CDN_DIR> [OUTPUT]` | Convert a Wii CDN directory or single-title archive to `.wad` |
| `convert <INPUT> [OUTPUT]` | Convert ISO, WBFS, RVZ, GCZ, WIA, or NKit to ISO, WBFS, GCZ, WIA, or RVZ |
| `migrate <INPUT> [OUTPUT]` | Migrate a legacy `.wia`, `.gcz`, `.nkit.iso`, or `.nkit.gcz` to `.rvz` with an integrity check first |
| `decompress <INPUT> [OUTPUT]` | Restore RVZ, GCZ, WIA, WBFS, or NKit GCZ to `.iso`, or `.wbfs` when the output name ends in `.wbfs`. Use `convert` for NKit ISO input |
| `verify <INPUT>` | Verify a `.iso`, `.wbfs`, `.rvz`, or legacy `.wia`/`.gcz`/NKit image (checks RVZ container hashes, or recomputes the Wii partition hash tree with `--full`) |
| `info <INPUT>` | Inspect Wii disc metadata. See [info](#info) |

`rvl migrate` covers `.wia` in every codec (bzip2, LZMA, LZMA2, purge, none) alongside
`.gcz` and NKit. It rebuilds the Wii hash tree and re-encrypts partitions on the fly while
converting to `.rvz`.

Flags match the `dol` commands, with these Wii additions:

| Flag | Applies to | Description |
|---|---|---|
| `--format <FORMAT>` | `convert` | Target format: `iso`, `wbfs`, `gcz`, `wia`, or `rvz` (defaults to `iso`) |
| `--compression <CODEC>` | `convert` | WIA codec: `none`, `bzip2`, `lzma`, or `lzma2` (defaults to `lzma2`) |
| `-l, --level <LEVEL>` | `convert` | RVZ Zstandard level (-22 through 22, default 22), or WIA level 0 through 9 for LZMA/LZMA2 and 1 through 9 for bzip2 (WIA defaults to 6; `none` ignores level) |
| `--skip-verify` | `convert`, `decompress`, `migrate` | Skip the integrity pass on GCZ, WIA, and NKit inputs |
| `--deep` | `migrate` | Decode every WIA group during verification instead of only the SHA-1 header chain |
| `--delete-source` | `compress`, `decompress` | Delete the input after its output was written. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `decompress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--keys <FILE>` | `compress`, `cdn-to-wad`, `convert`, `migrate`, `decompress`, `verify`, `info` | `wii.keys`, `common-key.bin`, or another console key file for the Wii common keys. See [Key files](keys.md) |
| `-o, --output <FILE>` | `cdn-to-wad` | Output `.wad` path. Defaults to the folder or archive name with `.wad` |
| `--output-dir <DIR>` | `cdn-to-wad` | Write the `.wad` into this directory under its derived name. Created if missing. Conflicts with an explicit output |
| `-R, --recursive` | `cdn-to-wad` | Convert each title folder and each title archive directly inside `CDN_DIR` to its own `.wad` |
| `-C, --cleanup` | `cdn-to-wad` | Remove the original CDN files after the `.wad` is written. A folder or archive is removed only when it holds nothing but the title. A multi-volume rar set is always kept |
| `--on-conflict <POLICY>`, `-f, --force` | `cdn-to-wad` | The [conflict policies](#conflict-policy). Without `--on-conflict`, `[rvl] on_conflict` applies, else `error` |

`rvl convert -R` scans `.iso`, `.wbfs`, `.rvz`, `.gcz`, and `.wia`.
`rvl decompress -R` scans `.rvz`, `.gcz`, `.wia`, and `.wbfs`. Use `rvl convert`
for NKit ISO input. Both commands support `-o`, output directories and templates,
conflict policies, `-f`, maximum scan depth, and reports as listed for `dol`.
WIA output is Wii-only and always uses 2 MiB chunks; `--chunk-size` applies only
to RVZ and `--block-size` only to GCZ. NKit output is not supported.

GCZ and NKit integrity checks are already exhaustive, so `--deep` applies to WIA
input only. `--full` on `rvl verify` decrypts every partition cluster and recomputes
the H0/H1/H2 hash tree. `dol` and `rvl` share one RVZ pipeline, and RVZ output is
byte-identical to Dolphin on both consoles.

`cdn-to-wad` takes a Wii CDN title folder, holding its TMD, an optional ticket, and the encrypted
contents, or a zip, 7z, tar, or rar archive holding one title. The TMD is `tmd`, `tmd.<N>`, or
`title.tmd`. The ticket is `cetk`, `cetk.<N>`, or `title.tik`. Each content is named `{id}` or
`{id}.app`, where `{id}` is the content ID in eight lowercase hex digits. When both names exist, the
bare name is used, because some tools write the decrypted content as `.app`. The `.wad` is named after
the folder or archive, without its extension, and written beside it. A folder or archive with no Wii
title, such as a Wii U or 3DS title, fails with an error that names it. With `-R`, `cdn-to-wad`
converts every title folder and every title archive directly inside `CDN_DIR`. Deeper folders are not
scanned. If a title folder and an archive would write the same output, the second one is skipped. An
archive that is not a single title fails on its own, and the rest of the batch still converts.

`cdn-to-wad` checks every content the TMD lists against its size and SHA-1 before the `.wad` is
published. A missing, short, oversized, or corrupt content fails the title with an error naming the content, and
no `.wad` is left behind.

Every title needs the Wii common key, embedded in release builds or given with `--keys`. A title
without a ticket gets its title key from the same derivation as Wii U. In a build without embedded
keys, that needs `wiiu_title_key_secret` and `wiiu_title_key_password` from a key file (see
[Key files](keys.md)). A file given with `--keys` replaces the key search, so it must hold
`wii_common_key` and both of those keys. Otherwise the command fails, and the error says the title has no ticket and no
embedded keys to derive its title key. The derived key is checked against a content hash. If it does
not decrypt the content, the error says the title has no ticket and the key derived from the title ID
does not decrypt it. Supply the `cetk` for such a title to convert it with its own ticket.

A title without a ticket gets a fakesigned ticket, and its `.wad` holds only the CA and CP
certificates, with no XS certificate. Dolphin installs that `.wad`. A console WAD manager may refuse
it.

## wup (Wii U)

```
rom-converto wup <SUBCOMMAND> ...
```

| Subcommand | Description |
|---|---|
| `compress -o <OUTPUT> <INPUTS>...` | Bundle one or more titles into a Cemu `.wua` archive |
| `cdn-to-wua <CDN_DIR> [OUTPUT]` | Convert a Wii U CDN directory or single-title archive to `.wua` |
| `decrypt -o <OUTPUT> <INPUT>` | Decrypt a NUS directory into a loadiine `meta/code/content` tree |
| `to-wux <INPUT> [OUTPUT]` | Convert a `.wud` disc image to the WUX container |
| `to-wud <INPUT> [OUTPUT]` | Decompress a WUX container back to a plain `.wud` |
| `verify <INPUT>` | Verify Wii U content SHA-1 against the TMD |
| `info <PATH>` | Inspect Wii U title metadata. See [info](#info) |

| Flag | Applies to | Description |
|---|---|---|
| `-o, --output <FILE>` | `compress` | Output `.wua` file path |
| `-o, --output <DIR>` | `decrypt` | Output directory |
| `-o, --output <FILE>` | `to-wux`, `to-wud` | Output path, defaults to the input name with the extension replaced |
| `-l, --level <LEVEL>` | `compress` | Zstd compression level 0..=22 (0 = Cemu default of 6) |
| `--key <KEYFILE>` | `compress`, `verify` | Disc key file or disc key list for `.wud`/`.wux` inputs (optional). Pass once per disc input in positional order on `compress`. See key resolution below |
| `--keys <FILE>` | `compress`, `cdn-to-wua`, `decrypt`, `verify`, `info` | `wiiu.keys`, `common.key`, or another console key file for the Wii U common key. See [Key files](keys.md) |
| `-R, --recursive` | `verify` | Verify every `.wud`/`.wux` disc under `INPUT`. NUS title directories are found among its immediate children only |
| `--max-depth <N>` | `verify` | Limit directory depth under `--recursive`. `1` = top level only |
| `--delete-source` | `compress`, `to-wux`, `to-wud` | Delete the input after its output was written. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `to-wux`, `to-wud` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `-o, --output <FILE>` | `cdn-to-wua` | Output `.wua` path. Defaults to the folder or archive name with `.wua` |
| `--output-dir <DIR>` | `cdn-to-wua` | Write the `.wua` into this directory under its derived name. Created if missing. Conflicts with an explicit output |
| `-R, --recursive` | `cdn-to-wua` | Convert each title folder and each title archive directly inside `CDN_DIR` to its own `.wua` |
| `-C, --cleanup` | `cdn-to-wua` | Remove the original CDN files after the `.wua` is written. A folder or archive is removed only when it holds nothing but the title. A multi-volume rar set is always kept |
| `--on-conflict <POLICY>`, `-f, --force` | `cdn-to-wua` | The [conflict policies](#conflict-policy). Without `--on-conflict`, `[wup] on_conflict` applies, else `error` |

`to-wux` and `to-wud` also take the common output and batch flags (`--output-dir`,
`--output-template`, `-R`, `--max-depth`, `--on-conflict`/`-f`, `--report`). They read
`[wup] on_conflict` as the fallback conflict policy. `compress` and `decrypt` take
`--on-conflict`/`-f` only. `verify` reads `.wua` and loadiine inputs too, with a structural
readability check instead of a hash check.

`wup compress` and `wup decrypt` do not take `--output-dir` or `--output-template`,
because `compress` packs many inputs into a single archive and `decrypt` writes a
directory tree. `compress` and `verify` auto-detect each input as a loadiine directory,
a NUS directory, or a disc image.

For disc images (`.wud`/`.wux`), the disc key is optional. It is resolved in order:
explicit `--key` (used alone), else a sibling `<disc>.key` or `game.key`, else `wiiu_disc.keys`
or Cemu's `keys.txt` in the search folders, else the built-in disc key database matched by the
input filename, else automatic probe of the built-in database against the disc, else an error
if none match. See [Wii U disc keys](keys.md#wii-u-disc-keys). On `compress`, pass `--key` once per disc input, in order.

`decrypt` handles both the canonical Nintendo layout (`title.tmd` + `title.tik` + `{id}.app`)
and the community layout variant (`tmd.<N>` + optional `cetk.<N>` + extensionless content files);
when no ticket is present the title key is derived from the title id.

NUS title folders take the canonical names `title.tmd`, `title.tik`, and `{id}.app`, or the
community names `tmd`, `cetk`, and `{id}`. Numbered `tmd.<N>` and `cetk.<N>` files work too. With
several numbered TMDs, the highest one is used, and its matching `cetk.<N>` is the ticket. An
`{id}` is the content ID in eight lowercase hex digits. The `{id}.h3` hash files and `title.cert`
belong to the title. `compress`, `decrypt`, `verify`, and `cdn-to-wua` all read folders this way.

`cdn-to-wua` takes a Wii U CDN title folder, holding its TMD, an optional ticket, and the encrypted
contents, or a zip, 7z, tar, or rar archive holding one title. The `.wua` is named after the folder
or archive, without its extension. A folder or archive with no Wii U title, such as a 3DS title,
fails with an error that names it. With `-R`, `cdn-to-wua` converts every title folder and every
title archive directly inside `CDN_DIR`. Deeper folders are not scanned. If a title folder and an
archive would write the same output, the second one is skipped. An archive that is not a single
title fails on its own, and the rest of the batch still converts.

Before converting, `cdn-to-wua` checks every content the TMD lists against its size and hash, so a
title reads twice. A missing, short, or corrupt content fails the title with an error naming the
content, and nothing is written or deleted. `compress` checks the sizes of a NUS folder's contents
the same way, and with `--delete-source` also their hashes, so a damaged dump is never deleted.

Without a ticket, the title key is derived from the title ID with the built-in keys, then checked
against the title's first content. In a build without embedded keys, the derivation needs the
`wiiu_title_key_secret` and `wiiu_title_key_password` keys from a key file (see
[Key files](keys.md)). Otherwise the command fails, and the error says the title has no ticket and
no embedded keys to derive its key. If the derived key does not decrypt the content, the error says
the title has no ticket and the key derived from the title ID does not decrypt it. Supply the ticket
(`title.tik` or `cetk`) for such a title.

## nx (Nintendo Switch)

```sh
rom-converto nx <SUBCOMMAND> <INPUT>
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [-o OUTPUT]` | Compress NSP to NSZ or XCI to XCZ |
| `decompress <INPUT> [-o OUTPUT]` | Restore NSZ/XCZ to NSP/XCI |
| `decrypt <INPUT> [-o OUTPUT]` | Convert an encrypted NSP/XCI to an NxEmu DNSP/DXCI |
| `decrypt-firmware <INPUT> [-o OUTPUT]` | Convert a firmware dump folder or `.zip` to the firmware DNSP NxEmu installs |
| `merge <INPUT>... [-o OUTPUT] [-R] [--output-dir DIR]` | Combine base, update, or DLC containers into one NSP or XCI. A game folder is one game; with `-R` each subfolder of a base folder is one game |
| `split <INPUT> [--output-dir DIR] [-R]` | Write one NSP per title from an NSP or XCI, or from every one under a directory |
| `extract <INPUT>... [--output-dir DIR] [--romfs] [--exefs]` | Write the RomFS and ExeFS of base games, updates, and DLC from NSP, XCI, NSZ, or XCZ inputs |
| `pack <INPUT>... --format <nup\|nx> [-o OUTPUT]` | Pack Switch 1 files, a folder, or a RAW dump into a `.nup` or `.nx`, or convert a `.nup` to `.nx` or back. See [NUP and NX](#nup-and-nx) |
| `unpack <INPUT> [--output-dir DIR]` | Write a `.nup` or `.nx` (either platform) into a RAW dump folder |
| `rebuild <INPUT>... [--output-dir DIR]` | Write the original DNSP/DXCI files from a `.nx` with native Switch 1 snapshots |
| `verify <INPUT>` | Check that the header and the start of every section of each NCA decrypt and read back, including in compressed and decrypted containers. On a `.nup` or `.nx`, check every stored file, block, and record against its hash |
| `info <INPUT>` | Inspect container metadata, including `.nup` and `.nx`. See [info](#info) |

| Flag | Applies to | Description |
|---|---|---|
| `--keys <PRODKEYS>` | all except `unpack` and `rebuild` | Use this `prod.keys` alone. Otherwise search the input's folder, the executable's folder, the current directory, the config folder, then `~/.switch/prod.keys`. `pack` needs keys only for encrypted containers (NSP, NSZ, XCI, XCZ); DNSP, DXCI, and RAW dump inputs need none. See [Key files](keys.md) |
| `-l, --level <LEVEL>` | `compress` | Zstd level 1..=22; default 18 |
| `--format <nup\|nx>` | `pack` | Archive to write. Required |
| `-l, --level <LEVEL>` | `pack` | Zstd level 1..=22; default 3 |
| `-o, --output <FILE>` | `pack` | Output path. Default: `<stem>.<format>` next to the first input, or `<folder name>.<format>` beside a folder input |
| `--mode <MODE>` | `compress` | `solid` (one zstd frame per NCA, default for NSP) or `block` (default for XCI) |
| `--block-size-exp <EXP>` | `compress` | Block size is `1 << exp` bytes; range 14..=32, default 20 (1 MiB) |
| `--output-dir <DIR>` | `compress`, `decompress`, `decrypt`, `decrypt-firmware`, `merge`, `split`, `extract`, `unpack`, `rebuild` | Choose the output directory. On `merge` it conflicts with `-o`, on `decrypt-firmware` with any output path. For one `unpack` input it is the dump folder itself, so `-f` replaces it, unless it holds a `.nup`, `.nx`, or archive (zip, 7z, tar, tgz, gz, rar) outside its `exefs/`, `romfs/`, and `program<N>/` trees, which is refused; with `-R` each input gets `<name>/` under it. `unpack` defaults to `<input stem>/` next to the input; `rebuild` to the input's folder |
| `--output-template <TEMPLATE>` | `compress`, `decompress`, `decrypt` | Build output paths from metadata tokens. See [Output-path templates](#output-path-templates) |
| `--romfs`, `--exefs` | `extract` | Extract only the RomFS or only the ExeFS. With neither flag, or both, extract both |
| `--format <nsp\|xci>` | `merge` | Default NSP. XCI output accepts NSP and XCI inputs. See [Merge and split](#merge-and-split) |
| `--on-conflict <POLICY>`, `-f, --force` | `compress`, `decompress`, `decrypt`, `decrypt-firmware`, `merge`, `split`, `extract`, `pack`, `unpack`, `rebuild` | Default `error` (`compress`, `decompress`, `decrypt`, and `decrypt-firmware` take the config's `on_conflict` first); `-f` means overwrite. The flags conflict |
| `-R, --recursive` | `compress`, `decompress`, `decrypt`, `verify`, `merge`, `split`, `unpack` | Process every container found in `INPUT` and its subdirectories. On `merge`, each subfolder of `INPUT` is one game |
| `--max-depth <N>` | `compress`, `decompress`, `decrypt`, `verify`, `merge`, `split`, `unpack` | Maximum directory depth under `--recursive`. 1 = top level only. On `merge`, depth counts from each game folder |
| `--report <FILE>` | `compress`, `decompress`, `decrypt`, `merge`, `split`, `unpack` | Write a run report. See [Run reports](#run-reports) |
| `--delete-source` | `compress`, `decompress` | Delete the input after its output was written. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `decompress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](#delete-sources-after-conversion) |

A valid `prod.keys` is required and is never modified. Merge and split accept only
uncompressed NSP/XCI inputs; decompress NSZ/XCZ first. With `-R`, `verify` decides per file
whether `prod.keys` is needed, from the file inside an archive. A zipped `.nx` or `.nup` verifies
without it. A file that needs keys and has none fails on its own, and the run goes on.

`nx decrypt` converts an encrypted NSP/XCI into the plaintext container that
[NxEmu](https://www.nxemu.com/) loads: `<name>.dnsp` from an NSP, `<name>.dxci` from an
XCI. The container layout is unchanged; every NCA is rewritten as plaintext with a
`DNCA` magic and the gamecard magic becomes `DXCI`. HFS0 hashes are refreshed, and
tickets and certificates are copied through. Title keys come from the common tickets
bundled in the container; personalized tickets carry no usable key. NCAs with sparse
layers, AES-XTS sections, or hash types other than the two NxEmu mounts (hierarchical
SHA-256 and integrity) are rejected, and NSZ/XCZ inputs must be decompressed first. An
XCI `update` partition NCA that cannot be decrypted is copied through unchanged with a
warning, since NxEmu skips update NCAs it cannot open. Output signatures are not valid,
so it loads only in NxEmu; other emulators keep using the encrypted NSP/XCI.

Already decrypted NCAs are recognised by their plaintext header: NxEmu's `DNCA` magic,
or hactool `--plaintext` output, which keeps the `NCA3` magic. `nx verify` and `nx info`
read both as they are, and `nx decrypt` turns an NSP of hactool plaintext NCAs into a
DNSP by rewriting only the headers. Compressing, merging, or splitting a decrypted
container keeps its NCAs decrypted, but that output is not a DNSP/DXCI (the names and
the gamecard magic stay as they are), so run `nx decrypt` on the encrypted original
instead.

`nx decrypt-firmware` converts a system firmware dump into the firmware package NxEmu
installs. `INPUT` is a folder or a `.zip` of the dump's `<id>.nca` and `<id>.cnmt.nca`
files, the layout firmware dump tools write. Subfolders are read, and OS junk such as
`._*` files and `__MACOSX` is skipped. The output is one `<name>.dnsp` beside the input:
`Firmware 23.0.1.zip` and the folder `Firmware 23.0.1` both give `Firmware 23.0.1.dnsp`.
It holds every NCA under its original name, rewritten as plaintext with the `DNCA` magic.
The input must hold the SystemUpdate meta (`0100000000000816`) and the version title
(`0100000000000809`), which NxEmu checks before it installs, and the run prints the
version it wrote. Each firmware release encrypts its NCAs with its own master key, so
`prod.keys` must come from that release or a newer one (firmware 23 needs
`master_key_16`). NCA names must be 32 hex digits followed by `.nca` or `.cnmt.nca`. A
missing key, a duplicate NCA name, or any other name fails the run before anything is
written. Members of a compressed `.zip` are unpacked to the temp folder first, which needs
about the firmware's size in free space, and the output volume is checked again after
that; `--skip-space-check` skips both checks. Dumps are usually stored uncompressed and
are read in place.

### Merge and split

Merge keeps the highest CNMT version for each title and content type, then deduplicates
the selected NCAs. Updates often leave out the delta fragment NCAs their CNMT lists,
since those only upgrade an older installed update. Merge skips a missing delta fragment
and copies one that is present. The update partition of a cartridge XCI (the firmware update
it carries) is left out of the output. Any other NCA the CNMT lists but the input lacks fails
the merge. NSP output includes tickets and certificates; XCI output includes
NCAs only. Other sidecars are dropped. Split always writes NSPs, named from the input
stem, title ID, version, and an update/DLC marker where applicable. It cannot restore
versions or files discarded by a merge.

Merge targets emulator use and always displays a signature warning. NSP output copies
the selected NCAs unchanged. XCI output has newly generated, unsigned gamecard headers.

`--format xci` accepts NSP inputs. An NCA that uses title-key crypto (it has a rights ID)
is converted to standard crypto: the title key comes from the common ticket inside that
NSP, goes into the NCA key area, the rights ID is cleared, and the NCA header is
re-encrypted. NCA bodies are unchanged. Tickets and certificates are not carried into the
XCI. Already decrypted NCAs are copied as they are. An NCA whose ticket is missing or
personalized fails the merge with an error naming the rights ID. Converted headers no
longer match their original signatures or the content hashes in the metadata. Emulators
load them, but the output is for emulator use only.

Merge takes three kinds of input:

| Input | Result |
|---|---|
| Files | `nx merge <INPUT>...` merges the listed files into one output |
| One game folder | `nx merge <GAME_FOLDER>` treats every NSP/XCI (or archive holding one) anywhere under the folder as an input. A folder with none is an error |
| Base folder with `-R` | `nx merge -R <BASE_DIR>` writes one output per immediate subfolder that holds at least one NSP/XCI (or archive holding one) |

With `-R`, loose files directly in `BASE_DIR` are ignored (earlier merged outputs land
there), as are subfolders with no container, linked subfolders, and the output directory
itself. A subfolder that cannot be read is reported as skipped. `-R` takes
exactly one `INPUT`, a directory. `--max-depth` needs `-R` and counts from each game
folder: 1 reads only the files directly in each game folder. The base folder itself is
always scanned one level. Keep earlier merged outputs out of a game folder; they are read
as another input, so the result stays correct but the merge reads more data.

Default outputs:

- Merge: `<first stem> (Merged).nsp` or `.xci`, beside the first input.
- Merge of a game folder: `<folder> (Merged).nsp` or `.xci`, beside the folder.
- Merge with `-R`: `<folder> (Merged).nsp` or `.xci` for each game, in `BASE_DIR` beside
  the game folders, or in `--output-dir`.
- Split: a `<stem>_split` directory beside the input.
- The configured `[nx].output_dir`, including presets, overrides those directories.
  An explicit `-o` (merge) or `--output-dir` (merge, split) takes precedence.

Split skips an NSP that holds a single title: there is nothing to split, and the
skip keeps a rerun of `nx split -R` from splitting its own outputs again. A
single-title XCI still converts to one NSP. The title count is read before anything
is staged or written, so a dry run reports the skip too; without usable `prod.keys`
the dry run plans the container instead. This early check covers plain NSP files only: an
archive is staged first, and its dry run plans a write.

Merge and split take `-R`, `--max-depth`, and `--report`. Neither supports output
templates or a positional output; merge takes `-o` or `--output-dir`, not both, and rejects
`-o` with `-R`. With `-R`,
split's `--output-dir` is the directory under which each input gets its own
`<stem>_split` directory, mirroring the scanned tree. Configured conflict policies are not
used: set `--on-conflict` or `-f` on the command.

A `merge -R` rerun finds an existing output and records it as skipped, and the batch keeps
going under the default `error` policy, as in every recursive command. `--on-conflict skip`
skips without the warning; `-f` merges again. One failing game does not stop the others; the
command exits non-zero at the end when any game failed. `--dry-run` lists one planned output
per game. Merge writes the configured `[nx].report`, like split.

`overwrite-invalid` acts as `skip` because these commands do not verify existing
outputs. Split rejects `rename` when its output directory already holds files. Its overwrite mode reuses the directory,
replacing planned NSP files while leaving unrelated files in place.

```sh
rom-converto nx merge base.nsp update.nsp dlc.nsp --keys prod.keys -o merged.nsp
rom-converto nx merge base.xci update.xci --format xci -o merged.xci
rom-converto nx merge base.xci update.nsp dlc.nsp --format xci -o merged.xci
rom-converto nx merge "./games/Super Game"
rom-converto nx merge -R ./games --format xci --output-dir ./merged --report merge.json
rom-converto nx split merged.nsp --output-dir ./titles
rom-converto nx split ./merged -R --output-dir ./titles
rom-converto nx decrypt game.nsp --keys prod.keys
rom-converto nx decrypt-firmware "Firmware 23.0.1.zip" --keys prod.keys
rom-converto nx extract base.nsp update.nsp dlc.nsp --romfs --output-dir ./out
```

### Extract

`nx extract` writes `<output dir>/<TITLE ID>/romfs` and `<output dir>/<TITLE ID>/exefs`.
`TITLE ID` is 16 uppercase hex digits. Pass a base game with its updates and DLC in any
order, as separate files, one merged container, or archives holding them. `--output-dir`
defaults to a directory named after the first input, beside it.

- An update passed with its base game patches the RomFS and supplies the ExeFS. With
  several updates for one title, the highest version wins.
- DLC has a RomFS only, in a folder named after the DLC title ID. It is skipped with a
  warning when only `--exefs` is set.
- An update without its base game extracts its ExeFS only, in the base game's folder, and
  warns that the RomFS needs the base game.
- A title without the requested section is skipped with a warning. Sparse and compressed
  sections are rejected. An XCI `update` partition is ignored.
- An NSZ or XCZ that would be read far out of order, such as a base under an update that
  reorders it, is refused once the extra decoding passes 16 times its size (at least
  4 GiB), since each backward read decodes it again. Decompress it first with
  `nx decompress`.

Each `romfs` and `exefs` directory is written to a scratch directory first and published
once every target succeeded, so a failure or Ctrl-C leaves no partial output. With the
default `error` policy, any existing non-empty target fails the run before anything is
written. `skip` and `overwrite-invalid` leave that target alone and write the rest.
`overwrite` replaces it. `rename` is rejected, as for `split`. A target directory that
holds one of the inputs is refused. The free-space check sizes the sum of all targets.

### NUP and NX

`nx pack` writes the decrypted archives described in [Formats](formats.md#nup-and-nx).
`pack` takes `.nsp`, `.nsz`, `.xci`, `.xcz`, `.dnsp`, and `.dxci` files of one game
(base, updates, DLC), one folder holding them, a Switch 1 RAW dump folder, or one `.nup`
or `.nx` to convert to the other format. A game folder is searched through its subfolders
(any names, such as `base/`, `updates/`, `dlc/`) for NSP, NSZ, XCI, XCZ, DNSP, and DXCI files, and
packs them like the files passed one by one. A folder with `exefs/` or `romfs/` at its root, or
with no container in it, is a RAW dump. Containers next to an `exefs/`, `romfs/`, or
`program<N>/` tree are refused. A RAW package folder (`base/`, `updates/<version>/`,
`dlc/<add-on id>/<version>/`) that holds files but none of those trees is refused. A folder
with only `control.nacp` and icons is fine. It needs `prod.keys` only for encrypted
containers; DNSP and DXCI files and RAW dumps need none, and a missing key file fails
only when an encrypted NCA turns up. A `.nup` packed to `nup`, or a `.nx` packed to `nx`, is rejected.

Switch 2 content given to `nx pack` fails before anything is written, with a message that
points to `nx2 pack`.

`unpack` writes the RAW dump layout: `base/`, `updates/<version>/`, and
`dlc/<add-on id>/<version>/`. It takes either platform. `-f` refuses to replace an existing folder
that holds a `.nup`, `.nx`, or archive (zip, 7z, tar, tgz, gz, rar) outside its `exefs/`,
`romfs/`, and `program<N>/` trees. A `.nx` with more than one
application is refused. A configured `[nx].output_dir` is a parent: the dump goes to
`<output_dir>/<name>`, so an overwrite never replaces the configured folder.

`rebuild` turns a `.nx` made from Switch 1 files back into the `<name>.dnsp` and
`<name>.dxci` files, byte for byte. An NSZ or XCZ source gives the DNSP or DXCI of the
decompressed NSP or XCI. A `.nx` without native snapshots and a rebuild recipe is
refused.

`verify` and `info` accept `.nup` and `.nx`. `info` shows the platform (Switch 1 or
Switch 2), titles, versions, kinds, and contents. Corruption in a stored file or block
fails `verify` with a nonzero exit code.

```sh
rom-converto nx pack game.nsp update.nsp dlc.nsp --format nx --keys prod.keys
rom-converto nx pack ./dump --format nup -o game.nup
rom-converto nx pack game.nup --format nx -o game.nx
rom-converto nx unpack game.nx --output-dir ./dump
rom-converto nx rebuild game.nx --output-dir ./out
rom-converto nx verify game.nx
```

## nx2 (Nintendo Switch 2)

```sh
rom-converto nx2 <SUBCOMMAND> <INPUT>
```

Switch 2 has no NSP or XCI here. It uses decrypted RAW dumps and the `.nup` and `.nx`
archives described in [Formats](formats.md#nup-and-nx). No `prod.keys` is needed.

| Subcommand | Description |
|---|---|
| `pack <INPUT> --format <nup\|nx> [-o OUTPUT]` | Pack a RAW dump folder into a `.nup` or `.nx`, or convert a `.nup` to `.nx` or back |
| `unpack <INPUT> [--output-dir DIR]` | Write a `.nup` or `.nx` into a RAW dump folder |
| `verify <INPUT>` | Check every stored file, block, and record against its hash |
| `info <INPUT>` | Inspect archive metadata. See [info](#info) |

| Option | Use it to |
|---|---|
| `--format <nup\|nx>` | Choose the archive to write (`pack`). Required |
| `-o, --output <FILE>` | Set the output path (`pack`). Default: `<name>.<format>` next to the input |
| `-l, --level <LEVEL>` | Set the zstd level 1..=22 (`pack`). Default 3 |
| `--output-dir <DIR>` | Choose the folder to write the dump into (`unpack`). With `-R`, each input gets `<name>/` under it. Default: `<input stem>/` next to the input |
| `--on-conflict <POLICY>`, `-f, --force` | Handle an existing output (`pack`, `unpack`). Default `error`; `-f` means overwrite. `rename` is refused for the `unpack` folder. `-f` also refuses a folder that holds a `.nup`, `.nx`, or archive outside its `exefs/`, `romfs/`, and `program<N>/` trees |
| `-R, --recursive` | Process every `.nup` and `.nx` under a directory (`unpack`, `verify`) |
| `--max-depth <N>` | Limit directory depth under `--recursive` (`unpack`, `verify`) |
| `--report <FILE>` | Write a run report (`unpack`). See [Run reports](#run-reports) |

`nx2 pack` and `nx pack` differ only in the platform they accept. `nx2 pack` refuses
Switch 1 content and names `nx pack`. With no `exefs/main.npdm` to decide, the command
family sets the platform. A Switch 2 Edition (two programs) packs to `.nx` only, and its
extra programs unpack to `program<N>/` folders. `unpack`, `verify`, and `info` accept
either platform.

```sh
rom-converto nx2 pack ./dump --format nx
rom-converto nx2 pack game.nx --format nup -o game.nup
rom-converto nx2 unpack game.nup --output-dir ./dump
rom-converto nx2 verify -R ./archives
```

## ntr (Nintendo DS)

```
rom-converto ntr <SUBCOMMAND> <INPUT> [OUTPUT]
```

`nds` still works as an alias for `ntr`.

| Subcommand | Description |
|---|---|
| `encrypt <INPUT> [OUTPUT]` | Encrypt a decrypted Nintendo DS ROM's KEY1 secure area |
| `decrypt <INPUT> [OUTPUT]` | Decrypt an encrypted Nintendo DS ROM's KEY1 secure area |
| `info <INPUT>` | Report the header fields, header CRC16, secure-area encryption state, banner titles, and 32x32 icon of a `.nds`/`.dsi` ROM |

| Flag | Applies to | Description |
|---|---|---|
| `--output-dir <DIR>` | `encrypt`, `decrypt` | Write outputs under this directory instead of beside each input |
| `--output-template <TEMPLATE>` | `encrypt`, `decrypt` | Output path template applied per file. See [Output-path templates](#output-path-templates) |
| `-R, --recursive` | `encrypt`, `decrypt` | Process every `.nds` found in `INPUT` and its subdirectories |
| `--max-depth <N>` | `encrypt`, `decrypt` | Maximum directory depth under `--recursive`. 1 = top level only |
| `--report <FILE>` | `encrypt`, `decrypt` | Write a run report. See [Run reports](#run-reports) |

Both commands take `--keys <FILE>`: `bios7.bin`, `biosnds7.rom`, `nds_blowfish.bin`, or another
console key file that holds the Blowfish table. See [Key files](keys.md).

Both commands auto-detect whether the ROM's secure area is already in the requested state
and rewrite only the first 0x800 bytes of the KEY1 secure area at offset 0x4000. A homebrew
ROM with no secure area, and a ROM already in the requested state, are skipped rather than
treated as an error. The few retail carts mastered with a nonstandard secure-area id, such as
Dragon Quest V, are recognized and keep that id through a decrypt and encrypt round trip.
DSi-enhanced carts get their KEY1 secure area processed the same way; the DSi modcrypt region
is left untouched.

## chd (CD / DVD / LaserDisc)

```
rom-converto chd <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [OUTPUT]` | Compress a `.cue`, `.gdi`, `.iso`, or `.avi` to `.chd`; CD, GD-ROM, DVD, and LaserDisc media are auto-detected |
| `migrate <INPUT> [OUTPUT]` | Rewrite a CHD v1 to v4 as v5; defaults to `<name>.v5.chd` |
| `extract <INPUT> [OUTPUT]` | Extract a `.chd` back to `.cue` plus one `.bin` per track (CD) or `.iso` (DVD); LaserDisc CHDs are not supported |
| `verify <INPUT>` | Verify SHA-1 integrity of a v5 CHD; migrate older versions first |
| `to-cso <INPUT> [OUTPUT]` | Extract a DVD-mode `.chd` straight to `.cso` (default) or `.zso`, through a temporary ISO |
| `info <INPUT>` | Inspect CHD v1 to v5 metadata and stored hashes. See [info](#info) |

| Flag | Applies to | Description |
|---|---|---|
| `--dvd` / `--cd` / `--ld` | `compress` | Override the auto-detected mode (CD mode needs a `.cue` or `.gdi` sheet, LD mode needs a `.avi`). `--cd` on a PS3 ISO is refused |
| `--hunk-size <BYTES>` | `compress`, `migrate` | DVD compression uses a multiple of 2048, defaulting to 4096 (2048 for detected PSP images). CD and GD-ROM compression always use the CD hunk size and ignore this flag. Migration inherits the source size; overrides must be a nonzero multiple of its unit size |
| `--decrypt` | `compress` | Decrypt an encrypted PS3 ISO while compressing. Needs a disc key, resolved as in [ps3](#ps3-playstation-3). Ignored for other consoles |
| `--key <FILE>` | `compress` | Disc key file or disc key list for `--decrypt`. See [Key files](keys.md) |
| `-c, --codecs <LIST>` | `compress`, `migrate` | Up to four comma-separated codecs: `zlib`, `zstd`, `lzma`, `huff`, `flac`, `cdzl`, `cdzs`, `cdlz`, `cdfl` |
| `-l, --level <LEVEL>` | `compress`, `migrate` | Compression level 1..=22. Zlib and LZMA cap at 9 |
| `--in-place` | `migrate` | Replace the source with its v5 conversion. Conflicts with explicit output paths, `--output-dir`, and `--output-template` |
| `--delete-source` | `compress`, `migrate` | Delete the input after its output was written. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `migrate` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--format <cso\|zso>` | `to-cso` | Output container: CSO for PSP/PPSSPP, ZSO for PS2 via Open PS2 Loader |
| `--block-size <BYTES>` | `to-cso` | Block size, a power of two; defaults to 2048 (16384 for 2 GiB+ inputs) |
| `--output-dir <DIR>` | `compress`, `migrate`, `extract`, `to-cso` | Write outputs under this directory instead of beside each input |
| `-p, --parent <PARENT>` | `extract`, `verify` | Specify a parent CHD for parent-child relationships |
| `--fix` | `verify` | Correct SHA-1 values in the CHD header if mismatches are found. Needs a plain `.chd`: an archive input is rejected, and `-R --fix` walks plain files only |

`compress` probes the media type from the image: a `.cue` is CD mode, an `.iso` is CD or DVD
mode depending on the detected console (a decrypted PS3 ISO is DVD mode, and RPCS3 needs a build with CHD support, PR 19459), and an `.avi` is LD mode, the `createld` equivalent.
Without `--decrypt`, a PS3 3k3y image whose regions are already decrypted (for example one written by `ps3 decrypt`) is accepted. Its watermark holds the 3k3y key data, so it is zeroed in the CHD only when a key for this disc finds no region still encrypted, or when the regions marked encrypted read as plain data. Otherwise the image is compressed as is, watermark included. A 3k3y image the key shows to be only partly decrypted is refused. An image that still holds encrypted regions needs `--decrypt`.
A `.gdi` set becomes a GD-ROM CHD: each track file is read up to its last whole sector and
the gaps between tracks, including the jump to the high-density area at LBA 45000, are stored
as zero padding, so the output matches chdman createcd 0.289 on the same `.gdi`. Other
releases can lay the gaps out differently. Data tracks may use 2352- or 2048-byte sectors.
The createcd/createdvd mixup cannot happen. LD mode always writes an avhuff-compressed CHD and
does not accept `--codecs`, `--level`, or `--hunk-size`, since the codec and per-field hunk
size are fixed by the AVI. The input must be uncompressed 4:2:2 video (YUY2, UYVY, or VYUY)
with 8- or 16-bit PCM audio; a compressed video codec such as HuffYUV is rejected, naming the
codec found. Extract report rows carry zero byte sizes since extraction writes several files.

`migrate` preserves decoded data while rebuilding the container. It supports legacy
zlib, uncompressed, and audio/video CHDs, including hard-disk images. Parent-dependent
CHDs, unsupported map entries, and files already at v5 are rejected. Audio/video
migration does not write AVHUFF, so the output may be much larger.

Migration inherits the source hunk and unit sizes. Defaults use CD codecs for 2448-byte
units and general codecs otherwise; CD-only codecs require 2448-byte units. Metadata
is copied, with two exceptions: v1/v2 disk geometry becomes `GDDD` metadata, and old
`CHTR` track entries become `CHT2` when no `CHCD` metadata is present.

Migration checks legacy map data and available hunk CRCs, but does not validate the
source's stored MD5 or SHA-1. `extract`, `verify`, and `to-cso` require v5 input.

Current CLI migration limits:

- `--in-place` always replaces the source, even with `--on-conflict skip`.
- With `-R`, use `--output-dir` to mirror the input folders elsewhere. Explicit output
  paths, `--output-template`, `--on-conflict`, and `--report` are ignored.
- Recursive runs keep going after a file fails. Existing outputs fail that item unless
  `-f` or `--in-place` is set.

```sh
rom-converto chd migrate old.chd
rom-converto chd migrate -R ./chd --output-dir ./v5 --dry-run
```

`to-cso` only accepts a DVD-mode CHD (PS2 DVD, PSP UMD); a CD-mode or LD-mode CHD has no flat
ISO for CSO/ZSO to hold, and is rejected up front. It extracts to a temporary ISO next to the
output, runs the same CSO/ZSO writer `cso compress` uses, and always removes the temporary ISO
afterward, whether the run succeeds, fails, or is cancelled.

`extract` does not support LaserDisc CHDs yet; it errors out naming the limitation rather than
writing a partial file.

For a CD-mode CHD, an explicit OUTPUT names the `.cue` with one `.bin` per track beside it.
A single track uses `<name>.bin`. Multiple tracks use `<name> (Track 1).bin`,
`<name> (Track 2).bin`, and so on, with two-digit numbers such as `(Track 01)` for
discs with 10 or more tracks. This is Redump naming. The cue lists one FILE per track.
CHD track metadata does not retain original filenames, so extraction derives them from OUTPUT.
Run `cue merge` on the result to get a single `.bin`.
A GD-ROM CHD stores the gaps between its tracks as `PAD:` frames at the end of the
preceding track. Extraction drops them, so the cue and bins do not keep the
high-density-area layout, and compressing the extracted cue again does not restore it.
A CD output with another extension or a DVD output with `.cue` or `.chd` is rejected as an invalid
argument before anything is written, including dry runs. An explicit OUTPUT with no extension
gets `.cue` (CD) or `.iso` (DVD); text after its last dot counts as the extension, so dotted
names need an explicit extension. An explicit OUTPUT that is an existing directory is rejected;
set `output_dir` (`--output-dir <DIR>`) to extract into a folder. A name built from
`--output-template` gets the mode's extension unless it already ends with it.
A target, or any bin a CD target can write, that resolves to the input file itself is
rejected as an invalid argument.

`info` on an LD-mode CHD prints an LD block (fps, field size, interlacing, audio, frame count)
decoded from the `AVAV` metadata, plus a VBI summary (CAV picture numbers, CLV timecodes,
chapters, white flags, lead-in/out) decoded from the `AVLD` metadata. Running `info` on a
LaserDisc rip's `.avi` directly prints the same container and VBI report before compression;
see [info](#info).

Advisory warning: compressing a `.cue` whose data track carries the Dreamcast IP.BIN
signature into a CD-mode CHD prints a warning, since some cores only boot Dreamcast from a
GDI-based image. Convert from the `.gdi` set instead; rom-converto compresses it directly.

## cso (PSP / PS2)

```
rom-converto cso <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [OUTPUT]` | Compress an `.iso` to `.cso` (default) or `.zso` |
| `decompress <INPUT> [OUTPUT]` | Restore the original `.iso` from a `.cso`/`.zso`/`.dax` |
| `verify <INPUT>` | Validate the container structure; `--full` decodes every block |
| `to-chd <INPUT> [OUTPUT]` | Compress a `.cso`/`.zso`/`.dax` straight to `.chd`, through a temporary ISO |
| `info <INPUT>` | Inspect CSO/ZSO/DAX metadata. See [info](#info) |

| Flag | Applies to | Description |
|---|---|---|
| `--format <cso\|zso>` | `compress` | Output container: CSO for PSP/PPSSPP, ZSO for PS2 via Open PS2 Loader |
| `--block-size <BYTES>` | `compress` | Block size, a power of two; defaults to 2048 (16384 for 2 GiB+ inputs) |
| `--dvd` / `--cd` | `to-chd` | Override the auto-detected mode of the decoded ISO (CD mode needs a cue sheet) |
| `--hunk-size <BYTES>` | `to-chd` | DVD hunk size, a multiple of 2048; defaults to 4096, or 2048 for detected PSP images |
| `-c, --codecs <LIST>` | `to-chd` | Up to four comma-separated CHD codecs. Uses the same values and defaults as `chd compress` |
| `-l, --level <LEVEL>` | `to-chd` | Compression level 1..=22. Zlib and LZMA cap at 9 |
| `--output-dir <DIR>` | `compress`, `decompress`, `to-chd` | Write outputs under this directory instead of beside each input |
| `--full` | `verify` | Decode every block instead of only checking the index |
| `--delete-source` | `compress`, `decompress` | Delete the input after its output was written. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `decompress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](#delete-sources-after-conversion) |

Defaults are maxcso-compatible: 2 KiB blocks (16 KiB for 2 GiB+ inputs), automatic index
shift for large images, and a per-block store-raw fallback.

`to-chd` decodes to a temporary ISO next to the output, then runs the same disc-to-CHD
writer `chd compress` uses (so any embedded GAME/NAME tags match a direct build), and always
removes the temporary ISO afterward, whether the run succeeds, fails, or is cancelled.

`decompress`, `verify`, `to-chd`, and `info` also accept legacy `.dax` (PSP) input; the
container is detected by its magic, not its extension. DAX is decode-only, so `compress`
still writes CSO or ZSO only.

## cue (CD)

```
rom-converto cue <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `merge <INPUT_CUE> <OUTPUT_CUE>` | Merge a multi-bin `.cue` into a single `.bin` + `.cue` pair |
| `to-iso <INPUT> [OUTPUT]` | Convert a `.cue`/`.bin` disc image's data track to a plain `.iso` |
| `to-cso <INPUT> [OUTPUT]` | Convert a `.cue`/`.bin` disc image's data track straight to `.cso`/`.zso` |

| Flag | Applies to | Description |
|---|---|---|
| `--output-dir <DIR>` | `to-iso`, `to-cso` | Write outputs under this directory instead of beside each input |
| `--format <cso\|zso>` | `to-cso` | Output container: CSO for PSP/PPSSPP, ZSO for PS2 via Open PS2 Loader (default `zso`) |
| `-R, --recursive` | `to-iso`, `to-cso` | Convert every `.cue` found in `INPUT` and its subdirectories |
| `--max-depth <N>` | `to-iso`, `to-cso` | Maximum directory depth under `--recursive`. 1 = top level only |

`merge` combines one `.bin` per track (for emulators that cannot load split images) into a
single `.bin` named after the output `.cue`. It takes `--on-conflict` (and `-f`) only; the
`.bin` sidecar follows the renamed `.cue`.

`to-iso` extracts the first track, which must be a MODE1/MODE2 data track, to 2048-byte ISO
sectors; any audio tracks are skipped. `to-cso` extracts the data track to a temporary ISO,
compresses it, and always removes the temporary ISO afterward. Mode 2 Form 2 sectors
(PlayStation XA audio and video) keep only their first 2048 bytes, so those streams break in
the output, and the command warns with the number of sectors that lost data. Keep the
`.cue`/`.bin`, or compress a 2352-byte image with `chd compress`, to keep them.

## ps3 (PlayStation 3)

```
rom-converto ps3 <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `decrypt <INPUT> [OUTPUT]` | Decrypt an encrypted PS3 ISO into a plain ISO |
| `info <INPUT>` | Inspect PS3 disc metadata. See [info](#info) |

| Flag | Applies to | Description |
|---|---|---|
| `--key <FILE>` | `decrypt` | Disc key file (`.dkey`, `.key`) or disc key list. Optional, see key resolution below. Works with `--recursive` |
| `--skip-probe` | `decrypt` | Skip the encryption and key verification probe (use if a correct key is rejected). Not allowed with `--delete-source`, or with `--recursive` and `--key`. With a `--key` file, the one unlabeled key in it is used for the disc |
| `--output-dir <DIR>` | `decrypt` | Write outputs under this directory instead of beside each input |
| `--output-template <TEMPLATE>` | `decrypt` | Output path template applied per file. See [Output-path templates](#output-path-templates) |
| `-R, --recursive` | `decrypt` | Decrypt every `.iso` found in `INPUT` and its subdirectories |
| `--max-depth <N>` | `decrypt` | Maximum directory depth under `--recursive`. 1 = top level only |
| `--report <FILE>` | `decrypt` | Write a run report. See [Run reports](#run-reports) |
| `--delete-source` | `decrypt` | Delete the input after its output was written. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--verify-after` | `decrypt` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](#delete-sources-after-conversion) |

The disc alternates plain and encrypted sector regions; encrypted regions are AES-128-CBC
decrypted with the per-disc data key. Output covers the region table's sector span, so
trailing padding past it is not copied.

The data key is resolved in order: explicit `--key` (used alone), else a sibling `<input>.dkey`
or `<input>.key`, else `ps3_disc.keys` in the search folders, else the built-in disc key
database looked up by the disc's title ID. A list file is matched by label first, and the
sector probe picks the key. See [PS3 disc keys](keys.md#ps3-disc-keys).

`--delete-source` removes the `<name>.dkey` or `<name>.key` only when the disc's key came from that file and it holds one key. See [Delete sources after conversion](#delete-sources-after-conversion).

`info --save-icon <DIR>` writes the `ICON0.PNG` icon as `<title_id>.png`; no key is needed
to read it.

## xbox (Original Xbox)

```
rom-converto xbox <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `convert <INPUT> [OUTPUT]` | Convert a full disc image or a game directory to a trimmed `.xiso` |
| `extract <INPUT> <OUTPUT_DIR>` | Extract a `.xiso` or full disc image to files |
| `info <INPUT>` | Inspect Xbox disc layout. See [info](#info) |

| Flag | Applies to | Description |
|---|---|---|
| `-o, --output <FILE>` | `convert` | Output file path |
| `--no-media-patch` | `convert` | Skip XBE media patching, which runs by default |
| `--delete-source` | `convert` | Delete the input after its output was written. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--verify-after` | `convert` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](#delete-sources-after-conversion) |

`convert` accepts a full disc image (`.iso`) or an extracted game directory, and rebuilds the
disc layout so video-partition padding is removed. Takes `-f`/`--force` to overwrite an existing
output. There is no `--on-conflict`. Output works in xemu and on modded consoles.

`info` prints layout details: XGD1, XGD2, XGD3, or trimmed, plus file counts and sizes. When
a root `default.xbe` is present, it also prints the XBE title metadata (title ID, name,
version, disc number, region, allowed media, ratings). A root `default.xex` (a 360 XDVDFS
disc routed here) prints XEX title metadata instead. `--save-icon <DIR>` writes the XBE title
image as `<title_id_hex>.png`, falling back to the XEX icon when only a `default.xex` is
present.

## xenon (Xbox 360)

```sh
rom-converto xenon <SUBCOMMAND> <INPUT>
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [OUTPUT]` | Pack a disc ISO or extracted game folder into ZAR |
| `convert <INPUT> [OUTPUT_DIR]` | Convert a disc ISO, or every disc ISO under a directory with `-R`, to an unsigned Games on Demand install tree |
| `extract <INPUT> <OUTPUT_DIR>` | Extract ZAR files |
| `verify <INPUT>` | Verify a ZAR archive |
| `info <INPUT>` | Inspect Xbox 360 disc or archive metadata. See [info](#info) |

`convert` takes `--keys <FILE>` (`xbox360.keys` or another console key file). See [Key files](keys.md).

`compress` writes ZAR directly from the disc without extracting it first, using zstd
across CPU cores. The archive puts `default.xex` at its root for Xenia Canary.

| Flag | Description |
|---|---|
| `--delete-source` | Delete the input after its output was written. See [Delete sources after conversion](#delete-sources-after-conversion) |
| `--verify-after` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](#delete-sources-after-conversion) |

`info` reads title ID, name, version, disc number, region, allowed media, and the icon
from `default.xex` when present. `--save-icon <DIR>` saves the icon as `<title_id_hex>.png`.

### Convert to GoD

| Flag | Description |
|---|---|
| `--title <NAME>` | Override the display title read from `default.xex`. Conflicts with `-R` |
| `--output-dir <DIR>` | Write each `<stem>_god` tree under this directory, mirroring the scanned tree with `-R`. Without `-R` it behaves like the positional `OUTPUT_DIR` |
| `-R, --recursive` | Convert every `.iso` found in `INPUT` and its subdirectories. Conflicts with the positional `OUTPUT_DIR` |
| `--max-depth <N>` | Maximum directory depth under `--recursive`. 1 = top level only |
| `--report <FILE>` | Write a run report. See [Run reports](#run-reports) |
| `--on-conflict <POLICY>` | Choose how to handle an existing output directory |
| `-f, --force` | Overwrite; conflicts with `--on-conflict` |

`convert` requires a disc ISO with a root `default.xex`, as a plain file or inside an
archive; extracted folders are not accepted by the CLI. There is no `-o`, output-template,
or GoD verification option. No key file is required. The default output is `<stem>_god`
beside the input, one tree per input under `-R`.

The output has a header at `<TITLEID>/00007000/<MEDIAID>` and parts under
`<MEDIAID>.data/DataNNNN`. It trims unused disc data and adds hashes, without compression.
The header is unsigned and intended for modified consoles.

An existing non-empty directory fails by default. `skip` and `overwrite-invalid`
skip existing directories because GoD has no integrity probe. CLI `rename` is
unsupported. Overwrite replaces the matching title/media files, preserving other
titles in the tree. The run refuses to write when the `<TITLEID>` or `00007000`
folder in the output tree is a symlink.

```sh
rom-converto xenon convert game.iso
rom-converto xenon convert game.iso ./god --title "Game title" --dry-run
rom-converto xenon convert ./isos -R --output-dir ./god
```

## psp (PSP EBOOT.PBP)

```
rom-converto psp info <INPUT> [--json] [--save-icon DIR]
rom-converto psp extract <INPUT> <OUTPUT_DIR>
rom-converto psp to-iso <INPUT> [OUTPUT] [--output-template TEMPLATE]
```

`psp to-iso` takes `--keys <FILE>` (`psp.keys` or another console key file). See
[Key files](keys.md).

`info` on an `EBOOT.PBP` reports the `PARAM.SFO` fields, the embedded icon, the segment
layout, and what `DATA.PSAR` holds (`NPUMDIMG` is an encrypted PSN image). `extract` writes
each present segment (`PARAM.SFO`, `ICON0.PNG`, ..., `DATA.PSAR`) into `OUTPUT_DIR` under
its standard name; `DATA.PSAR` is written as stored, so it stays encrypted for an
`NPUMDIMG` image. `to-iso` decrypts an `NPUMDIMG` EBOOT into a plain ISO, and also accepts
a PSN `.pkg` directly, reading the EBOOT out of the decrypted package. `OUTPUT` defaults to
`<INPUT>.iso`; `--output-template` takes the same tokens as the other commands.

## psx (PS1 to PSP EBOOT)

```
rom-converto psx to-pbp <INPUT> [OUTPUT] [--compression deflate|stored] [--title TITLE]
                        [--disc-id ID] [--splash IMAGE] [--icon0 IMAGE] [--pic1 IMAGE]
```

`to-pbp` takes `--keys <FILE>` (`psp.keys` or another console key file). See [Key files](keys.md).

`to-pbp` builds the `EBOOT.PBP` that the PSP's built-in PS1 emulator runs on custom
firmware. `INPUT` is a `.cue` with raw 2352-byte sectors, a CD-mode `.chd`, or an `.m3u`
playlist of either. A playlist entry is relative to the playlist's folder (`..` included) or
an absolute path. A cue or CHD may sit inside an archive; a playlist may not, since only
one member and a cue sheet's tracks are extracted from an archive. It writes one game folder per EBOOT, named after the disc ID, into
the folder `OUTPUT` (default `<INPUT>_psp` next to the input). Copy those folders into `PSP/GAME`
on the Memory Stick, or pass `PSP/GAME` as `OUTPUT` to write there directly.
An `OUTPUT` ending in `.pbp` that is not a folder is written as that one file instead, for
a tool that places the EBOOT itself; the PSP only runs it as `EBOOT.PBP` in a folder of
its own. A set that needs one EBOOT per disc is refused for an output file.
`--on-conflict` applies to this game's EBOOTs, not to the folder, so other games in it are
never a conflict: `skip` keeps the game's existing EBOOT, `error` refuses it, and `overwrite`
replaces it. `overwrite-invalid` acts as `skip`, since an EBOOT is not verified. The folder is never emptied.

| Option | Description |
|---|---|
| `--compression <deflate\|stored>` | `deflate` (default) writes a smaller EBOOT. `stored` keeps every sector unchanged, so the EBOOT is about the size of the disc image |
| `--title <TITLE>` | Name the XMB shows. Defaults to the input file name without its extensions |
| `--disc-id <ID>` | Disc ID such as `SLUS-99999`, for a disc whose `SYSTEM.CNF` names none. It also overrides the one `SYSTEM.CNF` names |
| `--splash <IMAGE>` | Image shown while the game starts (480x272), in place of the built-in one |
| `--icon0 <IMAGE>` | XMB icon (144x80), such as the game's cover |
| `--pic1 <IMAGE>` | XMB background (480x272) |
| `--on-conflict`, `-f`, `--report` | As for the other commands, except that `rename` is rejected |

The images may be PNG or JPEG files up to 8192 pixels on a side. A PNG already at the listed
size and under 1 MiB is kept as it is; any other image is scaled to fit, keeping its aspect ratio, and centred: on a
transparent icon, or on black for the two full-screen images.

A playlist of 2 to 5 discs becomes one EBOOT with **Switch Discs** in the HOME menu when
the discs fit in 4 GiB and the build has embedded keys. Otherwise every disc
becomes its own EBOOT, titled `<TITLE> (Disc N)`, all carrying disc 1's ID, so they share
one memory card: save before a disc change, quit, and start the next disc's EBOOT; the
command warns when it falls back to this. If any disc fails, none of the set's EBOOTs is
written, existing ones stay as they were, and a folder the run created is removed again. An
empty `EBOOT.PBP`, which a run killed while publishing can leave, counts as missing and is
replaced. A CHD is extracted to a private folder in the
system temp folder (`TMPDIR`) first and removed afterwards; the run stops before extracting
when that disk lacks the room. The disc IDs, `--disc-id`, the images and each CHD's tracks
are all checked before any CHD is extracted.

Only the sectors are converted. Subchannel data, such as the LibCrypt `.sbi` files some
PAL discs need, is not read, so a game that checks for LibCrypt may fail after it boots. A LibCrypt PAL set split into one EBOOT per disc boots discs 2 and up under disc 1's ID, which older custom firmware uses to pick the LibCrypt key.

```sh
rom-converto psx to-pbp game.cue
rom-converto psx to-pbp game.chd /Volumes/PSP/PSP/GAME
rom-converto psx to-pbp game.m3u --title "Game title"
rom-converto psx to-pbp game.chd game.pbp
```

## vita (PS Vita)

```
rom-converto vita info <INPUT> [--json] [--save-icon DIR]
rom-converto vita extract <INPUT> <OUTPUT_DIR>
```

`extract` takes `--keys <FILE>` (`vita.keys` or another console key file). See
[Key files](keys.md).

`info` reads a `.vpk` (title, title ID, content ID, category, item counts, bubble icon) or
a PSN `.pkg`; `.pkg` coverage including the PSP and PS3 variants is described under
[info](#info). `extract` decrypts a PKG with its embedded key index and writes every file
item into `OUTPUT_DIR`, keeping the paths from the item table. Vita file items stay
PFS-encrypted as stored; the package structure and plaintext items extract as-is.

## dat

```
rom-converto dat <SUBCOMMAND> ...
```

| Subcommand | Description |
|---|---|
| `verify <INPUT>` | Verify a ROM's decoded content hashes against the Playmatch database |
| `scan <DIR>` | Batch-identify a library and summarize matched, misnamed, and unknown files |
| `rename <INPUT>` | Rename ROMs to their canonical database names |
| `identify <INPUT>` | Look up one file and print everything the database knows about it |
| `fixdat <DIR> -o <FILE>` | Build a Logiqx fixdat of the database entries missing from a local library |

Format-specific flags (shared conflict and report flags are covered in
[Shared behaviors](#shared-behaviors)):

| Flag | Applies to | Description |
|---|---|---|
| `--algo <ALGOS>` | `verify`, `identify` | Comma-separated digests: `crc32`, `sha1`, `md5`, `sha256`. Default `crc32,sha1` |
| `--algo <ALGOS>` | `scan` | Same values. Default `crc32`: size plus CRC32 identifies almost everything, so scans stay fast; raise it when a match needs a stronger digest |
| `--input-checksum-min <ALGO>` | `verify`, `identify` | Checksum tier always computed before consulting Playmatch: `crc32`, `md5`, `sha1`, or `sha256`. Default `crc32` |
| `--input-checksum-max <ALGO>` | `verify`, `identify` | Ceiling on how far escalation may go past the floor tier. Default `sha256` |
| `-R`, `--recursive` | `verify`, `rename` | Process every file under INPUT, descending into subdirectories |
| `--max-depth <N>` | `verify`, `scan`, `rename`, `fixdat` | Limit recursion depth. `1` = top level only. On `verify` and `rename` requires `-R`; `scan` and `fixdat` always walk the whole directory |
| `--report <FILE>` | `verify`, `scan`, `rename` | Write a run report. See [Run reports](#run-reports) |
| `--quick` | `verify`, `scan` | Trust a zip's own CRC32 for an eligible cartridge image instead of extracting and hashing it. Falls back automatically when the archive checksum alone does not verify |
| `--api-base <URL>` | all | Playmatch API base URL for this run. Defaults to the public instance |
| `--keys <FILE>` | `verify`, `scan`, `rename`, `identify`, `fixdat` | Console key file for images that need one, such as NKit Wii images. See [Key files](keys.md) |
| `-o, --output <FILE>` | `fixdat` | Path for the generated Logiqx fixdat. Required |
| `--platform <NAME>` | `fixdat` | Select the source DAT by platform name. Required unless `--dat-id` is given |
| `--dat-id <UUID>` | `fixdat` | Select the source DAT by exact id, skipping the platform lookup |
| `--dat-name <NAME>` | `fixdat` | Narrow the candidate DATs by name substring. Requires `--platform` |
| `--subset <SUBSET>` | `fixdat` | Narrow the candidate DATs by subset. Requires `--platform` |

Every file is hashed on its decoded inner stream, not the compressed container bytes, so a
`.chd`, `.rvz`, `.wbfs`, `.cso`, `.zso`, `.gcz`, `.wia`, NKit, or Z3DS file verifies the same
as the raw ROM or disc image it holds. GCZ, WIA, and NKit containers are detected by content,
so a renamed file still verifies correctly. Multi-track discs check every track. `.nsz` and
`.xcz` have no inner hasher and are reported as `unsupported` while the run continues.

In a recursive walk, each `.cue` or `.gdi` sheet is grouped with the track files it lists, and
those tracks are hashed; `verify` and `scan` do not hash the sheet itself. A `.cue` file
passed directly is rejected; a `.gdi` file passed directly is hashed by its own bytes, so it
verifies against DATs that list the sheet. `fixdat` records a set's sheet digest beside its
track digests for both formats, so DATs that list either the sheet or the tracks match, and a
set with an unreadable track still records the files that are there. In a recursive walk,
`rename` leaves a sheet's set untouched so its file references stay consistent; a `.gdi` file
passed directly can be renamed on a hash match.

Advisory warning: `verify` and `scan` print a warning once per run when any file reports
`unsupported`, explaining that compressed Switch containers (`.nsz`, `.xcz`) need
`nx decompress` first, which needs a `prod.keys` file.

`verify` treats a filename-and-size match as a hint and reports it as not verified, while
`identify` shows the same match as a weak result so a near-miss is still informative.
`rename` renames only on a hash-verified match; a hint never renames a file. The target
name is the game's canonical file name when the match resolves to exactly one database
file entry with the same extension as the local file, and the game name otherwise. `scan`
is always recursive over its directory, and it and `rename` hash with `crc32` and `sha1`,
while `fixdat` indexes the local library with all four digests. `--algo` widens the digest
set on `verify` and `identify` only.

`verify` and `identify` compute `--input-checksum-min` first (`crc32` by default) and only
compute the rest of `--algo`'s digest set if that floor tier alone does not resolve a
verified match, up to `--input-checksum-max`. This is skipped for compressed containers
(`.chd`, `.rvz`, `.wbfs`, `.cso`, `.zso`, GCZ, WIA, NKit, Z3DS): their decode already
dominates cost, so all requested digests are computed together in the one pass instead of
risking a second decode. Raw files and cue-set `.bin` tracks benefit the most, since a
confident crc32 match skips the extra digests entirely. The hash cache remembers whichever
tier was last computed, so escalation happens at most once per file across a run.
`--algo` may not request a digest stronger than `--input-checksum-max`; that combination
is rejected at startup instead of silently skipping the digest.

`fixdat` needs either `--platform` or `--dat-id` to pick a source DAT; `--dat-name` and
`--subset` narrow an ambiguous platform match, and more than one remaining candidate stops
the run with each candidate listed. `--api-base` points every subcommand at a different
Playmatch instance and defaults to the public one at
`https://playmatch.retrorealm.dev/api/v2`.

## patch

```
rom-converto patch apply <ROM> <PATCH> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `apply <ROM> <PATCH> [OUTPUT]` | Apply one patch file to one ROM and write the patched copy |

`apply` takes the shared output and conflict flags (`-o/--output`, `--output-dir`,
`--output-template`, `--on-conflict`, `-f/--force`; see
[Common output and batch flags](#common-output-and-batch-flags)). It has no `-R`.

Supported patches are `.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`,
and `.vcdiff` / `.xdelta` / `.xdelta3` / `.xd3` (VCDIFF). Format detection uses the extension and magic.
xdelta3 patches with LZMA (its default) or DJW secondary compression apply; FGK is not
supported. When an xdelta3 patch carries BLAKE3 digests of its source and output, the
source is checked before patching and the output after, and a mismatch fails and writes
nothing.

The default output is `<patch stem>.<ROM extension>` beside the ROM. Dots in the patch
stem stay unchanged, so `Hack v1.2.bps` applied to `Game.sfc` produces `Hack v1.2.sfc`.
If that name equals the ROM's file name (ignoring case), the output becomes
`<patch stem> (patched).<ROM extension>`. A ROM with no extension produces the bare
patch stem. `--output-template` tokens describe the source ROM, so `{basename}` is the
ROM's name: pair a template with a different `--output-dir`, because a name that lands
on the ROM itself is refused.

BPS and UPS verify the source CRC32 before writing and the target CRC32 after.
`.rup` verifies the source and target MD5. APS and PPF 2.0 check the source size, and
N64 APS also checks the cartridge id. IPS has no source check. The output is written
through a temporary sibling and renamed into place.

The command reads plain files only. An archive is rejected; extract the ROM first.
It never writes over the ROM or the patch. `--dry-run` opens the patch (checking its
format and, for BPS and UPS, its checksum) and prints the planned output without
writing it.

```sh
rom-converto patch apply game.sfc hack.ips
rom-converto patch apply game.sfc hack.bps patched.sfc
```

## organize

```sh
rom-converto organize <INPUT> --output-dir <DIR> [--output-template <TEMPLATE>] [--dat]
rom-converto organize <INPUT> --output-dir <DIR> [--move] [--playlists] [--multi-disc-dirs] [--max-depth N]
rom-converto organize <INPUT> --output-dir <DIR> [--on-conflict POLICY | -f] [--report FILE]
rom-converto organize <INPUT> --output-dir <DIR> [--keys FILE] [--key FILE] [--seeddb FILE] [--allow-encrypted] [--bundle] [--no-trim] [--no-migrate] [--no-decrypt] [--no-compress] [--api-base URL]
rom-converto organize <INPUT> --output-dir <DIR> [--dat] [--single] [--prefer-region USA,EUR,JPN] [--dir-letter] [--clean]
```

Scans the INPUT library folder and sorts every recognized file into a per-console
folder under `--output-dir`, converting each file to the best archival format for
its console. A `.cue` file and the `.bin` tracks it lists are one item, and zip,
7z, tar, and rar archives are read transparently: the image inside is converted,
while the archive itself is what the row reports. Only the first member, by
name, with a supported extension is organized per archive; any other
members stay in the archive, and with `--move` such an archive keeps its source.
An archive holding one 3DS, Wii U, or Wii CDN title is the exception (see [3DS CDN dumps](#3ds-cdn-dumps),
[Wii U CDN dumps](#wii-u-cdn-dumps), and [Wii CDN dumps](#wii-cdn-dumps)).
Detection needs the member, so
a dry run extracts each archive to the temp directory just like the real run.
Files whose console or target cannot be determined, including archives without a
recognizable member, are skipped, so one odd file never fails the run.

Every toggle a config file can set takes an explicit value: the bare flag
means true and `--flag=false` means false, overriding `[organize]` in the
config file. List flags take an empty value (`--filter-language=`,
`--clean-exclude=`) as an explicit empty list; `--prefer-revision any` is the
explicit no-preference. With `--dat`, a file that matches the DAT only once its
header is removed is written headerless even when `--remove-headers=none`. An item whose planned output
path is its own source file is skipped as already in place and left untouched, also when the two paths
spell the same file differently: a symlinked folder, a bind mount, or a letter-case or Unicode
normalization variant on a case-insensitive volume. Union filesystems (mergerfs, or Unraid's
`/mnt/user` against `/mnt/diskN`) show the same file on a different device, so those spellings are not
detected: give INPUT and `--output-dir` the same spelling there. `--move` never deletes a source that is
also one of its outputs.

| Flag | Description |
|---|---|
| `--output-dir <DIR>` | Root of the organized library. Required unless the config file or a preset supplies `organize.output_dir` |
| `--output-template <TEMPLATE>` | Layout inside `--output-dir`, with the same tokens as `--output-template` elsewhere. Defaults to `{console}/{basename}.{ext}` |
| `--dat` | Rename files to their No-Intro/Redump names using the Playmatch DAT service (online) |
| `--move` | Delete each source after it was organized successfully. Skipped and failed files keep their sources. Sources also kept: an archive that holds more than one entry (only single-entry archives and archives whose entries all belong to one 3DS, Wii U, or Wii CDN title are released, so sidecars survive), a run with `--patch-only` (the unpatched original always stays), with `--verify-after` a conversion whose format has no output check, and under `--on-conflict overwrite-invalid` an existing output that cannot be verified. The release exception: under `--on-conflict overwrite-invalid`, an existing archive, copy, or hardlink (never a symlink) that was checked and verified valid counts as organized and its source is deleted. A conversion never deletes its source when the output already existed: its check only proves the container is self-consistent, not that this source produced it |
| `--playlists` | Write `.m3u` playlists for multi-disc sets in the output folders. The playlists this run derives (one per multi-disc set, named after the set's base title) are derived data: planned before cleaning, so they are kept and never cleaned, and rewritten after cleaning only when their contents changed (with a `rewrote playlist that differed` row detail) regardless of `--on-conflict`; a playlist whose contents did not change is reported as already current, and one whose disc set was cleaned away is removed with it. An existing `.m3u` whose own location is under INPUT (including through a symlinked output folder) is never deleted, and is rewritten only when it is the tool's own output for the discs it lists (bare disc-file names of the playlist's title in planner order); anything else (comments, reordering, foreign lines) is kept with a `playlist is under the input directory` skip row, and a read-only `.m3u` is refused with a warning. Any other `.m3u` in a cleaned folder is deleted like any stale file unless `--clean-exclude` protects it, and a symlinked `.m3u` is never written through. A dry run lists playlists only for disc folders that already exist on disk and never writes them |
| `--max-depth <N>` | Limit the library scan depth. `1` = top level only. Omit for unlimited |
| `--on-conflict <POLICY>`, `-f` | What to do when an output already exists. See [Conflict policy](#conflict-policy) |
| `--report <FILE>` | Write a run report. See [Run reports](#run-reports) |
| `--keys <FILE>` | `prod.keys` or any console key file. Used as `prod.keys` when it holds a Switch key, else `prod.keys` is searched. A conversion of another console gets the file only when it holds keys for that console. See [Key files](keys.md) |
| `--key <FILE>` | Disc key file or disc key list for every PS3 and Wii U disc in the run. Each disc takes the key from it that decrypts it. See [Key files](keys.md) |
| `--seeddb <FILE>` | Use only this `seeddb.bin` for 3DS seeds, with no CDN fetch. See [Key files](keys.md#3ds-seeds) |
| `--allow-encrypted` | Compress an encrypted 3DS ROM anyway, still encrypted, even though it barely compresses. Without it, an encrypted `.cia`, `.3ds`, or `.cci` is decrypted first when 3DS keys are available, and refused when they are not |
| `--bundle` | Pack each 3DS base game with its newest update and newest DLC into one Azahar bundle. Off by default. See [3DS bundles](#3ds-bundles) |
| `--no-trim` | Copy Xbox full disc images as they are instead of trimming them to XISO. Off by default |
| `--no-migrate` | Copy CHD v1-4, GameCube GCZ, and Wii GCZ or WIA images as they are instead of migrating them to CHD v5 or RVZ. Off by default |
| `--no-decrypt` | Never decrypt: keep 3DS, PS3, and Wii U dumps encrypted. An encrypted 3DS ROM is compressed as it is, a 3DS CDN title becomes an encrypted `.cia`, and an encrypted PS3 ISO or a Wii U `.wud` or `.wux` is copied. A Wii U CDN title and a split `.wud` set are skipped with a reason, since they only convert to WUA. Cannot be combined with `--bundle`. Off by default |
| `--no-compress` | Copy files in their current format instead of compressing them: an NSP stays an NSP, a cartridge ROM stays unzipped, and a disc image stays an ISO, `.wud`, or `.wux`. An encrypted 3DS ROM is only decrypted, keeping its extension (copied as is with `--no-decrypt`, or under `--allow-encrypted` when it cannot be decrypted), and a 3DS CDN title becomes a `.cia`. A Wii U CDN title and a split `.wud` set are skipped with a reason, since they only convert to WUA. A cue or gdi set is copied with all its tracks next to the sheet, and the sheet is rewritten to name them: a set with one track file takes the sheet's name, a track whose name starts with the old sheet name swaps it for the new one (`Orig (Track 1).bin` becomes `New (Track 1).bin`), and any other track is numbered in sheet order (`New (Track 2).bin`). `--link-mode` copies a set, since its sheet changes. A file inside an archive is extracted and copied uncompressed: a zipped `.gba` lands as a bare `.gba`, and a cue or gdi set in an archive is copied as a set. Such a set fails when its sheet names a track outside the sheet's folder or by a name that is unsafe on disk, names one track twice, or names a track the archive lacks. Cannot be combined with `--bundle`. Off by default |
| `--api-base <URL>` | Playmatch API base URL for this run. Defaults to the public instance |
| `--verify-after` | Verify each written archive, copy, or converted output right after writing it: size and CRC32 for archives (zip, 7z, tar, tar.gz) and copies, plus TorrentZip/RVZSTD structure for zips; conversions run the format's own verify. An archive, copy, or conversion whose post-write verification fails fails its row. Conversions whose format has no output check (3DS, Wii U, Xbox, Xbox 360, and PS3) fail as unverified and keep their source. A failed check also drops the output's `--clean` protection (the invalid output is swept as stale by the same or a later `--clean` run), while an output whose check could not run is kept |

Per-console targets:

| Console | Target |
|---|---|
| GameCube | RVZ. A GCZ is copied as is with `--no-migrate`, an ISO with `--no-compress` |
| Wii | RVZ. CDN dumps become a `.wad`. A GCZ or WIA is copied as is with `--no-migrate`, an ISO or WBFS with `--no-compress` |
| Nintendo 3DS | Z3DS (`.zcci`, `.zcia`, ...), or an Azahar bundle with `--bundle`. An encrypted ROM is decrypted first when 3DS keys are available, and refused without keys unless `--allow-encrypted`. CDN dumps become a decrypted `.zcia`. With `--no-decrypt`, an encrypted ROM is compressed as it is and CDN dumps become an encrypted `.cia`. With `--no-compress`, an encrypted ROM is only decrypted, anything else is copied as is, and CDN dumps become a `.cia` |
| Switch | NSZ / XCZ; needs `prod.keys`. Copied as is with `--no-compress` |
| Wii U | WUA. CDN dumps become a `.wua`. With `--no-decrypt` or `--no-compress`, a `.wud` or `.wux` is copied as is, and CDN dumps and split `.wud` sets are skipped |
| PS1, PS2, Saturn, Sega CD, Dreamcast (`.cue` or `.gdi`), LaserDisc | CHD. Copied as is with `--no-compress`, a cue or gdi set with its tracks renamed to match the sheet, also out of an archive |
| PSP | CSO, or copied as is with `--no-compress` |
| Xbox (full disc image) | XISO (the game partition), or copied as is with `--no-trim` |
| Xbox 360 disc | ZAR, or copied as is with `--no-compress` |
| PS3 (encrypted ISO) | decrypted ISO; the disc key comes from `--key`, a sibling `.dkey` or `.key`, `ps3_disc.keys`, or the embedded key database. Copied as is with `--no-decrypt` |
| CHD v1-v4 | CHD v5, or copied as is with `--no-migrate` |
| Cartridge ROMs, Nintendo DS | ZIP (TorrentZip; RVZSTD with `--zip-format rvzstd`), or 7z, tar, tar.gz with `--archive-format`. Copied unzipped with `--no-compress`, also out of an archive, under the headerless extension when `--remove-headers` strips a header |
| already in its target format | copied unchanged, or hardlinked, symlinked, or reflinked with `--link-mode` |
| anything unrecognized | skipped |

Each output lands under a folder named for the detected console (`GameCube`, `Wii`,
`WiiU`, `Switch`, `3DS`, `NDS`, `PSP`, `PS1`, `PS2`, `PS3`, `Xbox`, `Xbox 360`,
`LaserDisc`, `Vita`, and classic names such as `NES`, `SNES`, `Saturn`, or
`Dreamcast`), which is what the default `{console}/{basename}.{ext}` template puts
into the path. A CHD or CSO/ZSO input carries no console of its own, so it is filed
under `CHD` or `CSO` unless a `--dat` match supplies the platform name; a file whose
console cannot be identified at all lands at the output root with a warning. The
`{basename}` token becomes the DAT canonical name when `--dat`
renames a file. A file already in its target format is copied as-is, so re-running
`organize` on an organized library only fills the gaps.

With `--dat`, every file is hashed and matched against the Playmatch database. A
hash-verified match renames the file to its canonical database name; everything
else keeps its own name. Match failures degrade to keep-name with a warning. A dry
run still hashes every file and queries the API, so previewing with `--dat` costs
the same lookups as the real run. With `--move`, the sources of a successfully
organized item (every `.bin` and the `.cue` of a set) are deleted only after the
output is in place, never for skipped or failed files. The one exception,
shared with other ROM managers: under `--on-conflict overwrite-invalid`, an existing archive, copy, or hardlink (never a symlink)
that verifies valid counts as placed and its source is deleted. For an archive or copy, valid means it holds
this source's data, so an existing output of a different dump with the same name is rewritten. A conversion
whose existing output verifies valid keeps its source: the check only proves
the container is self-consistent, not that this source produced it.

### 3DS CDN dumps

`organize` recognizes a 3DS CDN title folder without any flag. Its direct children are a `tmd` file (`tmd` or `tmd.<n>`), the content files (`00000000`, ...), and optionally a `cetk` or `.tik` ticket. A zip, 7z, tar, or rar archive that holds exactly one such title, at its root or in one folder, is recognized too. Each title becomes one decrypted `.zcia` in the 3DS output folder, named after the folder or archive. With `--no-decrypt` it becomes an encrypted `.cia` instead, and with `--no-compress` alone a decrypted `.cia`.

- A title without a ticket gets one forged from the title ID and checked against the content hash. Nothing is ever written into the input folder.
- An archive that holds several CDN titles is skipped with a reason. A folder whose TMD is neither a 3DS, a Wii U, nor a Wii title is left alone.
- With `--move`, the title's files are deleted after the `.zcia` was written. An archive is deleted when every entry belonged to the title.
- Excluding any file of a title with `--input-exclude` skips the whole title.
- CDN dumps are not DAT-matched.

### Wii U CDN dumps

`organize` recognizes a Wii U CDN title folder, or a zip, 7z, tar, or rar archive that holds one
title, the same way `wup cdn-to-wua` reads it (see [wup](#wup-wii-u)). Each title becomes one
`.wua` in the Wii U output folder, named after the folder or archive. With `--no-decrypt` or
`--no-compress` the title is skipped, since a WUA holds decrypted, compressed content only.

- A title without a ticket derives its key the same way `wup cdn-to-wua` does.
- With `--move`, the title's files are deleted after the `.wua` was written. Files the `.wua` does not hold, such as an older `tmd.<N>` or a `notes.txt`, stay. An archive is deleted only when every entry went into the `.wua`.
- CDN dumps are not DAT-matched.

### Wii CDN dumps

`organize` recognizes a Wii CDN title folder, or a zip, 7z, tar, or rar archive that holds one
title, the same way `rvl cdn-to-wad` reads it (see [rvl](#rvl-wii)). Each title becomes one `.wad`
in the Wii output folder, `Wii/<name>.wad`, named after the folder or archive.

- A title needs the Wii common key, from the build or `--keys`, as with `rvl cdn-to-wad`.
- A title without a ticket derives its key and gets a fakesigned ticket the same way `rvl cdn-to-wad` does. A console WAD manager may refuse that `.wad`.
- With `--move`, the title's files are deleted after the `.wad` was written. Files the `.wad` does not hold, such as an older `tmd.<N>` or a `notes.txt`, stay. An archive is deleted only when every entry went into the `.wad`.
- CDN dumps are not DAT-matched.

### 3DS bundles

`--bundle` packs each 3DS base game with its newest update and newest DLC, matched by title ID, into one Azahar bundle named after the base game. Bundles need decrypted, compressed members, so `--bundle` cannot be combined with `--no-decrypt` or `--no-compress`, also when either comes from the config file. The extension follows the base: `.bcci` for a cartridge (`.3ds`, `.cci`), `.bcia` for a CIA, `.bcxi` for a CXI. Bundles need Azahar 2127.0 or newer (see [Formats](formats.md#bundle-roms)). A base game with no update or DLC still becomes a one-member bundle, so a later update can merge into it.

These stay separate files: an update or DLC without a base, a title with more than one base game, a patched game, and members that stay encrypted (no keys, or `--allow-encrypted`). When the input holds several versions of an update or DLC, only the newest is bundled. The older ones are skipped and keep their sources.

When the output already holds a bundle with a title's base game, a newer update or DLC from the input (or DLC the bundle does not have yet) is merged into that bundle at its existing path. This happens whatever `--on-conflict` says. The old bundle is replaced only after the new one is fully written, and the older version it superseded is dropped. An input member that is not newer, or a base the bundle already holds, is skipped as already bundled and keeps its source. If two bundles in the output hold the same base game, the title is skipped. A file at the bundle path that is not a matching bundle follows `--on-conflict` like any other output. A bundle that a run merges into or keeps is never replaced by another input with the same output name, whatever `--on-conflict` says. That input is skipped.

- Every source keeps its own report row, and its output is the bundle. `--move` deletes the sources only after the bundle is written.
- Members are converted to a scratch folder next to the bundle first, so a bundle needs about twice its size free. A merge needs the old and new bundle side by side.
- 3DS outputs have no output check, so with `--verify-after` every 3DS row fails as unverified and keeps its source, and no bundle is written or merged.
- `--single` with `--bundle` keeps the update and DLC of a kept base game.

### Choosing what gets organized

Filters combine with AND: an item must pass every filter you set. Names and tags
come from the DAT match with `--dat`, and from the file name's No-Intro, Redump,
or TOSEC tags otherwise. An item that carries no tag for a filter never passes it.

| Flag | Description |
|---|---|
| `--input-exclude <GLOB>` | Skip inputs whose path relative to INPUT matches this glob. Repeatable (brace globs are fine because values are never comma-split). `*` stops at `/`, so a recursive match needs `**/`. An excluded file is never cleaned or moved. A cue sheet with its bins, or a split `.wud` set, is dropped whole when any member matches. When every file is excluded, the run finishes with a note and exit code 0 |
| `--filter-regex <REGEX>` | Keep only items whose game name (the DAT name with `--dat`, else the file name without its extension) matches. Repeatable, any match passes; the `/pattern/flags` form other ROM managers use is accepted |
| `--filter-regex-exclude <REGEX>` | Drop items whose game name matches. Same matching rules |
| `--filter-language <CODES>` | Keep only items in these two-letter languages, for example `EN,FR`. A game with no language tag falls back to its region's primary language; a game with neither is dropped |
| `--filter-region <CODES>` | Keep only items in these region codes, for example `USA,EUR,JPN,WORLD` |
| `--no-type <KINDS>` | Drop items of these kinds |
| `--only-type <KINDS>` | Keep only items of these kinds |
| `--only-retail` | Keep only retail releases; bios, device, alpha, bad, beta, bootleg, cracked, debug, demo, fixed, hacked, homebrew, overdump, pendingdump, pirated, program, prototype, sample, trained, translated, and aftermarket entries are dropped. `unlicensed` stays retail |

Kinds are `bios`, `device`, `unlicensed`, `debug`, `demo`, `beta`, `sample`,
`prototype`, `program`, `aftermarket`, `homebrew`, `alpha`, `bootleg`, `cracked`,
`fixed`, `hacked`, `overdump`, `pendingdump`, `pirated`, `trained`, `translated`,
`bad`, and `unverified`. `unverified` matches names that lack the classic `[!]`
marker, so `--no-type unverified` drops every No-Intro or Redump named game, and
`device` never matches anything.

### One release per game

`--single` keeps one release per parent/clone group. Grouping needs `--dat`, and
`--single`, or any `--prefer-*` flag set to an enabling value (except
`--prefer-filename-regex`), is rejected without `--dat`: the Playmatch match
supplies the parent/clone
link, and games without one are grouped by normalized title and platform.
The explicit no-op forms (`--prefer-verified=false`, `--prefer-revision any`,
`--prefer-game-regex=`) are accepted without `--dat`.
`--prefer-filename-regex` also works without `--dat`: it breaks ties between
inputs for the same game or the same output path (after the already-placed and
format preferences), not group winners.
The `--prefer-*` flags pick the winner inside a
group, applied in this priority order: `--prefer-game-regex`, `--prefer-verified`,
`--prefer-good`, `--prefer-language`, `--prefer-region`, `--prefer-revision`,
`--prefer-retail`, `--prefer-parent`. Languages and regions are priority lists:
the earliest listed code wins.

| Flag | Description |
|---|---|
| `--single` | Keep one release per parent/clone group. Requires `--dat` |
| `--prefer-game-regex <REGEX>` | Prefer the release whose game name matches. Repeatable, first match wins |
| `--prefer-verified` | Prefer dumps whose game name carries the classic `[!]` verified-dump marker (a name check, not hash verification) |
| `--prefer-good` | Prefer releases whose game name lacks the classic `[b]` bad-dump marker |
| `--prefer-language <CODES>` | Prefer these languages, highest priority first |
| `--prefer-region <CODES>` | Prefer these regions, highest priority first |
| `--prefer-revision <older\|newer\|any>` | Prefer the older or the newer revision; `any` is the explicit no-preference, overriding the config |
| `--prefer-retail` | Prefer retail releases (the kinds `--only-retail` drops) |
| `--prefer-parent` | Prefer the parent release over a clone |
| `--prefer-filename-regex <REGEX>` | Prefer the input whose own file name matches this regex; breaks ties between inputs for the same game or the same output path, after the already-placed and format preferences, including without `--dat`. Repeatable, first match wins |

### Zip, links, and output layout

| Flag | Description |
|---|---|
| `--dir-letter` | Put each output into a folder named after the first letters of its file name |
| `--dir-letter-count <N>` | How many leading letters the folder uses, 1 through 26. Default `1`. Ignored unless `--dir-letter` is on (flag or config) |
| `--dir-letter-limit <N>` | Cap how many items a letter folder holds; a letter that exceeds the cap is split into numbered folders. Ignored unless `--dir-letter` is on (flag or config) |
| `--dir-letter-group` | Merge adjacent letter folders into ranges sized by the limit, such as `A-C` and `D-F`. Requires `--dir-letter-limit`. Ignored unless `--dir-letter` is on (flag or config) |
| `--multi-disc-dirs` | Place each multi-disc set in its own folder named after the game (`PS1/Final Fantasy VII (USA)/Final Fantasy VII (USA) (Disc 1).chd`). A set is two or more outputs in the same output folder whose names share a base title and carry a Redump or TOSEC disc token (`(Disc 1)`, `Disc 1 of 2`); single-disc titles stay flat, and a set whose folder already carries the game name is not nested again. The folder sits below the letter folder when `--dir-letter` is on, and a set never splits across the numbered folders of `--dir-letter-limit` (the folder holding it may exceed the limit). With `--playlists` the `.m3u` is written inside the game folder and lists bare file names; it is only derived for chd, cue, iso, cso, zso, and rvz outputs. A set forms from the discs one run organizes: a disc added in a later run is placed flat beside the existing game folder. With `--clean`, the game folder is cleaned recursively like every folder the run wrote into, including one that already existed under the game's name, so keep other files out of it or protect them with `--clean-exclude`. Clean removes files only, so turning the option off later leaves the emptied game folders behind, as with letter folders. Reshuffling an already flat library in place (INPUT is `--output-dir`, with `--move`) keeps the old flat `.m3u`, since files under INPUT are never deleted; remove it by hand |
| `--archive-format <FORMAT>` | Archive format for cartridge and DS outputs: `zip` (default), `7z`, `tar`, or `tar.gz` |
| `--zip-format <FORMAT>` | Zip structure for cartridge outputs: `torrentzip` (default) or `rvzstd`. Applies only when the archive format is zip |
| `--zip-exclude <GLOB>` | Copy instead of zip when the planned archive path (any extension, for example `**/*.7z`) under `--output-dir` matches this glob; `*` stops at `/`, so a recursive match needs `**/`. An empty value (`--zip-exclude=`, or `zip_exclude = ""` in the config) is the explicit no-exclusion override |
| `--link-mode <MODE>` | Replace the copy of an already-correct file with a `hardlink`, `symlink`, or `reflink`. `symlink` cannot be combined with `--move` (flag or config) |
| `--symlink-relative` | Make `--link-mode symlink` links relative instead of absolute |

Links are placed for plain, unpatched sources; archive members, patched variants
and header-stripped/padded payloads are copied instead (the row detail says so).
Hardlinks and reflinks need the source and the
output on the same filesystem, and a link across that boundary fails the item.
Reflinks also need a filesystem with copy-on-write clones (for example APFS,
Btrfs, XFS, ReFS); elsewhere the item fails.
`--symlink-relative` computes the relative target from the resolved output
folder (the folder the link itself is written into) by stripping the common
path prefix. On Windows, a link whose target is on another drive, a mapped
network drive, or a subst drive stays absolute.

Cartridge ROMs and DS games are zipped as TorrentZip: the same ROM always
produces a byte-identical archive, so checksums stay stable across tools.
`--zip-format rvzstd` writes Zstandard-compressed RVZSTD zips instead: smaller,
but far fewer tools read them. `--archive-format` writes 7z (LZMA2), tar
(uncompressed), or tar.gz instead of zip, without timestamps, so the same ROM
still gives the same archive. An input archive in another format is repacked
(`Game.zip` becomes `Game.7z`; `Game.7z` or `Game.rar` becomes `Game.zip` by
default). An input already in the chosen format whose single member has the
planned name is copied through untouched (for zip, only a valid TorrentZip or
RVZSTD input in the requested flavour); header removal, trim padding, and
patches always rewrite. Rar can be read but not written.

### Headers, trimming, and patching

| Flag | Description |
|---|---|
| `--remove-headers[=EXTS]` | Strip known ROM headers so the archived file hashes like its No-Intro/Redump dump: `nes`, `fds`, `a78`, `lnx` (becomes `.lyx`), `smc`/`sfc` (become `.sfc`). Given bare, or `--remove-headers=all`, every detected header is stripped; `--remove-headers=nes,fds` limits which; `--remove-headers=none` strips nothing, overriding the config; an empty value (`--remove-headers=`) is rejected. With `--dat`, a file that matches the DAT only once its header is removed is written headerless whatever this flag says, including `--remove-headers=none`; a match in a `(Headered)` DAT keeps the header |
| `--trim-add-padding` | Re-pad trimmed GBA and NDS dumps to their full size, so the output matches the untrimmed checksum. The default fill is `0xFF` for unused retail GBA/NDS space; with `--dat`, a verified padded match uses the fill byte it verified (`0x00` or `0xFF`) |
| `--patch <PATH>` | Apply patches from files or folders (`.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, or `.vcdiff`/`.xdelta`/`.xdelta3`/`.xd3` (VCDIFF)), matched to inputs by CRC32. BPS and UPS carry the source CRC32; every other format pairs through the CRC32 in the patch file name: `[XXXXXXXX]`, `(XXXXXXXX)`, `0xXXXXXXXX`, or a bare 8-hex run containing a letter A-F. The APS declared size and the `.rup` source and target MD5 are checked when the patch is applied. APS per-block checksums are not checked, and APS patches pair to their source by the CRC32 in the patch file name. A patched copy is written alongside the untouched original. Repeatable |
| `--patch-only` | Write only patched copies; inputs without a matching patch are skipped. The unpatched original always stays, even with `--move`. Requires `--patch` |

### Cleaning up

Cleaning only considers the folders that received output this run (the
template-level folder of each output; letter and multi-disc subfolders below it count as part
of it): a run that wrote nothing cleans nothing, and folders the run did not
write into are untouched. If any item fails to stage, resolve its output
path, or match the DAT, clean is skipped for the whole run (a warning and a
failed clean row record it). Clean never deletes files under INPUT, even when the
input folder is inside the output folder or reached through another spelling of the same path (union
filesystem spellings are not detected, see above): existing files under INPUT are never overwritten
either, and a conversion keeps such an output. A dry run reports what would be cleaned without
deleting it, and `--clean-backup` keeps cleaned files recoverable.

As in other ROM managers, the current inputs define what belongs in a cleaned folder: an
output whose source is no longer in INPUT is stale. After a `--move` run the
sources are gone, so a later `--clean` run over the same output folder
removes the previously moved outputs: do not combine `--clean` with a
library you organize incrementally with `--move`; use `--clean-backup` or
`--dry-run` first when unsure.

`--playlists` treats the playlists this run derives (one per multi-disc set,
named after the set's base title) as derived data: they are planned before
cleaning, so they are kept and never cleaned, and rewritten after cleaning
only when their contents changed (with a `rewrote playlist that differed`
row detail) regardless of `--on-conflict`; a playlist whose contents did
not change is reported as already current, and one whose disc set was
cleaned away is removed with it. An existing `.m3u` whose own location is
under INPUT (including through a symlinked output folder) is never
deleted, and is rewritten only when it is the tool's own output for the
discs it lists (bare disc-file names of the playlist's
title in planner order); anything else (comments, reordering, foreign
lines) is kept with a `playlist is under the input directory` skip row,
and a read-only `.m3u` is refused with a warning. Any
other `.m3u` in a cleaned folder is
deleted like any stale file unless `--clean-exclude` protects it, and a
symlinked `.m3u` is never written through. Because a playlist is built from
the cleaned disc folders, it only lists files that survived cleaning. A dry
run lists playlists only for disc folders that already exist on disk and
never writes them. Cleaned files and written playlists are printed as rows,
like every other output.

| Flag | Description |
|---|---|
| `--clean` | Delete files inside the folders this run wrote to that this run did not produce. Clean never deletes files under INPUT. If any item fails to stage, resolve its output path, or match the DAT, clean is skipped for the whole run. An output whose post-write verification (`--verify-after`) failed is not protected: it is swept as stale, since it is invalid; one whose check could not run is kept |
| `--clean-exclude <GLOB>` | Never delete files matching this glob, relative to `--output-dir` (absolute globs also work). Repeatable. `*` stops at `/`, so a recursive match needs `**/`; matching ignores letter case. An empty value (`--clean-exclude=`) is an explicit empty list |
| `--clean-backup <DIR>` | Move cleaned files here instead of deleting them, flat, with a ` (n)` suffix on name collisions |
| `--move-delete-dirs <MODE>` | With `--move`, delete emptied source folders: `never`, `auto` (only folders this run emptied; the default), or `always` (every empty folder under INPUT, including ones that were already empty) |

### Output tokens

Organize templates accept the shared `--output-template` tokens (see
[Output-path templates](#output-path-templates)) plus these:

| Token | Resolves to |
|---|---|
| `{language}` | The game's first language, or its region's primary language |
| `{type}` | Release type: `Retail`, `BIOS`, `Demo`, `Beta`, `Prototype`, and so on |
| `{game}` | The matched database game name: what `--dat` renames the file to |
| `{dat}` | Name of the DAT the match came from |
| `{input_dir}` | The input file's folder, relative to the scanned input folder |
| `{region}` | With a DAT match, the DAT region code such as `USA`; otherwise as documented under [Output-path templates](#output-path-templates) |

A Switch, 3DS, or Wii U update or DLC without a title of its own takes `{title}` from
its base game, or an update of it, in the same run, unless that would give two outputs
the same path. Add `{contentType}` or `{titleId}` to the template, for example
`{console}/{title} [{titleId}].{ext}`, so the game, its updates, and its DLC keep
separate names.

Frontend tokens resolve to the ROM folder name each frontend documents for the
detected console: `{adam}`, `{batocera}`, `{crossmix}`, `{es}`, `{funkeyos}`,
`{minui}`, `{mister}`, `{miyoocfw}`, `{onion}`, `{pocket}`, `{retrodeck}`,
`{rocknix}`, `{romm}`, `{spruce}`, `{twmenu}`. A console the frontend's
documentation does not list resolves to an empty string, so the file lands one
level up; frontends that document a single flat ROM folder resolve empty for
every console.

```sh
rom-converto organize ./library --output-dir /roms --output-template "{onion}/{basename}.{ext}"
```

files every console into the folder the `{onion}` frontend expects under `/roms`.

### Coming from other ROM managers

One `organize` run covers the copy/move, zip, test, clean, playlist, and
report workflow of a typical ROM manager:

| ROM-manager feature | rom-converto organize |
|---|---|
| copy or move ROMs | the default behavior, or `--move` |
| zip ROMs | automatic for cartridge ROMs (TorrentZip); 7z, tar, tar.gz with `--archive-format` |
| extract archives | n/a: organize converts instead of extracting |
| test written files | `--verify-after` |
| clean the output folder | `--clean` |
| write playlists | `--playlists` |
| write a report | `--report` |
| local DAT files | `--dat`: Playmatch matches online; local DAT files are not read |
| folder per DAT name | the `{dat}` token (the name of the matched DAT) |
| mirror the input folder layout | the `{input_dir}` token |
| letter folders (count, limit, grouping) | `--dir-letter`, `--dir-letter-count`, `--dir-letter-limit`, `--dir-letter-group` |
| one folder per multi-disc game | `--multi-disc-dirs` |
| header removal | `--remove-headers` |
| one game per parent/clone group with region, language, revision and retail preferences | `--single`, `--prefer-*` |
| language, region, name and release-type filters | `--filter-language`, `--filter-region`, `--filter-regex`, `--no-type`, `--only-type`, `--only-retail` |
| archive format, zip flavour, links, patches, trim padding, input and clean exclusions, clean backup, empty-folder deletion | `--archive-format`, `--zip-format`, `--link-mode`, `--patch`, `--trim-add-padding`, `--input-exclude`, `--clean-exclude`, `--clean-backup`, `--move-delete-dirs` |
| clean dry run | `--dry-run` |

Not supported: local DAT files, generating DATs from a folder, arcade set
merging and splitting (merged, split, non-merged sets, disk exclusion, excess
or incomplete sets), DAT-level regex filters, per-game subfolders, multi-disc
merging, one zip per DAT, reader/writer thread tuning, write retries, and
extension fixing.

Example:

```sh
rom-converto organize ./library --output-dir ./sorted --dry-run
```

## hash

```
rom-converto hash <INPUT> [--algo crc32,sha1,md5,sha256] [-R] [--max-depth N] [--report FILE] [--keys FILE]
```

Compute plain checksums for a file, or for every file in a directory with `-R`. This is a
digest tool only: it reads the bytes and prints the hashes, with no DAT or database lookup.
An archive that holds a known image is hashed by that member (see
[Archive input](#archive-input)); any other archive is hashed as a file.

| Flag | Description |
|---|---|
| `<INPUT>` | A file, or a directory with `-R` |
| `--algo <ALGOS>` | Comma-separated digests: `crc32`, `sha1`, `md5`, `sha256`. Default `crc32,sha1` |
| `-R`, `--recursive` | Hash every file under INPUT, descending into subdirectories. Archives holding a known image are opened |
| `--max-depth <N>` | Limit recursion depth when `-R` is set. `1` = top level only. Requires `-R` |
| `--report <FILE>` | Write a run report. See [Run reports](#run-reports) |
| `--keys <FILE>` | `wii.keys`, `common-key.bin`, or another console key file for NKit Wii images. See [Key files](keys.md) |

All digests are computed in a single streaming pass per file, so memory stays constant no
matter how large the input is. Hashes print as lowercase hex. Unreadable files are reported
and skipped without aborting the batch.

## playlist

```
rom-converto playlist <DIR> [--playlist-mode multiple|always] [--ext EXTS] [--output-dir DIR] [--max-depth N] [--on-conflict POLICY] [-f]
```

Scan a directory for disc images and write one `.m3u` per multi-disc game so emulators can
swap discs. Grouping is filename-based only; no DAT lookup is done. The scan is recursive by
default.

| Flag | Description |
|---|---|
| `<DIR>` | Directory to scan for disc images |
| `--playlist-mode <MODE>` | `multiple` (default) writes an `.m3u` only for sets with more than one disc; `always` also writes a single-entry `.m3u` for single-disc games |
| `--ext <EXTS>` | Comma-separated disc image extensions to scan. Default `cue,chd,iso,cso,zso` |
| `--output-dir <DIR>` | Write the `.m3u` files here instead of beside the disc files |
| `--max-depth <N>` | Limit scan depth. `1` = top level only. Omit for unlimited |
| `--on-conflict <POLICY>`, `-f` | What to do when an `.m3u` already exists. `overwrite-invalid` has no integrity check for plain text, so it behaves as `skip` |

The grouping matches the Redump and TOSEC disc-token conventions. The base title is the
filename with the disc token and its surrounding parentheses removed; the `.m3u` is named
after that base title. The match is case-insensitive on the word "Disc" and requires a
preceding `(` or whitespace, so titles that genuinely contain it are never mis-grouped. Disc
numbers sort numerically, mixed extensions in one set are grouped together, and entries are
relative paths with forward slashes.

Advisory warning: a set that mixes more than one track format (for example `.cue` and
`.chd` in the same game) prints a warning, since emulators expect every disc in a playlist
to use the same format.

## info

```
rom-converto <console> info <INPUT> [--json] [--save-icon DIR] [--keys FILE] [--key FILE] [--seeddb FILE]
rom-converto info <INPUT> [--json] [--save-icon DIR] [--keys FILE] [--key FILE] [--seeddb FILE]
```

Inspect embedded metadata. The generic `info` command auto-detects the format from the
extension and, for shared disc extensions, header data. Console-specific `info` commands
read the same metadata directly.

Text output uses `Container`, `ROM`, and `Inner files` sections when relevant. `--json`
returns the same data as structured JSON. Encrypted 3DS CIA headers are read in memory.

| Flag | Description |
|---|---|
| `--json` | Emit a machine-readable payload instead of the formatted report |
| `--batch` | Generic `info` only. Recursively inspect every supported file under directory `INPUT` instead of reading it as one title. Archives holding a supported file are opened |
| `--paths-file <FILE>` | Generic `info` only. Read one input path per line; skip blank lines and `#` comments. Conflicts with `INPUT` |
| `--save-icon <DIR>` | Write embedded artwork to `DIR`. Supported for `ctr`, `dol`, `rvl`, `nx`, `wup`, `xbox`, `xenon`, `ps3`, PSP images, VPK, and PKG files (PSP, PS3, Vita, PS4, PS5) |
| `--keys <FILE>` | `prod.keys` for `nx info`, or a console key file for the other consoles that need one (optional). A disc key here still works on `info`, `ps3 info`, and `wup info`, but is deprecated: use `--key`. See [Key files](keys.md) |
| `--key <FILE>` | PS3 or Wii U disc key file or disc key list (optional) |
| `--seeddb <FILE>` | 3DS `seeddb.bin`. `info` stays offline and never fetches a seed |

Supported inputs include every console and format listed in [Formats](formats.md), plus
common cartridge ROMs: NES, FDS, SNES, Nintendo 64, Game Boy, Game Boy Color, Game Boy Advance,
Mega Drive, 32X, Master System, Game Gear, Virtual Boy, WonderSwan, Neo Geo Pocket, Atari Lynx,
and Atari 7800. It also reads PS1, PS2, and PSP discs; PSP, PS3, Vita, PS4, and PS5 PKG files;
`.3dsx` and `.z3dsx`; and LaserDisc AVI files. NFS and TGC are unsupported.

A Switch firmware folder, firmware `.zip`, or firmware `.dnsp` shows its version, its NCA
and title counts, and whether it is decrypted. A folder must hold the NCAs at its top
level. An encrypted dump needs `prod.keys`; a decrypted `.dnsp` does not.

`chd info` and `cso info` probe an inner PS1, PS2, PSP, or PS3 disc when possible. A failed
probe does not hide the outer container details. `--save-icon` is unavailable for CHD,
CSO, PS1, PS2, retro cartridge, and LaserDisc inputs.

## capabilities

```
rom-converto capabilities
```

Print the operations and info extensions the installed binary supports as JSON, for
frontends and scripts that need to know what this build can do before calling it. The
payload carries the supported operations, the full `info` extension list, and the JSON
runner schema. `embedded_keys` is `false` for a build without embedded console keys,
where operations that need one fail; see
[Builds without embedded keys](development.md#builds-without-embedded-keys).

## shell-completions

```
rom-converto shell-completions <SHELL> [-o, --out-dir DIR]
```

Generate a tab-completion script. Writes to stdout by default. Pass `--out-dir DIR` (or `-o DIR`) to write
the canonical per-shell filename inside `DIR` and print the resulting path. Supported shells
are bash, zsh, fish, powershell, and elvish, for example:

```
rom-converto shell-completions bash > ~/.local/share/bash-completion/completions/rom-converto
rom-converto shell-completions zsh > "${fpath[1]}/_rom-converto"
```

## self-update

```
rom-converto self-update
```

Check GitHub for a newer release and replace the current binary in place. The download is
checked against the release's `SHA256SUMS`, or the `.sha256` file next to it for releases without
one. The update is refused when the checksum file is missing, does not list the download, or the
hash differs. The release binaries have embedded keys, so on a build without them this installs
one that has them. Releases after 0.26.0 publish only `SHA256SUMS`, so a CLI older than 0.25.0
cannot update itself to them. Download the new build by hand.
