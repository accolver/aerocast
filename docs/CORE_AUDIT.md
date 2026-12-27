# AeroCast core audit — `d7b3917`

## Remediation

The findings below describe the original revision. The follow-up changes address
all eight findings:

- `cast-core/src/catalog.rs` validates ownership and uniqueness, binds rendered
  items to generational entry IDs, and merges inline results with cached
  rankings. `QueryTicket` scopes results to session, frame, generation and epoch.
  Script keys now include their directory; old basename-only frecency records
  and aliases are not automatically reassigned to potentially different files.
- `cast-core/src/registry.rs` resolves authorized replacements and installs a
  staged catalog. The daemon rebuilds providers before swapping live policy.
  A reload invalidates pending actions and starts a fresh visible session if
  the overlay was open. Changing the global hotkey requires a restart.
- `cast-daemon/src/workers.rs` routes UI requests to a single state owner,
  dispatches blocking work on bounded queues, and invalidates completions on
  lock or reload. Script execution drains both pipes concurrently within the
  timeout. Lock cancellation also stops running scripts.
- Linux observes logind's `LockedHint` and treats an unavailable session as
  locked. macOS samples the CoreGraphics session dictionary every 200 ms.
  UI purge and clipboard messages share an epoch gate. Verify a real desktop
  lock/unlock cycle on both platforms before release; the regression tests
  simulate events and the macOS check is a cross-compile.
- Detail Enter and panel selection use the same action target. Regression
  coverage lives in `cast-core/src/tests/lifecycle.rs` and the affected crates.

To measure core search separately from the GUI and platform services:

```sh
cargo test --release -p cast-core --test query_latency -- --ignored --nocapture
```

## Original assessment

**Verdict:** Keep the deterministic state/effect model. Fix command identity and
the daemon's execution boundary before expanding the provider ecosystem. Do not
rely on session-lock privacy until the native event path is tested end to end.

Scope: `cast-core`, its plugin/config/protocol contracts and the daemon, GPUI
and native backend paths that enforce them. Criteria: PRD FR-0, FR-1, FR-2,
FR-4, FR-6, FR-8 and TDD §§3, 4.3, 6.3. References below are relative to
`crates/` at the audited revision. No native desktop, latency benchmark,
storage internals or sandbox verification was performed.

## High priority

### 1. A selected script can run a different file (I3, I6; reproduced)

`cast-plugins-builtin/src/lib.rs:415–452` derives script keys from the basename
across all configured directories. `cast-core/src/lib.rs:306–321, 1080–1155,
1320–1338` accepts duplicate keys, renders the key as item ID, then searches
the entire catalog again for the first matching key. A probe inserted Alpha
and Bravo with the same key, filtered to Bravo alone and activated Run.
The effect contained `Alpha/run.sh` instead of `Bravo/run.sh`. No process was
launched. This can also mix displayed action metadata with another payload.

Give scripts a stable directory-qualified identity. Reject duplicate or
wrong-owner keys at ingestion across catalog and inline results. Bind each
rendered target to its exact source entry and revision; invalidate pending
actions if that binding changes. Test both insertion orders, filtered and
unfiltered selection, duplicate quicklink IDs and replacement during confirmation.

### 2. Blocking work runs on the UI callback (TDD §6.3; source trace)

`cast-ui/src/lib.rs:102–104` invokes a callback synchronously. In
`cast-daemon/src/main.rs:82–133, 523–526` it locks the brain and runs storage
and plugin effects before returning. `cast-plugins-builtin/src/lib.rs:488–542`
waits for script exit before draining either pipe. A full pipe can stall the
child until timeout; a descendant holding a pipe open can keep the subsequent
read waiting beyond that timeout. UI input and IPC need the same brain.

Use one state owner with bounded input and completion queues. Dispatch I/O to
workers; drain both streams concurrently, cap retained bytes while continuing
to drain, and cover process cleanup and reads with a deadline. Test with a
slow fake store and a child writing more than pipe capacity to both streams.
Escape and lock must remain responsive while work is pending.

### 3. Lock protection stops at the core boundary (I4, I8, I11; source trace)

`cast-core/src/lib.rs:447–460` handles a lock when called, but the daemon
does not call it. `cast-backend-linux/src/lib.rs:317` and
`cast-backend-macos/src/lib.rs:134` return `false` unconditionally.
`cast-daemon/src/main.rs:201` ignores worker termination.
`cast-protocol/src/lib.rs:328–330` carries no epoch on clipboard writes;
`cast-ui/src/lib.rs:71–99` replaces the snapshot on purge but leaves queued
clipboard text intact and accepts equal-epoch snapshots.

Wire initial lock state and lock/unlock events first. Define a fresh unlock
epoch distinct from the purged epoch, invalidate outstanding work, purge the
clipboard queue and reject stale completions at consumption. Test startup
locked, queued write → lock → drain, delayed snapshot → unlock, and first
valid post-unlock render. Verify real events separately on each backend.

### 4. Reload acknowledges plugin policy it hasn't applied (I11; source trace)

`cast-daemon/src/main.rs:294–304` assigns `state.config` directly. Enabled
flags and priority were captured during registration (`cast-core/src/lib.rs:
290–302`); quicklinks, scripts and AeroGrid retain startup config copies
(`cast-plugins-builtin/src/lib.rs:28–46`). Disabling scripts on reload can
leave their old commands executable. The daemon also calls every built-in's
`root_items` at startup and `inline_query` per edit before filtering results.

Stage a validated registry, providers and catalog together, then atomically
swap them through a core transition. Make config and registry mutation private.
Check eligibility before invoking providers and again before dispatching a
pending effect. Test disabling a plugin with confirmation open, changing a
quicklink destination, and rollback on invalid config.

## Before asynchronous and external providers

### 5. Query generations repeat across sessions (I8; reproduced)

`cast-core/src/lib.rs:325–345, 389–400, 700–710, 816–830`: show allocates
then increments; edits and Escape increment then allocate. Show → edit →
hide → show produced `QueryGen(3)` for both the old edit and new empty query.
The completion guard compares only that generation. Current built-ins run
synchronously; a delayed provider could populate the next session.

Use one allocator and require session, frame, query and lock identity on
completion. Deliver an old result after reopen and assert the snapshot is
unchanged. Include Escape, detail navigation and lock/unlock in the sequence.

### 6. Plugin replacement state is sticky (I11; reproduced)

`cast-core/src/lib.rs:64–96, 290–302` only inserts into `superseded`.
Register A, enable B replacing A, then register B disabled: A remains inactive.
An enabled replacement can suppress A even before B is authorized. Removing
entries on suppression also leaves no catalog to restore automatically.

Derive effective providers from the current authorized registry. Reject
cycles and ambiguous replacements; repopulate restored entries and invalidate
stale inline results and pending confirmations in the same transition.
Test replacement removal, grant changes and registration order.

## Interactive search and navigation

- **Repeated ranking:** `cast-daemon/src/main.rs:67–90` submits each provider
  result separately, including `None`. `cast-core/src/lib.rs:325–353,
  1227–1378` rescans and sorts on each accepted submission after the edit
  already ranked the catalog. With eight active built-ins this can mean nine
  ranking passes per edit. Batch synchronous results, reuse ranked catalog
  rows for inline-only updates, and measure p99 at 10k entries against the
  2 ms interactive budget. This is a code-path count, not a timing result.
- **Detail action panel:** `cast-core/src/lib.rs:900–913, 971–993` gives
  Detail actions no target, then requires a target to run the selection.
  Direct Enter uses a synthetic `detail` ID (`cast-ui/src/lib.rs:487–497`).
  Model frame and item targets explicitly. Assert both routes emit exactly
  one identical clipboard effect and reject a stale frame.

## Verification and sequencing

`cargo test --locked -p cast-core -p cast-plugin-api -p cast-config -p cast-protocol -p cast-plugins-builtin`
passed 10 unit tests (four in core, none in protocol). Three temporary
core probes independently failed as described in findings 1, 5 and 6.
The existing property test (`cast-core/src/lib.rs:1960–2028`) uses one entry
and eight operations; it never activates a command, changes registry state
or delivers a delayed completion.

Start with permanent regression cases for identity and lifecycle. Preserve
the injected clocks and typed effects. Separate registry/catalog resolution,
navigation and clipboard policy behind `LauncherState` transitions, then
move effect execution off the UI thread with epoch checks in place. Gate
provider expansion on the lifecycle tests and measured query latency.
