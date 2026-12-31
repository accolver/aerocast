# Search Browser

`builtin.browser` is off by default. On macOS or Linux, connect **one** running
Chrome, Chromium or Firefox profile using the optional WebExtension. No browser
profile files, debugging port or database access are required.

## Connect a profile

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

**Firefox**

Run `python3 integrations/browser/install.py firefox`. In
`about:debugging#/runtime/this-firefox`, choose **Load Temporary Add-on**
and select `manifest.json` in the printed extension directory. Reload it after
each browser restart; this checkout doesn't provide a signed add-on.

## Choose sources

Open the extension popup and grant only the sources you want. In
`~/.aerocast.toml` enable the same sources with **string** preferences. For
example, to search open tabs and bookmarks only:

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

Select a result and press **⌘K** (Ctrl+K on Linux). Tabs offer reload,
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

The local socket under `~/.aerocast-browser` is restricted to your OS account.
Other processes running as you can request browser-granted sources through it.
Revoke permissions in the extension popup to disable access at the browser,
and remove the preferences to hide the launcher command. To uninstall, remove
the extension, the `local.aerocast.browser.json` registration printed during
setup and the `~/.aerocast-browser` directory.

Companion tests: `node --test integrations/browser/background.test.cjs`
(Node 20+). Rust plugin tests are in `crates/cast-plugins-builtin/src/browser.rs`.
