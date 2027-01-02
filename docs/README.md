# rom-converto documentation

rom-converto converts, compresses, decrypts, and organizes ROMs and disc images with a desktop app and a command line tool. The [README](../README.md) has the downloads and a quick start. This page lists every guide.

## Start here

| I want to | Read |
|---|---|
| Install the desktop app or the CLI | [Install](install.md) |
| Convert a whole folder safely | [Convert whole folders safely](batch-conversion.md) |
| Sort a messy library into per-console folders | [Organize a ROM library](organize.md) |
| Pick the best format for my emulator | [Recommended formats](formats.md#recommended-formats) |
| Find out which key files I need | [Key files](keys.md#what-you-need) |

## By console

Each console page has the same parts: common tasks with commands, the desktop app pages, format notes, and the full command reference.

| Console | Formats | Guide |
|---|---|---|
| PS1, PS2, Saturn, Sega CD, Dreamcast, LaserDisc | CHD, BIN/CUE, GDI, ISO | [CD and DVD games to CHD](consoles/cd-dvd.md) |
| PSP, PS1 on PSP, PS3, PS4, PS5, PS Vita | CSO, ZSO, EBOOT.PBP, PKG, ZAR | [PlayStation](consoles/playstation.md) |
| GameCube and Wii | RVZ, ISO, WBFS, GCZ, WIA, NKit, WAD | [GameCube and Wii](consoles/gamecube-wii.md) |
| Wii U | WUA, WUD, WUX, NUS, loadiine | [Wii U](consoles/wii-u.md) |
| Nintendo 3DS and DS | CIA, CCI, Z3DS, bundles, NDS, GBA to CIA | [Nintendo 3DS and DS](consoles/3ds-ds.md) |
| Nintendo Switch and Switch 2 | NSP, XCI, NSZ, XCZ, NUP, NX | [Nintendo Switch and Switch 2](consoles/switch.md) |
| Xbox, Xbox 360, Xbox One, Series X\|S | XISO, ZAR, GoD, X1Z | [Xbox consoles](consoles/xbox.md) |
| Any ROM | IPS, BPS, UPS, xdelta, GBA and DS trimming, hashes, DAT, `.m3u` | [Patch, trim, hash, verify and rename ROMs](library-tools.md) |

## Reference

| Page | Contents |
|---|---|
| [CLI reference](cli.md) | Which command to use, global flags, and behavior most commands share: conflicts, dry runs, archives, output templates, reports, cancellation |
| [Organize](organize-reference.md) | Every `organize` flag with its exact rules, and the organize template tokens |
| [Formats](formats.md) | Recommended formats, every supported conversion, inspection support |
| [Desktop app](gui.md) | The queue, every page, safety controls, settings, CLI-only features |
| [Key files](keys.md) | What you need, search order, file formats, disc keys, builds without embedded keys |
| [Configuration](configuration.md) | The config file and presets |
| [Technical details](technical.md) | Exact rules for archives, source deletion, and memory and size limits |
| [C API](ffi.md) | Embed the library in another application |

## For contributors

| Page | Contents |
|---|---|
| [Contributing](../CONTRIBUTING.md) | Report bugs, request formats, submit changes |
| [Development](development.md) | Build, test, and release |
| [Benchmarks](../benchmark/README.md) | Speed and size against the reference tools |
| [AGENTS.md](../AGENTS.md) | Code and documentation rules |
