# Floating menus implementation plan

**Goal:** Replace the launcher footer with the approved two floating controls. Preserve Mod+K, form shortcuts and confirmation ownership.

**Architecture:** GPUI owns the app menu and filtering; core validates panel clicks and routes Settings to the built-in command. No new dependencies.

- [x] Test filtering, bounded selection and stale panel clicks in cast-ui and cast-core. Run targeted Cargo tests before implementation.
- [x] Add session-bound Settings and revision-bound row click intents in cast-protocol and cast-core. Reuse normal activation.
- [x] Render themed floating controls and searchable panels in cast-ui/src/floating.rs and lib.rs. Test intent routing and modal guards.
- [ ] Visually verify both menus and mouse/keyboard interactions on macOS.
- [x] Run Cargo tests and inspect the diff. Leave existing local edits unstaged.
