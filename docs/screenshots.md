# Screenshots

Search for `screenshot` in the launcher. Press Enter on one of these commands:

- **Search Screenshots** — browse recent images in a keyboard-controlled grid. Type part of a filename, use the arrow keys to move, and press Page Up/Down to jump three rows. Press Enter to open a file or Cmd/Ctrl+Enter to copy its path.
- **Capture Screenshot of Region** — drag to select an area. Escape cancels.
- **Capture Screen** — save the main display on macOS or Windows, or the desktop on Linux, which can include multiple monitors. Windows also opens the saved PNG in your default viewer.
- **Annotate Screenshot** — select an area, then use Paint on Windows, Preview’s Markup tools on macOS or the Linux editor’s drawing tools. Save your edits in the editor. The original capture is saved before the editor opens, even if you quit without editing.
- **Copy Text from Screen (OCR)** — select an area to recognize text locally and send it to the system clipboard. A blank result leaves the clipboard alone.

Saved PNGs go to `AeroCast` under the system Pictures directory (usually `~/Pictures/AeroCast`). The folder may be synced by your own backup or cloud software.

## Gallery preferences

In Settings, type `Screenshot Grid Columns 5` to select 3–6 columns.
By default, the gallery looks for image filenames containing “Screenshot”,
“Screen Shot”, “Screen Capture” or common spelling variants. Press **Cmd+P**
on macOS or **Alt+P** on Linux and Windows to switch between Screenshots and All Media.
Use `Screenshot All Media true` to start in All Media, which also shows
renamed images, photos and videos in the same folders.

The default folders are `~/Pictures/AeroCast` and `~/Pictures/Screenshots` (`~` is your user profile on Windows). To change
the folders, type `Screenshot Search Scopes ~/Pictures/AeroCast;~/Desktop`
in Settings, or use `Screenshot Search Scopes reset` to restore defaults.
This changes where the gallery looks, not where captures are saved.
It checks up to 2,048 directory entries per folder, newest matches first,
skipping hidden files, subfolders and symlinks. Images include PNG, JPEG,
WebP, HEIC/HEIF, GIF, AVIF, BMP and TIFF. All Media also includes MOV, MP4,
M4V, WebM, MKV and AVI.

Redirected Pictures folders, cloud storage and network shares must be added
explicitly. The default scan skips symlinked folders and folders on a different
device from your home directory. Browsing uses filenames and metadata, with
file-type badges instead of thumbnails. AeroCast does not request photo
downloads. Opening a file may cause its storage provider to download it.
On Windows, hidden files, system files and reparse points, including online-only placeholders, are skipped. If Pictures is redirected, add the actual folders, for example `Screenshot Search Scopes C:\Users\Alice\OneDrive\Pictures\AeroCast`.

```toml
[plugins."builtin.screenshots".preferences]
scopes = "~/Pictures/AeroCast;~/Desktop"
grid-columns = "3"
all-media = "false"
```

## Platform setup

- **macOS:** Allow screen recording for the capturing process in System Settings → Privacy & Security if prompted. Capture uses `screencapture`; OCR uses Apple Vision via `osascript`.
- **Linux X11:** Install `maim` or `gnome-screenshot`.
- **Wayland:** On compositors supporting screencopy, install `grim` and `slurp`. GNOME uses `gnome-screenshot`. Some compositor versions block these tools; AeroCast respects that restriction. It never retries a failed region capture as a full-screen capture.
- **Linux annotation and OCR:** Install `ksnip` or, on Wayland, `swappy` (preferred). OCR requires `tesseract` with English language data. For clipboard access install `wl-copy` on Wayland or `xclip`/`xsel` on X11. Screenshot helpers are looked up in `/usr/bin`, `/usr/local/bin` and `/run/current-system/sw/bin`.

### Windows

The gallery works independently of capture. Capture requires Windows 10 (1703 or later) or Windows 11 with Windows PowerShell under `C:\Windows\System32` and permission to run the built-in .NET helper. System policy may block it. Protected windows can appear blank.

All captures use the **main display**. For a region, drag on the dimmed screen. Escape, right-click or switching away cancels the selection. Only the selected rectangle is captured. The picker never falls back to the full display.

- **Annotate Screenshot** appears when `C:\Windows\System32\mspaint.exe` is present.
- In the gallery, use **Copy Image** on a PNG to copy its pixels rather than its path. AeroCast requests clipboard concealment for the image. Oversized or unreadable images are rejected.
- **Copy Text from Screen** requires `C:\Program Files\Tesseract-OCR\tesseract.exe` and `tessdata\eng.traineddata` in that installation. Clipboard History’s image OCR uses the same local recognizer. Restart AeroCast after installing helpers.
- **Open Windows Camera** is a separate launcher command. It appears when Windows lists the Microsoft Camera package. The app controls permission prompts, preview and device selection. Close Camera to end the preview. AeroCast does not enumerate camera devices on Windows, open a camera during search or record video.

## Privacy

Search does not capture pixels. Only explicit activation starts a capture. A locked session or unavailable lock status blocks capture. The plugin limits each capture or recognition helper to 90 seconds, PNGs to 64 MiB and text output to 256 KiB. Helper diagnostics and recognized text are excluded from error messages.

On macOS and Linux, the plugin stages images in a private directory (mode `0700`) and saves PNGs with mode `0600`. OCR stages its PNG in the system temporary directory and removes it on completion, cancellation or error. On Windows, saved files inherit the destination folder’s permissions; OCR passes PNG bytes directly to the recognizer without saving an image or replacing the clipboard with pixels. A crash can leave a `.aerocast-*` staging file or directory behind.

OCR does not save a picture in Pictures. Text goes to the system clipboard, where other apps and clipboard managers may read it. macOS and Windows request clipboard concealment; Linux uses the ordinary clipboard. Avoid selecting secrets.
