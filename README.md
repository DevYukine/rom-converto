# rom-converto

[![Tests](https://github.com/DevYukine/rom-converto/actions/workflows/tests.yml/badge.svg)](https://github.com/DevYukine/rom-converto/actions/workflows/tests.yml)
[![Latest release](https://img.shields.io/github/v/release/DevYukine/rom-converto)](https://github.com/DevYukine/rom-converto/releases/latest)
[![Sponsor](https://img.shields.io/badge/Sponsor-DevYukine-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/DevYukine)

Convert, compress, decrypt, and verify ROMs and disc images. Available as a command line tool and desktop app for Windows, macOS, and Linux.

[Download](https://github.com/DevYukine/rom-converto/releases/latest) · [Quick start](#quick-start) · [CLI reference](docs/cli.md) · [Desktop app](docs/gui.md)

## Supported consoles and formats

| Console or media | Main operations |
|---|---|
| Nintendo DS | Encrypt and decrypt NDS ROMs |
| Nintendo 3DS | Encrypt, decrypt, and convert CIA/CCI; compress decrypted ROMs to Z3DS; build CIA from CDN content; bundle a game with its updates and DLC for Azahar |
| GameCube | Convert ISO/GCM, RVZ, GCZ, and NKit to ISO, GCZ, or RVZ; decompress supported containers to ISO |
| Wii | Convert ISO, WBFS, RVZ, GCZ, WIA, and NKit to ISO, WBFS, GCZ, WIA, or RVZ; decompress supported containers |
| Wii U | Pack NUS, loadiine, WUD, or WUX into WUA; convert WUD to WUX and back; decrypt NUS to a game folder |
| Nintendo Switch | Compress NSP/XCI to NSZ/XCZ and decompress them; merge or split uncompressed NSP/XCI; decrypt NSP/XCI and firmware dumps for NxEmu; pack NSP/NSZ/XCI/XCZ or RAW dumps into NUP or NX, and unpack or rebuild them |
| Nintendo Switch 2 | Pack RAW dumps into NUP or NX; convert between them; unpack to a RAW folder |
| CD / DVD | Compress CUE/BIN, GDI, or ISO to CHD; migrate CHD v1 to v4 into v5; extract CHD; merge CUE/BIN tracks |
| LaserDisc | Compress AVI to CHD |
| PSP / PS2 | Compress ISO to CSO/ZSO; decompress CSO/ZSO/DAX; convert between these and CHD |
| PSP | Extract EBOOT.PBP and PKG; convert supported packages to ISO |
| PS1 on PSP | Convert CUE/BIN, CHD, or M3U to an EBOOT.PBP for custom firmware |
| PS Vita | Extract PKG files |
| Xbox | Convert a disc image or game folder to XISO; extract disc files |
| Xbox 360 | Pack a disc image or game folder into ZAR; convert a disc ISO to GoD; extract ZAR files |
| PlayStation 3 | Decrypt disc ISOs; compress decrypted ISOs to CHD |

`info` also inspects PSP, PS Vita, PS3, PS4, and PS5 packages, and classic cartridge ROMs. Inspection support does not imply conversion support. See [formats and compatibility](docs/formats.md) for extensions, limits, and emulator guidance.

`organize` sorts a whole library folder into per-console folders and converts each
file to the best archival format for its console, with release-tag filtering,
one release per game, letter folders, per-game multi-disc folders (`--multi-disc-dirs`),
TorrentZip zips or 7z, tar, and tar.gz archives, header removal, patching, and output cleaning. See [CLI reference](docs/cli.md#organize).

**Preview first:** add `--dry-run` to a conversion to see planned outputs. Use `-R` (`--recursive`) on commands that support folder scans.

## Install

Download the CLI or desktop app for your system from [Releases](https://github.com/DevYukine/rom-converto/releases/latest). CLI releases are standalone binaries. Rename yours to `rom-converto` (`rom-converto.exe` on Windows) and add its folder to your `PATH`. On Linux and macOS, run `chmod +x rom-converto` first.

```sh
rom-converto --version
rom-converto --help
```

Some conversions need key files, and every one takes a flag to name its file. See [Key files](docs/keys.md).

## Quick start

Compress one GameCube image, or preview a whole folder:

```sh
rom-converto dol compress game.iso
rom-converto dol compress -R ./games --output-dir ./rvz --dry-run
```

Run the batch after reviewing the preview:

```sh
rom-converto dol compress -R ./games --output-dir ./rvz
```

Other common tasks:

```sh
# Restore an RVZ to ISO
rom-converto dol decompress game.rvz

# Convert a Wii GCZ to WIA
rom-converto rvl convert game.gcz --format wia

# Decrypt a 3DS ROM
rom-converto ctr decrypt game.cia

# Compress a Switch game
rom-converto nx compress game.nsp --keys prod.keys

# Pack a Switch game into NX
rom-converto nx pack game.nsp --format nx --keys prod.keys

# Inspect a file
rom-converto info game.iso

# Apply a patch to a ROM
rom-converto patch apply game.sfc hack.ips

# Hash a folder and save the results
rom-converto hash -R ./games --report hashes.csv

# Sort a library into per-console folders
rom-converto organize ./library --output-dir ./sorted --dry-run

# Keep one release per game, in letter folders, cleaning stale output
rom-converto organize ./library --output-dir ./sorted --dat --single --prefer-region USA,EUR,JPN --dir-letter --clean
```

Most conversions derive the output name from the input. Use an explicit output path or `--output-dir` where supported.

### Useful options

| Option | Use it to |
|---|---|
| `--dry-run` | Preview a conversion, rename, or playlist operation before running it |
| `-R`, `--recursive` | Process matching files in a folder and its subfolders |
| `--max-depth 1` | Limit a supported folder scan to the top level |
| `--output-dir ./converted` | Choose an output folder |
| `--on-conflict skip` | Keep existing outputs and skip those files |
| `-f`, `--force` | Overwrite existing outputs |
| `--report run.json` | Save results as JSON, CSV, or HTML, based on the extension |
| `--config settings.toml`, `--preset fast` | Reuse defaults and named settings |
| `-h`, `--help` | Show options for the selected command |

Options vary by command. Check `rom-converto dol compress --help`, for example. Dry runs can still read inputs, contact services, and write requested logs or reports; see [CLI behavior](docs/cli.md).

## Documentation

| Guide | Contents |
|---|---|
| [CLI reference](docs/cli.md) | Every command and option, output paths, batch behavior, reports |
| [Formats](docs/formats.md) | Supported inputs, outputs, verification, compatibility |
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
