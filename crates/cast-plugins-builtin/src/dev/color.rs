use super::*;

const PALETTE: &[(&str, &str)] = &[
    ("Black", "#000000"),
    ("White", "#FFFFFF"),
    ("Gray", "#808080"),
    ("Red", "#FF0000"),
    ("Orange", "#FFA500"),
    ("Gold", "#FFD700"),
    ("Yellow", "#FFFF00"),
    ("Lime", "#00FF00"),
    ("Green", "#008000"),
    ("Teal", "#008080"),
    ("Cyan", "#00FFFF"),
    ("Sky Blue", "#87CEEB"),
    ("Blue", "#0000FF"),
    ("Navy", "#000080"),
    ("Indigo", "#4B0082"),
    ("Purple", "#800080"),
    ("Violet", "#EE82EE"),
    ("Magenta", "#FF00FF"),
    ("Pink", "#FFC0CB"),
    ("Coral", "#FF7F50"),
    ("Brown", "#A52A2A"),
];

fn parse(s: &str) -> Option<[u8; 3]> {
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = u32::from_str_radix(hex, 16).ok()?;
        return match hex.len() {
            3 => Some([8, 4, 0].map(|shift| ((n >> shift) & 15_u32) as u8 * 17)),
            6 => Some([(n >> 16) as u8, (n >> 8) as u8, n as u8]),
            _ => None,
        };
    }
    let (model, args) = s.strip_suffix(')')?.split_once('(')?;
    let mut fields = args.split(',').map(str::trim);
    let (a, b, c) = (fields.next()?, fields.next()?, fields.next()?);
    if fields.next().is_some() {
        return None;
    }
    match model {
        "rgb" => Some([a.parse().ok()?, b.parse().ok()?, c.parse().ok()?]),
        "hsl" => {
            let percent = |s: &str| {
                let v = s.strip_suffix('%')?.parse::<f64>().ok()?;
                (0.0..=100.0).contains(&v).then_some(v / 100.0)
            };
            let hue = a.parse::<f64>().ok()?.rem_euclid(360.0);
            if !hue.is_finite() {
                return None;
            }
            let (sat, light) = (percent(b)?, percent(c)?);
            let amplitude = sat * light.min(1.0 - light);
            Some([0.0, 8.0, 4.0].map(|offset| {
                let k = (offset + hue / 30.0) % 12.0;
                let channel = light - amplitude * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
                (channel * 255.0).round() as u8
            }))
        }
        _ => None,
    }
}

fn hsl(rgb: [u8; 3]) -> String {
    let [r, g, b] = rgb.map(|c| f64::from(c) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let delta = max - min;
    let light = (max + min) / 2.0;
    let (hue, sat) = if delta == 0.0 {
        (0.0, 0.0)
    } else {
        let sector = if max == r {
            (g - b) / delta
        } else if max == g {
            (b - r) / delta + 2.0
        } else {
            (r - g) / delta + 4.0
        };
        (
            (sector * 60.0).rem_euclid(360.0),
            delta / (1.0 - (2.0 * light - 1.0).abs()),
        )
    };
    format!(
        "hsl({:.0}, {:.0}%, {:.0}%)",
        hue.round() % 360.0,
        sat * 100.0,
        light * 100.0
    )
}

pub(super) fn convert(query: &str) -> Option<(String, String)> {
    let query = query.strip_prefix("color ").unwrap_or(query);
    let (source, target) = query
        .split_once(" to ")
        .unwrap_or((query, if query.starts_with('#') { "rgb" } else { "hex" }));
    let [r, g, b] = parse(source.trim())?;
    let hex = format!("#{r:02X}{g:02X}{b:02X}");
    let value = match target.trim() {
        "rgb" => format!("rgb({r}, {g}, {b})"),
        "hex" => hex.clone(),
        "hsl" => hsl([r, g, b]),
        _ => return None,
    };
    Some((hex, value))
}

pub(super) fn parse_hex6(s: &str) -> Option<String> {
    let hex = s.trim().strip_prefix('#')?;
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(format!("#{}", hex.to_ascii_uppercase()))
    } else {
        None
    }
}

pub(super) fn swatch(accent: String) -> IconSpec {
    IconSpec::Badge {
        text: "■".into(),
        accent,
    }
}

pub(super) fn picker(query: &str, limit: usize, recent: &[String]) -> Vec<CatalogEntry> {
    let query = query.trim().to_ascii_lowercase();
    let custom = convert(&query).map(|(hex, _)| hex);

    let mut ordered: Vec<(&str, String)> = Vec::new();
    let mut push_unique = |label: &'static str, hex: String| {
        if !ordered
            .iter()
            .any(|(_, existing)| existing.eq_ignore_ascii_case(&hex))
        {
            ordered.push((label, hex));
        }
    };

    if let Some(hex) = custom {
        push_unique("Custom", hex);
    }
    for hex in recent {
        let Some(normalized) = parse_hex6(hex) else {
            continue;
        };
        if query.is_empty()
            || "recent".contains(&query)
            || "picked".contains(&query)
            || normalized.to_ascii_lowercase().contains(&query)
        {
            push_unique("Recent", normalized);
        }
    }
    for &(name, hex) in PALETTE {
        if query.is_empty()
            || name.to_ascii_lowercase().contains(&query)
            || hex.to_ascii_lowercase().contains(&query)
        {
            push_unique(name, hex.to_string());
        }
    }

    ordered
        .into_iter()
        .take(limit)
        .map(|(name, hex)| {
            let [r, g, b] = parse(&hex).expect("validated palette");
            let mut row = entry(
                "color-picker",
                &format!("{name} · {hex}"),
                &format!("rgb({r}, {g}, {b}) · {}", hsl([r, g, b])),
                action("hex", "Copy HEX", "Enter"),
            );
            row.icon = swatch(hex.clone());
            row.actions.push(action("rgb", "Copy RGB", "Mod+Enter"));
            row.actions
                .push(action("hsl", "Copy HSL", "Mod+Shift+Enter"));
            row.actions.push(result_action("paste", "Paste HEX"));
            row.payload.insert("hex".into(), hex);
            row
        })
        .collect()
}
