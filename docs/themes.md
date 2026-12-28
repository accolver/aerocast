# Launcher themes

Open **Theme Editor** in AeroCast. Use the arrow keys to choose a preset or type a setting below. Press **Enter** to save the selected row and reload the launcher. **Esc** backs out without applying the highlighted change.

| Type in Theme Editor | Effect |
| --- | --- |
| `forest` | Switch to pine and sea glass. Other presets: `dark`, `light`, `plum`. |
| `colors` | Browse color settings and example swatches. |
| `accent #147D75` | Change badges and action highlights. |
| `background #10191C` | Change the launcher surface. |
| `font IBM Plex Sans` | Use an installed family. `font system` restores the default. |
| `size 17` | Set the base font size in pixels, from 13 through 19. |
| `density compact` | Fit more rows. Other options: `normal`, `spacious`. |
| `reset` | Restore dark, system font, size 16 and normal spacing. |

Choosing a preset clears custom colors but keeps your font, size and density. To customize a preset, choose it first, then edit individual settings. Color values use six hexadecimal digits after `#`. The renderer substitutes black or white when a text color has insufficient contrast against its surface.

## Configuration

Theme Editor writes to `~/.aerocast.toml` or the file specified by `AEROCAST_CONFIG`. To edit by hand, merge the following keys into existing tables and reload configuration. All preferences are strings. Omit any color to inherit it from the preset.

```toml
[general]
theme = "forest"

[plugins."builtin.themes".preferences]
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
