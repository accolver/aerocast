# Desktop releases

## CI and release gates

[CI](../.github/workflows/ci.yml) runs for pull requests and pushes to `main`.
It resolves dependencies once (using the repository lockfile if present),
retains that `Cargo.lock` as an Actions artifact and uses `--locked` in the
build and test jobs. Without a committed lockfile, independent runs can
resolve different dependency versions. Keep the release run's lockfile.

- Run `cargo +stable run --locked -p xtask -- verify-deps` for dependency and
  boundary checks. The native matrix builds and tests the full workspace on
  Ubuntu 24.04 x64, macOS 15 arm64 and Windows Server 2025 x64. This includes
  tests gated on the actual target OS. Linux also runs a Node extension
  inside Bubblewrap and verifies that it cannot read a host test file,
  modify its package or connect to a host loopback server. When Ubuntu's
  AppArmor policy blocks user namespaces, this step temporarily grants that
  permission to `/usr/bin/bwrap` on the disposable runner only.
- `packaging/smoke.py` starts the compiled daemon hidden, waits for the CLI
  to connect over a private Unix socket or Windows named pipe, checks the
  version and hidden state, runs diagnostics, and exercises show, hide and
  toggle. On Windows, CI checks the real popup's visibility, second-launch
  handoff and hotkey registration/conflicts on the disposable runner.
  Linux also checks the actual X11 window class under Xvfb with
  D-Bus and Mesa's software Vulkan driver. The isolated X server has no
  login session, so a private D-Bus fixture supplies the unlocked logind
  session ID and lock state. A hosted Mac reporting no
  compatible Metal device emits a warning after the IPC checks.
- `bash packaging/query-latency.sh` runs the ignored release `cast-core`
  `query_latency` target three times on Linux. At least two trials must meet
  `CAST_QUERY_P99_US=4000` for the 10k ASCII and mixed Unicode workloads.
  This is a shared-runner regression ceiling, not the interactive performance
  target. Compare the median/p95/p99 measurements in the Actions summary
  before changing it. Build failures and unrelated test failures fail CI.

### Measure interactive search

Start a release build of the daemon from a terminal with
`RUST_LOG=aerocast_latency=trace` (PowerShell: `$env:RUST_LOG = 'aerocast_latency=trace'`).
Type and erase a mix of ASCII and accented queries in the launcher. Each
`search edit to paint: … us` sample starts when the editor submits a search
and ends when GPUI paints the frame with the acknowledged results. Only
the elapsed time is recorded. If several edits share one frame, only the
latest counts. This includes frame scheduling, but excludes GPU presentation
and later updates from asynchronous providers.

The Linux release job uses the installed binaries on a **private Xvfb
display**. It adds 10,000 temporary desktop entries, checks discovery,
types and erases a search over 240 edits, and reports median, p95 and p99.
On a dedicated runner, use `CAST_PAINT_P95_US=8000` to enforce the 8 ms
target. Shared release runners report timings without a hardware-dependent
cutoff. To repeat this check locally with the CI dependencies:

```sh
dbus-run-session -- xvfb-run -a /usr/bin/python3 packaging/linux/desktop.py target/release --measure-paint
```

To separate UI scheduling from search work, run the headless dispatch test:

```sh
cargo test --release -p cast-daemon keystroke_latency -- --ignored --nocapture
```

It measures the UI mailbox round trip through the daemon on 600 edits.
Set `CAST_KEYSTROKE_P99_US` on a dedicated runner to enforce a local budget.

## Rehearse without publishing

In **Actions → Desktop release → Run workflow**, choose the branch or tag and
leave **publish** unchecked. This runs CI, builds release binaries and makes
the installers on fresh native runners. It uses the `preview` environment
without signing credentials; macOS gets an ad hoc local signature. Download
the combined `AeroCast-<version>` workflow artifact, extract it, and follow
[Install and update](install.md). GitHub Actions artifact ZIP files themselves
are not installers.

The [release workflow](../.github/workflows/release.yml) verifies the `.deb`
by installing it with APT, the DMG by mounting and copying the app, and the
Windows setup by silently installing it twice with a stale executable between
runs. It runs the desktop smoke against the installed binaries, checks the
Windows uninstall entry and exercises removal on Windows and Linux.

Before tagging, also test an upgrade **from the previous release** in a
disposable user account on each OS. Save a shortcut preference, quit the old
daemon, upgrade, open the app from the native launcher and verify the
preference and CLI version. Check real GPU rendering, search, keyboard
focus, global shortcuts and dismissal. Test both Wayland and X11. Check
Gatekeeper and SmartScreen with signed downloads. Hosted smoke tests do not
cover OS permission prompts, a physical GPU or an actual version migration.

## Signing setup

Restrict the GitHub `release` environment to protected version tags and
trusted reviewers. Protect the corresponding tags against modification.
Keep credentials in that environment's **secrets**, never in the repository
or workflow inputs. The build/test workflow receives no signing secrets.
Only the final publishing job has `contents: write`.

| Optional credentials | Result |
| --- | --- |
| `WIN_CERTIFICATE_BASE64`, `WIN_CERTIFICATE_PASSWORD` | Base64-encoded password-protected PFX with one code signing key. Windows SDK SignTool signs and timestamps the daemon, CLI, browser host, Inno uninstaller and installer. |
| `MAC_CERTIFICATE_BASE64`, `MAC_CERTIFICATE_PASSWORD` | Base64-encoded Developer ID Application `.p12` and password. The packaging script imports it into a temporary keychain and signs the CLI, hardened app and DMG. |
| `MAC_NOTARY_KEY_BASE64`, `MAC_NOTARY_KEY_ID`, `MAC_NOTARY_ISSUER` | Base64-encoded App Store Connect team API `.p8` key, its key ID and issuer UUID. Requires the Developer ID pair. Submits the DMG with `notarytool`, staples and validates the ticket. |
| `GPG_PRIVATE_KEY`, `GPG_PASSPHRASE` | ASCII-armored private signing key (not base64) and its passphrase, if any. Signs `SHA256SUMS` covering all installers, including Linux. Distribute the public key and fingerprint independently. |

Use single-line base64 for binary secrets. Missing complete sets leave the
corresponding artifacts unsigned or unnotarized; partial sets and signing
failures stop the release. Verify the environment configuration before
tagging a public release. After publication state the signing/notarization
status in the release notes.

## Publish

1. Set `[workspace.package].version` in `Cargo.toml` and prepare the release
   notes. Use `X.Y.Z` or `X.Y.Z-alpha.1` style versions. Review CI and the
   rehearsal for the exact commit.
2. **Pushing a matching `v<version>` tag starts publication.** For example,
   for version `0.2.0-alpha.1` the tag must be `v0.2.0-alpha.1`. Alternatively
   select an existing matching tag in **Run workflow** and explicitly check
   **publish**. Publishing from a branch or a mismatched tag fails.
3. Approve the protected environment jobs after checking the tag and commit.
   The workflow builds `AeroCast-<version>-macos-arm64.dmg`,
   `AeroCast-<version>-windows-x64-setup.exe` and `aerocast_<version>_amd64.deb`.
   It verifies `SHA256SUMS`, optionally includes `SHA256SUMS.asc`, rechecks
   the original tag commit, and creates a GitHub release with generated
   notes. A hyphenated version is marked as a prerelease.
4. Download the published assets and check the hashes and signatures.
   Inspect a failed run and any draft before retrying. The workflow does
   not overwrite an existing release. Fix already published builds with
   a new version and tag.

## Local reproduction

Use the [native build prerequisites](install.md#build-from-source) plus
Python 3, Bash on Unix and PowerShell on Windows. Before running `--locked`
commands, use the `Cargo.lock` from CI or run `cargo +stable generate-lockfile`
if none exists. From the repository root:

```sh
cargo +stable run --locked -p xtask -- verify-deps
cargo +stable build --locked --workspace
cargo +stable test --locked --workspace
cargo +stable build --locked --release -p cast-cli -p cast-daemon
```

For an exact match use `RUST_FONTCONFIG_DLOPEN=1` on Linux or
`MACOSX_DEPLOYMENT_TARGET=13.0` on macOS **before** building. Run the smoke
script only in a disposable desktop account; it starts a real daemon. On
Linux install the packages in `packaging/linux/dependencies.sh` and run:

```sh
export VERSION=0.2.0-alpha.1  # match Cargo.toml
dbus-run-session -- xvfb-run -a /usr/bin/python3 packaging/linux/desktop.py target/release
bash packaging/query-latency.sh
bash packaging/linux/package.sh
dpkg-deb --info target/dist/*.deb
```

For Windows and macOS, run `bash packaging/icons.sh` on Ubuntu with
`librsvg2-bin` and `imagemagick` and copy `target/icons/` to the same path on
the packaging machine, or use the workflow's `icons` artifact.

```sh
# macOS with Xcode, iconutil, codesign and hdiutil
export VERSION=0.2.0-alpha.1
bash packaging/macos/package.sh
bash packaging/macos/verify.sh target/dist/*.dmg
```

```powershell
# Windows with Inno Setup 6.7.4 and the Windows SDK
$env:VERSION = "0.2.0-alpha.1"
.\packaging\windows\package.ps1  # -Compiler <path-to-ISCC.exe> if needed
.\packaging\windows\verify.ps1   # installs, modifies and uninstalls a test copy
```

Use a clean `target/dist/` for each build. The package scripts read release
executables from `target/release/`. The versioned Debian filename keeps the
Cargo version; the package metadata uses `~` before a prerelease so APT
orders it before the final release. Keep the Windows `AppId`, per-user
installation mode and macOS bundle identifier stable across upgrades.
