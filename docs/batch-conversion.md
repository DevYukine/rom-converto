# Convert whole folders safely

This page shows how to convert many ROMs at once with the CLI or the app. It covers the input, the output folder, previews, existing files, source deletion, and reports. The examples use `chd compress`. The same flags work on most conversion commands. Each command's `--help` shows the exact set it accepts. The full flag reference is in [Common output and batch flags](cli.md#common-output-and-batch-flags).

## Pick the input

Pass a folder and add `-R` to process every supported file under it. `--max-depth <N>` limits how deep the scan goes. `1` scans only the input folder. `--max-depth` needs `-R` unless the command is always recursive. `ps3 compress -R` and `ps5 compress -R` look for game folders instead of files. See [PS3](consoles/playstation.md#pack-a-ps3-game-folder-into-zar) and [PS5](consoles/playstation.md#pack-a-ps5-game-folder-into-zar).

```sh
# Compress every supported file in ./ps1 and its subfolders
rom-converto chd compress -R ./ps1 --output-dir ./chd

# Scan only the top level of ./ps1
rom-converto chd compress -R --max-depth 1 ./ps1 --output-dir ./chd
```

Recursive runs open archives too. See [Archive input](cli.md#archive-input) for the archive types and the commands that read them, and [Recursive runs](technical.md#recursive-runs) for which archives count.

## Choose an output folder

`--output-dir <DIR>` puts every output under `DIR`. Without it, each output goes next to its input.

To sort the results into a tree, add `--output-template`. Tokens such as `{console}` and `{title}` are filled from the metadata rom-converto reads from each file. `{ext}` is the output extension for the operation.

```sh
# Convert a folder and sort the results into one folder per console
rom-converto chd compress -R ./roms --output-dir ./chd --output-template "{console}/{title}.{ext}"
```

`--output-dir` and `--output-template` conflict with an explicit output path. See [Output-path templates](cli.md#output-path-templates) for every token and the sanitizing rules.

A batch cannot predict templated names in advance, so use a template with a unique token such as `{titleId}` or `{basename}`. See [Batch runs](cli.md#batch-runs).

## Preview with a dry run

Add `--dry-run` before you convert. The CLI resolves inputs and output paths, checks conflicts, and prints the final folder layout, what it skips, and what needs attention. It writes no converted ROMs and deletes nothing.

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
- `x1z compress`
- `xbox convert`
- `ps3 decrypt` and `compress`
- `ps5 compress`

Other commands reject the flags.

```sh
# Preview, then convert a PS1 folder and remove the cue/bin sets
rom-converto --dry-run chd compress -R ./ps1 --output-dir ./chd --delete-source
rom-converto chd compress -R ./ps1 --output-dir ./chd --delete-source --verify-after
```

What stays on disk:

- A source stays when:
  - the file failed or was skipped
  - the output already existed and was kept, which includes `--on-conflict skip` and `overwrite-invalid` with a valid output (`overwrite`, `-f`, and `rename` replace or avoid the existing file, so the source goes)
  - a Wii U title folder or a Wii CDN folder holds files the WUA or WAD does not include
  - an Xbox One or Series X|S dump folder or a PS5 game folder changed while it was being packed
  - another sheet still uses its tracks
- `--verify-after` keeps the source of a format that has no output check.
- Each deletion prints `Deleted source: <path>`. A dry run prints `Would delete <path>` for each file and deletes nothing. A kept source prints a warning with the reason.

See [Source deletion](technical.md#source-deletion) for the full rules: what counts as the source, shared tracks, key files, and empty folders.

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
