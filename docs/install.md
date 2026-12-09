# Install rom-converto

rom-converto ships as a desktop app and as a single-file command line tool. Both run on Windows, macOS, and Linux. Download them from the [latest release](https://github.com/DevYukine/rom-converto/releases/latest).

## Desktop app

Download the build for your system from [All downloads](#all-downloads).

- **Windows:** the installer (`rom-converto-gui-windows-x64-setup.exe`) installs the app. The portable build (`rom-converto-gui-windows-x64.exe`) runs without installing. Keep it in a writable folder, because the updater swaps the exe in place.
- **macOS:** open the `.dmg` and drag the app to Applications. Use the Apple Silicon build on M-series Macs and the Intel build on older ones.
- **Linux:** run the AppImage after `chmod +x`, or install the `.deb` with your package manager. Both come for x64 and arm64.

See [Desktop app](gui.md) for how to use it.

## Command line

The CLI is one file. Download it for your system from [All downloads](#all-downloads), rename it to `rom-converto` (`rom-converto.exe` on Windows), and add its folder to your `PATH`.

**Windows**

1. Download `rom-converto-cli-windows-x64.exe` and rename it to `rom-converto.exe`.
2. Move it to a folder such as `C:\Tools\rom-converto`.
3. Add that folder to the `Path` environment variable, then open a new terminal.

**macOS and Linux**

```sh
# rename the download (use the file name you downloaded)
mv rom-converto-cli-linux-x64 rom-converto
# make it executable
chmod +x rom-converto
# move it to a folder on your PATH
sudo mv rom-converto /usr/local/bin/
# check that it runs
rom-converto --version
```

To check the download first, see [Checksums](#other-release-files) and verify it before you rename it. Some conversions need key files. See [Key files](keys.md). For commands, see the [CLI reference](cli.md).

## All downloads

| | Desktop app | Command line |
|---|---|---|
| Windows | [Installer](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-windows-x64-setup.exe) · [Portable](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-windows-x64.exe) | [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-windows-x64.exe) |
| macOS | [Apple Silicon](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-macos-arm64.dmg) · [Intel](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-macos-x64.dmg) | [Apple Silicon](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-macos-arm64) · [Intel](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-macos-x64) |
| Linux | AppImage [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-x64.AppImage) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-arm64.AppImage)<br>deb [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-x64.deb) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-arm64.deb) | [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-x64) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm64) · [ARMv7](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm7)<br>musl [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-x64-musl) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm64-musl) |
| FreeBSD | | [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-freebsd-x64) |

## Other release files

The [releases page](https://github.com/DevYukine/rom-converto/releases/latest) also holds these files.

- **Checksums:** [`SHA256SUMS`](https://github.com/DevYukine/rom-converto/releases/latest/download/SHA256SUMS) lists a SHA-256 hash for every file under its original download name. Check a file before you rename it. Put the list next to your downloads and run the matching line below. On Windows, compare it with the output of `Get-FileHash <file>`.
- **C API:** `rom-converto-ffi-<target>` archives (`.zip` on Windows, `.tar.gz` elsewhere). See [C API](ffi.md).
- **Linux CLI builds without embedded keys:** `rom-converto-cli-keyless-linux-x64-musl` and `rom-converto-cli-keyless-linux-arm64-musl`. They read keys from files. See [Builds without embedded keys](keys.md#builds-without-embedded-keys).

```sh
# Linux: check the downloaded files against the checksum list
sha256sum --ignore-missing -c SHA256SUMS
# macOS: check one file (replace the name with your download)
grep rom-converto-cli-macos-arm64 SHA256SUMS | shasum -a 256 -c
```

## Updates

### Desktop app

The app uses Tauri's signed updater. It checks five seconds after launch and every four hours while automatic checks are enabled. The update toast offers installation and restart, Later, or Skip this version.

- Later hides the notice until the next launch.
- Skip persists for that release.
- In Settings, **Check for updates automatically** turns the checks off, **Check now** requests one, and **Install update** appears once one is found.
- Installing is disabled while conversions are running, because installation relaunches the app.
- Update download progress and installation errors remain in the toast.
- The updater gets signed release metadata from the project's `latest.json` release asset.

The updater matches how the running copy was set up, so installed and portable copies each receive their own package:

- **Windows installer:** downloads the signed setup exe and runs it.
- **Windows portable** (`rom-converto-gui-windows-x64.exe`): downloads the signed portable exe, swaps it in place, and restarts, so its folder must be writable. The replaced exe is kept next to it with an `.old` suffix until the next launch removes it.
- **Linux `.deb`:** downloads the signed `.deb` and installs it with `dpkg` through a `pkexec` (or sudo) prompt.
- **Linux AppImage:** rewrites the running AppImage in place.
- **macOS:** replaces the `.app` bundle where it runs, whether it came from the `.dmg` or the `.app.zip`.

### Command line

```sh
# download and install the latest CLI release
rom-converto self-update
```

See [self-update](cli.md#self-update). `self-update` installs the regular build, so update a keyless build by downloading or building it again. See [Builds without embedded keys](keys.md#builds-without-embedded-keys).
