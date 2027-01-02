# Desktop app

The desktop app runs on Windows, macOS, and Linux. It uses the same `rom-converto-lib` functions as the CLI. See [Install rom-converto](install.md) to get it, and [Development](development.md) for how it is built.

Choose a page, add files or folders, set the options, then run the queue. Each page shows the CLI command that matches the options you picked.

## Queue

Every page adds its jobs to one shared queue. Open it from the queue bar under the page, or from the Queue page.

- **Running** shows work in progress, **Up next** shows pending work, and **Finished this session** shows finished and failed items.
- Failed items stay in Finished this session. Each row has a Retry button, and the Retry failed button runs them all again.
- Drag pending work to reorder it.
- Remove an item with its Remove button.
- Cancel one job or all of them.
- Choose 1 to 8 concurrent jobs (default 2).
- Each Wii U bundle is one job.

Cancel stops current work and removes its partial output. Completed files stay. When a batch finishes, the app can send an OS notification and update the taskbar or dock, where the desktop supports it.

## Dropping folders and archives

Dropping a folder queues the matching files in it. Recursive scanning and its maximum depth use the same library walker as the CLI.

Pages with archive support accept `.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, and `.tgz` archives. The app extracts the first matching member to a temporary folder and removes it after the job. See [In the desktop app](technical.md#in-the-desktop-app) for which archives a folder scan queues and the archive limits.

## Queued files that share an output

The app does not check whether two queued files write the same output. With On conflict set to Overwrite, one replaces the other, so use Skip, Rename, or Error for mixed folders. See [Queued files in the app](technical.md#queued-files-in-the-app) for examples.

## Inspect and Hash

- The Inspect page reads supported files the same way as `rom-converto info`. Select its title and values with the mouse to copy them.
- The Hash page works like `rom-converto hash`. It hashes the file inside an archive that holds a known image, and the archive's own bytes otherwise. With Recursive on, dropping a folder hashes every file in it.

## Pages

The sidebar groups pages by task: Compress, Extract, Verify, Decrypt, Encrypt, Convert, Organize, DAT, and Tools. Inspect, Queue, and Settings are separate pages. Each console page explains its options under "Desktop app".

| Console | App pages | Details |
|---|---|---|
| Nintendo 3DS | Compress, Extract, Verify, Decrypt, Encrypt, Convert (CIA ↔ CCI); Tools: CDN → CIA, Generate ticket, Bundle 3DS ROM (Azahar), Unbundle 3DS ROM | [3DS and DS](consoles/3ds-ds.md#desktop-app) |
| Nintendo DS | Decrypt and Encrypt (Nintendo DS) | [3DS and DS](consoles/3ds-ds.md#desktop-app) |
| Game Boy Advance | Convert (GBA → 3DS CIA) | [3DS and DS](consoles/3ds-ds.md#convert-gba-to-cia) |
| Game Boy Advance, Nintendo DS | Tools: Trim GBA / DS ROM, Untrim GBA / DS ROM | [Library tools](library-tools.md#trim-and-untrim) |
| GameCube, Wii | Compress, Extract, Verify, Convert; Tools: CDN → WAD | [GameCube and Wii](consoles/gamecube-wii.md#desktop-app) |
| Wii U | Compress (Bundle to WUA), Verify, Decrypt, Convert (WUD and WUX); Tools: CDN → WUA | [Wii U](consoles/wii-u.md#desktop-app) |
| Switch | Compress (NSZ/XCZ, NUP/NX), Extract (NSZ/XCZ, RomFS/ExeFS, NUP/NX), Verify, Decrypt, Decrypt (Switch firmware); Tools: Merge Switch NSP/XCI, Split Switch NSP/XCI, Rebuild Switch DNSP/DXCI | [Switch](consoles/switch.md#desktop-app) |
| Switch 2 | Compress, Extract, Verify | [Switch](consoles/switch.md#desktop-app) |
| CD and DVD games | Compress and Extract (CD / DVD), Verify (CD / DVD (CHD)), Convert (CD / DVD, CHD (old), CD (CUE/BIN)); Tools: Merge multi-bin | [CD and DVD games](consoles/cd-dvd.md#desktop-app) |
| PlayStation | Compress, Extract and Verify (PSP / PS2); Convert (PSP / PS2 CSO/ISO → CHD, PSP, PS1, PS4); Extract (PSP, PS4, PS Vita); Verify (PS4); Compress, Extract, Verify and Decrypt (PlayStation 3); Compress, Extract and Verify (PS5) | [PlayStation](consoles/playstation.md#desktop-app) |
| Xbox | Extract and Convert (Xbox ISO → XISO) | [Xbox](consoles/xbox.md#desktop-app) |
| Xbox 360 | Compress, Extract, Verify, Convert (ISO → GoD) | [Xbox](consoles/xbox.md#desktop-app) |
| Xbox One, Series X\|S | Compress, Extract, Verify | [Xbox](consoles/xbox.md#desktop-app) |
| Library | Organize | [Organize](organize.md) |
| DAT, patches, hashes, playlists | DAT (Scan, Verify, Rename); Tools: Hash, Playlist (.m3u), Apply patch | [Library tools](library-tools.md) |

## Key files

The app finds key files the same way as the CLI. See [Key files](keys.md). Put key files beside the input or in the config folder. On macOS, the app's own folder and working directory are not useful places for them.

- The PS3 key picker accepts `.dkey`, `.key`, and `.keys` files.
- Inspect has one key picker. It treats a `prod.keys` or console key file as a key file and any other file (such as a `.dkey` or `wiiu_disc.keys`) as a disc key.
- A `keys` file that holds no keys for the console is ignored, and the search runs as usual. A job shows a warning about it. Inspect only writes it to the log.

## Output and safety controls

> [!WARNING]
> Switch split and GoD conversion overwrite multiple files directly. Use a separate output directory if you need to keep the previous output after a failed or cancelled run.

**On conflict.** Write pages provide `On conflict`: Overwrite, Skip, Rename, Error, and Overwrite if invalid.

- Skip and Error leave an existing target unchanged.
- Overwrite if invalid verifies supported outputs before it keeps or replaces them.
- Organize always starts at Error, regardless of the default policy setting.
- The app default is Overwrite, changeable in Settings. The CLI default is Error.
- The command shown on each page carries `--on-conflict`, so it reproduces the job as configured.

**Template.** Every page that writes output has a Template row in its output section. See [Output-path templates](cli.md#output-path-templates). With a template, the Directory row is the parent folder and the File row is ignored. The app's default conflict policy is Overwrite, which refuses an existing folder that is not empty when a template names a folder. Delete the old folder or pick another template. See [Template conflict rules](cli.md#template-conflict-rules).

**Dry run and free space.**

- Most write pages provide Dry run. It uses the same planning as CLI `--dry-run` and writes no conversion output.
- While it runs, the button shows a spinner with the progress beside it. Cancel stops it.
- The result opens in a window with two views. Each ROM or game folder is one entry.
  - **Games** shows each name, what happens to it, and its name after the run. Entries that need attention come first, and skipped ones are grouped by reason. The buttons at the top filter the list.
  - **Final layout** shows the output folder as a tree, with the source of every result. Files the run does not touch are not listed.
- An archive dry run may extract a file into a temporary folder, which is cleaned up afterward.
- The app checks free space before a write. It needs the input size plus 256 MiB, a conservative floor. The **Skip free-space check** toggle skips the check.

**Organize and Move files.** Move files deletes a source only after its organized copy was written. Skipped or failed files keep their sources. See [Move instead of copy](organize.md#move-instead-of-copy).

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

The app reads and writes the CLI preset file, `rom-converto.toml`. You can pick and save presets from these pages: GameCube, Wii, Switch, CHD, CSO/ZSO, and the covered Wii U compression options. The Settings page lists, edits, and deletes presets. An edit in the app rewrites only the edited preset table, so comments within that table are lost. See [Configuration](configuration.md).

## Updates

The app checks for updates on its own and offers to install them. In Settings, **Check for updates automatically** turns the checks off, **Check now** requests one, and **Install update** appears once one is found. The built-in updater is off in [Flatpak](https://flatpak.org), [Scoop](https://scoop.sh), and other package manager installs it cannot update. The [Homebrew](https://brew.sh) cask keeps it. **Settings > Updates** shows the package manager command to run instead. See [Updates](install.md#updates).

## CLI-only features

The app does not offer these:

- shell completions, `self-update`, terminal verbosity flags, `--config`, `--preset`, `--no-update-check`, or `info --json`
- `dat identify`, `dat fixdat`, `dol migrate`, or `rvl migrate` as dedicated pages. The GameCube and Wii Convert pages accept supported legacy inputs and restore them through their normal conversion flow. Organize still picks RVZ for both consoles.
- `nx split -R` (recursive split with `--output-dir`). The Split page takes one container.
