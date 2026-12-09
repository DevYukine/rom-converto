# GameCube and Wii: RVZ, ISO, WBFS, GCZ, WIA and NKit

rom-converto compresses GameCube and Wii disc images to Dolphin's RVZ, converts between ISO, WBFS, GCZ, WIA and RVZ, and migrates legacy GCZ, WIA and NKit images to RVZ. The CLI commands are `dol` (GameCube) and `rvl` (Wii). `rvl` also turns Wii CDN title dumps into `.wad` files.

| | |
|---|---|
| Recommended format | RVZ, for Dolphin. See [Recommended formats](../formats.md#recommended-formats). |
| Key files | None in normal builds, which embed the Wii common key. [Keyless builds](../keys.md#builds-without-embedded-keys) need `wii.keys` or `common-key.bin`. A ticketless `cdn-to-wad` title also needs `wiiu_title_key_secret` and `wiiu_title_key_password`. |
| CLI commands | [`dol`](#dol-command), [`rvl`](#rvl-command) |
| In the app | Compress, Convert, Extract, Verify > GameCube or Wii. Tools > Convert CDN to WAD |

- [Compress a GameCube ISO to RVZ](#compress-a-gamecube-iso-to-rvz)
- [Compress a Wii ISO or WBFS to RVZ](#compress-a-wii-iso-or-wbfs-to-rvz)
- [Restore an RVZ to ISO](#restore-an-rvz-to-iso)
- [Convert between ISO, WBFS, GCZ, WIA and RVZ](#convert-between-iso-wbfs-gcz-wia-and-rvz)
- [Migrate legacy GCZ, WIA and NKit images to RVZ](#migrate-legacy-gcz-wia-and-nkit-images-to-rvz)
- [Verify a disc image](#verify-a-disc-image)
- [Convert Wii CDN content to WAD](#convert-wii-cdn-content-to-wad)
- [Convert a whole folder](#convert-a-whole-folder)

## Common tasks

### Compress a GameCube ISO to RVZ

`dol compress` turns a GameCube `.iso` or `.gcm` into Dolphin's `.rvz`. Omit the output to write it beside the input.

```sh
# Compress a GameCube disc image to RVZ at the default level
rom-converto dol compress game.iso

# Use a lower Zstandard level and a custom output path
rom-converto dol compress game.iso game.rvz --level 10
```

### Compress a Wii ISO or WBFS to RVZ

`rvl compress` turns a Wii `.iso` or `.wbfs` into `.rvz`. For how the RVZ output compares to Dolphin's encoder, see [RVZ and legacy Nintendo disc containers](#rvz-and-legacy-nintendo-disc-containers).

```sh
# Compress a Wii disc image to RVZ
rom-converto rvl compress game.wbfs

# Delete the ISO only after the RVZ passed its check
rom-converto rvl compress game.iso --delete-source --verify-after
```

See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) for when a source is kept.

### Restore an RVZ to ISO

`dol decompress` restores RVZ, GCZ or NKit GCZ to `.iso`. `rvl decompress` also restores WIA and WBFS, and writes `.wbfs` when the output name ends in `.wbfs`. Use `convert` for NKit ISO input.

```sh
# Restore a GameCube RVZ to ISO
rom-converto dol decompress game.rvz

# Restore a Wii RVZ to WBFS
rom-converto rvl decompress game.rvz game.wbfs
```

Restoring WBFS or NKit rebuilds omitted data rather than preserving the original container's bytes.

### Convert between ISO, WBFS, GCZ, WIA and RVZ

`dol convert` reads ISO, GCM, RVZ, GCZ and NKit and writes ISO, GCZ or RVZ. `rvl convert` reads ISO, WBFS, RVZ, GCZ, WIA and NKit and writes ISO, WBFS, GCZ, WIA or RVZ. Pick the target with `--format`, or with the output extension.

```sh
# Convert a Wii RVZ to WBFS
rom-converto rvl convert game.rvz --format wbfs

# Write a Wii WIA with LZMA2 (WIA output is Wii-only)
rom-converto rvl convert game.iso game.wia --compression lzma2

# Write a GameCube GCZ with 64 KiB blocks
rom-converto dol convert game.iso game.gcz --block-size 65536
```

### Migrate legacy GCZ, WIA and NKit images to RVZ

`dol migrate` converts a legacy `.gcz`, `.nkit.iso` or `.nkit.gcz` to `.rvz`. `rvl migrate` also accepts `.wia`. Both check the source first. `--keys` takes the key file for NKit Wii images.

```sh
# Migrate a GameCube NKit image to RVZ
rom-converto dol migrate game.nkit.iso

# Migrate a Wii WIA image to RVZ and decode every WIA group while checking
rom-converto rvl migrate game.wia --deep
```

### Verify a disc image

`dol verify` and `rvl verify` check a disc image. For RVZ they check the container hashes. Add `--full` to check the whole disc: `dol verify` computes a whole-disc SHA-1, and `rvl verify` recomputes the Wii partition hash tree.

```sh
# Check RVZ container hashes
rom-converto dol verify game.rvz

# Recompute the Wii partition hash tree
rom-converto rvl verify game.rvz --full
```

To read disc metadata instead, use [`info`](../library-tools.md#info-command).

### Convert Wii CDN content to WAD

`rvl cdn-to-wad` turns a Wii CDN title folder, or an archive that holds one title, into a `.wad`. It needs the Wii common key, embedded in release builds or given with `--keys`.

```sh
# Convert one CDN title folder to a .wad beside it
rom-converto rvl cdn-to-wad ./title-folder

# Convert every title directly inside a folder, writing into one directory
rom-converto rvl cdn-to-wad ./cdn --recursive --output-dir ./wads
```

Organize-specific CDN behavior is in [Wii CDN dumps](../organize.md#wii-cdn-dumps).

### Convert a whole folder

Add `-R` to `dol compress`, `dol convert`, `rvl convert` and the other disc commands to scan a folder. Add `--output-dir` to `convert`, `compress` and `decompress` to collect the results. `migrate` and `verify` take `-R` but not `--output-dir`.

```sh
# Compress every GameCube image under a folder into one output folder
rom-converto dol compress ./games -R --output-dir ./rvz
```

See [Batch conversion](../batch-conversion.md) for scanning, conflict policy and reports.

## Desktop app

### GameCube and Wii conversion

Choose **GameCube** or **Wii** under Convert. The **Format** picker offers ISO (default), GCZ, and RVZ for GameCube, and ISO, WBFS, GCZ, WIA, and RVZ for Wii. The GameCube page accepts `.iso`, `.gcm`, `.rvz`, and `.gcz`. Wii accepts `.iso`, `.wbfs`, `.rvz`, `.gcz`, and `.wia`. NKit ISO and GCZ inputs are restored to full images. A plain input already in the selected format is skipped unless an output filename or compression settings are given. Both pages also accept supported archives.

| Option | Applies to | Description |
|---|---|---|
| Compression | WIA | Choose None, bzip2, LZMA, or LZMA2 (default LZMA2) |
| Level | RVZ, WIA | Send a value only when typed. Changing the target clears it. See the notes below |
| Chunk size | RVZ | Enter a power of two in bytes from 32768 (32 KiB) through 2097152 (2 MiB) (default 131072, 128 KiB) |
| Block size | GCZ | Enter a power of two in bytes from 32768 (32 KiB) through 2097152 (2 MiB) (default 131072, 128 KiB) |
| Skip verify | GCZ, WIA, NKit input | Skip the integrity pass before conversion |

- **Level** for RVZ uses the configured Zstandard level or 22.
- **Level** for WIA uses 0 through 9 for LZMA/LZMA2 or 1 through 9 for bzip2 (default 6). None ignores level.

Both pages support output directory and filename, output templates, On conflict, recursive folder scans, maximum depth, reports, and dry run. A filename extension that conflicts with the target picker is an error. For WIA and NKit output limits, see [RVZ and legacy Nintendo disc containers](#rvz-and-legacy-nintendo-disc-containers).

Under Extract, GameCube restores RVZ and GCZ to ISO. Wii also accepts WIA and WBFS and offers ISO or WBFS output. Both pages offer **Skip verify** for the input integrity pass. Use Convert for NKit ISO input. Restoring WBFS or NKit GCZ rebuilds omitted data rather than preserving the original container's bytes.

### Convert CDN to WAD

Under Tools, **Convert CDN to WAD** takes a Wii CDN title folder or an archive (`.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, `.tgz`) that holds one title. Each dropped or browsed archive is one job, and a dropped folder is one job too. With **Recursive** on, that job converts every title folder and title archive directly inside the folder.

## Format notes

### RVZ and legacy Nintendo disc containers

`dol convert` writes ISO (default), GCZ, or RVZ from any supported GameCube container. `rvl convert` also reads and writes WBFS and WIA. Inputs already in the target format are skipped. An explicit output extension selects the target when `--format` is omitted. A conflicting `--format` and output extension is an error.

GCZ output follows the reference block layout, with 128 KiB blocks by default. `--block-size` accepts a power of two from 32 KiB through 2 MiB.

WIA output is Wii-only and always uses 2 MiB chunks. Choose `none`, `bzip2`, `lzma`, or `lzma2` with `--compression` (default `lzma2`). Its level is 0 through 9 for LZMA/LZMA2 or 1 through 9 for bzip2, and `none` ignores level.

RVZ uses Zstandard and a configurable `--chunk-size`. RVZ encoding is byte-identical to Dolphin's own encoder, on both consoles. `dol` and `rvl` share one RVZ pipeline.

NKit input is restored to a full image. NKit output is not supported.

`dol decompress` restores RVZ, GCZ, and NKit to ISO. `rvl decompress` also restores WIA and WBFS, and writes WBFS when the requested output name ends in `.wbfs`. Convert and decompress check GCZ, WIA, and NKit integrity before writing unless `--skip-verify` is set. `dol migrate` accepts GCZ and NKit. `rvl migrate` also accepts WIA. Migration checks the legacy container before writing RVZ.

Chunk size limits:

- Chunk sizes above 2 MiB are only unsupported for Wii partition data.
- The container-level rule accepts a power of two of at least 32 KiB or a multiple of 2 MiB.
- Raw-only (GameCube) containers that follow that rule decode like any other container. A chunk is streamed in bounded windows only when it exceeds the decoder working set or the disc reader's whole-chunk limit, and is decoded whole otherwise.
- Partitioned containers walk one 2 MiB cluster of sectors per chunk. A larger chunk is reported as unverifiable by `verify` and refused by conversion instead of being treated as corrupt.
- Partition data entries must also be split on a chunk boundary. When a partition carries two data entries, the first entry's byte span has to be a whole number of chunks, or the second entry's groups would not start on a chunk boundary. The decoder rejects such containers, and this writer always splits there.

## Command reference

### `dol` command

`dol` handles GameCube disc images.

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
| `info <INPUT>` | Inspect GameCube disc metadata. See [`info`](../library-tools.md#info-command) |

| Flag | Applies to | Description |
|---|---|---|
| `-o, --output <PATH>` | `convert`, `compress`, `decompress`, `migrate` | Set the output path instead of positional `OUTPUT` |
| `--format <FORMAT>` | `convert` | Target format: `iso`, `gcz`, or `rvz` (defaults to `iso`) |
| `-l, --level <LEVEL>` | `convert`, `compress`, `migrate` | RVZ Zstandard compression level, -22 through 22 (defaults to 22, Dolphin's max non-extreme) |
| `--chunk-size <BYTES>` | `convert`, `compress`, `migrate` | RVZ chunk size in bytes, power of two between 32 KiB and 2 MiB (defaults to 128 KiB) |
| `--block-size <BYTES>` | `convert` | GCZ block size in bytes, power of two between 32 KiB and 2 MiB (defaults to 128 KiB) |
| `--output-dir <DIR>` | `convert`, `compress`, `decompress` | Write derived outputs under this directory instead of beside each input. See [Common output and batch flags](../cli.md#common-output-and-batch-flags) |
| `--output-template <TEMPLATE>` | `convert`, `compress`, `decompress` | Build output paths from metadata tokens. See [Output path templates](../cli.md#output-path-templates) |
| `--on-conflict <POLICY>` | `convert`, `compress`, `decompress` | Choose how to handle existing output. See [Conflict policy](../cli.md#conflict-policy) |
| `-f, --force` | `convert`, `compress`, `decompress`, `migrate` | Overwrite existing output. See [Conflict policy](../cli.md#conflict-policy) |
| `--skip-verify` | `convert`, `decompress`, `migrate` | Skip the pre-conversion integrity pass on GCZ and NKit inputs |
| `-R, --recursive` | `convert`, `compress`, `decompress`, `migrate`, `verify` | Scan a folder for supported input files. See [Batch conversion](../batch-conversion.md) |
| `--max-depth <N>` | `convert`, `compress`, `decompress`, `verify` | Limit recursive scan depth. See [Common output and batch flags](../cli.md#common-output-and-batch-flags) |
| `--report <FILE>` | `convert`, `compress`, `decompress` | Write a CSV, HTML, or JSON run report. See [Run reports](../cli.md#run-reports) |
| `--delete-source` | `compress`, `decompress` | Delete the input after its output was written. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `decompress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--full` | `verify` | Decode the whole disc and compute a whole-disc SHA-1 |
| `--keys <FILE>` | `compress`, `convert`, `migrate`, `decompress`, `verify`, `info` | Console key file for NKit Wii images. See [Key files](../keys.md) |

**Notes**

- `convert` skips a plain input already in the target format when no explicit output or compression settings are given.
- Without `--format`, an explicit output extension selects the target. Otherwise the default is ISO. A conflicting `--format` and explicit output extension is an error.
- Omit `OUTPUT` to derive the name beside the input, stripping `.nkit` when restoring NKit.
- `dol convert -R` scans `.iso`, `.gcm`, `.rvz`, and `.gcz`.
- `dol decompress -R` scans `.rvz` and `.gcz`. Use `dol convert` for NKit ISO input.
- GCZ output and NKit handling are described under [RVZ and legacy Nintendo disc containers](#rvz-and-legacy-nintendo-disc-containers).
- Restoring WBFS or NKit rebuilds omitted data rather than preserving the original container's bytes.
- `migrate` integrity-checks the source first (GCZ block checksums, NKit whole-file CRC32), regenerates NKit junk data, and streams the rebuilt disc straight to `.rvz` with no temporary files. The input format is detected by content, so renamed files still work.
- Unlike the other commands, `migrate` overwrites an existing output only with `-f`/`--force` and does not take `--on-conflict`. Without `--force`, a single-file run stops on an existing output, while a recursive run skips it and continues.
- `dol verify` reads the same legacy GameCube containers as `migrate` (`.gcz`, NKit). A `.wia` holds a Wii disc image and is rejected with a pointer to `rvl verify`.
- Advisory warning: `--chunk-size` above 1 MiB on `compress`, `migrate`, or RVZ `convert` prints a warning that large chunks can stutter on weaker playback hardware, and suggests re-encoding at 128 KiB. The Wii commands share the same RVZ pipeline and warning.

### `rvl` command

`rvl` handles Wii disc images and Wii CDN titles.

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
| `info <INPUT>` | Inspect Wii disc metadata. See [`info`](../library-tools.md#info-command) |

`rvl migrate` covers `.wia` in every codec (bzip2, LZMA, LZMA2, purge, none) alongside `.gcz` and NKit. It rebuilds the Wii hash tree and re-encrypts partitions on the fly while converting to `.rvz`.

Flags match the [`dol` flags](#dol-command), with these Wii additions:

| Flag | Applies to | Description |
|---|---|---|
| `--format <FORMAT>` | `convert` | Target format: `iso`, `wbfs`, `gcz`, `wia`, or `rvz` (defaults to `iso`) |
| `--compression <CODEC>` | `convert` | WIA codec: `none`, `bzip2`, `lzma`, or `lzma2` (defaults to `lzma2`) |
| `-l, --level <LEVEL>` | `convert` | RVZ Zstandard level, or WIA level. See the level note below |
| `--skip-verify` | `convert`, `decompress`, `migrate` | Skip the integrity pass on GCZ, WIA, and NKit inputs |
| `--deep` | `migrate` | Decode every WIA group during verification instead of only the SHA-1 header chain |
| `--delete-source` | `compress`, `decompress` | Delete the input after its output was written. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `decompress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--keys <FILE>` | `compress`, `cdn-to-wad`, `convert`, `migrate`, `decompress`, `verify`, `info` | `wii.keys`, `common-key.bin`, or another console key file for the Wii common keys. See [Key files](../keys.md) |
| `-o, --output <FILE>` | `cdn-to-wad` | Output `.wad` path. Defaults to the folder or archive name with `.wad` |
| `--output-dir <DIR>` | `cdn-to-wad` | Write the `.wad` into this directory under its derived name. Created if missing. Conflicts with an explicit output |
| `-R, --recursive` | `cdn-to-wad` | Convert each title folder and each title archive directly inside `CDN_DIR` to its own `.wad` |
| `-C, --cleanup` | `cdn-to-wad` | Remove the original CDN files after the `.wad` is written. See the cleanup note below |
| `--on-conflict <POLICY>`, `-f, --force` | `cdn-to-wad` | The [conflict policies](../cli.md#conflict-policy). Without `--on-conflict`, `[rvl] on_conflict` applies, else `error` |

**Notes**

- Level: for `convert`, RVZ uses a Zstandard level of -22 through 22 (default 22). WIA uses level 0 through 9 for LZMA/LZMA2 and 1 through 9 for bzip2 (WIA defaults to 6). `none` ignores level.
- Cleanup: `-C, --cleanup` removes a folder or archive only when it holds nothing but the title. A multi-volume rar set is always kept.
- `rvl convert -R` scans `.iso`, `.wbfs`, `.rvz`, `.gcz`, and `.wia`.
- `rvl decompress -R` scans `.rvz`, `.gcz`, `.wia`, and `.wbfs`. Use `rvl convert` for NKit ISO input.
- `rvl convert` and `rvl decompress` support `-o`, output directories and templates, conflict policies, `-f`, maximum scan depth, and reports as listed for `dol`.
- `--chunk-size` applies only to RVZ and `--block-size` only to GCZ. WIA output limits are under [RVZ and legacy Nintendo disc containers](#rvz-and-legacy-nintendo-disc-containers).
- GCZ and NKit integrity checks are already exhaustive, so `--deep` applies to WIA input only.
- `--full` on `rvl verify` decrypts every partition cluster and recomputes the H0/H1/H2 hash tree.

**`cdn-to-wad` input**

- `cdn-to-wad` takes a Wii CDN title folder, holding its TMD, an optional ticket, and the encrypted contents, or a zip, 7z, tar, or rar archive holding one title.
- The TMD is `tmd`, `tmd.<N>`, or `title.tmd`. The ticket is `cetk`, `cetk.<N>`, or `title.tik`.
- Each content is named `{id}` or `{id}.app`, where `{id}` is the content ID in eight lowercase hex digits. When both names exist, the bare name is used, because some tools write the decrypted content as `.app`.
- The `.wad` is named after the folder or archive, without its extension, and written beside it.
- A folder or archive with no Wii title, such as a Wii U or 3DS title, fails with an error that names it.
- With `-R`, `cdn-to-wad` converts every title folder and every title archive directly inside `CDN_DIR`. Deeper folders are not scanned. If a title folder and an archive would write the same output, the second one is skipped. An archive that is not a single title fails on its own, and the rest of the batch still converts.

**`cdn-to-wad` checks and keys**

- `cdn-to-wad` checks every content the TMD lists against its size and SHA-1 before the `.wad` is published. A missing, short, oversized, or corrupt content fails the title with an error naming the content, and no `.wad` is left behind.
- Every title needs the Wii common key, embedded in release builds or given with `--keys`.
- A title without a ticket gets its title key from the same derivation as Wii U. In a build without embedded keys, that needs `wiiu_title_key_secret` and `wiiu_title_key_password` from a key file (see [Key files](../keys.md)).
- A file given with `--keys` replaces the key search, so it must hold `wii_common_key`, `wiiu_title_key_secret` and `wiiu_title_key_password`. Otherwise the command fails, and the error says the title has no ticket and no embedded keys to derive its title key.
- The derived key is checked against a content hash. If it does not decrypt the content, the error says the title has no ticket and the key derived from the title ID does not decrypt it. Supply the `cetk` for such a title to convert it with its own ticket.
- A title without a ticket gets a fakesigned ticket, and its `.wad` holds only the CA and CP certificates, with no XS certificate. Dolphin installs that `.wad`. A console WAD manager may refuse it.
