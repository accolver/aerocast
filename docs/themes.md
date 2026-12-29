# Launcher themes

Press **⌘,** on macOS or **Ctrl+,** on Linux and Windows, then select
**Appearance → Theme**. Search by name, type `light` or `dark`, or scroll
through the swatches. Press **Enter** to apply your selection and **Esc** to
back out.

Turn on **Follow System** to switch automatically between **Light Theme**
and **Dark Theme**. Choosing a fixed theme or editing a color turns this off
without losing your two system choices.

**Window Mode → Compact** starts with an empty search bar. Enable **Show
Favorites in Compact Mode** to include pinned commands. Typing expands the
launcher; clearing the search shrinks it again. **Interface Size** adjusts
the window and text together.

- **Dark:** AeroCast Dark, Rust, Forest, Plum, Tokyo Night, Catppuccin Mocha,
  Catppuccin Frappé, Nord, Dracula, One Dark, Gruvbox Dark, Solarized Dark,
  Rosé Pine, GitHub Dark and Everforest Dark.
- **Light:** AeroCast Light, Tokyo Day, Catppuccin Latte, Nord Light, One Light,
  Gruvbox Light, Solarized Light, Rosé Pine Dawn, GitHub Light and Everforest Light.

For a **custom palette**, select any color row and type or paste a six-digit
hex value, such as `#7AA2F7`. Check the swatch and press **Enter** to save.
You can also type `accent #7AA2F7` directly in Settings. Choosing a preset
clears the custom colors, keeping opacity, glass, font, size and density.

**Background Opacity** changes the launcher surface without fading the text.
Choose a percentage or type `opacity 87` for a precise value from 40 to 100.
**Glass** requests native background blur and starts at 85% opacity if the
background was opaque. At 100% the background hides any blur. Desktops
without blur support may show transparency alone; transparency also needs
a compositor.

## Theme Editor

You can also run **Theme Editor** in AeroCast. Type an example below and press **Enter** to apply.

| Type in Theme Editor | Effect |
| --- | --- |
| `tokyo night` | Switch to Tokyo Night. |
| `opacity 90` | Set the launcher background to 90% opacity. |
| `glass on` | Request native blur. Use `glass off` to disable it. |
| `colors` | Browse color settings and example swatches. |
| `accent #147D75` | Change badges and action highlights. |
| `background #10191C` | Change the launcher surface. |
| `font IBM Plex Sans` | Use an installed family. `font system` restores the default. |
| `size 17` | Set the base font size in pixels, from 13 through 19. |
| `density compact` | Fit more rows. Other options: `normal`, `spacious`. |
| `reset` | Restore dark, system font, size 16 and normal spacing. |

The renderer substitutes black or white when a text color has insufficient contrast against its surface.

## Configuration

Theme Editor writes to `~/.aerocast.toml` or the file specified by `AEROCAST_CONFIG`. To edit by hand, merge the following keys into existing tables and reload configuration. All preferences are strings. Omit any color to inherit it from the preset.

```toml
[general]
theme = "forest"

[plugins."builtin.themes".preferences]
follow-system = "off" # on or off
light-theme = "tokyo-day"
dark-theme = "forest"
window-mode = "expanded" # expanded or compact
compact-favorites = "off" # on or off
interface-size = "medium" # small, medium or large
opacity = "85"
glass = "on"
background = "#101F1D"
panel = "#182E2A"
selection = "#22453D"
border = "#32534C"
text = "#E6FAF1"
muted = "#A3C8BC"
accent = "#62DDB3"
font = "IBM Plex Sans"
size = "16"
density = "normal"
```

`panel` controls raised surfaces such as action menus, dialogs and form fields. `selection` highlights the current result. `muted` controls secondary text such as subtitles and keyboard hints. Unknown presets fall back to dark, and malformed color values fall back to their preset values.
