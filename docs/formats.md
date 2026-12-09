# Formats

rom-converto converts selected ROM and disc-image formats. It also inspects a wider
set of files with `info`. Use `rom-converto capabilities` for the exact operations
and `info` extensions in the installed build.

## Conversion formats

| Family | Input | Output | Main operations |
|---|---|---|---|
| Nintendo 3DS (`ctr`) | `.cia`, `.3ds`/`.cci`, `.cxi`, `.3dsx`; CDN content folder or single-title archive; Azahar bundles `.bcia`, `.bcci`, `.bcxi` | Z3DS: `.zcia`, `.zcci`, `.zcxi`, `.z3dsx`; encrypted/decrypted ROMs; CIA/CCI; Azahar bundles `.bcia`, `.bcci`, `.bcxi` | compress, decompress, encrypt, decrypt, CIA/CCI conversion, CDN to CIA, bundle/unbundle |
| GameCube (`dol`) | `.iso`, `.gcm`, `.rvz`, `.gcz`, `.nkit.iso`, `.nkit.gcz` | `.iso`, `.gcz`, `.rvz` | convert, compress, migrate, decompress |
| Wii (`rvl`) | `.iso`, `.wbfs`, `.rvz`, `.gcz`, `.wia`, `.nkit.iso`, `.nkit.gcz`; CDN content folder or single-title archive | `.iso`, `.wbfs`, `.gcz`, `.wia`, `.rvz`; `.wad` | convert, compress, migrate, decompress, CDN to WAD |
| Wii U (`wup`) | NUS or loadiine title directory, `.wud`, `.wux`; CDN content folder or single-title archive | `.wua`; `.wux` or `.wud` | compress, to-wux, to-wud, decrypt NUS to loadiine, CDN to WUA |
| Switch (`nx`) | `.nsp`, `.xci`, `.nsz`, `.xcz`, `.dnsp`, `.dxci`, RAW dump folders, `.nup`, `.nx`; firmware folder or `.zip` | `.nsz`, `.xcz`, merged NSP/XCI, per-title NSPs, `.dnsp`/`.dxci`, firmware `.dnsp`, `.nup`, `.nx`, RAW dump folders | compress, decompress, decrypt, decrypt firmware, merge, split, extract, pack, unpack, rebuild |
| Switch 2 (`nx2`) | RAW dump folders, `.nup`, `.nx` | `.nup`, `.nx`, RAW dump folders | pack, unpack, verify, info |
| CHD (`chd`) | `.cue` with tracks, Dreamcast `.gdi` sets, suitable `.iso` (including decrypted PS3), LaserDisc `.avi`, or legacy CHD v1 to v4 | CHD v5 | compress, migrate, extract, convert DVD CHD to CSO/ZSO |
| CSO (`cso`) | `.iso` | `.cso` or `.zso` | compress, decompress, convert to CHD |
| CUE (`cue`) | Multi-file `.cue`/`.bin` | single `.cue`/`.bin`, `.iso`, CSO/ZSO | merge, to-iso, to-cso |
| Original Xbox (`xbox`) | Full XDVDFS `.iso` or extracted game directory | `.xiso` | convert, extract |
| Xbox 360 (`xenon`) | XDVDFS `.iso`; extracted game directories for ZAR only | `.zar` or GoD install tree | compress, extract, convert |
| PlayStation 3 (`ps3`) | Encrypted disc `.iso`; decrypted disc `.iso` for CHD | Plain `.iso`; DVD-mode `.chd` | decrypt; `chd compress` |
| Nintendo DS (`ntr`) | `.nds`, `.dsi` | Same extension | encrypt or decrypt the secure area |
| PSP (`psp`) | `EBOOT.PBP` or PSN `.pkg` | extracted files or `.iso` | extract, to-iso |
| PS1 to PSP (`psx`) | `.cue` with raw 2352-byte sectors, CD-mode `.chd`, or an `.m3u` of either | `EBOOT.PBP` game folders, or one `.pbp` | to-pbp |
| PS Vita (`vita`) | `.pkg` | extracted files | extract |
| ROM patches (`patch`) | A plain ROM file plus a `.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, `.vcdiff`, `.xd3`, `.xdelta`, or `.xdelta3` patch | Patched copy of the ROM | apply; also `organize --patch` |

`.dax` is a legacy, decode-only input for CSO commands. It cannot be created.
CHD extraction recreates a `.cue` plus one `.bin` per track for CD media and an `.iso`
for DVD media, so its reverse operation is named `extract`.
CUE to ISO, CSO, or ZSO keeps 2048 bytes per sector. Mode 2 Form 2 sectors (PlayStation XA
audio and video) hold 2324 bytes, so the rest is cut and those streams break. Keep the
`.cue`/`.bin`, or compress a 2352-byte image to CHD, to keep them.
BPS and UPS patches check the source CRC32 before writing, `.rup` checks the MD5, and
APS and PPF 2.0 check the source size. IPS has no source check.

## PS1 EBOOTs for the PSP

`psx to-pbp` builds the `EBOOT.PBP` the PSP's built-in PS1 emulator runs on custom firmware
such as ARK.

| Topic | Behaviour |
|---|---|
| Inputs | PS1 discs only: PS2 and PSP discs are refused. Tracks must be raw 2352-byte sectors (`MODE2/2352`, `MODE1/2352`, `AUDIO`). `MODE1/2048` images, non-`BINARY` files, and `PREGAP`/`POSTGAP` silence that is not in the files are refused. The first track must be data and start the image, so a stored pregap before it is refused. At most 99 tracks, numbered 1 to 99, and 99:59:74 (449,849 sectors) |
| Disc ID | Read from `SYSTEM.CNF`. Discs whose boot file is not named like a serial (homebrew `PSX.EXE`) need `--disc-id`. The PSP names the save folder after it |
| Encoding | Deflate (default) or stored. Both are deflate-framed: a block stored raw never boots. A block deflate cannot shrink is written stored |
| Audio tracks | Kept as raw CD audio in the image. Custom firmware such as ARK re-enables it; without that patch, the PSP's emulator plays silence in its place in homemade EBOOTs. The lead-out sits at the true end of the disc, so the last track plays to its end |
| Multi-disc | Up to 5 discs in one EBOOT with **Switch Discs** in the HOME menu, when they fit in 4 GiB; saves stay on disc 1's memory card across a switch. Otherwise one EBOOT per disc, sharing one memory card. A build without embedded keys writes one EBOOT per disc unless a `psp.keys` file holds `psp_pops_multidisc_table` (see [Key files](keys.md)) |
| Limits | 32,256 blocks (1.13 GiB) per disc; 4 GiB per EBOOT, the FAT32 file limit |
| Not written | Sony's boot logo, encrypted footer, `KEYS.BIN`, and the per-block SHA-1. None is needed on custom firmware |

The [POPS and EBOOT reference](https://github.com/chiva/skiff/blob/main/docs/development/pops.md)
describes the format and the multi-disc table.

## Large files and memory

Payload memory does not grow with the size of the input file. Every operation
reads and writes in fixed-size blocks, and `info` reads only headers and the
metadata it reports. Block index tables (CHD maps, CSO indexes, RVZ and WIA group
tables) are kept in memory and take a few bytes per block.

| Behavior | Detail |
|---|---|
| Demand decoding | `info` on Z3DS, NCZ, RVZ, WIA, GCZ, CHD, CSO, ZSO, DAX, ZAR, WUA and XEX decodes only the frames, blocks or hunks that hold the requested bytes. |
| WUX dedup table | `wup to-wux` keeps a dedup entry per unique 32 KiB sector, tens of MiB for a full disc. Its sector hashers share the 512 MiB worker working set described below. |
| Worker memory | Decoders whose unit size comes from the file (CHD, CSO, Z3DS, RVZ, NCZ blocks) and the ZAR, Z3DS and NCZ block compressors size their worker pools against a 512 MiB working set per operation, counting codec contexts, queued units and the writer queue. Default unit sizes keep full parallelism; only user-chosen unit sizes far above the defaults (for example NCZ blocks of 256 MiB) shrink the pool. A unit that does not fit the working set on its own is never rejected: it is decoded on one worker with at most two units live (one decoding, one being written), and formats whose codec streams (Z3DS frames, plain and packed RVZ chunks, NCZ) stream it in 4 MiB pieces instead of holding it whole. The legacy GCZ, WIA and NKit readers used by `migrate` and `verify` are capped at one worker per core and about 128 MiB of groups in flight (`in_flight_cap`), so large blocks or chunks reduce the worker count; their memory is the file's block or chunk size times the worker count plus, for WIA LZMA files, the dictionary per worker (files declaring a dictionary above 256 MiB are rejected). |
| Size checks | Sizes and counts declared inside a file are checked against the file before anything is allocated, so metadata memory scales with what is actually stored on disk, not with a declared value. For RVZ this rejects chunk sizes that are neither a power of two of at least 32 KiB nor a multiple of 2 MiB, any group with stored bytes past the end of the file, raw regions that under-declare the groups their span needs, partition data entries whose second entry does not continue the first on a chunk boundary, group and raw-data tables whose stored size exceeds zstd's worst-case expansion for the declared entry count, table streams that decode past the declared entry count, groups whose stored bytes or declared packed record stream exceed the chunk's worst-case size, stored packed groups whose size differs from their declared record stream, and ISO sizes above 64 GiB. A partitioned RVZ whose chunk size exceeds 2 MiB is refused by `info` and conversion and reported as unverifiable by `verify`. `info` retains only the entries it reports (for example PKG artwork and SFO items, CHD metadata tags without their payloads). |
| Sheets | CUE and GDI sheets are parsed line by line; a single line is kept up to 16 MiB, far beyond any directive, so a bogus multi-gigabyte sheet never loads whole. CUE FILE names and GDI track file names must stay inside the sheet's folder: absolute paths, `..` that climbs above it, a `\` in a name on Linux and macOS, and a `:` on Windows are refused. |
| Organize and patch | Per-unit digests (the patch CRC pass and DAT matching) stream in 4 MiB chunks; torrentzip, tar, tar.gz, and patch application stream in fixed chunks; a 7z output uses about 100 MiB per item at the normal preset (single-threaded per item); an existing `.m3u` playlist is compared under a 16 MiB cap: anything larger warns and counts as differing. |
| Validation scope | `info` validates only the ranges it reads. `verify` checks structure and stored hashes; with `--full` (RVZ, CSO, Z3DS) it decodes every byte. Full conversions always decode every byte. |
| Hash cache | The persistent hash cache keeps up to 250,000 entries and evicts entries least recently written or used in a run that stores the cache. A cache file that decodes to more than 256 MiB is ignored and rebuilt. |

WIA groups and CHD hunks are held whole because the format compresses each as one
stream; RVZ chunks, Z3DS frames and NCZ blocks stream in 4 MiB pieces (see above).
Solid NSZ and XCZ compression uses zstd's multithreaded mode with one job per core:
its memory depends on the level and the core count, not on the input size. The
desktop app can run up to eight operations at once, each with its own budget.

## Format notes

### PS4 and PS5 PKG files

PS4 and PS5 `.pkg` files are inspect-only. `info` reads the header, entry table, `param.sfo` or `param.json`, and the icon and background art, none of which is encrypted, so no keys are needed. Extraction is not offered: the file system inside these packages is encrypted with per-package keys that the tool does not embed.

### Z3DS

Z3DS uses seekable zstd around a 3DS ROM. By default, `ctr compress` rejects an
encrypted input. Pass `--decrypt` to decrypt and compress in one run, or
`--allow-encrypted` to keep the encrypted bytes when that tradeoff is intentional.
`ctr decompress`, `ctr encrypt`, and `ctr decrypt` use the matching ROM extension.
`ctr convert` changes `.cia` and `.3ds`/`.cci`; its CIA output is unsigned
and intended for CFW or emulators, not a stock 3DS. Its `.3ds` output is padded to the
next cartridge size like a real cart dump; pass `--trim` to end it after the last
partition instead. A trimmed file still carries the full card size in its header, so
`ctr info` reports the padded size rather than the file size. Z3DS files end with a
seek table; `ctr info` reads only the frames it needs through that table and rejects a
payload without one.

`organize` differs from `ctr compress` on encrypted input: it decrypts an encrypted
`.cia`, `.3ds`, or `.cci` first when 3DS keys are available, and refuses it without keys
unless `--allow-encrypted`. It also turns a CDN title (a folder or a single-title archive
with a `tmd`, content files, and an optional ticket) into a decrypted `.zcia`, forging a
missing ticket from the title ID (see [3DS CDN dumps](cli.md#3ds-cdn-dumps)). A Wii U CDN title
becomes a `.wua` (see [Wii U CDN dumps](cli.md#wii-u-cdn-dumps)).

### Bundle ROMs

`.bcia`, `.bcci`, and `.bcxi` are Azahar bundle containers: a plain uncompressed tar
of decrypted ROM members. A bundle holds one bootable main (CCI/3DS or CXI, or the
Z3DS variants `.zcci`/`.zcxi`) plus CIA/ZCIA titles such as updates, DLC, or
system content, 50 members in total (49 CIAs plus a main, or 50 in a `.bcia`). The
extension follows the main ROM and is `.bcia` when there is none. Azahar boots the
main ROM and simulates the bundled CIAs as installed, so a game and its extra titles
load from one file without installing anything. A `.bcia` has no main; Azahar installs
its CIAs in one step. Bundles load in
[Azahar 2127.0](https://github.com/azahar-emu/azahar/releases/tag/2127.0) or later; the
layout is described in [Azahar PR #2369](https://github.com/azahar-emu/azahar/pull/2369).
A bundle of Z3DS members is the recommended way to keep a 3DS game for emulation (see
[Recommended formats](#recommended-formats)). Bundles are emulator-only: a real 3DS
cannot load them. `ctr bundle` packs members into a bundle and `ctr unbundle` extracts
them. `organize --bundle` builds bundles from a library: a base game with its newest
update and DLC, one bundle per base, and it merges newer updates or DLC into a bundle
already in the output (see [3DS bundles](cli.md#3ds-bundles)).

### RVZ and legacy Nintendo disc containers

`dol convert` writes ISO (default), GCZ, or RVZ from any supported GameCube
container. `rvl convert` also reads and writes WBFS and WIA. Inputs already in the
target format are skipped. An explicit output extension selects the target when
`--format` is omitted; a conflicting `--format` and output extension is an error.

GCZ output follows the reference block layout, with 128 KiB blocks by default.
`--block-size` accepts a power of two from 32 KiB through 2 MiB.
WIA output is Wii-only and always uses 2 MiB chunks. Choose `none`, `bzip2`, `lzma`,
or `lzma2` with `--compression` (default `lzma2`); its level is 0 through 9 for
LZMA/LZMA2 or 1 through 9 for bzip2, and `none` ignores level.
RVZ uses Zstandard and a configurable `--chunk-size`.
NKit input is restored to a full image; NKit output is not supported.

`dol decompress` restores RVZ, GCZ, and NKit to ISO. `rvl decompress` also restores
WIA and WBFS, and writes WBFS when the requested output name ends in `.wbfs`.
Convert and decompress check GCZ, WIA, and NKit integrity before writing unless
`--skip-verify` is set. `dol migrate` accepts GCZ and NKit; `rvl migrate` also
accepts WIA. Migration checks the legacy container before writing RVZ.

Chunk sizes above 2 MiB are only unsupported for Wii partition data:
the container-level rule accepts a power of two of at least 32 KiB or a
multiple of 2 MiB, and raw-only (GameCube) containers written that way
decode like any other container; a chunk is streamed in bounded windows
only when it exceeds the decoder working set or the disc reader's
whole-chunk limit, and is decoded whole otherwise,
while partitioned containers walk one 2 MiB cluster of sectors per
chunk, so a larger chunk is reported as unverifiable by `verify` and
refused by conversion instead of being treated as corrupt. Partition
data entries must
also be split on a chunk boundary: when a partition carries two data entries,
the first entry's byte span has to be a whole number of chunks, or the
second entry's groups would not start on a chunk boundary. The decoder
rejects such containers, and this writer always splits there.

### WUA

WUA is the Wii U archive used by Cemu. A single archive can contain base, update, and
DLC title inputs. A WUA is not a general Wii U disc-image replacement: use `wup compress`
only with the accepted title layouts or a `.wud`/`.wux` disc image.

### WUX

WUX is a lossless container for Wii U disc images. It stores each 32 KiB sector once and
points repeated sectors at the first copy. `wup to-wud` restores a plain `.wud`, and
WUX to WUD to WUX reproduces the original file. A split `.wud` set must be complete:
`wup to-wux` reads its `game_part1.wud` part and skips the continuation parts.

### NSZ and XCZ

`nx compress` maps NSP to NSZ and XCI to XCZ. The command needs `prod.keys` (see [Key files](keys.md)) to process
the NCAs. `--mode solid` stores one zstd frame per NCA (default for NSP). `--mode block`
stores independent frames (default for XCI) and uses `--block-size-exp` to set the block
size as a power of two, from 14 to 32 (default 20, 1 MiB). The zstd level defaults to 18.

`nx merge` combines uncompressed NSP/XCI containers; `nx split` writes per-title NSPs
and skips an NSP that holds a single title, while a single-title XCI converts to one
NSP. Both read their inputs from archives as well. Merge selects the highest content versions and drops unselected files, so
splitting is not a lossless reversal. A game folder is one merge input, and `nx merge -R`
merges each subfolder of a base folder as its own game. Delta fragment NCAs that an
update lists but does not contain are skipped, since only an older installed update needs
them; any other missing NCA fails the merge. NSP output preserves the selected
NCA bytes. XCI output accepts NSP and XCI inputs: NCAs with a rights ID are converted to
standard crypto using the common ticket in their NSP, so their headers are rewritten and
no longer match the original signatures or metadata hashes, while NCA bodies are
unchanged. Already decrypted NCAs are copied as they are, and an NCA with a missing or
personalized ticket fails the merge. Generated XCI headers are unsigned. The tool warns
that merged output is intended for emulator use.

`nx decrypt` writes the plaintext container that [NxEmu](https://www.nxemu.com/) loads:
`<name>.dnsp` from an NSP and `<name>.dxci` from an XCI. The layout is unchanged; every
NCA is stored decrypted with a `DNCA` magic and the gamecard magic becomes `DXCI`. The
command needs `prod.keys`, and title keys come from the common tickets bundled in the
container. NCAs with sparse layers, AES-XTS sections, or hash types other than
hierarchical SHA-256 and integrity are rejected; an XCI `update` partition NCA that
cannot be decrypted is copied through with a warning. Signatures are no longer valid, so
the output loads only in NxEmu and other emulators keep using the encrypted NSP/XCI.

NCAs that are already plaintext (`DNCA` magic, or hactool `--plaintext` output with
its `NCA3` magic) are read as they are by `nx verify` and `nx info`; `nx decrypt`
accepts hactool plaintext NSPs and rewrites only the NCA headers. Compressing, merging,
or splitting a decrypted container keeps its NCAs decrypted but does not produce a
DNSP/DXCI.

`nx decrypt-firmware` reads a system firmware dump, a folder or `.zip` of `<id>.nca` and
`<id>.cnmt.nca` files as firmware dump tools write it, and writes one firmware DNSP for
NxEmu's firmware install: a PFS0 that holds every NCA under its original name, decrypted
with the `DNCA` magic. NxEmu accepts a firmware package only when it holds the
SystemUpdate meta (`0100000000000816`) and the version title (`0100000000000809`), so the
command checks for both first. Subfolders are read, OS junk such as `._*` files and
`__MACOSX` is skipped, and NCA names must be 32 hex digits followed by `.nca` or
`.cnmt.nca`. Each
firmware release encrypts its NCAs with its own master key, so `prod.keys` must come from
that release or a newer one (firmware 23 needs `master_key_16`); a missing key fails the
run before any output is written. `info` reads a firmware folder, `.zip`, or `.dnsp` and
shows the version, the NCA and title counts, and whether it is decrypted; a folder must
hold the NCAs at its top level, and a decrypted `.dnsp` needs no keys.

`nx extract` reads NSP, XCI, NSZ and XCZ files and writes the ExeFS and RomFS as plain
files. `--romfs` or `--exefs` picks one part. Neither flag, or both, writes both. Each
title goes to `<output>/<TITLE ID>/exefs` and `<output>/<TITLE ID>/romfs`, the layout
that LayeredFS mod loaders such as Atmosphere use.

Inputs are grouped by their metadata. An update's RomFS is applied over the base RomFS,
and its ExeFS replaces the base ExeFS. When several updates match, the highest version
wins. Each DLC gets its own title ID folder with only the RomFS. The base game, its
updates and its DLC can be separate files or one merged container.

An update given without its base game yields only its ExeFS, because its RomFS only
describes changes to the base. Sparse and compressed NCA sections are not supported and
fail with an error. XCI update partitions (system firmware) are ignored, and `nx merge` leaves a cartridge XCI's update partition out of its output.

### NUP and NX

Both are decrypted, compressed archives of a game's files. They hold no encryption and
no signatures, so they are never turned back into NSP or XCI.

| | NUP | NX |
|---|---|---|
| Holds | One exefs and romfs tree per package (base, each update, each DLC). Each file is zstd-compressed on its own | Complete snapshots of each package in deduplicated 64 KiB to 256 KiB blocks, stored RAW or zstd, with CRC-32C and SHA-256 checks |
| Metadata | Title and version per package | A catalog with titles, versions, kinds, and icons |
| Platform | Switch 1 and Switch 2 | Switch 1 and Switch 2 |

`nx pack` and `nx2 pack` write either one. A `.nup` converts to `.nx` and a `.nx` converts
to `.nup`. Every stored game file keeps its exact bytes.

**Switch 1 inputs.** `nx pack` reads `.nsp`, `.nsz`, `.xci`, `.xcz`, `.dnsp`, and `.dxci`
files of one game (base, updates, DLC), a folder holding them, or a Switch 1 RAW dump
folder. It needs `prod.keys` unless every NCA is already plaintext.

- `.nup`: exefs and romfs trees. Each update is stored as the complete patched tree.
- `.nx`: the decrypted NCAs as native snapshots, plus a rebuild recipe. `nx rebuild`
  writes the DNSP or DXCI that `nx decrypt` writes for that input, byte for byte. For an
  NSZ or XCZ it is the DNSP or DXCI of the decompressed NSP or XCI. A DXCI `update`
  partition is kept as a source resource.

**Switch 2 inputs.** `nx2 pack` reads a RAW dump folder, or a `.nup` or `.nx` to convert.
A Switch 2 Edition holds two programs; the extra program goes in a `program<N>/` folder.

**RAW dump layout.** `unpack` writes it, and `pack` reads it. Packing a dump and
unpacking it again gives byte-identical files.

| Path | Holds |
|---|---|
| `base/exefs/`, `base/romfs/` | The base game trees |
| `base/data/` | Other files the dump had (optional) |
| `base/program<N>/exefs/`, `romfs/` | Extra program N (1 to 15) of a Switch 2 Edition (NX only) |
| `base/control.nacp`, `base/icon_<Language>.dat` | Metadata beside `exefs/` (optional, written when the archive has it) |
| `updates/<version>/` | One complete patched update, same shape as `base/` |
| `dlc/<add-on id>/<version>/romfs/` | One DLC package, add-on id in 16 lowercase hex digits |

A bare folder with `exefs/` or `romfs/` at its root packs as one base. A folder with only
`updates/` packs each update on its own.

`nx pack` refuses Switch 2 content and `nx2 pack` refuses Switch 1 content, before writing
anything. The platform comes from `exefs/main.npdm`, or from the command family when
there is none. `unpack`, `verify`, and `info` take either platform.

Limits:

- A `.nup` cannot hold a Switch 2 Edition (two programs). Pack it to `.nx`.
- A `.nx` with more than one application is refused for `unpack` and for conversion to `.nup`.
- An update read from a `.nup` is an overlay on its base, so the base `data/` folder is
  not carried into the update snapshots.
- A `.nup` cannot record files an update removes from the base RomFS. Packing such an
  update to `.nup` warns, and readers see those files from the base.
- A native Switch 1 `.nx` converts to `.nup` or unpacks from its NCAs, with updates applied over the base.
- NUP and NX are never encrypted back to NSP or XCI.
- Switch 2 has no NSP, XCI, NSZ, or XCZ output.
- `organize` and `dat` ignore `.nup` and `.nx`.

### CHD

CHD mode is chosen from the input: CUE input makes a CD CHD, suitable ISO input is
probed as CD or DVD, and `.avi` selects LaserDisc. A `.gdi` set is written as a GD-ROM
CHD (CHGD track metadata) and reads back in Flycast and other Dreamcast emulators that
load CHD. A decrypted PS3 `.iso` (`PS3_DISC.SFB` in the root) is written as a DVD-mode CHD
with 2048-byte units and, by default, a 4096-byte hunk and the lzma, zlib, huff, flac codecs. RPCS3 opens it
only in builds with CHD support (RPCS3 PR 19459, not in a release yet). An encrypted PS3 ISO is
refused unless `--decrypt` is given, which needs a disc key (`--key`, a `.dkey` or `.key` beside the ISO, `ps3_disc.keys`, or the embedded database; see [Key files](keys.md)). With `--decrypt` and a disc key, an ISO found to be partly decrypted is refused. Without `--decrypt`, a 3k3y image whose regions are already decrypted (for example one written by `ps3 decrypt`) is accepted. Its watermark holds the 3k3y key data, so it is zeroed in the CHD only when a key for this disc finds no region still encrypted, or when the regions marked encrypted read as plain data. Otherwise the image is compressed as is, watermark included. A 3k3y image the key shows to be only partly decrypted is refused, and one that still holds encrypted regions needs `--decrypt`. The CHD map for a 50 GB disc takes about 400 MB of
memory while compressing (twice that at `--hunk-size 2048`). `--cd`, `--dvd`, and `--ld` override
the automatic choice where the command permits it. LaserDisc input must use uncompressed
YUY2, UYVY, or VYUY video and 8- or 16-bit PCM audio. LaserDisc CHDs can be written but
are not extracted by this tool.

Extracting a GD-ROM CHD writes a cue sheet with one bin per track, not a `.gdi`, and
drops the inter-track gaps (stored as `PAD:` frames at the end of the preceding track),
so the extracted set no longer carries the high-density layout at LBA 45000.
Compressing that cue again yields a plain CD CHD rather than a
GD-ROM one, and a set whose data track uses 2048-byte sectors extracts to a MODE1/2048
cue that CD-mode compression rejects. Keep the original `.gdi` set.

`info` reads CHD versions 1 through 5. `chd migrate` upgrades supported v1 to v4
files to v5 while preserving decoded data and updating legacy metadata. It writes
`<name>.v5.chd` by default; `--in-place` replaces the source. Parent-dependent images
are unsupported, and legacy audio/video images may grow substantially. See the
[CLI reference](cli.md#chd-cd--dvd--laserdisc) for options and limits.

Stored legacy hashes are shown by `info`, but migration does not validate them.
`extract`, `verify`, and `to-cso` require v5, so migrate older files first.

### CSO and ZSO

CSO is a CISO v1 container. ZSO uses LZ4 blocks. Choose the output with
`cso compress --format cso` or `--format zso`. These containers are block-compressed
ISO storage; use the target software's documentation to choose a format it supports.

### XISO, ZAR, and GoD

XISO contains an original Xbox XDVDFS game partition. Converting a full disc image
trims it to that content. Every `.xbe` gets its XDK media-type check patched unless you
pass `--no-media-patch`. ZAR is the Xbox 360 ZArchive written by `xenon compress`.
Both commands also accept an extracted game directory.

`xenon convert` writes an Xbox 360 disc ISO as Games on Demand (GoD): a header at
`<TITLEID>/00007000/<MEDIAID>` and parts under `<MEDIAID>.data/DataNNNN`. It trims
unused disc data and adds hashes; it does not compress the data. The container is
unsigned and intended for modified consoles. This command requires a disc image
with a root `default.xex`, plain or inside an archive, not an extracted game folder.

## Recommended formats

Choose a format for the emulator or loader you use. These recommendations cover
rom-converto's compression and disc-conversion targets. Every row and link was checked again on December 7, 2026.

| Console / media | Recommended format | Target and limits |
|---|---|---|
| Nintendo 3DS | `.bcci` bundle of Z3DS members | [Azahar 2127.0+](https://github.com/azahar-emu/azahar/releases/tag/2127.0) loads the game, update, and DLC from one compressed file, also in its libretro core. A plain `.zcci` ([Azahar 2123+](https://github.com/azahar-emu/azahar/releases/tag/2123)) suits a game without extra titles. Decrypted ROMs only; a real 3DS needs the CIA or `.3ds`. |
| GameCube / Wii | RVZ | [Dolphin](https://github.com/dolphin-emu/dolphin/blob/master/Readme.md) loads RVZ. On a real Wii, [Nintendont](https://github.com/FIX94/Nintendont/blob/master/README.md) needs ISO for GameCube and [USB Loader GX](https://github.com/wiidev/usbloadergx/blob/enhanced/source/usbloader/wbfs/wbfs_fat.cpp) needs WBFS or ISO for Wii. |
| Wii U | WUA | [Cemu](https://github.com/cemu-project/Cemu/blob/main/src/Cafe/TitleList/TitleList.cpp) loads WUA with the base game, updates, and DLC in one file. |
| Switch | NSP / XCI; `.nx` or `.nup` for Lichii and Orchid | [Eden](https://github.com/eden-emulator/mirror/blob/master/src/core/loader/loader.cpp) loads NSP/XCI, and NSZ/XCZ in current builds. [NxEmu](https://www.nxemu.com/) loads the DNSP/DXCI from `nx decrypt` or `nx rebuild`. [Lichii](https://github.com/zortos293/Lichii/blob/nx2/src/core/loader/loader.cpp) and [Orchid](https://github.com/MythosOfs/Orchid/blob/main/src/core/loader/loader.cpp) load `.nx` and `.nup`; [Eglantine](https://github.com/Eglantine-Community/Eglantine/blob/nx2/src/core/loader/loader.cpp) loads `.nup`. |
| Switch 2 | `.nx` or `.nup` | [Lichii](https://github.com/zortos293/Lichii/blob/nx2/src/core/loader/loader.cpp) and [Orchid](https://github.com/MythosOfs/Orchid/blob/main/src/core/loader/loader.cpp) load `.nx` and `.nup`; [Eglantine](https://github.com/Eglantine-Community/Eglantine/blob/nx2/src/core/loader/loader.cpp) loads `.nup`. Decrypted dumps only. |
| PlayStation | CHD | [DuckStation](https://github.com/stenzek/duckstation/blob/master/README.md) loads CHD. For LibCrypt games, keep the `.sbi` file next to the CHD ([details](https://github.com/stenzek/duckstation/blob/master/README.md#libcrypt-protection-and-sbi-files)). |
| PlayStation 2 | CHD for emulation; ZSO for hardware | [PCSX2](https://github.com/PCSX2/pcsx2/blob/master/pcsx2/VMManager.cpp) loads CHD and ZSO. [Open PS2 Loader](https://github.com/ps2homebrew/Open-PS2-Loader/blob/master/README.md) loads ZSO in its `latest` build; its v1.1.0 stable release needs ISO. |
| PSP | CSO | [PPSSPP](https://www.ppsspp.org/docs/getting-started/dumping-games/) and custom firmware on a real PSP load CSO. PPSSPP 1.17+ also loads DVD-mode CHD. |
| Saturn | CHD | [Beetle Saturn](https://docs.libretro.com/library/beetle_saturn/) loads CHD. Convert from the CUE sheet to keep the track layout. |
| Dreamcast | CHD | [Flycast](https://github.com/flyinghead/flycast/blob/master/core/imgread/chd.cpp) loads GD-ROM CHDs. Convert from the `.gdi` set and keep it; extracting gives back a CUE sheet, not a GDI. |
| Xbox | XISO (`.iso`) | [xemu](https://github.com/xemu-project/xemu-website/blob/master/docs/docs/disc-images.md) needs the game partition, not a full Redump ISO. XISO trims the image but does not compress it. |
| Xbox 360 | ZAR | [Xenia Canary](https://github.com/xenia-canary/xenia-canary/blob/canary_experimental/src/xenia/emulator.cc) loads ZAR; upstream Xenia does not. |
| LaserDisc | CHD | [MAME](https://docs.mamedev.org/tools/chdman.html) loads LaserDisc CHDs made from a supported AVI. |

PS3 ISOs compress to CHD, but no RPCS3 release loads CHD yet ([PR 19459](https://github.com/RPCS3/rpcs3/pull/19459)), so `organize` and the GUI best-format conversion keep PS3 games as decrypted ISOs. DS and Vita operations do not produce compressed formats.

## Organize targets

`rom-converto organize` picks these recommendations for you: it sorts a library
folder into per-console folders and converts each file to the best archival format
for its console. The per-console targets and behavior are described under
[organize](cli.md#organize).

## Inspection support

`info` reads metadata from every conversion format above, plus:

- PS1, PS2, PSP, and PS3 discs, also inside CHD and CSO
- PKG files for PSP, PS3, PS Vita, PS4, and PS5; Vita VPK; PSP EBOOT.PBP
- Switch firmware folders, firmware `.zip`, and firmware `.dnsp`
- Cartridge ROMs for NES, FDS, SNES, Nintendo 64, Game Boy, Game Boy Color, Game Boy
  Advance, Virtual Boy, Mega Drive/Genesis, 32X, Master System, Game Gear, WonderSwan,
  Neo Geo Pocket, Lynx, and Atari 7800

PS4 and PS5 packages are inspect-only (see [PS4 and PS5 PKG files](#ps4-and-ps5-pkg-files)).
Shared extensions (`.iso`, `.rvz`, `.gcz`, `.wia`, `.cue`, `.ngc`) are told apart by file
content. An extension alone is not proof that a file is a valid image.

## Examples

```text
rom-converto dol compress game.gcm game.rvz
rom-converto rvl decompress game.rvz game.wbfs
rom-converto nx compress --keys prod.keys game.nsp
rom-converto chd compress game.cue game.chd
rom-converto xbox convert ./extracted-game game.xiso
```
