# Bundled offline catalog

[catalog.json](catalog.json) is embedded in AeroCast. Browsing it needs no
account, package manager or network connection. Search **Extension Store** by
package ID or title. Open **Review Source** to check the exact code, version,
digest and, for extensions, the manifest and requested capabilities.

| Package ID | What you can do | Runtime |
| --- | --- | --- |
| `utc` | Show the current UTC timestamp, e.g. `2026-01-02T15:04:05Z`. | `/bin/sh`, `date` |
| `disk` | Check space on the filesystem containing your home directory. | `/bin/sh`, `df` |
| `cidr` | Enter `192.0.2.9/24` or `2001:db8::1/64` to see the subnet, first and last addresses and total address count. | Python 3 |
| `epoch` | Convert whole Unix seconds to UTC. Leave the field blank for now. | Python 3 |
| `base64` | Encode text as UTF-8 Base64 without including a trailing newline. | Python 3 |
| `url-encode` | Percent-encode one path segment or query value. AeroCast encodes the argument before dispatch. | Python 3 |
| `uuid` | Generate a random UUID v4. | Python 3 |
| `time-tools` | **Compare World Clocks** shows eight zones at the same instant. **Show ISO Calendar Week** gives the local week's number, Monday and Sunday. Reopen to refresh. | Node-compatible extension host |

## Setup

- **macOS and Linux:** After review, return to search and type `install <id>`,
  then confirm. Python commands use `/usr/bin/env -S python3 -I -B -X utf8`
  and only the standard library. Use Python 3.7+ and `env` with `-S` support.
  The extension contains two JavaScript modules, with no npm dependencies.
  Running extensions is subject to the host's runtime and trust checks.
- **Windows:** Review and confirm `install <id>` for any of the five Python
  commands. `update <id>` and `remove <id>` also require review. Use a
  private NTFS scripts directory under your user profile and a local
  `python.exe` on `PATH`. The two shell scripts and `time-tools` are
  review-only. See [Windows Store](../../docs/store.md#windows-store)
  for ownership, staging and local catalog requirements.

## Review notes

All scripts require explicit confirmation and use compact or full output.
The Python scripts consume literal arguments, the clock or OS randomness.
`disk` reads filesystem usage for `$HOME`; `utc` reads the clock.
`time-tools` uses the runtime clock and built-in time zone data. It declares
only two user-initiated views, with no requested capabilities or timers.
None of the bundled commands reads the clipboard, sends data over the
network or writes user files. **Copy Reviewed Python Source** is an explicit
Store action. Don't enter secrets in these text tools: argv may be visible
to other processes and results appear on screen.

The BLAKE3 values detect changes to the reviewed bytes; they are not author
signatures. For the package format and digest algorithm see
[Extension Store](../../docs/store.md). For interpreter and process policy
see [Script Commands](../../docs/SCRIPT_COMMANDS.md). The focused checks are
`cargo test -p cast-plugins-builtin --lib store::` and
`cargo test -p cast-plugins-builtin --test scripts`.
