# Development

## Requirements

- Current stable Rust, installed with [rustup](https://rustup.rs/).
- Node.js 22 and pnpm 11 for the desktop app.

For the desktop app, follow the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform, including Windows build tools or macOS Xcode tools. Ubuntu CI installs:

```sh
sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev xdg-utils
```

This is a Rust 2024 Cargo workspace:

| Crate | Purpose |
| --- | --- |
| `rom-converto-lib` | Conversion, verification, configuration, and JSON runner code. |
| `rom-converto-cli` | Command-line application. |
| `rom-converto-gui` | Tauri desktop application. Its Nuxt frontend is in `crates/rom-converto-gui`. |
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

The CLI is `target/release/rom-converto`. The FFI build produces a `cdylib` in
`target/release`; see [FFI](ffi.md). Development builds display `dev-<git short
hash>` in the CLI and the desktop app. Set `ROM_CONVERTO_RELEASE=1` to display the
semantic version, as release automation does.

### Builds without embedded keys

The `embedded-keys` feature, on by default, compiles in the console keys, the
Wii U and PS3 disc-key databases, and the PS1 multi-disc table. Distributors who
cannot ship key material can build without it:

```sh
cargo build --release -p rom-converto-cli --no-default-features
```

The FFI and the desktop app forward the same feature. `rom-converto capabilities`
reports `"embedded_keys": false` for such a build. Operations that need an
embedded key fail with "this build has no embedded console keys" when no key file supplies it. Keyless builds read
console keys, disc keys, `prod.keys` and `seeddb.bin` from files; see [Key files](keys.md)
for names, the search order and formats.

The table lists what fails when no key file supplies the key.

| Area | Without embedded keys |
|---|---|
| 3DS | `decrypt`, `encrypt`, and `generate-cdn-ticket` fail, and so do `ctr compress --decrypt` on an encrypted ROM and `cdn-to-cia` with `--decrypt` or `--compress`, or with `--ensure-ticket-exists` when no ticket is on disk. `convert` works for decrypted content and fails for encrypted content. `info` fails for a CIA with encrypted content and leaves out the SMDH title and icon of an encrypted NCCH. `verify --full` fails for a CIA with encrypted content. `cdn-to-cia` cannot check whether a ticket Nintendo did not sign is a forged one with a wrong key, so it warns and packs it as is |
| Wii | Every operation that reads an NKit Wii image fails: `info`, `verify`, conversion, migration, decompression, and hashing. For other images, compress and migrate to RVZ, conversion to WIA or RVZ, and `verify --full` fail, and `info` leaves out the TMD and banner. ISO to WBFS keeps every cluster instead of scrubbing. RVZ and WIA decompression, GCZ, and WBFS to ISO work |
| Wii U | NUS and disc input fail for compress, decrypt, info, and verify unless `wiiu.keys` or `common.key` supplies the common key. Loadiine input compresses. Disc input also needs a disc key file (`.key`, `game.key`, `wiiu_disc.keys` or `keys.txt`); a disc without one reports the missing disc key first |
| DS | Secure-area encrypt and decrypt fail |
| Xbox 360 | `info` and GoD conversion leave out the title and icon of a retail-encrypted XEX. Unencrypted and devkit XEX keep them as in the default build |
| PSP, Vita, PSN | `psp to-iso` and `vita extract` fail. `info` leaves out PKG items and Vita artwork |
| PS3 | Decrypt needs a disc key file (`.dkey`, `.key`, `ps3_disc.keys` or `--key`), since the built-in database is empty. Without one, `info` cannot tell whether the disc is encrypted. `chd compress --decrypt` fails without a disc key file |
| PS1 | A multi-disc set becomes one EBOOT per disc, sharing one memory card, without **Switch Discs** |
| DAT, hash, organize | Hashing NKit Wii images fails. `organize` loses the naming tokens `info` cannot read, and its conversions that need a key fail |

Everything else works as in the default build. Each release also ships the CLI
built this way for Linux as `rom-converto-cli-keyless-linux-x64-musl` and
`rom-converto-cli-keyless-linux-arm64-musl`. `self-update` and the desktop app's
updater install the regular build, which has embedded keys, so update a keyless
build by downloading or building it again.

The key files in `resources/` carry the names and formats the key search reads:
`nds_blowfish.bin`, `ps3_disc.keys` and `wiiu_disc.keys`. A keyless build reads a
copy placed in one of the search folders.

## Checks

The GitHub workflow runs these Rust checks:

```sh
cargo fmt --all -- --check
cargo check -p rom-converto-lib -p rom-converto-cli -p rom-converto-benchmark -p rom-converto-ffi
cargo test -p rom-converto-lib -p rom-converto-cli -p rom-converto-benchmark -p rom-converto-ffi -p rom-converto-gui
cargo clippy -p rom-converto-lib -p rom-converto-cli -p rom-converto-benchmark -p rom-converto-ffi -p rom-converto-gui -- -W clippy::unwrap-used -D warnings
```

It also regenerates the TypeScript bindings and fails when the committed files
differ, so run this after changing an exported type or a `cli_echo` table:

```sh
cargo test -p rom-converto-gui --features ts-export ts_export
```

Frontend unit tests use Vitest, and CI also typechecks the frontend:

```sh
cd crates/rom-converto-gui
pnpm install --frozen-lockfile
pnpm test
pnpm typecheck
```

`pnpm build` generates the Nuxt static frontend. CI packages the GUI with Tauri
on Windows, macOS, and Linux.

## Reference-tool tests and benchmarks

Optional parity tests need the reference program:

```sh
ROMCONVERTO_CHDMAN=$(which chdman) cargo test -p rom-converto-lib chdman
ROMCONVERTO_MAXCSO=$(which maxcso) cargo test -p rom-converto-lib maxcso
ROM_CONVERTO_DOLPHIN_TOOL=$(which DolphinTool) ROM_CONVERTO_DOLPHIN_PARITY_ISO=game.iso cargo test -p rom-converto-lib dolphin_parity
```

`ROM_CONVERTO_DOLPHIN_PARITY_WII_ISO` adds a Wii image. Each test returns early when its variable is unset.

Run a benchmark after a release CLI build:

```sh
cargo build --release -p rom-converto-cli
cargo run -p rom-converto-benchmark -- <platform> [inputs]
```

Supported platforms are `switch`, `wii`, `gamecube`, `chd`, and `ctr` (`3ds` is
an alias). Reference tools must be on `PATH` or next to the CLI. Inputs can come
from command options or `ROMCONVERTO_BENCH_*` variables; `all` runs each platform
whose variables are set.

## Embedded DS key table

`resources/nds_blowfish.bin` is the 4,168-byte Nintendo DS KEY1 table embedded in
the binary. Regenerate it from the `encr_data` literals in devkitPro
[ndstool](https://github.com/devkitPro/ndstool) `source/encryption.cpp` at blob
`0de8f088b79a0e73bc31601f767ee674fa31badb`, preserving byte order. Its SHA-256 is
`bedd20bd7f9cac742ad760e2448d4043e0d37121b67a1be3a6b8afbb8a34f08e`.

## Embedded PS1 EBOOT assets

`psx to-pbp` embeds two files from `resources/psx/`:

- `DATA.PSP` is the loader every PS1 EBOOT starts: a 2,186-byte PSP module that asks the
  firmware to start the PS1 emulator on its own EBOOT. Its source is in
  `resources/psx/data_psp/`. Rebuild it from the repository root in the pinned pspdev image
  (needs Docker); the build is reproducible, and its SHA-256 is
  `30c0517dd5463dcb43ce768485fc8e9d756b41b7b7e831966dfcadf5bef94db3`:

  ```sh
  docker run --rm --platform linux/amd64 --user "$(id -u):$(id -g)" -v "$PWD/resources/psx:/psx" \
    pspdev/pspdev:v20261001@sha256:54895e6f5afb71b8f4f6915ee6d5023e1e087ca7afdf2dcb1d7a694a5233e45f \
    sh -c 'cp -R /psx/data_psp /tmp/build && make -s -C /tmp/build && cp /tmp/build/DATA.prx /psx/DATA.PSP'
  ```

- `startdat.png` is the boot image shown while a game starts: `startdat.svg` rendered at
  480x272 as 8-bit greyscale with resvg, using the OFL fonts Space Grotesk and JetBrains Mono.
  Any 480x272 PNG works in its place. Its SHA-256 is
  `048ae127729352dd099faff77cc32efb7421c5afc022081894e9d2193004a73b`.

### Multi-disc table

A PS1 EBOOT with two or more discs needs a 64-byte table at PSTITLEIMG+0x28C. The PSP's PS1
emulator uses it as the key to the disc-switch menu text it carries in every system language;
without a valid table the game freezes at boot, and with it the HOME menu offers **Switch
Discs**. The table is the same for every game and PSP model, but it is derived from Sony's
firmware (Sony's scrambled strings combined with Sony's text), and no working table can be
made from facts about the format alone. Builds without the `embedded-keys` feature leave it out
and write one EBOOT per disc.

It is the `POPS_MULTIDISC_TABLE` static in `crates/rom-converto-lib/src/sony/psx/pbp/format.rs`,
read from a reference two-disc EBOOT whose 128-byte slot has the SHA-256 the
[POPS reference](https://github.com/chiva/skiff/blob/main/docs/development/pops.md#how-pops-uses-it)
publishes, `70c0b99a16396068390533fa061a52493396596dca414a89a45cef8f63fb56b7`; the table is that
slot's first 64 bytes, SHA-256 `246a68a915cdb6b329de09ce51e340a985c1b49065a5f685f1b28c958ea7ec38`.

## Documentation and releases

Public `rom-converto-lib` APIs need Rust documentation. Start modules with a
short `//!` description, use a one-line third-person summary for public items,
and add `# Errors`, `# Panics`, or `# Safety` when applicable. Prefer intra-doc
links.

Use Conventional Commit messages. Release automation derives the version,
GitHub release, and `CHANGELOG.md` from commit history, so do not edit the
changelog by hand.
