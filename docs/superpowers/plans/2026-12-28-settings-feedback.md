# Settings Feedback Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Keep Settings steady during reload, make the reload confirmation temporary, and soften hover and menu feedback.

**Architecture:** Refresh active Settings rows from the newly staged, in-memory Settings provider before publishing the reload snapshot. Use the daemon’s existing timed wakeup for expiry and GPUI-local state for animation.

**Tech Stack:** Rust, GPUI 0.3, existing macOS accessibility APIs.

**Spec:** `docs/superpowers/specs/2026-12-28-settings-feedback-design.md`

## Global Constraints

- Reload confirmation: top-right for 3 seconds; repeated successful reloads restart the timeout.
- Preserve Settings view, query, and scroll position; invalidate pre-reload action and search generations.
- Respect Reduce Motion. No whole-window animation, layout changes, or new dependencies.
- Keep current unstaged changes out of the UI fix’s commit and verification baseline.

## Review Focus

- Filtered Settings: preserve the query and match the selected setting by its key after refresh.
- Queued input: stale row intents must not act on new rows.
- Repeated reload and toast replacement: the first expiry must not clear the second reload or an unrelated toast.
- Repeated menu use: reopen replays the entrance; selection and unrelated renders do not restart it.
- Keyboard and Reduce Motion: menus remain immediately operable without animation; hover styling stays legible.

## Task 1: Keep Settings stable during reload

**Files:** `crates/cast-core/src/registry.rs`, `crates/cast-core/src/search_view.rs`, `crates/cast-daemon/src/system.rs`, `crates/cast-daemon/src/file_search_tests.rs`.

- [ ] Change the Settings reload regression to go through `BrainHost::commit_reload`, inspect the first committed snapshot without waiting for the search lane, and assert stable session/frame, retained query and selection, an updated value, and a new view generation. Run it red: `cargo test -p cast-daemon settings_shortcut_groups_rows_and_restores_the_selected_setting_after_reload`.
- [ ] At commit, use `active_search()` only for active `builtin.settings` and compute rows from the staged Settings provider using the current query and existing 100-row limit. Pass them into a Settings-specific `LauncherState` catalog-install path; keep the usual path for all other views. Reuse the search result reducer and selection by key; preserve session/frame identity and invalidate old query/view generations. Do not publish old actionable rows or an empty loading frame while waiting for the search worker.
- [ ] Run the regression green and run the related core and daemon reload tests. Include a stale-intent case and a filtered query case.

## Task 2: Time and position the reload confirmation

**Files:** `crates/cast-core/src/lib.rs`, `crates/cast-daemon/src/main.rs`, `crates/cast-daemon/src/system.rs`, `crates/cast-ui/src/lib.rs` and their existing test modules.

- [ ] Test with simulated time: visible at 2,999 ms, gone at 3,000 ms, replacement reload earns its full timeout, ordinary toast replacement cancels the deadline. Run red.
- [ ] Keep the deadline with the core toast lifecycle, clear it when the toast is removed or replaced, and have the daemon use it alongside its existing script deadline and publish on expiry. Render reload feedback in an inset, non-interactive top-right overlay; keep error and progress behavior unchanged.
- [ ] Run the expiry tests green and check the toast does not move content or block the search field.

## Task 3: Add local motion and verify

**Files:** `crates/cast-ui/src/lib.rs`, `crates/cast-ui/src/settings.rs`, `crates/cast-ui/src/floating.rs`, `crates/cast-ui/src/form_pickers.rs` as applicable, `CHANGELOG.md`.

- [ ] Add focused motion coverage for reduced-motion bypass and stable transitions across unrelated redraws. Keep hover feedback to a short color blend (~120 ms), and menu entrances to a local opacity transition (~150 ms). Use stable GPUI element IDs and existing hit targets; no per-frame timer when nothing is moving. Respect supported platform preferences and avoid motion when no preference can be read reliably.
- [ ] Run focused checks, then `cargo test --locked -p cast-core -p cast-ui -p cast-daemon`, `git diff --check`, and a native macOS pass if available: toggle a visible Settings row, time the toast, open menus repeatedly with mouse and keyboard, and check Reduce Motion. Record any unverified visual behavior.
- [ ] Append the user-facing changelog bullet. Review and commit only this fix after verification; integrate per `AGENTS.md` without staging existing work.
