# Development

## Requirements

- Current stable Rust, installed with [rustup](https://rustup.rs/).
- [Node.js](https://nodejs.org/) 22 and [pnpm](https://pnpm.io/) 11 for the desktop app.

For the desktop app, also follow the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. They include the Windows build tools or the macOS Xcode tools. Ubuntu CI installs:

```sh
sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev xdg-utils
```

The project is a Rust 2024 Cargo workspace:

| Crate | Purpose |
| --- | --- |
| `rom-converto-lib` | Conversion, verification, configuration, and JSON runner code. |
| `rom-converto-cli` | Command-line application. |
| `rom-converto-gui` | Desktop app built with Tauri 2. The frontend uses [Nuxt](https://nuxt.com/) 4, Vue and Pinia, and lives in `crates/rom-converto-gui`. Styling is scoped component CSS plus design tokens. Tailwind is used only for its preflight reset. |
| `rom-converto-ffi` | C ABI embedding library. |
| `rom-converto-benchmark` | Reference-tool comparison harness. |

All front ends call `rom-converto-lib`.

## Run and build

Run the CLI from the workspace root:

```sh
cargo run -p rom-converto-cli -- dol compress game.iso
```

Run the desktop app:

```sh
cd crates/rom-converto-gui
pnpm install --frozen-lockfile
pnpm tauri dev
```

Build release artifacts:

```sh
cargo build --release -p rom-converto-cli
cargo build --release -p rom-converto-ffi
cd crates/rom-converto-gui
pnpm tauri build
```

The CLI is `target/release/rom-converto` (`rom-converto.exe` on Windows). The FFI build produces a `cdylib` in `target/release`. See [FFI](ffi.md).

Development builds show `dev-<git short hash>` as the version in the CLI and the desktop app. Set `ROM_CONVERTO_RELEASE=1` to show the semantic version, as release automation does.

### Builds without embedded keys

The `embedded-keys` feature is on by default. It compiles in the console keys except the [PS4 key the user supplies](keys.md#ps4-ps4keys), the Wii U and PS3 disc-key databases, and the PS1 multi-disc table. Distributors who cannot ship key material can build without it:

```sh
cargo build --release -p rom-converto-cli --no-default-features
```

The FFI and the desktop app forward the same feature. The key files guide covers what a keyless build can and cannot do, which key files it reads, and the Linux keyless release binaries. See [Builds without embedded keys](keys.md#builds-without-embedded-keys).

The key files in `resources/` use the names and formats the key search reads: `nds_blowfish.bin`, `ps3_disc.keys` and `wiiu_disc.keys`. A keyless build reads a copy placed in one of the search folders.

## Checks

CI runs these Rust checks:

```sh
cargo fmt --all -- --check
cargo check -p rom-converto-lib -p rom-converto-cli -p rom-converto-benchmark -p rom-converto-ffi
cargo test -p rom-converto-lib -p rom-converto-cli -p rom-converto-benchmark -p rom-converto-ffi -p rom-converto-gui
cargo clippy -p rom-converto-lib -p rom-converto-cli -p rom-converto-benchmark -p rom-converto-ffi -p rom-converto-gui -- -W clippy::unwrap-used -D warnings
```

CI also regenerates the TypeScript bindings and fails when the committed files differ. Run this after you change an exported type or a `cli_echo` table:

```sh
cargo test -p rom-converto-gui --features ts-export ts_export
```

Frontend unit tests use [Vitest](https://vitest.dev/). CI also typechecks the frontend:

```sh
cd crates/rom-converto-gui
pnpm install --frozen-lockfile
pnpm test
pnpm typecheck
```

`pnpm build` generates the Nuxt static frontend. CI packages the app with Tauri on Windows, macOS, and Linux.

## Reference-tool tests and benchmarks

Optional parity tests need the reference program. These are [chdman](https://docs.mamedev.org/tools/chdman.html) from [MAME](https://www.mamedev.org/), [maxcso](https://github.com/unknownbrackets/maxcso), DolphinTool from [Dolphin](https://dolphin-emu.org/), and the `x1z` tool from [mezcal-x1z](https://git.mezcal-emu.org/Mezcal/mezcal-x1z):

```sh
ROMCONVERTO_CHDMAN=$(which chdman) cargo test -p rom-converto-lib chdman
ROMCONVERTO_MAXCSO=$(which maxcso) cargo test -p rom-converto-lib maxcso
ROMCONVERTO_X1Z=$(which x1z) cargo test -p rom-converto-lib x1z
ROM_CONVERTO_DOLPHIN_TOOL=$(which DolphinTool) ROM_CONVERTO_DOLPHIN_PARITY_ISO=game.iso cargo test -p rom-converto-lib dolphin_parity
```

`ROM_CONVERTO_DOLPHIN_PARITY_WII_ISO` adds a Wii image. A test returns early when its variable is unset.

Run a benchmark after a release CLI build:

```sh
cargo build --release -p rom-converto-cli
cargo run -p rom-converto-benchmark -- <platform> [inputs]
```

Supported platforms are `switch`, `wii`, `gamecube`, `chd`, and `ctr` (`3ds` is an alias).

- Reference tools must be on `PATH` or next to the CLI.
- Inputs come from command options or `ROMCONVERTO_BENCH_*` variables.
- `all` runs each platform whose variables are set.

## Embedded DS key table

`resources/nds_blowfish.bin` is the 4,168-byte Nintendo DS KEY1 table embedded in the binary. Regenerate it from the `encr_data` literals in `source/encryption.cpp` of devkitPro [ndstool](https://github.com/devkitPro/ndstool), at blob `0de8f088b79a0e73bc31601f767ee674fa31badb`. Keep the byte order. Its SHA-256 is `bedd20bd7f9cac742ad760e2448d4043e0d37121b67a1be3a6b8afbb8a34f08e`.

## Embedded PS1 EBOOT assets

`psx to-pbp` embeds two files from `resources/psx/`:

- `DATA.PSP` is the loader every PS1 EBOOT starts. It is a 2,186-byte PSP module that asks the firmware to start the PS1 emulator on its own EBOOT. Its source is in `resources/psx/data_psp/`. Rebuild it from the repository root in the pinned [pspdev](https://github.com/pspdev/pspdev) image (needs [Docker](https://www.docker.com/)). The build is reproducible. Its SHA-256 is `30c0517dd5463dcb43ce768485fc8e9d756b41b7b7e831966dfcadf5bef94db3`:

  ```sh
  docker run --rm --platform linux/amd64 --user "$(id -u):$(id -g)" -v "$PWD/resources/psx:/psx" \
    pspdev/pspdev:v20261001@sha256:54895e6f5afb71b8f4f6915ee6d5023e1e087ca7afdf2dcb1d7a694a5233e45f \
    sh -c 'cp -R /psx/data_psp /tmp/build && make -s -C /tmp/build && cp /tmp/build/DATA.prx /psx/DATA.PSP'
  ```

- `startdat.png` is the boot image shown while a game starts. It is `startdat.svg` rendered at 480x272 as 8-bit greyscale with [resvg](https://github.com/linebender/resvg), using the OFL fonts Space Grotesk and JetBrains Mono. Any 480x272 PNG works in its place. Its SHA-256 is `048ae127729352dd099faff77cc32efb7421c5afc022081894e9d2193004a73b`.

### Multi-disc table

A PS1 EBOOT with two or more discs needs a 64-byte table at PSTITLEIMG+0x28C. The PSP's PS1 emulator uses it as the key to the disc-switch menu text it carries in every system language.

- Without a valid table, the game freezes at boot. With it, the HOME menu offers **Switch Discs**.
- The table is the same for every game and PSP model.
- It is derived from Sony's firmware (Sony's scrambled strings combined with Sony's text). No working table can be made from facts about the format alone.
- Builds without the `embedded-keys` feature leave it out and write one EBOOT per disc.

The table is the `POPS_MULTIDISC_TABLE` static in `crates/rom-converto-lib/src/sony/psx/pbp/format.rs`. It was read from a reference two-disc EBOOT. That EBOOT's 128-byte slot has the SHA-256 the [POPS reference](https://github.com/chiva/skiff/blob/main/docs/development/pops.md#how-pops-uses-it) publishes, `70c0b99a16396068390533fa061a52493396596dca414a89a45cef8f63fb56b7`. The table is that slot's first 64 bytes, SHA-256 `246a68a915cdb6b329de09ce51e340a985c1b49065a5f685f1b28c958ea7ec38`.

## Embedded GBA title files

`ctr gba-to-cia` embeds the files in `resources/ctr_gba_vc/`. The ones from other projects are under the MIT License, and `NOTICE` holds their copyright lines.

| File | Contents | Source | SHA-256 |
|---|---|---|---|
| `exheader.bin` | ExHeader and access descriptor of a GBA Virtual Console title, 0x800 bytes | `assets/template/exheader.bin` in [gba-to-3ds-cia](https://github.com/lxwiq/gba-to-3ds-cia) at commit `9a72742afd0b084886e50f7012835dfc61c0dabf` | `44f8f254992ba7355b85d41262336ec10e1252dc0750a1628a609a2143cb32a9` |
| `homebrew_logo.bin` | Boot logo of homebrew titles, compressed | `Homebrew_LZ` in `makerom/src/ncch_logo.h` of [Project_CTR](https://github.com/3DSGuy/Project_CTR) at commit `d52c2b0e788c2d085763d7c5dcc4b2edd9ffb7d8` | `62a5a1f9091aefb46b52e31fbeca2fdba9a99fe2473237e21e35b8d2e5659dff` |
| `banner_cgfx.bin` | Banner model, up to where its texture starts | `BANNER_CGFX_HEADER` in `source/3ds/data.h` of [bannertool](https://github.com/diasurgical/bannertool) at commit `16d8c5a0ce02a5e06e64ab42275132fca57c04a2` | `9db98cc31f8fe7451be66bbb88f50b011e517c284113185295e3b414d1911d0e` |
| `icon.png` | Built-in icon, 48x48 | `icon.svg` | `ee1f8064f20283d9a58591cf29f34819b558e6af455bd835c4f6427b9cf9f125` |
| `banner.png` | Built-in banner, 256x128 | `banner.svg` | `c9cfd59bd8acafdf56c8a9657f0a0e70bfb3dc914aef1192ba99b9495d27ddc5` |

The access descriptor in `exheader.bin` (from 0x400) carries a signature, so it cannot be rebuilt. It allows every application title ID. The code changes only the name, save data size, and title IDs before it.

Render the pictures with [resvg](https://github.com/linebender/resvg):

```sh
resvg --width 48 --height 48 resources/ctr_gba_vc/icon.svg resources/ctr_gba_vc/icon.png
resvg --width 256 --height 128 resources/ctr_gba_vc/banner.svg resources/ctr_gba_vc/banner.png
```

## Documentation and releases

Public `rom-converto-lib` APIs need Rust documentation.

- Start modules with a short `//!` description.
- Give public items a one-line third-person summary.
- Add `# Errors`, `# Panics`, or `# Safety` when they apply.
- Prefer intra-doc links.

Use Conventional Commit messages. Release automation derives the version, the GitHub release, and `CHANGELOG.md` from the commit history. Do not edit the changelog by hand.
