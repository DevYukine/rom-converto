# Convert whole folders safely

This page shows how to convert many ROMs at once with the CLI or the app: pick the input, choose an output folder, preview, handle existing files, optionally delete sources, and save a report. The examples use `chd compress`. The same flags work on most conversion commands. Each command's `--help` shows the exact set it accepts. The full flag reference is in [Common output and batch flags](cli.md#common-output-and-batch-flags).

## Pick the input

Pass a folder and add `-R` to process every supported file under it. `--max-depth <N>` limits how deep the scan goes. `1` scans only the input folder. `--max-depth` needs `-R` unless the command is always recursive.

```sh
# Compress every supported file in ./ps1 and its subfolders
rom-converto chd compress -R ./ps1 --output-dir ./chd

# Scan only the top level of ./ps1
rom-converto chd compress -R --max-depth 1 ./ps1 --output-dir ./chd
```

Recursive runs open archives too: a `.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, or `.tgz` counts as an input when its first matching member has a scanned extension. See [Archive input](cli.md#archive-input) for the member rules, limits, and what a recursive run skips.

## Choose an output folder

`--output-dir <DIR>` puts every output under `DIR`. Without it, each output goes next to its input.

To sort the results into a tree, add `--output-template`. Tokens such as `{console}` and `{title}` are filled from the metadata rom-converto reads from each file. `{ext}` is the output extension for the operation.

```sh
# Convert a folder and sort the results into one folder per console
rom-converto chd compress -R ./roms --output-dir ./chd --output-template "{console}/{title}.{ext}"
```

`--output-dir` and `--output-template` conflict with an explicit output path. See [Output-path templates](cli.md#output-path-templates) for every token and the sanitizing rules.

## Preview with a dry run

Add `--dry-run` before you convert. The CLI resolves inputs and output paths, checks conflicts, and prints one plan line per file. It writes no converted ROMs and deletes nothing.

```sh
# Preview a recursive conversion without writing anything
rom-converto --dry-run chd compress -R ./ps1 --output-dir ./chd
```

A dry run can still write a requested `--report`, and it can contact services for metadata or update checks. Add `--no-update-check` for a fully local preview. See [Dry run](cli.md#dry-run) for the details.

## Handle existing files

`--on-conflict <POLICY>` decides what happens when an output already exists. The default `error` refuses and stops. The other policies are `overwrite`, `skip`, `rename`, and `overwrite-invalid`. `-f` means `--on-conflict overwrite`.

```sh
# Re-run a batch and skip files that already converted
rom-converto chd compress -R ./ps1 --output-dir ./chd --on-conflict skip
```

`overwrite-invalid` keeps an existing output that verifies or cannot be verified, and rewrites one that fails its check. Some formats have no output check and fall back to skipping an existing output. See [Conflict policy](cli.md#conflict-policy) for each format.

## Delete sources after conversion

`--delete-source` removes each input once its output is written, so converting a library leaves only the new files. It does not take a value. There is no config or preset key for it: each run asks for it on the command line. `organize` keeps its own `--move` flag.

> [!WARNING]
> Deleted sources are gone. Run the command with `--dry-run` first and add `--verify-after`, so a source goes only after its output passed its check.

| Option | Use it to |
|---|---|
| `--delete-source` | Delete the input after its output was written |
| `--verify-after` | Delete a source only after its output passed its check. Needs `--delete-source` |

These commands accept both flags:

- `chd compress` and `chd migrate` (not with `--in-place`)
- `cso compress` and `decompress`
- `dol` and `rvl` `compress` and `decompress`
- `ctr compress` and `decompress`
- `nx compress` and `decompress`
- `wup compress`, `to-wux`, and `to-wud`
- `xenon compress`
- `xbox convert`
- `ps3 decrypt`

Other commands reject the flags.

```sh
# Preview, then convert a PS1 folder and remove the cue/bin sets
rom-converto --dry-run chd compress -R ./ps1 --output-dir ./chd --delete-source
rom-converto chd compress -R ./ps1 --output-dir ./chd --delete-source --verify-after
```

### When a source is kept

A source stays when:

- the file failed or was skipped;
- the output already existed, also under `--on-conflict skip` or `overwrite-invalid` when it kept a valid output;
- the file is already in the target format;
- the source is outside the input folder;
- the folder is a symlink;
- a Wii U title folder holds something the WUA does not include. For a loadiine title that is anything beside `meta`, `code` and `content`. For a NUS title it is an older `tmd.<N>`, a content file the chosen TMD does not list, or any subfolder. The run reports `kept <dir>: it holds <name>, which the output does not include`, and `--dry-run` reports the same;
- a track is reached through a linked folder, or a folder that could hold another sheet naming it cannot be listed;
- the folder input is the current folder or one of its parents, your home folder or a folder holding it, or a drive root;
- another input in the same run already wrote that output and had its source deleted (the item fails, so `--on-conflict overwrite` never replaces the only copy of a game).

With `--verify-after`, the source goes only after the output passed its check. Formats without an output check (3DS, Wii U, Xbox, Xbox 360, PS3, and decompressed or extracted outputs: `cso`, `dol`/`rvl`, and `nx decompress`) fail as unverified and keep their source. A source that cannot be removed fails its row. The output stays.

### What counts as the source

| Input | Deleted with it |
|---|---|
| Plain file | The file |
| `.cue` or `.gdi` | Every track it lists. See below |
| Split `game_partN.wud` set | All parts, or none |
| `.wbfs` | The `.wbf1` to `.wbf9` parts beside it |
| `ps3 decrypt` `.iso` | The `.iso` and its key file. See below |
| `wup compress` | Every input of the bundle and the key file a disc was read with. See below |
| `wup to-wux`, `wup to-wud` | The image only. Key files stay, because the output is still encrypted |
| Folder (Wii U title folder, extracted Xbox or Xbox 360 tree) | The whole folder, unless the output was written inside it. A Wii U title folder stays when it holds anything the WUA does not include (see [When a source is kept](#when-a-source-is-kept)) |
| Archive | The archive, when the conversion used every entry in it. See below |

Details for the rows above:

- `.cue` or `.gdi`: a track another sheet still uses stays until the last of those sheets is converted. The whole set stays when it lists a file that is not read as whole tracks.
- `ps3 decrypt` `.iso`: the `<name>.dkey` or `<name>.key` beside it goes too, only when the disc's key came from that file and it holds one key. A sibling the probe rejected stays, and so do a list file such as `ps3_disc.keys`, the `--key` file, and an archive member's key when another file in the folder has the member's name. `--dry-run` lists both siblings, because a dry run resolves no key.
- `wup compress`: the key file goes when it holds one key: its `<name>.key`, or `game.key` beside `game.wud` or `game_part1.wud`. A key stays while another `.wud` or `.wux` in that folder, or a disc in an archive there, may still read it (every disc reads its own `<name>.key`, then `game.key`). It also stays when the folder, or an archive in it, cannot be read. With `--key`, every key file stays.
- Archive: a zip with a cue and its bins counts as fully used. OS junk entries do not count. Otherwise the archive stays. A split `name.part1.rar` goes with all its volumes. A set using the old `.rNN` volume names stays.

### Tracks shared by several sheets

A track is kept while any other sheet still names it. rom-converto looks for those sheets in the track's folder and every folder above it, and in a `-R` run also in every sheet the run collected. A sheet elsewhere that reaches the track only through a symbolic link is not seen.

### Empty folders and messages

After the deletion, each folder left empty, or holding only OS junk (`.DS_Store`, `Thumbs.db`, `desktop.ini`, `._` files), is removed with its junk, walking up.

- The folder you passed to `-R`, the folder of an output, and any folder that still holds another file stay, and a warning names that file.
- For a single file run, only the file's own folder can go.
- Your home folder and the folders directly in it (such as Downloads or Desktop) always stay.

Each deletion prints `Deleted source: <path>`. A dry run prints `Would delete <path>` for each file and deletes nothing. A kept source prints a warning with the reason.

## Save a report

`--report <FILE>` writes one row per file with its status, sizes, and any error. `.csv` writes CSV, `.html` or `.htm` writes HTML, and any other extension writes JSON.

```sh
# Convert a folder and save an HTML report
rom-converto chd compress -R ./ps1 --output-dir ./chd --report ./chd/report.html
```

See [Run reports](cli.md#run-reports) for the columns.

## Stop a run

Press Ctrl-C. The file in progress is cancelled and its partial output is removed, the loop stops, and files already converted are kept. The process exits with code 130. See [Cancellation](cli.md#cancellation) for signals and Windows behavior.

## In the app

The app has the same controls on its conversion pages. Use **Directory** for `--output-dir`, **Template** for `--output-template`, **On conflict** for `--on-conflict`, and **Recursive** for `-R`. Dropping a folder queues the matching files. See [Desktop app](gui.md) for the queue, archives, and safety controls.

- The app's **On conflict** default is Overwrite (changeable in Settings). The CLI default is `error`.
- **Delete originals after success** is `--delete-source` and **Verify after conversion** is `--verify-after`. With both on, a source goes only after its output passed the check.
- The PS1 EBOOT page has no recursive folder scan. Drop the playlist instead. See [PlayStation](consoles/playstation.md).
