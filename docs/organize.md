# Organize a ROM library

`rom-converto organize` sorts a messy ROM library into per-console folders and converts each file to the best archival format for its console. Run it from the CLI, or use the **Organize** page in the desktop app. Both take the same options.

Each console gets its default compressed format: CHD for PS1, PS2, Saturn, Sega CD, and Dreamcast, RVZ for GameCube and Wii, NSZ or XCZ for Switch, Z3DS for 3DS, WUA for Wii U, CSO for PSP, and zipped cartridge ROMs. See [Targets by console](#targets-by-console) for the full list.

Organize can also:

- Rename files against a DAT database.
- Keep one release per game.
- Write multi-disc playlists.
- Lay out folders for [Batocera](https://batocera.org/), [RetroDECK](https://retrodeck.net/), [ROCKNIX](https://rocknix.org/), [ES-DE](https://es-de.org/), [MinUI](https://github.com/shauninman/MinUI), [Onion](https://github.com/OnionUI/Onion), [MiSTer](https://github.com/MiSTer-devel/Main_MiSTer), [Analogue Pocket](https://www.analogue.co/pocket), and [RomM](https://github.com/rommapp/romm).

Files already in their target format are copied unchanged, and unrecognized files are skipped. Running `organize` again on an organized library only fills the gaps.

## Quick start

```sh
# Preview the sorted library without writing anything
rom-converto organize ./library --output-dir ./sorted --dry-run

# Run it for real
rom-converto organize ./library --output-dir ./sorted

# Keep one release per game, preferring USA, then Europe, in letter folders
rom-converto organize ./library --output-dir ./sorted --dat --single --prefer-region USA,EUR,JPN --dir-letter
```

`--output-dir` is required unless the config file or a preset supplies `organize.output_dir`. A dry run still extracts each archive to the temp directory, because detection needs the archive member. See [Dry run](cli.md#dry-run).

## Common tasks

### Target a frontend such as Batocera

Frontend tokens in `--output-template` put each console into the ROM folder name a frontend documents, such as `{batocera}` or `{onion}`. See [Output tokens](#output-tokens) for the full list and how they resolve.

```sh
# File every game where Batocera expects it
rom-converto organize ./library --output-dir /userdata/roms --output-template "{batocera}/{basename}.{ext}"

# File every console into the folder the Onion frontend expects under /roms
rom-converto organize ./library --output-dir /roms --output-template "{onion}/{basename}.{ext}"
```

### Rename against a DAT

`--dat` hashes every file and matches it against the online Playmatch database. A hash-verified match renames the file to its canonical [No-Intro](https://no-intro.org/) or [Redump](http://redump.org/) name. Everything else keeps its own name, and a failed match only prints a warning.

```sh
# Preview the renames
rom-converto organize ./library --output-dir ./sorted --dat --dry-run
```

- A dry run still hashes every file and queries the API, so previewing costs the same lookups as the real run.
- The `{basename}` token becomes the DAT canonical name when `--dat` renames a file. The `{game}` and `{dat}` tokens expose the matched game name and DAT name.
- Local DAT files are not read. Use `--api-base` to point a run at a different Playmatch instance.
- A file that matches only once its header is removed is written headerless. See [Headers, trimming, and patching](#headers-trimming-and-patching).

To rename files in place without sorting them, see [`dat rename`](library-tools.md#dat-command).

### Keep one release per game

`--single` keeps one release per parent/clone group, and the `--prefer-*` flags pick which one wins. The Playmatch match supplies the parent/clone link, so this needs `--dat`.

```sh
# Keep the best release per game, USA first, then Europe
rom-converto organize ./library --output-dir ./sorted --dat --single --prefer-region USA,EUR
```

See [One release per game](#one-release-per-game) for the full list of preferences and their order.

### Skip compression or decryption

All of these flags are off by default.

- `--no-compress` copies files in their current format instead of compressing them. An NSP stays an NSP and cartridge ROMs stay unzipped.
- `--no-decrypt` never decrypts. It keeps 3DS, PS3, and Wii U dumps encrypted. An encrypted 3DS ROM is still compressed, as it is.
- `--no-trim` leaves Xbox disc images untrimmed.
- `--no-migrate` leaves old CHD, GCZ, and WIA files as they are.

`--no-decrypt` and `--no-compress` cannot be combined with `--bundle`. `--no-trim` and `--no-migrate` can.

```sh
# Copy files as they are, without compressing
rom-converto organize ./library --output-dir ./sorted --no-compress

# Keep 3DS, PS3, and Wii U dumps encrypted
rom-converto organize ./library --output-dir ./sorted --no-decrypt
```

`--no-decrypt` and `--no-compress` also change how CDN dumps and split `.wud` sets are handled. See the [flag notes](#no-decrypt-and-no-compress-notes) for every case.

### Move instead of copy

`--move` deletes each source after its organized copy was written successfully. Skipped and failed files keep their sources. A `.cue` set removes every `.bin` and the `.cue` only after the output is in place.

```sh
# Move files into the sorted library
rom-converto organize ./library --output-dir ./sorted --move
```

These sources are kept even with `--move`:

- An archive that holds more than one entry. Only single-entry archives are released, plus archives whose entries all belong to one 3DS, Wii U, or Wii CDN title. This keeps sidecar files.
- Every source of a run with `--patch-only`. The unpatched original always stays.
- With `--verify-after`, a conversion whose format has no output check.
- Under `--on-conflict overwrite-invalid`, an existing output that cannot be verified.
- A source file that is also one of the run's outputs, such as a bin, track, or split part. `--move` never deletes it.
- Any item whose planned output path is its own source file. It is left untouched as already in place. This also holds through a symlinked folder, a bind mount, or a letter-case variant of the path.

A conversion never deletes its source when the output already existed. It also keeps its source when an existing output verifies valid under `--on-conflict overwrite-invalid`. The check only proves the container is self-consistent, not that this source produced it.

The one exception, shared with other ROM managers, is `--on-conflict overwrite-invalid` (**On conflict** set to **Overwrite if invalid** in the app). An existing archive, copy, or hardlink (never a symlink) that verifies valid counts as written, and its source is deleted. For an archive or copy, valid means it holds this source's data. An existing output of a different dump with the same name is rewritten.

Union filesystems such as mergerfs or Unraid's `/mnt/user` are not detected, so use the same folder spelling for input and output there. See [Toggles and in-place files](#toggles-and-in-place-files).

`--move-delete-dirs` controls deleting the emptied source folders. See [Cleaning up](#cleaning-up). Do not combine `--move` with `--clean` on a library you organize in steps. See [Clean up the output folder](#clean-up-the-output-folder).

### Clean up the output folder

`--clean` deletes files in the folders this run wrote to that this run did not produce. Preview it first with `--dry-run`, or keep the removed files with `--clean-backup`.

> [!WARNING]
> Do not combine `--clean` with a library you organize incrementally with `--move`. The current inputs define what belongs in a cleaned folder, so an output whose source is no longer in INPUT is stale. After a `--move` run the sources are gone, and a later `--clean` run over the same output folder removes the previously moved outputs. Use `--clean-backup` or `--dry-run` first when unsure.

```sh
# See what clean would delete
rom-converto organize ./library --output-dir ./sorted --clean --dry-run

# Clean, moving removed files to a backup folder instead of deleting them
rom-converto organize ./library --output-dir ./sorted --clean --clean-backup ./removed
```

Clean never deletes files under INPUT. A run that wrote nothing cleans nothing. See [What clean touches](#what-clean-touches) for the edge rules, and [Cleaning up](#cleaning-up) for the flags.

### Write playlists

`--playlists` writes one `.m3u` per multi-disc set, named after the set's base title, so emulators can swap discs. Add `--multi-disc-dirs` to put each set in its own folder.

```sh
# Write playlists, one folder per multi-disc game
rom-converto organize ./library --output-dir ./sorted --playlists --multi-disc-dirs
```

A dry run lists playlists only for disc folders that already exist on disk and never writes them. The rules for rewriting, keeping, and cleaning existing playlists are under [Cleaning up](#cleaning-up). To write playlists for an existing folder without organizing it, see [`playlist`](library-tools.md#playlist-command).

## Special inputs

CDN dumps are not DAT-matched.

### 3DS CDN dumps

`organize` recognizes a 3DS CDN title folder without any flag. Each title becomes one decrypted `.zcia` in the 3DS output folder, named after the folder or archive.

A title folder holds these direct children:

- A `tmd` file (`tmd` or `tmd.<n>`).
- The content files (`00000000`, ...).
- Optionally a `cetk` or `.tik` ticket.

A zip, 7z, tar, or rar archive that holds exactly one such title, at its root or in one folder, is recognized too.

- With `--no-decrypt` the title becomes an encrypted `.cia` instead. With `--no-compress` alone it becomes a decrypted `.cia`.
- A title without a ticket gets one forged from the title ID and checked against the content hash. Nothing is ever written into the input folder.
- An archive that holds several CDN titles is skipped with a reason. A folder whose TMD is neither a 3DS, a Wii U, nor a Wii title is left alone.
- With `--move`, the title's files are deleted after the `.zcia` was written. An archive is deleted when every entry belonged to the title.
- Excluding any file of a title with `--input-exclude` skips the whole title.

### Wii U CDN dumps

`organize` recognizes a Wii U CDN title folder, or a zip, 7z, tar, or rar archive that holds one title. It reads the title the same way `wup cdn-to-wua` does (see [`wup`](consoles/wii-u.md#wup-command)). Each title becomes one `.wua` in the Wii U output folder, named after the folder or archive.

- With `--no-decrypt` or `--no-compress` the title is skipped, since a WUA holds decrypted, compressed content only.
- A title without a ticket derives its key the same way `wup cdn-to-wua` does.
- With `--move`, the title's files are deleted after the `.wua` was written. Files the `.wua` does not hold, such as an older `tmd.<N>` or a `notes.txt`, stay. An archive is deleted only when every entry went into the `.wua`.

### Wii CDN dumps

`organize` recognizes a Wii CDN title folder, or a zip, 7z, tar, or rar archive that holds one title. It reads the title the same way `rvl cdn-to-wad` does (see [`rvl`](consoles/gamecube-wii.md#rvl-command)). Each title becomes one `.wad` in the Wii output folder, `Wii/<name>.wad`, named after the folder or archive.

- A title needs the Wii common key, from the build or `--keys`, as with `rvl cdn-to-wad`.
- A title without a ticket derives its key and gets a fakesigned ticket the same way `rvl cdn-to-wad` does. A console WAD manager may refuse that `.wad`.
- With `--move`, the title's files are deleted after the `.wad` was written. Files the `.wad` does not hold, such as an older `tmd.<N>` or a `notes.txt`, stay. An archive is deleted only when every entry went into the `.wad`.

### 3DS bundles

`--bundle` packs each 3DS base game with its newest update and newest DLC, matched by title ID, into one [Azahar](https://azahar-emu.org/) bundle named after the base game. The extension follows the base:

- `.bcci` for a cartridge (`.3ds`, `.cci`).
- `.bcia` for a CIA.
- `.bcxi` for a CXI.

Bundles need Azahar 2127.0 or newer (see [Bundle ROMs](consoles/3ds-ds.md#bundle-roms)). A base game with no update or DLC still becomes a one-member bundle, so a later update can merge into it.

```sh
# Bundle each 3DS game with its newest update and DLC
rom-converto organize ./library --output-dir ./sorted --bundle
```

- Bundles need decrypted, compressed members. `--bundle` cannot be combined with `--no-decrypt` or `--no-compress`, also when either comes from the config file.
- These stay separate files: an update or DLC without a base, a title with more than one base game, a patched game, and members that stay encrypted (no keys, or `--allow-encrypted`).
- When the input holds several versions of an update or DLC, only the newest is bundled. The older ones are skipped and keep their sources.
- Every source keeps its own report row, and its output is the bundle. `--move` deletes the sources only after the bundle is written.
- `--single` with `--bundle` keeps the update and DLC of a kept base game.

If the output already holds a bundle, new members merge into it. See [Bundle merging](#bundle-merging) for the rules and the disk space needed.

## Desktop app

Under **Organize**, drop a library folder and pick a required output directory. The app then does four things:

- Detects every file.
- Optionally renames it through the online Playmatch database.
- Files it under `<output>/<console>/` following the layout template.
- Converts it to the best archival format for its console.

The default template is `{console}/{basename}.{ext}`. See [Output tokens](#output-tokens) for the tokens, and [Targets by console](#targets-by-console) for the formats. Files already in their target format are copied unchanged, and unrecognized files are skipped.

The toggles map to CLI flags:

- **Rename with DAT (online)** is `--dat`. It hashes every file and queries the Playmatch API, including during a dry run.
- **Move files** is `--move`. See [Move instead of copy](#move-instead-of-copy) for the rules, including what stays and the Overwrite if invalid exception.
- **Bundle 3DS updates and DLC** is `--bundle`. It packs each 3DS base game with its newest update and DLC into one Azahar bundle (`.bcci`, `.bcia`, or `.bcxi`), and merges newer updates or DLC into a matching bundle already in the output. It is off by default. See [3DS bundles](#3ds-bundles).
- **Keep Xbox disc images untrimmed** is `--no-trim`. **Keep old CHD, GCZ, and WIA files as they are** is `--no-migrate`. Both are off by default.
- **Keep 3DS, PS3, and Wii U dumps encrypted** is `--no-decrypt`. It is off by default.
- **Keep files in their current format** is `--no-compress`. It is off by default.

Bundles need decrypted, compressed members. While **Keep 3DS, PS3, and Wii U dumps encrypted** or **Keep files in their current format** is on, **Bundle 3DS updates and DLC** is disabled and the run does not bundle. Otherwise these two toggles behave as in the CLI. See [Skip compression or decryption](#skip-compression-or-decryption) and the [flag notes](#no-decrypt-and-no-compress-notes).

`.m3u` playlists for multi-disc sets are written on real runs only, never during a dry run.

The remaining options mirror the CLI flags. The page shows the common ones first and groups the rest into collapsible sections under the same headings as this page. A section starts open when any of its options is set.

- **Choosing what gets organized**: excluded input globs, name-regex include and exclude, language and region filters, kinds to drop or keep, and retail-only.
- **One release per game**: keep one release per parent/clone group (needs the DAT match) and the preferences that pick the winner: name regex, verified, good, language, region, revision, retail, and parent. A separate file-name regex breaks ties between inputs for the same game or the same output path. It applies after the already-placed and format preferences, whether or not One game per set is on.
- **Zip, links, and output layout**: letter folders with count, limit, and range grouping, and a folder per multi-disc game (with playlists on, the `.m3u` goes inside the game folder). It also holds:
  - Archive format: zip, 7z, tar, or tar.gz. Rar can be read but not written.
  - TorrentZip or RVZSTD for zip.
  - A zip-exclusion glob.
  - Hardlink, symlink, or reflink instead of copying already-correct files.
- **Headers, trimming, and patching**: header stripping (`nes`, `fds`, `a78`, `lnx`, `smc`/`sfc`), re-padding trimmed GBA/NDS dumps, and CRC32-matched patch application with a patch-only mode.
- **Cleaning up**: delete files in written output folders that the run did not produce, with exclusion globs and a flat backup folder. Empty folders, shown with Move files, controls source-folder deletion after moves.

**Verify after organize**, under Safety, checks archives, copies, and conversions after they are written. A conversion whose format has no output check (3DS, Wii U, Xbox, Xbox 360, and PS3) fails as unverified and keeps its source.

The conversion pages of the same operations have a **Delete originals after success** toggle. It maps to `--delete-source` and follows the same rules (see [Delete sources after conversion](batch-conversion.md#delete-sources-after-conversion)), including the [cleanup of emptied folders](technical.md#empty-folders-and-messages).

- Files queued from a dropped folder treat that folder like `-R` does: emptied folders inside it go, the folder itself stays.
- **Verify after conversion** is `--verify-after`. With both on, a source goes only after its output passed the check.
- A page that offers **Compute output hash** instead has no output check for its format, so the toggle is off while that option is on.
- The Wii U bundle page has the toggle in its Safety card.
- For the rest of the session, a conversion that would overwrite an output whose original a delete run removed fails instead, with or without the toggle.
- Two queued jobs that write the same output at the same time refuse each other instead of the last one winning.

## Reference

### Detection and archives

`organize` scans the INPUT library folder and sorts every recognized file into a per-console folder under `--output-dir`. A `.cue` file and the `.bin` tracks it lists are one item. Zip, 7z, tar, and rar archives are read transparently. The image inside is converted, while the archive itself is what the row reports.

- Only the first member, by name, with a supported extension is organized per archive. Other members stay in the archive, and with `--move` such an archive keeps its source.
- An archive holding one 3DS, Wii U, or Wii CDN title is the exception. See [3DS CDN dumps](#3ds-cdn-dumps), [Wii U CDN dumps](#wii-u-cdn-dumps), and [Wii CDN dumps](#wii-cdn-dumps).
- Detection needs the member, so a dry run extracts each archive to the temp directory just like the real run.
- Files whose console or target cannot be determined are skipped, including archives without a recognizable member. One odd file never fails the run.

### Toggles and in-place files

Every toggle a config file can set takes an explicit value. The bare flag means true and `--flag=false` means false, overriding `[organize]` in the config file. List flags take an empty value (`--filter-language=`, `--clean-exclude=`) as an explicit empty list. `--prefer-revision any` is the explicit no-preference.

An item whose planned output path is its own source file is skipped as already in place and left untouched. This also holds when the two paths spell the same file differently:

- A symlinked folder.
- A bind mount.
- A letter-case or Unicode normalization variant on a case-insensitive volume.

Union filesystems (mergerfs, or Unraid's `/mnt/user` against `/mnt/diskN`) show the same file on a different device, so those spellings are not detected. Give INPUT and `--output-dir` the same spelling there.

### Core flags

```sh
rom-converto organize <INPUT> --output-dir <DIR> [--output-template <TEMPLATE>] [--dat]
rom-converto organize <INPUT> --output-dir <DIR> [--move] [--playlists] [--multi-disc-dirs] [--max-depth N]
rom-converto organize <INPUT> --output-dir <DIR> [--on-conflict POLICY | -f] [--report FILE]
rom-converto organize <INPUT> --output-dir <DIR> [--keys FILE] [--key FILE] [--seeddb FILE] [--allow-encrypted] [--bundle] [--no-trim] [--no-migrate] [--no-decrypt] [--no-compress] [--api-base URL]
rom-converto organize <INPUT> --output-dir <DIR> [--dat] [--single] [--prefer-region USA,EUR,JPN] [--dir-letter] [--clean]
```

| Flag | Description |
|---|---|
| `--output-dir <DIR>` | Root of the organized library. Required unless the config file or a preset supplies `organize.output_dir` |
| `--output-template <TEMPLATE>` | Layout inside `--output-dir`. Defaults to `{console}/{basename}.{ext}`. See [Output tokens](#output-tokens) |
| `--dat` | Rename files to their No-Intro/Redump names using the Playmatch DAT service (online) |
| `--move` | Delete each source after it was organized successfully. See [Move instead of copy](#move-instead-of-copy) |
| `--playlists` | Write `.m3u` playlists for multi-disc sets in the output folders. See [Cleaning up](#cleaning-up) |
| `--max-depth <N>` | Limit the library scan depth. `1` = top level only. Omit for unlimited |
| `--on-conflict <POLICY>`, `-f` | What to do when an output already exists. See [Conflict policy](cli.md#conflict-policy) |
| `--report <FILE>` | Write a run report. See [Run reports](cli.md#run-reports) |
| `--keys <FILE>` | `prod.keys` or any console key file. See [Key files](keys.md) |
| `--key <FILE>` | Disc key file or disc key list for every PS3 and Wii U disc in the run. See [Key files](keys.md) |
| `--seeddb <FILE>` | Use only this `seeddb.bin` for 3DS seeds, with no CDN fetch. See [3DS seeds](keys.md#3ds-seeds) |
| `--allow-encrypted` | Compress an encrypted 3DS ROM anyway, still encrypted, even though it barely compresses |
| `--bundle` | Pack each 3DS base game with its newest update and newest DLC into one Azahar bundle. Off by default. See [3DS bundles](#3ds-bundles) |
| `--no-trim` | Copy Xbox full disc images as they are instead of trimming them to XISO. Off by default |
| `--no-migrate` | Copy CHD v1-4, GameCube GCZ, and Wii GCZ or WIA images as they are instead of migrating them to CHD v5 or RVZ. Off by default |
| `--no-decrypt` | Never decrypt: keep 3DS, PS3, and Wii U dumps encrypted. Off by default. See the [notes](#no-decrypt-and-no-compress-notes) |
| `--no-compress` | Copy files in their current format instead of compressing them. Off by default. See the [notes](#no-decrypt-and-no-compress-notes) |
| `--api-base <URL>` | Playmatch API base URL for this run. Defaults to the public instance |
| `--verify-after` | Verify each written archive, copy, or converted output right after writing it. See the notes below |

**Notes**

- `--keys` is used as `prod.keys` when it holds a Switch key, else `prod.keys` is searched. A conversion of another console gets the file only when it holds keys for that console.
- `--key`: each disc takes the key from the file that decrypts it.
- `--allow-encrypted`: without it, an encrypted `.cia`, `.3ds`, or `.cci` is decrypted first when 3DS keys are available, and refused when they are not.
- `--verify-after` checks size and CRC32 for archives (zip, 7z, tar, tar.gz) and copies, plus TorrentZip/RVZSTD structure for zips. Conversions run the format's own verify. A failed post-write check fails the row. Links are not checked, since they write no new data.
- `--verify-after`: conversions whose format has no output check (3DS, Wii U, Xbox, Xbox 360, and PS3) fail as unverified and keep their source.
- `--verify-after`: a failed check also drops the output's `--clean` protection, so the same or a later `--clean` run sweeps the invalid output as stale. An output whose check could not run is kept.

#### No-decrypt and no-compress notes

Both flags cannot be combined with `--bundle`.

- `--no-decrypt`: an encrypted 3DS ROM is compressed as it is, a 3DS CDN title becomes an encrypted `.cia`, and an encrypted PS3 ISO or a Wii U `.wud` or `.wux` is copied.
- `--no-decrypt`: a Wii U CDN title and a split `.wud` set are skipped with a reason, since they only convert to WUA.
- `--no-compress`: an NSP stays an NSP, a cartridge ROM stays unzipped, and a disc image stays an ISO, `.wud`, or `.wux`.
- `--no-compress`: an encrypted 3DS ROM is only decrypted, keeping its extension. It is copied as is with `--no-decrypt`, or under `--allow-encrypted` when it cannot be decrypted. A 3DS CDN title becomes a `.cia`.
- `--no-compress`: a Wii U CDN title and a split `.wud` set are skipped with a reason, since they only convert to WUA.
- `--no-compress`: a cue or gdi set is copied with all its tracks next to the sheet, and the sheet is rewritten to name them. `--link-mode` copies such a set, since its sheet changes.
  - A set with one track file takes the sheet's name.
  - A track whose name starts with the old sheet name swaps it for the new one (`Orig (Track 1).bin` becomes `New (Track 1).bin`).
  - Any other track is numbered in sheet order (`New (Track 2).bin`).
- `--no-compress`: a file inside an archive is extracted and copied uncompressed. A zipped `.gba` lands as a bare `.gba`, and a cue or gdi set in an archive is copied as a set.
- `--no-compress`: a cue or gdi set in an archive fails when its sheet does any of these:
  - Names a track outside the sheet's folder.
  - Names a track by a name that is unsafe on disk.
  - Names one track twice.
  - Names a track the archive lacks.

### Targets by console

| Console | Target |
|---|---|
| GameCube | RVZ |
| Wii | RVZ. CDN dumps become a `.wad` |
| Nintendo 3DS | Z3DS (`.zcci`, `.zcia`, ...), or an Azahar bundle with `--bundle` |
| Switch | NSZ / XCZ; needs `prod.keys`. Copied as is with `--no-compress`. `.nup` and `.nx` are not organize targets |
| Wii U | WUA. CDN dumps become a `.wua` |
| PS1, PS2, Saturn, Sega CD, Dreamcast (`.cue` or `.gdi`), LaserDisc | CHD |
| PSP | CSO, or copied as is with `--no-compress` |
| Xbox (full disc image) | XISO (the game partition), or copied as is with `--no-trim` |
| Xbox 360 disc | ZAR, or copied as is with `--no-compress` |
| PS3 (encrypted ISO) | Decrypted ISO. Copied as is with `--no-decrypt` |
| CHD v1-v4 | CHD v5, or copied as is with `--no-migrate` |
| Cartridge ROMs, Nintendo DS | ZIP, or another archive format |
| Already in its target format | Copied unchanged, or hardlinked, symlinked, or reflinked with `--link-mode` |
| Anything unrecognized | Skipped |

**Notes**

- GameCube: a GCZ is copied as is with `--no-migrate`, an ISO with `--no-compress`.
- Wii: a GCZ or WIA is copied as is with `--no-migrate`, an ISO or WBFS with `--no-compress`.
- Nintendo 3DS: an encrypted ROM is decrypted first when 3DS keys are available, and refused without keys unless `--allow-encrypted`. CDN dumps become a decrypted `.zcia`.
- Nintendo 3DS with `--no-decrypt`: an encrypted ROM is compressed as it is, and CDN dumps become an encrypted `.cia`.
- Nintendo 3DS with `--no-compress`: an encrypted ROM is only decrypted, anything else is copied as is, and CDN dumps become a `.cia`.
- Wii U with `--no-decrypt` or `--no-compress`: a `.wud` or `.wux` is copied as is, and CDN dumps and split `.wud` sets are skipped.
- PS1, PS2, Saturn, Sega CD, Dreamcast, LaserDisc: with `--no-compress` the image is copied as is. A cue or gdi set keeps its tracks, renamed to match the sheet, also out of an archive.
- PS3: the disc key comes from `--key`, a sibling `.dkey` or `.key`, `ps3_disc.keys`, or the embedded key database.
- Cartridge ROMs and Nintendo DS: ZIP is TorrentZip, or RVZSTD with `--zip-format rvzstd`. Use `--archive-format` for 7z, tar, or tar.gz.
- Cartridge ROMs and Nintendo DS with `--no-compress`: copied unzipped, also out of an archive, under the headerless extension when `--remove-headers` strips a header.

Each output lands under a folder named for the detected console. The names are `GameCube`, `Wii`, `WiiU`, `Switch`, `3DS`, `NDS`, `PSP`, `PS1`, `PS2`, `PS3`, `Xbox`, `Xbox 360`, `LaserDisc`, `Vita`, and classic names such as `NES`, `SNES`, `Saturn`, or `Dreamcast`. The default `{console}/{basename}.{ext}` template puts that name into the path.

A CHD or CSO/ZSO input carries no console of its own. It is filed under `CHD` or `CSO` unless a `--dat` match supplies the platform name. A file whose console cannot be identified at all lands at the output root with a warning.

### Choosing what gets organized

Filters combine with AND: an item must pass every filter you set. Names and tags come from the DAT match with `--dat`, and from the file name's No-Intro, Redump, or TOSEC tags otherwise. An item that carries no tag for a filter never passes it.

| Flag | Description |
|---|---|
| `--input-exclude <GLOB>` | Skip inputs whose path relative to INPUT matches this glob. Repeatable. See the notes below |
| `--filter-regex <REGEX>` | Keep only items whose game name matches. Repeatable, any match passes |
| `--filter-regex-exclude <REGEX>` | Drop items whose game name matches. Same matching rules |
| `--filter-language <CODES>` | Keep only items in these two-letter languages, for example `EN,FR` |
| `--filter-region <CODES>` | Keep only items in these region codes, for example `USA,EUR,JPN,WORLD` |
| `--no-type <KINDS>` | Drop items of these kinds |
| `--only-type <KINDS>` | Keep only items of these kinds |
| `--only-retail` | Keep only retail releases. `unlicensed` stays retail |

**Notes**

- `--input-exclude`: brace globs are fine because values are never comma-split. `*` stops at `/`, so a recursive match needs `**/`.
- `--input-exclude`: an excluded file is never cleaned or moved. A cue sheet with its bins, or a split `.wud` set, is dropped whole when any member matches.
- `--input-exclude`: when every file is excluded, the run finishes with a note and exit code 0.
- `--filter-regex`: the game name is the DAT name with `--dat`, else the file name without its extension. The `/pattern/flags` form other ROM managers use is accepted.
- `--filter-language`: a game with no language tag falls back to its region's primary language. A game with neither is dropped.
- `--only-retail` drops bios, device, alpha, bad, beta, bootleg, cracked, debug, demo, fixed, hacked, homebrew, overdump, pendingdump, pirated, program, prototype, sample, trained, translated, and aftermarket entries.

Kinds are `bios`, `device`, `unlicensed`, `debug`, `demo`, `beta`, `sample`, `prototype`, `program`, `aftermarket`, `homebrew`, `alpha`, `bootleg`, `cracked`, `fixed`, `hacked`, `overdump`, `pendingdump`, `pirated`, `trained`, `translated`, `bad`, and `unverified`. `unverified` matches names that lack the classic `[!]` marker, so `--no-type unverified` drops every No-Intro or Redump named game. `device` never matches anything.

### One release per game

`--single` keeps one release per parent/clone group. Grouping needs `--dat`, because the Playmatch match supplies the parent/clone link. Games without a link are handled like this:

- They are grouped by platform and by title without its tags, so `Game (USA)` and `Game (Europe)` count as one game. Each disc of a set is kept.
- They stay out of a parent/clone group with the same title. A parent only counts as linked when the input also holds one of its clones.
- Updates and DLC without a link are not grouped. They stay even when another region of their game is kept. With `--bundle`, 3DS updates and DLC that can be bundled [follow their base game](#3ds-bundles).

Without `--dat`, these are rejected:

- `--single`.
- Any `--prefer-*` flag set to an enabling value, except `--prefer-filename-regex`.

The explicit no-op forms (`--prefer-verified=false`, `--prefer-revision any`, `--prefer-game-regex=`) are accepted without `--dat`.

`--prefer-filename-regex` also works without `--dat`. It breaks ties between inputs for the same game or the same output path (after the already-placed and format preferences), not group winners. A trimmed GBA or DS ROM that the run does not restore always loses to a full one, unless it is already placed.

The `--prefer-*` flags pick the winner inside a group, applied in this priority order: `--prefer-game-regex`, `--prefer-verified`, `--prefer-good`, `--prefer-language`, `--prefer-region`, `--prefer-revision`, `--prefer-retail`, `--prefer-parent`. Languages and regions are priority lists: the earliest listed code wins.

When no preference decides, a retail release wins over a demo or beta, then the input scanned first wins. A preference can still pick the demo: `--prefer-region USA` takes a USA demo over a European full game. Add `--only-retail` to leave demos and betas out.

| Flag | Description |
|---|---|
| `--single` | Keep one release per parent/clone group. Requires `--dat` |
| `--prefer-game-regex <REGEX>` | Prefer the release whose game name matches. Repeatable, first match wins |
| `--prefer-verified` | Prefer dumps whose game name carries the classic `[!]` verified-dump marker (a name check, not hash verification) |
| `--prefer-good` | Prefer releases whose game name lacks the classic `[b]` bad-dump marker |
| `--prefer-language <CODES>` | Prefer these languages, highest priority first |
| `--prefer-region <CODES>` | Prefer these regions, highest priority first |
| `--prefer-revision <older\|newer\|any>` | Prefer the older or the newer revision. `any` is the explicit no-preference, overriding the config |
| `--prefer-retail` | Prefer retail releases (the kinds `--only-retail` drops) |
| `--prefer-parent` | Prefer the parent release over a clone |
| `--prefer-filename-regex <REGEX>` | Prefer the input whose own file name matches this regex. Repeatable, first match wins. See above |

### Zip, links, and output layout

| Flag | Description |
|---|---|
| `--dir-letter` | Put each output into a folder named after the first letters of its file name |
| `--dir-letter-count <N>` | How many leading letters the folder uses, 1 through 26. Default `1`. Ignored unless `--dir-letter` is on (flag or config) |
| `--dir-letter-limit <N>` | Cap how many items a letter folder holds. A letter over the cap is split into numbered folders. Ignored unless `--dir-letter` is on (flag or config) |
| `--dir-letter-group` | Merge adjacent letter folders into ranges sized by the limit, such as `A-C` and `D-F`. Requires `--dir-letter-limit`. Ignored unless `--dir-letter` is on (flag or config) |
| `--multi-disc-dirs` | Place each multi-disc set in its own folder named after the game. See the notes below |
| `--archive-format <FORMAT>` | Archive format for cartridge and DS outputs: `zip` (default), `7z`, `tar`, or `tar.gz` |
| `--zip-format <FORMAT>` | Zip structure for cartridge outputs: `torrentzip` (default) or `rvzstd`. Applies only when the archive format is zip |
| `--zip-exclude <GLOB>` | Copy instead of zip when the planned archive path under `--output-dir` matches this glob. See the notes below |
| `--link-mode <MODE>` | Replace the copy of an already-correct file with a `hardlink`, `symlink`, or `reflink`. `symlink` cannot be combined with `--move` (flag or config) |
| `--symlink-relative` | Make `--link-mode symlink` links relative instead of absolute |

**Notes**

- `--multi-disc-dirs` example: `PS1/Final Fantasy VII (USA)/Final Fantasy VII (USA) (Disc 1).chd`.
- `--multi-disc-dirs`: a set is two or more outputs in the same output folder whose names share a base title and carry a Redump or TOSEC disc token (`(Disc 1)`, `Disc 1 of 2`). Single-disc titles stay flat, and a set whose folder already carries the game name is not nested again.
- `--multi-disc-dirs`: the folder sits below the letter folder when `--dir-letter` is on. A set never splits across the numbered folders of `--dir-letter-limit`, so the folder holding it may exceed the limit.
- `--multi-disc-dirs`: with `--playlists` the `.m3u` is written inside the game folder and lists bare file names. It is only derived for chd, cue, iso, cso, zso, and rvz outputs.
- `--multi-disc-dirs`: a set forms from the discs one run organizes. A disc added in a later run is placed flat beside the existing game folder.
- `--multi-disc-dirs` with `--clean`: the game folder is cleaned recursively like every folder the run wrote into, including one that already existed under the game's name. Keep other files out of it or protect them with `--clean-exclude`.
- `--multi-disc-dirs`: clean removes files only, so turning the option off later leaves the emptied game folders behind, as with letter folders.
- `--multi-disc-dirs`: reshuffling an already flat library in place (INPUT is `--output-dir`, with `--move`) keeps the old flat `.m3u`, since files under INPUT are never deleted. Remove it by hand.
- `--zip-exclude` matches any extension (for example `**/*.7z`). `*` stops at `/`, so a recursive match needs `**/`.
- `--zip-exclude`: an empty value (`--zip-exclude=`, or `zip_exclude = ""` in the config) is the explicit no-exclusion override.

Links are placed for plain, unpatched sources. An input archive that needs no repacking (see below) is linked as a whole. Other archive members, patched variants, and header-stripped or padded payloads are repacked or copied instead (the row detail of a copy says so).

- Hardlinks and reflinks need the source and the output on the same filesystem. A link across that boundary fails the item.
- Reflinks also need a filesystem with copy-on-write clones (for example APFS, Btrfs, XFS, ReFS). Elsewhere the item fails.
- A symlink never replaces an existing file on another filesystem (another drive, share, or mount), because that file can be the source itself under a second path. The item fails. Remove the file only when you are sure it is a separate copy, then run again.
- An old symlink follows `--on-conflict` like any other output. One whose target is missing counts as no output, so it is always replaced.
- With `--link-mode symlink`, an old symlink that fails for another reason, such as a loop, is kept and the item fails. In a union folder it can hide the source. Remove it on the disk that holds it, not through the union folder.
- **Data loss:** some second paths to the source are not detected, such as two folders of one share that show the same file, or a union folder where an old symlink hides the source. The new link can then replace the only copy. This needs `--on-conflict overwrite` or `overwrite-invalid`, or an old symlink whose target is missing. Give INPUT and `--output-dir` the same spelling in every run. See [Toggles and in-place files](#toggles-and-in-place-files).

`--symlink-relative` computes the relative target from the resolved output folder (the folder the link itself is written into) by stripping the common path prefix. On Windows, a link whose target is on another drive, a mapped network drive, or a subst drive stays absolute.

Cartridge ROMs and DS games are zipped as TorrentZip. The same ROM always produces a byte-identical archive, so checksums stay stable across tools.

- `--zip-format rvzstd` writes Zstandard-compressed RVZSTD zips instead. They are smaller, but far fewer tools read them.
- `--archive-format` writes 7z (LZMA2), tar (uncompressed), or tar.gz instead of zip, without timestamps, so the same ROM still gives the same archive.
- Rar can be read but not written.

An input archive in another format is repacked (`Game.zip` becomes `Game.7z`; `Game.7z` or `Game.rar` becomes `Game.zip` by default). An input already in the chosen format whose single member has the planned name is copied through untouched, or linked with `--link-mode`. For zip, this needs a valid TorrentZip or RVZSTD input in the requested flavour. Header removal, trim padding, and patches always rewrite.

### Headers, trimming, and patching

| Flag | Description |
|---|---|
| `--remove-headers[=EXTS]` | Strip known ROM headers so the archived file hashes like its No-Intro/Redump dump. See the notes below |
| `--trim-add-padding` | Restore trimmed GBA and NDS dumps to their full size. See the notes below |
| `--patch <PATH>` | Apply patches from files or folders, matched to inputs by CRC32. Repeatable. See the notes below |
| `--patch-only` | Write only patched copies; inputs without a matching patch are skipped. Requires `--patch` |

**Notes**

- `--remove-headers` strips `nes`, `fds`, `a78`, `lnx` (becomes `.lyx`), and `smc`/`sfc` (become `.sfc`) headers.
- `--remove-headers`: given bare, or `--remove-headers=all`, every detected header is stripped. `--remove-headers=nes,fds` limits which. `--remove-headers=none` strips nothing, overriding the config. An empty value (`--remove-headers=`) is rejected.
- `--remove-headers` with `--dat`: a file that matches the DAT only once its header is removed is written headerless whatever this flag says, including `--remove-headers=none`. A match in a `(Headered)` DAT keeps the header.
- `--trim-add-padding`: a ROM with the footer of [`trim`](library-tools.md#trim-and-untrim-commands) is restored to its exact original. Without a footer, the size is a guess: a ROM is padded with `0xFF` as [`untrim`](library-tools.md#trim-and-untrim-commands) does.
- `--trim-add-padding` with `--dat`: a verified padded match uses the size and fill byte it verified. A ROM that matches the DAT without padding is not padded, and neither is a ROM without a footer that matches only by name and size. Padded forms above 64 times the size of the ROM's data, or of its archive when that is smaller, are not looked up.
- `--trim-add-padding` writes a ROM that `untrim` refuses as it is. The exception is a DS ROM shorter than the data size in its header: it is padded when the DAT verifies the padded form.
- `--patch` accepts `.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, or `.vcdiff`/`.xdelta`/`.xdelta3`/`.xd3` (VCDIFF).
- `--patch`: BPS and UPS carry the source CRC32. Every other format pairs through the CRC32 in the patch file name: `[XXXXXXXX]`, `(XXXXXXXX)`, `0xXXXXXXXX`, or a bare 8-hex run containing a letter A-F.
- `--patch`: the APS declared size and the `.rup` source and target MD5 are checked when the patch is applied. APS per-block checksums are not checked, and APS patches pair to their source by the CRC32 in the patch file name.
- `--patch`: a patched copy is written alongside the untouched original.
- `--patch-only`: the unpatched original always stays, even with `--move`.

To patch a single ROM, see [`patch apply`](library-tools.md#patch-command).

### Bundle merging

When the output already holds a bundle with a title's base game, these rules apply. They hold whatever `--on-conflict` says.

- A newer update or DLC from the input (or DLC the bundle does not have yet) is merged into that bundle at its existing path.
- The old bundle is replaced only after the new one is fully written, and the older version it superseded is dropped.
- An input member that is not newer, or a base the bundle already holds, is skipped as already bundled and keeps its source.
- If two bundles in the output hold the same base game, the title is skipped.
- A bundle that a run merges into or keeps is never replaced by another input with the same output name. That input is skipped.

A file at the bundle path that is not a matching bundle follows `--on-conflict` like any other output.

Other bundle limits:

- Members are converted to a scratch folder next to the bundle first, so a bundle needs about twice its size free. A merge needs the old and new bundle side by side.
- 3DS outputs have no output check. With `--verify-after`, every 3DS row fails as unverified and keeps its source, and no bundle is written or merged.

### What clean touches

These rules back the [Clean up the output folder](#clean-up-the-output-folder) task.

- Clean only considers the folders that received output this run: the template-level folder of each output, with letter and multi-disc subfolders counting as part of it. A run that wrote nothing cleans nothing.
- If any item fails to stage, resolve its output path, or match the DAT, clean is skipped for the whole run. A warning and a failed clean row record it.
- Clean never deletes files under INPUT, even when the input folder is inside the output folder or reached through another spelling of the same path.
- On macOS and Linux, clean also keeps a hardlink to a file scanned under INPUT, since both names are the same file. After a layout change with `--link-mode hardlink`, remove the old links by hand.
- Existing files under INPUT are never overwritten either, and a conversion keeps such an output.
- Union filesystem spellings are not detected. See [Toggles and in-place files](#toggles-and-in-place-files).
- A dry run reports what would be cleaned without deleting it.

### Cleaning up

```sh
rom-converto organize <INPUT> --output-dir <DIR> [--clean] [--clean-exclude GLOB] [--clean-backup DIR] [--move-delete-dirs MODE]
```

Read [Clean up the output folder](#clean-up-the-output-folder) before using `--clean`. It deletes files.

| Flag | Description |
|---|---|
| `--clean` | Delete files inside the folders this run wrote to that this run did not produce |
| `--clean-exclude <GLOB>` | Never delete files matching this glob, relative to `--output-dir` (absolute globs also work). Repeatable |
| `--clean-backup <DIR>` | Move cleaned files here instead of deleting them, flat, with a ` (n)` suffix on name collisions |
| `--move-delete-dirs <MODE>` | With `--move`, delete emptied source folders: `never`, `auto` (the default), or `always` |

**Notes**

- `--clean`: an output whose post-write verification (`--verify-after`) failed is not protected. It is swept as stale, since it is invalid. One whose check could not run is kept.
- `--clean-exclude`: `*` stops at `/`, so a recursive match needs `**/`. Matching ignores letter case. An empty value (`--clean-exclude=`) is an explicit empty list.
- `--move-delete-dirs`: `auto` deletes only folders this run emptied. `always` deletes every empty folder under INPUT, including ones that were already empty.

**Playlists and clean**

`--playlists` treats the playlists this run derives (one per multi-disc set, named after the set's base title) as derived data. They are planned before cleaning, so they are kept and never cleaned.

- They are rewritten after cleaning only when their contents changed, with a `rewrote playlist that differed` row detail, regardless of `--on-conflict`.
- A playlist whose contents did not change is reported as already current.
- One whose disc set was cleaned away is removed with it.
- A playlist is built from the cleaned disc folders, so it only lists files that survived cleaning.

Playlists under INPUT and other `.m3u` files follow these rules:

- An existing `.m3u` whose own location is under INPUT (including through a symlinked output folder) is never deleted. It is rewritten only when it is the tool's own output for the discs it lists (bare disc-file names of the playlist's title in planner order).
- Anything else under INPUT (comments, reordering, foreign lines) is kept with a `playlist is under the input directory` skip row. A read-only `.m3u` is refused with a warning.
- Any other `.m3u` in a cleaned folder is deleted like any stale file unless `--clean-exclude` protects it. A symlinked `.m3u` is never written through.
- Cleaned files and written playlists are printed as rows, like every other output.

### Output tokens

Organize templates accept the shared `--output-template` tokens (see [Output-path templates](cli.md#output-path-templates)) plus these:

| Token | Resolves to |
|---|---|
| `{language}` | The game's first language, or its region's primary language |
| `{type}` | Release type: `Retail`, `BIOS`, `Demo`, `Beta`, `Prototype`, and so on |
| `{game}` | The matched database game name: what `--dat` renames the file to |
| `{dat}` | Name of the DAT the match came from |
| `{input_dir}` | The input file's folder, relative to the scanned input folder |
| `{region}` | With a DAT match, the DAT region code such as `USA`. Otherwise as documented under [Output-path templates](cli.md#output-path-templates) |
| `{latestVersion}` | The newest update version in a Switch container. Otherwise the same as `{version}`. See [Output-path templates](cli.md#output-path-templates) |
| `{contentCounts}` | Switch title counts such as `1G+1U+8D`. Empty for other consoles. See [Output-path templates](cli.md#output-path-templates) |

A Switch, 3DS, or Wii U update or DLC without a title of its own takes `{title}` from its base game, or from an update of it, in the same run. It does not when that would give two outputs the same path. To keep the game, its updates, and its DLC under separate names, add `{contentType}` or `{titleId}` to the template, for example `{console}/{title} [{titleId}].{ext}`.

Frontend tokens resolve to the ROM folder name each frontend documents for the detected console: `{adam}`, `{batocera}`, `{crossmix}`, `{es}`, `{funkeyos}`, `{minui}`, `{mister}`, `{miyoocfw}`, `{onion}`, `{pocket}`, `{retrodeck}`, `{rocknix}`, `{romm}`, `{spruce}`, `{twmenu}`.

- A console the frontend's documentation does not list resolves to an empty string, so the file lands one level up.
- Frontends that document a single flat ROM folder resolve empty for every console.

### Coming from other ROM managers

One `organize` run covers the copy/move, zip, test, clean, playlist, and report workflow of a typical ROM manager:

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

Not supported: local DAT files, generating DATs from a folder, arcade set merging and splitting (merged, split, non-merged sets, disk exclusion, excess or incomplete sets), DAT-level regex filters, per-game subfolders, multi-disc merging, one zip per DAT, reader/writer thread tuning, write retries, and extension fixing.
