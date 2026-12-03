# Releasing

Releases are built by `.github/workflows/release.yml`. A push to any branch publishes a prerelease for that branch (`master` publishes the `preview` channel); a push of a `vX.Y.Z` tag publishes a stable release. Every run first executes the full `cargo xtask ci` suite on Linux, then builds every target below.

## Cutting a stable release

1. Bump `workspace.package.version` in `Cargo.toml` (`cargo xtask release X.Y.Z` does it) and merge the bump into `master` (`chore(release): bump workspace version to X.Y.Z`).
2. After the bump lands, push a matching tag: `git tag vX.Y.Z && git push origin vX.Y.Z`. The `v` prefix is required.
3. When the workflow finishes, update the AUR package (below) and walk through the smoke checklist.

For a stable tag `vX.Y.Z`, the workflow puts `docs/release-notes/X.Y.Z.md`, when that file exists, above the generated list of commits. Commit the file before tagging for a release whose upgrade needs explaining.

CI rejects mismatches between the tag (`vX.Y.Z`) and the Cargo workspace version (`X.Y.Z`). "Bump version" and "cut a release" both need both steps; bumping alone produces nothing.

Backports are handled automatically: if `vX.Y.Z` is older than the highest existing v-tag at push time, CI marks the new release `--latest=false` so the newer release stays current. Branch builds (prereleases on every non-`master` branch push) are unaffected.

The workflow refuses to build a branch named `stable` or one matching `vX.Y.Z`; those names are reserved for stable-channel releases.

## Release assets

Every target builds both binaries (`admc`, the CLI, and `adamantine`, the desktop app) on a runner of its own architecture, never cross-compiled: `ubuntu-latest` and `ubuntu-24.04-arm` for Linux, `macos-15-intel` and `macos-latest` for macOS, `windows-latest` and `windows-11-arm` for Windows. `<version>` is the workspace version.

| Target | Assets |
| --- | --- |
| every target | `admc-<target>` (`.exe` on Windows) |
| `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | `adamantine-<version>-<target>.tar.gz`, `Adamantine_Chat-<version>-<arch>.AppImage` |
| `x86_64-apple-darwin`, `aarch64-apple-darwin` | `Adamantine_Chat-<version>-<target>.dmg` |
| `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc` | `adamantine-<version>-<target>.zip` |

The `admc-<target>` names are load-bearing: `admc update` (`crates/cli/src/update/install.rs`) and the repository-root `install.sh` download them. Never rename them.

- The Linux tarball holds both binaries, the desktop entry, the icons, `LICENSE`, `NotoSans-OFL.txt` (the licence of the bundled Noto Sans font), `README.md` and `install.sh`, a user-level installer (see [install](install.md)). It is assembled by `packaging/linux/make-tarball.sh`.
- The AppImage holds the desktop app, the desktop entry, the icons and `usr/share/licenses/adamantine-chat/NotoSans-OFL.txt`. It is assembled by `packaging/appimage/make-appdir.sh` and packed with `appimagetool` downloaded from its `continuous` GitHub release during the job.
- The dmg holds `Adamantine Chat.app`, with `NotoSans-OFL.txt` in its `Contents/Resources`, and `admc`, assembled by `packaging/macos/make-dmg.sh`. The bundle's `Info.plist` is `packaging/macos/Info.plist` with `@VERSION@` replaced by the workspace version; the `.icns` is generated from the committed PNG with `sips` and `iconutil`.
- The Windows zip holds `adamantine.exe`, `admc.exe`, `LICENSE`, `NotoSans-OFL.txt` and `README.md`.
- Nothing is signed or notarized.

The icon sources are in `packaging/icons/`. The 256 and 512 pixel PNGs are committed renditions of the SVG; regenerate them only when the SVG changes: `rsvg-convert -w 256 -h 256 dev.wsquarepa.Adamantine.svg -o dev.wsquarepa.Adamantine-256.png` (and 512).

### Checking the installer locally

`packaging/linux/test-install.sh` builds the tarball from stub binaries and exercises the installer, the `XDG_DATA_HOME` handling and `--uninstall` in a throwaway `HOME`. Run it after changing anything under `packaging/linux/`. It is not part of `cargo xtask ci`; the Linux job of `.github/workflows/check.yml` runs it after the suite.

## AUR package

`packaging/aur/PKGBUILD` builds `adamantine-chat` from the GitHub source tarball of tag `v$pkgver`. After the tag's release is published:

1. Set `pkgver` to the new version and `pkgrel` to `1`.
2. Update the checksum from the tag tarball: `updpkgsums` (from `pacman-contrib`), or `curl -fsSL https://github.com/wsquarepa/Adamantine/archive/refs/tags/vX.Y.Z.tar.gz | sha256sum`. The committed `SKIP` is a placeholder for a tag that does not exist yet and must not be published.
3. Regenerate the metadata: `cd packaging/aur && makepkg --printsrcinfo > .SRCINFO`.
4. Build once in a clean directory with `makepkg` (no `-i`) to confirm it still builds.
5. Commit `PKGBUILD` and `.SRCINFO` here, then push both files to `ssh://aur@aur.archlinux.org/adamantine-chat.git`.

`depends` is the measured link set of the release binaries (`ldd target/release/adamantine` and `admc`, each library mapped with `pacman -Qo`) plus the libraries the GUI loads at run time with `dlopen` (Wayland client, Vulkan loader). When the GUI's dependencies change, re-measure with `ldd` and `strings -a target/release/adamantine | rg 'lib[a-zA-Z0-9-]+\.so'`, then update `depends` and `makedepends` to match.

## Manual smoke checklist

Nothing the workflow produces is launched in CI beyond compiling. Before announcing a stable release, check each item on a real machine.

### Linux (both an X11 and a Wayland session)

- [ ] Tarball: extract, run `./install.sh`, and find "Adamantine Chat" in the launcher with the crystal icon. `./install.sh --uninstall` removes it again.
- [ ] AppImage: `chmod +x` it and launch it from a file manager and from a terminal.
- [ ] Launch from the launcher; the window title is "Adamantine Chat".
- [ ] The app id is `dev.wsquarepa.Adamantine`: `xprop WM_CLASS` on X11, or `wlprop` (or the compositor's window inspector) on Wayland. The launcher entry groups under that window.
- [ ] Switch the system between dark and light; the app follows without a restart.
- [ ] `admc --version` and `admc --help` run from the tarball install.
- [ ] Arch: `makepkg -si` from `packaging/aur` installs, and the app and `admc` both start.

### macOS

- [ ] Open the dmg, drag `Adamantine Chat.app` to Applications.
- [ ] First launch of the unsigned app: Finder blocks it. Right-click the app and choose Open, or use System Settings, Privacy & Security, Open Anyway. The window title is "Adamantine Chat".
- [ ] Dark and light appearance follow the system setting.
- [ ] Fonts: Medium and SemiBold differ visibly. In Settings, a row's title is Medium and the heading above its group is SemiBold.
- [ ] The app menu shows Quit Adamantine Chat with Cmd+Q. With a chat open, each of Cmd+Q, the menu item and the red close button takes a backup point (`admc recover list`) and ends the process: the Dock shows the app as not running, and an `admc` write command then succeeds. Over a changed Library draft, each asks about the draft first.
- [ ] Minimise the window and press Cmd+Q: the app quits.
- [ ] Move the window and at once choose Quit from the Dock icon's menu: the next launch restores the new position. No backup point is taken, and with the app started from a terminal, stderr shows `app_view.close_backup` with `reason="platform_quit"`.
- [ ] `admc` from the dmg runs from a terminal (`xattr -d com.apple.quarantine admc` first if it is blocked).
- [ ] Both an Apple silicon and an Intel image start on matching hardware.

### Windows

- [ ] Unzip; both `adamantine.exe` and `admc.exe` run.
- [ ] SmartScreen blocks the unsigned exe: choose More info, then Run anyway.
- [ ] Dark and light mode follow the system setting.
- [ ] Fonts: Medium and SemiBold differ visibly. In Settings, a row's title is Medium and the heading above its group is SemiBold.
- [ ] Both the x86_64 and the aarch64 zip start on matching hardware.
- [ ] With the app open, launching again against the same data directory focuses the existing window. Check that the named pipe grants access only to its owner and that binding its name a second time with the first-instance flag fails. During a closing backup, a second launch shows the held-lock screen with Retry.

### Copy (each platform)

- [ ] In a chat, press Copy on a message that has several lines and leading or trailing spaces, then paste into another application (a text editor, a browser field): the pasted text is exactly the message as stored.

### Remembered device (each real credential store)

The automated tests use an in-memory store, so the real backends are only checked here. On each platform, use a scratch data directory (`adamantine --data <dir>`) with a passkey, and note the checkbox text on the unlock screen.

For every backend below:

- [ ] Opt-in: before remembering, a fresh directory shows no credential-store note at all (even with no Secret Service running); after remembering, `config.toml` holds `[unlock] remember_device = true`, and after forgetting it holds `false`.
- [ ] Remember: unlock with "Remember on this device" checked. The entry appears in the store's own viewer (service `dev.wsquarepa.Adamantine`, the account is a 64-character hex string).
- [ ] Relaunch: the app opens straight into the layout with no passkey prompt, and `admc --data <dir> search x` (no `--passkey`) also runs without asking.
- [ ] Forget: open Settings, press "Forget this device" (shown only while a device is remembered), see the confirmation, and relaunch: the unlock screen asks for the passkey and the entry is gone from the store's viewer.
- [ ] Stale: remember again, then edit `<dir>/.salt` (or move the directory and point a copy of the entry at it); the unlock screen shows "Remembered device not used: ..." and typing the passkey still works.
- [ ] Passkey change: there is no passkey-change command in 4.0. When one is added it must call `remembered_device::forget`; check then that the entry disappears.
- [ ] The checkbox note matches the platform: on Linux "Any program you run can read the remembered keys from the system keyring."; on macOS and Windows a line naming Keychain or Credential Manager.

Per backend:

- [ ] Linux, GNOME Keyring: the entry shows in Passwords and Keys (Seahorse). Lock the keyring and relaunch: the unlock prompt appears, and cancelling it leaves the unlock screen with an unavailable note and a working passkey field.
- [ ] Linux, KWallet (Secret Service enabled): the entry shows in KWalletManager. Same lock and cancel check.
- [ ] Linux, no Secret Service (for example a bare window manager): the unlock screen shows the unavailable note and typing the passkey works; the checkbox then reports it could not remember.
- [ ] macOS, Keychain: the entry shows in Keychain Access under login. Deny the access prompt and confirm the unavailable note.
- [ ] Windows, Credential Manager: the entry shows under Windows Credentials, Generic Credentials.

### OS sign-in (Linux, a desktop session with a polkit agent)

Use an unsigned release build with the polkit action installed (the AUR package, or the `sudo install` command in [Configuration](configuration.md#os-re-authentication)) and a remembered scratch directory.

- [ ] Settings › Data & security shows "Require OS sign-in to unlock" below the Remembered device row. Turning it on shows the desktop's polkit prompt with "Authentication is required to unlock Adamantine Chat"; cancelling it leaves the switch off with the reason beside it, and authenticating turns it on.
- [ ] Relaunch: the app prompts through polkit before opening. Authenticating opens the layout; cancelling, or failing it, shows the passkey field with the inline "Remembered device not used: ..." line and no toast, and the passkey still unlocks.
- [ ] With a PAM module configured for polkit (fprintd or howdy), the prompt accepts the fingerprint or face.
- [ ] Remove the action file and relaunch: the passkey field shows, and after unlocking a notice says "OS re-authentication unavailable: the polkit action dev.wsquarepa.Adamantine.unlock is not installed". The Settings row is locked with that reason.
- [ ] `admc` over a normal SSH login to the machine (one through PAM that gets a logind session from `pam_systemd`), with OS sign-in on: `admc -d <dir> db sql "SELECT 1;"` prompts for the password in the terminal through `pkttyagent`, and authenticating runs the query. Failing it prints one `Warning: Remembered device not used: OS re-authentication ...` line and then asks for the passkey.
- [ ] `admc` with no TTY: `admc -d <dir> db sql "SELECT 1;" < /dev/null` shows no prompt anywhere, prints `Warning: Remembered device not used: OS re-authentication is unavailable: stdin is not a terminal`, and fails with the missing-passkey error; with `ADAMANTINE_ASKPASS` set it runs the query through askpass instead.
- [ ] Install polkit action… works on a tarball install: with the action file removed, the locked row offers it; pressing it shows the desktop's administrator prompt for `/usr/bin/install` and the row's progress line. Cancelling shows `pkexec`'s exit status and error output in the row; authenticating installs `/usr/share/polkit-1/actions/dev.wsquarepa.Adamantine.policy` (mode 644, owned by root, identical to the packaged file) and unlocks the row.

### OS sign-in (macOS)

Use the unsigned release dmg and a remembered scratch directory. The goal never requires code signing, so each front end passes either by prompting or by reporting the check unavailable and falling back.

- [ ] Settings › Data & security shows "Require OS sign-in to unlock" below the Remembered device row, described as "Asks for Touch ID or your Mac password before using the remembered key. Stops use of this app, not other programs that can read your keychain." Turning it on shows the macOS prompt, which offers Touch ID or the account password (the password alone on a Mac without Touch ID); cancelling it leaves the switch off with the reason beside it, and authenticating turns it on. If the unsigned app cannot run the check, the row is locked with the reason and LocalAuthentication's error code instead.
- [ ] Relaunch with OS sign-in on: the app shows the same prompt before opening. Authenticating opens the layout; cancelling, or failing it, shows the passkey field with the inline "Remembered device not used: ..." line and no toast, and the passkey still unlocks.
- [ ] `admc` in Terminal with OS sign-in on: `admc -d <dir> db sql "SELECT 1;"` shows the Touch ID or password prompt, and authenticating runs the query; cancelling it prints `Warning: Remembered device not used: OS re-authentication was cancelled` and then asks for the passkey. If the unsigned `admc` cannot run the check, it prints `Warning: Remembered device not used: OS re-authentication is unavailable: ...` with the reason and LocalAuthentication's error code and then asks for the passkey instead.
- [ ] `admc` with no TTY: `admc -d <dir> db sql "SELECT 1;" < /dev/null` shows no prompt anywhere and prints `Warning: Remembered device not used: OS re-authentication is unavailable: stdin is not a terminal`.

### OS sign-in (Windows 11)

Use the unsigned release zip on Windows 11 (build 22000 or later) with Windows Hello set up, and a remembered scratch directory. The goal never requires code signing, so each front end passes either by prompting or by reporting the check unavailable and falling back.

- [ ] Settings › Data & security shows "Require OS sign-in to unlock" below the Remembered device row, described as "Asks for Windows Hello before using the remembered key. Stops use of this app, not other programs that can read your saved credentials." Turning it on shows the Windows Hello prompt, owned by the app's window (it stays in front of that window), with the message "Use the remembered key to open your chats"; cancelling it leaves the switch off with the reason beside it, and verifying turns it on. If the app cannot run the check, the row is locked with the reason instead.
- [ ] Relaunch with OS sign-in on: the app shows the same prompt, owned by its window, before opening. Verifying opens the layout; cancelling it shows the passkey field with the inline "Remembered device not used: ..." line and no toast, and the passkey still unlocks.
- [ ] `admc` in Windows Terminal with OS sign-in on: `admc -d <dir> db sql "SELECT 1;"` shows the Windows Hello prompt over the terminal, and verifying runs the query; cancelling it prints `Warning: Remembered device not used: OS re-authentication was cancelled` and then asks for the passkey. If it cannot run the check, it prints `Warning: Remembered device not used: OS re-authentication is unavailable: ...` with the reason and then asks for the passkey instead. A prompt that stays hidden behind the terminal, or a command that never returns, fails this gate: note the Windows Terminal version, since its pseudo-console window is the prompt's owner.
- [ ] `admc` in a classic console (`conhost.exe`, for example started from the Run dialog with `conhost cmd`): the same as in Windows Terminal, either the prompt over the console or the unavailable warning.
- [ ] `admc` with no TTY, from `cmd`: `admc -d <dir> db sql "SELECT 1;" < NUL` (in PowerShell, `$null | admc -d <dir> db sql "SELECT 1;"`) shows no prompt anywhere and prints `Warning: Remembered device not used: OS re-authentication is unavailable: stdin is not a terminal`.
- [ ] With Windows Hello not set up for the account (or on a build older than 22000, if one is at hand), the Settings row is locked with the reason, and a gated directory falls through to the passkey with the "OS re-authentication unavailable: ..." notice after unlocking.
