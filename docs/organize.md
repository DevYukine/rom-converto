# Organize a ROM library

`rom-converto organize` sorts a messy ROM library into per-console folders and converts each file to the best archival format for its console. Run it from the CLI, or use the **Organize** page in the desktop app. Both take the same options.

Each console gets its default compressed format: CHD for PS1, PS2, PS3, Saturn, Sega CD, and Dreamcast, RVZ for GameCube and Wii, NSZ or XCZ for Switch, Z3DS for 3DS, WUA for Wii U, CSO for PSP, and zipped cartridge ROMs. See [Targets by console](organize-reference.md#targets-by-console) for the full list.

Organize can also:

- Rename files against a DAT database.
- Keep one release per game.
- Write multi-disc playlists.
- Lay out folders for [Batocera](https://batocera.org/), [RetroDECK](https://retrodeck.net/), [ROCKNIX](https://rocknix.org/), [ES-DE](https://es-de.org/), [MinUI](https://github.com/shauninman/MinUI), [Onion](https://github.com/OnionUI/Onion), [MiSTer](https://github.com/MiSTer-devel/Main_MiSTer), [Analogue Pocket](https://www.analogue.co/pocket), and [RomM](https://github.com/rommapp/romm).

Files already in their target format are copied unchanged, and unrecognized files are skipped. Running `organize` again on an organized library only fills the gaps.

This page covers the common tasks. The [organize reference](organize-reference.md) lists every flag and the organize template tokens.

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

Frontend tokens in `--output-template` put each console into the ROM folder name a frontend documents, such as `{batocera}` or `{onion}`. See [Output tokens](organize-reference.md#output-tokens) for the full list and how they resolve.

```sh
# File every game where Batocera expects it
rom-converto organize ./library --output-dir /userdata/roms --output-template "{batocera}/{basename}.{ext}"

# File every console into the folder the Onion frontend expects under /roms
rom-converto organize ./library --output-dir /roms --output-template "{onion}/{basename}.{ext}"

# File every game into RomM's platform folders, with lowercase file names
rom-converto organize ./library --output-dir ./roms --output-template "{romm}/{basename:lower}.{ext}"
```

`:lower` writes the value of a token in lowercase. When two files end up with the same name, `organize` writes one and skips the other as a duplicate. See [Output-path templates](cli.md#output-path-templates) for the other limits.

### Rename against a DAT

`--dat` hashes every file and matches it against the online Playmatch database. A hash-verified match renames the file to its canonical [No-Intro](https://no-intro.org/) or [Redump](http://redump.org/) name. Everything else keeps its own name, and a failed match only prints a warning.

```sh
# Preview the renames
rom-converto organize ./library --output-dir ./sorted --dat --dry-run
```

- A dry run still hashes every file and queries the API, so previewing costs the same lookups as the real run.
- The `{basename}` token becomes the DAT canonical name when `--dat` renames a file. The `{game}` and `{dat}` tokens expose the matched game name and DAT name.
- Local DAT files are not read. Use `--api-base` to point a run at a different Playmatch instance.
- A file that matches only once its header is removed is written headerless. See [Headers, trimming, and patching](organize-reference.md#headers-trimming-and-patching).

To rename files in place without sorting them, see [`dat rename`](library-tools.md#dat-command).

### Keep one release per game

`--single` keeps one release per parent/clone group, and the `--prefer-*` flags pick which one wins. The Playmatch match supplies the parent/clone link, so this needs `--dat`.

```sh
# Keep the best release per game, USA first, then Europe
rom-converto organize ./library --output-dir ./sorted --dat --single --prefer-region USA,EUR
```

See [One release per game](organize-reference.md#one-release-per-game) for the full list of preferences and their order.

### Skip compression or decryption

All of these flags are off by default.

- `--no-compress` copies files in their current format instead of compressing them. An NSP stays an NSP and cartridge ROMs stay unzipped. An encrypted 3DS ROM or PS3 ISO is only decrypted.
- `--no-decrypt` never decrypts. It keeps 3DS, PS3, and Wii U dumps encrypted. An encrypted 3DS ROM is still compressed, as it is. An encrypted PS3 ISO is copied.
- `--no-trim` leaves Xbox disc images untrimmed.
- `--no-migrate` leaves old CHD, GCZ, and WIA files as they are.

`--no-decrypt` and `--no-compress` cannot be combined with `--bundle`. `--no-trim` and `--no-migrate` can.

```sh
# Copy files as they are, without compressing
rom-converto organize ./library --output-dir ./sorted --no-compress

# Keep 3DS, PS3, and Wii U dumps encrypted
rom-converto organize ./library --output-dir ./sorted --no-decrypt
```

`--no-decrypt` and `--no-compress` also change how CDN dumps and split `.wud` sets are handled. See the [flag notes](organize-reference.md#no-decrypt-and-no-compress-notes) for every case.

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

Union filesystems such as mergerfs or Unraid's `/mnt/user` are not detected, so use the same folder spelling for input and output there. See [Toggles and in-place files](organize-reference.md#toggles-and-in-place-files).

`--move-delete-dirs` controls deleting the emptied source folders. See [Cleaning up](organize-reference.md#cleaning-up). Do not combine `--move` with `--clean` on a library you organize in steps. See [Clean up the output folder](#clean-up-the-output-folder).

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

Clean never deletes files under INPUT. A run that wrote nothing cleans nothing. See [What clean touches](organize-reference.md#what-clean-touches) for the edge rules, and [Cleaning up](organize-reference.md#cleaning-up) for the flags.

### Write playlists

`--playlists` writes one `.m3u` per multi-disc set, named after the set's base title, so emulators can swap discs. Add `--multi-disc-dirs` to put each set in its own folder.

```sh
# Write playlists, one folder per multi-disc game
rom-converto organize ./library --output-dir ./sorted --playlists --multi-disc-dirs
```

A dry run lists playlists only for disc folders that already exist on disk and never writes them. The rules for rewriting, keeping, and cleaning existing playlists are under [Cleaning up](organize-reference.md#cleaning-up). To write playlists for an existing folder without organizing it, see [`playlist`](library-tools.md#playlist-command).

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

If the output already holds a bundle, new members merge into it. See [Bundle merging](organize-reference.md#bundle-merging) for the rules and the disk space needed.

## Desktop app

Under **Organize**, drop a library folder and pick a required output directory. The app then does four things:

- Detects every file.
- Optionally renames it through the online Playmatch database.
- Files it under `<output>/<console>/` following the layout template.
- Converts it to the best archival format for its console.

The default template is `{console}/{basename}.{ext}`. See [Output tokens](organize-reference.md#output-tokens) for the tokens, and [Targets by console](organize-reference.md#targets-by-console) for the formats. Files already in their target format are copied unchanged, and unrecognized files are skipped.

The toggles map to CLI flags:

- **Rename with DAT (online)** is `--dat`. It hashes every file and queries the Playmatch API, including during a dry run.
- **Move files** is `--move`. See [Move instead of copy](#move-instead-of-copy) for the rules, including what stays and the Overwrite if invalid exception.
- **Bundle 3DS updates and DLC** is `--bundle`. It packs each 3DS base game with its newest update and DLC into one Azahar bundle (`.bcci`, `.bcia`, or `.bcxi`), and merges newer updates or DLC into a matching bundle already in the output. It is off by default. See [3DS bundles](#3ds-bundles).
- **Keep Xbox disc images untrimmed** is `--no-trim`. **Keep old CHD, GCZ, and WIA files as they are** is `--no-migrate`. Both are off by default.
- **Keep 3DS, PS3, and Wii U dumps encrypted** is `--no-decrypt`. It is off by default.
- **Keep files in their current format** is `--no-compress`. It is off by default.

Bundles need decrypted, compressed members. While **Keep 3DS, PS3, and Wii U dumps encrypted** or **Keep files in their current format** is on, **Bundle 3DS updates and DLC** is disabled and the run does not bundle. Otherwise these two toggles behave as in the CLI. See [Skip compression or decryption](#skip-compression-or-decryption) and the [flag notes](organize-reference.md#no-decrypt-and-no-compress-notes).

`.m3u` playlists for multi-disc sets are written on real runs only, never during a dry run.

The remaining options mirror the CLI flags. The page shows the common ones first and groups the rest into collapsible sections under the same headings as the [organize reference](organize-reference.md). A section starts open when any of its options is set.

- **Choosing what gets organized**: excluded input globs, name-regex include and exclude, language and region filters, kinds to drop or keep, and retail-only.
- **One release per game**: keep one release per parent/clone group (needs the DAT match) and the preferences that pick the winner: name regex, verified, good, language, region, revision, retail, and parent. A separate file-name regex breaks ties between inputs for the same game or the same output path. It applies after the already-placed and format preferences, whether or not One game per set is on.
- **Zip, links, and output layout**: letter folders with count, limit, and range grouping, and a folder per multi-disc game (with playlists on, the `.m3u` goes inside the game folder). It also holds:
  - Archive format: zip, 7z, tar, or tar.gz. Rar can be read but not written.
  - TorrentZip or RVZSTD for zip.
  - A zip-exclusion glob.
  - Hardlink, symlink, or reflink instead of copying already-correct files.
- **Headers, trimming, and patching**: header stripping (`nes`, `fds`, `a78`, `lnx`, `smc`/`sfc`), re-padding trimmed GBA/NDS dumps, and CRC32-matched patch application with a patch-only mode.
- **Cleaning up**: delete files in written output folders that the run did not produce, with exclusion globs and a flat backup folder. Empty folders, shown with Move files, controls source-folder deletion after moves.

**Verify after organize**, under Safety, checks archives, copies, and conversions after they are written. A conversion whose format has no output check (3DS, Wii U, Xbox, Xbox 360, and PS3 ISOs that are only decrypted) fails as unverified and keeps its source.

The conversion pages of the same operations have a **Delete originals after success** toggle. It maps to `--delete-source` and follows the same rules (see [Delete sources after conversion](batch-conversion.md#delete-sources-after-conversion)), including the [cleanup of emptied folders](technical.md#empty-folders-and-messages).

- Files queued from a dropped folder treat that folder like `-R` does: emptied folders inside it go, the folder itself stays.
- **Verify after conversion** is `--verify-after`. With both on, a source goes only after its output passed the check.
- A page that offers **Compute output hash** instead has no output check for its format, so the toggle is off while that option is on.
- The Wii U bundle page has the toggle in its Safety card.
- For the rest of the session, a conversion that would overwrite an output whose original a delete run removed fails instead, with or without the toggle.
- Two queued jobs that write the same output at the same time refuse each other instead of the last one winning.
