//! Display preferences shared by calculator and market results.
use super::*;
use rust_decimal::{Decimal, RoundingStrategy};

const ID: &str = "builtin.numbers";
const TITLE: &str = "Number Format & Precision";
const FORMATS: &[(&str, &str, &str, char)] = &[
    ("plain", "No grouping", "", '.'),
    ("us", "Comma grouping", ",", '.'),
    ("eu", "Period grouping", ".", ','),
    ("space", "Space grouping", " ", ','),
];

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let mut numbers = Numbers::from_config(config);
    numbers.profile = backend.profile();
    Box::new(numbers)
}

pub(super) fn format_result(
    config: &AeroCastConfig,
    formatted: &str,
    numeric: &str,
    category: &str,
) -> Option<String> {
    if category == "Base Conversion" || !config.plugin_overrides.contains_key(ID) {
        return None;
    }
    let suffix = formatted.strip_prefix(numeric)?;
    if !(suffix.is_empty() || suffix.starts_with(' ')) {
        return None;
    }
    if let Some(pct) = numeric.strip_suffix('%') {
        return Some(format!("{}%{suffix}", format_value(config, pct)));
    }
    Some(format!("{}{suffix}", format_value(config, numeric)))
}

pub(super) fn format_value(config: &AeroCastConfig, numeric: &str) -> String {
    Numbers::from_config(config).display(numeric)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Numbers {
    profile: cast_platform::OsProfile,
    format: usize,
    precision: Option<u32>,
}

impl Default for Numbers {
    fn default() -> Self {
        Self {
            profile: cast_platform::OsProfile::current_default(),
            format: 0,
            precision: None,
        }
    }
}

struct Choice {
    key: &'static str,
    value: String,
    title: String,
    settings: Numbers,
}

impl Choice {
    fn action(&self) -> String {
        format!("{}:{}", self.key, self.value)
    }
}

impl Numbers {
    pub(super) fn from_config(config: &AeroCastConfig) -> Self {
        let Some(settings) = config.plugin_overrides.get(ID).filter(|s| s.enabled) else {
            return Self::default();
        };
        let prefs = &settings.preferences;
        Self {
            profile: cast_platform::OsProfile::current_default(),
            format: FORMATS
                .iter()
                .position(|f| prefs.get("format").is_some_and(|v| v == f.0))
                .unwrap_or_default(),
            precision: prefs
                .get("precision")
                .and_then(|p| p.parse().ok())
                .filter(|p| *p <= 28),
        }
    }

    pub(super) fn display(self, numeric: &str) -> String {
        if self.format == 0 && self.precision.is_none() {
            return numeric.into();
        }
        let Ok(value) = Decimal::from_str_exact(numeric) else {
            return numeric.into();
        };
        let rounded;
        let text = if let Some(dp) = self.precision {
            let value = value.round_dp_with_strategy(dp, RoundingStrategy::MidpointAwayFromZero);
            let value = if value.is_zero() {
                Decimal::ZERO
            } else {
                value
            };
            rounded = value.to_string();
            &rounded
        } else {
            numeric
        };
        let (_, _, group, decimal) = FORMATS[self.format];
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        let digits = whole.trim_start_matches(['-', '+']);
        let mut result = whole[..whole.len() - digits.len()].to_owned();
        for (i, digit) in digits.char_indices() {
            if i != 0 && (digits.len() - i).is_multiple_of(3) {
                result.push_str(group);
            }
            result.push(digit);
        }
        let places = self.precision.map_or(fraction.len(), |dp| dp as usize);
        if places > 0 {
            result.push(decimal);
            result.push_str(fraction);
            result.extend(std::iter::repeat_n(
                '0',
                places.saturating_sub(fraction.len()),
            ));
        }
        result
    }

    fn command(self) -> CatalogEntry {
        CatalogEntry {
            plugin_id: PluginId::new(ID),
            stable_key: StableCommandKey::new(ID, "configure"),
            title: TITLE.into(),
            subtitle: Some(format!(
                "Calculator, currencies and stocks · {}",
                self.display("12345.6789")
            )),
            keywords: [
                "calculator",
                "decimal places",
                "rounding",
                "separators",
                "grouping",
            ]
            .map(String::from)
            .into(),
            category: "Command".into(),
            priority: 10,
            icon: IconSpec::Symbol("hash".into()),
            actions: vec![ActionNode {
                id: ActionId("configure".into()),
                title: "Choose Number Settings".into(),
                shortcut: Some("Enter".into()),
                destructive: false,
                section: None,
            }],
            payload: BTreeMap::new(),
        }
    }

    // Use the same finite choice list for rendering and validating actions.
    fn choices(self) -> impl Iterator<Item = Choice> {
        let formats = FORMATS.iter().enumerate().map(move |(format, f)| Choice {
            key: "format",
            value: f.0.into(),
            title: format!("Format: {}", f.1),
            settings: Self { format, ..self },
        });
        let precisions = std::iter::once(None)
            .chain((0..=28).map(Some))
            .map(move |precision| {
                let (value, label) = match precision {
                    None => ("auto".into(), "Automatic".into()),
                    Some(1) => ("1".into(), "1 decimal place".into()),
                    Some(n) => (n.to_string(), format!("{n} decimal places")),
                };
                Choice {
                    key: "precision",
                    value,
                    title: format!("Precision: {label}"),
                    settings: Self { precision, ..self },
                }
            });
        formats.chain(precisions)
    }
}

impl BuiltinPlugin for Numbers {
    fn manifest(&self) -> PluginManifest {
        let command = self.command();
        let mut manifest = builtin_manifest(
            ID,
            TITLE,
            "Choose display rounding and separators",
            vec![CommandContribution {
                id: "configure".into(),
                title: TITLE.into(),
                subtitle: command.subtitle,
                mode: CommandMode::View,
                keywords: command.keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        );
        manifest.capabilities.clipboard_write = true;
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![self.command()]
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key == &StableCommandKey::new(ID, "configure") && action == "configure")
            .then_some("Filter formats or enter decimal places (0–28)")
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let query = query.trim().to_lowercase();
        let rows = self
            .choices()
            .take_while(|_| !cancelled())
            .filter(|choice| {
                if query.starts_with(|c: char| c.is_ascii_digit()) {
                    choice.value == query
                } else {
                    choice.title.to_lowercase().contains(&query) || choice.value.contains(&query)
                }
            })
            .take(limit)
            .map(|choice| {
                let mut row = self.command();
                let prefix = if choice.settings == *self {
                    "Current · "
                } else {
                    ""
                };
                row.subtitle = Some(format!("{prefix}{}", choice.settings.display("12345.6789")));
                row.actions[0].id = ActionId(choice.action());
                row.actions.push(result_action(&format!("preview:{}", choice.action()), "Copy Formatted Example"));
                row.title = choice.title;
                row.actions[0].title = "Apply Setting".into();
                row
            })
            .collect();
        Ok(rows)
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        _: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if let Some(placeholder) = self.search_placeholder(key, action) {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        let preview = action.strip_prefix("preview:");
        if key == &StableCommandKey::new(ID, "configure")
            && let Some(choice) = self.choices().find(|choice| preview.unwrap_or(action) == choice.action())
        {
            if preview.is_some() {
                return PluginActionOutcome::CopyToClipboard {
                    text: choice.settings.display("12345.6789"),
                    concealed: false,
                    hud: Some("Example copied".into()),
                    hide_overlay: true,
                };
            }
            let family = self.profile.family();
            return config_edit::edit_config_for(self.profile, |doc| {
                save(doc, family, choice.key, &choice.value)
            });
        }
        PluginActionOutcome::Error("Unknown number setting".into())
    }
}

fn save(
    doc: &mut toml_edit::DocumentMut,
    family: &str,
    key: &str,
    value: &str,
) -> Result<(), String> {
    let in_os = doc
        .get("os")
        .and_then(|os| os.get(family))
        .and_then(|os| os.get("plugins"))
        .and_then(|p| p.get(ID))
        .and_then(|p| p.get("preferences"))
        .and_then(|p| p.get(key))
        .is_some();
    let mut item = if in_os {
        &mut doc["os"][family]
    } else {
        doc.as_item_mut()
    };
    for name in ["plugins", ID, "preferences"] {
        let inline = item.is_inline_table();
        let table = item
            .as_table_like_mut()
            .ok_or("Invalid number settings table")?;
        item = table.entry(name).or_insert_with(|| {
            if inline {
                toml_edit::value(toml_edit::InlineTable::new())
            } else {
                toml_edit::table()
            }
        });
    }
    let table = item
        .as_table_like_mut()
        .ok_or("Invalid number preferences table")?;
    let mut next = toml_edit::Value::from(value);
    if let Some(old) = table.get(key).and_then(toml_edit::Item::as_value) {
        *next.decor_mut() = old.decor().clone();
    }
    table.insert(key, toml_edit::Item::Value(next));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::OsProfile;

    fn config(text: &str) -> AeroCastConfig {
        AeroCastConfig::parse_for_profile(text, OsProfile::Macos).unwrap()
    }

    #[test]
    fn display_rounds_before_grouping_and_preserves_copy_and_suffix() {
        let cfg = config("[plugins.\"builtin.numbers\".preferences]\nformat='eu'\nprecision='2'");
        let result = cast_calc::CalcResult {
            expression: "conversion".into(),
            formatted: "-999.995 USD".into(),
            copy_value: "-999.995".into(),
            category: "Currency".into(),
        };
        let mut result = inline_answer("builtin.calc", result);
        assert_eq!(result.action_values["copy-formatted"], "-999.995 USD");
        format_answer(&cfg, &mut result);
        assert_eq!(result.item.title, "= -1.000,00 USD");
        assert_eq!(result.action_values["copy-formatted"], "-1.000,00 USD");
        assert_eq!(result.copy_value, "-999.995");
        assert_eq!(format_value(&cfg, "-0.001"), "0,00");
        assert_eq!(
            format_value(&cfg, "9007199254740993.125"),
            "9.007.199.254.740.993,13"
        );
        assert_eq!(format_value(&cfg, "1/3"), "1/3");
        result.item.accessories[0].text = "Base Conversion".into();
        result.item.title = "= 1234".into();
        result.copy_value = "1234".into();
        format_answer(&cfg, &mut result);
        assert_eq!(result.item.title, "= 1234");
    }

    #[test]
    fn maximum_precision_can_pad_large_integers() {
        let cfg = config("[plugins.\"builtin.numbers\".preferences]\nprecision='28'");
        let large = Decimal::MAX.to_string();
        assert_eq!(
            format_value(&cfg, &large),
            format!("{large}.{}", "0".repeat(28))
        );
    }

    #[test]
    fn defaults_invalid_and_disabled_preserve_original_strings() {
        for text in [
            "",
            "[plugins.\"builtin.numbers\".preferences]\nformat='unknown'\nprecision='29'",
            "[plugins.\"builtin.numbers\"]\nenabled=false\npreferences={format='us',precision='0'}",
        ] {
            assert_eq!(format_value(&config(text), "1234.500"), "1234.500");
        }
    }

    #[test]
    fn settings_round_trip_in_new_and_inline_tables() {
        for original in ["", "plugins = { \"builtin.numbers\" = { priority = 1 } }"] {
            let mut doc = original.parse().unwrap();
            save(&mut doc, "macos", "format", "space").unwrap();
            assert_eq!(
                format_value(&config(&doc.to_string()), "1234.500"),
                "1 234,500"
            );
            save(&mut doc, "macos", "precision", "0").unwrap();
            assert_eq!(format_value(&config(&doc.to_string()), "1234.500"), "1 235");
        }
        let mut os_doc: toml_edit::DocumentMut =
            "[os.macos.plugins.\"builtin.numbers\".preferences]\nformat = 'us' # keep\n"
                .parse()
                .unwrap();
        save(&mut os_doc, "macos", "format", "eu").unwrap();
        assert!(os_doc.to_string().contains("# keep"));
        assert_eq!(
            format_value(&config(&os_doc.to_string()), "1234.5"),
            "1.234,5"
        );
        let pct_cfg = config("[plugins.\"builtin.numbers\".preferences]\nformat='us'\nprecision='1'");
        assert_eq!(
            format_result(&pct_cfg, "2500%", "2500%", "Math").as_deref(),
            Some("2,500.0%")
        );
    }

    #[test]
    fn picker_filters_exact_places_and_rejects_unknown_actions() {
        let picker = Numbers::default();
        let rows = picker.search("2", 100, &|| false).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].subtitle.as_deref(), Some("12345.68"));
        assert!(matches!(
            picker.execute(&rows[0].stable_key, &rows[0].actions[1].id.0, &rows[0].payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text == "12345.68"
        ));
        assert!(picker.search("", 100, &|| true).unwrap().is_empty());
        assert!(matches!(
            picker.execute(&rows[0].stable_key, "precision:29", &BTreeMap::new(), None),
            PluginActionOutcome::Error(_)
        ));
    }
}
