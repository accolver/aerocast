# Screenshots

Search for `screenshot` in the launcher. Press Enter on one of these commands:

- **Capture Screenshot of Region** — drag to select an area. Escape cancels.
- **Capture Screen** — save the main display on macOS or the desktop on Linux, which can include multiple monitors.
- **Annotate Screenshot** — select an area, then use Preview’s Markup tools on macOS or the Linux editor’s drawing tools. Save your edits in the editor. The original capture is saved before the editor opens, even if you quit without editing.
- **Copy Text from Screen (OCR)** — select an area to recognize text locally and send it to the system clipboard. A blank result leaves the clipboard alone.

Saved PNGs go to `AeroCast` under the system Pictures directory (usually `~/Pictures/AeroCast`). The folder may be synced by your own backup or cloud software.

## Platform setup

- **macOS:** Allow screen recording for the capturing process in System Settings → Privacy & Security if prompted. Capture uses `screencapture`; OCR uses Apple Vision via `osascript`.
- **Linux X11:** Install `maim` or `gnome-screenshot`.
- **Wayland:** On compositors supporting screencopy, install `grim` and `slurp`. GNOME uses `gnome-screenshot`. Some compositor versions block these tools; AeroCast respects that restriction. It never retries a failed region capture as a full-screen capture.
- **Linux annotation and OCR:** Install `ksnip` or, on Wayland, `swappy` (preferred). OCR requires `tesseract` with English language data. For clipboard access install `wl-copy` on Wayland or `xclip`/`xsel` on X11. Screenshot helpers are looked up in `/usr/bin`, `/usr/local/bin` and `/run/current-system/sw/bin`.

## Privacy

Search does not capture pixels. Only explicit activation starts a capture. A locked session or unavailable lock status blocks capture. The plugin limits each capture or recognition helper to 90 seconds, PNGs to 64 MiB and text output to 256 KiB. Helper diagnostics and recognized text are excluded from error messages.

The plugin stages images in a private directory (mode `0700`) and saves PNGs with mode `0600`. OCR stages its PNG in the system temporary directory and removes it on completion, cancellation or error. A crash can leave a private `.aerocast-*` directory behind. OCR does not save a picture in Pictures. Text goes to the system clipboard, where other apps and clipboard managers may read it. macOS requests clipboard concealment; Linux uses the ordinary clipboard. Avoid selecting secrets.
