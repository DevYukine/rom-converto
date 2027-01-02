# PlayStation: PSP, PS1 on PSP, PS3, PS4, PS5 and PS Vita (CSO, ZSO, EBOOT.PBP, PKG, ZAR)

rom-converto handles several PlayStation formats.

- `cso` compresses PSP and PS2 ISOs to CSO or ZSO and restores them.
- `psx` builds PSP `EBOOT.PBP` files from PS1 games.
- `psp` and `vita` inspect and extract EBOOT.PBP and PKG files.
- `ps3` decrypts PS3 disc ISOs, and packs a PS3 game folder into ZAR and back. `chd compress` writes the ISOs to CHD.
- `ps4` converts fake-signed PS4 PKG files and unpacked game folders to ZAR, and a ZAR back to a folder.
- `ps5` packs a PS5 game folder into ZAR and back, and inspects PS5 packages and game folders.

For PS1 and PS2 discs as CHD, see [CD and DVD games to CHD](cd-dvd.md).

`info` on a PS1 or PS2 disc, plain or inside a CHD or CSO, shows the region its serial prefix names. `SLUS` and `SCUS` are NTSC-U. `SLES`, `SCES`, `SLED` and `SCED` are PAL. `SLPS`, `SLPM` and `SCPS` are NTSC-J. Other prefixes show no region.

| | |
|---|---|
| Recommended format | CSO for PSP ([PPSSPP](https://www.ppsspp.org/)). CHD for PS1, see [CD and DVD games to CHD](cd-dvd.md). CHD for PS3 with [RPCS3](https://rpcs3.net/) 0.0.44-20801 or newer. No RPCS3 release loads ZAR. ZAR for PS5 with [SharpEmu](https://github.com/sharpemu/sharpemu), which is experimental. See [Recommended formats](../formats.md#recommended-formats). |
| Key files | An encrypted PS4 PKG needs your [`ps4.keys`](../keys.md#ps4-ps4keys). Normal builds embed every other key. Keyless builds also need `psp.keys`, `vita.keys` or a PS3 disc key file. See [Builds without embedded keys](../keys.md#builds-without-embedded-keys). |
| CLI commands | [`cso`](#cso-command), [`ps3`](#ps3-command), [`ps4`](#ps4-command), [`ps5`](#ps5-command), [`psp`](#psp-command), [`psx`](#psx-command), [`vita`](#vita-command) |
| In the app | Compress, Extract, Verify, Convert > PSP / PS2. Extract, Convert > PSP. Extract > PS Vita. Convert > PS1. Convert, Extract, Verify > PS4. Compress, Extract, Verify > PS5. Decrypt, Compress, Extract, Verify > PlayStation 3. Compress > CD / DVD (PS3 to CHD) |

- [Compress an ISO to CSO or ZSO](#compress-an-iso-to-cso-or-zso)
- [Restore an ISO from CSO, ZSO or DAX](#restore-an-iso-from-cso-zso-or-dax)
- [Convert CSO or ZSO to and from CHD](#convert-cso-or-zso-to-and-from-chd)
- [Convert a PS1 game to a PSP EBOOT.PBP](#convert-a-ps1-game-to-a-psp-ebootpbp)
- [Build a multi-disc PS1 EBOOT.PBP](#build-a-multi-disc-ps1-ebootpbp)
- [Extract a PSP EBOOT.PBP or PKG](#extract-a-psp-ebootpbp-or-pkg)
- [Decrypt a PS3 disc ISO](#decrypt-a-ps3-disc-iso)
- [Compress a PS3 ISO to CHD](#compress-a-ps3-iso-to-chd)
- [Pack a PS3 game folder into ZAR](#pack-a-ps3-game-folder-into-zar)
- [Extract a PS3 ZAR to a folder](#extract-a-ps3-zar-to-a-folder)
- [Extract a PS Vita PKG](#extract-a-ps-vita-pkg)
- [Convert a PS4 PKG or folder to ZAR](#convert-a-ps4-pkg-or-folder-to-zar)
- [Extract a PS4 ZAR to a folder](#extract-a-ps4-zar-to-a-folder)
- [Pack a PS5 game folder into ZAR](#pack-a-ps5-game-folder-into-zar)
- [Extract a PS5 ZAR to a folder](#extract-a-ps5-zar-to-a-folder)

## Common tasks

### Compress an ISO to CSO or ZSO

Run `cso compress` on a PSP or PS2 `.iso`. It writes a `.cso` by default. CSO is for PSP and PPSSPP. Use `--format zso` for a ZSO, which PS2 uses through [Open PS2 Loader](https://github.com/ps2homebrew/Open-PS2-Loader).

```sh
# Write game.cso for PSP
rom-converto cso compress game.iso

# Write game.zso for Open PS2 Loader
rom-converto cso compress game.iso --format zso
```

To compress a cue/bin image's data track to CSO or ZSO, see [Convert a CUE/BIN to ISO, CSO or ZSO](cd-dvd.md#convert-a-cuebin-to-iso-cso-or-zso).

### Restore an ISO from CSO, ZSO or DAX

Run `cso decompress` to restore the original `.iso` from a `.cso`, `.zso` or `.dax`. Run `cso verify` to check a container first. `--full` decodes every block.

```sh
# Restore game.iso
rom-converto cso decompress game.cso

# Check every block of a ZSO
rom-converto cso verify game.zso --full
```

### Convert CSO or ZSO to and from CHD

Run `cso to-chd` to compress a `.cso`, `.zso` or `.dax` straight to `.chd`. It goes through a temporary ISO.

```sh
# CSO to CHD
rom-converto cso to-chd game.cso
```

To go the other way from a DVD-mode CHD, see [Convert a CHD to CSO or ZSO](cd-dvd.md#convert-a-chd-to-cso-or-zso).

### Convert a PS1 game to a PSP EBOOT.PBP

Run `psx to-pbp` on a `.cue` with raw 2352-byte sectors, a CD-mode `.chd`, or an `.m3u` playlist. It builds the `EBOOT.PBP` that the PSP's built-in PS1 emulator runs on custom firmware such as ARK. Copy the game folder it writes into `PSP/GAME` on the Memory Stick.

```sh
# Write a game folder named after the disc ID, in game_psp
rom-converto psx to-pbp game.cue

# Write straight to the Memory Stick
rom-converto psx to-pbp game.chd /Volumes/PSP/PSP/GAME

# Set the title the XMB shows
rom-converto psx to-pbp game.m3u --title "Game title"

# Write one EBOOT file for a tool that places it itself
rom-converto psx to-pbp game.chd game.pbp
```

### Build a multi-disc PS1 EBOOT.PBP

Pass an `.m3u` playlist of 2 to 5 discs to `psx to-pbp`. You get one EBOOT with **Switch Discs** in the HOME menu when the discs fit in 4 GiB and the build has embedded keys or a `psp.keys` that holds `psp_pops_multidisc_table`. Otherwise each disc becomes its own EBOOT, and the warning says why. See [Multi-disc sets](#multi-disc-sets).

```sh
# Build one EBOOT from a playlist of discs
rom-converto psx to-pbp game.m3u
```

### Extract a PSP EBOOT.PBP or PKG

Run `psp info` to read an `EBOOT.PBP`. Run `psp extract` to write its segments into a folder. Run `psp to-iso` to decrypt an `NPUMDIMG` EBOOT, or a PSN `.pkg`, into a plain ISO.

```sh
# Show PARAM.SFO fields, icon and segment layout
rom-converto psp info EBOOT.PBP

# Write PARAM.SFO, ICON0.PNG, ..., DATA.PSAR into ./out
rom-converto psp extract EBOOT.PBP ./out

# Decrypt an NPUMDIMG EBOOT to an ISO
rom-converto psp to-iso EBOOT.PBP game.iso

# Decrypt every EBOOT and package under a folder
rom-converto psp to-iso -R ./packages --output-dir ./iso
```

A build without embedded keys needs `--keys psp.keys`. See [Builds without embedded keys](../keys.md#builds-without-embedded-keys).

### Decrypt a PS3 disc ISO

Run `ps3 decrypt` to turn an encrypted PS3 ISO into a plain ISO. The disc key comes from `--key`, a `.dkey` or `.key` beside the ISO, `ps3_disc.keys`, or the built-in database. See [Key resolution](#key-resolution).

```sh
# Decrypt with the key found automatically
rom-converto ps3 decrypt game.iso

# Decrypt with an explicit disc key file
rom-converto ps3 decrypt game.iso --key game.dkey
```

For many ISOs at once, see [Batch conversion](../batch-conversion.md).

### Compress a PS3 ISO to CHD

CHD is the recommended format for PS3 discs. RPCS3 opens it in version 0.0.44-20801 or newer.

Run `chd compress` on a decrypted PS3 `.iso` to write a DVD-mode CHD. Add `--decrypt` to decrypt an encrypted ISO while compressing. This needs a disc key. See [PS3 ISO to CHD rules](#ps3-iso-to-chd-rules).

```sh
# Compress a decrypted PS3 ISO
rom-converto chd compress game.iso

# Decrypt while compressing
rom-converto chd compress game.iso --decrypt --key game.dkey
```

To convert a whole library, use [`organize`](../organize.md). It decrypts PS3 ISOs and compresses them to CHD by default.

### Pack a PS3 game folder into ZAR

Run `ps3 compress` on the folder of an unpacked, decrypted PS3 disc. It is the folder that holds `PS3_DISC.SFB` and `PS3_GAME`. The command writes one `.zar`, which RPCS3 mounts without unpacking once it supports the format. See [PS3 game folder to ZAR rules](#ps3-game-folder-to-zar-rules).

```sh
# Write BLES00000.zar beside the folder
rom-converto ps3 compress ./BLES00000

# Pack every game folder under a folder
rom-converto ps3 compress -R ./games --output-dir ./zar
```

### Extract a PS3 ZAR to a folder

Run `ps3 extract` to get the game folder back from a `.zar`. Run `ps3 verify` to check an archive for damage.

```sh
rom-converto ps3 verify BLES00000.zar
rom-converto ps3 extract BLES00000.zar ./BLES00000
```

### Extract a PS Vita PKG

Run `vita extract` to decrypt a PKG and write every file item into a folder. Run `vita info` to read a `.vpk` or PSN `.pkg` first.

```sh
# Show title, title ID, content ID and category
rom-converto vita info game.vpk

# Extract a PKG
rom-converto vita extract game.pkg ./out
```

A build without embedded keys needs `--keys vita.keys`. See [Builds without embedded keys](../keys.md#builds-without-embedded-keys).

### Convert a PS4 PKG or folder to ZAR

Run `ps4 to-zar` on a fake-signed `.pkg`, or on the folder of an unpacked game. It writes one `.zar`, which [shadPS4](https://shadps4.net/) mounts without unpacking. A game, its update and each add-on are separate, so convert each one.

```sh
# Write game.zar
rom-converto ps4 to-zar game.pkg

# Write CUSA00001.zar beside the folder
rom-converto ps4 to-zar ./CUSA00001

# shadPS4 finds an update by the game's archive name plus -UPDATE
rom-converto ps4 to-zar update.pkg game-UPDATE.zar

# Convert every .pkg under a folder
rom-converto ps4 to-zar -R ./packages --output-dir ./zar
```

An encrypted package needs your own PS4 key. Put a `ps4.keys` file that holds `ps4_pkg_entry_key_3` beside the package or in the config folder, or pass it with `--keys`. See [PS4 ps4.keys](../keys.md#ps4-ps4keys). A game folder needs no key.

### Extract a PS4 ZAR to a folder

Run `ps4 extract` to get the game folder back from a `.zar`, for example to add a mod. Run `ps4 verify` to check an archive for damage.

```sh
rom-converto ps4 verify game.zar
rom-converto ps4 extract game.zar ./game
```

### Pack a PS5 game folder into ZAR

Run `ps5 compress` on the folder of an unpacked, decrypted PS5 game. It is the folder that holds `eboot.bin` and `sce_sys/param.json`. The command writes one `.zar`, which SharpEmu opens without unpacking it. SharpEmu is an experimental PS5 emulator for [Windows and Linux](https://github.com/sharpemu/sharpemu), with a [macOS build](https://github.com/sharpemu/sharpemu-mac). See [PS5 game folder to ZAR rules](#ps5-game-folder-to-zar-rules).

```sh
# Write PPSA00000.zar beside the folder
rom-converto ps5 compress ./PPSA00000

# Pack every game folder under a folder
rom-converto ps5 compress -R ./games --output-dir ./zar
```

### Extract a PS5 ZAR to a folder

Run `ps5 extract` to get the game folder back from a `.zar`. Run `ps5 verify` to check an archive for damage.

```sh
rom-converto ps5 verify PPSA00000.zar
rom-converto ps5 extract PPSA00000.zar ./PPSA00000
```

## Desktop app

### PSP and PS2 files in the app

**PSP / PS2** under Convert takes `.iso`, `.cso`, `.zso` and `.dax` files. A plain `.iso` runs `chd compress`. Everything else runs `cso to-chd`. The CLI echo and the Dry run command show the command for the first queued file.

An archive on this page is decoded as CSO, ZSO or DAX. An archive that holds only an `.iso` fails with "no matching image". Queue it on **CD / DVD** under Compress instead.

### PS3 to CHD in the app

Compress to CHD takes a decrypted PS3 `.iso` and writes a DVD-mode CHD. The page refuses an encrypted PS3 ISO unless **Decrypt PS3** is on. That toggle decrypts while compressing. It does nothing for other consoles.

It needs a disc key from the built-in database, or a `.dkey`, `.key` or `ps3_disc.keys` in the search folders. The 3k3y, RPCS3 and memory rules are the same as in [PS3 ISO to CHD rules](#ps3-iso-to-chd-rules). Inspect shows the PS3 title, title ID, region, version, icon and root files of a PS3 CHD, and its decrypted state when its disc key is found.

### PS3 decrypt in the app

**Skip verification probe** cannot be combined with **Delete originals after success**. It also cannot be combined with Recursive and a key file. The job fails with an error.

### PS3 folders and ZAR in the app

**PlayStation 3** under Compress takes PS3 game folders. **PlayStation 3** under Extract and Verify takes the `.zar` files.

- Drop the game folder itself, the one that holds `PS3_DISC.SFB`, and it is one job.
- With **Recursive** on, any other folder is searched, and each game folder in it becomes its own job.

### PS4 packages and folders in the app

**PS4** under Convert takes `.pkg` files and unpacked game folders. **PS4** under Extract and Verify takes the `.zar` files.

- **ps4.keys** is the `--keys` file. Leave it empty to use the `ps4.keys` beside the package or in the config folder.
- Drop the game folder itself, the one that holds `sce_sys`. A folder that holds `sce_sys/param.sfo` is one job, even when it also holds `.pkg` files.
- Any other folder is scanned, and each `.pkg` in it becomes its own job.

### PS5 folders and ZAR in the app

**PS5** under Compress takes PS5 game folders. **PS5** under Extract and Verify takes the `.zar` files.

- Drop the game folder itself, the one that holds `eboot.bin` and `sce_sys/param.json`, and it is one job.
- With **Recursive** on, any other folder is searched, and each game folder in it becomes its own job.
- A PS4 title folder that also holds a `param.json` is staged too, and its job fails. The CLI skips it.

### PS1 EBOOT conversion

**PS1** under Convert takes a `.cue` or a CD-mode `.chd`, plain or inside an archive. It also takes a plain `.m3u` playlist. A playlist inside an archive is refused. Drop the playlist instead of a folder: the page has no recursive folder scan, because a folder that holds a playlist and its cue sheets would build each disc twice.

The page writes one game folder per EBOOT into the picked directory, such as `PSP/GAME`. Without one, it writes into `<stem>_psp` beside the input. Copy those folders into `PSP/GAME`.

The options match `psx to-pbp`: compression, title, disc ID, and the boot image, icon and background. Images may be PNG or JPEG files up to 8192 pixels on a side and 64 MiB.

## Format notes

### PS1 EBOOTs for the PSP

`psx to-pbp` builds the `EBOOT.PBP` that the PSP's built-in PS1 emulator runs on custom firmware such as ARK.

| Topic | Behaviour |
|---|---|
| Inputs | PS1 discs only. PS2 and PSP discs are refused. See [Input limits](#input-limits). |
| Disc ID | Read from `SYSTEM.CNF`. The PSP names the save folder after it. Discs whose boot file is not named like a serial (homebrew `PSX.EXE`) need `--disc-id`. |
| Encoding | Deflate (default) or stored. Both are deflate-framed, because a block stored raw never boots. A block that deflate cannot shrink is written stored. |
| Audio tracks | Kept as raw CD audio in the image. See [Audio tracks](#audio-tracks). |
| Multi-disc | Up to 5 discs in one EBOOT. See [Multi-disc sets](#multi-disc-sets). |
| Limits | 32,256 blocks (1.13 GiB) per disc. 4 GiB per EBOOT, the FAT32 file limit. |
| Not written | Sony's boot logo, encrypted footer, `KEYS.BIN`, and the per-block SHA-1. None is needed on custom firmware. |

#### Input limits

- Tracks must be raw 2352-byte sectors (`MODE2/2352`, `MODE1/2352`, `AUDIO`).
- `MODE1/2048` images, non-`BINARY` files, and `PREGAP`/`POSTGAP` silence that is not in the files are refused.
- The first track must be data and start the image, so a stored pregap before it is refused.
- At most 99 tracks, numbered 1 to 99.
- At most 99:59:74 (449,849 sectors).

#### Audio tracks

Audio tracks stay raw CD audio in the image. Custom firmware such as ARK re-enables it. Without that patch, the PSP's emulator plays silence instead in homemade EBOOTs. The lead-out sits at the true end of the disc, so the last track plays to its end.

#### Multi-disc sets

A playlist of 2 to 5 discs becomes one EBOOT with **Switch Discs** in the HOME menu. Two conditions apply:

- The discs fit in 4 GiB.
- The build has embedded keys, or a `psp.keys` file holds `psp_pops_multidisc_table` (see [Key files](../keys.md)).

Saves stay on disc 1's memory card across a switch.

Otherwise every disc becomes its own EBOOT, titled `<TITLE> (Disc N)`. All carry disc 1's ID, so they share one memory card. Save before a disc change, quit, and start the next disc's EBOOT. The command warns when it falls back to this.

The [POPS and EBOOT reference](https://github.com/chiva/skiff/blob/main/docs/development/pops.md) describes the format and the multi-disc table.

### PS3 ISO to CHD rules

These rules apply when `chd compress` (or the app's Compress to CHD page) reads a PS3 ISO.

- A decrypted PS3 `.iso` (`PS3_DISC.SFB` in the root) is written as a DVD-mode CHD with 2048-byte units. The default is a 4096-byte hunk and the lzma, zlib, huff, flac codecs.
- RPCS3 opens that CHD in version 0.0.44-20801 or newer.
- `organize` follows these rules and turns `--decrypt` on, unless `--no-decrypt` is given. See [Targets by console](../organize-reference.md#targets-by-console).
- An encrypted PS3 ISO is refused unless `--decrypt` is given. `--decrypt` needs a disc key (`--key`, a `.dkey` or `.key` beside the ISO, `ps3_disc.keys`, or the embedded database). See [Key files](../keys.md).
- `--decrypt` is ignored for other consoles. `--cd` on a PS3 ISO is refused.
- An ISO found to be partly decrypted is refused. Some of them are only found with `--decrypt` and a disc key.
- A 3k3y image the key shows to be only partly decrypted is refused. An image that still holds encrypted regions needs `--decrypt`.
- Without `--decrypt`, a 3k3y image whose regions are already decrypted (for example one written by `ps3 decrypt`) is accepted. Its watermark holds the 3k3y key data.
- That watermark is zeroed in the CHD in two cases. A key for this disc finds no region still encrypted, or the regions marked encrypted read as plain data. Otherwise the image is compressed as is, watermark included.
- The CHD map for a 50 GB disc takes about 400 MB of memory while compressing (twice that at `--hunk-size 2048`).
- `info` on a PS3 CHD shows the same disc fields and root file list as on the ISO. It probes the encryption state the same way, with the disc key found the same way: `--key`, a `.dkey` or `.key` beside the CHD (or beside the archive it was read from), `ps3_disc.keys`, or the embedded database. Without a key the state stays open, since other tools write an encrypted ISO to CHD as it is. A PS3 CSO shows no encryption state.

### PS3 game folder to ZAR rules

- A folder needs `PS3_DISC.SFB` and `PS3_GAME/PARAM.SFO` inside. A game installed from a PSN `.pkg` has no `PS3_DISC.SFB` and is refused.
- RPCS3 opens a `.zar` only in builds with ZArchive support (RPCS3 PR 19437, not in a release yet).
- The files must come from a decrypted disc. `ps3 compress` does not check that. For an ISO, use [`chd compress`](#compress-a-ps3-iso-to-chd).
- Every file and folder is packed as it is, empty folders included. A folder that holds a symbolic link or a special file is refused, and so is an output path inside the folder.
- `OUTPUT` defaults to the folder's whole name with `.zar` appended, so `Game v1.02` gives `Game v1.02.zar`.
- A folder that holds several games is refused without `-R`. `-R` packs each game folder it finds. It does not look inside a game folder or follow links.
- With `--delete-source`, the whole folder goes. A ZAR has no output check, so `--verify-after` keeps the folder.

### PS5 game folder to ZAR rules

- A folder needs `eboot.bin` and `sce_sys/param.json` inside. An add-on folder has no `eboot.bin` and is refused.
- A PS4 title folder is refused even when it also holds a `param.json`, and `-R` skips it. Use [`ps4 to-zar`](#ps4-command).
- The files of the folder sit at the root of the archive.
- The files must be decrypted. `ps5 compress` does not check that.
- A PS5 `.pkg` is not converted. It is inspect-only.
- Files, links, output paths and names, `-R` and `--delete-source` follow the [PS3 rules](#ps3-game-folder-to-zar-rules).
- With `--delete-source`, a folder whose files were added or changed while it was packed stays. See [When a source is kept](../technical.md#when-a-source-is-kept).

### CSO and ZSO

CSO is a CISO v1 container. ZSO uses LZ4 blocks. Both are block-compressed ISO storage. Pick one with `cso compress --format cso` or `--format zso`. Check the target software's documentation for the formats it supports.

## Command reference

### `cso` command

```sh
rom-converto cso <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [OUTPUT]` | Compress an `.iso` to `.cso` (default) or `.zso`. |
| `decompress <INPUT> [OUTPUT]` | Restore the original `.iso` from a `.cso`/`.zso`/`.dax`. |
| `verify <INPUT>` | Validate the container structure. `--full` decodes every block. |
| `to-chd <INPUT> [OUTPUT]` | Compress a `.cso`/`.zso`/`.dax` straight to `.chd`, through a temporary ISO. |
| `info <INPUT>` | Inspect CSO/ZSO/DAX metadata. See [info](../library-tools.md#info-command). |

| Flag | Applies to | Description |
|---|---|---|
| `--format <cso\|zso>` | `compress` | Output container: CSO for PSP/PPSSPP, ZSO for PS2 via Open PS2 Loader. |
| `--block-size <BYTES>` | `compress` | Block size, a power of two. Defaults to 2048 (16384 for 2 GiB+ inputs). |
| `--dvd` / `--cd` | `to-chd` | Override the auto-detected mode of the decoded ISO (CD mode needs a cue sheet). |
| `--hunk-size <BYTES>` | `to-chd` | DVD hunk size, a multiple of 2048. Defaults to 4096, or 2048 for detected PSP images. |
| `-c, --codecs <LIST>` | `to-chd` | Up to four comma-separated CHD codecs. Uses the same values and defaults as `chd compress`. |
| `-l, --level <LEVEL>` | `to-chd` | Compression level 1..=22. Zlib and LZMA cap at 9. |
| `--output-template <TEMPLATE>` | `compress`, `decompress`, `to-chd` | Build output paths from metadata tokens. See [Output path templates](../cli.md#output-path-templates). |
| `--output-dir <DIR>` | `compress`, `decompress`, `to-chd` | Write outputs under this directory instead of beside each input. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `--full` | `verify` | Decode every block instead of only checking the index. |
| `--delete-source` | `compress`, `decompress` | Delete the input after its output was written. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion). |
| `--verify-after` | `compress`, `decompress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion). |

**Notes**

- Defaults are compatible with [maxcso](https://github.com/unknownbrackets/maxcso): 2 KiB blocks (16 KiB for 2 GiB+ inputs), automatic index shift for large images, and a per-block store-raw fallback.
- `to-chd` decodes to a temporary ISO next to the output. It then runs the same disc-to-CHD writer as `chd compress`, so any embedded GAME/NAME tags match a direct build. It always removes the temporary ISO afterward, whether the run succeeds, fails, or is cancelled.
- `decompress`, `verify`, `to-chd` and `info` also accept legacy `.dax` (PSP) input. The container is detected by its magic, not its extension. DAX is decode-only, so `compress` still writes CSO or ZSO only.

### `ps3` command

```sh
rom-converto ps3 <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `decrypt <INPUT> [OUTPUT]` | Decrypt an encrypted PS3 ISO into a plain ISO. |
| `compress <INPUT> [OUTPUT]` | Pack a PS3 game folder into a `.zar`. |
| `extract <INPUT> [OUTPUT_DIR]` | Extract a `.zar` back into a game folder. |
| `verify <INPUT>` | Check a `.zar` against its stored SHA-256 and decode every block. |
| `info <INPUT>` | Inspect the metadata of a PS3 disc, game folder or `.zar`. See [info](../library-tools.md#info-command). |

| Flag | Applies to | Description |
|---|---|---|
| `--key <FILE>` | `decrypt` | Disc key file (`.dkey`, `.key`) or disc key list. Optional, see [Key resolution](#key-resolution). Works with `--recursive`. |
| `--skip-probe` | `decrypt` | Skip the encryption and key verification probe (use if a correct key is rejected). See [Notes on `ps3`](#notes-on-ps3). |
| `--output-dir <DIR>` | `decrypt`, `compress` | Write outputs under this directory instead of beside each input. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `--output-template <TEMPLATE>` | `decrypt`, `compress` | Output path template applied per file. See [Output path templates](../cli.md#output-path-templates). |
| `--output-dir <DIR>` | `extract` | Folder the template result goes in. Requires `--output-template`. Conflicts with the positional `OUTPUT_DIR`. Defaults to the current directory. |
| `--output-template <TEMPLATE>` | `extract` | Name the output folder from metadata tokens, with an empty `{ext}`. `OUTPUT_DIR` is not needed. See [Output path templates](../cli.md#output-path-templates) and [Template conflict rules](../cli.md#template-conflict-rules). |
| `-R, --recursive` | `decrypt`, `compress` | Decrypt every `.iso`, or pack every game folder, found in `INPUT` and its subdirectories. See [Batch conversion](../batch-conversion.md). |
| `--max-depth <N>` | `decrypt`, `compress` | Maximum directory depth under `--recursive`. 1 = top level only. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `--on-conflict`, `-f` | `decrypt`, `compress` | See [Conflict policy](../cli.md#conflict-policy). |
| `--report <FILE>` | `decrypt`, `compress` | Write a run report. See [Run reports](../cli.md#run-reports). |
| `--delete-source` | `decrypt`, `compress` | Delete the input after its output was written. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion). |
| `--verify-after` | `decrypt`, `compress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion). |

#### Notes on `ps3`

- The disc alternates plain and encrypted sector regions. Encrypted regions are AES-128-CBC decrypted with the per-disc data key.
- The output covers the region table's sector span. Trailing padding past it is not copied.
- `--skip-probe` is not allowed with `--delete-source`, or with `--recursive` and `--key`. With a `--key` file, the one unlabeled key in it is used for the disc.
- `--delete-source` removes the `<name>.dkey` or `<name>.key` only when the disc's key came from that file and it holds one key. See [What counts as the source](../technical.md#what-counts-as-the-source).
- `info --save-icon <DIR>` writes the `ICON0.PNG` icon as `<title_id>.png`. No key is needed to read it.
- `info` also reads a game folder or a `.zar` of one. The JSON field `source` is `disc`, `folder` or `zar`. A folder and a `.zar` have no region table, so the text leaves its rows out. In JSON they are 0, and `size_bytes` is the size on disk.
- The generic `info` command and `ps3 info --json` also return `PS3_GAME/PIC1.PNG` as the background. The `ps3 info` text output leaves it out. See [JSON output](../library-tools.md#json-output).

#### Key resolution

The data key is resolved in order:

1. Explicit `--key` (used alone).
2. A sibling `<input>.dkey` or `<input>.key`.
3. `ps3_disc.keys` in the search folders.
4. The built-in disc key database, looked up by the disc's title ID.

A list file is matched by label first, and the sector probe picks the key. See [PS3 disc keys](../keys.md#ps3-disc-keys).

### `ps4` command

```sh
rom-converto ps4 info <INPUT> [--json] [--save-icon DIR]
rom-converto ps4 to-zar <INPUT> [OUTPUT] [-R] [--output-dir DIR] [--output-template TEMPLATE]
rom-converto ps4 extract <INPUT> [OUTPUT_DIR] [--output-template TEMPLATE]
rom-converto ps4 verify <INPUT>
```

`to-zar` takes `--keys <FILE>` (`ps4.keys` or another console key file). Without it, `ps4.keys` is searched for beside the input, then in the other [search folders](../keys.md#search-order).

| Flag | Applies to | Description |
|---|---|---|
| `--output-template <TEMPLATE>` | `to-zar` | Build the output path from metadata tokens. See [Output path templates](../cli.md#output-path-templates). Conflicts with `OUTPUT`. |
| `--output-dir <DIR>` | `to-zar` | Write outputs under this directory instead of beside each input. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `-R, --recursive` | `to-zar` | Convert every `.pkg` found in `INPUT` and its subdirectories. See [Batch conversion](../batch-conversion.md). |
| `--max-depth <N>` | `to-zar` | Maximum directory depth under `--recursive`. 1 = top level only. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `--output-template <TEMPLATE>` | `extract` | Name the output folder from metadata tokens, with an empty `{ext}`. `OUTPUT_DIR` is not needed. See [Output path templates](../cli.md#output-path-templates) and [Template conflict rules](../cli.md#template-conflict-rules). |
| `--output-dir <DIR>` | `extract` | Folder the template result goes in. Requires `--output-template`. Conflicts with the positional `OUTPUT_DIR`. Defaults to the current directory. |
| `--on-conflict`, `-f`, `--report` | `to-zar` | See [Conflict policy](../cli.md#conflict-policy) and [Run reports](../cli.md#run-reports). |

**Notes**

- `to-zar` packs the files of a title into one ZArchive. The game's files sit at the root of the archive. The files a package keeps outside its file system, such as `param.sfo`, icons and trophies, go under `sce_sys`.
- `OUTPUT` defaults to the package's name with `.zar` in place of `.pkg`. For a folder, `.zar` is appended to the whole name, so `Game v1.02` gives `Game v1.02.zar`.
- A folder needs `sce_sys/param.sfo` inside. Every file and folder is packed as it is, empty folders included. A folder that holds a symbolic link or a special file is refused, and so is an output path inside the folder.
- A folder that holds several titles is refused. Convert each title folder on its own. `-R` picks up `.pkg` files only.
- An encrypted package needs `ps4_pkg_entry_key_3` in every build. See [PS4 ps4.keys](../keys.md#ps4-ps4keys).
- Only fake-signed packages (fPKG) convert. A package from the PlayStation Store is locked to an account and fails with an error that says so.
- `license.dat` is kept, since shadPS4 reads an add-on's entitlement key from it. `license.info` is left out when it is encrypted with a key no tool has, as it usually is. Any other entry with no name, or encrypted with a key no tool has, is left out with a warning.
- An add-on that only unlocks content holds no files of its own. Its archive has `sce_sys` alone.
- `extract` writes every file and folder of a `.zar` into `OUTPUT_DIR`, empty folders included. The archive cannot be turned back into a `.pkg`.
- `verify` checks a `.zar` against its stored SHA-256 and decodes every block.
- `info` reads a `.pkg`, a title folder, or a `.zar` of one. The JSON field `source` is `package`, `folder` or `zar`. A folder and a `.zar` have no package header, so the text leaves its rows out. In JSON they are 0 or empty, and `package_size` equals `file_size`, the size on disk.
- A folder that holds `sce_sys/param.sfo` is read as PS4 when its `CATEGORY` is a PS4 one and nothing in it names the PS Vita. Save data (`sd`) is not a title.

### `ps5` command

```sh
rom-converto ps5 info <INPUT> [--json] [--save-icon DIR]
rom-converto ps5 compress <INPUT> [OUTPUT] [-R] [--output-dir DIR] [--output-template TEMPLATE]
rom-converto ps5 extract <INPUT> [OUTPUT_DIR] [--output-template TEMPLATE]
rom-converto ps5 verify <INPUT>
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [OUTPUT]` | Pack a PS5 game folder into a `.zar`. |
| `extract <INPUT> [OUTPUT_DIR]` | Extract a `.zar` back into a game folder. |
| `verify <INPUT>` | Check a `.zar` against its stored SHA-256 and decode every block. |
| `info <INPUT>` | Inspect the metadata of a PS5 `.pkg`, game folder or `.zar`. See [info](../library-tools.md#info-command). |

| Flag | Applies to | Description |
|---|---|---|
| `--output-dir <DIR>` | `compress` | Write outputs under this directory instead of beside each input. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `--output-template <TEMPLATE>` | `compress` | Output path template applied per folder. See [Output path templates](../cli.md#output-path-templates). |
| `--output-dir <DIR>` | `extract` | Folder the template result goes in. Requires `--output-template`. Conflicts with the positional `OUTPUT_DIR`. Defaults to the current directory. |
| `--output-template <TEMPLATE>` | `extract` | Name the output folder from metadata tokens, with an empty `{ext}`. `OUTPUT_DIR` is not needed. See [Output path templates](../cli.md#output-path-templates) and [Template conflict rules](../cli.md#template-conflict-rules). |
| `-R, --recursive` | `compress` | Pack every game folder found in `INPUT` and its subdirectories. See [Batch conversion](../batch-conversion.md). |
| `--max-depth <N>` | `compress` | Maximum directory depth under `--recursive`. 1 = top level only. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `--on-conflict`, `-f`, `--report` | `compress` | See [Conflict policy](../cli.md#conflict-policy) and [Run reports](../cli.md#run-reports). |
| `--delete-source`, `--verify-after` | `compress` | Delete the input after its output was written. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion). |

**Notes**

- `info` reads a `.pkg`, a game folder, or a `.zar` of one. The JSON `kind` is `ps5_pkg`, and the field `source` is `package`, `folder` or `zar`.
- A folder and a `.zar` have no package header, so the text leaves its rows out. In JSON they are 0 or empty, and `package_size` equals `file_size`, the size on disk.
- The title, title ID, content ID and versions come from `sce_sys/param.json`. The icon is `sce_sys/icon0.png`, and the background is `sce_sys/pic0.png`.
- A folder or `.zar` that holds a PS4 `sce_sys/param.sfo` is read as a [PS4 title](#ps4-command).
- None of these commands needs a key.

### `psp` command

```sh
rom-converto psp info <INPUT> [--json] [--save-icon DIR]
rom-converto psp extract <INPUT> [OUTPUT_DIR] [--output-template TEMPLATE]
rom-converto psp to-iso <INPUT> [OUTPUT] [-R] [--output-dir DIR] [--output-template TEMPLATE]
```

`psp to-iso` takes `--keys <FILE>` (`psp.keys` or another console key file). See [Key files](../keys.md).

| Flag | Applies to | Description |
|---|---|---|
| `--output-template <TEMPLATE>` | `extract`, `to-iso` | Build the output path from metadata tokens. See [Output path templates](../cli.md#output-path-templates). Conflicts with an explicit output. On `extract` the template names the folder, so `OUTPUT_DIR` is not needed. |
| `--output-dir <DIR>` | `extract` | Folder the template result goes in. Requires `--output-template`. Conflicts with the positional `OUTPUT_DIR`. Defaults to the current directory. |
| `--output-dir <DIR>` | `to-iso` | Write outputs under this directory instead of beside each input. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `-R, --recursive` | `to-iso` | Convert every `.pbp` and `.pkg` found in `INPUT` and its subdirectories. See [Batch conversion](../batch-conversion.md). |
| `--max-depth <N>` | `to-iso` | Maximum directory depth under `--recursive`. 1 = top level only. See [Common output and batch flags](../cli.md#common-output-and-batch-flags). |
| `--on-conflict`, `-f`, `--report` | `to-iso` | See [Conflict policy](../cli.md#conflict-policy) and [Run reports](../cli.md#run-reports). |

**Notes**

- `info` on an `EBOOT.PBP` reports the `PARAM.SFO` fields, the embedded icon, the `PIC1.PNG` background, the segment layout, and what `DATA.PSAR` holds (`NPUMDIMG` is an encrypted PSN image). See [JSON output](../library-tools.md#json-output) for the `display` block.
- For a PS1 EBOOT, `info` also lists every disc with its own serial, title, offset and size, read from each disc's header. `PARAM.SFO` names only disc 1.
- `extract` writes each present segment (`PARAM.SFO`, `ICON0.PNG`, ..., `DATA.PSAR`) into `OUTPUT_DIR` under its standard name. `DATA.PSAR` is written as stored, so it stays encrypted for an `NPUMDIMG` image.
- `rom-converto info` also reads a folder. A game folder that holds an `EBOOT.PBP` reads as that EBOOT. A folder of game folders, the way `psx to-pbp` writes them, reads as the first game by name. `info --batch` reads each of its games instead. A folder of the segments `psp extract` writes reads the same fields as the EBOOT, but the PBP version and segment offsets are unknown.
- `to-iso` decrypts an `NPUMDIMG` EBOOT into a plain ISO, and also accepts a PSN `.pkg` directly, reading the EBOOT out of the decrypted package. `OUTPUT` defaults to `<INPUT>.iso`. With `-R`, a PS1 Classic, or a `.pkg` of another console, fails and the run goes on with the next file.

### `psx` command

```sh
rom-converto psx to-pbp <INPUT> [OUTPUT] [--compression deflate|stored] [--title TITLE]
                        [--disc-id ID] [--splash IMAGE] [--icon0 IMAGE] [--pic1 IMAGE]
```

`to-pbp` takes `--keys <FILE>` (`psp.keys` or another console key file). See [Key files](../keys.md).

| Option | Description |
|---|---|
| `--compression <deflate\|stored>` | `deflate` (default) writes a smaller EBOOT. `stored` keeps every sector unchanged, so the EBOOT is about the size of the disc image. |
| `--title <TITLE>` | Name the XMB shows. Defaults to the input file name without its extensions. |
| `--disc-id <ID>` | Disc ID such as `SLUS-99999`, for a disc whose `SYSTEM.CNF` names none. It also overrides the one `SYSTEM.CNF` names. |
| `--splash <IMAGE>` | Image shown while the game starts (480x272), in place of the built-in one. |
| `--icon0 <IMAGE>` | XMB icon (144x80), such as the game's cover. |
| `--pic1 <IMAGE>` | XMB background (480x272). |
| `--output-template <TEMPLATE>` | Name the output folder from metadata tokens, with an empty `{ext}`. See [Output path templates](../cli.md#output-path-templates). Conflicts with `OUTPUT`. See [Template conflict rules](../cli.md#template-conflict-rules). |
| `--output-dir <DIR>` | Folder the template result goes in. Requires `--output-template`. Conflicts with `OUTPUT`. Defaults to the current directory. |
| `--on-conflict`, `-f`, `--report` | See [Conflict policy](../cli.md#conflict-policy) and [Run reports](../cli.md#run-reports). `rename` is rejected. |

**Notes**

- `INPUT` is a `.cue` with raw 2352-byte sectors, a CD-mode `.chd`, or an `.m3u` playlist of either. A playlist entry is relative to the playlist's folder (`..` included) or an absolute path. A playlist over 1 MiB is refused.
- A cue or CHD may sit inside an archive. A playlist may not, since only one member and a cue sheet's tracks are extracted from an archive.
- It writes one game folder per EBOOT, named after the disc ID, into the folder `OUTPUT` (default `<INPUT>_psp` next to the input). Copy those folders into `PSP/GAME` on the Memory Stick, or pass `PSP/GAME` as `OUTPUT` to write there directly.
- An `OUTPUT` ending in `.pbp` that is not a folder is written as that one file, for a tool that places the EBOOT itself. The PSP only runs it as `EBOOT.PBP` in a folder of its own. A set that needs one EBOOT per disc is refused for an output file. The error says why: more than 5 discs, no multi-disc table (it names the key to add), or over 4 GiB.
- `--on-conflict` applies to this game's EBOOTs, not to the folder, so other games in it are never a conflict. `skip` keeps the game's existing EBOOT, `error` refuses it, and `overwrite` replaces it. `overwrite-invalid` acts as `skip`, since an EBOOT is not verified. The folder is never emptied.
- Images may be PNG or JPEG files up to 8192 pixels on a side and 64 MiB. A PNG already at the listed size and under 1 MiB is kept as it is. Any other image is scaled to fit, keeping its aspect ratio, and centred. It sits on a transparent icon, or on black for the two full-screen images.
- Multi-disc playlists follow [Multi-disc sets](#multi-disc-sets).
- If any disc fails, none of the set's EBOOTs is written. Existing ones stay as they were, and a folder the run created is removed again. An empty `EBOOT.PBP`, which a run killed while publishing can leave, counts as missing and is replaced.
- A CHD is extracted to a private folder in the system temp folder (`TMPDIR`) first and removed afterwards. The run stops before extracting when that disk lacks the room. The disc IDs, `--disc-id`, the images and each CHD's tracks are all checked before any CHD is extracted.
- Only the sectors are converted. Subchannel data is not read, such as the LibCrypt `.sbi` files some PAL discs need. A game that checks for LibCrypt may fail after it boots.
- A LibCrypt PAL set split into one EBOOT per disc boots discs 2 and up under disc 1's ID. Older custom firmware uses that ID to pick the LibCrypt key.

For example commands, see [Convert a PS1 game to a PSP EBOOT.PBP](#convert-a-ps1-game-to-a-psp-ebootpbp).

### `vita` command

```sh
rom-converto vita info <INPUT> [--json] [--save-icon DIR]
rom-converto vita extract <INPUT> [OUTPUT_DIR] [--output-template TEMPLATE]
```

`extract` takes `--keys <FILE>` (`vita.keys` or another console key file). See [Key files](../keys.md).

| Flag | Applies to | Description |
|---|---|---|
| `--output-template <TEMPLATE>` | `extract` | Name the output folder from metadata tokens, with an empty `{ext}`. `OUTPUT_DIR` is not needed. See [Output path templates](../cli.md#output-path-templates) and [Template conflict rules](../cli.md#template-conflict-rules). |
| `--output-dir <DIR>` | `extract` | Folder the template result goes in. Requires `--output-template`. Conflicts with the positional `OUTPUT_DIR`. Defaults to the current directory. |

**Notes**

- `info` reads a `.vpk` (title, title ID, content ID, category, item counts, bubble icon) or a PSN `.pkg`. The `.pkg` variants, including PSP and PS3, are described under [info](../library-tools.md#info-command).
- For a PSN `.pkg`, `info` also shows the version, app version and system version from the package's `PARAM.SFO`. The system version is `PS3_SYSTEM_VER` on PS3, `PSP_SYSTEM_VER` on PSP and `PSP2_DISP_VER` on Vita.
- `extract` decrypts a PKG with its embedded key index. It writes every file item into `OUTPUT_DIR`, keeping the paths from the item table.
- Vita file items stay PFS-encrypted as stored. The package structure and plaintext items extract as-is.
- `info` also reads a Vita title folder that holds `sce_sys/param.sfo`, such as the one `extract` writes. It shows the same fields as for a `.vpk` when `param.sfo` and the images are plaintext, as in a decrypted dump. A [PS4 title folder](#ps4-command) is not read as Vita.
- On `extract` output, `info` shows only the file count and size. `extract` keeps `param.sfo`, `icon0.png` and `pic0.png` PFS-encrypted and writes no license or package header, so no plaintext title or title ID is left in the folder. Run `info` on the `.pkg` for those.
