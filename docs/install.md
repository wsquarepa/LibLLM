# Installation

## Install Script

```sh
curl -fsSL https://raw.githubusercontent.com/wsquarepa/Adamantine/master/install.sh | sh
```

The script supports Linux and macOS. It asks for a release channel:

- `stable`: latest stable release.
- `preview`: bleeding-edge build from `master`.
- `branch`: prerelease build for a development branch.

By default it installs to an existing `admc` location if one is found, `/usr/local/bin` when run as root, or `~/.local/bin` otherwise.

Set `INSTALL_DIR` to choose a directory:

```sh
INSTALL_DIR="$HOME/bin" sh -c "$(curl -fsSL https://raw.githubusercontent.com/wsquarepa/Adamantine/master/install.sh)"
```

For private release access, set `GITHUB_TOKEN` or `GH_TOKEN` before running the script.

## Release Downloads

Prebuilt release assets are published for:

- Linux: `x86_64`, `aarch64`
- macOS: `x86_64`, `aarch64`
- Windows: `x86_64`, `aarch64`

Download the matching `admc-<target>` asset from [Releases](https://github.com/wsquarepa/Adamantine/releases), make it executable on Unix-like systems, and place it somewhere on your `PATH`. That asset is the command-line client only; the desktop app is installed as described below.

## Desktop App

The desktop app (`adamantine`, window title "Adamantine Chat") ships next to the CLI in each platform package. None of the packages are signed or notarized.

### Linux

Every Linux package needs a Wayland or X11 session and these libraries from the distribution:

- Linked at start-up: `libxcb`, `libxkbcommon` and `libxkbcommon-x11`.
- Loaded at run time: the Wayland client libraries (`libwayland-client` and `libwayland-egl`, package `wayland` on Arch) and the Vulkan loader (`libvulkan`, package `vulkan-icd-loader`) together with a Vulkan driver for your GPU. `libEGL` (`libglvnd`) is only used as an OpenGL ES fallback when no Vulkan driver is usable.

Fontconfig and FreeType are not needed at run time. Release binaries are built on Ubuntu and need a glibc at least as new as the build runner's.

**Tarball** (`adamantine-<version>-<target>.tar.gz`): holds both binaries, the desktop entry, the icons, `LICENSE`, `README.md`, `NotoSans-OFL.txt` (the licence of the bundled Noto Sans font) and `install.sh`, which installs under your home directory and never needs root.

```sh
tar -xzf adamantine-<version>-<target>.tar.gz
cd adamantine-<version>-<target>
./install.sh
```

`admc` and `adamantine` go to `~/.local/bin`; the desktop entry, the icons and the font licence (`licenses/adamantine-chat/NotoSans-OFL.txt`) go to `$XDG_DATA_HOME` (default `~/.local/share`), so the app appears in the launcher. Add `~/.local/bin` to your `PATH` to run `admc` from a terminal. The installer records each file it writes in `$XDG_DATA_HOME/adamantine-chat/install-manifest`. Run `./install.sh --uninstall` from the same directory, with the same `XDG_DATA_HOME`, to remove the files listed there and nothing else, so an `admc` that only the install script above put in `~/.local/bin` stays. If this installer has since written over that copy, uninstalling removes it.

**AppImage** (`Adamantine_Chat-<version>-<arch>.AppImage`): `chmod +x` it and run it. It needs FUSE 2 (`libfuse2`); without it, run `./Adamantine_Chat-<version>-<arch>.AppImage --appimage-extract-and-run`. It contains the desktop app only, not `admc`, and uses the system libraries listed above; none are bundled.

**Arch Linux** (AUR `adamantine-chat`): builds both binaries from the release source and installs them with the desktop entry and icons.

```sh
git clone https://aur.archlinux.org/adamantine-chat.git
cd adamantine-chat
makepkg -si
```

### macOS

Open `Adamantine_Chat-<version>-<target>.dmg` and drag `Adamantine Chat.app` to Applications. `admc` sits beside the app in the disk image; copy it to a directory on your `PATH`.

Because the app is not signed, macOS blocks the first launch. Right-click the app and choose Open, or open System Settings, Privacy & Security and choose Open Anyway. If `admc` is blocked, run `xattr -d com.apple.quarantine admc` on the copy.

### Windows

Unzip `adamantine-<version>-<target>.zip`. It contains `adamantine.exe` (the desktop app), `admc.exe`, `LICENSE`, `NotoSans-OFL.txt` (the licence of the bundled Noto Sans font) and `README.md`. Run `adamantine.exe` directly, and put the folder on your `PATH` to use `admc` from a terminal.

Because the executables are not signed, SmartScreen warns on first launch. Choose More info, then Run anyway.

## Build From Source

Requires the stable Rust toolchain from [rustup](https://rustup.rs/).

```sh
git clone https://github.com/wsquarepa/Adamantine.git
cd Adamantine
cargo build --release --workspace
```

On Linux the desktop app additionally needs development packages. `packaging/linux/install-build-deps.sh` installs them on Debian and Ubuntu (`pkg-config libfontconfig-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev`), and CI calls the same script.

The local Cargo binaries are `target/release/admc` (CLI) and `target/release/adamantine` (desktop app). Local builds require an explicit data directory for chats. Use a separate directory while testing so your usual chats stay untouched.

```sh
./target/release/adamantine --data ./test-data
# After closing the desktop app
./target/release/admc --data ./test-data -m "hello"
```

To run it as `admc` from anywhere, copy it somewhere on your `PATH`.

## Updating

```sh
admc update
admc update stable
admc update preview
admc update feature/branch
admc update -y feature/branch
```

`admc update` opens a channel picker when run from an interactive terminal. In non-interactive shells it updates to stable.

Switching channels may change application behavior or data expectations. Use `--yes` / `-y` only when you already know you want that channel.
