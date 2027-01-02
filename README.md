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
| Linux | AppImage [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-x64.AppImage) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-arm64.AppImage) | [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-x64) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm64) |

The desktop app updates itself, and the CLI updates with `rom-converto self-update`. [Install](docs/install.md) has the deb, musl, ARMv7, and FreeBSD builds, checksums, and how to put the CLI on your `PATH`. Some conversions need [key files](docs/keys.md).

### Package managers

A package manager installs rom-converto and keeps it up to date.

**[Homebrew](https://brew.sh)** on macOS and Linux:

```sh
brew tap devyukine/tap && brew trust devyukine/tap   # once
brew install devyukine/tap/rom-converto              # command line
brew install --cask devyukine/tap/rom-converto-gui   # desktop app (macOS)
```

**[Scoop](https://scoop.sh)** on Windows:

```powershell
scoop bucket add devyukine https://github.com/DevYukine/packages   # once
scoop install devyukine/rom-converto                               # command line
scoop install devyukine/rom-converto-gui                           # desktop app
```

**[Flatpak](https://flatpak.org)** on Linux, desktop app only:

```sh
flatpak install --user https://devyukine.github.io/packages/rom-converto.flatpakref
```

Update with `brew upgrade`, `scoop update *`, or `flatpak update`. See [Package managers](docs/install.md#package-managers) for details.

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
| [Convert PS1, Saturn, or Sega CD BIN/CUE to CHD](docs/consoles/cd-dvd.md#convert-bincue-to-chd) | `rom-converto chd compress game.cue` |
| [Convert a PS2 ISO to CHD](docs/consoles/cd-dvd.md#convert-a-ps2-iso-to-chd) | `rom-converto chd compress game.iso` |
| [Convert a Dreamcast GDI to CHD](docs/consoles/cd-dvd.md#convert-a-dreamcast-gdi-to-chd) | `rom-converto chd compress game.gdi` |
| [Convert a GameCube ISO to RVZ](docs/consoles/gamecube-wii.md#compress-a-gamecube-iso-to-rvz) | `rom-converto dol compress game.iso` |
| [Convert a Wii ISO or WBFS to RVZ](docs/consoles/gamecube-wii.md#compress-a-wii-iso-or-wbfs-to-rvz) | `rom-converto rvl compress game.wbfs` |
| [Turn an RVZ back into an ISO](docs/consoles/gamecube-wii.md#restore-an-rvz-to-iso) | `rom-converto dol decompress game.rvz` |
| [Compress a Switch NSP to NSZ](docs/consoles/switch.md#compress-nsp-or-xci-to-nsz-or-xcz) | `rom-converto nx compress game.nsp --keys prod.keys` |
| [Decrypt a 3DS CIA or .3ds ROM](docs/consoles/3ds-ds.md#decrypt-a-cia-3ds-or-cci) | `rom-converto ctr decrypt game.cia` |
| [Compress a 3DS ROM to Z3DS for Azahar](docs/consoles/3ds-ds.md#compress-a-3ds-rom-to-z3ds) | `rom-converto ctr compress --decrypt game.3ds` |
| [Convert a GBA ROM to a 3DS CIA](docs/consoles/3ds-ds.md#convert-a-gba-rom-to-a-3ds-cia) | `rom-converto ctr gba-to-cia game.gba` |
| [Pack a Wii U game and its update into WUA](docs/consoles/wii-u.md#pack-a-game-with-its-update-and-dlc-into-wua) | `rom-converto wup compress ./game ./update -o game.wua` |
| [Compress a PSP ISO to CSO](docs/consoles/playstation.md#compress-an-iso-to-cso-or-zso) | `rom-converto cso compress game.iso` |
| [Pack an Xbox 360 ISO into ZAR](docs/consoles/xbox.md#convert-an-xbox-360-iso-or-folder-to-zar) | `rom-converto xenon compress game.iso` |
| [Pack an Xbox One or Series X\|S dump into X1Z](docs/consoles/xbox.md#pack-an-xbox-one-or-series-xs-dump-folder-into-x1z) | `rom-converto x1z compress ./gamedump` |
| [Apply an IPS, BPS, or xdelta patch](docs/library-tools.md#apply-an-ips-bps-ups-or-xdelta-patch) | `rom-converto patch apply game.sfc hack.bps` |

Not sure which format to pick? [Recommended formats](docs/formats.md#recommended-formats) names the best one per console for [DuckStation](https://www.duckstation.org/), [PCSX2](https://pcsx2.net/), [Dolphin](https://dolphin-emu.org/), [Cemu](https://cemu.info/), [Azahar](https://azahar-emu.org/), [PPSSPP](https://www.ppsspp.org/), [Flycast](https://github.com/flyinghead/flycast), [xemu](https://xemu.app/), [Xenia Canary](https://github.com/xenia-canary/xenia-canary), and [Mezcal](https://mezcal-emu.org).

## Supported consoles and formats

| Console | What rom-converto does |
|---|---|
| [PS1, PS2, Saturn, Sega CD, Dreamcast](docs/consoles/cd-dvd.md) | CUE/BIN, GDI, and ISO to CHD; CHD back to CUE/BIN or ISO; merge multi-track CUE/BIN |
| [GameCube and Wii](docs/consoles/gamecube-wii.md) | ISO, WBFS, GCZ, WIA, and NKit to RVZ, or back to ISO; Wii CDN content to WAD |
| [Wii U](docs/consoles/wii-u.md) | NUS, loadiine, WUD, and WUX to WUA; WUD to WUX and back |
| [Nintendo 3DS and DS](docs/consoles/3ds-ds.md) | Decrypt and encrypt CIA, CCI, and NDS; compress to Z3DS; bundles for Azahar; CDN to CIA; GBA ROMs to CIA |
| [Nintendo Switch](docs/consoles/switch.md) | NSP and XCI to NSZ and XCZ and back; merge, split, and decrypt; NUP and NX |
| [Nintendo Switch 2](docs/consoles/switch.md#pack-a-switch-2-raw-dump-to-nup-or-nx-switch-2) | RAW dumps to NUP and NX, and back |
| [PSP, PS1 on PSP, PS3, PS4, PS5, PS Vita](docs/consoles/playstation.md) | ISO to CSO and ZSO; PS1 games to EBOOT.PBP; decrypt PS3 ISOs and compress them to CHD; PS3 game folder to ZAR and back; extract PKG; PS4 PKG or folder to ZAR, and ZAR to folder; PS5 game folder to ZAR and back |
| [Xbox, Xbox 360, Xbox One, Series X\|S](docs/consoles/xbox.md) | Disc images to XISO; Xbox 360 ZAR and GoD; Xbox One and Series X\|S dumps to X1Z |
| LaserDisc | AVI to CHD |
| [Any ROM](docs/library-tools.md) | IPS, BPS, UPS, and xdelta patches; trim and untrim GBA and DS ROMs; hashes; identify and rename against a DAT |

`info` also inspects PS5 packages, game folders and ZAR files, and classic cartridge ROMs. See [Formats](docs/formats.md) for every input, output, and limit.

## Organize a ROM library

`organize` sorts a messy library into per-console folders and converts each game to the best format for its console, such as CHD for PS1 and PS2, RVZ for GameCube and Wii, and NSZ for Switch. It can rename files against a DAT, keep one release per game, write multi-disc playlists, and lay out folders for [Batocera](https://batocera.org/), [RetroDECK](https://retrodeck.net/), [ROCKNIX](https://rocknix.org/), [ES-DE](https://es-de.org/), [MinUI](https://github.com/shauninman/MinUI), [Onion](https://github.com/OnionUI/Onion), [MiSTer](https://github.com/MiSTer-devel/Main_MiSTer), [Analogue Pocket](https://www.analogue.co/pocket), and [RomM](https://github.com/rommapp/romm).

```sh
# Preview the sorted library
rom-converto organize ./library --output-dir ./sorted --dry-run

# File every game where Batocera expects it
rom-converto organize ./library --output-dir /userdata/roms --output-template "{batocera}/{basename}.{ext}"
```

The desktop app has the same options on its **Organize** page. See [Organize a ROM library](docs/organize.md) for common tasks, and the [organize reference](docs/organize-reference.md) for every option.

## Used by

- [RomM](https://github.com/rommapp/romm) uses rom-converto to convert a library to one format per platform, convert single downloads on request, and read title IDs during scans. See its [library conversion guide](https://docs.romm.app/latest/administration/library-conversion/).
- [Compressatorium](https://github.com/pacnpal/compressatorium) uses rom-converto for Xbox 360 ZAR, PSP PBP, and 3DS CIA and CCI conversions. See its [Xbox 360 ZAR notes](https://github.com/pacnpal/compressatorium#xbox-360-zar-support-iso--zar).

## Useful options

| Option | Use it to |
|---|---|
| `--dry-run` | Preview what would be written |
| `-R`, `--recursive` | Process a folder and its subfolders |
| `--output-dir ./converted` | Write outputs to a separate folder |
| `--on-conflict skip` | Keep existing outputs and skip those files |
| `--delete-source --verify-after` | Remove each original only after its output passed a check |

Every command lists its options with `--help`. [Batch conversion](docs/batch-conversion.md) covers folders, reports, and safe deletion.

## Documentation

| Guide | Contents |
|---|---|
| [Docs index](docs/README.md) | Every guide, by console and by task |
| [Install](docs/install.md) | All builds, `PATH` setup, updates, checksums |
| [CLI reference](docs/cli.md) | Which command to use, global flags, shared options |
| [Formats](docs/formats.md) | Supported formats, recommended format per console |
| [Key files](docs/keys.md) | Which keys you need and where to put them |
| [Desktop app](docs/gui.md) | Queue, settings, updates |
| [Configuration](docs/configuration.md) | Config files and presets |
| [C API](docs/ffi.md) | Embed the library in another application |
| [Benchmarks](benchmark/README.md) | Speed and size against the reference tools |

## Development

Build the CLI with a current stable Rust toolchain:

```sh
cargo build --release -p rom-converto-cli
```

Desktop app development also uses Node.js 22 and pnpm. See [Development](docs/development.md) for platform dependencies and checks.

### Built with

- **Rust**, **Clap**, and **Tokio** for the converter, the CLI, and the C API.
- **Tauri 2**, **Nuxt 4**, **Vue**, and **Tailwind CSS** for the desktop app.
- **RustCrypto**, **Zstandard**, **LZMA**, and **zlib** for encryption and compression.

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) before you start. Commit subjects follow [Conventional Commits](https://www.conventionalcommits.org/), which drive releases and the changelog.

## License

[MIT](LICENSE).

## Acknowledgments

The original 3DS work builds on [Makerom/Ctrtool](https://github.com/3DSGuy/Project_CTR), [Cia-Unix](https://github.com/shijimasoft/cia-unix), [ctrdecrypt](https://github.com/shijimasoft/ctrdecrypt), [make_cdn_cia](https://github.com/llakssz/make_cdn_cia), [TikGenerator](https://github.com/matiffeder/TikGenerator), [gba-to-3ds-cia](https://github.com/lxwiq/gba-to-3ds-cia), [bannertool](https://github.com/diasurgical/bannertool), [3DSBrew](https://www.3dbrew.org/wiki/Main_Page), and [decrypt.py](https://gist.github.com/melvincabatuan/3675deef7c58ce13b28236e61917e577).
