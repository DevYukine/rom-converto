# Xbox and Xbox 360: XISO, ZAR and GoD

The `xbox` command trims original Xbox disc images to XISO and extracts them. The `xenon` command works on Xbox 360 discs. It packs them into ZAR, converts them to Games on Demand (GoD), and extracts and verifies ZAR archives. Both commands can also inspect a disc.

| | |
|---|---|
| Recommended format | XISO (`.iso`) for [xemu](https://xemu.app/), ZAR for [Xenia Canary](https://github.com/xenia-canary/xenia-canary). See [Recommended formats](../formats.md#recommended-formats). |
| Key files | None for XISO or ZAR. Normal builds embed the Xbox 360 key. Keyless builds read `xbox360.keys`. See [Files by console](../keys.md#files-by-console). |
| CLI commands | [`xbox`](#xbox-command), [`xenon`](#xenon-command) |
| In the app | Convert: ISO to XISO, ISO to GoD. Compress: Xbox 360 to ZAR. Extract: Xbox (XISO) and Xbox 360 (ZAR). Verify: Xbox 360. |

In a keyless build, `xenon info` and `xenon convert` return no title or icon for a retail XEX without `xbox360.keys`.

## Common tasks

### Convert an Xbox ISO or folder to XISO

`xbox convert` takes a full disc image (`.iso`) or an extracted game directory. It removes the video-partition padding and writes a trimmed `.xiso`. The result works in xemu and on modded consoles.

```sh
# Trim a full disc image to XISO
rom-converto xbox convert game.iso game.xiso

# Convert an extracted game folder
rom-converto xbox convert ./extracted-game game.xiso

# Skip the XBE media patch
rom-converto xbox convert game.iso --no-media-patch

# Overwrite an existing output
rom-converto xbox convert game.iso game.xiso --force
```

### Extract Xbox disc files

`xbox extract` writes the files of a `.xiso` or a full disc image into a folder.

```sh
# Extract an Xbox disc image to a folder
rom-converto xbox extract game.xiso ./game_files
```

### Convert an Xbox 360 ISO or folder to ZAR

`xenon compress` packs a disc ISO or an extracted game folder into ZAR. It reads the disc directly, with no extraction step, and uses zstd across CPU cores. The archive puts `default.xex` at its root for Xenia Canary.

```sh
# Pack a disc ISO into ZAR
rom-converto xenon compress game.iso game.zar

# Pack an extracted game folder, then delete the source after it passes its check
rom-converto xenon compress ./extracted-game game.zar --delete-source --verify-after
```

### Convert an Xbox 360 ISO to GoD

`xenon convert` writes a disc ISO as an unsigned Games on Demand install tree for modified consoles. The ISO needs a root `default.xex`. The default output is `<stem>_god` beside the input.

```sh
# Convert one ISO to a GoD tree
rom-converto xenon convert game.iso

# Set the output folder and title, and preview the run
rom-converto xenon convert game.iso ./god --title "Game title" --dry-run

# Convert every ISO in a folder tree
rom-converto xenon convert ./isos -R --output-dir ./god
```

For more on batch runs, see [Batch conversion](../batch-conversion.md).

### Extract a ZAR

`xenon extract` unpacks a ZAR archive into a folder.

```sh
# Extract a ZAR archive
rom-converto xenon extract game.zar ./game_files
```

### Verify and inspect Xbox and Xbox 360 discs

`xenon verify` checks a ZAR archive. `xbox info` and `xenon info` print the title metadata of a disc or archive. See [`info`](../library-tools.md#info-command).

`rom-converto info` also reads a folder written by `xbox extract` or `xenon extract`. It shows the title metadata of the root `default.xbe` or `default.xex`, as info on the disc does.

It also reads a Games on Demand install: the `<stem>_god` folder `xenon convert` writes, the `<TITLEID>` folder in it, its `00007000` folder, or the header file. It shows the title ID, media ID, title name, and icon from the `LIVE`, `CON`, or `PIRS` header. A folder with several headers shows the first by name. Only files without an extension are checked for a header. Other packages with the same header, such as DLC, title updates, and arcade titles, are not read.

```sh
# Verify a ZAR archive
rom-converto xenon verify game.zar

# Inspect an Xbox disc layout and title data
rom-converto xbox info game.xiso

# Inspect an Xbox 360 disc and save its icon
rom-converto xenon info game.iso --save-icon ./icons

# Inspect an extracted game folder
rom-converto info ./game_files

# Inspect a Games on Demand install
rom-converto info ./game_god/4D5307E6
```

## Desktop app

### Xbox 360 GoD conversion

**Convert ISO to GoD** takes a disc ISO, plain or inside an archive, and writes `<stem>_god` by default. You can choose an output directory and title, start a dry run, or add folders to the queue.

- The page has no key, report, or verification setting. It has a Template row, which names the output folder. See [Output-path templates](../cli.md#output-path-templates).
- Folder scanning creates separate queue jobs. It is not a recursive `xenon convert` run. The title applies to every job, while the CLI rejects `--title` with `-R`.

Pages that write a folder do not offer Rename. These are Convert ISO to GoD, Convert PS1 disc to EBOOT.PBP, and the Xbox, Xbox 360, PSP, and PS Vita extract pages. On every one of them, **Overwrite if invalid** keeps existing output, since a folder has no integrity probe.

## Format notes

### XISO, ZAR, and GoD

XISO contains an original Xbox XDVDFS game partition. Converting a full disc image trims it to that content. Every `.xbe` gets its XDK media-type check patched unless you pass `--no-media-patch`. ZAR is the Xbox 360 ZArchive written by `xenon compress`. Both commands also accept an extracted game directory.

`xenon convert` writes an Xbox 360 disc ISO as Games on Demand (GoD):

- A header goes to `<TITLEID>/00007000/<MEDIAID>`. Parts go under `<MEDIAID>.data/DataNNNN`.
- It trims unused disc data and adds hashes. It does not compress the data.
- The container is unsigned and meant for modified consoles.
- The input must be a disc image with a root `default.xex`, plain or inside an archive. An extracted game folder does not work.

## Command reference

### `xbox` command

```sh
rom-converto xbox <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `convert <INPUT> [OUTPUT]` | Convert a full disc image or a game directory to a trimmed `.xiso` |
| `extract <INPUT> [OUTPUT_DIR]` | Extract a `.xiso` or full disc image to files |
| `info <INPUT>` | Inspect Xbox disc layout. See [`info`](../library-tools.md#info-command) |

| Flag | Applies to | Description |
|---|---|---|
| `-o, --output <FILE>` | `convert` | Output file path |
| `--output-template <TEMPLATE>` | `convert`, `extract` | Build the output path from metadata tokens. See [Output-path templates](../cli.md#output-path-templates). Conflicts with an explicit output. On `extract` it names the folder, so `OUTPUT_DIR` is not needed |
| `--output-dir <DIR>` | `convert`, `extract` | Folder the template result goes in. Requires `--output-template`. Conflicts with an explicit output. Defaults to the current directory |
| `--no-media-patch` | `convert` | Skip XBE media patching, which runs by default |
| `-f, --force` | `convert` | Overwrite an existing output. There is no `--on-conflict` |
| `--delete-source` | `convert` | Delete the input after its output was written. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--verify-after` | `convert` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--save-icon <DIR>` | `info` | Write the XBE title image as `<title_id_hex>.png`. See the notes below |

**Notes**

- `convert` removes video-partition padding by rebuilding the disc layout. Output works in xemu and on modded consoles.
- `info` prints the layout: XGD1, XGD2, XGD3, trimmed, or one of the two extra Xbox 360 bases `xenon compress` accepts, plus file counts and sizes.
- With a root `default.xbe`, `info` also prints the XBE title metadata: title ID, name, version, disc number, region, allowed media, and ratings.
- With a root `default.xex` (a 360 XDVDFS disc routed here), `info` prints the XEX title metadata instead.
- `--save-icon <DIR>` falls back to the XEX icon when only a `default.xex` is present.

### `xenon` command

```sh
rom-converto xenon <SUBCOMMAND> <INPUT>
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [OUTPUT]` | Pack a disc ISO or extracted game folder into ZAR |
| `convert <INPUT> [OUTPUT_DIR]` | Convert a disc ISO, or every disc ISO under a directory with `-R`, to an unsigned Games on Demand install tree |
| `extract <INPUT> [OUTPUT_DIR]` | Extract ZAR files |
| `verify <INPUT>` | Verify a ZAR archive |
| `info <INPUT>` | Inspect Xbox 360 disc or archive metadata. See [`info`](../library-tools.md#info-command) |

| Flag | Applies to | Description |
|---|---|---|
| `--delete-source` | `compress` | Delete the input after its output was written. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--verify-after` | `compress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--save-icon <DIR>` | `info` | Save the icon as `<title_id_hex>.png` |
| `--keys <FILE>` | `convert` | `xbox360.keys` or another console key file. See [Key files](../keys.md#the---keys-flag) |
| `--title <NAME>` | `convert` | Override the display title read from `default.xex`. Conflicts with `-R` |
| `--output-template <TEMPLATE>` | `compress`, `convert`, `extract` | Build the output path from metadata tokens. See [Output-path templates](../cli.md#output-path-templates). Conflicts with an explicit output. On `convert` and `extract` it names the folder with an empty `{ext}`, and `OUTPUT_DIR` is not needed |
| `--output-dir <DIR>` | `compress`, `convert` | `convert`: write each `<stem>_god` tree under this directory, mirroring the scanned tree with `-R`. Without `-R` it behaves like the positional `OUTPUT_DIR`. With `--output-template` it is the folder the template result goes in. `compress`: write the output under this directory instead of beside the input |
| `--output-dir <DIR>` | `extract` | Folder the template result goes in. Requires `--output-template`. Conflicts with the positional `OUTPUT_DIR`. Defaults to the current directory. |
| `-R, --recursive` | `convert` | Convert every `.iso` found in `INPUT` and its subdirectories. Conflicts with the positional `OUTPUT_DIR` |
| `--max-depth <N>` | `convert` | Maximum directory depth under `--recursive`. 1 = top level only |
| `--report <FILE>` | `convert` | Write a run report. See [Run reports](../cli.md#run-reports) |
| `--on-conflict <POLICY>` | `convert` | Choose how to handle an existing output directory. See the notes below and [Conflict policy](../cli.md#conflict-policy) |
| `-f, --force` | `convert` | Overwrite. Conflicts with `--on-conflict` |

**Notes**

- `compress` writes ZAR directly from the disc, with no extraction step.
- `compress` refuses a game folder that holds a symbolic link or a special file.
- `info` reads title ID, name, version, disc number, region, allowed media, and the icon from `default.xex` when present.
- For a ZAR of an original Xbox game, `info` reads the same title metadata from a root `default.xbe` as `xbox info` does.

#### Convert to GoD

- `convert` requires a disc ISO with a root `default.xex`, as a plain file or inside an archive. The CLI does not accept extracted folders.
- There is no `-o` or GoD verification option. `--output-template` names the output folder, with an empty `{ext}`. See [Template conflict rules](../cli.md#template-conflict-rules). No key file is required, but `--keys` is accepted.
- The default output is `<stem>_god` beside the input, one tree per input under `-R`.
- The output layout and signing are described in [Format notes](#format-notes).
- An existing non-empty directory fails by default. `skip` and `overwrite-invalid` skip existing directories because GoD has no integrity probe. CLI `rename` is unsupported.
- Overwrite replaces the matching title and media files and keeps other titles in the tree.
- The run refuses to write when the `<TITLEID>` or `00007000` folder in the output tree is a symlink.
