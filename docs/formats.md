# Formats

rom-converto converts selected ROM and disc-image formats and inspects a wider set of files with `info`. Use `rom-converto capabilities` for the exact operations and `info` extensions in the installed build.

Each console page lists the commands, tasks and format details for its console. See [Format notes](#format-notes) for where each format is covered.

## Recommended formats

Choose a format for the emulator or loader you use. These recommendations cover
rom-converto's compression and disc-conversion targets. Every row and link was checked again on December 7, 2026. The X1Z row was added and checked on December 25, 2026, and the PlayStation 3 row on January 2, 2027.

| Console / media | Recommended format | Target and limits |
|---|---|---|
| Nintendo 3DS | `.bcci` bundle of Z3DS members | [Azahar 2127.0+](https://github.com/azahar-emu/azahar/releases/tag/2127.0) loads the game, update, and DLC from one compressed file, also in its libretro core. A plain `.zcci` ([Azahar 2123+](https://github.com/azahar-emu/azahar/releases/tag/2123)) suits a game without extra titles. Decrypted ROMs only; a real 3DS needs the CIA or `.3ds`. |
| GameCube / Wii | RVZ | [Dolphin](https://github.com/dolphin-emu/dolphin/blob/master/Readme.md) loads RVZ. On a real Wii, [Nintendont](https://github.com/FIX94/Nintendont/blob/master/README.md) needs ISO for GameCube and [USB Loader GX](https://github.com/wiidev/usbloadergx/blob/enhanced/source/usbloader/wbfs/wbfs_fat.cpp) needs WBFS or ISO for Wii. |
| Wii U | WUA | [Cemu](https://github.com/cemu-project/Cemu/blob/main/src/Cafe/TitleList/TitleList.cpp) loads WUA with the base game, updates, and DLC in one file. |
| Switch | NSP / XCI; `.nx` or `.nup` for Lichii and Orchid | [Eden](https://github.com/eden-emulator/mirror/blob/master/src/core/loader/loader.cpp) loads NSP/XCI, and NSZ/XCZ in current builds. [NxEmu](https://www.nxemu.com/) loads the DNSP/DXCI from `nx decrypt` or `nx rebuild`. [Lichii](https://github.com/zortos293/Lichii/blob/nx2/src/core/loader/loader.cpp) and [Orchid](https://github.com/MythosOfs/Orchid/blob/main/src/core/loader/loader.cpp) load `.nx` and `.nup`; [Eglantine](https://github.com/Eglantine-Community/Eglantine/blob/nx2/src/core/loader/loader.cpp) loads `.nup`. |
| Switch 2 | `.nx` or `.nup` | [Lichii](https://github.com/zortos293/Lichii/blob/nx2/src/core/loader/loader.cpp) and [Orchid](https://github.com/MythosOfs/Orchid/blob/main/src/core/loader/loader.cpp) load `.nx` and `.nup`; [Eglantine](https://github.com/Eglantine-Community/Eglantine/blob/nx2/src/core/loader/loader.cpp) loads `.nup`. Decrypted dumps only. |
| PlayStation | CHD | [DuckStation](https://github.com/stenzek/duckstation/blob/master/README.md) loads CHD. For LibCrypt games, keep the `.sbi` file next to the CHD ([details](https://github.com/stenzek/duckstation/blob/master/README.md#libcrypt-protection-and-sbi-files)). |
| PlayStation 2 | CHD for emulation; ZSO for hardware | [PCSX2](https://github.com/PCSX2/pcsx2/blob/master/pcsx2/VMManager.cpp) loads CHD and ZSO. [Open PS2 Loader](https://github.com/ps2homebrew/Open-PS2-Loader/blob/master/README.md) loads ZSO in its `latest` build; its v1.1.0 stable release needs ISO. |
| PlayStation 3 | CHD | [RPCS3](https://rpcs3.net/) 0.0.44-20801 and newer [loads CHD](https://github.com/RPCS3/rpcs3/blob/master/rpcs3/Loader/CHD.cpp). Decrypted discs only. `organize` and `chd compress --decrypt` decrypt an encrypted ISO with its disc key. |
| PSP | CSO | [PPSSPP](https://www.ppsspp.org/docs/getting-started/dumping-games/) and custom firmware on a real PSP load CSO. PPSSPP 1.17+ also loads DVD-mode CHD. |
| Saturn | CHD | [Beetle Saturn](https://docs.libretro.com/library/beetle_saturn/) loads CHD. Convert from the CUE sheet to keep the track layout. |
| Dreamcast | CHD | [Flycast](https://github.com/flyinghead/flycast/blob/master/core/imgread/chd.cpp) loads GD-ROM CHDs. Convert from the `.gdi` set or the [Redump](http://redump.org/) `.cue` and keep it; extracting gives back a new CUE sheet, not the original set. |
| Xbox | XISO (`.iso`) | [xemu](https://github.com/xemu-project/xemu-website/blob/master/docs/docs/disc-images.md) needs the game partition, not a full [Redump](http://redump.org/) ISO. XISO trims the image but does not compress it. |
| Xbox 360 | ZAR | [Xenia Canary](https://github.com/xenia-canary/xenia-canary/blob/canary_experimental/src/xenia/emulator.cc) loads ZAR; upstream Xenia does not. |
| Xbox One / Series X\|S | X1Z | [Mezcal](https://mezcal-emu.org) runs X1Z without unpacking it. Base games and DLC from decrypted dumps only. |
| PlayStation 5 | ZAR | [SharpEmu](https://github.com/sharpemu/sharpemu), with a [macOS build](https://github.com/sharpemu/sharpemu-mac), opens ZAR without unpacking it. SharpEmu is experimental. Decrypted game folders only. |
| LaserDisc | CHD | [MAME](https://docs.mamedev.org/tools/chdman.html) loads LaserDisc CHDs made from a supported AVI. |

PS3 game folders compress to ZAR, but no RPCS3 release loads ZAR yet ([PR 19437](https://github.com/RPCS3/rpcs3/pull/19437)). DS and Vita operations do not produce compressed formats.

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
| [Xbox One / Series X\|S](consoles/xbox.md) (`x1z`) | Decrypted dump folder of one base game or DLC | `.x1z` | compress, extract, verify, info |
| [PlayStation 3](consoles/playstation.md) (`ps3`) | Encrypted disc `.iso`; decrypted disc `.iso` for CHD; decrypted game folder or `.zar` | Plain `.iso`; DVD-mode `.chd`; `.zar`; game folder | decrypt; `chd compress`; compress; extract |
| [GBA to 3DS](consoles/3ds-ds.md#gba-titles) (`ctr`) | `.gba` | `.cia` that runs on a 3DS with custom firmware | gba-to-cia |
| [Nintendo DS](consoles/3ds-ds.md) (`ntr`) | `.nds`, `.dsi` | Same extension | encrypt or decrypt the secure area |
| [PSP](consoles/playstation.md) (`psp`) | `EBOOT.PBP` or PSN `.pkg` | extracted files or `.iso` | extract, to-iso |
| [PS1 to PSP](consoles/playstation.md) (`psx`) | `.cue` with raw 2352-byte sectors, CD-mode `.chd`, or an `.m3u` of either | `EBOOT.PBP` game folders, or one `.pbp` | to-pbp |
| [PS Vita](consoles/playstation.md) (`vita`) | `.pkg` | extracted files | extract |
| [PlayStation 4](consoles/playstation.md) (`ps4`) | Fake-signed `.pkg` or unpacked title folder; `.zar` | `.zar`; title folder | to-zar; extract |
| [PlayStation 5](consoles/playstation.md) (`ps5`) | Decrypted game folder; `.zar` | `.zar`; game folder | compress; extract |
| [GBA and DS trimming](library-tools.md#trim-and-untrim-commands) (`trim`, `untrim`) | `.gba`, `.nds`, `.dsi` | Same extension | trim, untrim |
| [ROM patches](library-tools.md) (`patch`) | A plain ROM file plus a `.aps`, `.bps`, `.ebp`, `.ips`, `.ips32`, `.ppf`, `.rup`, `.ups`, `.vcdiff`, `.xd3`, `.xdelta`, or `.xdelta3` patch | Patched copy of the ROM | apply; also `organize --patch` |

Notes on the table:

- `.dax` is a legacy, decode-only input for CSO commands. It cannot be created.
- CHD extraction recreates a `.cue` plus one `.bin` per track for CD media, and an `.iso` for DVD media. That is why its reverse operation is named `extract`.
- CUE to ISO, CSO, or ZSO keeps 2048 bytes per sector. Mode 2 Form 2 sectors (PlayStation XA audio and video) hold 2324 bytes, so the rest is cut and those streams break. Keep the `.cue`/`.bin`, or compress a 2352-byte image to CHD, to keep them.
- BPS and UPS patches check the source CRC32 before writing, `.rup` checks the MD5, and APS and PPF 2.0 check the source size. IPS has no source check.

## Inspection support

`rom-converto info` reads metadata from these files and folders.

| Family | Files and folders |
|---|---|
| Nintendo 3DS | `.cia`, `.3ds`, `.cci`, `.cxi`, `.ncch`, `.3dsx`; Z3DS `.zcia`, `.zcci`, `.zcxi`, `.z3dsx`; Azahar bundles `.bcia`, `.bcci`, `.bcxi`; CDN title folders |
| Nintendo DS | `.nds`, `.dsi` |
| GameCube | `.iso`, `.gcm`, `.rvz`, `.gcz`, `.wia`, `.nkit.iso`, `.nkit.gcz`; GameCube dumps named `.ngc` |
| Wii | `.iso`, `.wbfs` and its split parts `.wbf1` to `.wbf9`, `.rvz`, `.gcz`, `.wia`, `.nkit.iso`, `.nkit.gcz`; `.wad`; CDN title folders |
| Wii U | `.wud`, `.wux`, `.wua`; NUS or CDN title folders; loadiine title folders |
| Switch | `.nsp`, `.xci`, `.nsz`, `.xcz`, `.dnsp`, `.dxci`, `.nup`, `.nx`; RAW dump folders; firmware folders with the NCAs at the top level or in a subfolder one level down (the first such subfolder by name), firmware `.zip` and firmware `.dnsp` |
| Switch 2 | `.nup`, `.nx`; RAW dump folders |
| CHD and CSO | `.chd` of a CD, GD-ROM, DVD, LaserDisc, or hard disk; `.cso`, `.zso`, `.dax`. Both also read the PlayStation, Sega, or other ISO9660 disc inside |
| CD discs | `.cue` sheets and `.iso` images of any CD system, with the ISO9660 volume fields when the data track has them; Saturn, Sega CD, and Dreamcast `.cue` and `.iso`; Dreamcast `.gdi` sets |
| PlayStation | PS1, PS2, PSP, and PS3 `.iso`; PS1 and PS2 `.cue`; a PS3 game folder and a `.zar` of one; `EBOOT.PBP` and `.pbp`; PKG for PSP, PS3, PS Vita, PS4, and PS5; Vita `.vpk`; a game folder holding an `EBOOT.PBP`, a folder of such game folders as `psx to-pbp` writes them, read as its first game, a `psp extract` folder, a Vita or PS4 title folder holding `sce_sys/param.sfo`, a `.zar` of a PS4 one, and a PS5 game folder and a `.zar` of one |
| Xbox and Xbox 360 | XDVDFS `.iso` and `.xiso`; `.zar` of Xbox 360 and original Xbox games; a folder written by `xbox extract` or `xenon extract`; a Games on Demand install: the folder `xenon convert` writes, the title folder in it, its `00007000` folder, or the header file |
| Xbox One and Series X\|S | `.x1z`, including updates and bundles; dump folders |
| LaserDisc | `.avi` |
| Cartridges | NES `.nes` (also headerless), FDS `.fds`, SNES `.sfc` and `.smc`, Nintendo 64 `.z64`, `.n64` and `.v64`, Game Boy `.gb`, Game Boy Color `.gbc`, Game Boy Advance `.gba`, Virtual Boy `.vb`, Mega Drive/Genesis `.md`, `.gen` and `.smd`, 32X `.32x`, Master System `.sms`, Game Gear `.gg`, WonderSwan `.ws` and `.wsc`, Neo Geo Pocket `.ngp` and `.ngc`, Lynx `.lnx` and headerless `.lyx`, Atari 7800 `.a78` (also headerless) |
| Playlists | `.m3u`, read entry by entry |
| Archives | `.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, and `.tgz` holding a file with an extension `rom-converto capabilities` lists for `info`, read through one member (see [Which member is read](technical.md#which-member-is-read)), or holding one 3DS, Wii, or Wii U CDN title. A `.m3u`, a split WBFS part, or a Games on Demand header inside an archive is not read. In a `.rar`, a CDN content over 64 MiB (16 MiB for Wii) is skipped, so that title shows fewer fields |

PS5 packages are inspect-only (see [PS4 and PS5 PKG files](#ps4-and-ps5-pkg-files)). Shared extensions (`.iso`, `.rvz`, `.gcz`, `.wia`, `.cue`, `.ngc`, `.pkg`) are told apart by file content. An extension alone is not proof that a file is a valid image. A folder that matches none of these layouts fails, and the error names the layouts `info` reads.

### PS4 and PS5 PKG files

For PS4 and PS5 `.pkg` files, `info` reads the header, entry table, `param.sfo` or `param.json`, and the icon and background art (`display.icon` and `display.background`, see [JSON output](library-tools.md#json-output)). None of these is encrypted, so no keys are needed.

The files inside a package are encrypted. [`ps4 to-zar`](consoles/playstation.md#ps4-command) converts a fake-signed PS4 package with your own [`ps4.keys`](keys.md#ps4-ps4keys). PS5 packages, and PS4 packages from the PlayStation Store, are inspect-only, because their keys are not known to the tool.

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
| XISO, ZAR, GoD, X1Z | [Xbox](consoles/xbox.md#format-notes). PS3 ZAR rules are on the [PlayStation page](consoles/playstation.md#ps3-game-folder-to-zar-rules), and so are the [PS5 ZAR rules](consoles/playstation.md#ps5-game-folder-to-zar-rules). |

The `organize` command picks the recommended formats for you. See [organize](organize.md).
