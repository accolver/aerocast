# Search Browser

`builtin.browser` is off by default. Connect **one** running Chrome, Chromium
or Firefox profile on Windows, macOS or Linux. Edge is also supported on
Windows. No browser profile files, debugging port or database access are
required.

## Connect a profile on Windows

The Windows installer includes `aerocast-browser-host.exe` beside
`aerocast-daemon.exe`. It does not register a browser or enable any sources.
Run these commands from the checkout in a normal PowerShell window, as the
same Windows user who runs the browser and AeroCast. Python 3.13+ is needed
only for setup, to create private directories.

1. Run `py -3 integrations/browser/install.py chrome`. For Chromium or Edge,
   replace `chrome` in both commands with `chromium` or `edge`.
2. Open `chrome://extensions` (or `edge://extensions`), enable Developer mode,
   choose **Load unpacked** and select the printed extension directory.
3. Replace `EXTENSION_ID` with the ID shown on that page and run
   `py -3 integrations/browser/install.py chrome EXTENSION_ID`.
   Reload the extension, then [choose sources](#choose-sources).

For **Firefox**, run `py -3 integrations/browser/install.py firefox` and
load the temporary add-on as described [below](#firefox).

The registration step uses the default install location
`%LOCALAPPDATA%\Programs\AeroCast\aerocast-browser-host.exe`. For a custom
installation or a source build, append `--host` and the path to that
executable. For example, to build and register a local host:

```powershell
cargo build --locked --release -p cast-ipc --features server --bin aerocast-browser-host
py -3 integrations/browser/install.py chrome EXTENSION_ID --host .\target\release\aerocast-browser-host.exe
```

Registration points directly to that executable. Keep it in place or rerun
the registration step if you move it.

## Connect a profile on macOS or Linux

Run from the checkout with Python 3.9+ (standard library only). Use a native
desktop browser; sandboxed Snap/Flatpak packages may not see user-installed
native messaging hosts.

**Chrome / Chromium**

1. Run `python3 integrations/browser/install.py chrome` (use `chromium` in
   both commands for Chromium).
2. In `chrome://extensions` enable Developer mode, choose **Load unpacked**
   and select the printed extension directory.
3. Copy the extension's ID from the extensions page. Run
   `python3 integrations/browser/install.py chrome EXTENSION_ID`, replacing
   the final argument. This registers only that extension with the local host.
   Reload the extension.

### Firefox

On macOS or Linux, run `python3 integrations/browser/install.py firefox`.
On all platforms, open `about:debugging#/runtime/this-firefox`, choose **Load
Temporary Add-on** and select `manifest.json` in the printed extension directory.
Reload it after each browser restart; this checkout doesn't provide a signed add-on.

## Choose sources

Open the extension popup and grant only the sources you want. In
`~/.aerocast.toml` (`$HOME\.aerocast.toml` in PowerShell), enable the same
sources with **string** preferences. For example, to search open tabs and
bookmarks only:

```toml
[plugins."builtin.browser".preferences]
tabs = "true"
bookmarks = "true"
history = "false"
```

Reload AeroCast. Open **Search Browser** for current tabs, recent bookmarks
and/or recent history. Type to filter by title or URL. Enter focuses the
existing tab and its window, or opens the bookmark/history page in a new tab
in the connected browser. Window focus is subject to desktop policy.
Results are interleaved, up to 50 total. Search again if an action expires or
the tab navigates. If unavailable, verify that every configured source is
granted, close other connected profiles and click **Reconnect** in the popup.

## Actions

Select a result and press **⌘K** (Ctrl+K on Linux and Windows). Tabs offer reload,
pin/unpin and mute/unmute. Grant **Bookmarks** in the companion to add a
bookmark from a tab or history result. The optional **clipboard** permission
enables copying a title, URL or Markdown link. Copying is performed by the
browser, not by sending the destination to AeroCast.

If upgrading from version 1.0, rerun the installer above with the same profile
and extension ID, reload the companion, then enable the permissions you want.

## Privacy and removal

Only the dedicated view sends searches to the companion. It uses the public
tabs/windows, bookmarks and history APIs. It excludes private tabs, non-web
URLs and URLs with embedded credentials. The extension returns titles,
hostnames, source labels, available actions and single-use IDs. Full target
URLs stay in browser memory until you request an action such as copying a link.
The bounded result cache expires handles after one minute.
Titles, hosts and typed queries can themselves contain private information.
The integration does not log searches, store results, read cookies or session
files, or send searches to a network service.

Windows uses a local named pipe restricted to your user and desktop session.
The launcher checks the pipe owner and server session before sending a query;
the host rejects remote and cross-session clients. On macOS and Linux the
socket under `~/.aerocast-browser` is restricted to your OS account. Other
processes running as you within that boundary can request browser-granted
sources. Revoke permissions in the extension popup to disable access at the
browser and remove the preferences to hide the launcher command.

To uninstall, remove the extension, then:

- **Windows:** run `py -3 integrations/browser/install.py chrome --unregister`
  for each browser you registered, substituting its name. This removes the
  current user's native messaging registry entry. Delete
  `%LOCALAPPDATA%\AeroCastBrowser` after removing all registrations.
- **macOS / Linux:** remove the `local.aerocast.browser.json` registration
  printed during setup and the `~/.aerocast-browser` directory.

Companion tests: `node --test integrations/browser/background.test.cjs`
(Node 20+), `python3 -m unittest discover -s integrations/browser` and
`cargo test --locked -p cast-ipc --features server` (includes named pipe tests
on Windows). Rust plugin tests are in `crates/cast-plugins-builtin/src/browser.rs`.
