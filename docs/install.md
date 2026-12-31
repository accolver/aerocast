# Install and update AeroCast

Download an installer and `SHA256SUMS` from the **same** [GitHub release](https://github.com/accolver/aerocast/releases).
Choose a version marked **Pre-release** only if you want a test build.
If a release has no installer for your system, use [the source instructions](#build-from-source).

| System | Download | Requirements |
| --- | --- | --- |
| Windows | `AeroCast-…-windows-x64-setup.exe` | Windows 10/11 x64, Direct3D 11, current graphics driver |
| macOS | `AeroCast-…-macos-arm64.dmg` | Apple silicon, macOS 13+, Metal |
| Linux | `aerocast_…_amd64.deb` | Ubuntu 24.04 or compatible amd64 desktop, glibc ≥ 2.39, Vulkan driver, X11 or Wayland |

**Updates are manual.** Check [Releases](https://github.com/accolver/aerocast/releases)
for a newer version, review its notes, back up your settings, and close
`aerocast-daemon` before replacing it. Hiding the overlay keeps the daemon
running. Use the same install method for each upgrade. The installers replace
application files and leave your home directory settings (`~/.aerocast.toml`,
`$HOME\.aerocast.toml` on Windows) and personal data in place.

## Check the download

In a directory containing just the selected installer and its checksum file,
run the command for your system. Compare the **entire** hash next to the exact
filename; stop on any mismatch.

```powershell
# Windows PowerShell
Get-FileHash .\AeroCast-*-windows-x64-setup.exe -Algorithm SHA256
Get-Content .\SHA256SUMS
Get-AuthenticodeSignature .\AeroCast-*-windows-x64-setup.exe
```

```sh
# macOS
shasum -a 256 AeroCast-*-macos-arm64.dmg
cat SHA256SUMS

# Linux
sha256sum -c --ignore-missing SHA256SUMS
```

Checksums detect damaged files. If `SHA256SUMS.asc` is present, verify it
with `gpg --verify SHA256SUMS.asc SHA256SUMS` using the maintainer's public
key and a fingerprint obtained independently. Signing is optional for test
builds. For a release advertised as signed, require a **Valid** Windows
signature or a successful macOS Gatekeeper check. If your system blocks an
unsigned download, build locally or choose a signed release.

## Windows

1. Run the installer as your normal account. It installs the launcher, CLI and
   optional [browser host](browser.md) in `%LOCALAPPDATA%\Programs\AeroCast`
   by default. No administrator prompt or system-wide PATH change is needed.
2. Open **AeroCast** from Start. Use PowerShell for the CLI:

   ```powershell
   $cast = "$env:LOCALAPPDATA\Programs\AeroCast\aerocast.exe"
   & $cast status --json
   & $cast doctor
   & $cast toggle
   ```

3. To upgrade, end `aerocast-daemon.exe` in Task Manager, run the new setup
   using the same Windows account and installation folder, then reopen AeroCast.
   Check the version in `status --json`. Remove it via **Settings → Apps →
   Installed apps → AeroCast**.

Windows support is experimental. If the configured shortcut conflicts with
another program, use Start or `& $cast show`. If Windows reports a missing
`VCRUNTIME140.dll`, install Microsoft's [x64 Visual C++ Redistributable](https://aka.ms/vc14/vc_redist.x64.exe).

## macOS

1. Open the DMG, drag **AeroCast.app** to **Applications**, eject the disk
   image, then launch the installed copy. To upgrade, quit `aerocast-daemon`
   in Activity Monitor, repeat the copy and choose **Replace**.
2. Grant Accessibility, Automation, Contacts or Calendar access in **System
   Settings → Privacy & Security** only for features you use. The app runs as
   a menu-bar accessory. Its CLI is inside the bundle:

   ```sh
   app=/Applications/AeroCast.app
   codesign --verify --deep --strict --verbose "$app"
   spctl --assess --type execute --verbose "$app"  # signed, notarized releases
   "$app/Contents/MacOS/aerocast" status --json
   "$app/Contents/MacOS/aerocast" doctor
   "$app/Contents/MacOS/aerocast" toggle
   ```

3. To uninstall, quit the daemon and move the app to Trash.

## Linux

In your downloads directory, with just one AeroCast package present:

```sh
sudo apt install ./aerocast_*_amd64.deb
```

Open **AeroCast** in your desktop's applications menu, or run
`aerocast-daemon` in a desktop terminal. In another terminal run:

```sh
aerocast status --json
aerocast doctor
aerocast toggle
```

If the global hotkey isn't available on your compositor, bind a desktop
shortcut to `/usr/bin/aerocast toggle`. Start `aerocast-daemon --hidden` as a
desktop login application if you want the daemon ready at sign-in. A running
desktop session with logind, session D-Bus and a compatible GPU driver are required;
install your distribution's desktop portal for portal-based features.

To upgrade, stop the daemon (Ctrl+C in its terminal or use System Monitor),
install the new `.deb` with the same `apt install` command and launch again.
Use `sudo apt remove aerocast` to uninstall. If switching from a prototype
install, first stop and disable the user service and move aside the old
`~/.local/bin/aerocast*` binaries and user desktop entry so they do not
shadow the packaged copies. `command -v aerocast` should show `/usr/bin/aerocast`.

## Verify the desktop

`status --json` should show the expected version; `doctor` reports desktop
capabilities. Run `show`, type the name of an installed app, confirm results
appear, press Escape to dismiss, and try `toggle` twice. The default shortcut
is Alt+Space (Option+Space on macOS); OS shortcuts can take precedence.
If the CLI can't reach the daemon, start it in the **same user session** and
retry. The CLI is a controller; launching it alone does not start the overlay.

## Build from source

Use a checkout of the desired tag, **current stable Rust** with Cargo (Rust
2024 edition; [rustup](https://rustup.rs/)), and the native toolchain below.
Run these commands at the repository root. No package signing tools are
needed to run from source.

- **macOS:** install Xcode and its command-line tools, then
  `bash scripts/run-mac-prototype.sh`. It builds release binaries and starts
  the daemon. Use `./target/release/aerocast doctor` in another terminal.
- **Ubuntu/Debian:** install the build dependencies below. The script also
  supports Fedora/Bazzite, X11 and Wayland.

  ```sh
  sudo apt install build-essential pkg-config libfontconfig1-dev libwayland-dev \
    libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libvulkan-dev libssl-dev
  bash scripts/run-linux-prototype.sh
  ```

  Use `--build-only` to compile without starting the daemon, or `--hidden`
  to start hidden. On immutable **Bazzite**, install Distrobox with a working
  container runtime, then use `bash scripts/run-linux-prototype.sh --distrobox --build-only`
  followed by `bash scripts/install-bazzite-prototype.sh`. The installer
  copies existing binaries, so repeat **both** steps for upgrades. It creates
  a desktop entry and a user service; enable it with
  `systemctl --user enable --now aerocast.service` and restart it after updates.
  See [Bazzite testing](BAZZITE_TESTING.md) for host packages and shortcuts.
- **Windows:** install the x64 MSVC Rust toolchain, Visual Studio Build Tools
  with **Desktop development with C++**, and the Windows SDK including
  `fxc.exe`. Build in a Developer PowerShell:

  ```powershell
  cargo build --release -p cast-cli -p cast-daemon -p cast-ipc --features cast-ipc/server
  Start-Process .\target\release\aerocast-daemon.exe
  .\target\release\aerocast.exe doctor
  ```

For installer builds, CI checks and release verification see [Releasing](releasing.md).
