# Key files

Some consoles encrypt their games. To convert, decrypt or inspect those games, rom-converto needs keys. This covers Switch, 3DS, DS, Wii, Wii U, PSP, PS1-on-PSP, Vita, PS3, PS4 and Xbox 360. 3DS decryption also needs seeds.

In general, rom-converto embeds only the keys of end-of-life (EOL) consoles. You provide the keys of consoles that are still supported, such as Switch and PS4, yourself.

Normal builds also embed the disc key databases, so most operations work without any file. Four things to know:

- Switch `prod.keys` always comes from a file.
- The PS4 key `ps4_pkg_entry_key_3` always comes from a file, usually `ps4.keys`. See [PS4 ps4.keys](#ps4-ps4keys).
- 3DS seeds come from `seeddb.bin` files first, then the CDN when decrypting (never with `--seeddb`).
- Keyless builds embed nothing. They read every key from files, and disc keys from files only.

Every operation that uses a key or seed takes a flag that names the file: `--keys` for console key files, `--key` for a disc key or disc key list, and `--seeddb` for 3DS seeds.

## What you need

Only `prod.keys` (Switch) and `ps4.keys` (PS4) must always come from a file. The other console keys are embedded in normal builds. Disc keys and 3DS seeds have fallbacks. A [keyless build](#builds-without-embedded-keys) needs every console key file and the disc key files.

To supply a file, put it next to the ROM, in the folder of the program, or in the config folder (see [Search order](#search-order)). You can also pass it with its flag. See [Files by console](#files-by-console) for names, formats and flags.

| File | Normal build | Keyless build |
|---|---|---|
| `prod.keys` (Switch) | Required | Required |
| `ps4.keys` (PS4) | Required for an encrypted package | Required for an encrypted package |
| Console key files: `aes_keys.txt` (3DS), `bios7.bin`, `biosnds7.rom` or `nds_blowfish.bin` (DS), `wii.keys` or `common-key.bin` (Wii), `wiiu.keys` or `common.key` (Wii U), `psp.keys`, `vita.keys`, `ps3.keys`, `xbox360.keys` | Not needed | Required |
| Disc keys: `<disc>.key`, `game.key`, `wiiu_disc.keys` or `keys.txt` (Wii U), `<disc>.dkey`, `<disc>.key` or `ps3_disc.keys` (PS3) | Optional, the embedded database is the fallback | Required |
| `seeddb.bin` (3DS seeds) | Optional, the CDN is the fallback | Optional, the CDN is the fallback |

## Search order

A flag replaces the search. Only the named file is used, and a missing file is an error.

Without a flag, rom-converto looks for each file by its standard name in these folders, in order:

1. The input's folder. For an archive input this is the archive's folder. For a folder input it is the folder itself.
2. The folder of the rom-converto executable.
3. The current directory.
4. The config folder, which also holds `config.toml`.
5. The legacy Switch spot `~/.switch/prod.keys` (`%USERPROFILE%\.switch\prod.keys` on Windows). Only `prod.keys` looks here.

| Platform | Config folder |
|---|---|
| Linux | `~/.config/rom-converto` |
| macOS | `~/Library/Application Support/rom-converto` |
| Windows | `%APPDATA%\rom-converto` |

A repeated folder is searched once. A file over 16 MiB is skipped with a warning. When a command loads `prod.keys`, it logs `using keys from <path>`, once per file while the program runs.

What the search finds depends on the kind of key:

- **`prod.keys`:** `nx` and `nx2` commands use only `prod.keys`, never the console key files.
- **`ps4.keys`:** a `ps4` command without `--keys` searches the folders above in every build. With `-R`, it searches the scanned folder too. A `--keys` file that holds no PS4 key does not stop the search.
- **Other console key files:** a normal build without `--keys` uses its embedded keys and does not search, since a key file must hold the same values anyway. A keyless build searches the folders above.
- **Problems in a console key file:** the search skips, with a warning, a file it cannot read and any single key whose value is wrong. The file's other keys still load. An operation fails when no file holds a key it needs.
- **Disc keys and seeds:** found files come first. The embedded database is the fallback (the CDN for seeds).

In the desktop app, put key files beside the input or in the config folder. The app's own folder and its working directory are not useful on macOS.

## Files by console

Community formats are read as other tools write them. rom-converto formats are described below.

| Console | File names | Format | Flag |
|---|---|---|---|
| Switch | `prod.keys` | Community (Switch `prod.keys`) | `--keys` |
| 3DS | `aes_keys.txt` | Community (Citra, [GodMode9](https://github.com/d0k3/GodMode9), [Azahar](https://azahar-emu.org/)) | `--keys` |
| 3DS seeds | `seeddb.bin` | Community (GodMode9 layout) | `--seeddb` |
| DS | `bios7.bin`, `biosnds7.rom`, `nds_blowfish.bin` | Community (raw ARM7 BIOS dump), raw Blowfish table | `--keys` |
| Wii | `wii.keys`, `common-key.bin` | rom-converto key file, raw 16 bytes | `--keys` |
| Wii U | `wiiu.keys`, `common.key` | rom-converto key file, raw 16 bytes | `--keys` |
| Wii U disc keys | `<disc>.key`, `game.key`, `wiiu_disc.keys`, `keys.txt` | Raw 16 bytes (wudump), disc key list ([Cemu](https://cemu.info/) `keys.txt`) | `--key` |
| PSP and PS1 on PSP | `psp.keys` | rom-converto key file | `--keys` |
| PS Vita | `vita.keys` | rom-converto key file | `--keys` |
| PS3 PKG | `ps3.keys` | rom-converto key file | `--keys` |
| PS4 PKG | `ps4.keys` | rom-converto key file | `--keys` |
| PS3 disc keys | `<disc>.dkey`, `<disc>.key`, `ps3_disc.keys` | [Redump](http://redump.org/) `.dkey` and `.key`, disc key list | `--key` |
| Xbox 360 | `xbox360.keys` | rom-converto key file | `--keys` |

`--key` takes one file per run on every command except `wup compress`, which takes one per disc input. On `organize`, the one `--key` file serves every PS3 and Wii U disc in the run. Each disc takes the key from it that decrypts it, so one list can hold keys for both.

`--keys` on `info`, `organize` and `dat` can be `prod.keys` or any other key file.

## Key file format

`prod.keys`, `aes_keys.txt` and the `<console>.keys` files share one text format. Each line is `name = hex`.

- UTF-8, LF or CRLF. A leading BOM is ignored.
- Empty lines are skipped, and so are lines that start with `#`, `;`, `[` or `:`. That covers section headers such as Azahar's `:AES`.
- A `#` anywhere starts a comment.
- Every other line splits at the first `=`. Both sides are trimmed. A line with no `=` or an empty name is an error.
- Names ignore case. A later duplicate wins.
- Names are unique across consoles, so one file can hold keys for several consoles. The file name only matters for the search.
- Names rom-converto does not know are ignored, so a full `prod.keys` passes through.

```
# wii.keys
wii_common_key = 00112233445566778899aabbccddeeff
```

(The value above is a placeholder. Use your own key.)

Every key is checked against the retail value, and a key with another value is rejected. Dev-unit keys are not supported. The names rom-converto reads are listed under [Key names](#key-names).

### 3DS aes_keys.txt

`common0` to `common5` are KeyY values for slot 0x3D, as GodMode9 and Azahar write them. rom-converto derives each normal common key from three values: `slot0x3DKeyX`, the `commonN` value and the scrambler constant `generator`. It then checks the result.

- `slot0x3DKeyX` is only used for this derivation.
- If `generator` is missing from the file, the stored or embedded one is used.
- A `commonN` line without `slot0x3DKeyX` is an error.

### PS4 ps4.keys

An encrypted PS4 package opens with two RSA keys:

| Name | What it opens | Normal build |
|---|---|---|
| `ps4_pkg_entry_key_3` | The entry table of the package, which holds the locked file system key. This is the console's own key | You supply it |
| `ps4_pkg_image_key` | The file system key of a fake-signed package. Homebrew tools made this key, not Sony | Embedded |

A package from the PlayStation Store does not convert, even with both keys. Its file system key is locked to a PlayStation account.

Write the key on one line as 512 hex digits: the prime `p` (128 bytes), then the prime `q` (128 bytes), both big-endian.

```
# ps4.keys
ps4_pkg_entry_key_3 = <512 hex digits>
```

Without the key, `ps4 to-zar` fails on an encrypted package and names the missing key. A plaintext package or a game folder needs no key.

### Binary dumps

| File | Content |
|---|---|
| `bios7.bin`, `biosnds7.rom` | The 16 KiB (16384 bytes) DS ARM7 BIOS. rom-converto reads the Blowfish table at 0x30 to 0x1078 and checks it |
| `nds_blowfish.bin` | The DS Blowfish table alone: the 4168 bytes at 0x30 to 0x1078 of the ARM7 BIOS. It is checked the same way |
| `common-key.bin`, `common.key` | The Wii or Wii U common key as 16 raw bytes |

A 16-byte file is matched against every known 16-byte key, so a renamed file still works. A file that matches none is an error.

### Which commands take a key flag

| Flag | Takes |
|---|---|
| `--keys <FILE>` | `prod.keys` for `nx` and Switch inputs, a console key file for the rest |
| `--key <FILE>` | A disc key or a disc key list |
| `--seeddb <FILE>` | A 3DS `seeddb.bin` |

- `--keys`: all `nx` commands except `unpack` and `rebuild`; `ctr` `cdn-to-cia`, `generate-cdn-ticket`, `compress`, `decrypt`, `encrypt`, `verify`, `convert`; `ntr encrypt`, `ntr decrypt`; `dol` and `rvl` `compress`, `convert`, `migrate`, `decompress`, `verify`; `rvl cdn-to-wad`; `wup compress`, `cdn-to-wua`, `decrypt`, `verify`; `ps4 to-zar`; `psp to-iso`; `psx to-pbp`; `vita extract`; `xenon convert`; every `dat` command; `hash`; `organize`; every `info`.
- `--key`: `ps3 decrypt`, `chd compress` (PS3 `--decrypt`), `wup compress`, `wup verify`,
  `organize`, every `info`.
- `--seeddb`: `ctr cdn-to-cia`, `ctr compress` (with `--decrypt`), `ctr decrypt`,
  `ctr encrypt`, `organize`, every `info`.
- Other commands take none, for example `ctr bundle`, `wup to-wux`, `chd extract`, `xbox extract`, `xenon extract`, `x1z compress`, `x1z extract`, and `x1z verify`. `--help` on a command shows which of the three it accepts.
- `organize` passes `--key` and `--seeddb` to every conversion it runs.
- Commands that load `prod.keys` log which file they use.

### The `--keys` flag

- A missing file is an error. So is an unreadable, too large or malformed file.
- A wrong value is an error that names the file and the key.
- A key the file does not hold comes from the embedded keys in a normal build, except `ps4_pkg_entry_key_3`. A keyless build fails and says no key file supplied it.
- A file counts as a Switch key file when it holds a Switch key name (`header_key`, `master_key_*`, `titlekek_*`, `key_area_key_*`).
- Outside `nx` and `nx2`, a readable file that holds no keys for the command's console is ignored with a warning. The search goes on as if no file was given. A run shows each warning once, however many files it reads.
- On `info`, `ps3 info`, and `wup info`, a disc key given with `--keys` still works but is deprecated. It prints `--keys with a disc key is deprecated; use --key`. Use `--key`.

On `info`, `organize` and `dat`, `--keys` can be `prod.keys` or any key file:

- It counts as `prod.keys` only when it holds a Switch key name. Otherwise it supplies console keys, and `prod.keys` is searched as usual.
- A file that holds only Switch keys supplies no console keys, so console key files are still searched as usual.
- `organize` passes the file to a conversion only when it holds keys for that console, or a Switch key for a Switch conversion. Every other conversion searches for its keys.

### Key names

| Name | Bytes | Console |
|---|---|---|
| `common0` to `common5` | 16 | 3DS (KeyY, see [3DS aes_keys.txt](#3ds-aes_keystxt)) |
| `slot0x2CKeyX` | 16 | 3DS |
| `slot0x25KeyX` | 16 | 3DS |
| `slot0x18KeyX` | 16 | 3DS |
| `slot0x1BKeyX` | 16 | 3DS |
| `generator` | 16 | 3DS |
| `3ds_fixed_system_key` | 16 | 3DS |
| `3ds_title_key_secret` | 10 | 3DS |
| `3ds_title_key_password` | 6 | 3DS |
| `nds_blowfish_table` | 4168 (0x1048) | DS |
| `wii_common_key` | 16 | Wii |
| `wii_korean_common_key` | 16 | Wii |
| `vwii_common_key` | 16 | Wii |
| `wiiu_common_key` | 16 | Wii U |
| `wiiu_title_key_secret` | 10 | Wii U |
| `wiiu_title_key_password` | 6 | Wii U |
| `psp_kirk7_key_38` | 16 | PSP |
| `psp_kirk7_key_39` | 16 | PSP |
| `psp_kirk7_key_63` | 16 | PSP |
| `psp_amctrl_hash_key_3` | 16 | PSP |
| `psp_amctrl_hash_key_4` | 16 | PSP |
| `psp_amctrl_hash_key_5` | 16 | PSP |
| `psp_pops_multidisc_table` | 64 | PS1 on PSP |
| `psp_pkg_key` | 16 | PSP |
| `ps3_pkg_key` | 16 | PS3 |
| `vita_pkg_key_2` | 16 | Vita |
| `vita_pkg_key_3` | 16 | Vita |
| `vita_pkg_key_4` | 16 | Vita |
| `vita_pfs_hmac_key` | 20 | Vita |
| `vita_pfs_contract_key` | 16 | Vita |
| `ps4_pkg_entry_key_3` | 256 | PS4 (RSA primes `p` then `q`, never embedded) |
| `ps4_pkg_image_key` | 256 | PS4 (RSA primes `p` then `q`) |
| `xbox360_xex_retail_key` | 16 | Xbox 360 |

## Disc key lists

`ps3_disc.keys`, `wiiu_disc.keys` and Cemu's `keys.txt` hold many disc keys in one file. A `--key` file can be a list too. A list has one of two shapes:

- Exactly 16 bytes: one raw key. This is a Redump `.key` or a wudump `game.key`. It has no label.
- Anything else is text, UTF-8, LF or CRLF, with a BOM ignored. Each trimmed line is one of:
  - empty, or starting with `#` or `;`: a comment.
  - `label = KEY # comment`, or a bare `KEY # comment`.

`KEY` is exactly 32 hex digits, any case, with an optional `0x` prefix. After `KEY` only whitespace or a comment starting with `#` or `;` is allowed. The label is the text before the first `=`. It can hold spaces, parentheses and commas.

A line that fits neither shape is skipped. One warning per file names the file, the count and the first five line numbers. Only the first 65,536 keys of a file are tried, and a warning says when keys are cut. For PS3, the searched files of one disc share the same cap.

The label is a TITLE_ID or the game name. It is only a hint. rom-converto matches it to these names:

- The disc's TITLE_ID (PS3).
- The input's file name without its extension.
- The archive's name without its extension, when that differs.

Matching ignores case and `-`, so `BLUS-30001` matches `blus30001`.

Candidates are ordered with the labeled matches first, in file order, then every other key in the list. Each key is tried once. The disc decides: a key is accepted only if it passes the check for that disc.

```
# ps3_disc.keys
BLUS-30001 = 00112233445566778899AABBCCDDEEFF # example
Some Game (USA) = 0x00112233445566778899aabbccddeeff
FFEEDDCCBBAA99887766554433221100
```

(The values above are placeholders.)

### Convert a redump PS3 pack

Run these in the folder that holds the pack. Each writes one `ps3_disc.keys`.

For the `.dkey` pack (text files with 32 hex digits), on Linux and macOS:

```sh
for f in *.dkey; do printf '%s = %s\n' "${f%.dkey}" "$(tr -d '\r\n' < "$f")"; done > ps3_disc.keys
```

For the raw `.key` pack (16 bytes each), on Linux and macOS:

```sh
for f in *.key; do printf '%s = %s\n' "${f%.key}" "$(xxd -p -c16 "$f")"; done > ps3_disc.keys
```

In PowerShell, for the `.dkey` pack:

```powershell
Get-ChildItem *.dkey | ForEach-Object { "$($_.BaseName) = $((Get-Content $_ -Raw).Trim())" } | Set-Content ps3_disc.keys
```

In PowerShell, for the raw `.key` pack:

```powershell
Get-ChildItem *.key | ForEach-Object { "$($_.BaseName) = $([BitConverter]::ToString([IO.File]::ReadAllBytes($_.FullName)) -replace '-')" } | Set-Content ps3_disc.keys
```

Per-disc `.dkey` and `.key` files keep working. They win over list files and embedded keys.

## PS3 disc keys

rom-converto checks each candidate against the disc with the sector probe and uses the first one that is accepted. `ps3 decrypt`, `chd compress --decrypt` and `organize` resolve the key in this order:

1. `--key FILE`. Only that file is used. An error names the file when it is missing or when no key in it is accepted.
2. `<name>.dkey` beside the input, then `<name>.key`.
3. `ps3_disc.keys` in each search folder.
4. The embedded entry for the disc's TITLE_ID.

`--skip-probe` skips the check, so only keys meant for the disc count:

- A key file with one key named after the disc (by its label, or by the file name when it has no label).
- List entries labeled with the disc's TITLE_ID or file name.
- The embedded TITLE_ID entry.
- The one unlabeled key of a `--key` file.

A single key named after the disc wins. Otherwise the targeted keys must agree, and the run fails when they differ. `--skip-probe` is refused together with `--recursive` and `--key`. It cannot be combined with `--delete-source`.

`--key` works with `--recursive`: each disc takes the key from the list that decrypts it, so one `ps3_disc.keys` serves a whole batch.

`--delete-source` removes the `<name>.dkey` or `<name>.key` beside the disc only when the disc's key came from that file and it holds one key. These stay:

- A sibling the probe rejected.
- A list file such as `ps3_disc.keys`, and the `--key` file.
- For an archive, the key named after its member, when another file in the folder has that name.

A dry run lists both siblings, because it resolves no key.

## Wii U disc keys

Each candidate is checked against the disc's table of contents (one sector read). Wii U
`.wud` and `.wux` inputs resolve the key in this order:

1. `--key FILE`. Only that file is used. An error names the file when it is missing, when a single key fails the check, or when a list has no match.
2. `<name>.key`, then `game.key` beside the input.
3. `wiiu_disc.keys` and `keys.txt` in each search folder.
4. The embedded entry by file name, then the embedded probe.

A candidate found by search that fails the check is skipped, and the next one is tried.

With `wup compress --delete-source`, a `<name>.key` or `game.key` stays while it is still read by another `.wud` or `.wux` in that folder, or by a disc in an archive there.

## 3DS seeds

`seeddb.bin` uses the GodMode9 layout.

- `--seeddb FILE` is used alone. A missing or malformed file is an error even for a title that needs no seed. A missing seed is an error too, and the CDN is not contacted.
- Without the flag, every `seeddb.bin` in the search folders is loaded in folder order. Each seed is checked against the NCCH seed check. The CDN is the last resort.
- `ctr info` reads the same files and stays offline.

## Builds without embedded keys

A keyless build has no embedded console keys, disc key databases or PS1 multi-disc table. It reads console keys, disc keys, `prod.keys` and `seeddb.bin` from the files described on this page.

- A 3DS, DS, Wii, Wii U, PSP, Vita, PS4 or Xbox 360 operation works once its key file sits in the search path or is passed with `--keys`.
- If no file has a console key, the operation fails and says "this build has no embedded console keys". Without `ps4_pkg_entry_key_3`, it names that key instead, as in a normal build.
- A disc key comes from a file only. A missing PS3 disc key fails with "no PS3 disc key found...".
- `rom-converto capabilities` reports `"embedded_keys": false` for such a build.

To build one, see [Builds without embedded keys](development.md#builds-without-embedded-keys).

These operations fail when no key file supplies the key. Everything else works as in the default build.

- **3DS**
  - `decrypt`, `encrypt` and `generate-cdn-ticket` fail.
  - `ctr compress --decrypt` fails on an encrypted ROM.
  - `cdn-to-cia` fails with `--decrypt` or `--compress`, or with `--ensure-ticket-exists` when no ticket is on disk.
  - `convert` works for decrypted content and fails for encrypted content.
  - `info` fails for a CIA with encrypted content and leaves out the SMDH title and icon of an encrypted NCCH.
  - `verify --full` fails for a CIA with encrypted content.
  - `cdn-to-cia` cannot tell whether a ticket Nintendo did not sign is forged with a wrong key. It warns and packs it as is.
- **Wii**
  - Every operation that reads an NKit Wii image fails: `info`, `verify`, conversion, migration, decompression and hashing.
  - For other images, these fail: compress and migrate to RVZ, conversion to WIA or RVZ, and `verify --full`. `info` leaves out the TMD and banner.
  - ISO to WBFS keeps every cluster instead of scrubbing.
  - RVZ and WIA decompression, GCZ, and WBFS to ISO work.
- **Wii U**
  - NUS and disc input fail for compress, decrypt, info and verify unless `wiiu.keys` or `common.key` supplies the common key.
  - Loadiine input compresses.
  - Disc input also needs a disc key file (`.key`, `game.key`, `wiiu_disc.keys` or `keys.txt`). A disc without one reports the missing disc key first.
- **DS**
  - Secure-area encrypt and decrypt fail.
- **Xbox 360**
  - `info` and GoD conversion leave out the title and icon of a retail-encrypted XEX.
  - Unencrypted and devkit XEX keep them as in the default build.
- **PSP, Vita, PSN**
  - `psp to-iso` and `vita extract` fail.
  - `info` leaves out PKG items and Vita artwork.
- **PS4**
  - `ps4 to-zar` needs both `ps4_pkg_entry_key_3` and `ps4_pkg_image_key` in `ps4.keys` for an encrypted package. The default build needs only the first. `info` works as in the default build.
- **PS3**
  - Decrypt needs a disc key file (`.dkey`, `.key`, `ps3_disc.keys` or `--key`). The built-in database is empty.
  - Without one, `info` cannot tell whether the disc is encrypted.
  - `chd compress --decrypt` fails without a disc key file.
- **PS1**
  - A multi-disc set becomes one EBOOT per disc, sharing one memory card, without **Switch Discs**. Asked for one `.pbp` file, it fails and names `psp_pops_multidisc_table`.
- **DAT, hash, organize**
  - Hashing NKit Wii images fails.
  - `organize` loses the naming tokens `info` cannot read, and its conversions that need a key fail.

Each release also ships the CLI built this way for Linux as `rom-converto-cli-keyless-linux-x64-musl` and `rom-converto-cli-keyless-linux-arm64-musl`. `self-update` and the desktop app's updater install the regular build, which has embedded keys. Update a keyless build by downloading or building it again.
