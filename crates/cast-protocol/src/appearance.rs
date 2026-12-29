//! Shared palette definitions for the two editors, renderer and extension host.
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub light: bool,
    pub colors: [u32; 7],
}

pub const COLORS: [&str; 7] = [
    "background",
    "text",
    "muted",
    "border",
    "panel",
    "selection",
    "accent",
];

const fn preset(id: &'static str, name: &'static str, light: bool, colors: [u32; 7]) -> Preset {
    Preset {
        id,
        name,
        light,
        colors,
    }
}

#[rustfmt::skip]
pub const PRESETS: &[Preset] = &[
    //                                       Background, text, muted, border, panel, selection, accent
    preset("dark", "AeroCast Dark", false, [0x14161c, 0xf1f5f9, 0x94a3b8, 0x2b2f3a, 0x1b1e28, 0x252b3b, 0x312e81]),
    // AeroGrid logo (Forge Ember): accolver/aerogrid, docs/assets/aerogrid.svg
    preset("rust", "Rust", false, [0x141110, 0xf5efe9, 0xb8a99e, 0x382f2a, 0x1f1a18, 0x312823, 0xff9147]),
    preset("forest", "Forest", false, [0x101f1d, 0xe6faf1, 0xa3c8bc, 0x32534c, 0x182e2a, 0x22453d, 0x62ddb3]),
    preset("plum", "Plum", false, [0x211825, 0xfff2ff, 0xd0b4cf, 0x503750, 0x302134, 0x482f4b, 0xe0aeff]),
    preset("tokyo-night", "Tokyo Night", false, [0x1a1b26, 0xc0caf5, 0x9aa5ce, 0x3b4261, 0x24283b, 0x33467c, 0x7aa2f7]),
    preset("catppuccin-mocha", "Catppuccin Mocha", false, [0x1e1e2e, 0xcdd6f4, 0xa6adc8, 0x45475a, 0x181825, 0x313244, 0xcba6f7]),
    preset("catppuccin-frappe", "Catppuccin Frappé", false, [0x303446, 0xc6d0f5, 0xb5bfe2, 0x51576d, 0x292c3c, 0x414559, 0xf4b8e4]),
    preset("nord", "Nord", false, [0x2e3440, 0xeceff4, 0xd8dee9, 0x4c566a, 0x3b4252, 0x434c5e, 0x88c0d0]),
    preset("dracula", "Dracula", false, [0x282a36, 0xf8f8f2, 0xb7bce2, 0x50546b, 0x21222c, 0x44475a, 0xbd93f9]),
    preset("one-dark", "One Dark", false, [0x282c34, 0xabb2bf, 0xa1aabc, 0x454b56, 0x21252b, 0x353b45, 0x61afef]),
    preset("gruvbox-dark", "Gruvbox Dark", false, [0x282828, 0xebdbb2, 0xbdae93, 0x504945, 0x1d2021, 0x3c3836, 0xfabd2f]),
    preset("solarized-dark", "Solarized Dark", false, [0x002b36, 0xeee8d5, 0x93a1a1, 0x24515a, 0x073642, 0x134854, 0x2aa198]),
    preset("rose-pine", "Rosé Pine", false, [0x191724, 0xe0def4, 0xaaa5c3, 0x403d52, 0x1f1d2e, 0x403d52, 0xebbcba]),
    preset("github-dark", "GitHub Dark", false, [0x0d1117, 0xe6edf3, 0x9da7b3, 0x30363d, 0x161b22, 0x1f3551, 0x58a6ff]),
    preset("everforest-dark", "Everforest Dark", false, [0x2d353b, 0xd3c6aa, 0xb6c2b4, 0x4f585e, 0x232a2e, 0x3d484d, 0xa7c080]),
    preset("light", "AeroCast Light", true, [0xf8f9fc, 0x172341, 0x455574, 0xc8d2e5, 0xeff3fb, 0xdbe7fe, 0x2453ae]),
    preset("tokyo-day", "Tokyo Day", true, [0xe1e2e7, 0x343b58, 0x515c7e, 0xb6bfe2, 0xeff0f5, 0xc4d1f2, 0x2e7de9]),
    preset("catppuccin-latte", "Catppuccin Latte", true, [0xeff1f5, 0x4c4f69, 0x585b70, 0xbcc0cc, 0xe6e9ef, 0xccd0da, 0x8839ef]),
    preset("nord-light", "Nord Light", true, [0xeceff4, 0x2e3440, 0x4c566a, 0xc1ccdc, 0xe5e9f0, 0xcbd9e9, 0x5e81ac]),
    preset("one-light", "One Light", true, [0xfafafa, 0x383a42, 0x545862, 0xd3d6dc, 0xf0f0f1, 0xdce5f3, 0x4078f2]),
    preset("gruvbox-light", "Gruvbox Light", true, [0xfbf1c7, 0x3c3836, 0x665c54, 0xbdae93, 0xf2e5bc, 0xebdbb2, 0xaf3a03]),
    preset("solarized-light", "Solarized Light", true, [0xfdf6e3, 0x073642, 0x52676b, 0xd5cdb5, 0xeee8d5, 0xd5e4dc, 0x268bd2]),
    preset("rose-pine-dawn", "Rosé Pine Dawn", true, [0xfaf4ed, 0x575279, 0x655e7c, 0xdfdad9, 0xfffaf3, 0xe8dedc, 0x907aa9]),
    preset("github-light", "GitHub Light", true, [0xffffff, 0x1f2328, 0x57606a, 0xd0d7de, 0xf6f8fa, 0xddedff, 0x0969da]),
    preset("everforest-light", "Everforest Light", true, [0xfdf6e3, 0x42505a, 0x53635e, 0xd3c6aa, 0xf4f0d9, 0xe1e4bd, 0x67822c]),
];

pub fn lookup(id: &str) -> &'static Preset {
    PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(id))
        .unwrap_or(&PRESETS[0])
}

pub fn system_preset(
    prefs: &std::collections::BTreeMap<String, String>,
    light: bool,
) -> &'static Preset {
    let key = if light { "light-theme" } else { "dark-theme" };
    prefs
        .get(key)
        .map(|id| lookup(id))
        .filter(|p| p.light == light)
        .unwrap_or_else(|| lookup(if light { "light" } else { "dark" }))
}

pub fn color(s: &str) -> Option<u32> {
    let digits = s.strip_prefix('#')?;
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

pub fn opacity(s: &str) -> Option<u8> {
    s.parse().ok().filter(|n| (40..=100).contains(n))
}
