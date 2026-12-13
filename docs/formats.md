# Formats

rom-converto converts selected ROM and disc-image formats and inspects a wider set of files with `info`. Use `rom-converto capabilities` for the exact operations and `info` extensions in the installed build.

Each console page lists the commands, tasks and format details for its console. See [Format notes](#format-notes) for where each format is covered.

## Recommended formats

Choose a format for the emulator or loader you use. These recommendations cover
rom-converto's compression and disc-conversion targets. Every row and link was checked again on December 7, 2026.

| Console / media | Recommended format | Target and limits |
|---|---|---|
| Nintendo 3DS | `.bcci` bundle of Z3DS members | [Azahar 2127.0+](https://github.com/azahar-emu/azahar/releases/tag/2127.0) loads the game, update, and DLC from one compressed file, also in its libretro core. A plain `.zcci` ([Azahar 2123+](https://github.com/azahar-emu/azahar/releases/tag/2123)) suits a game without extra titles. Decrypted ROMs only; a real 3DS needs the CIA or `.3ds`. |
| GameCube / Wii | RVZ | [Dolphin](https://github.com/dolphin-emu/dolphin/blob/master/Readme.md) loads RVZ. On a real Wii, [Nintendont](https://github.com/FIX94/Nintendont/blob/master/README.md) needs ISO for GameCube and [USB Loader GX](https://github.com/wiidev/usbloadergx/blob/enhanced/source/usbloader/wbfs/wbfs_fat.cpp) needs WBFS or ISO for Wii. |
| Wii U | WUA | [Cemu](https://github.com/cemu-project/Cemu/blob/main/src/Cafe/TitleList/TitleList.cpp) loads WUA with the base game, updates, and DLC in one file. |
| Switch | NSP / XCI; `.nx` or `.nup` for Lichii and Orchid | [Eden](https://github.com/eden-emulator/mirror/blob/master/src/core/loader/loader.cpp) loads NSP/XCI, and NSZ/XCZ in current builds. [NxEmu](https://www.nxemu.com/) loads the DNSP/DXCI from `nx decrypt` or `nx rebuild`. [Lichii](https://github.com/zortos293/Lichii/blob/nx2/src/core/loader/loader.cpp) and [Orchid](https://github.com/MythosOfs/Orchid/blob/main/src/core/loader/loader.cpp) load `.nx` and `.nup`; [Eglantine](https://github.com/Eglantine-Community/Eglantine/blob/nx2/src/core/loader/loader.cpp) loads `.nup`. |
| Switch 2 | `.nx` or `.nup` | [Lichii](https://github.com/zortos293/Lichii/blob/nx2/src/core/loader/loader.cpp) and [Orchid](https://github.com/MythosOfs/Orchid/blob/main/src/core/loader/loader.cpp) load `.nx` and `.nup`; [Eglantine](https://github.com/Eglantine-Community/Eglantine/blob/nx2/src/core/loader/loader.cpp) loads `.nup`. Decrypted dumps only. |
| PlayStation | CHD | [DuckStation](https://github.com/stenzek/duckstation/blob/master/README.md) loads CHD. For LibCrypt games, keep the `.sbi` file next to the CHD ([details](https://github.com/stenzek/duckstation/blob/master/README.md#libcrypt-protection-and-sbi-files)). |
| PlayStation 2 | CHD for emulation; ZSO for hardware | [PCSX2](https://github.com/PCSX2/pcsx2/blob/master/pcsx2/VMManager.cpp) loads CHD and ZSO. [Open PS2 Loader](https://github.com/ps2homebrew/Open-PS2-Loader/blob/master/README.md) loads ZSO in its `latest` build; its v1.1.0 stable release needs ISO. |
| PSP | CSO | [PPSSPP](https://www.ppsspp.org/docs/getting-started/dumping-games/) and custom firmware on a real PSP load CSO. PPSSPP 1.17+ also loads DVD-mode CHD. |
| Saturn | CHD | [Beetle Saturn](https://docs.libretro.com/library/beetle_saturn/) loads CHD. Convert from the CUE sheet to keep the track layout. |
| Dreamcast | CHD | [Flycast](https://github.com/flyinghead/flycast/blob/master/core/imgread/chd.cpp) loads GD-ROM CHDs. Convert from the `.gdi` set or the [Redump](http://redump.org/) `.cue` and keep it; extracting gives back a new CUE sheet, not the original set. |
| Xbox | XISO (`.iso`) | [xemu](https://github.com/xemu-project/xemu-website/blob/master/docs/docs/disc-images.md) needs the game partition, not a full [Redump](http://redump.org/) ISO. XISO trims the image but does not compress it. |
| Xbox 360 | ZAR | [Xenia Canary](https://github.com/xenia-canary/xenia-canary/blob/canary_experimental/src/xenia/emulator.cc) loads ZAR; upstream Xenia does not. |
| LaserDisc | CHD | [MAME](https://docs.mamedev.org/tools/chdman.html) loads LaserDisc CHDs made from a supported AVI. |

PS3 ISOs compress to CHD, but no [RPCS3](https://rpcs3.net/) release loads CHD yet ([PR 19459](https://github.com/RPCS3/rpcs3/pull/19459)). So `organize` and the app's best-format conversion keep PS3 games as decrypted ISOs. DS and Vita operations do not produce compressed formats.

## Conversion formats

Each console links to its page.

| Family | Input | Output | Main operations |
|---|---|---|---|
| [Nintendo 3DS](consoles/3ds-ds.md) (`ctr`) | `.cia`, `.3ds`/`.cci`, `.cxi`, `.3dsx`; CDN content folder or single-title archive; Azahar bundles `.bcia`, `.bcci`, `.bcxi` | Z3DS: `.zcia`, `.zcci`, `.zcxi`, `.z3dsx`; encrypted/decrypted ROMs; CIA/CCI; Azahar bundles `.bcia`, `.bcci`, `.bcxi` | compress, decompress, encrypt, decrypt, CIA/CCI conversion, CDN to CIA, bundle/unbundle |
| [GameCube](consoles/gamecube-wii.md) (`dol`) | `.iso`, `.gcm`, `.rvz`, `.gcz`, `.nkit.iso`, `.nkit.gcz` | `.iso`, `.gcz`, `.rvz` | convert, compress, migrate, decompress |
| [Wii](consoles/gamecube-wii.md) (`rvl`) | `.iso`, `.wbfs`, `.rvz`, `.gcz`, `.wia`, `.nkit.iso`, `.nkit.gcz`; CDN content folder or single-title archive | `.iso`, `.wbfs`, `.gcz`, `.wia`, `.rvz`; `.wad` | convert, compress, migrate, decompress, CDN to WAD |
| [Wii U](consoles/wii-u.md) (`wup`) | NUS or loadiine title directory, `.wud`, `.wux`; CDN content folder or single-title archive | `.wua`; `.wux` or `.wud` | compress, to-wux, to-wud, decrypt NUS to loadiine, CDN to WUA |
| [Switch](consoles/switch.md) (`nx`) | `.nsp`, `.xci`, `.nsz`, `.xcz`, `.dnsp`, `.dxci`, RAW dump folders, `.nup`, `.nx`; firmware folder or `.zip` | `.nsz`, `.xcz`, merged NSP/XCI, per-title NSPs, `.dnsp`/`.dxci`, firmware `.dnsp`, `.nup`, `.nx`, RAW dump folders | compress, decompress, decrypt, decrypt firmware, merge, split, extract, pack, unpack, rebuild |
| [Switch 2](consoles/switch.md) (`nx2`) | RAW dump folders, `.nup`, `.nx` | `.nup`, `.nx`, RAW dump folders | pack, unpack, verify, info |
| [CHD](consoles/cd-dvd.md) (`chd`) | `.cue` with tracks, Dreamcast `.gdi` sets, suitable `.iso` (including decrypted PS3), LaserDisc `.avi`, or legacy CHD v1 to v4 | CHD v5 | compress, migrate, extract, convert DVD CHD to CSO/ZSO |
| [CSO](consoles/playstation.md) (`cso`) | `.iso` | `.cso` or `.zso` | compress, decompress, convert to CHD |
| [CUE](consoles/cd-dvd.md) (`cue`) | Multi-file `.cue`/`.bin` | single `.cue`/`.bin`, `.iso`, CSO/ZSO | merge, to-iso, to-cso |
| [Original Xbox](consoles/xbox.md) (`xbox`) | Full XDVDFS `.iso` or extracted game directory | `.xiso` | convert, extract |
| [Xbox 360](consoles/xbox.md) (`xenon`) | XDVDFS `.iso`; extracted game directories for ZAR only | `.zar` or GoD install tree | compress, extract, convert |
| [PlayStation 3](consoles/playstation.md) (`ps3`) | Encrypted disc `.iso`; decrypted disc `.iso` for CHD | Plain `.iso`; DVD-mode `.chd` | decrypt; `chd compress` |
| [Nintendo DS](consoles/3ds-ds.md) (`ntr`) | `.nds`, `.dsi` | Same extension | encrypt or decrypt the secure area |
| [PSP](consoles/playstation.md) (`psp`) | `EBOOT.PBP` or PSN `.pkg` | extracted files or `.iso` | extract, to-iso |
| [PS1 to PSP](consoles/playstation.md) (`psx`) | `.cue` with raw 2352-byte sectors, CD-mode `.chd`, or an `.m3u` of either | `EBOOT.PBP` game folders, or one `.pbp` | to-pbp |
| [PS Vita](consoles/playstation.md) (`vita`) | `.pkg` | extracted files | extract |
| [ROM patches](library-tools.md) (`patch`) | A plain ROM file plus a `.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, `.vcdiff`, `.xd3`, `.xdelta`, or `.xdelta3` patch | Patched copy of the ROM | apply; also `organize --patch` |

Notes on the table:

- `.dax` is a legacy, decode-only input for CSO commands. It cannot be created.
- CHD extraction recreates a `.cue` plus one `.bin` per track for CD media, and an `.iso` for DVD media. That is why its reverse operation is named `extract`.
- CUE to ISO, CSO, or ZSO keeps 2048 bytes per sector. Mode 2 Form 2 sectors (PlayStation XA audio and video) hold 2324 bytes, so the rest is cut and those streams break. Keep the `.cue`/`.bin`, or compress a 2352-byte image to CHD, to keep them.
- BPS and UPS patches check the source CRC32 before writing, `.rup` checks the MD5, and APS and PPF 2.0 check the source size. IPS has no source check.

## Inspection support

`rom-converto info` reads metadata from every conversion format above, plus:

- PS1, PS2, PSP, and PS3 discs, also inside CHD and CSO
- PKG files for PSP, PS3, PS Vita, PS4, and PS5; Vita VPK; PSP EBOOT.PBP
- Switch firmware folders, firmware `.zip`, and firmware `.dnsp`
- Cartridge ROMs for NES, FDS, SNES, Nintendo 64, Game Boy, Game Boy Color, Game Boy Advance, Virtual Boy, Mega Drive/Genesis, 32X, Master System, Game Gear, WonderSwan, Neo Geo Pocket, Lynx, and Atari 7800

PS4 and PS5 packages are inspect-only (see [PS4 and PS5 PKG files](#ps4-and-ps5-pkg-files)). Shared extensions (`.iso`, `.rvz`, `.gcz`, `.wia`, `.cue`, `.ngc`) are told apart by file content. An extension alone is not proof that a file is a valid image.

### PS4 and PS5 PKG files

PS4 and PS5 `.pkg` files are inspect-only. `info` reads the header, entry table, `param.sfo` or `param.json`, and the icon and background art (`display.icon` and `display.background`, see [JSON output](library-tools.md#json-output)). None of these is encrypted, so no keys are needed. Extraction is not offered, because the file system inside these packages is encrypted with per-package keys the tool does not embed.

## Large files and memory

Payload memory does not grow with file size. Every operation reads and writes in fixed-size blocks, and index tables take a few bytes per block. See [Memory and large files](technical.md#memory-and-large-files) for the exact limits.

## Format notes

Format-specific notes live on the console pages, under "Format notes".

| Format | Page |
|---|---|
| CHD | [CD and DVD games](consoles/cd-dvd.md#format-notes). PS3 CHD rules are on the [PlayStation page](consoles/playstation.md#format-notes). |
| CSO and ZSO | [PlayStation](consoles/playstation.md#format-notes) |
| PS1 EBOOT | [PS1 EBOOTs for the PSP](consoles/playstation.md#ps1-eboots-for-the-psp) |
| RVZ, GCZ, WIA, NKit | [GameCube and Wii](consoles/gamecube-wii.md#format-notes) |
| WUA and WUX | [Wii U](consoles/wii-u.md#format-notes) |
| Z3DS and bundle ROMs | [Nintendo 3DS and DS](consoles/3ds-ds.md#format-notes) |
| NSZ, XCZ, NUP and NX | [Switch](consoles/switch.md#format-notes) |
| XISO, ZAR, GoD | [Xbox](consoles/xbox.md#format-notes) |

The `organize` command picks the recommended formats for you. See [organize](organize.md).
