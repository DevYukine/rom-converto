# Install rom-converto

rom-converto comes as a desktop app and as a single-file command line tool. Both run on Windows, macOS, and Linux. Download them from the [latest release](https://github.com/DevYukine/rom-converto/releases/latest).

## Desktop app

Download the build for your system from [All downloads](#all-downloads).

- **Windows:** run the installer (`rom-converto-gui-windows-x64-setup.exe`), or use the portable build (`rom-converto-gui-windows-x64.exe`), which needs no install. Keep the portable build in a writable folder, because the updater replaces the file in place.
- **macOS:** open the `.dmg` and drag the app to Applications. Use the Apple Silicon build on M-series Macs. Use the Intel build on older ones.
- **Linux:** run `chmod +x` on the AppImage and start it, or install the `.deb` with your package manager. Both come for x64 and arm64.

See [Desktop app](gui.md) for how to use it.

## Command line

The CLI is one file. Download it from [All downloads](#all-downloads), rename it to `rom-converto` (`rom-converto.exe` on Windows), and add its folder to your `PATH`.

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

To check the download, verify it before you rename it. See [Checksums](#other-release-files).

Some conversions need key files. See [Key files](keys.md). For commands, see the [CLI reference](cli.md).

## Package managers

Install with a package manager to update it the same way. See [Updates](#updates).

| Manager | Platform | Installs |
|---|---|---|
| [Homebrew](https://brew.sh) | macOS and Linux | CLI. The desktop app is macOS only. |
| [Scoop](https://scoop.sh) | Windows | CLI and desktop app |
| [Flatpak](https://flatpak.org) | Linux | Desktop app (x86_64 and aarch64) |

### Homebrew

```sh
brew tap devyukine/tap
brew trust devyukine/tap
brew install devyukine/tap/rom-converto            # command line
brew install --cask devyukine/tap/rom-converto-gui # desktop app (macOS)
```

Homebrew only loads formulae and casks from taps you trust, so trust the tap once after you add it. The desktop app is not notarized. On first launch, open **System Settings > Privacy & Security** and click **Open Anyway**.

### Scoop

```powershell
scoop bucket add devyukine https://github.com/DevYukine/packages
scoop install devyukine/rom-converto       # command line
scoop install devyukine/rom-converto-gui   # desktop app
```

### Flatpak

```sh
flatpak install --user https://devyukine.github.io/packages/rom-converto.flatpakref
```

`--user` avoids `sudo`. The app works on the Steam Deck. It can read your home folder, `/media`, `/run/media`, and `/mnt`.

## All downloads

| | Desktop app | Command line |
|---|---|---|
| Windows | [Installer](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-windows-x64-setup.exe) · [Portable](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-windows-x64.exe) | [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-windows-x64.exe) |
| macOS | [Apple Silicon](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-macos-arm64.dmg) · [Intel](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-macos-x64.dmg) | [Apple Silicon](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-macos-arm64) · [Intel](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-macos-x64) |
| Linux | AppImage [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-x64.AppImage) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-arm64.AppImage)<br>deb [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-x64.deb) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-gui-linux-arm64.deb) | [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-x64) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm64) · [ARMv7](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm7)<br>musl [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-x64-musl) · [arm64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm64-musl) · [ARMv7](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-linux-arm7-musl) |
| FreeBSD | | [x64](https://github.com/DevYukine/rom-converto/releases/latest/download/rom-converto-cli-freebsd-x64) |

## Other release files

The [releases page](https://github.com/DevYukine/rom-converto/releases/latest) also holds these files.

- **Checksums:** [`SHA256SUMS`](https://github.com/DevYukine/rom-converto/releases/latest/download/SHA256SUMS) lists a SHA-256 hash for every file under its original download name. Check a file before you rename it. Put the list next to your downloads and run the matching line below. On Windows, compare the list with the output of `Get-FileHash <file>`.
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

The app uses the signed updater of [Tauri](https://tauri.app/). It checks five seconds after launch, then every four hours while automatic checks are on. The update toast offers to install and restart, **Later**, or **Skip this version**.

- **Later** hides the notice until the next launch.
- **Skip this version** stays in effect for that release.
- In Settings, **Check for updates automatically** turns the checks off. **Check now** runs one. **Install update** appears once an update is found.
- Install is disabled while conversions run, because installing relaunches the app.
- The toast shows download progress and install errors.
- The updater reads signed release metadata from the `latest.json` release asset.

The updater matches how you set up the running copy, so installed and portable copies each get their own package:

- **Windows installer:** downloads the signed setup exe and runs it.
- **Windows portable** (`rom-converto-gui-windows-x64.exe`): downloads the signed portable exe, replaces the running one, and restarts. Its folder must be writable. The old exe stays next to it with an `.old` suffix until the next launch removes it.
- **Linux `.deb`:** downloads the signed `.deb` and installs it with `dpkg` through a `pkexec` (or sudo) prompt.
- **Linux AppImage:** rewrites the running AppImage in place.
- **macOS:** replaces the `.app` bundle where it runs. This holds whether it came from the `.dmg` or the `.app.zip`.

The built-in updater is off in Flatpak, Scoop, and other package manager installs it cannot update. The Homebrew cask keeps it. **Settings > Updates** shows `Installed with <manager>. Update with: <command>`. Run the command in a terminal.

| Install | Update with |
|---|---|
| Homebrew cask | The app, or `brew upgrade --cask rom-converto-gui` |
| Scoop | Close the app first, then `scoop update rom-converto-gui` (add `--global` for a global install) |
| Flatpak | `flatpak update io.github.devyukine.rom-converto` |

### Command line

```sh
# update the CLI the way you installed it
rom-converto self-update
```

`self-update` follows how you installed the CLI.

| Install | `self-update` does |
|---|---|
| Homebrew | Runs `brew update`, then `brew upgrade devyukine/tap/rom-converto`, in your terminal |
| Scoop | Prints `scoop update rom-converto` and exits without changing anything |
| Other package managers | Runs that package manager's upgrade, or prints the command to run |
| Direct download | Replaces the binary with the latest GitHub release |

For a global Scoop install, add `--global` (for example `scoop update rom-converto --global`).

The update notice names the package manager command for managed installs. You can also run `brew upgrade` or `scoop update rom-converto` yourself.

Package manager updates can trail the GitHub release by a few minutes.

See [self-update](cli.md#self-update). The direct download update installs the regular build. To update a keyless build, download or build it again. See [Builds without embedded keys](keys.md#builds-without-embedded-keys).
