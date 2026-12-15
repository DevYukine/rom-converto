# CD and DVD games to CHD: PS1, PS2, Saturn, Sega CD, Dreamcast and LaserDisc

The `chd` command compresses CD, GD-ROM, DVD and LaserDisc images to CHD. It also extracts, verifies and migrates CHD files. The `cue` command merges multi-bin cue sheets and turns a cue/bin image into a plain ISO, CSO or ZSO.

The media type is detected from the input. The same command handles PS1, PS2, Saturn, Sega CD, Dreamcast and LaserDisc images.

| | |
|---|---|
| Recommended format | CHD, for [DuckStation](https://www.duckstation.org/) (PS1), [PCSX2](https://pcsx2.net/) (PS2), [Beetle Saturn](https://github.com/libretro/beetle-saturn-libretro), [Flycast](https://github.com/flyinghead/flycast) (Dreamcast) and [MAME](https://www.mamedev.org/) (LaserDisc). ZSO for PS2 hardware. See [Recommended formats](../formats.md#recommended-formats). |
| Key files | None, except an encrypted PS3 ISO compressed with `--decrypt`, which needs a disc key. See [PS3 disc keys](../keys.md#ps3-disc-keys). |
| CLI commands | [`chd`](#chd-command), [`cue`](#cue-command) |
| In the app | Compress, Extract > CD / DVD. Verify > CD / DVD (CHD). Convert > CD / DVD, CD (CUE/BIN), CHD (old). Tools > Merge multi-bin. Inspect |

- [Convert BIN/CUE to CHD](#convert-bincue-to-chd)
- [Convert a PS2 ISO to CHD](#convert-a-ps2-iso-to-chd)
- [Convert a Dreamcast GDI to CHD](#convert-a-dreamcast-gdi-to-chd)
- [Convert a LaserDisc AVI to CHD](#convert-a-laserdisc-avi-to-chd)
- [Extract a CHD to BIN/CUE or ISO](#extract-a-chd-to-bincue-or-iso)
- [Verify a CHD](#verify-a-chd)
- [Migrate a CHD v1 to v4 to v5](#migrate-a-chd-v1-to-v4-to-v5)
- [Merge a multi-bin CUE](#merge-a-multi-bin-cue)
- [Convert a CUE/BIN to ISO, CSO or ZSO](#convert-a-cuebin-to-iso-cso-or-zso)
- [Convert a CHD to CSO or ZSO](#convert-a-chd-to-cso-or-zso)
- [Convert a whole folder](#convert-a-whole-folder)

## Common tasks

### Convert BIN/CUE to CHD

Run `chd compress` on the `.cue` sheet to write a CD-mode CHD. This covers PS1, Saturn and Sega CD discs. A [Redump](http://redump.org/) Dreamcast `.cue` becomes a GD-ROM CHD instead. See [Convert a Dreamcast GDI to CHD](#convert-a-dreamcast-gdi-to-chd).

```sh
# Compress a CD image to game.chd
rom-converto chd compress game.cue
```

### Convert a PS2 ISO to CHD

Run `chd compress` on the `.iso`. The mode follows the detected console, so a PS2 DVD ISO becomes a DVD-mode CHD. Use `--dvd` or `--cd` to override the choice. `--cd` takes a `.cue` or `.gdi` sheet or a CD-media `.iso`.

```sh
# Compress a PS2 ISO to game.chd
rom-converto chd compress game.iso

# Choose the codecs and level yourself
rom-converto chd compress game.iso --codecs zstd --level 19
```

To compress a PS3 ISO to CHD, see [Compress a PS3 ISO to CHD](playstation.md#compress-a-ps3-iso-to-chd). To make a ZSO for [Open PS2 Loader](https://github.com/ps2homebrew/Open-PS2-Loader) instead, see [Compress an ISO to CSO or ZSO](playstation.md#compress-an-iso-to-cso-or-zso).

### Convert a Dreamcast GDI to CHD

Run `chd compress` on the `.gdi` set or on a Redump `.cue` sheet to write a GD-ROM CHD. A Redump Dreamcast sheet marks its two disc areas with `REM SINGLE-DENSITY AREA` and `REM HIGH-DENSITY AREA` lines. The CHD stores CHGD track metadata. Flycast and other Dreamcast emulators that load CHD read it.

> [!WARNING]
> A `.cue` without those two lines becomes a CD-mode CHD. If its data track carries the Dreamcast IP.BIN signature, `chd compress` prints a warning. Some cores only boot Dreamcast from a GD-ROM image, so convert from the `.gdi` set or the Redump `.cue` instead. Extracting a GD-ROM CHD gives back neither the `.gdi` set nor the Redump `.cue`, so keep the original set. See [Extracting a GD-ROM CHD](#chd).

```sh
# Compress a Dreamcast GDI set to a GD-ROM CHD
rom-converto chd compress game.gdi

# Compress a Redump Dreamcast cue sheet to a GD-ROM CHD
rom-converto chd compress game.cue
```

### Convert a LaserDisc AVI to CHD

Run `chd compress` on the `.avi` to write an avhuff-compressed LaserDisc CHD. This is the `createld` equivalent in [chdman](https://docs.mamedev.org/tools/chdman.html). Use `--ld` to force LD mode.

```sh
# Compress a LaserDisc rip to a CHD
rom-converto chd compress rip.avi
```

The AVI must hold uncompressed video and PCM audio. See [Notes on `compress`](#notes-on-compress) for the input rules.

LD mode does not accept `--codecs`, `--level` or `--hunk-size`. This tool writes LaserDisc CHDs but does not extract them yet.

### Extract a CHD to BIN/CUE or ISO

Run `chd extract` to turn a v5 CHD back into a `.cue` plus one `.bin` per track (CD mode) or a plain `.iso` (DVD mode).

```sh
# Extract a CD-mode CHD to game.cue and its bins
rom-converto chd extract game.chd game.cue

# Extract into a folder
rom-converto chd extract game.chd --output-dir ./extracted
```

A GD-ROM CHD (Dreamcast) does not extract back to a `.gdi` set. See [Extracting a GD-ROM CHD](#chd). Name and extension rules are under [Notes on `extract`](#notes-on-extract). For a single `.bin` from a multi-track extraction, see [Merge a multi-bin CUE](#merge-a-multi-bin-cue).

### Verify a CHD

Run `chd verify` to check the SHA-1 integrity of a v5 CHD. Migrate older versions first. `--fix` rewrites wrong SHA-1 values in the header and needs a plain `.chd`. See [Notes on `verify`](#notes-on-verify).

```sh
# Check a CHD
rom-converto chd verify game.chd

# Fix SHA-1 values in the header if they do not match
rom-converto chd verify game.chd --fix
```

### Migrate a CHD v1 to v4 to v5

Run `chd migrate` to rewrite an old CHD as v5. The output defaults to `<name>.v5.chd`. For `--in-place`, what is preserved and what is rejected, see [Notes on `migrate`](#notes-on-migrate).

```sh
# Write old.v5.chd beside old.chd
rom-converto chd migrate old.chd

# Mirror a folder of old CHDs into ./v5 and preview the work
rom-converto chd migrate -R ./chd --output-dir ./v5 --dry-run
```

### Merge a multi-bin CUE

Run `cue merge` to combine a cue sheet with one `.bin` per track into a single `.bin` and `.cue` pair. Use it for emulators that cannot load split images.

```sh
# Merge split bins into one bin, named after the output cue
rom-converto cue merge split.cue merged.cue
```

### Convert a CUE/BIN to ISO, CSO or ZSO

Run `cue to-iso` to extract the data track of a cue/bin image to a plain `.iso`. Run `cue to-cso` to write a `.cso` or `.zso` directly. The `--format` default for `cue to-cso` is `zso`.

> [!WARNING]
> Mode 2 Form 2 sectors (PlayStation XA audio and video) keep only their first 2048 bytes in the output, so those streams break. The command warns with the number of sectors that lost data. To keep them, keep the `.cue`/`.bin` or compress the 2352-byte image with `chd compress`.

```sh
# Write the data track as game.iso
rom-converto cue to-iso game.cue

# Write a CSO for PSP
rom-converto cue to-cso game.cue --format cso
```

### Convert a CHD to CSO or ZSO

Run `chd to-cso` on a DVD-mode CHD (PS2 DVD, PSP UMD) to write a `.cso` (default) or `.zso`. For the CSO and ZSO formats, see [PlayStation](playstation.md#cso-and-zso).

```sh
# Write a ZSO for Open PS2 Loader
rom-converto chd to-cso game.chd --format zso
```

### Convert a whole folder

Add `-R` to convert every `.cue`, `.gdi` and `.iso` found under a folder. Add `--output-dir` to collect the results in one place. For conflict policy, dry runs and run reports, see [Batch conversion](../batch-conversion.md).

```sh
# Compress every .cue, .gdi and .iso under ./games into ./chd
rom-converto chd compress -R ./games --output-dir ./chd
```

For deleting sources after a conversion, see [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion).

## Desktop app

### CHD migration

Choose **CHD (old)** in Convert to migrate a v1 to v4 file to v5. The default output is `<name>.v5.chd`. Version 5 and parent-dependent inputs are rejected. Hunk size defaults to the source's. Codecs default to its CD or general data layout.

The page supports folders, output templates, reports, and optional full verification after conversion. It has no in-place mode. Inspect also reads legacy CHDs and shows their version and stored hashes.

### CHD verify in the app

Verify with **Fix SHA-1** needs a plain `.chd`. An archive job fails with that message.

### PS3 ISOs

For compressing a PS3 ISO to CHD in the app, see [PS3 to CHD](playstation.md#ps3-to-chd-in-the-app).

## Format notes

### CHD

The mode follows the input:

- A `.cue` input makes a CD CHD. A Redump Dreamcast `.cue` makes a GD-ROM CHD.
- A suitable `.iso` input is probed as CD or DVD.
- A `.gdi` set is written as a GD-ROM CHD (CHGD track metadata).
- An `.avi` selects LaserDisc.

`--cd`, `--dvd` and `--ld` override the automatic choice where the command permits it. The CHD codecs and default hunk sizes are listed under [`chd` command](#chd-command).

A decrypted PS3 `.iso` is written as a DVD-mode CHD. The PS3 rules, including `--decrypt`, 3k3y images and RPCS3 support, are on [PlayStation](playstation.md#ps3-iso-to-chd-rules).

`info` reads CHD versions 1 through 5 and shows stored legacy hashes. `chd migrate` upgrades supported v1 to v4 files to v5. `extract`, `verify` and `to-cso` require v5, so migrate older files first. See [Notes on `migrate`](#notes-on-migrate).

Extracting a GD-ROM CHD writes a cue sheet with one bin per track, not a `.gdi` or the Redump `.cue`. Keep the original set. The extraction loses layout:

- It drops the inter-track gaps (stored as `PAD:` frames at the end of the preceding track). The extracted set no longer has the high-density layout at LBA 45000.
- For a CHD made from a Redump `.cue`, each track's pregap sits at the end of the previous track. The extracted bins differ from the originals, so their per-track hashes do not match the Redump ones.
- Compressing that cue again gives a plain CD CHD, not a GD-ROM one.
- A set whose data track uses 2048-byte sectors extracts to a MODE1/2048 cue. CD-mode compression rejects it.

See [Convert a Dreamcast GDI to CHD](#convert-a-dreamcast-gdi-to-chd).

## Command reference

### `chd` command

```sh
rom-converto chd <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [OUTPUT]` | Compress a `.cue`, `.gdi`, `.iso`, or `.avi` to `.chd`. CD, GD-ROM, DVD, and LaserDisc media are auto-detected. |
| `migrate <INPUT> [OUTPUT]` | Rewrite a CHD v1 to v4 as v5. Defaults to `<name>.v5.chd`. |
| `extract <INPUT> [OUTPUT]` | Extract a `.chd` back to `.cue` plus one `.bin` per track (CD) or `.iso` (DVD). LaserDisc CHDs are not supported. |
| `verify <INPUT>` | Verify SHA-1 integrity of a v5 CHD. Migrate older versions first. |
| `to-cso <INPUT> [OUTPUT]` | Extract a DVD-mode `.chd` straight to `.cso` (default) or `.zso`, through a temporary ISO. |
| `info <INPUT>` | Inspect CHD v1 to v5 metadata and stored hashes. See [info](../library-tools.md#info-command). |

| Flag | Applies to | Description |
|---|---|---|
| `--dvd` / `--cd` / `--ld` | `compress` | Override the auto-detected mode. `--dvd` needs an `.iso`, `--cd` a `.cue` or `.gdi` sheet or a CD-media `.iso`, `--ld` an `.avi`. `--cd` on a PS3 ISO is refused. |
| `--hunk-size <BYTES>` | `compress`, `migrate` | See [Hunk size](#hunk-size). |
| `--decrypt` | `compress` | Decrypt an encrypted PS3 ISO while compressing. Needs a disc key. Ignored for other consoles. See [PlayStation](playstation.md#ps3-iso-to-chd-rules). |
| `--key <FILE>` | `compress` | Disc key file or disc key list for `--decrypt`. See [Key files](../keys.md). |
| `-c, --codecs <LIST>` | `compress`, `migrate` | Up to four comma-separated codecs: `zlib`, `zstd`, `lzma`, `huff`, `flac`, `cdzl`, `cdzs`, `cdlz`, `cdfl`. |
| `-l, --level <LEVEL>` | `compress`, `migrate` | Compression level 1..=22. Zlib and LZMA cap at 9. |
| `--in-place` | `migrate` | Replace the source with its v5 conversion. Conflicts with explicit output paths, `--output-dir`, and `--output-template`. |
| `--delete-source` | `compress`, `migrate` | Delete the input after its output was written. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion). |
| `--verify-after` | `compress`, `migrate` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion). |
| `--format <cso\|zso>` | `to-cso` | Output container: CSO for PSP/PPSSPP, ZSO for PS2 via Open PS2 Loader. |
| `--block-size <BYTES>` | `to-cso` | Block size, a power of two. Defaults to 2048 (16384 for 2 GiB+ inputs). |
| `--output-template <TEMPLATE>` | `compress`, `migrate`, `extract`, `to-cso` | Build output paths from metadata tokens. See [Output path templates](../cli.md#output-path-templates). |
| `--output-dir <DIR>` | `compress`, `migrate`, `extract`, `to-cso` | Write outputs under this directory instead of beside each input. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `-p, --parent <PARENT>` | `extract`, `verify` | Specify a parent CHD for parent-child relationships. |
| `--fix` | `verify` | Correct SHA-1 values in the CHD header if mismatches are found. See [Notes on `verify`](#notes-on-verify). |

#### Hunk size

- `compress`: a DVD uses a multiple of 2048, defaulting to 4096 (2048 for detected PSP images). CD and GD-ROM always use the CD hunk size and ignore `--hunk-size`.
- `migrate`: inherits the source size. An override must be a nonzero multiple of its unit size.

**Notes**

#### Notes on `compress`

- `compress` probes the media type from the image. A `.cue` is CD mode, or GD-ROM for a Redump Dreamcast sheet. An `.iso` is CD or DVD mode depending on the detected console. An `.avi` is LD mode.
- The mode is picked automatically, so the `chdman` createcd and createdvd commands cannot be mixed up.
- A decrypted PS3 ISO is DVD mode. The PS3 rules (RPCS3 support, `--decrypt`, 3k3y images, memory use) are on [PlayStation](playstation.md#ps3-iso-to-chd-rules).
- A `.gdi` set becomes a GD-ROM CHD (see [Convert a Dreamcast GDI to CHD](#convert-a-dreamcast-gdi-to-chd)). Each track file is read up to its last whole sector. Data tracks may use 2352- or 2048-byte sectors.
- The gaps between tracks, including the jump to the high-density area at LBA 45000, are stored as zero padding. The output matches chdman createcd 0.289 on the same `.gdi`. Other releases can lay the gaps out differently.
- A Redump Dreamcast `.cue` is a GD-ROM CHD only when it has both the `REM SINGLE-DENSITY AREA` and the `REM HIGH-DENSITY AREA` line. Each track's INDEX 00 pregap moves to the end of the previous track. The last single-density track is padded so the high-density area starts at LBA 45000. With one bin per track, the output matches chdman createcd 0.289 on the same `.cue`.
- Such a sheet is rejected when one of these holds. Redump sheets have none of them.
  - Track 1 or the first high-density track has an INDEX 00 pregap.
  - A track uses PREGAP or POSTGAP, or has no frames after its pregap.
  - No track comes before the high-density area.
  - The single-density area runs past LBA 45000.
- LD mode always writes an avhuff-compressed CHD. It does not accept `--codecs`, `--level` or `--hunk-size`, since the AVI fixes the codec and per-field hunk size.
- The AVI must hold uncompressed 4:2:2 video (YUY2, UYVY or VYUY) with 8- or 16-bit PCM audio. A compressed video codec such as HuffYUV is rejected, and the error names the codec found.
- A `.cue` without the GD-ROM area lines whose data track carries the Dreamcast IP.BIN signature prints an advisory warning in CD mode. See [Convert a Dreamcast GDI to CHD](#convert-a-dreamcast-gdi-to-chd).

#### Notes on `migrate`

- `migrate` keeps the decoded data and rebuilds the container. It supports legacy zlib, uncompressed, and audio/video CHDs, including hard-disk images.
- Parent-dependent CHDs, unsupported map entries, and files already at v5 are rejected.
- Audio/video migration does not write AVHUFF, so the output may be much larger.
- Migration inherits the source hunk and unit sizes. Defaults use CD codecs for 2448-byte units and general codecs otherwise. CD-only codecs require 2448-byte units.
- Metadata is copied, with two exceptions. v1/v2 disk geometry becomes `GDDD` metadata. Old `CHTR` track entries become `CHT2` when no `CHCD` metadata is present.
- Migration checks legacy map data and available hunk CRCs. It does not validate the source's stored MD5 or SHA-1.

Current CLI migration limits:

- `--in-place` always replaces the source, even with `--on-conflict skip`.
- With `-R`, use `--output-dir` to mirror the input folders elsewhere. Explicit output paths, `--output-template`, `--on-conflict`, and `--report` are ignored.
- Recursive runs keep going after a file fails. Existing outputs fail that item unless `-f` or `--in-place` is set.

#### Notes on `verify`

- `--fix` needs a plain `.chd`. An archive input is rejected, and `-R --fix` walks plain files only.

#### Notes on `to-cso`

- `to-cso` only accepts a DVD-mode CHD (PS2 DVD, PSP UMD). A CD-mode or LD-mode CHD has no flat ISO for CSO/ZSO to hold, so it is rejected up front.
- It extracts to a temporary ISO next to the output and runs the same CSO/ZSO writer as `cso compress`. It always removes the temporary ISO afterward, whether the run succeeds, fails, or is cancelled.

#### Notes on `extract`

- `extract` does not support LaserDisc CHDs yet. It errors out naming the limitation rather than writing a partial file.
- Extract report rows carry zero byte sizes, since extraction writes several files.
- For a CD-mode CHD, an explicit OUTPUT names the `.cue`, with one `.bin` per track beside it. The cue lists one FILE per track.
- A single track uses `<name>.bin`. Multiple tracks use `<name> (Track 1).bin`, `<name> (Track 2).bin`, and so on. Discs with 10 or more tracks use two-digit numbers such as `(Track 01)`. This is [Redump](http://redump.org/) naming.
- CHD track metadata does not retain original filenames, so extraction derives them from OUTPUT. Run `cue merge` on the result to get a single `.bin`.
- A GD-ROM CHD extracts to a cue sheet, not a `.gdi`. See [Extracting a GD-ROM CHD](#chd).
- A CD output with another extension or a DVD output with `.cue` or `.chd` is rejected as an invalid argument before anything is written, including dry runs.
- An explicit OUTPUT with no extension gets `.cue` (CD) or `.iso` (DVD). Text after the last dot counts as the extension, so dotted names need an explicit extension.
- An explicit OUTPUT that is an existing directory is rejected. Set `output_dir` (`--output-dir <DIR>`) to extract into a folder.
- A name built from `--output-template` gets the mode's extension unless it already ends with it.
- A target, or any bin a CD target can write, that resolves to the input file itself is rejected as an invalid argument.

#### Notes on `info`

- `info` on a CHD names the medium: CD, GD-ROM, DVD, LaserDisc or hard disk. For a GD-ROM it lists each track's start LBA, as the `.gdi` does, with the high-density area at LBA 45000.
- `info` on a CHD or CSO of a Saturn, Sega CD or Dreamcast disc shows the disc header, as `info` on the `.cue`, `.iso` or `.gdi` does. The sector size row shows 2048, the size of the sector the header is read from. A GD-ROM header comes from the first data track of the high-density area.
- `info` on a `.cue` or `.iso` of any other CD system lists the tracks and the size, plus the ISO9660 volume fields (system, volume, publisher, application, creation date, volume size) when the data track has them. `info` on a CHD or CSO of such a disc shows the same volume fields. `organize` still converts such a cue to CHD and leaves such an iso unrecognized.
- `info` on an LD-mode CHD prints an LD block (frame rate, duration, field size, interlacing, audio, field count) decoded from the `AVAV` metadata. The frame rate, duration and field count match `info` on the source `.avi`. The JSON `fps` keeps the field rate as `AVAV` stores it, and `frame_rate` holds the frame rate.
- It also prints a VBI summary (CAV picture numbers, CLV timecodes, chapters, white flags, lead-in/out) decoded from the `AVLD` metadata.
- `info` on a LaserDisc rip's `.avi` prints the same container and VBI report before compression. See [info](../library-tools.md#info-command).

### `cue` command

```sh
rom-converto cue <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `merge <INPUT_CUE> <OUTPUT_CUE>` | Merge a multi-bin `.cue` into a single `.bin` + `.cue` pair. |
| `to-iso <INPUT> [OUTPUT]` | Convert a `.cue`/`.bin` disc image's data track to a plain `.iso`. |
| `to-cso <INPUT> [OUTPUT]` | Convert a `.cue`/`.bin` disc image's data track straight to `.cso`/`.zso`. |

| Flag | Applies to | Description |
|---|---|---|
| `--output-dir <DIR>` | `to-iso`, `to-cso` | Write outputs under this directory instead of beside each input. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `--output-template <TEMPLATE>` | `to-iso`, `to-cso` | Build output paths from metadata tokens. See [Output path templates](../cli.md#output-path-templates). |
| `--format <cso\|zso>` | `to-cso` | Output container: CSO for PSP/PPSSPP, ZSO for PS2 via Open PS2 Loader (default `zso`). |
| `-R, --recursive` | `to-iso`, `to-cso` | Convert every `.cue` found in `INPUT` and its subdirectories. See [Batch conversion](../batch-conversion.md). |
| `--max-depth <N>` | `to-iso`, `to-cso` | Maximum directory depth under `--recursive`. 1 = top level only. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |

**Notes**

- `merge` combines one `.bin` per track into a single `.bin` named after the output `.cue`. The `.bin` sidecar follows the renamed `.cue`. It takes `--on-conflict` (and `-f`) only, and no `--output-template`.
- `to-iso` extracts the first track, which must be a MODE1/MODE2 data track, to 2048-byte ISO sectors. Any audio tracks are skipped.
- `to-cso` extracts the data track to a temporary ISO, compresses it, and always removes the temporary ISO afterward.
- `to-iso` and `to-cso` lose Mode 2 Form 2 sectors (PlayStation XA audio and video). See [Convert a CUE/BIN to ISO, CSO or ZSO](#convert-a-cuebin-to-iso-cso-or-zso).
