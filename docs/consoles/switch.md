# Nintendo Switch and Switch 2: NSP, XCI, NSZ, XCZ, NUP and NX

rom-converto compresses Nintendo Switch NSP and XCI files to NSZ and XCZ, merges and splits them, and extracts their RomFS and ExeFS. It decrypts them for [NxEmu](https://www.nxemu.com/) and packs them into the decrypted NUP and NX archives. The `nx` command covers Switch 1 files. The `nx2` command covers Switch 2 RAW dumps and the same NUP and NX archives.

| | |
|---|---|
| Recommended format | NSP or XCI for [Eden](https://eden-emu.dev/). `.nx` or `.nup` for [Lichii](https://github.com/zortos293/Lichii) and [Orchid](https://github.com/MythosOfs/Orchid) (Switch 2: `.nx` or `.nup`). NxEmu loads DNSP or DXCI. See [Recommended formats](../formats.md#recommended-formats). |
| Key files | `prod.keys` for every Switch 1 task that reads an encrypted container. Switch 2 needs none. See [Search order](../keys.md#search-order) and [The --keys flag](../keys.md#the---keys-flag). |
| CLI commands | [`nx`](#nx-command), [`nx2`](#nx2-command) |
| In the app | Switch: Compress, Extract, Verify, Decrypt and Tools. Switch 2: Compress (pack), Extract (unpack) and Verify. See [Desktop app](#desktop-app). |

Tasks for Switch 1:

- [Compress NSP or XCI to NSZ or XCZ](#compress-nsp-or-xci-to-nsz-or-xcz)
- [Decompress NSZ or XCZ to NSP or XCI](#decompress-nsz-or-xcz-to-nsp-or-xci)
- [Verify a Switch container](#verify-a-switch-container)
- [Merge a base game with updates and DLC](#merge-a-base-game-with-updates-and-dlc)
- [Split a merged NSP or XCI](#split-a-merged-nsp-or-xci)
- [Decrypt NSP or XCI to DNSP or DXCI for NxEmu](#decrypt-nsp-or-xci-to-dnsp-or-dxci-for-nxemu)
- [Decrypt a firmware dump for NxEmu](#decrypt-a-firmware-dump-for-nxemu)
- [Extract RomFS and ExeFS](#extract-romfs-and-exefs)
- [Pack Switch 1 files to NUP or NX](#pack-switch-1-files-to-nup-or-nx)
- [Unpack or rebuild a NUP or NX](#unpack-or-rebuild-a-nup-or-nx)
- [Inspect a Switch file](#inspect-a-switch-file)

Tasks for Switch 2:

- [Pack a Switch 2 RAW dump to NUP or NX (Switch 2)](#pack-a-switch-2-raw-dump-to-nup-or-nx-switch-2)
- [Convert between NUP and NX (Switch 2)](#convert-between-nup-and-nx-switch-2)
- [Unpack and verify a Switch 2 archive (Switch 2)](#unpack-and-verify-a-switch-2-archive-switch-2)

## Common tasks

### Compress NSP or XCI to NSZ or XCZ

`nx compress` maps NSP to NSZ and XCI to XCZ. It needs `prod.keys` to process the NCAs. The zstd level defaults to 18. See [NSZ and XCZ](#nsz-and-xcz) for the modes.

```sh
# Compress an NSP to an NSZ
rom-converto nx compress game.nsp --keys prod.keys
# Compress an XCI to an XCZ with block mode and 2 MiB blocks
rom-converto nx compress game.xci --mode block --block-size-exp 21 --keys prod.keys
```

For a whole library, use `-R` and `--output-dir`. See [Batch conversion](../batch-conversion.md).

```sh
# Compress every NSP and XCI under a folder into another folder
rom-converto nx compress -R ./games --output-dir ./compressed --keys prod.keys
```

### Decompress NSZ or XCZ to NSP or XCI

`nx decompress` restores an NSZ to an NSP and an XCZ to an XCI.

```sh
# Restore an NSZ to an NSP
rom-converto nx decompress game.nsz --keys prod.keys
```

### Verify a Switch container

`nx verify` checks that the header and the start of every section of each NCA decrypt and read back. It works on compressed and decrypted containers too. On a `.nup` or `.nx`, it checks every stored file, block and record against its hash.

```sh
# Verify an NSZ
rom-converto nx verify game.nsz --keys prod.keys
# Verify every container under a folder
rom-converto nx verify -R ./games --keys prod.keys
```

With `-R`, `verify` decides per file whether `prod.keys` is needed, from the file inside an archive. A zipped `.nx` or `.nup` verifies without it. A file that needs keys and has none fails on its own, and the run goes on.

### Merge a base game with updates and DLC

`nx merge` combines a base game with its updates and DLC into one NSP or XCI. It takes uncompressed NSP and XCI inputs only, so decompress NSZ and XCZ first. The output is for emulator use, and the command always shows a signature warning. See [Merge and split rules](#merge-and-split-rules) for what the output holds.

```sh
# Merge a base game, an update and DLC into one NSP
rom-converto nx merge base.nsp update.nsp dlc.nsp --keys prod.keys -o merged.nsp
# Merge two XCI files into one XCI
rom-converto nx merge base.xci update.xci --format xci -o merged.xci
# Merge an XCI, an NSP update and NSP DLC into one XCI
rom-converto nx merge base.xci update.nsp dlc.nsp --format xci -o merged.xci
# Merge every file in one game folder
rom-converto nx merge "./games/Super Game"
# Merge each subfolder of a base folder as its own game
rom-converto nx merge -R ./games --format xci --output-dir ./merged --report merge.json
```

Merge takes three kinds of input:

| Input | Result |
|---|---|
| Files | `nx merge <INPUT>...` merges the listed files into one output |
| One game folder | `nx merge <GAME_FOLDER>` treats every NSP/XCI (or archive holding one) anywhere under the folder as an input. A folder with none is an error |
| Base folder with `-R` | `nx merge -R <BASE_DIR>` writes one output per immediate subfolder that holds at least one NSP/XCI (or archive holding one) |

To name the output after the game, pass `--output-template`. `{title}` is the base game's name, `{baseTitleId}` its ID, `{latestVersion}` the newest update, and `{contentCounts}` the merged counts (games, updates, DLC):

```sh
# Name each merged XCI like: Vampire Survivors [010089A0197E4000] [v1900544] (1G+1U+8D).xci
rom-converto nx merge -R ./games --format xci --output-dir ./merged --output-template "{title} [{baseTitleId}] [v{latestVersion}] ({contentCounts}).{ext}"
```

See [Merge and split rules](#merge-and-split-rules) for the token rules.

### Split a merged NSP or XCI

`nx split` writes one NSP per title from an NSP or XCI, or from every one under a directory. It cannot restore versions or files that a merge discarded.

```sh
# Split a merged NSP into one NSP per title
rom-converto nx split merged.nsp --output-dir ./titles
# Split every container under a folder
rom-converto nx split ./merged -R --output-dir ./titles
```

### Decrypt NSP or XCI to DNSP or DXCI for NxEmu

`nx decrypt` converts an encrypted NSP or XCI into the plaintext DNSP or DXCI that NxEmu loads. The output loads only in NxEmu. Other emulators keep using the encrypted NSP or XCI. See [DNSP and DXCI](#dnsp-and-dxci) for the rules.

```sh
# Decrypt an NSP to a DNSP for NxEmu
rom-converto nx decrypt game.nsp --keys prod.keys
```

### Decrypt a firmware dump for NxEmu

`nx decrypt-firmware` converts a system firmware dump (a folder or a `.zip`) into the firmware DNSP that NxEmu installs. The `prod.keys` must come from the same firmware release or a newer one. See [Firmware DNSP](#firmware-dnsp) for the rules.

```sh
# Convert a firmware zip to a firmware DNSP
rom-converto nx decrypt-firmware "Firmware 23.0.1.zip" --keys prod.keys
```

### Extract RomFS and ExeFS

`nx extract` writes the RomFS and ExeFS of base games, updates and DLC from NSP, XCI, NSZ and XCZ inputs. Pass a base game with its updates and DLC in any order. They can be separate files, one merged container, or archives holding them. See [Extract rules](#extract-rules).

```sh
# Extract only the RomFS of a base game with its update and DLC
rom-converto nx extract base.nsp update.nsp dlc.nsp --romfs --output-dir ./out
```

### Pack Switch 1 files to NUP or NX

`nx pack` writes a decrypted `.nup` or `.nx` archive. The input is the files of one game, a folder holding them, or a Switch 1 RAW dump. `--format` is required. See [NUP and NX](#nup-and-nx) for what each archive holds.

```sh
# Pack a base game, an update and DLC into one NX
rom-converto nx pack game.nsp update.nsp dlc.nsp --format nx --keys prod.keys
# Pack a RAW dump folder into a NUP
rom-converto nx pack ./dump --format nup -o game.nup
# Convert a NUP to an NX
rom-converto nx pack game.nup --format nx -o game.nx
```

`pack` takes one of these inputs:

- `.nsp`, `.nsz`, `.xci`, `.xcz`, `.dnsp`, and `.dxci` files of one game (base, updates, DLC).
- One folder holding those files.
- A Switch 1 RAW dump folder.
- One `.nup` or `.nx` to convert to the other format. Packing a `.nup` to `nup`, or a `.nx` to `nx`, is rejected.

Folder rules:

- A game folder is searched through its subfolders (any names, such as `base/`, `updates/`, `dlc/`) for NSP, NSZ, XCI, XCZ, DNSP, and DXCI files. They pack like the files passed one by one.
- A folder with `exefs/` or `romfs/` at its root, or with no container in it, is a RAW dump.
- Containers next to an `exefs/`, `romfs/`, or `program<N>/` tree are refused.
- A RAW package folder (`base/`, `updates/<version>/`, `dlc/<add-on id>/<version>/`) that holds files but none of those trees is refused. A folder with only `control.nacp` and icons is fine.

Keys and platform:

- `pack` needs `prod.keys` only for encrypted containers. DNSP and DXCI files and RAW dumps need none. A missing key file fails only when an encrypted NCA turns up.
- Switch 2 content given to `nx pack` fails before anything is written. The message points to `nx2 pack`.

### Unpack or rebuild a NUP or NX

`nx unpack` writes a `.nup` or `.nx` (either platform) into a RAW dump folder. `nx rebuild` writes the original DNSP and DXCI files back from a `.nx` that was packed from Switch 1 files.

```sh
# Unpack an NX into a RAW dump folder
rom-converto nx unpack game.nx --output-dir ./dump
# Write the original DNSP and DXCI files back from an NX
rom-converto nx rebuild game.nx --output-dir ./out
```

- `unpack` writes the RAW dump layout: `base/`, `updates/<version>/`, and `dlc/<add-on id>/<version>/`. See [RAW dump layout](#raw-dump-layout).
- `-f` replaces an existing output folder, with one exception. It refuses a folder that holds a `.nup`, `.nx`, or archive (zip, 7z, tar, tgz, gz, rar) outside its `exefs/`, `romfs/`, and `program<N>/` trees.
- A configured `[nx].output_dir` is a parent: the dump goes to `<output_dir>/<name>`, so an overwrite never replaces the configured folder.
- `rebuild` turns a `.nx` made from Switch 1 files back into the `<name>.dnsp` and `<name>.dxci` files, byte for byte. An NSZ or XCZ source gives the DNSP or DXCI of the decompressed NSP or XCI.
- `rebuild` refuses a `.nx` that has no rebuild recipe.

### Inspect a Switch file

`nx info` shows container metadata. On a `.nup` or `.nx` it shows the platform (Switch 1 or Switch 2), titles, versions, kinds, and contents. It also reads a firmware folder, `.zip`, or `.dnsp`, and a RAW dump folder. See [`info`](../library-tools.md#info-command).

On a merged NSP or XCI, `info` names each bundled title from the Control NCA its CNMT lists, and `--json` carries that title's NACP fields. DLC has no Control NCA, so it shows only its ID, kind, and version.

On an XCI or XCZ, `info` shows the gamecard header: card size, package ID, flags, and area offsets. With `xci_header_key` in `prod.keys` it also decrypts CardInfo and shows the card firmware version, bus speed, bundled system update, and region compatibility. Without that key it says CardInfo needs it.

```sh
# Show metadata of an NX archive
rom-converto nx info game.nx
```

### Pack a Switch 2 RAW dump to NUP or NX (Switch 2)

`nx2 pack` packs a Switch 2 RAW dump folder into a `.nup` or `.nx`. Switch 2 has no NSP or XCI here. It uses decrypted RAW dumps and the NUP and NX archives. No `prod.keys` is needed. A Switch 2 Edition (two programs) packs to `.nx` only.

```sh
# Pack a Switch 2 RAW dump to NX
rom-converto nx2 pack ./dump --format nx
```

### Convert between NUP and NX (Switch 2)

`nx2 pack` also converts a `.nup` to a `.nx` or back.

```sh
# Convert a Switch 2 NX to a NUP
rom-converto nx2 pack game.nx --format nup -o game.nup
```

### Unpack and verify a Switch 2 archive (Switch 2)

`nx2 unpack` and `nx2 verify` read a `.nup` or `.nx`. See the [`nx2` command](#nx2-command) for what each does.

```sh
# Unpack a Switch 2 NUP into a RAW dump folder
rom-converto nx2 unpack game.nup --output-dir ./dump
# Verify every archive under a folder
rom-converto nx2 verify -R ./archives
```

## Desktop app

### Switch merge and split

Under Tools, **Merge Switch NSP/XCI** has an **Input** choice.

| Input | Use it to |
|---|---|
| Files (default) | Stage files. All of them make one job |
| Game folders | Drop or browse a base folder. Each game subfolder is its own job |

In Files mode, the output defaults to `<first stem> (Merged).nsp` or `.xci`. Set **Output format** to NSP (default) or XCI. The page supports `prod.keys`, output directory and filename, a Template row, conflicts, and a dry run. See [Merge and split rules](#merge-and-split-rules).

The page always shows a signature warning, for both output formats. The merge is for emulator use.

- NSP output keeps the selected NCAs unchanged.
- XCI output is described under [XCI output](#xci-output).

In Game folders mode:

- Each subfolder that holds an NSP/XCI (or an archive holding one) is staged as its own item. It runs as its own queue job with its own result.
- The output is `<folder> (Merged).nsp` or `.xci`, beside the game folders or in the chosen Output directory. The File row does not apply. With a Template, the template names each output instead.
- Choosing Game folders sets On conflict to Skip, so a rerun passes over games already merged.
- Switching modes clears the staged items.
- The page shows the per-game command (`rom-converto nx merge <game folder> ...`). The CLI differs: `nx merge -R <base folder>` runs the whole base folder as one command.

**Split Switch NSP/XCI** takes one container and writes one NSP per title, defaulting to `<stem>_split`. A single-title NSP is skipped. A single-title XCI converts to one NSP. Both pages take plain NSP/XCI files or archives holding one, and need `prod.keys`. Decompress NSZ/XCZ first. Split does not offer Rename because its output is a directory.

### Extract Switch RomFS/ExeFS

Under Extract, **Switch** with the hint `→ RomFS/ExeFS` opens **Extract Switch RomFS/ExeFS**. It writes the RomFS and ExeFS of Switch titles to folders. It takes NSP, XCI, NSZ and XCZ files: base games, updates and DLC in any combination, and merged containers. All staged files extract in one job.

- The RomFS and ExeFS toggles are both on by default. Turn one off to extract only the other. With both off the page shows a notice.
- Output goes to `<output>/<TITLE ID>/romfs` and `<output>/<TITLE ID>/exefs`. The output directory defaults to a folder named after the first input, next to it.
- An update staged with its base writes the patched RomFS and the update ExeFS. DLC has a RomFS only. A lone update has no RomFS, because that needs the base game.
- The page supports `prod.keys`, conflicts (no Rename, since the output is a directory), and a dry run. The page shows the equivalent CLI command.

### Decrypt Switch files for NxEmu

Under Decrypt, **Decrypt for NxEmu** converts an encrypted NSP or XCI into the DNSP or DXCI that NxEmu loads. The page takes `prod.keys` and accepts plain NSP/XCI files or archives holding one. Decompress NSZ/XCZ first. The output is `<name>.dnsp` or `<name>.dxci` and loads only in NxEmu.

Under Decrypt, **Switch firmware** converts a firmware dump into the firmware DNSP that NxEmu installs.

- Pick or drop the dump's folder or its `.zip`. Either one is a single job, never one job per NCA.
- The page takes `prod.keys`, an output directory, and a conflict policy.
- The output is `<name>.dnsp` beside the input, or in the output directory.
- Inspect shows a firmware folder, `.zip`, or `.dnsp` as its version and NCA and title counts.

Under Tools, **Rebuild DNSP / DXCI** writes the original DNSP or DXCI files back from `.nx` files.

- All staged files rebuild in one job, into the input's folder by default.
- On conflict has no Rename, and applies to each rebuilt file.
- An `.nx` without a rebuild recipe is refused.

### Pack and unpack NUP and NX

Under Compress, **Switch** with the hint `→ NUP/NX` opens **Pack to NUP / NX**. It packs the files of one game (base, updates, DLC) into one archive. Stage one of these:

- Several files of one game.
- One RAW dump folder.
- One `.nup` or `.nx` to convert to the other format.

| Option | Use it to |
|---|---|
| Format | Choose NUP (default) or NX |
| Zstd level | Set the level, default 3 |
| prod.keys | Pick the key file (Switch only). Needed only for encrypted containers |
| Directory, File | Set the archive folder and name. Default: `<name>.nup` or `.nx` next to the first input |
| On conflict | Handle an existing output |

**Switch 2** with the hint `→ NUP/NX` opens the same page without keys. It takes one RAW dump folder or one `.nup` or `.nx`. Each page refuses the other platform's content.

Under Extract, **Switch** and **Switch 2** with the hint `NUP/NX →` open **Unpack NUP / NX**. It writes a RAW dump folder and has On conflict (no Rename, since the output is a directory). See [RAW dump layout](#raw-dump-layout) and [NUP and NX limits](#nup-and-nx-limits).

Verify takes `.nup` and `.nx` on **Switch**, and has a **Verify Switch 2 files** entry. Inspect shows the platform, the packages or snapshots, the NACP fields of each package or application, and the icon of a `.nup` or `.nx`. Quick verify routes each file by its platform.

## Format notes

### NSZ and XCZ

`nx compress` writes NSZ from NSP and XCZ from XCI, in one of two modes.

- `--mode solid` stores one zstd frame per NCA (default for NSP).
- `--mode block` stores independent frames (default for XCI). `--block-size-exp` sets the block size as a power of two, from 14 to 32 (default 20, 1 MiB).

`info` shows the mode, block size, stored size, and expanded size of each NCZ, and the compression ratio of the whole container. It reads only the NCZ headers, so no `prod.keys` is needed.

### Merge and split rules

`nx merge` combines uncompressed NSP/XCI containers. `nx split` writes per-title NSPs. Both read their inputs from archives as well.

Merge rules:

- Merge keeps the highest CNMT version for each title and content type, then deduplicates the selected NCAs. It drops unselected files, so splitting is not a lossless reversal.
- A game folder is one merge input. `nx merge -R` merges each subfolder of a base folder as its own game.
- Updates often leave out the delta fragment NCAs their CNMT lists, since those only upgrade an older installed update. Merge skips a missing delta fragment and copies one that is present. Any other NCA the CNMT lists but the input lacks fails the merge.
- The update partition of a cartridge XCI (the firmware update it carries) is left out of the output.
- NSP output includes tickets and certificates and preserves the selected NCA bytes. XCI output includes NCAs only. Other sidecars are dropped.
- Merge targets emulator use and always displays a signature warning. XCI output has newly generated, unsigned gamecard headers.

Split names its output from the input stem, title ID, version, and an update/DLC marker where applicable.

Template rules:

- `nx merge`: the tokens describe the merged result. `{title}` is the base game's name from its control data, and falls back to the folder or first file name. `{baseTitleId}` is the base game ID, `{latestVersion}` the newest update, and `{contentCounts}` the merged counts. Without `--output-template` the name stays `<name> (Merged).<ext>`.
- Dry run and `--on-conflict skip` see the templated name.
- `nx split` and `nx rebuild`: the template names each title's file from that title's metadata: `{titleId}`, `{version}`, `{contentType}`, `{baseTitleId}`, and `{title}` from the base game. `{contentCounts}` and `{latestVersion}` describe that one file, for example `1U`. A `/` makes subfolders. Two titles that resolve to the same name, or a name equal to the input, fail. Without a template both keep their default names.
- With `-R`, use a template with a unique token such as `{titleId}`. See [Batch runs](../cli.md#batch-runs).

#### XCI output

`--format xci` accepts NSP and XCI inputs.

- An NCA that uses title-key crypto (it has a rights ID) is converted to standard crypto. The title key comes from the common ticket inside that NSP and goes into the NCA key area. The rights ID is cleared and the NCA header is re-encrypted. NCA bodies are unchanged.
- Tickets and certificates are not carried into the XCI.
- Already decrypted NCAs are copied as they are.
- An NCA whose ticket is missing or personalized fails the merge with an error naming the rights ID.
- Converted headers no longer match their original signatures or the content hashes in the metadata. Emulators load them, but the output is for emulator use only.

#### Merge with `-R`

- Loose files directly in `BASE_DIR` are ignored (earlier merged outputs land there). So are subfolders with no container, linked subfolders, and the output directory itself.
- A subfolder that cannot be read is reported as skipped.
- `-R` takes exactly one `INPUT`, a directory.
- `--max-depth` needs `-R` and counts from each game folder. 1 reads only the files directly in each game folder. The base folder itself is always scanned one level.
- Keep earlier merged outputs out of a game folder. They are read as another input, so the result stays correct but the merge reads more data.
- A rerun finds an existing output and records it as skipped. Under the default `error` policy the batch keeps going, as in every recursive command. `--on-conflict skip` skips without the warning. `-f` merges again.
- One failing game does not stop the others. The command exits non-zero at the end when any game failed.
- `--dry-run` lists one planned output per game.

#### Default outputs

- Merge: `<first stem> (Merged).nsp` or `.xci`, beside the first input.
- Merge of a game folder: `<folder> (Merged).nsp` or `.xci`, beside the folder.
- Merge with `-R`: `<folder> (Merged).nsp` or `.xci` for each game, in `BASE_DIR` beside the game folders, or in `--output-dir`.
- Split: a `<stem>_split` directory beside the input.
- `--output-template` replaces these names. See the template rules above.
- The configured `[nx].output_dir`, including presets, overrides these directories. An explicit `-o` (merge) or `--output-dir` (merge, split) takes precedence.

#### Split rules

- Split skips an NSP that holds a single title. There is nothing to split, and the skip keeps a rerun of `nx split -R` from splitting its own outputs again. A single-title XCI still converts to one NSP.
- The title count is read before anything is staged or written, so a dry run reports the skip too. Without usable `prod.keys` the dry run plans the container instead.
- This early check covers plain NSP files only. An archive is staged first, and its dry run plans a write.
- With `-R`, split's `--output-dir` is the directory under which each input gets its own `<stem>_split` directory, mirroring the scanned tree.
- Split rejects `rename` when its output directory already holds files. Its overwrite mode reuses the directory. It replaces planned NSP files and leaves unrelated files in place.

#### Options merge and split share

Merge and split both take `-R`, `--max-depth`, and `--report`.

- Neither supports output templates or a positional output. Merge takes `-o` or `--output-dir`, not both, and rejects `-o` with `-R`.
- Configured conflict policies are not used. Set `--on-conflict` or `-f` on the command.
- `overwrite-invalid` acts as `skip` because these commands do not verify existing outputs.
- Merge writes the configured `[nx].report`, like split.

### DNSP and DXCI

`nx decrypt` converts an encrypted NSP/XCI into the plaintext container that NxEmu loads: `<name>.dnsp` from an NSP, `<name>.dxci` from an XCI. The command needs `prod.keys`.

- The container layout is unchanged. Every NCA is rewritten as plaintext with a `DNCA` magic, and the gamecard magic becomes `DXCI`.
- HFS0 hashes are refreshed, and tickets and certificates are copied through.
- Title keys come from the common tickets bundled in the container. Personalized tickets carry no usable key.
- NSZ/XCZ inputs must be decompressed first.
- NCAs are rejected if they have sparse layers, AES-XTS sections, or hash types other than the two NxEmu mounts (hierarchical SHA-256 and integrity).
- An XCI `update` partition NCA that cannot be decrypted is copied through unchanged with a warning, since NxEmu skips update NCAs it cannot open.
- Output signatures are not valid, so it loads only in NxEmu. Other emulators keep using the encrypted NSP/XCI.

Already decrypted NCAs are recognised by their plaintext header. That is either NxEmu's `DNCA` magic or [hactool](https://github.com/SciresM/hactool) `--plaintext` output, which keeps the `NCA3` magic.

- `nx verify` and `nx info` read both as they are. `info` shows the title data of a DNSP or DXCI without `prod.keys`.
- `nx decrypt` turns an NSP of hactool plaintext NCAs into a DNSP by rewriting only the headers.
- Compressing, merging, or splitting a decrypted container keeps its NCAs decrypted. That output is not a DNSP/DXCI, because the names and the gamecard magic stay as they are. Run `nx decrypt` on the encrypted original instead.

### Firmware DNSP

`nx decrypt-firmware` converts a system firmware dump into the firmware package NxEmu installs. `INPUT` is a folder or a `.zip` of the dump's `<id>.nca` and `<id>.cnmt.nca` files, the layout firmware dump tools write.

- Subfolders are read, and OS junk such as `._*` files and `__MACOSX` is skipped.
- The output is one `<name>.dnsp` beside the input. `Firmware 23.0.1.zip` and the folder `Firmware 23.0.1` both give `Firmware 23.0.1.dnsp`. It is a PFS0 that holds every NCA under its original name, rewritten as plaintext with the `DNCA` magic.
- The input must hold the SystemUpdate meta (`0100000000000816`) and the version title (`0100000000000809`), which NxEmu checks before it installs. The command checks for both first, and the run prints the version it wrote.
- Each firmware release encrypts its NCAs with its own master key. `prod.keys` must come from that release or a newer one (firmware 23 needs `master_key_16`).
- NCA names must be 32 hex digits followed by `.nca` or `.cnmt.nca`. A missing key, a duplicate NCA name, or any other name fails the run before anything is written.
- Members of a compressed `.zip` are unpacked to the temp folder first. That needs about the firmware's size in free space, and the output volume is checked again after that. `--skip-space-check` skips both checks. Dumps are usually stored uncompressed and are read in place.
- `info` reads a firmware folder, `.zip`, or `.dnsp` and shows the version, the NCA and title counts, and whether it is decrypted. A folder holds the NCAs at its top level or in a subfolder one level down. When several subfolders hold them, only the first by name is read. A decrypted `.dnsp` needs no keys.

### Extract rules

`nx extract` reads NSP, XCI, NSZ and XCZ files and writes the ExeFS and RomFS as plain files. `--romfs` or `--exefs` picks one part. Neither flag, or both, writes both.

- Each title goes to `<output dir>/<TITLE ID>/exefs` and `<output dir>/<TITLE ID>/romfs`. This is the layout that LayeredFS mod loaders such as [Atmosphere](https://github.com/Atmosphere-NX/Atmosphere) use. `TITLE ID` is 16 uppercase hex digits.
- `--output-dir` defaults to a directory named after the first input, beside it.
- Inputs are grouped by their metadata. The base game, its updates and its DLC can be separate files, one merged container, or archives holding them, in any order.
- An update passed with its base game patches the RomFS and supplies the ExeFS. Its RomFS is applied over the base RomFS, and its ExeFS replaces the base ExeFS. With several updates for one title, the highest version wins.
- DLC has a RomFS only, in a folder named after the DLC title ID. It is skipped with a warning when only `--exefs` is set.
- An update without its base game extracts its ExeFS only, in the base game's folder, and warns that the RomFS needs the base game. Its RomFS only describes changes to the base.
- A title without the requested section is skipped with a warning.
- Sparse and compressed NCA sections are rejected with an error.
- An XCI `update` partition (system firmware) is ignored. `nx merge` also leaves a cartridge XCI's update partition out of its output.
- An NSZ or XCZ that would be read far out of order is refused once the extra decoding passes 16 times its size (at least 4 GiB). An example is a base under an update that reorders it. Each backward read decodes the data again. Decompress it first with `nx decompress`.

Each `romfs` and `exefs` directory is written to a scratch directory first. It is published once every target succeeded, so a failure or Ctrl-C leaves no partial output.

- With the default `error` policy, any existing non-empty target fails the run before anything is written.
- `skip` and `overwrite-invalid` leave that target alone and write the rest. `overwrite` replaces it. `rename` is rejected, as for `split`.
- A target directory that holds one of the inputs is refused.
- The free-space check sizes the sum of all targets.

### NUP and NX

NUP and NX are decrypted, compressed archives of a game's files. They hold no encryption and no signatures, so they are never turned back into NSP or XCI.

| | NUP | NX |
|---|---|---|
| Holds | One exefs and romfs tree per package (base, each update, each DLC). Each file is zstd-compressed on its own | Complete snapshots of each package in deduplicated 64 KiB to 256 KiB blocks, stored RAW or zstd, with CRC-32C and SHA-256 checks |
| Metadata | Title and version per package | A catalog with titles, versions, kinds, and icons |
| Platform | Switch 1 and Switch 2 | Switch 1 and Switch 2 |

`nx pack` and `nx2 pack` write either one. A `.nup` converts to `.nx` and a `.nx` converts to `.nup`. Every stored game file keeps its exact bytes.

**Switch 1 inputs.** See [Pack Switch 1 files to NUP or NX](#pack-switch-1-files-to-nup-or-nx) for the accepted inputs and keys.

- `.nup`: exefs and romfs trees. Each update is stored as the complete patched tree.
- `.nx`: the decrypted NCAs as native snapshots, plus a rebuild recipe for `nx rebuild` (see [Unpack or rebuild a NUP or NX](#unpack-or-rebuild-a-nup-or-nx)). A DXCI `update` partition is kept as a source resource.

**Switch 2 inputs.** `nx2 pack` reads a RAW dump folder, or a `.nup` or `.nx` to convert. A Switch 2 Edition holds two programs. The extra program goes in a `program<N>/` folder.

**Platform check.** `nx pack` refuses Switch 2 content and `nx2 pack` refuses Switch 1 content, before writing anything. The platform comes from `exefs/main.npdm`, or from the command family when there is none. `unpack`, `verify`, and `info` take either platform.

`verify` and `info` accept `.nup` and `.nx`. Corruption in a stored file or block fails `verify` with a nonzero exit code.

`info` shows the NACP fields (languages, age ratings, save sizes and the like) and the title per language of each NUP package and NX application that holds them.

#### RAW dump layout

`unpack` writes the RAW dump layout, and `pack` reads it. Packing a dump and unpacking it again gives byte-identical files.

| Path | Holds |
|---|---|
| `base/exefs/`, `base/romfs/` | The base game trees |
| `base/data/` | Other files the dump had (optional) |
| `base/program<N>/exefs/`, `romfs/` | Extra program N (1 to 15) of a Switch 2 Edition (NX only) |
| `base/control.nacp`, `base/icon_<Language>.dat` | Metadata beside `exefs/` (optional, written when the archive has it) |
| `updates/<version>/` | One complete patched update, same shape as `base/` |
| `dlc/<add-on id>/<version>/romfs/` | One DLC package, add-on id in 16 lowercase hex digits |

A bare folder with `exefs/` or `romfs/` at its root packs as one base. A folder with only `updates/` packs each update on its own.

`info`, `nx info`, and `nx2 info` read a RAW dump folder. They show the platform, then the title, publisher, IDs, version, and NACP fields of each package, and the icon.

#### NUP and NX limits

- A `.nup` cannot hold a Switch 2 Edition (two programs). Pack it to `.nx`.
- A `.nx` with more than one application is refused for `unpack` and for conversion to `.nup`.
- An update read from a `.nup` is an overlay on its base, so the base `data/` folder is not carried into the update snapshots.
- A `.nup` cannot record files an update removes from the base RomFS. Packing such an update to `.nup` warns, and readers see those files from the base.
- A native Switch 1 `.nx` converts to `.nup` or unpacks from its NCAs, with updates applied over the base.
- NUP and NX are never encrypted back to NSP or XCI.
- Switch 2 has no NSP, XCI, NSZ, or XCZ output.
- `organize` and `dat` ignore `.nup` and `.nx`.

## Command reference

### `nx` command

```sh
rom-converto nx <SUBCOMMAND> <INPUT>
```

| Subcommand | Description |
|---|---|
| `compress <INPUT> [-o OUTPUT]` | Compress NSP to NSZ or XCI to XCZ |
| `decompress <INPUT> [-o OUTPUT]` | Restore NSZ/XCZ to NSP/XCI |
| `decrypt <INPUT> [-o OUTPUT]` | Convert an encrypted NSP/XCI to an NxEmu DNSP/DXCI |
| `decrypt-firmware <INPUT> [-o OUTPUT]` | Convert a firmware dump folder or `.zip` to the firmware DNSP NxEmu installs |
| `merge <INPUT>... [-o OUTPUT] [-R] [--output-dir DIR]` | Combine base, update, or DLC containers into one NSP or XCI. A game folder is one game. With `-R`, each subfolder of a base folder is one game |
| `split <INPUT> [--output-dir DIR] [-R]` | Write one NSP per title from an NSP or XCI, or from every one under a directory |
| `extract <INPUT>... [--output-dir DIR] [--romfs] [--exefs]` | Write the RomFS and ExeFS of base games, updates, and DLC from NSP, XCI, NSZ, or XCZ inputs |
| `pack <INPUT>... --format <nup\|nx> [-o OUTPUT]` | Pack Switch 1 files, a folder, or a RAW dump into a `.nup` or `.nx`, or convert a `.nup` to `.nx` or back. See [NUP and NX](#nup-and-nx) |
| `unpack <INPUT> [--output-dir DIR]` | Write a `.nup` or `.nx` (either platform) into a RAW dump folder |
| `rebuild <INPUT>... [--output-dir DIR]` | Write the original DNSP/DXCI files from a `.nx` with native Switch 1 snapshots |
| `verify <INPUT>` | Check that each NCA header and section start decrypt and read back. On a `.nup` or `.nx`, check every stored file, block, and record against its hash |
| `info <INPUT>` | Inspect container metadata, including `.nup` and `.nx`. See [`info`](../library-tools.md#info-command) |

| Flag | Applies to | Description |
|---|---|---|
| `--keys <PRODKEYS>` | all except `unpack` and `rebuild` | Use this `prod.keys` alone. Otherwise see [Search order](../keys.md#search-order). `pack` needs keys only for encrypted containers (NSP, NSZ, XCI, XCZ). DNSP, DXCI, and RAW dump inputs need none |
| `-l, --level <LEVEL>` | `compress` | Zstd level 1..=22. Default 18 |
| `--format <nup\|nx>` | `pack` | Archive to write. Required |
| `-l, --level <LEVEL>` | `pack` | Zstd level 1..=22. Default 3 |
| `-o, --output <FILE>` | `pack` | Output path. Default: `<stem>.<format>` next to the first input, or `<folder name>.<format>` beside a folder input |
| `--mode <MODE>` | `compress` | `solid` (one zstd frame per NCA, default for NSP) or `block` (default for XCI) |
| `--block-size-exp <EXP>` | `compress` | Block size is `1 << exp` bytes. Range 14..=32, default 20 (1 MiB) |
| `--output-dir <DIR>` | `compress`, `decompress`, `decrypt`, `decrypt-firmware`, `merge`, `split`, `extract`, `unpack`, `rebuild` | Choose the output folder. See the `--output-dir` notes below |
| `--output-dir <DIR>` | `pack` | Folder the template result goes in. Requires `--output-template`. Conflicts with an explicit output. Defaults to the current directory. |
| `--output-template <TEMPLATE>` | `compress`, `decompress`, `decrypt`, `decrypt-firmware`, `pack`, `merge`, `extract`, `split`, `unpack`, `rebuild` | See [Output-path templates](../cli.md#output-path-templates) and [Merge and split rules](#merge-and-split-rules). Conflicts with an explicit output. On `extract` and `unpack` it names the folder and `--output-dir` is its parent |
| `--romfs`, `--exefs` | `extract` | Extract only the RomFS or only the ExeFS. With neither flag, or both, extract both |
| `--format <nsp\|xci>` | `merge` | Default NSP. XCI output accepts NSP and XCI inputs. See [Merge and split rules](#merge-and-split-rules) |
| `--on-conflict <POLICY>`, `-f, --force` | `compress`, `decompress`, `decrypt`, `decrypt-firmware`, `merge`, `split`, `extract`, `pack`, `unpack`, `rebuild` | See [Conflict policy](../cli.md#conflict-policy). Default `error`. `compress`, `decompress`, `decrypt`, and `decrypt-firmware` take the config's `on_conflict` first |
| `-R, --recursive` | `compress`, `decompress`, `decrypt`, `verify`, `merge`, `split`, `unpack` | Process every container found in `INPUT` and its subdirectories. On `merge`, each subfolder of `INPUT` is one game |
| `--max-depth <N>` | `compress`, `decompress`, `decrypt`, `verify`, `merge`, `split`, `unpack` | Maximum directory depth under `--recursive`. 1 = top level only. On `merge`, depth counts from each game folder |
| `--report <FILE>` | `compress`, `decompress`, `decrypt`, `merge`, `split`, `unpack` | See [Run reports](../cli.md#run-reports) |
| `--delete-source` | `compress`, `decompress` | See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `decompress` | Needs `--delete-source`. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |

**Notes**

- A valid `prod.keys` is required and is never modified. Merge and split accept only uncompressed NSP/XCI inputs, so decompress NSZ/XCZ first.
- `--output-dir` on `merge` conflicts with `-o`. On `decrypt-firmware` it conflicts with any output path.
- For one `unpack` input, `--output-dir` is the dump folder itself, so `-f` replaces it. The exception is a folder that holds a `.nup`, `.nx`, or archive (zip, 7z, tar, tgz, gz, rar) outside its `exefs/`, `romfs/`, and `program<N>/` trees, which is refused. With `-R`, each input gets `<name>/` under it. With `--output-template`, `--output-dir` is the parent folder instead.
- `unpack` defaults to `<input stem>/` next to the input. `rebuild` defaults to the input's folder.
- `--on-conflict` and `-f` conflict with each other. `-f` means overwrite.

### `nx2` command

```sh
rom-converto nx2 <SUBCOMMAND> <INPUT>
```

`nx2` works on Switch 2 RAW dumps and the `.nup` and `.nx` archives described in [NUP and NX](#nup-and-nx). See [Pack a Switch 2 RAW dump to NUP or NX (Switch 2)](#pack-a-switch-2-raw-dump-to-nup-or-nx-switch-2) for what it does not cover.

| Subcommand | Description |
|---|---|
| `pack <INPUT> --format <nup\|nx> [-o OUTPUT]` | Pack a RAW dump folder into a `.nup` or `.nx`, or convert a `.nup` to `.nx` or back |
| `unpack <INPUT> [--output-dir DIR]` | Write a `.nup` or `.nx` into a RAW dump folder |
| `verify <INPUT>` | Check every stored file, block, and record against its hash |
| `info <INPUT>` | Inspect archive metadata. See [`info`](../library-tools.md#info-command) |

| Flag | Applies to | Description |
|---|---|---|
| `--format <nup\|nx>` | `pack` | Choose the archive to write. Required |
| `-o, --output <FILE>` | `pack` | Set the output path. Default: `<name>.<format>` next to the input |
| `-l, --level <LEVEL>` | `pack` | Set the zstd level 1..=22. Default 3 |
| `--output-dir <DIR>` | `pack` | Folder the template result goes in. Requires `--output-template`. Conflicts with an explicit output. Defaults to the current directory. |
| `--output-dir <DIR>` | `unpack` | Choose the folder to write the dump into. With `-R`, each input gets `<name>/` under it. Default: `<input stem>/` next to the input |
| `--output-template <TEMPLATE>` | `pack`, `unpack` | See [Output-path templates](../cli.md#output-path-templates). Conflicts with an explicit output. On `unpack` it names the folder, and `--output-dir` is its parent. See [Template conflict rules](../cli.md#template-conflict-rules). |
| `--on-conflict <POLICY>`, `-f, --force` | `pack`, `unpack` | See [Conflict policy](../cli.md#conflict-policy). Default `error`. `-f` means overwrite |
| `-R, --recursive` | `unpack`, `verify` | Process every `.nup` and `.nx` under a directory |
| `--max-depth <N>` | `unpack`, `verify` | Limit directory depth under `--recursive` |
| `--report <FILE>` | `unpack` | See [Run reports](../cli.md#run-reports) |

**Notes**

- `rename` is refused for the `unpack` folder. `-f` also refuses a folder that holds a `.nup`, `.nx`, or archive outside its `exefs/`, `romfs/`, and `program<N>/` trees.
- `nx2 pack` and `nx pack` differ only in the platform they accept. `nx2 pack` refuses Switch 1 content and names `nx pack`.
- With no `exefs/main.npdm` to decide, the command family sets the platform.
- A Switch 2 Edition (two programs) packs to `.nx` only, and its extra programs unpack to `program<N>/` folders.
- `unpack`, `verify`, and `info` accept either platform.
