use super::*;
use calendar::widgets::Kind as Widget;

const CAL: &str = "builtin.calendar";
const CALC: &str = "builtin.calc";
const WIDGETS: &str = "builtin.widgets";
const STOCKS: &str = "builtin.stocks";

enum Control {
    Order,
    Toggle,
    Choice(&'static [&'static str]),
    Number(u16, u16, &'static [&'static str]),
    Color,
}

struct Field {
    plugin: &'static str,
    key: String,
    title: String,
    hint: &'static str,
    current: String,
    control: Control,
}

pub(super) struct Preferences(Vec<Field>);

impl Preferences {
    pub(super) fn new(config: &AeroCastConfig) -> Self {
        use Control::*;
        let field = |plugin: &'static str, key: &str, title: &str, hint, default: &str, control| {
            let current = if plugin == STOCKS {
                config.is_plugin_enabled(STOCKS).to_string()
            } else {
                config
                    .plugin_overrides
                    .get(plugin)
                    .and_then(|p| p.preferences.get(key))
                    .cloned()
                    .unwrap_or_else(|| default.to_owned())
            };
            Field {
                plugin,
                key: key.into(),
                title: title.into(),
                hint,
                current,
                control,
            }
        };
        let mut fields = vec![
            field(
                CALC,
                "syntax",
                "Syntax Highlighting",
                "Emphasize operators in calculator expressions.",
                "true",
                Toggle,
            ),
            field(
                CALC,
                "syntax-color",
                "Operator Color",
                "Choose a color or type “operator color #F59E0B”.",
                "#6366F1",
                Color,
            ),
            field(
                CALC,
                "colors",
                "Color Conversions",
                "Show inline color swatches and conversions from Developer Tools.",
                "true",
                Toggle,
            ),
            field(
                CALC,
                "rem-base",
                "REM / EM Base",
                "Font size in pixels. Type “rem 18” or override with “at 18px”.",
                "16",
                Number(1, 512, &["10", "12", "14", "16", "18", "20", "24"]),
            ),
            field(
                STOCKS,
                "enabled",
                "Stock & Crypto Markets",
                "Send searches to Yahoo Finance only inside Search Stocks.",
                "true",
                Toggle,
            ),
            field(
                CAL,
                "launcher",
                "Calendar in Launcher",
                "Search events from home and show a joinable meeting up to 15 minutes early.",
                "true",
                Toggle,
            ),
            field(
                CAL,
                "disable-local",
                "Hide Local Calendars",
                "Exclude local .ics files from schedule and widgets.",
                "false",
                Toggle,
            ),
            field(
                CAL,
                "disable-feeds",
                "Pause Calendar Feeds",
                "Stop fetching all configured HTTPS calendars.",
                "false",
                Toggle,
            ),
            #[cfg(target_os = "macos")]
            field(
                CAL,
                "eventkit",
                "Apple Calendar",
                "Read events while Calendar.app is open.",
                &config.calendar.eventkit,
                Choice(&["auto", "always", "off"]),
            ),
            field(
                CAL,
                "days",
                "Schedule Lookahead",
                "Days ahead to search, from 1 to 365.",
                "30",
                Number(1, 365, &["1", "3", "7", "14", "30", "90", "365"]),
            ),
            field(
                CAL,
                "hide-all-day",
                "Hide All-Day Events",
                "Show only timed events.",
                "false",
                Toggle,
            ),
            field(
                CAL,
                "hide-ongoing",
                "Hide Ongoing Events",
                "Remove events once they have started.",
                "false",
                Toggle,
            ),
            field(
                CAL,
                "meetings-only",
                "Meetings Only",
                "Show only events with a supported join link.",
                "false",
                Toggle,
            ),
            field(
                CAL,
                "browser",
                "Meeting Browser",
                "Choose an installed browser. The default follows your system.",
                "default",
                Choice(&[
                    "default",
                    "Firefox",
                    "Google Chrome",
                    "Chromium",
                    "Brave Browser",
                    "Microsoft Edge",
                    #[cfg(target_os = "macos")]
                    "Safari",
                ]),
            ),
            field(
                CAL,
                "confirm-join",
                "Confirm Before Joining",
                "Review the meeting host before opening your browser.",
                "false",
                Toggle,
            ),
            field(
                CAL,
                "auto-join",
                "Auto-Join Meetings",
                "Open verified meeting links while unlocked. Confirm Before Joining pauses auto-join.",
                "false",
                Toggle,
            ),
            field(
                CAL,
                "join-before",
                "Auto-Join Lead Time",
                "Minutes before the meeting. Zero opens the link at the start.",
                "0",
                Number(0, 15, &["0", "1", "2", "5", "10", "15"]),
            ),
            field(
                WIDGETS,
                "desktop",
                "Show Desktop Widgets",
                "Keep enabled widgets visible when the launcher closes. Hide them on lock.",
                "false",
                Toggle,
            ),
            field(
                WIDGETS,
                "next-event",
                "Next Event",
                "Highlight the first matching calendar event.",
                "true",
                Toggle,
            ),
            field(
                WIDGETS,
                "schedule",
                "My Schedule",
                "Include the rest of your calendar in Widget Previews.",
                "true",
                Toggle,
            ),
            field(
                WIDGETS,
                "today",
                "Today for Todoist",
                "Load tasks due today when opening Widget Previews. Requires Todoist and My Tasks.",
                "false",
                Toggle,
            ),
            #[cfg(unix)]
            field(
                WIDGETS,
                "now-playing",
                "Now Playing",
                if cfg!(target_os = "macos") {
                    "Preview the current track and toggle playback with nowplaying-cli."
                } else {
                    "Preview the current track and toggle playback with playerctl."
                },
                "false",
                Toggle,
            ),
            field(
                WIDGETS,
                "order",
                "Widget Order",
                "Move a widget to the top. Disabled widgets keep their place.",
                config
                    .plugin_overrides
                    .get(WIDGETS)
                    .and_then(|p| p.preferences.get("first"))
                    .map_or("next-event", String::as_str),
                Order,
            ),
            field(
                WIDGETS,
                "refresh",
                "Widget Refresh",
                "Minutes between desktop updates and calendar cache refreshes.",
                "5",
                Number(1, 10080, &["1", "5", "15", "30", "60"]),
            ),
            field(
                WIDGETS,
                "show-before",
                "Show Before Start",
                "Show events this many minutes in advance.",
                "1440",
                Number(0, 10080, &["15", "30", "60", "180", "1440", "10080"]),
            ),
            field(
                WIDGETS,
                "hide-after",
                "Hide After Start",
                "Hide ongoing events after this many minutes.",
                "15",
                Number(0, 10080, &["0", "5", "15", "30", "60"]),
            ),
            field(
                WIDGETS,
                "show-all-day",
                "Include All-Day Events",
                "Include all-day events allowed by your Calendar filters.",
                "false",
                Toggle,
            ),
            field(
                WIDGETS,
                "meetings-only",
                "Meeting Widgets Only",
                "Only preview events with a supported meeting link.",
                "false",
                Toggle,
            ),
        ];
        let local = config.calendar.sources.iter().map(String::as_str).chain(
            config
                .plugin_overrides
                .get(CAL)
                .and_then(|p| p.preferences.get("sources"))
                .into_iter()
                .flat_map(|s| s.lines()),
        );
        for (i, raw) in local.map(str::trim).filter(|s| !s.is_empty()).enumerate() {
            let name = std::path::Path::new(raw)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Calendar");
            let key = calendar::source_key(raw);
            if !fields.iter().any(|f| f.key == key) {
                fields.push(field(
                    CAL,
                    &key,
                    &format!("Local {} · {name}", i + 1),
                    "Include this file when local calendars are visible.",
                    "true",
                    Toggle,
                ));
            }
        }
        for (i, raw) in config.calendar.feeds.iter().enumerate() {
            let Ok(url) = url::Url::parse(raw.trim()) else {
                continue;
            };
            let Some(host) = url.host_str() else { continue };
            let key = calendar::source_key(raw);
            if !fields.iter().any(|f| f.key == key) {
                fields.push(field(
                    CAL,
                    &key,
                    &format!("Feed {} · {host}", i + 1),
                    "Include this calendar when feed updates are enabled.",
                    "true",
                    Toggle,
                ));
            }
        }
        Self(fields)
    }

    pub(super) fn toggle(
        &self,
        doc: &mut DocumentMut,
        family: &str,
        id: &str,
    ) -> Result<(), String> {
        let (plugin, key) = match id {
            "toggle-desktop-widgets" => (WIDGETS, "desktop"),
            "toggle-auto-join" => (CAL, "auto-join"),
            _ => return Err("Unknown integration".into()),
        };
        let field = self
            .0
            .iter()
            .find(|f| f.plugin == plugin && f.key == key)
            .ok_or("Integration unavailable")?;
        self.write(
            doc,
            family,
            &BTreeMap::from([("setting".into(), field.path())]),
            if field.current == "true" {
                "integration:false"
            } else {
                "integration:true"
            },
        )
    }

    pub(super) fn rows<'a>(&'a self, query: &'a str) -> impl Iterator<Item = CatalogEntry> + 'a {
        self.0.iter().filter_map(move |field| field.row(query))
    }

    pub(super) fn write(
        &self,
        doc: &mut DocumentMut,
        family: &str,
        payload: &BTreeMap<String, String>,
        action: &str,
    ) -> Result<(), String> {
        let f = self
            .0
            .iter()
            .find(|f| payload.get("setting") == Some(&f.path()))
            .ok_or("Unknown integration setting")?;
        let value = action
            .strip_prefix("integration:")
            .filter(|s| f.valid(s))
            .ok_or("Invalid integration value")?;
        if f.plugin == STOCKS {
            return set_enabled(doc, family, STOCKS, value == "true");
        }
        let root = doc.as_item_mut();
        let keys = ["plugins", f.plugin, "preferences"];
        let overridden = root
            .get("os")
            .and_then(|os| os.get(family))
            .and_then(|os| keys.iter().try_fold(os, |t, key| t.get(*key)))
            .and_then(|prefs| prefs.get(&f.key))
            .is_some();
        let layer = if overridden {
            &mut root["os"][family]
        } else {
            root
        };
        let prefs = keys.into_iter().try_fold(layer, themes::table)?;
        themes::write_scalar(
            prefs.as_table_like_mut().ok_or("Invalid preferences")?,
            &f.key,
            value,
        );
        Ok(())
    }
}

#[test]
fn desktop_and_join_shortcuts_write_the_effective_layer() {
    let mut doc = "[os.macos.plugins.'builtin.calendar'.preferences]\nauto-join='false'"
        .parse::<DocumentMut>()
        .unwrap();
    let parse = |doc: &DocumentMut| {
        AeroCastConfig::parse_for_profile(&doc.to_string(), cast_platform::OsProfile::Macos)
            .unwrap()
    };
    let prefs = Preferences::new(&parse(&doc));
    prefs.toggle(&mut doc, "macos", "toggle-auto-join").unwrap();
    prefs
        .toggle(&mut doc, "macos", "toggle-desktop-widgets")
        .unwrap();
    let config = parse(&doc);
    assert_eq!(
        config.plugin_overrides[CAL].preferences["auto-join"],
        "true"
    );
    assert_eq!(
        config.plugin_overrides[WIDGETS].preferences["desktop"],
        "true"
    );
    Preferences::new(&config)
        .toggle(&mut doc, "macos", "toggle-auto-join")
        .unwrap();
    assert_eq!(
        parse(&doc).plugin_overrides[CAL].preferences["auto-join"],
        "false"
    );
}

impl Field {
    fn path(&self) -> String {
        if self.plugin == STOCKS {
            return "plugins.builtin.stocks.enabled".into();
        }
        format!("plugins.{}.preferences.{}", self.plugin, self.key)
    }

    fn valid(&self, value: &str) -> bool {
        match self.control {
            Control::Order => {
                Widget::order(value)
                    .iter()
                    .map(|k| k.id())
                    .collect::<Vec<_>>()
                    .join(",")
                    == value
            }
            Control::Toggle => matches!(value, "true" | "false"),
            Control::Choice(options) => options.contains(&value),
            Control::Number(min, max, _) => {
                value.parse::<u16>().is_ok_and(|n| (min..=max).contains(&n))
            }
            Control::Color => appearance::color(value).is_some(),
        }
    }

    fn row(&self, query: &str) -> Option<CatalogEntry> {
        let group = match self.plugin {
            CAL => "Calendar",
            WIDGETS => "Widgets",
            _ => "Calculator",
        };
        let path = self.path();
        let label = format!("{group} {} {path}", self.title).to_lowercase();
        let matches = |s: &str| s.split_whitespace().all(|word| label.contains(word));
        let input = if matches(query) {
            None
        } else {
            let (filter, value) = query.rsplit_once(' ')?;
            if !matches(filter) || !self.valid(value) {
                return None;
            }
            Some(value)
        };
        let mut current = self.current.clone();
        let choices = match self.control {
            Control::Order => {
                let order = Widget::order(&current);
                let actions = order
                    .iter()
                    .skip(1)
                    .map(|kind| {
                        let ids = std::iter::once(kind)
                            .chain(order.iter().filter(|k| *k != kind))
                            .map(|k| k.id())
                            .collect::<Vec<_>>()
                            .join(",");
                        action(
                            &format!("integration:{ids}"),
                            &format!("Move {} to Top", kind.label()),
                        )
                    })
                    .collect();
                let mut row = entry(&self.title, self.hint, actions);
                row.payload.insert("group".into(), group.into());
                row.payload.insert("setting".into(), path);
                row.payload.insert(
                    "current".into(),
                    order
                        .iter()
                        .map(|k| k.label())
                        .collect::<Vec<_>>()
                        .join(" → "),
                );
                return Some(row);
            }
            Control::Toggle => {
                current = if self.current == "true" { "On" } else { "Off" }.into();
                &["true", "false"][..]
            }
            Control::Number(_, _, choices) | Control::Choice(choices) => choices,
            Control::Color => &["#6366F1", "#F59E0B", "#14B8A6", "#EC4899"],
        };
        let actions = input
            .as_slice()
            .iter()
            .chain(choices.iter().filter(|_| input.is_none()))
            .filter(|v| !self.current.eq_ignore_ascii_case(v))
            .map(|v| {
                let title = match *v {
                    "true" => "Turn On".to_owned(),
                    "false" => "Turn Off".to_owned(),
                    _ => format!("Set to {v}"),
                };
                action(&format!("integration:{v}"), &title)
            })
            .collect::<Vec<_>>();
        actions.first()?;
        let mut row = entry(&self.title, self.hint, actions);
        row.payload.insert("group".into(), group.into());
        row.payload.insert("setting".into(), path);
        row.payload.insert("current".into(), current);
        Some(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::OsProfile;

    #[test]
    fn moving_a_widget_to_the_top_preserves_the_other_positions() {
        let source = "[plugins.'builtin.widgets'.preferences]\nfirst = 'schedule'";
        let cfg = AeroCastConfig::parse_for_profile(source, OsProfile::Macos).unwrap();
        let prefs = Preferences::new(&cfg);
        let row = prefs.rows("widget order").next().unwrap();
        assert!(row.payload["current"].starts_with("My Schedule"));
        let move_today = row
            .actions
            .iter()
            .find(|a| a.title.contains("Today"))
            .unwrap();
        let mut doc = source.parse::<DocumentMut>().unwrap();
        assert!(
            prefs
                .write(&mut doc, "macos", &row.payload, "integration:today,today")
                .is_err()
        );
        prefs
            .write(&mut doc, "macos", &row.payload, &move_today.id.0)
            .unwrap();
        assert_eq!(
            doc["plugins"][WIDGETS]["preferences"]["order"].as_str(),
            Some("today,schedule,next-event,now-playing")
        );
    }

    #[test]
    fn switching_off_one_feed_hides_its_url_and_survives_reordering() {
        let source = "[calendar]\nfeeds = ['https://first.example/private/path.ics', 'https://second.example/b.ics']";
        let cfg = AeroCastConfig::parse_for_profile(source, OsProfile::Macos).unwrap();
        let prefs = Preferences::new(&cfg);
        let row = prefs.rows("feed first.example").next().unwrap();
        assert!(!format!("{row:?}").contains("private/path"));
        let mut doc = source.parse::<DocumentMut>().unwrap();
        prefs
            .write(&mut doc, "macos", &row.payload, &row.actions[0].id.0)
            .unwrap();
        let mut updated =
            AeroCastConfig::parse_for_profile(&doc.to_string(), OsProfile::Macos).unwrap();
        updated.calendar.feeds.reverse();
        let calendar = calendar::plugin(
            &updated,
            Arc::new(cast_platform::MockPlatformBackend::default()),
        );
        assert_eq!(
            calendar.manifest().capabilities.network_domains,
            ["second.example"]
        );
    }

    #[test]
    fn numeric_edits_are_validated_and_written_to_the_effective_layer() {
        let source = "[os.macos.plugins.'builtin.calc']\npreferences = { rem-base = '14', colors = 'false' }";
        let cfg = AeroCastConfig::parse_for_profile(source, OsProfile::Macos).unwrap();
        let prefs = Preferences::new(&cfg);
        let mut doc = source.parse::<DocumentMut>().unwrap();
        let row = prefs.rows("rem 18").next().unwrap();
        assert_eq!(row.payload["current"], "14");
        assert!(
            prefs
                .write(&mut doc, "macos", &row.payload, "integration:0")
                .is_err()
        );
        prefs
            .write(&mut doc, "macos", &row.payload, &row.actions[0].id.0)
            .unwrap();
        let updated =
            AeroCastConfig::parse_for_profile(&doc.to_string(), OsProfile::Macos).unwrap();
        let saved = &updated.plugin_overrides[CALC].preferences;
        assert_eq!(saved["rem-base"], "18");
        assert_eq!(saved["colors"], "false");
    }
}
