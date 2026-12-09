# Desktop app

The desktop app runs on Windows, macOS, and Linux. Its operations use the same `rom-converto-lib` functions as the CLI. See [Install rom-converto](install.md) to get it, and [Development](development.md) for how it is built.

Choose a format page, add files or folders, set its options, then run the queue. Each page shows the equivalent CLI command with the selected options.

## Queue

Every page adds its jobs to one global queue. Open it from the queue bar under the page, or from the Queue page.

- Running work is in **Running**, pending work in **Up next**, and finished or failed items in **Finished this session**.
- Failed items stay in Finished this session. Each row has a Retry button, and the Retry failed button runs them all again.
- Drag pending work to reorder it.
- Remove an item with its per-row Remove button.
- Cancel one job or all of them.
- Choose 1 to 8 concurrent jobs (default 2).
- Each Wii U bundle is one job.

Cancel stops current work and removes its partial output. Completed files remain completed. Batch completion can send an OS notification and update the taskbar or dock where the desktop supports it.

## Dropping folders and archives

Dropping a folder queues matching input files. Recursive scanning and its maximum depth use the same library walker as the CLI.

Archives:

- Pages with archive support accept `.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, and `.tgz` archives.
- A folder scan queues an archive only when it holds a matching member. The match uses the extensions the page accepts, which match what the job later extracts with.
- The app extracts the first matching member to a temporary directory and removes it after the job.
- The same [7z decoder limits](cli.md#archive-input) apply to GUI jobs.
- On pages that write output, an archive whose member also sits unpacked beside it is left out in favor of the plain file. This covers a member in a folder named after the archive, or at the member's own path. Verify pages queue both.
- CLI conversions report an unlistable archive as a skipped row. The GUI queues it and the job fails with the reason.

Page-specific cases:

- Wii U conversion scans both `.wud` and `.wux` whichever direction is set. An archive holding only the other kind is queued and then fails with "no matching image".
- **PSP / PS2** under Convert takes `.iso` as well as `.cso`, `.zso`, and `.dax`. A plain `.iso` runs `chd compress`, and everything else runs `cso to-chd`. The CLI echo and the Dry run command show the first queued file's command.
- An archive on the PSP / PS2 page is decoded as CSO/ZSO/DAX, so one holding only an `.iso` fails with "no matching image". Queue it on **CD / DVD** under Compress instead.
- CHD verify with **Fix SHA-1** needs a plain `.chd`. An archive job fails with that message, while the CLI `-R --fix` walks plain files only.

## Queued files that share an output

The app does not compare the outputs of queued files. With On conflict set to Overwrite, these replace each other:

- two files that name the same output, such as the same game as `.zip` and `.7z`, a `.cso` and an `.iso` of the same game, or a `.cue` and an archive holding its `.iso`
- a file whose output is another queued input (converting `game.3ds` replaces a queued `game.cia`)

Use Skip, Rename, or Error for such folders. The CLI's `-R` skips duplicates. Same-extension outputs only replace inputs already read. Cross-format outputs that would replace a walked input are always skipped.

## Inspect and Hash

- The Inspect page reads supported files through the same path as `rom-converto info`. Select its title and values with the mouse to copy them.
- The Hash page hashes the file inside an archive that holds a known image, and the archive's own bytes otherwise, like `rom-converto hash`. With Recursive on, dropping a folder hashes every file in it.

## Pages

The sidebar groups pages by task: Compress, Extract, Verify, Decrypt, Encrypt, Convert, Organize, DAT, and Tools. Inspect, Queue, and Settings are separate pages. Each console page documents its options under "Desktop app".

| Console | App pages | Details |
|---|---|---|
| Nintendo 3DS | Compress, Extract, Verify, Decrypt, Encrypt, Convert (CIA ↔ CCI); Tools: CDN → CIA, Generate ticket, Bundle 3DS ROM (Azahar), Unbundle 3DS ROM | [3DS and DS](consoles/3ds-ds.md#desktop-app) |
| Nintendo DS | Decrypt and Encrypt (Nintendo DS) | [3DS and DS](consoles/3ds-ds.md#desktop-app) |
| GameCube, Wii | Compress, Extract, Verify, Convert; Tools: CDN → WAD | [GameCube and Wii](consoles/gamecube-wii.md#desktop-app) |
| Wii U | Compress (Bundle to WUA), Verify, Decrypt, Convert (WUD and WUX); Tools: CDN → WUA | [Wii U](consoles/wii-u.md#desktop-app) |
| Switch | Compress (NSZ/XCZ, NUP/NX), Extract (NSZ/XCZ, NUP/NX), Verify, Decrypt, Decrypt (Switch firmware); Tools: Merge Switch NSP/XCI, Split Switch NSP/XCI, Extract Switch RomFS/ExeFS, Rebuild Switch DNSP/DXCI | [Switch](consoles/switch.md#desktop-app) |
| Switch 2 | Compress, Extract, Verify | [Switch](consoles/switch.md#desktop-app) |
| CD and DVD games | Compress and Extract (CD / DVD), Verify (CD / DVD (CHD)), Convert (CD / DVD, CHD (old), CD (CUE/BIN)); Tools: Merge multi-bin | [CD and DVD games](consoles/cd-dvd.md#desktop-app) |
| PlayStation | Compress, Extract and Verify (PSP / PS2); Convert (PSP / PS2 CSO/ISO → CHD, PSP, PS1); Extract (PSP, PS Vita); Decrypt (PlayStation 3) | [PlayStation](consoles/playstation.md#desktop-app) |
| Xbox | Extract and Convert (Xbox ISO → XISO) | [Xbox](consoles/xbox.md#desktop-app) |
| Xbox 360 | Compress, Extract, Verify, Convert (ISO → GoD) | [Xbox](consoles/xbox.md#desktop-app) |
| Library | Organize | [Organize](organize.md) |
| DAT, patches, hashes, playlists | DAT (Scan, Verify, Rename); Tools: Hash, Playlist (.m3u), Apply patch | [Library tools](library-tools.md) |

## Key files

The app uses the same key search as the CLI. See [Key files](keys.md). Put key files beside the input or in the config folder. The app's own folder and working directory are not useful on macOS.

- The PS3 key picker accepts `.dkey`, `.key`, and `.keys` files.
- Inspect has one key picker. A `prod.keys` or console key file goes in as `keys`. Any other file, such as a `.dkey` or `wiiu_disc.keys`, goes in as the disc key.
- A `keys` file that holds no keys for the console is ignored, and the search runs as usual. A job shows a warning about it. Inspect only writes it to the log.
- Bundles send the Wii U disc key as `key`.
- On PS3 decrypt, **Skip verification probe** cannot be combined with **Delete originals after success**, or with Recursive and a key file. The job fails with an error.

## Output and safety controls

> [!WARNING]
> Switch split and GoD conversion overwrite multiple files directly. Use a separate output directory if you need to retain the previous output after a failed or cancelled run.

**On conflict.** Write pages provide `On conflict`: Overwrite, Skip, Rename, Error, and Overwrite if invalid.

- Skip and Error leave an existing target unchanged.
- Overwrite if invalid verifies supported outputs before choosing whether to retain or replace them.
- Organize always starts at Error, regardless of the default policy setting.
- The GUI default is Overwrite, changeable in Settings. The CLI default is Error.
- The command shown on each page carries `--on-conflict`, so it reproduces the job as configured.

**Dry run and free space.**

- Most write pages provide Dry run. It uses the same planning logic as CLI `--dry-run`, writes no conversion output, and lists every planned row in a scrollable modal.
- An archive dry run may extract a file into a temporary directory, which is cleaned up afterward.
- The app checks available space before a write, using the input size plus 256 MiB as a conservative floor. The **Skip free-space check** toggle skips it.

**Organize and Move files.** Organize's Move files option deletes source files only after their organized copies were written successfully.

- Skipped or failed files keep their sources.
- The exception is On conflict set to Overwrite if invalid. An existing archive, copy, or hardlink (never a symlink) that verifies valid, meaning it holds this source's data, counts as written and its source is deleted.
- Any item whose planned output path is its own source file is left untouched as already in place. This also holds through a symlinked folder, a bind mount, or a letter-case variant of the path.
- Union filesystems such as mergerfs or Unraid's `/mnt/user` are not detected. Use the same folder spelling for input and output there.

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

The app reads and writes the CLI `rom-converto.toml` preset file. Presets for GameCube, Wii, Switch, CHD, CSO/ZSO, and the covered Wii U compression options can be selected and saved from their pages. The Settings page lists, edits, and deletes presets. A GUI edit rewrites only the edited preset table, so comments within that table are lost. See [Configuration](configuration.md).

## Updates

The app checks for updates on its own and offers to install them. In Settings, **Check for updates automatically** turns the checks off, **Check now** requests one, and **Install update** appears once one is found. See [Updates](install.md#updates).

## CLI-only features

The app does not expose these:

- shell completions, `self-update`, terminal verbosity flags, `--config`, `--preset`, `--no-update-check`, or `info --json`
- `dat identify`, `dat fixdat`, `dol migrate`, or `rvl migrate` as dedicated pages. The GameCube and Wii Convert pages accept supported legacy inputs and restore them through their normal conversion flow. Organize still selects RVZ for both consoles.
- `nx split -R` (recursive split with `--output-dir`). The Split page takes one container.
