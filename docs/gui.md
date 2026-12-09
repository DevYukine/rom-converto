# Desktop GUI

The desktop app is a Tauri 2 application with a Nuxt 4, Vue, and Pinia
frontend. Styling is scoped component CSS plus design tokens; Tailwind is used
only for its preflight reset. It runs on Windows, macOS, and Linux. Its
operations use the same `rom-converto-lib` functions as the CLI.

## Use

Choose a format page, add files or folders, set its options, then run the queue.
Each page shows the equivalent CLI command with the selected options. The
Inspect page reads supported files through the same path as `rom-converto info`.
Select its title and values with the mouse to copy them.

Every page adds its jobs to one global queue. Open it from the queue bar under
the page, or from the Queue page. It keeps running work in Running, pending work
in Up next, and finished or failed items in Finished this session. Failed items
stay inside Finished this session, with a per-row Retry button and a Retry failed
button to run them all again. You can drag pending work to reorder it, remove
items with the per-row Remove button, cancel one job or all of them, and choose 1
to 8 concurrent jobs (default 2). Each Wii U bundle is one job.

Dropping a folder queues matching input files. Recursive scanning and its maximum
depth use the same library walker as the CLI. Pages with archive support accept
`.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, and `.tgz` archives, and a folder scan
queues an archive only when it holds a matching member, picked with the
extensions the page accepts, which match what the job later extracts with. Wii U
conversion scans both `.wud` and `.wux` whichever direction is set, so an archive
holding only the other kind is queued and then fails with "no matching image".
**PSP / PS2** under Convert takes `.iso` as well as `.cso`, `.zso`, and `.dax`:
a plain `.iso` runs `chd compress`, everything else runs `cso to-chd`, and the CLI
echo and the Dry run command show the first queued file's command. An archive on
that page is decoded as CSO/ZSO/DAX, so one holding only an `.iso` fails with
"no matching image"; queue it on **CD / DVD** under Compress instead.
On pages that write output, an archive whose member also sits unpacked beside it,
in a folder named after the archive, or at the member's own path is left out in
favor of the plain file; verify pages queue both. CLI conversions report an unlistable
archive as a skipped row, while the GUI queues it and the job fails with the reason.

The GUI does not compare the outputs of queued files. With On conflict set to
Overwrite, two files that name the same output (the same game as `.zip` and `.7z`,
a `.cso` and an `.iso` of the same game, or a `.cue` and an archive holding its
`.iso`) replace each other, and so does a
file whose output is another queued input (converting `game.3ds` replaces a queued
`game.cia`). Use Skip, Rename, or Error for such folders. The CLI's `-R` skips duplicates.
Same-extension outputs only replace inputs already read; cross-format outputs that
would replace a walked input are always skipped.

The app extracts the first matching member to a temporary directory and removes it
after the job. CHD verify with **Fix SHA-1** needs a plain `.chd`: an archive job
fails with that message, while the CLI `-R --fix` walks plain files only.
The same [7z decoder limits](cli.md#archive-input) apply to GUI jobs.

The Hash page hashes the file inside an archive that holds a known image, and the
archive's own bytes otherwise, like `rom-converto hash`. With Recursive on, dropping a
folder hashes every file in it.

### GameCube and Wii conversion

Choose **GameCube** or **Wii** under Convert. The **Format** picker offers ISO
(default), GCZ, and RVZ for GameCube, and ISO, WBFS, GCZ, WIA, and RVZ for Wii.
The GameCube page accepts `.iso`, `.gcm`, `.rvz`, and `.gcz`; Wii accepts `.iso`,
`.wbfs`, `.rvz`, `.gcz`, and `.wia`. NKit ISO and GCZ inputs are restored to full
images. A plain input already in the selected format is skipped unless an output
filename or compression settings are given. Both pages also accept supported archives.

| Option | Applies to | Description |
|---|---|---|
| Compression | WIA | Choose None, bzip2, LZMA, or LZMA2 (default LZMA2) |
| Level | RVZ, WIA | Send a value only when typed. Changing the target clears it. RVZ uses the configured Zstandard level or 22; WIA uses 0 through 9 for LZMA/LZMA2 or 1 through 9 for bzip2 (default 6). None ignores level |
| Chunk size | RVZ | Enter a power of two in bytes from 32768 (32 KiB) through 2097152 (2 MiB) (default 131072, 128 KiB) |
| Block size | GCZ | Enter a power of two in bytes from 32768 (32 KiB) through 2097152 (2 MiB) (default 131072, 128 KiB) |
| Skip verify | GCZ, WIA, NKit input | Skip the integrity pass before conversion |

Both pages support output directory and filename, output templates, On conflict,
recursive folder scans, maximum depth, reports, and dry run. A filename extension
that conflicts with the target picker is an error. WIA output is Wii-only and
always uses 2 MiB chunks; NKit output is not supported.

Under Extract, GameCube restores RVZ and GCZ to ISO. Wii also accepts WIA and WBFS
and offers ISO or WBFS output. Both pages offer **Skip verify** for the input
integrity pass. Use Convert for NKit ISO input. Restoring WBFS or NKit GCZ rebuilds
omitted data rather than preserving the original container's bytes.

### Apply patch

Under Tools, **Apply patch** takes one ROM. Drop the ROM and use the Patch file picker
to choose one patch:
`.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, `.vcdiff`, `.xd3`, `.xdelta`, or `.xdelta3`
(VCDIFF). Archives are not accepted; extract the ROM first. xdelta3 patches with LZMA or
DJW secondary compression apply; FGK is not supported. BLAKE3 digests in an xdelta3 patch
are checked as in the CLI: a wrong source or output fails and writes nothing.

The Directory and Template rows choose the output location and name. Template tokens
describe the ROM, not the patch, so pair a template with a different Directory. The default
output is `<patch stem>.<ROM extension>` beside the ROM. Dots in the patch stem stay
unchanged. If that name equals the ROM's file name (ignoring case), it becomes
`<patch stem> (patched).<ROM extension>`. A ROM with no extension uses the bare patch
stem.

The page supports On conflict and Dry run. It never writes over the ROM or the patch.
The CLI equivalent is `rom-converto patch apply`.

### Key files

The app uses the same key search as the CLI. The PS3 key picker accepts `.dkey`, `.key`,
and `.keys` files. Inspect has one key picker: a `prod.keys` or console key file goes in as
`keys`, and any other file, such as a `.dkey` or `wiiu_disc.keys`, as the disc key. A `keys` file that holds no keys for the console is ignored, and the search runs as usual. A job shows a warning about it; Inspect only writes it to the log. Bundles
send the Wii U disc key as `key`. Put key files beside the input or in the config folder. The app's own folder and working directory
are not useful on macOS. See [Key files](keys.md).

On PS3 decrypt, **Skip verification probe** cannot be combined with **Delete originals after success**, or with Recursive and a key file. The job fails with an error.

### PS3 to CHD

Compress to CHD takes a decrypted PS3 `.iso` and writes a DVD-mode CHD. RPCS3 opens it
only in builds with CHD support (RPCS3 PR 19459, not in a release yet). The page refuses an
encrypted PS3 ISO unless **Decrypt PS3** is on. That toggle decrypts while compressing and
needs a disc key from the built-in database, or a `.dkey`, `.key`, or `ps3_disc.keys` in the search folders. It does nothing
for other consoles. With the toggle off, a 3k3y image whose regions are already decrypted is accepted. Its watermark is zeroed only when a key for this disc, or plain data in the regions marked encrypted, shows nothing is still encrypted; otherwise it is kept. A 3k3y image the key shows to be partly decrypted is refused. A 50 GB disc needs about 400 MB of memory for the CHD map while
compressing. Inspect shows the PS3 title, title ID, region, version and icon of a PS3 CHD.

### CHD migration

Choose **CHD (old)** in Convert to migrate a v1 to v4 file to v5. The default output
is `<name>.v5.chd`. Version 5 and parent-dependent inputs are rejected. Hunk size
defaults to the source's; codecs default to its CD or general data layout.

The page supports folders, output templates, reports, and optional full verification
after conversion. It has no in-place mode. Inspect also reads legacy CHDs and shows
their version and stored hashes.

### Switch merge and split

Under Tools, **Merge Switch NSP/XCI** has an **Input** choice.

| Input | Use it to |
|---|---|
| Files (default) | Stage files; all of them make one job |
| Game folders | Drop or browse a base folder; each game subfolder is its own job |

Set **Output format** to NSP (default) or XCI. XCI accepts NSP inputs: title-key NCAs are converted
to standard crypto from the common tickets in the NSPs, and an NCA with a missing or
personalized ticket fails the job. See [Formats](formats.md). The page supports
`prod.keys`, output directory and filename, conflicts, and a dry run. It displays a
persistent signature warning and is intended for emulator use.

The warning appears for both output formats. NSP output keeps the selected NCAs
unchanged; XCI output has unsigned gamecard headers and rewritten NCA headers.

In Game folders mode, each subfolder that holds an NSP/XCI (or an archive holding one) is
staged as its own item and runs as its own queue job with its own result. The output is
`<folder> (Merged).nsp` or `.xci` beside the game folders, or in the chosen Output
directory. The File row does not apply. Choosing Game folders sets On conflict to Skip,
so a rerun passes over games already merged. Switching modes clears the staged items. The
page shows the per-game command (`rom-converto nx merge <game folder> ...`). The CLI
differs: `nx merge -R <base folder>` runs the whole base folder as one command.

**Split Switch NSP/XCI** takes one container and writes one NSP per title, defaulting
to `<stem>_split`. A single-title NSP is skipped; a single-title XCI converts to one
NSP. Both pages take plain NSP/XCI files or archives holding one, and need `prod.keys`;
decompress NSZ/XCZ first.
Files mode defaults to `<first stem> (Merged).nsp` or `.xci`. Split does not offer Rename
because its output is a directory.

### Extract Switch RomFS/ExeFS

Under Tools, **Extract Switch RomFS/ExeFS** writes the RomFS and ExeFS of Switch
titles to folders. It takes NSP, XCI, NSZ and XCZ files: base games, updates and
DLC in any combination, and merged containers. All staged files extract in one job.

The RomFS and ExeFS toggles are both on by default. Turn one off to extract only the
other. With both off the page shows a notice.
Output goes to `<output>/<TITLE ID>/romfs` and `<output>/<TITLE ID>/exefs`. The
output directory defaults to a folder named after the first input, next to it.

An update staged with its base writes the patched RomFS and the update ExeFS. DLC
has a RomFS only. A lone update has no RomFS, because that needs the base game.
The page supports `prod.keys`, conflicts (no Rename, since the output is a
directory), and a dry run. The page shows the equivalent CLI command.

Under Decrypt, **Decrypt for NxEmu** converts an encrypted NSP or XCI into the DNSP or DXCI
that [NxEmu](https://www.nxemu.com/) loads. The page takes `prod.keys` and accepts plain
NSP/XCI files or archives holding one; decompress NSZ/XCZ first. The output is
`<name>.dnsp` or `<name>.dxci` and loads only in NxEmu.

Under Decrypt, **Switch firmware** converts a firmware dump into the firmware DNSP that
NxEmu installs. Pick or drop the dump's folder or its `.zip`; either one is a single job,
never one job per NCA. The page takes `prod.keys`, an output directory, and a conflict
policy. The output is `<name>.dnsp` beside the input, or in the output directory. Inspect
shows a firmware folder, `.zip`, or `.dnsp` as its version and NCA and title counts.

Under Tools, **Rebuild DNSP / DXCI** writes the original DNSP or DXCI files back from
`.nx` files. All staged files rebuild in one job, into the input's folder by default.
On conflict has no Rename, and applies to each rebuilt file. An `.nx` without a rebuild
recipe is refused.

### Pack and unpack NUP and NX

Under Compress, **Switch** with the hint `→ NUP/NX` opens **Pack to NUP / NX**. It packs
the files of one game (base, updates, DLC) into one archive. Stage several files, or one
RAW dump folder, or one `.nup` or `.nx` to convert to the other format.

| Option | Use it to |
|---|---|
| Format | Choose NUP (default) or NX |
| Zstd level | Set the level, default 3 |
| prod.keys | Pick the key file (Switch only). Needed only for encrypted containers |
| Directory, File | Set the archive folder and name. Default: `<name>.nup` or `.nx` next to the first input |
| On conflict | Handle an existing output |

**Switch 2** with the hint `→ NUP/NX` opens the same page without keys. It takes one RAW
dump folder or one `.nup` or `.nx`. Each page refuses the other platform's content.

Under Extract, **Switch** and **Switch 2** with the hint `NUP/NX →` open **Unpack NUP / NX**.
It writes a RAW dump folder and has On conflict (no Rename, since the output is a
directory). See [Formats](formats.md#nup-and-nx) for the layout and limits.

Verify takes `.nup` and `.nx` on **Switch**, and has a **Verify Switch 2 files** entry.
Inspect shows the platform, the packages or snapshots, and the icon of a `.nup` or `.nx`.
Quick verify routes each file by its platform.

### Bundle and unbundle 3DS ROMs

**Bundle 3DS ROM (Azahar)** stages every selected file into one job and packs them
into an Azahar bundle: one CCI/3DS or CXI main (or the Z3DS variants `.zcci`/`.zcxi`)
plus CIA/ZCIA titles such as updates and DLC, 50 members in total (49 CIAs plus a
main, or 50 in a `.bcia`). Members must be decrypted; encrypted members are refused. The bundle is written to the chosen directory, or next
to the main ROM as `<main ROM name>.bcci` (`.bcxi` with a CXI main, `.bcia` with
none) when no directory is set. A filename chosen in the File row must end in the
bundle extension the members produce. Bundles load in Azahar 2127.0 or later, not on a
real 3DS. Bundling Z3DS members gives one compressed file with the game, update, and DLC,
which is the recommended way to keep a 3DS game for emulation.

**Unbundle 3DS ROM** extracts every member of a `.bcia`/`.bcci`/`.bcxi` file into a
directory, defaulting to `<stem>_unbundled` beside the input. It also reads a bundle
inside an archive. Both pages support
output directory, conflicts, and dry run. Unbundle does not offer Rename because
its output is a directory. It refuses a bundle with more than 50 members, and an
existing file at the output path needs Overwrite. Overwrite if invalid acts as Skip.

### Convert CDN to CIA

Under Tools, **Convert CDN to CIA** takes a CDN title folder or an archive (`.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, `.tgz`) that holds one title. Each dropped or browsed archive is one job, and a dropped folder is one job too. With **Recursive** on, that job converts every title folder and title archive directly inside the folder.

### Convert CDN to WUA

Under Tools, **Convert CDN to WUA** takes a Wii U CDN title folder or an archive (`.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, `.tgz`) that holds one title. Each dropped or browsed archive is one job, and a dropped folder is one job too. With **Recursive** on, that job converts every title folder and title archive directly inside the folder.

### Convert CDN to WAD

Under Tools, **Convert CDN to WAD** takes a Wii CDN title folder or an archive (`.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, `.tgz`) that holds one title. Each dropped or browsed archive is one job, and a dropped folder is one job too. With **Recursive** on, that job converts every title folder and title archive directly inside the folder.

### Xbox 360 GoD conversion

**Convert ISO to GoD** takes a disc ISO, plain or inside an archive, and writes
`<stem>_god` by default. You can choose an output directory and title, start a dry
run, or add folders to the queue.

The page has no key, report, output-template, or verification setting. Directory-output
pages (Convert ISO to GoD, Convert PS1 disc to EBOOT.PBP, and the Xbox, Xbox 360, PSP, and PS Vita extract pages) do not
offer Rename because the output is a folder; Overwrite if invalid skips existing output
because GoD has no integrity probe. Folder scanning creates separate queue jobs,
not a recursive `xenon convert` command, so the title applies to every job while the
CLI rejects `--title` with `-R`.

### PS1 EBOOT conversion

**PS1** under Convert takes a `.cue` or a CD-mode `.chd`, plain or inside an archive, or
a plain `.m3u` playlist (one inside an archive is refused), and writes one game folder per
EBOOT into the picked directory, such as `PSP/GAME`, or into `<stem>_psp` beside the input.
Copy those folders into `PSP/GAME`. The page offers the same options as `psx to-pbp`:
compression, title, disc ID, and the boot image, icon, and background, as PNG or JPEG
files up to 8192 pixels on a side. It has no
recursive folder scan, because a folder that holds a playlist and its cue sheets would
build each disc twice; drop the playlist instead.

### Organize a library

Under **Organize**, drop a library folder and pick a required output directory.
Every file is detected, optionally renamed through the online Playmatch
database, filed under `<output>/<console>/` following the layout template
(default `{console}/{basename}.{ext}`, tokens `{console} {title} {titleId}
{region} {serial} {version} {displayVersion} {contentType} {baseTitleId}
{disc} {contentId} {basename} {ext} {language} {type} {dat} {game}
{input_dir}`, plus the frontend tokens `{adam} {batocera} {crossmix} {es}
{funkeyos} {minui} {mister} {miyoocfw} {onion} {pocket} {retrodeck}
{rocknix} {romm} {spruce} {twmenu}`), and converted to the best archival
format for its console: GameCube and Wii compress to RVZ, 3DS to Z3DS (an encrypted 3DS ROM is decrypted first when keys are available, and a 3DS CDN dump folder or archive becomes a decrypted `.zcia`), Switch
to NSZ/XCZ (requires `prod.keys`; `.nup` and `.nx` are not organize targets), Wii U to WUA, PS1, PS2, Saturn, Sega CD,
Dreamcast and LaserDisc to CHD, PSP to CSO, Xbox to XISO, Xbox 360 to ZAR, PS3 to a
decrypted ISO, and cartridge ROMs including DS to ZIP (or 7z, tar, or tar.gz with
Archive format). Files already in their target
format are copied unchanged; unrecognized files are skipped.

**Rename with DAT (online)** hashes every file and queries the Playmatch API, including
during a dry run. `.m3u` playlists for multi-disc sets are written on real
runs only, never during a dry run. Move files deletes each source only after
its organized copy was written successfully.

The **Bundle 3DS updates and DLC** toggle packs each 3DS base game with its newest
update and DLC into one Azahar bundle (`.bcci`, `.bcia`, or `.bcxi`), and merges newer
updates or DLC into a matching bundle already in the output. It is off by default.
See [3DS bundles](cli.md#3ds-bundles).

**Keep Xbox disc images untrimmed** (`--no-trim`) copies Xbox full disc images as
they are instead of trimming them to XISO. **Keep old CHD, GCZ, and WIA files as
they are** (`--no-migrate`) copies CHD v1-4, GameCube GCZ, and Wii GCZ or WIA images
instead of migrating them to CHD v5 or RVZ. Both are off by default.

**Keep 3DS, PS3, and Wii U dumps encrypted** (`--no-decrypt`) never decrypts:
encrypted 3DS ROMs are compressed as they are, 3DS CDN titles become encrypted
`.cia` files, and encrypted PS3 ISOs and Wii U `.wud` or `.wux` images are copied.
Wii U CDN titles and split `.wud` sets are skipped. It is off by default. Bundles
need decrypted members, so while it is on **Bundle 3DS updates and DLC** is
disabled and the run does not bundle.

**Keep files in their current format** (`--no-compress`) copies files as they
are instead of compressing them: NSP stays NSP, cartridge ROMs stay unzipped,
Wii U `.wud` or `.wux` images are copied, and cue or gdi sets are copied with
their tracks renamed to match the sheet. Files inside archives are extracted
and copied uncompressed, so a zipped `.gba` lands as a bare `.gba`. Encrypted
3DS ROMs are only decrypted, and 3DS CDN titles become `.cia` files. Wii U CDN
titles and split `.wud` sets are skipped. It is off by default. Bundles
need compressed members, so while it is on **Bundle 3DS updates and DLC** is
disabled and the run does not bundle.

The remaining options mirror the CLI flags (see [the CLI reference](cli.md#organize)).
The page shows the common ones first and groups the rest into collapsible
sections under the same headings as the CLI reference. A section starts open
when any of its options is set:

- **Choosing what gets organized**: excluded input globs, name-regex include
  and exclude, language and region filters, kinds to drop or keep, and
  retail-only.
- **One release per game**: keep one release per parent/clone group
  (needs the DAT match) and the preferences that pick the winner: name regex,
  verified, good, language, region, revision, retail, and parent. A separate
  file-name regex breaks ties between inputs for the same game or the same
  output path, after the already-placed and format preferences, whether or
  not One game per set is on.
- **Zip, links, and output layout**: letter folders with count, limit, and
  range grouping, folder per multi-disc game (with playlists on, the `.m3u`
  goes inside the game folder), Archive format (zip, 7z, tar, or tar.gz; rar
  can be read but not written), TorrentZip or RVZSTD for zip, a zip-exclusion
  glob, and hardlink, symlink, or reflink instead of copying already-correct
  files.
- **Headers, trimming, and patching**: header stripping (`nes`, `fds`, `a78`,
  `lnx`, `smc`/`sfc`), re-padding trimmed GBA/NDS dumps, and CRC32-matched
  patch application with a patch-only mode.
- **Cleaning up**: delete files in written output folders that the run did not
  produce (clean never deletes files under INPUT), with exclusion globs and a
  flat backup folder. Empty folders, shown with Move files, controls
  source-folder deletion after moves.

Verify after organize, under Safety, checks archives, copies, and conversions after
they are written. A conversion whose format has no output check (3DS, Wii U,
Xbox, Xbox 360, and PS3) fails as unverified and keeps its source.

The conversion pages of the same operations have a **Delete originals after
success** toggle. It maps to `--delete-source` and follows the same rules (see
[Delete sources after conversion](cli.md#delete-sources-after-conversion)),
including the cleanup of emptied folders. Files queued from a dropped folder
treat that folder like `-R` does: emptied folders inside it go, the folder
itself stays. Verify after conversion is `--verify-after`: with both on, a
source goes only after its output passed the check. A page that offers Compute
output hash instead has no output check for its format, so the toggle is off
while that option is on. The Wii U bundle page has the toggle in its Safety
card. For the rest of the session, a conversion that would overwrite an output
whose original a delete run removed fails instead, with or without the toggle.
Two queued jobs that write the same output at the same time also refuse each
other instead of the last one winning.

## Output and safety controls

Switch split and GoD conversion overwrite multiple files directly. Use a separate
output directory if you need to retain the previous output after a failed or cancelled run.

Write pages provide `On conflict`: Overwrite, Skip, Rename, Error, and Overwrite
if invalid. Skip and Error leave an existing target unchanged. The last option
verifies supported outputs before choosing whether to retain or replace them.
Organize always starts at Error, regardless of the default policy setting.
The GUI default is Overwrite, changeable in Settings, while the CLI default is
Error. The command shown on each page carries `--on-conflict`, so it reproduces
the job as configured.

Most write pages provide Dry run. It uses the same planning logic as CLI
`--dry-run`, writes no conversion output, and lists every planned row in a
scrollable modal. An archive dry run may extract a file into a temporary
directory, which is cleaned up afterward. The app also checks available space before a
write, using the input size plus 256 MiB as a conservative floor. The
**Skip free-space check** toggle skips it. Organize's Move files option deletes source files only
after their organized copies were written successfully; skipped or failed files keep
their sources, except with On conflict set to Overwrite if invalid: an existing
archive, copy, or hardlink (never a symlink) that verifies valid, meaning it holds this source's data,
counts as written and its source is deleted. Any item whose planned output path is its own source file
is left untouched as already in place, also through a symlinked folder, a bind mount, or a letter-case
variant of the path. Union filesystems such as mergerfs or Unraid's `/mnt/user` are not detected, so
use the same folder spelling for input and output there.

Cancel stops current work and removes its partial output. Completed files remain
completed. Batch completion can send an OS notification and update the taskbar or
dock where the desktop supports it.

## Settings

The Settings page keeps these in the app, not in `rom-converto.toml`:

| Setting | Use it to |
|---|---|
| Theme | Choose Follow OS, Light, or Dark |
| Interface scale | Choose 90% to 200%. Steps too large for the display are disabled |
| Concurrent jobs | Run 1 to 8 jobs at once (default 2) |
| Start jobs immediately | Start jobs when added (default on). Off, they wait for Start in the queue |
| Taskbar / dock progress | Mirror queue progress on the app icon (default on) |
| Completion sound | Play a sound when the queue finishes (default off) |
| Default on-conflict policy | Set the starting On conflict for new jobs (default Overwrite). Organize always starts at Error |

## Shared configuration

The GUI reads and writes the CLI `rom-converto.toml` preset file. Presets for
GameCube, Wii, Switch, CHD, CSO/ZSO, and the covered Wii U compression options
can be selected and saved from their pages. The Settings page lists, edits, and
deletes presets. A GUI edit rewrites only the edited preset table, so comments within
that table are lost.

## Updates

The desktop build uses Tauri's signed updater. It checks five seconds after
launch and every four hours while automatic checks are enabled. The update toast
offers installation and restart, Later, or Skip this version. Later hides the
notice until the next launch; Skip persists for that release. In Settings,
**Check for updates automatically** turns the checks off, **Check now** requests
one, and **Install update** appears once one is found.

Installing is disabled while conversions are running because installation
relaunches the app. Update download progress and installation errors remain in
the toast. The GUI updater gets signed release metadata from the project's
`latest.json` release asset.

The updater matches how the running copy was set up, so installed and
portable copies each receive their own package:

- Windows installer: downloads the signed setup exe and runs it.
- Windows portable `rom-converto-gui-windows-x64.exe`: downloads the signed
  portable exe, swaps it in place, and restarts, so its folder must be
  writable. The replaced exe is kept next to it with an `.old` suffix until
  the next launch removes it.
- Linux `.deb`: downloads the signed `.deb` and installs it with `dpkg`
  through a `pkexec` (or sudo) prompt.
- Linux AppImage: rewrites the running AppImage in place.
- macOS: replaces the `.app` bundle where it runs, whether it came from the
  `.dmg` or the `.app.zip`.

## CLI-only features

The GUI does not expose shell completions, `self-update`, terminal verbosity
flags, `--config`, `--preset`, `--no-update-check`, or `info --json`. It also
does not provide `dat identify`, `dat fixdat`, `dol migrate`, or `rvl migrate`
as dedicated pages. The GameCube and Wii Convert pages accept supported legacy
inputs and restore them through their normal conversion flow; Organize still
selects RVZ for both consoles. `nx split -R` (recursive split with `--output-dir`)
is also CLI-only: the Split page takes one container.
