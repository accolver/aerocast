# Local Markdown notes

Open **Search Notes** in AeroCast. The list starts with recently modified notes.
Type to match filenames or note text, ignoring case. Select a note and press
**Enter** to preview it or **Mod+Enter** to edit it in your default Markdown app.

- **Quick capture:** type `+ Call Ana at 3` and press Enter. AeroCast saves
  `Call Ana at 3` in a timestamped `.md` file without opening an editor.
- **Create:** type `Project ideas`, choose **Create and Edit Note**, and press
  Enter. AeroCast creates `Project ideas.md` with a Markdown heading and opens
  it for editing. Existing files are never overwritten.

Search alone creates no files or folders. The first save creates the notes
directory if needed. To change the default or enable **Open in Obsidian**, set
these string preferences in `~/.aerocast.toml`:

```toml
[plugins."builtin.notes".preferences]
directory = "~/Documents/AeroCast Notes"
obsidian = "true"
```

Use an absolute path or a `~/` path to a folder, not a symlink. For Obsidian,
choose a folder inside a vault already registered with the app. Its optional
action sends the absolute file path to `obsidian://open`; the default editor
remains available.

Only visible, regular `.md` files directly in the folder are listed. Search
checks up to 4,096 directory entries and the first 32 KiB of each of the
256 newest notes. Previews show up to 256 KiB. Open the file to read more.
