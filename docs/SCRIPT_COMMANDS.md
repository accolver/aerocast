# Raycast v1 script commands

Put UTF-8 scripts in a trusted directory and reload config after adding or
changing files. Linux and macOS require an executable file. On Windows,
see [Windows Script Commands](#windows-script-commands) below. The
[offline Store catalog](../examples/store/README.md) includes ready-to-review
commands. Example configuration:

```toml
[scripts]
directories = ["~/.config/aerocast/scripts"]
default-timeout-secs = 30 # 1–300
```

On Linux or macOS save as `~/.config/aerocast/scripts/greet.sh`, then `chmod +x` the file:

```sh
#!/bin/sh
# @raycast.schemaVersion 1
# @raycast.title Greet
# @raycast.packageName Examples
# @raycast.mode compact
# @raycast.icon 👋
# @raycast.needsConfirmation true
# @raycast.argument1 {"type":"text","placeholder":"Name","optional":true}
# @raycast.argument2 {"type":"dropdown","placeholder":"Tone","data":[{"title":"Formal","value":"Hello"},{"title":"Casual","value":"Hi"}]}
printf '%s, %s!\n' "$2" "${1:-friend}"
```

Find **Greet** in the launcher and press Enter. Confirmation shows the script
path, starts on Cancel, and requires explicit focus (Tab or arrows) and at
least 500 ms before Enter can confirm. In the form, use Tab/Shift+Tab to
move, arrows to cycle dropdown choices, Backspace to delete, Enter to run,
and Esc to cancel. Ctrl+C or Esc stops a foreground run. Hiding, locking and
reloading also cancel work. The form is keyboard driven; there is no clipboard
paste, cursor editing or IME composition in this input path.
If private input overflows the launcher queue, the form clears all values
and blocks further typing and submission until Esc. Cancellation uses a
session- and form-specific signal independent of that queue.

## Windows Script Commands

Open **Extension Store**, review a bundled Python command, then type the
suggested install command (for example, `install uuid`) and confirm. To
create a command yourself, save the following UTF-8 example for Python 3.7+
as `%USERPROFILE%\.config\aerocast\scripts\greet.py` and reload:

```python
# @raycast.schemaVersion 1
# @raycast.title Greet
# @raycast.mode compact
# @raycast.needsConfirmation true
# @raycast.argument1 {"type":"text","placeholder":"Name"}
import sys
print("Hello, " + sys.argv[1])
```

- Use absolute local drive paths or `~/…` in config. File and directory
  reparse points (including junctions and app execution aliases), alternate
  streams, device names and UNC paths are rejected. Use a trusted local
  interpreter installation and `PATH`.
- `.py` uses `python.exe -I -B -X utf8`; `.js` and `.ts` use `node.exe --`
  (TypeScript needs a compatible Node version). `.ps1` uses `pwsh.exe` or
  the Windows system `powershell.exe` with
  `-NoLogo -NoProfile -NonInteractive -File`. Execution policy still applies.
  Arguments follow the script path as individual process arguments. The
  interpreter may apply its own parameter rules, especially PowerShell.
- AeroCast ignores interpreter paths in file contents. It never uses a shell
  command string, `py.exe`, a file association or a batch launcher. `.sh`,
  `.cmd` and `.bat` are not indexed; `allow-windows-batch` does not enable
  execution. Windows always requires confirmation, including when a script
  omits that tag. Inline mode and automatic refresh are unavailable.
- Windows additionally passes `SystemRoot`, `USERPROFILE`, `TEMP` and `TMP`
  when defined. The child starts suspended and only runs after assignment
  to a kill-on-close Job Object. Completion, cancellation and timeout end
  remaining job members. If assignment fails, the command fails.
- The [Windows Store](store.md#windows-store) manages supported Python scripts
  in a private NTFS scripts directory under your profile, including updates
  and offline removal. The `aerocast-store-` prefix is reserved: edited,
  unstamped or unsafe managed files are skipped on reload. For a separate
  editable script, choose **Copy Reviewed Python Source** and save it with
  your own name. The Store cannot install batch files or extensions on Windows.

## Contract

- Discovery is nonrecursive, at startup and config reload. Duplicate roots
  collapse by canonical path. Regular files only, no file symlinks,
  up to 4 MiB. Put tags in a leading comment block within 256 lines; supported
  prefixes are `#`, `//`, `--`, `::` and `REM `. A script body is not scanned
  for metadata. `schemaVersion 1`, `title`, and `mode` are required.
- `description` or `packageName` supplies the subtitle; package and `author`
  are indexed. Short glyphs use `iconDark` then `icon`. Image assets and
  `authorURL` are metadata only; no downloads or URL actions.
- `argument1` through `argument3` must be consecutive. Types are `text`,
  `password` and `dropdown` (nonempty `data` with string `title` and `value`).
  Optional empty positions remain `""`. `percentEncoded: true` encodes UTF-8
  bytes per RFC 3986. Each input is limited to 8192 bytes before encoding.
  Exceeding the limit clears that field and blocks submission until Backspace
  acknowledges the error. Validation focuses the offending field. Search
  text never becomes an argument.
- Password input uses redacted, zeroizing `SecretString`s, a private local
  edit channel, and bullet-only snapshots. No argument values are saved in
  frecency, CLI status or logs. Both child output streams are discarded for
  any password schema, including failures. The supervisor kills remaining
  process-group members on password-script exit, including successful exits.
  **Raycast v1 passes passwords in
  argv, visible to OS process inspection while the script runs.** The script
  itself has the user's privileges and can record or disclose its arguments.
- The launcher executes the absolute path directly on Unix or passes it to
  the selected Windows interpreter, with argv and null stdin.
  The working directory defaults to the script parent; `currentDirectoryPath`
  can be absolute, relative to the parent or home-relative (`~`, `~/…`).
  Inherited environment: `PATH HOME USER LANG LC_ALL TERM TZ` when defined.
  Added: `AEROCAST_SCRIPT=1`, `AEROCAST_SCRIPT_PATH`, `AEROCAST_SCRIPT_TITLE`,
  `AEROCAST_VERSION`. The executable, configured root, header and content hash
  are rechecked before dispatch. This is not a sandbox or an atomic binding
  between the last file check and OS execution. Use directories only trusted
  users can change. The supervisor kills remaining Unix process-group members
  on cancellation, timeout and normal completion, even if they redirect both
  streams. Descendants
  that deliberately leave it are outside that guarantee.
- `fullOutput` shows live stdout/stderr then a detail with exit code and
  grouped streams. `compact` shows the last nonblank retained stdout line;
  `silent` gives a success HUD. Failures show an error. Retention is bounded
  to the first 256 KiB per stream (180 characters for a compact result).
- On Unix, `inline` updates the search subtitle and forbids confirmation and arguments.
  With `refreshTime` (`10s` minimum, units `s/m/h/d`), up to ten scripts in
  path order automatically run on show when stale, then after the interval
  from completion. Hidden overlays stop the timers and cancel in-flight work.
  Cancellation keeps the slot occupied until the supervisor acknowledges
  termination, then starts the full interval. Manual activation of a scheduled
  script respects the same deadline. Reloading retains outstanding slots
  until termination, but only currently scheduled commands receive deadlines.
  Others run manually. Auto-refresh scripts run **without prompting**.

Script Commands are launched through the launcher, with no CLI script RPC.

## Verification (Linux)

Used `node /home/openchamber/packages/web/build/bin/heavy.cjs wait LABEL` then
`node /home/openchamber/packages/web/build/bin/heavy.cjs claim TICKET -- env … cargo …`
with `RUST_FONTCONFIG_DLOPEN=1`, `CARGO_TARGET_DIR=$PWD/target`, and both
`LIBRARY_PATH` and `LD_LIBRARY_PATH` set to
`/tmp/opencode/cast-libs/usr/lib/x86_64-linux-gnu`.

1. Before implementation, `cargo test --offline -j 3 -p cast-script -p cast-plugins-builtin --test v1 --test scripts --no-fail-fast -q`
   exited 101: all six failed. `1🕑` panicked on a UTF-8 boundary, `argument1 null`
   parsed, author was null, discovery returned two files instead of one, a
   replaced file ran, and argv/context produced `1:1:` instead of `0:1:Test`.
2. An additional heredoc regression failed against the first implementation:
   comment text inside a shell heredoc was mistaken for a header.
3. After fixes, with `CARGO_PROFILE_TEST_DEBUG=0`,
   `cargo test --offline -j 3 -p cast-script -p cast-plugins-builtin -p cast-daemon -p cast-ui -p cast-core --no-fail-fast -q`:
   37 passed, 1 ignored (manual release latency measurement). Includes GPUI
   keyboard routing, mock-backend launcher state with real Unix processes,
   descendant cancellation, lock fencing, password output suppression,
   argument injection attempts, inline scheduling, timeout and pipe pressure.
   No graphical desktop or macOS runtime was exercised.

### Adversarial review follow-up

With the same environment and heavy-run reservations, `cargo test --offline
-j 3 -p cast-daemon --quiet workers::scripts` initially failed six new tests:
lost Tab exposed input in a plain field; saturated cancellation and password
descendants each left marker files; hide/show reclaimed an active refresh;
oversize submitted a prefix; validation focused the wrong argument. After
the fixes the previous password test timed out because its extra Tab now
moved away from the automatically focused password. Updated it to assert
the new focus and added a cross-reindex ten-slot and deadline test. The
five-package command above then passed **44 tests, 1 ignored** on Linux.

Re-review: the same focused daemon command failed two additional tests.
An hourly inline script reloaded as compact stayed blocked after cancellation
acknowledgement; a redirected child wrote a marker after successful compact
exit. Both regressions passed after the fixes, with **46 passed, 1 ignored**
in the five-package Linux suite.
