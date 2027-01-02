# Nintendo 3DS and DS: CIA, CCI, Z3DS, bundles and NDS

The `ctr` command decrypts, encrypts, converts, compresses and verifies Nintendo 3DS ROMs. It reads `.cia`, `.3ds`/`.cci`, `.cxi` and `.3dsx` files and CDN content. It writes Z3DS archives, and packs a game with its update and DLC into one bundle for [Azahar](https://azahar-emu.org/). It also turns Game Boy Advance ROMs into titles for the 3DS HOME Menu. The `ntr` command encrypts and decrypts the KEY1 secure area of Nintendo DS ROMs.

| | |
|---|---|
| Recommended format | A `.bcci` bundle of Z3DS members, for Azahar. See [Recommended formats](../formats.md#recommended-formats). |
| Key files | None in normal builds, which embed the 3DS and DS keys. Keyless builds need `aes_keys.txt` (3DS) or a Blowfish table file (DS). Seeds come from `seeddb.bin`, then the CDN. See [Files by console](../keys.md#files-by-console) and [3DS seeds](../keys.md#3ds-seeds). |
| CLI commands | [`ctr`](#ctr-command), [`ntr`](#ntr-command) |
| In the app | 3DS: Compress, Extract, Verify, Decrypt, Encrypt, Convert. Game Boy Advance: Convert. Nintendo DS: Decrypt, Encrypt. Tools: Bundle 3DS ROM (Azahar), Unbundle 3DS ROM, CDN to CIA, Generate ticket. |

- [Decrypt a CIA, .3ds or CCI](#decrypt-a-cia-3ds-or-cci)
- [Encrypt a decrypted CIA, .3ds, CCI or CXI](#encrypt-a-decrypted-cia-3ds-cci-or-cxi)
- [Convert CIA to CCI and back](#convert-cia-to-cci-and-back)
- [Compress a 3DS ROM to Z3DS](#compress-a-3ds-rom-to-z3ds)
- [Decompress Z3DS](#decompress-z3ds)
- [Bundle a game with its update and DLC for Azahar](#bundle-a-game-with-its-update-and-dlc-for-azahar)
- [Unbundle an Azahar bundle](#unbundle-an-azahar-bundle)
- [Convert CDN content to CIA](#convert-cdn-content-to-cia)
- [Convert a GBA ROM to a 3DS CIA](#convert-a-gba-rom-to-a-3ds-cia)
- [Verify and inspect a 3DS ROM](#verify-and-inspect-a-3ds-rom)
- [Decrypt or encrypt a Nintendo DS ROM](#decrypt-or-encrypt-a-nintendo-ds-rom)

## Common tasks

### Decrypt a CIA, .3ds or CCI

`ctr decrypt` decrypts an encrypted `.cia`, `.3ds`, `.cci` or `.cxi` for emulator use. It detects the format itself. Seeds come from every `seeddb.bin` in the search folders, otherwise from Nintendo's API. Use `--seeddb` to read one file only and skip the fetch.

```sh
# Decrypt an encrypted CIA
rom-converto ctr decrypt game.cia

# Decrypt a .3ds ROM with an explicit seed database
rom-converto ctr decrypt game.3ds --seeddb seeddb.bin
```

### Encrypt a decrypted CIA, .3ds, CCI or CXI

`ctr encrypt` reverses `ctr decrypt`. See the [`ctr` notes](#ctr-command) for what it rewrites.

```sh
# Encrypt a decrypted ROM
rom-converto ctr encrypt game.cia
```

### Convert CIA to CCI and back

`ctr convert` converts between `.cia` and `.cci`/`.3ds`. It detects the direction from the input.

- A CIA output is unsigned and has a zero title key. It works on CFW and in emulators, not on stock hardware.
- A `.3ds` output is padded to the next cartridge size. Use `--trim` to end it after the last partition.

```sh
# CIA to CCI
rom-converto ctr convert game.cia

# CCI to CIA
rom-converto ctr convert game.cci

# CIA to a trimmed CCI
rom-converto ctr convert game.cia --trim
```

### Compress a 3DS ROM to Z3DS

`ctr compress` writes a Z3DS file (seekable zstd). It refuses an encrypted ROM by default. Use `--decrypt` to decrypt and compress in one run.

```sh
# Compress a decrypted ROM
rom-converto ctr compress game.3ds

# Decrypt and compress an encrypted ROM in one run
rom-converto ctr compress game.cia --decrypt

# Use the maximum zstd level
rom-converto ctr compress game.3ds --level 22
```

### Decompress Z3DS

`ctr decompress` restores the original ROM from a Z3DS file (`.zcia`, `.zcci`, `.zcxi`, `.z3dsx`).

```sh
# Restore the original ROM
rom-converto ctr decompress game.zcci
```

### Bundle a game with its update and DLC for Azahar

`ctr bundle` packs a main ROM and CIA files into one Azahar bundle. The game, update and DLC then load from a single file. Every member must be decrypted. The recommended set is a `.zcci` main with `.zcia` update and DLC, which gives a `.bcci`. See [Bundles](#bundles) for the rules. For a whole library, see [3DS bundles](../organize.md#3ds-bundles).

```sh
# Bundle a game with its update and DLC
rom-converto ctr bundle game.cci update.cia dlc.cia

# Bundle Z3DS members into a named .bcci
rom-converto ctr bundle game.zcci update.zcia -o game.bcci

# Bundle CIAs only, which gives a .bcia
rom-converto ctr bundle update.cia dlc.cia
```

### Unbundle an Azahar bundle

`ctr unbundle` extracts every member of a `.bcia`, `.bcci` or `.bcxi` into a directory.

```sh
# Extract all members
rom-converto ctr unbundle game.bcci --output-dir ./members
```

### Convert CDN content to CIA

`ctr cdn-to-cia` builds a `.cia` from a CDN title folder or a single-title archive. Add `--ensure-ticket-exists` when the folder has no ticket. `ctr generate-cdn-ticket` writes only the `.tik` file. For CDN dumps in a whole library, see [3DS CDN dumps](../organize.md#3ds-cdn-dumps).

```sh
# Convert a CDN title folder to CIA
rom-converto ctr cdn-to-cia ./cdn_title

# Convert, forge a missing ticket, then decrypt the CIA
rom-converto ctr cdn-to-cia ./cdn_title --ensure-ticket-exists --decrypt

# Convert every title folder and archive inside a folder
rom-converto ctr cdn-to-cia ./cdn_titles -R --output-dir ./cia
```

### Convert a GBA ROM to a 3DS CIA

`ctr gba-to-cia` turns a Game Boy Advance ROM into a `.cia`. Install it, and the game starts from the HOME Menu and runs on the GBA hardware inside the 3DS. You need a 3DS with custom firmware. 3DS emulators cannot run these titles.

```sh
# Convert one ROM, writing game.cia beside it
rom-converto ctr gba-to-cia game.gba

# Choose the name and the pictures the HOME Menu shows
rom-converto ctr gba-to-cia game.gba --title "My Game" --icon icon.png --banner banner.png

# Set the save type of a game that does not save
rom-converto ctr gba-to-cia game.gba --save-type flash-1m

# Convert every .gba in a folder
rom-converto ctr gba-to-cia ./roms -R --output-dir ./cia
```

Save type and clock are detected from the ROM. The same ROM always gives the same title ID, so a new CIA replaces the installed title. An updated hack gets another ID. To replace the old version, pass its ID with `--title-id`.

Back up the save before you replace an installed title, because [FBI](https://github.com/nh-server/FBI-NH) deletes the save with the old title. See [GBA saves](#gba-saves) for an installer that keeps it.

### Verify and inspect a 3DS ROM

`ctr verify` checks `.cia` legitimacy or `.3ds`/`.cci` NCCH integrity. Add `--full` to also check content hashes against the TMD (CIA only, slower). To print metadata, use `ctr info` (see [`info`](../library-tools.md#info-command)).

```sh
# Verify a ROM
rom-converto ctr verify game.cia

# Also verify content hashes
rom-converto ctr verify game.cia --full

# Inspect metadata
rom-converto ctr info game.cia
```

### Decrypt or encrypt a Nintendo DS ROM

`ntr decrypt` and `ntr encrypt` process the KEY1 secure area of a `.nds` ROM. Normal builds embed the DS keys. A keyless build needs a file with the Blowfish table, given with `--keys`. See the [`ntr` command](#ntr-command).

```sh
# Decrypt a DS ROM
rom-converto ntr decrypt game.nds

# Encrypt a decrypted DS ROM
rom-converto ntr encrypt game.nds

# Decrypt every .nds in a folder
rom-converto ntr decrypt ./roms -R --output-dir ./decrypted

# Decrypt in a keyless build, with the Blowfish table from a BIOS dump
rom-converto ntr decrypt game.nds --keys bios7.bin
```

To remove or restore the padding of a DS ROM, see [Trim GBA and DS ROMs](../library-tools.md#trim-gba-and-ds-roms).

For batch runs on many files, see [Batch conversion](../batch-conversion.md).

## Desktop app

### Bundle and unbundle 3DS ROMs

**Bundle 3DS ROM (Azahar)** stages every selected file into one job and packs them into an Azahar bundle.

- The main ROM is one CCI/3DS or CXI, or a Z3DS variant (`.zcci`/`.zcxi`).
- The other members are CIA/ZCIA titles such as updates and DLC.

See [Bundle ROMs](#bundle-roms) for the member limit and Azahar version, and [Bundles](#bundles) for the output name, decrypted-member and conflict rules.

**Unbundle 3DS ROM** extracts every member of a `.bcia`/`.bcci`/`.bcxi` file into a directory. The default is `<stem>_unbundled` beside the input. It also reads a bundle inside an archive.

Both pages support output directory, conflicts, and dry run. Unbundle has no Rename option, because its output is a directory. The other limits are under [Bundles](#bundles).

### Convert CDN to CIA

Under Tools, **Convert CDN to CIA** takes a CDN title folder or an archive (`.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, `.tgz`) that holds one title. Each dropped or browsed archive is one job. A dropped folder is one job too. With **Recursive** on, a folder job converts every title folder and title archive directly inside it.

### Convert GBA to CIA

Under Convert, **Game Boy Advance** has the options of [`ctr gba-to-cia`](#convert-a-gba-rom-to-a-3ds-cia). A dropped folder becomes one job per ROM. **Title** and **Title ID** apply to one ROM, so the page does not run while either is set and more than one file is staged.

## Format notes

### Z3DS

Z3DS uses seekable zstd around a 3DS ROM. See [Compress a 3DS ROM to Z3DS](#compress-a-3ds-rom-to-z3ds) and the [`ctr` notes](#ctr-command) for the encryption rules. `ctr decompress`, `ctr encrypt`, and `ctr decrypt` use the matching ROM extension.

- A trimmed `.3ds` still carries the full card size in its header. `ctr info` reports the padded size, not the file size.
- A Z3DS file ends with a seek table. `ctr info` reads only the frames it needs through that table. It rejects a payload without one.

`organize` differs from `ctr compress` on encrypted input:

- It decrypts an encrypted `.cia`, `.3ds`, or `.cci` first when 3DS keys are available.
- Without keys, it refuses the file unless you pass `--allow-encrypted`.

`organize` also converts CDN titles:

- It turns a CDN title (a folder or a single-title archive with a `tmd`, content files, and an optional ticket) into a decrypted `.zcia`. It forges a missing ticket from the title ID (see [3DS CDN dumps](../organize.md#3ds-cdn-dumps)).
- It turns a Wii U CDN title into a `.wua` (see [Wii U CDN dumps](../organize.md#wii-u-cdn-dumps)).

### Bundle ROMs

`.bcia`, `.bcci`, and `.bcxi` are Azahar bundle containers: a plain uncompressed tar of decrypted ROM members.

- A bundle holds one bootable main ROM: CCI/3DS or CXI, or the Z3DS variants `.zcci`/`.zcxi`.
- It also holds CIA/ZCIA titles such as updates, DLC, or system content.
- The limit is 50 members in total: 49 CIAs plus a main, or 50 CIAs in a `.bcia`.
- The extension follows the main ROM. It is `.bcia` when there is no main.

Azahar boots the main ROM and simulates the bundled CIAs as installed. A game and its extra titles load from one file without installing anything, also in Azahar's libretro core. A `.bcia` has no main, so Azahar installs its CIAs in one step.

Bundles load in [Azahar 2127.0](https://github.com/azahar-emu/azahar/releases/tag/2127.0) or later. The layout is described in [Azahar PR #2369](https://github.com/azahar-emu/azahar/pull/2369). A bundle of Z3DS members is the recommended way to keep a 3DS game for emulation (see [Recommended formats](../formats.md#recommended-formats)). Bundles are emulator-only. A real 3DS cannot load them.

`ctr bundle` packs members into a bundle and `ctr unbundle` extracts them. `organize --bundle` builds bundles from a library: a base game with its newest update and DLC, one bundle per base. It also merges newer updates or DLC into a bundle already in the output (see [3DS bundles](../organize.md#3ds-bundles)).

### GBA titles

`ctr gba-to-cia` puts the whole ROM into an unsigned CIA. The 3DS starts it in its own GBA mode, as it does with Nintendo's GBA Virtual Console titles. Ambiguous detections print a warning, and the log names the title ID, save type, and clock of each title.

The save type comes from the save library named in the ROM. The first name found counts.

| `--save-type` | Save memory | Detected from |
|---|---|---|
| `flash-1m` | Flash, 128 KiB | `FLASH1M_V` |
| `flash-512k` | Flash, 64 KiB | `FLASH_V`, `FLASH512_V` |
| `sram` | SRAM, 32 KiB | `SRAM_V`, `SRAM_F_V` |
| `eeprom-64k` | EEPROM, 8 KiB | `EEPROM_V121`, `EEPROM_V124`, and the game code of The Minish Cap |
| `eeprom-4k` | EEPROM, 512 bytes | Every other `EEPROM_V`, and game codes that start with `F` (Classic NES Series, Famicom Mini) |
| `none` | None | No name found |

- The two EEPROM sizes share one library, so the size is a guess. If the game does not save, convert it again with the other size.
- Homebrew and some hacks name no library. Set the save type yourself if the game should save.

The clock is on when the ROM holds the clock library (`SIIRTC_V`), and for FireRed, LeafGreen, Rockman EXE 4.5, and Sennen Kazoku. FireRed and LeafGreen ignore it, but many of their hacks use it. GBA mode emulates a clock only next to flash memory. With any other save type, a detected clock is turned off with a warning, and `--rtc` is an error.

The title ID comes from the ROM content without its padding. A trimmed and a full dump get the same ID, and the file name and the other options do not change it.

- A changed ROM, such as an updated hack or another revision, gets another ID. It installs as a separate title without a save.
- To replace the old version instead, read the ID of its CIA with `ctr info` and pass it with `--title-id`. Then follow [GBA saves](#gba-saves).
- Two different games can get the same ID. This is rare (one in 917,504 for a given pair). The second one then replaces the first on the console, so give one of them another ID.
- `--title-id` takes 16 hex digits from `0004000000030000` to `000400000FFFFF00` that end in `00`. Do not use the ID of another installed title, because the CIA replaces it.

ROM and picture limits:

- A ROM can have up to 32 MiB. It is padded with `0xFF` to the next power of two, at least 1 MiB. A 1 MiB ROM is stored four times, because the Classic NES Series reads the copies a real cartridge shows. A ROM from [`trim`](../library-tools.md#trim-gba-and-ds-roms) gets its original size back.
- A wrong header checksum is corrected with a warning, because the GBA can refuse to start such a ROM.
- `--icon` and `--banner` take a PNG or JPEG up to 8192 pixels on a side and 64 MiB. Each is scaled to fit. The icon goes on a white background. The banner keeps its transparency.
- Without them, the title shows a built-in picture of a cartridge.

### GBA saves

The console keeps one save per title ID. When you install a CIA over an installed GBA title, the installer decides what happens to the save:

| Installer | Save of the installed title |
|---|---|
| [FBI](https://github.com/nh-server/FBI-NH) | Deleted with the old title |
| [GodMode9](https://github.com/d0k3/GodMode9) (`Install game image` in the CIA menu) | Kept if the save type stays the same |

To use FBI, move the save with [Checkpoint](https://github.com/BernardoGiordano/Checkpoint):

1. Back up the save of the installed title.
2. Install the new CIA.
3. Start the game, save once, and go back to the HOME Menu.
4. Restore the backup. It only fits a title with the same save type.

### 3DS and DS info

- A CIA takes its title and icon from its meta block. A CIA without one, such as the output of `ctr convert` or `ctr cdn-to-cia`, takes them from the ExeFS of its first content.
- A Z3DS file also shows its container: the format it holds, the compressed and original size, the Z3DS version, and the metadata the compressor wrote (`compressor`, `date`, `maxframesize`, `zstdlevel`). Bundle members show theirs too.
- A seed-crypto title shows its title and icon, because the icon does not use the seed. `info` also reports whether a local `seeddb.bin` holds a seed that passes the title's seed check.
- An encrypted CIA whose common key is missing from the build and the key file still shows its title ID, title version, contents, and the title and icon of its meta block. `Missing key` names the key, such as `common1`. `organize` compresses or copies such a CIA as it is and does not plan a decrypt. A CIA without a meta block, a CCI, or a CXI whose NCCH key is missing shows its NCCH fields, and `Missing key` names that key, such as `slot0x2CKeyX`. A missing NCCH key does not change what `organize` plans.
- A bundle lists every member with its title version, product code, region, and contents, next to its title ID and title.
- A DSi-enhanced or DSi-only cartridge also shows its DSi header: the DSi title ID, region lock flags, TWL ROM size, the ARM9i and ARM7i binaries, and the public and private save sizes.
- A DSiWare CIA takes its title, publisher and icon from the banner of its SRL.
- `info` reads a 3DS CDN folder (a `tmd`, a `cetk` or `*.tik` ticket, and the content files) the way it reads the CIA `ctr cdn-to-cia` writes from it, and labels it a CDN title. Without a ticket, `info` tries the title key a forged ticket from `ctr cdn-to-cia --ensure-ticket-exists` carries, and keeps it when the first content decrypts to an NCCH or SRL header. Otherwise an encrypted title shows its TMD fields and `Missing key: title key`, or the title key secret and password entries when the build and the key file lack them. A folder missing its first content shows its TMD fields too, with its encryption unknown.

## Command reference

### `ctr` command

```sh
rom-converto ctr <SUBCOMMAND> <INPUT> [OUTPUT]
```

| Subcommand | Description |
|---|---|
| `cdn-to-cia <CDN_DIR> [OUTPUT]` | Convert a CDN directory or single-title archive to `.cia` |
| `gba-to-cia <INPUT> [OUTPUT]` | Convert a GBA ROM to a `.cia` for a 3DS with custom firmware |
| `generate-cdn-ticket <CDN_DIR> [OUTPUT]` | Generate a `.tik` ticket from CDN content |
| `decrypt <INPUT> [OUTPUT]` | Decrypt an encrypted ROM for emulator use |
| `encrypt <INPUT> [OUTPUT]` | Encrypt a decrypted `.cia`, `.3ds`, `.cci`, or `.cxi` |
| `compress <INPUT> [OUTPUT]` | Compress a ROM to Z3DS; with `--decrypt`, an encrypted ROM too |
| `decompress <INPUT> [OUTPUT]` | Decompress a Z3DS file back to the original ROM |
| `convert <INPUT> [OUTPUT]` | Convert between `.cia` and `.cci`/`.3ds`, direction auto-detected |
| `bundle <INPUT>... [-o OUTPUT]` | Pack ROM members into one Azahar `.bcia`/`.bcci`/`.bcxi` bundle |
| `unbundle <INPUT> [--output-dir DIR]` | Extract every member of a bundle into a directory |
| `verify <INPUT>` | Verify `.cia` legitimacy or `.3ds`/`.cci` NCCH integrity |
| `info <INPUT>` | Inspect 3DS metadata. See [`info`](../library-tools.md#info-command) |

These flags are specific to `ctr`. For the shared conflict, recursion, template and report flags, see [Common output and batch flags](../cli.md#common-output-and-batch-flags).

| Flag | Applies to | Description |
|---|---|---|
| `--output-dir <DIR>` | `cdn-to-cia`, `gba-to-cia`, `decrypt`, `encrypt`, `compress`, `decompress`, `convert` | Write outputs under this directory instead of beside each input |
| `--output-dir <DIR>` | `bundle`, `generate-cdn-ticket` | Folder the template result goes in. Requires `--output-template`. Conflicts with an explicit output. Defaults to the current directory. |
| `--output-template <TEMPLATE>` | `cdn-to-cia`, `gba-to-cia`, `generate-cdn-ticket`, `bundle`, `unbundle`, `decrypt`, `encrypt`, `compress`, `decompress`, `convert` | Build output paths from metadata tokens. See [Output-path templates](../cli.md#output-path-templates). Conflicts with an explicit output. On `unbundle` it names the folder and `--output-dir` is its parent. The result goes under `--output-dir`, else the current directory |
| `-o, --output <FILE>` | `bundle` | Output bundle file path. Defaults to `<main ROM name>.bcci`, `.bcxi`, or `.bcia` next to the main ROM |
| `--output-dir <DIR>` | `unbundle` | Directory to extract members into. Defaults to `<input name>_unbundled` next to the input |
| `-C, --cleanup` | `cdn-to-cia` | Remove original CDN files after conversion. See the notes below |
| `-T, --ensure-ticket-exists` | `cdn-to-cia` | Generate a ticket file if one is not found. See the notes below |
| `-D, --decrypt` | `cdn-to-cia` | Also decrypt the CIA after creation |
| `-Z, --compress` | `cdn-to-cia` | Also compress the CIA to `.zcia` after creation. Needs `--decrypt`, because an encrypted CIA is refused |
| `--save-type <TYPE>` | `gba-to-cia` | `none`, `eeprom-4k`, `eeprom-64k`, `sram`, `flash-512k`, or `flash-1m`. Detected by default. See [GBA titles](#gba-titles) |
| `--rtc`, `--rtc=false` | `gba-to-cia` | Turn the real-time clock on or off. Detected by default. On needs a flash save type |
| `--title <TITLE>` | `gba-to-cia` | Name the HOME Menu shows. Defaults to the input file name. Cannot be combined with `-R` |
| `--title-id <ID>` | `gba-to-cia` | Title ID as 16 hex digits. Defaults to one made from the ROM content. Cannot be combined with `-R` |
| `--icon <IMAGE>` | `gba-to-cia` | PNG or JPEG for the HOME Menu icon, fitted to 48x48 |
| `--banner <IMAGE>` | `gba-to-cia` | PNG or JPEG for the top screen banner, fitted to 256x128 |
| `-l, --level <LEVEL>` | `compress` | Zstd compression level 0..=22 (0 = library default, 22 = maximum ratio) |
| `--decrypt` | `compress` | Decrypt an encrypted ROM, then compress it. See the notes below |
| `--allow-encrypted` | `compress` | Compress even if the input ROM appears encrypted. See the notes below |
| `--trim` | `convert` | End the `.3ds`/`.cci` output after the last partition. See the notes below |
| `--delete-source` | `compress`, `decompress` | Delete the input after its output was written. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--verify-after` | `compress`, `decompress` | Delete a source only after its output passed its check. Needs `--delete-source`. See [Delete sources after conversion](../batch-conversion.md#delete-sources-after-conversion) |
| `--full` | `verify` | Also verify content hashes against the TMD (CIA only, slower). `--verify-content` is an alias |
| `--keys <FILE>` | `cdn-to-cia`, `generate-cdn-ticket`, `compress` (with `--decrypt`), `decrypt`, `encrypt`, `verify`, `convert`, `info` | `aes_keys.txt` or another console key file. See [Key files](../keys.md#the---keys-flag) |
| `--seeddb <FILE>` | `cdn-to-cia`, `compress`, `decrypt`, `encrypt`, `info` | Use only this `seeddb.bin` for seeds, with no CDN fetch. Needs `--decrypt` on `compress`. See [3DS seeds](../keys.md#3ds-seeds) |

**Notes**

- `--cleanup` on an archive deletes it only after the CIA was written, and only when it holds nothing but the title. Otherwise the archive is kept. A multi-volume rar set is always kept.
- `--ensure-ticket-exists` checks the generated key against the content. If it cannot decrypt, the conversion fails with a clear error instead of writing a broken CIA. On an archive, the ticket is generated for that conversion only. The archive is never changed.
- `--decrypt` on `compress` gives the same output as `ctr decrypt` then `ctr compress`. The decrypted copy goes into a private `.rom-converto-*` folder next to the output. That needs free space for about one more copy of the ROM, which the free-space check counts. The folder is removed on success, error, and cancel. A ROM that is already decrypted, and `.3dsx`, compress directly with no temp file.
- `--allow-encrypted` on `compress`: by default an encrypted ROM is refused. Pass `--decrypt` or run `ctr decrypt` first. A DSiWare CIA has no NCCH, so its encryption state cannot be detected. It needs this flag, together with `--decrypt` when it is still encrypted. With `--decrypt`, a ROM that cannot be decrypted (no 3DS keys, or the decrypt fails) is compressed as is, with a warning, instead of failing.
- `--trim` on `convert` ends the `.3ds`/`.cci` output after the last partition instead of padding it with `0xFF` to the next cartridge size. The header keeps the full card size, so emulators and loaders still accept the file. It is ignored for CIA output.
- `CDN_DIR` can also be a `.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, or `.tgz` archive. It must hold exactly one 3DS CDN title, at its root or in one folder. The CIA is named after the archive without its extension, so `Game.zip` and `Game.tar.gz` both give `Game.cia`. An archive with no title or with several titles fails with an error that names it.
- With `-R`, `cdn-to-cia` converts every title folder and every such archive directly inside `CDN_DIR`. Deeper folders are not scanned. If a title folder and an archive would write the same output, the second one is skipped. An archive that is not a single CDN title fails on its own. The rest of the batch still converts.
- Tickets from `generate-cdn-ticket` use placeholder values. They only work on modded consoles and emulators. `cdn-to-cia` checks a generated ticket's key against the content and fails with a clear error when it cannot decrypt. For titles whose key is not derivable, supply the real ticket (cetk).
- `decrypt` and `encrypt` support `.cia`, `.3ds`, `.cci`, and `.cxi`, and detect the format themselves. Every `seeddb.bin` in the search folders resolves seeds locally. Otherwise the seed is fetched from Nintendo's API.
- `encrypt` reverses the tool's decrypted output. It rewrites CIA TMD hashes and content flags as it wraps content with the ticket title key. Encrypted CIA bytes may therefore differ from an original source, even when decrypting gives the same plaintext.
- `decrypt` sets the NoCrypto flag and clears the fixed-key and seed flags. It keeps every other NCCH flag, such as ManualDisclosure. A `.3ds` or `.cci` decrypted by this version encrypts back byte for byte, unless it uses seed or fixed-key crypto. A `.cxi` does too, except for bytes past its last section, which decrypt drops.
- `compress` inspects the crypto flags. It refuses an input that still looks encrypted and points you to `--decrypt` or `ctr decrypt`, unless you pass `--allow-encrypted`. With `--decrypt`, cancel stops both the decrypt and the compress stage, including the initial copy of a `.3ds` or `.cci`.
- `convert` produces an unsigned CIA with a zero title key. It works on CFW and in emulators, but cannot be installed on stock hardware.

#### Bundles

`ctr bundle` packs ROM members into one bundle: `.bcci` for a CCI/3DS main, `.bcxi` for a CXI main, `.bcia` when there is no main. See [Bundle ROMs](#bundle-roms) for the member limit, the Azahar version and what bundles are for. Every member must be decrypted. An encrypted member is refused, so run `ctr decrypt` first. Keep the CIA or `.3ds` for real hardware.

Default outputs:

- Bundle: `<main ROM name>.bcci` (or `.bcxi`/`.bcia`) beside the main ROM.
- Unbundle: a `<input name>_unbundled` directory beside the input.
- An explicit `-o` (bundle) or `--output-dir` (unbundle) overrides both. A bundle `-o` must end in the bundle extension the member set produces (`.bcci`, `.bcxi`, or `.bcia`). Any other output is rejected.

`ctr unbundle` writes every member under its own name into the output directory. It refuses a bundle with more than 50 members. Neither command supports recursion, reports, or a positional output. Both take `--output-template`. See [Template conflict rules](../cli.md#template-conflict-rules).

Conflict handling:

- Unbundle rejects `rename` when its output directory already holds files, because the members have no numbered names to move to.
- An existing file at the output path needs `overwrite`. `overwrite` refuses an output path that is the input itself, as an invalid argument.
- `overwrite-invalid` acts as `skip`, because these commands do not verify existing outputs.
- With `overwrite`, unbundle writes into a non-empty directory. It replaces members under their own names and leaves unrelated files in place.

`ctr info` reports the bundle kind, the primary member, and the bundled titles, listed up to the 50-member cap.

### `ntr` command

```sh
rom-converto ntr <SUBCOMMAND> <INPUT> [OUTPUT]
```

`nds` still works as an alias for `ntr`.

| Subcommand | Description |
|---|---|
| `encrypt <INPUT> [OUTPUT]` | Encrypt a decrypted Nintendo DS ROM's KEY1 secure area |
| `decrypt <INPUT> [OUTPUT]` | Decrypt an encrypted Nintendo DS ROM's KEY1 secure area |
| `info <INPUT>` | Report the header fields, header CRC16, secure-area encryption state, banner titles, and 32x32 icon of a `.nds`/`.dsi` ROM. See [`info`](../library-tools.md#info-command) |

| Flag | Applies to | Description |
|---|---|---|
| `--output-dir <DIR>` | `encrypt`, `decrypt` | Write outputs under this directory instead of beside each input |
| `--output-template <TEMPLATE>` | `encrypt`, `decrypt` | Output path template applied per file. See [Output path templates](../cli.md#output-path-templates) |
| `-R, --recursive` | `encrypt`, `decrypt` | Process every `.nds` found in `INPUT` and its subdirectories |
| `--max-depth <N>` | `encrypt`, `decrypt` | Maximum directory depth under `--recursive`. 1 = top level only |
| `--report <FILE>` | `encrypt`, `decrypt` | Write a run report. See [Run reports](../cli.md#run-reports) |
| `--keys <FILE>` | `encrypt`, `decrypt` | `bios7.bin`, `biosnds7.rom`, `nds_blowfish.bin`, or another console key file that holds the Blowfish table. See [Key files](../keys.md#the---keys-flag) |

**Notes**

- Both commands detect whether the secure area is already in the requested state. They rewrite only the first 0x800 bytes of the KEY1 secure area, at offset 0x4000.
- A homebrew ROM with no secure area is skipped, not treated as an error. So is a ROM already in the requested state.
- A few retail carts, such as Dragon Quest V, were mastered with a nonstandard secure-area id. They are recognized and keep that id through a decrypt and encrypt round trip.
- DSi-enhanced carts get their KEY1 secure area processed the same way. The DSi modcrypt region is left untouched.
