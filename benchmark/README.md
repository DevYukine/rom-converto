# Benchmarks

These pages compare rom-converto with the reference tool for each format. They measure speed and output size on the same input. Each summary shows the result and what it means. The raw numbers are in the per-host folders.

The Windows runs are head-to-head. On macOS, only CHD and Switch have a reference-tool comparison. 3DS, GameCube and Wii run rom-converto alone there, because the reference tools ship no macOS build.

| Summary | What it measures |
|---|---|
| [3DS.md](3DS.md) | Z3DS compress and decompress of decrypted `.3ds` and `.cia` ROMs. Compress is compared with `z3ds_compressor`, which cannot decompress. |
| [CHD.md](CHD.md) | CHD compress, extract and verify of a CD image against [`chdman`](https://docs.mamedev.org/tools/chdman.html). |
| [GameCube.md](GameCube.md) | RVZ compress (zstd level 5 and 22) and decompress of a GameCube disc image against `DolphinTool` from [Dolphin](https://dolphin-emu.org/). |
| [Switch.md](Switch.md) | NSZ and XCZ compress and decompress of NSP and XCI files against [`nsz`](https://github.com/nicoboss/nsz). |
| [Wii.md](Wii.md) | RVZ compress (zstd level 5 and 22) and decompress of a Wii disc image against `DolphinTool`. |

The [windows/](windows/) and [macos/](macos/) folders hold the raw per-host results, one file per format:

- Windows: [3DS](windows/3DS.md), [CHD](windows/CHD.md), [GameCube](windows/GameCube.md), [Switch](windows/Switch.md), [Wii](windows/Wii.md)
- macOS: [3DS](macos/3DS.md), [CHD](macos/CHD.md), [GameCube](macos/GameCube.md), [Switch](macos/Switch.md), [Wii](macos/Wii.md)

To reproduce a run, see [Reference-tool tests and benchmarks](../docs/development.md#reference-tool-tests-and-benchmarks).
