# Wii U: WUA, WUD, WUX, NUS and loadiine

rom-converto packs Wii U games into the `.wua` archive used by [Cemu](https://cemu.info/). It compresses `.wud` disc images to the lossless WUX container and back, and decrypts NUS content into a loadiine tree. It also converts Wii U CDN title dumps to `.wua` and verifies content hashes. The CLI command is `wup`.

| | |
|---|---|
| Recommended format | WUA, for Cemu. See [Recommended formats](../formats.md#recommended-formats). |
| Key files | None in normal builds. [Keyless builds](../keys.md#builds-without-embedded-keys) need `wiiu.keys` or `common.key`, a [disc key file](../keys.md#wii-u-disc-keys) for `.wud` and `.wux`, and `wiiu_title_key_secret` plus `wiiu_title_key_password` for ticketless titles. |
| CLI commands | [`wup`](#wup-command) |
| In the app | Compress, Verify, Decrypt, Convert > Wii U (Convert is WUD to WUX and back). Tools > Convert CDN to WUA |

## Common tasks

### Pack a game with its update and DLC into WUA

`wup compress` bundles one or more titles into one Cemu `.wua`. Pass the base game, update and DLC as inputs. Each input is a loadiine folder, a NUS folder, or a `.wud`/`.wux` disc image.

```sh
# Pack base, update and DLC folders into one WUA
rom-converto wup compress -o game.wua base/ update/ dlc/

# Use a Zstandard level of 12
rom-converto wup compress -o game.wua base/ update/ dlc/ --level 12
```

### Pack a WUD or WUX disc image into WUA

`wup compress` accepts `.wud` and `.wux` discs. The disc key is optional (see [Wii U disc keys](../keys.md#wii-u-disc-keys)). To pass keys yourself, give `--key` once per disc input, in order.

```sh
# Pack a disc image with an explicit disc key file
rom-converto wup compress -o game.wua game.wux --key game.key
```

### Convert WUD to WUX and back

`wup to-wux` compresses a `.wud` disc image into the lossless WUX container. `wup to-wud` restores a plain `.wud`.

```sh
# Compress a WUD to WUX
rom-converto wup to-wux game.wud

# Restore the plain WUD
rom-converto wup to-wud game.wux
```

### Decrypt NUS content to a loadiine game folder

`wup decrypt` turns a NUS directory into a loadiine `meta/code/content` tree. `-o` names the output directory.

```sh
# Decrypt a NUS title folder into a loadiine tree
rom-converto wup decrypt -o game-loadiine/ title-folder/
```

### Convert Wii U CDN content to WUA

`wup cdn-to-wua` turns a Wii U CDN title folder, or an archive that holds one title, into a `.wua`.

```sh
# Convert one CDN title folder to a .wua beside it
rom-converto wup cdn-to-wua ./title-folder

# Convert every title directly inside a folder into one output directory
rom-converto wup cdn-to-wua ./cdn --recursive --output-dir ./wua
```

Organize-specific CDN behavior is in [Wii U CDN dumps](../organize.md#wii-u-cdn-dumps).

### Verify or inspect a Wii U title

`wup verify` recomputes each content's SHA-1 against the TMD. For `.wua` and loadiine inputs it checks that the files are readable instead. Use [`info`](../library-tools.md#info-command) for title metadata. It also returns the boot screen as the background. See [JSON output](../library-tools.md#json-output).

```sh
# Verify a NUS folder or disc image
rom-converto wup verify game.wux

# Verify every disc under a folder
rom-converto wup verify ./games -R
```

### Convert a whole folder

`wup to-wux` and `wup to-wud` take `-R` and `--output-dir` for batch use. See [Batch conversion](../batch-conversion.md).

```sh
# Compress every WUD under a folder into one output folder
rom-converto wup to-wux ./games -R --output-dir ./wux
```

## Desktop app

### Convert CDN to WUA

Under Tools, **Convert CDN to WUA** takes a Wii U CDN title folder or an archive (`.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, `.tgz`) that holds one title.

- Each dropped or browsed archive is one job. A dropped folder is one job too.
- With **Recursive** on, a folder job converts every title folder and title archive directly inside it.

### Convert WUD and WUX

The Convert page for Wii U switches between **WUD → WUX** and **WUX → WUD**. It scans both `.wud` and `.wux` whichever direction is set. An archive holding only the other kind is queued and then fails with "no matching image".

### Bundle to WUA

On the **Bundle to WUA** page, you can set a disc key file for each `.wud` or `.wux` disc. The app passes it like the CLI `--key` flag. The key is optional (see [Wii U disc keys](../keys.md#wii-u-disc-keys)).

## Format notes

### WUA

WUA is the Wii U archive used by Cemu. One archive can hold the base game, update and DLC. It does not replace a disc image. Give `wup compress` only a loadiine folder, a NUS folder, or a `.wud`/`.wux` disc image.

`info` on a `.wua` shows the base game when the archive holds one, else the first title. It also reads an archive that holds only an update or DLC. Such a title often has no `meta/meta.xml`, so `info` takes its title ID and version from `code/app.xml`, and the TMD fields from `code/title.tmd` when present. A `title.tmd` that cannot be read adds a warning instead of failing the read. Every bundled title is listed with its version. The first 16 also show their name when they have a `meta.xml`.

### WUX

WUX is a lossless container for Wii U disc images. It stores each 32 KiB sector once and points repeated sectors at the first copy. `wup to-wud` restores a plain `.wud`, and WUX to WUD to WUX reproduces the original file.

`info` on a `.wux` adds a Container section. It shows the sector size, the logical size (the `.wud` it restores) and the stored size (the `.wux` file).

A split `.wud` set must be complete. `wup to-wux` reads the `game_part1.wud` part and skips the continuation parts.

### NUS and loadiine

`info` on a NUS or CDN folder reads the TMD, then decrypts `meta/meta.xml` and `code/app.xml` for the names and the OS and SDK versions. If either file cannot be read, `info` still shows the TMD fields and adds a warning that names the file.

`wup info` fails on a folder whose TMD belongs to a Wii or 3DS title, and the error names that console.

A loadiine folder has no TMD, so `info` leaves out the group ID, access rights and content rows for it.

## Command reference

### `wup` command

`wup` handles Wii U titles, discs and CDN content.

```
rom-converto wup <SUBCOMMAND> ...
```

| Subcommand | Description |
|---|---|
| `compress [-o OUTPUT] <INPUTS>...` | Bundle one or more titles into a Cemu `.wua` archive |
| `cdn-to-wua <CDN_DIR> [OUTPUT]` | Convert a Wii U CDN directory or single-title archive to `.wua` |
| `decrypt [-o OUTPUT] <INPUT>` | Decrypt a NUS directory into a loadiine `meta/code/content` tree |
| `to-wux <INPUT> [OUTPUT]` | Convert a `.wud` disc image to the WUX container |
| `to-wud <INPUT> [OUTPUT]` | Decompress a WUX container back to a plain `.wud` |
| `verify <INPUT>` | Verify Wii U content SHA-1 against the TMD |
| `info <PATH>` | Inspect Wii U title metadata. See [`info`](../library-tools.md#info-command) |

| Flag | Applies to | Description |
|---|---|---|
| `-o, --output <FILE>` | `compress` | Output `.wua` file path. Not needed with `--output-template` |
| `-o, --output <DIR>` | `decrypt` | Output directory. Not needed with `--output-template` |
| `-o, --output <FILE>` | `to-wux`, `to-wud` | Output path, defaults to the input name with the extension replaced |
| `-l, --level <LEVEL>` | `compress` | Zstd compression level 0..=22 (0 = Cemu default of 6) |
| `--key <KEYFILE>` | `compress`, `verify` | Disc key file or disc key list for `.wud`/`.wux` inputs (optional). Pass once per disc input in positional order on `compress`. See the disc key note below |
| `--keys <FILE>` | `compress`, `cdn-to-wua`, `decrypt`, `verify`, `info` | `wiiu.keys`, `common.key`, or another console key file for the Wii U common key. See [Key files](../keys.md) |
| `-R, --recursive` | `verify` | Verify every `.wud`/`.wux` disc under `INPUT`. NUS title directories are found only among its immediate children. See [Batch conversion](../batch-conversion.md) |
| `--max-depth <N>` | `verify` | Limit directory depth under `--recursive`. `1` = top level only. See [Common output and batch flags](../cli.md#common-output-and-batch-flags) |
| `--delete-source` | `compress`, `to-wux`, `to-wud` | Delete the input after its output was written. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `to-wux`, `to-wud` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `-o, --output <FILE>` | `cdn-to-wua` | Output `.wua` path. Defaults to the folder or archive name with `.wua` |
| `--output-dir <DIR>` | `cdn-to-wua` | Write the `.wua` into this directory under its derived name. Created if missing. Conflicts with an explicit output |
| `--output-dir <DIR>` | `compress`, `decrypt` | Folder the template result goes in. Requires `--output-template`. Conflicts with an explicit output. Defaults to the current directory. |
| `--output-template <TEMPLATE>` | `compress`, `cdn-to-wua`, `decrypt` | Name the output from metadata. See [Output-path templates](../cli.md#output-path-templates). Conflicts with an explicit output. On `decrypt` it names the folder. The result goes under `--output-dir`, else the current directory |
| `-R, --recursive` | `cdn-to-wua` | Convert each title folder and each title archive directly inside `CDN_DIR` to its own `.wua` |
| `-C, --cleanup` | `cdn-to-wua` | Remove the original CDN files after the `.wua` is written. See the cleanup note below |
| `--on-conflict <POLICY>`, `-f, --force` | `cdn-to-wua` | The [conflict policies](../cli.md#conflict-policy). Without `--on-conflict`, `[wup] on_conflict` applies, else `error` |

**Notes**

- `-C, --cleanup` removes a folder or archive only when it holds nothing but the title. A multi-volume rar set is always kept.
- `to-wux` and `to-wud` also take the common output and batch flags (`--output-dir`, `--output-template`, `-R`, `--max-depth`, `--on-conflict`/`-f`, `--report`). See [Common output and batch flags](../cli.md#common-output-and-batch-flags). They read `[wup] on_conflict` as the fallback conflict policy.
- `compress` and `decrypt` take `--on-conflict`/`-f` and `--output-template`. With a template, `-o` is not needed on `compress` or `decrypt`. On `decrypt` the template names the output folder. See [Template conflict rules](../cli.md#template-conflict-rules).
- `compress` and `verify` auto-detect each input as a loadiine directory, a NUS directory, or a disc image.
- `verify` reads `.wua` and loadiine inputs with a structural readability check instead of a hash check.

**Disc keys**

For disc images (`.wud`/`.wux`), the disc key is optional. It is resolved in this order:

1. Explicit `--key` (used alone).
2. A sibling `<disc>.key` or `game.key`.
3. `wiiu_disc.keys` or Cemu's `keys.txt` in the search folders.
4. The built-in disc key database, matched by the input filename.
5. Automatic probe of the built-in database against the disc.
6. An error, if none match.

See [Wii U disc keys](../keys.md#wii-u-disc-keys). On `compress`, pass `--key` once per disc input, in order.

**NUS and loadiine inputs**

`compress`, `decrypt`, `verify`, and `cdn-to-wua` all read folders this way.

- `decrypt` handles the canonical Nintendo layout and the community layout.
- Canonical names are `title.tmd`, `title.tik`, and `{id}.app`.
- Community names are `tmd`, `cetk`, and `{id}`. Numbered `tmd.<N>` and `cetk.<N>` files work too, with extensionless content files.
- With several numbered TMDs, the highest one is used, and its matching `cetk.<N>` is the ticket.
- An `{id}` is the content ID in eight lowercase hex digits. The `{id}.h3` hash files and `title.cert` belong to the title.
- With no ticket, the title key is derived from the title ID (see below).

**`cdn-to-wua` input and checks**

- The input is a Wii U CDN title folder (its TMD, an optional ticket, and the encrypted contents) or a zip, 7z, tar, or rar archive holding one title.
- The `.wua` is named after the folder or archive, without its extension.
- A folder or archive with no Wii U title, such as a 3DS title, fails with an error that names it.
- With `-R`, every title folder and title archive directly inside `CDN_DIR` is converted. Deeper folders are not scanned.
- If a title folder and an archive would write the same output, the second one is skipped.
- An archive that is not a single title fails on its own. The rest of the batch still converts.
- Before converting, `cdn-to-wua` checks every content the TMD lists against its size and hash, so a title reads twice. A missing, short, or corrupt content fails the title with an error naming the content. Nothing is written or deleted.
- `compress` checks the sizes of a NUS folder's contents the same way. With `--delete-source` it also checks their hashes, so a damaged dump is never deleted.

**Titles without a ticket**

- The title key is derived from the title ID with the built-in keys, then checked against the title's first content.
- A build without embedded keys needs `wiiu_title_key_secret` and `wiiu_title_key_password` from a key file (see [Key files](../keys.md)). Without them the command fails. The error says the title has no ticket and no embedded keys to derive its key.
- If the derived key does not decrypt the content, the error says the title has no ticket and the key derived from the title ID does not decrypt it. Supply the ticket (`title.tik` or `cetk`) for such a title.
