<p align="center">
  <img src="crates/rom-converto-gui/src-tauri/icons/icon.png" alt="rom-converto icon" width="128" height="128">
</p>

<h1 align="center">rom-converto</h1>

<div align="center">

[![Tests](https://github.com/DevYukine/rom-converto/actions/workflows/tests.yml/badge.svg)](https://github.com/DevYukine/rom-converto/actions/workflows/tests.yml)
[![Latest release](https://img.shields.io/github/v/release/DevYukine/rom-converto)](https://github.com/DevYukine/rom-converto/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/DevYukine/rom-converto/total)](https://github.com/DevYukine/rom-converto/releases)
[![Sponsor](https://img.shields.io/badge/Sponsor-DevYukine-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/DevYukine)

</div>

rom-converto is a batch ROM converter, compressor, and decryptor for Windows, macOS, and Linux, with a desktop app and a command line tool.

[Download](#download) · [Quick start](#quick-start) · [Common conversions](#common-conversions) · [Supported formats](#supported-consoles-and-formats) · [Documentation](#documentation)

Turn BIN/CUE and ISO files into CHD, GameCube and Wii games into RVZ, Switch NSP into NSZ, and Wii U titles into WUA. Decrypt 3DS ROMs for Azahar, patch ROMs, and sort a whole library into per-console folders. Work through whole folders at once, and preview every batch before it runs.

## Download

| | Desktop app | Command line |
|---|---|---|
| Windows | [Installer](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-windows-x64-setup.exe) · [Portable](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-windows-x64.exe) | [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-windows-x64.exe) |
| macOS | [Apple Silicon](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-macos-arm64.dmg) · [Intel](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-macos-x64.dmg) | [Apple Silicon](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-macos-arm64) · [Intel](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-macos-x64) |
| Linux | AppImage [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-x64.AppImage) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-arm64.AppImage)<br>deb [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-x64.deb) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-arm64.deb) | [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-x64) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm64) · [ARMv7](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm7)<br>musl [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-x64-musl) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm64-musl) |
| FreeBSD | | [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-freebsd-x64) |

The desktop app updates itself, and the CLI updates with `rom-converto self-update`. Checksums (`SHA256SUMS`), the C library, and Linux CLI builds without embedded keys are on the [releases page](https://github.com/DevYukine/rom-converto/releases/latest).

The CLI is a single file. Rename it to `rom-converto` (`rom-converto.exe` on Windows) and add its folder to your `PATH`. On Linux and macOS, run `chmod +x rom-converto` first. Some conversions need key files; see [Key files](docs/keys.md).

## Quick start

**Desktop app:** open a page such as **CD / DVD** under **Compress**, drop in files or a whole folder, choose an output folder, and run the queue. Each page shows the matching CLI command.

**Command line:** preview a folder, convert it into a separate output folder, then check the results. Your original files stay where they are.

```sh
# Preview what would be written
rom-converto chd compress -R ./ps1 --output-dir ./chd --dry-run

# Convert every BIN/CUE game to CHD
rom-converto chd compress -R ./ps1 --output-dir ./chd

# Verify the new files
rom-converto chd verify -R ./chd
```

## Common conversions

| Task | Command |
|---|---|
| Convert PS1, Saturn, or Sega CD BIN/CUE to CHD | `rom-converto chd compress game.cue` |
| Convert a PS2 ISO to CHD | `rom-converto chd compress game.iso` |
| Convert a Dreamcast GDI to CHD | `rom-converto chd compress game.gdi` |
| Convert a GameCube ISO to RVZ | `rom-converto dol compress game.iso` |
| Convert a Wii ISO or WBFS to RVZ | `rom-converto rvl compress game.wbfs` |
| Turn an RVZ back into an ISO | `rom-converto dol decompress game.rvz` |
| Compress a Switch NSP to NSZ | `rom-converto nx compress game.nsp --keys prod.keys` |
| Decrypt a 3DS CIA or .3ds ROM | `rom-converto ctr decrypt game.cia` |
| Compress a 3DS ROM to Z3DS, decrypting it first if needed | `rom-converto ctr compress --decrypt game.3ds` |
| Bundle a 3DS game with its update and DLC | `rom-converto ctr bundle game.zcci update.zcia dlc.zcia` |
| Pack a Wii U game and its update into WUA | `rom-converto wup compress ./game ./update -o game.wua` |
| Compress a PSP ISO to CSO | `rom-converto cso compress game.iso` |
| Convert an Xbox ISO to XISO | `rom-converto xbox convert game.iso` |
| Pack an Xbox 360 ISO into ZAR | `rom-converto xenon compress game.iso` |
| Turn a PS1 game into a PSP EBOOT | `rom-converto psx to-pbp game.cue` |
| Apply an IPS, BPS, or xdelta patch | `rom-converto patch apply game.sfc hack.bps` |

Most commands also take `-R` and `--output-dir` to work through a whole folder. Not sure which format to pick? [Recommended formats](docs/formats.md#recommended-formats) names the best one per console for DuckStation, PCSX2, Dolphin, Cemu, Azahar, PPSSPP, Flycast, xemu, and Xenia Canary.

## Supported consoles and formats

| Console or media | Main operations |
|---|---|
| Nintendo DS | Encrypt and decrypt NDS ROMs |
| Nintendo 3DS | Encrypt, decrypt, and convert CIA/CCI; compress decrypted ROMs to Z3DS; build CIA from CDN content; bundle a game with its updates and DLC for Azahar |
| GameCube | Convert ISO/GCM, RVZ, GCZ, and NKit to ISO, GCZ, or RVZ; decompress supported containers to ISO |
| Wii | Convert ISO, WBFS, RVZ, GCZ, WIA, and NKit to ISO, WBFS, GCZ, WIA, or RVZ; decompress supported containers; build WAD from CDN content |
| Wii U | Pack NUS, loadiine, WUD, or WUX into WUA; convert WUD to WUX and back; decrypt NUS to a game folder |
| Nintendo Switch | Compress NSP/XCI to NSZ/XCZ and decompress them; merge or split uncompressed NSP/XCI; decrypt NSP/XCI and firmware dumps for NxEmu; pack NSP/NSZ/XCI/XCZ or RAW dumps into NUP or NX, and unpack or rebuild them |
| Nintendo Switch 2 | Pack RAW dumps into NUP or NX; convert between them; unpack to a RAW folder |
| PS1, PS2, Saturn, Sega CD, Dreamcast, and other CD/DVD systems | Compress CUE/BIN, GDI, or ISO to CHD; migrate CHD v1 to v4 into v5; extract CHD; merge CUE/BIN tracks |
| LaserDisc | Compress AVI to CHD |
| PSP / PS2 | Compress ISO to CSO/ZSO; decompress CSO/ZSO/DAX; convert between these and CHD |
| PSP | Extract EBOOT.PBP and PKG; convert supported packages to ISO |
| PS1 on PSP | Convert CUE/BIN, CHD, or M3U to an EBOOT.PBP for custom firmware |
| PlayStation 3 | Decrypt disc ISOs; compress decrypted ISOs to CHD |
| PS Vita | Extract PKG files |
| Xbox | Convert a disc image or game folder to XISO; extract disc files |
| Xbox 360 | Pack a disc image or game folder into ZAR; convert a disc ISO to GoD; extract ZAR files |
| Any ROM | Apply IPS, BPS, UPS, and xdelta patches; hash files; identify and rename them against a DAT database |

`info` also inspects PSP, PS Vita, PS3, PS4, and PS5 packages, and classic cartridge ROMs. Inspection support does not imply conversion support. See [formats and compatibility](docs/formats.md) for extensions, limits, and emulator guidance.

## Organize a ROM library

`organize` sorts a messy ROM library into per-console folders and converts each file to the best format for its console: CHD for PS1, PS2, Saturn, Sega CD, and Dreamcast, RVZ for GameCube and Wii, NSZ for Switch, Z3DS for 3DS, WUA for Wii U, and zipped cartridge ROMs. It can rename files against a DAT database, keep one release per game, write multi-disc playlists, and lay out folders for Batocera, RetroDECK, ROCKNIX, ES-DE, MinUI, Onion, MiSTer, Analogue Pocket, and RomM.

```sh
# Preview the sorted library
rom-converto organize ./library --output-dir ./sorted --dry-run

# Keep one release per game, preferring USA, then Europe, in letter folders
rom-converto organize ./library --output-dir ./sorted --dat --single --prefer-region USA,EUR,JPN --dir-letter

# File every game where Batocera expects it
rom-converto organize ./library --output-dir /userdata/roms --output-template "{batocera}/{basename}.{ext}"
```

The desktop app has the same options on its **Organize** page. See [organize](docs/cli.md#organize) for every option.

## Used by

- [RomM](https://github.com/rommapp/romm) uses rom-converto to convert a library to one format per platform, convert single downloads on request, and read title IDs during scans. See its [library conversion guide](https://docs.romm.app/latest/administration/library-conversion/).
- [Compressatorium](https://github.com/pacnpal/compressatorium) uses rom-converto for Xbox 360 ZAR, PSP PBP, and 3DS CIA and CCI conversions. See its [Xbox 360 ZAR notes](https://github.com/pacnpal/compressatorium#xbox-360-zar-support-iso--zar).

## Useful options

| Option | Use it to |
|---|---|
| `--dry-run` | Preview a conversion, rename, or playlist operation before running it |
| `-R`, `--recursive` | Process matching files in a folder and its subfolders |
| `--max-depth 1` | Limit a supported folder scan to the top level |
| `--output-dir ./converted` | Choose an output folder |
| `--on-conflict skip` | Keep existing outputs and skip those files |
| `-f`, `--force` | Overwrite existing outputs |
| `--delete-source --verify-after` | Remove each original only after its output passed a check |
| `--report run.json` | Save results as JSON, CSV, or HTML, based on the extension |
| `--config settings.toml`, `--preset fast` | Reuse defaults and named settings |
| `-h`, `--help` | Show options for the selected command |

Options vary by command. Check `rom-converto chd compress --help`, for example. Dry runs can still read inputs, contact services, and write requested logs or reports; see [CLI behavior](docs/cli.md).

## Documentation

| Guide | Contents |
|---|---|
| [CLI reference](docs/cli.md) | Every command and option, output paths, batch behavior, reports |
| [Formats](docs/formats.md) | Supported inputs, outputs, verification, recommended formats per console |
| [Configuration](docs/configuration.md) | Config files and presets |
| [Key files](docs/keys.md) | Key file names, formats, search order, disc key lists |
| [Desktop app](docs/gui.md) | Queues, inspection, settings, updates |
| [Development](docs/development.md) | Build, test, workspace layout, benchmarks |
| [C API](docs/ffi.md) | Embed the library in another application |

## Development

Build the CLI with a current stable Rust toolchain:

```sh
cargo build --release -p rom-converto-cli
```

The binary is `target/release/rom-converto` (`rom-converto.exe` on Windows). Desktop development also uses Node.js 22 and pnpm. See [development setup](docs/development.md) for platform dependencies and checks.

### Built with

- **Rust** for conversion logic, a **Clap** CLI, and **Tokio** for asynchronous work.
- **Tauri 2**, **Nuxt 4 / Vue**, **TypeScript**, **Tailwind CSS**, and **Pinia** for the desktop app.
- **RustCrypto** crates for encryption and hashing; **Zstandard**, **LZMA**, **zlib**, and other codecs for format-specific compression.
- A shared Rust library used by the CLI, desktop app, and C API.

### Benchmarks

See results for [3DS](benchmark/3DS.md), [GameCube](benchmark/GameCube.md), [Wii](benchmark/Wii.md), [Switch](benchmark/Switch.md), and [CHD](benchmark/CHD.md). [Development](docs/development.md) covers how to reproduce them.

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) for how to report bugs, request formats, and submit changes; the full code rules are in [AGENTS.md](AGENTS.md). Use [Conventional Commits](https://www.conventionalcommits.org/) for commit subjects and PR titles; releases and the changelog are generated from them.

## License

[MIT](LICENSE).

## Acknowledgments

The original 3DS work builds on these projects and resources:

- [Makerom/Ctrtool](https://github.com/3DSGuy/Project_CTR)
- [Cia-Unix](https://github.com/shijimasoft/cia-unix)
- [ctrdecrypt](https://github.com/shijimasoft/ctrdecrypt)
- [make_cdn_cia](https://github.com/llakssz/make_cdn_cia)
- [TikGenerator](https://github.com/matiffeder/TikGenerator)
- [3DSBrew](https://www.3dbrew.org/wiki/Main_Page)
- [decrypt.py](https://gist.github.com/melvincabatuan/3675deef7c58ce13b28236e61917e577)
