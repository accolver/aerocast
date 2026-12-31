//! On-demand previews. Never read private widget data in root search.
use super::*;
#[cfg(any(unix, test))]
use cast_platform::system::Runner;
use cast_platform::system::SystemAction;

const WIDGETS: &str = "builtin.widgets";
const TODOIST: &str = "builtin.todoist";
const HINT: &str = "Filter widgets…";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Next,
    Schedule,
    Today,
    Playing,
}

impl Kind {
    pub(crate) const ALL: [Self; 4] = [Self::Next, Self::Schedule, Self::Today, Self::Playing];
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Next => "next-event",
            Self::Schedule => "schedule",
            Self::Today => "today",
            Self::Playing => "now-playing",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Next => "Next Event",
            Self::Schedule => "My Schedule",
            Self::Today => "Today for Todoist",
            Self::Playing => "Now Playing",
        }
    }

    pub(crate) fn order(raw: &str) -> Vec<Self> {
        let mut order = Vec::new();
        for kind in raw
            .split(',')
            .filter_map(|s| Self::ALL.into_iter().find(|k| k.id() == s.trim()))
            .chain(Self::ALL)
        {
            if !order.contains(&kind) {
                order.push(kind);
            }
        }
        order
    }
}

pub(super) struct Menu {
    before: i64,
    after: i64,
    pub(super) refresh: Duration,
}

impl Menu {
    pub(super) fn visible(&self, now: Timestamp, start: Timestamp) -> bool {
        let delta = start.as_second() - now.as_second();
        (-self.after * 60..=self.before * 60).contains(&delta)
    }
}

struct Widgets {
    calendar: Calendar,
    order: Vec<Kind>,
    media_controls: Vec<(&'static str, &'static str, SystemAction)>,
    tasks: Option<Box<dyn BuiltinPlugin>>,
    snapshot: Mutex<Snapshot>,
}

#[derive(Default)]
struct Snapshot {
    track: Option<(String, String)>,
    task_error: Option<String>,
    calendar_failed: bool,
}

pub(crate) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(configured_widgets(config, backend))
}

fn configured_widgets(config: &AeroCastConfig, backend: Arc<dyn PlatformBackend>) -> Widgets {
    let pref = |name: &str| {
        config
            .plugin_overrides
            .get(WIDGETS)?
            .preferences
            .get(name)
            .map(String::as_str)
    };
    let minutes = |name, default: i64| {
        pref(name)
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(default)
            .clamp(0, 10080)
    };
    let mut calendar = configured(config, backend.clone());
    calendar.display.menu = Some(Menu {
        before: minutes("show-before", 1440),
        after: minutes("hide-after", 15),
        refresh: Duration::from_secs(minutes("refresh", 5).max(1) as u64 * 60),
    });
    calendar.display.hide_all_day |= pref("show-all-day") != Some("true");
    calendar.display.meetings_only |= pref("meetings-only") == Some("true");
    let enabled = |provider: &str, command: &str| {
        config.is_plugin_enabled(provider)
            && !config
                .search
                .disabled_commands
                .contains(&format!("{provider}:{command}"))
    };
    let mut order = Kind::order(pref("order").or_else(|| pref("first")).unwrap_or_default());
    if !enabled(WIDGETS, "preview") {
        order.clear();
    }
    order.retain(|kind| match kind {
        Kind::Next | Kind::Schedule => enabled(ID, "search") && pref(kind.id()) != Some("false"),
        Kind::Today => enabled(TODOIST, "my-tasks") && pref(kind.id()) == Some("true"),
        Kind::Playing => {
            backend.system().is_some()
                && enabled("builtin.system", "media-play-pause")
                && pref(kind.id()) == Some("true")
        }
    });
    let tasks = order
        .contains(&Kind::Today)
        .then(|| todoist::plugin(config, backend));
    Widgets {
        calendar,
        order,
        media_controls: [
            ("media-next", "Next Track", SystemAction::MediaNext),
            (
                "media-previous",
                "Previous Track",
                SystemAction::MediaPrevious,
            ),
        ]
        .into_iter()
        .filter(|(id, _, _)| enabled("builtin.system", id))
        .collect(),
        tasks,
        snapshot: Mutex::default(),
    }
}

/// Omit the whole token, including any credentials, query or fragment.
pub(super) fn desktop_text(text: &str) -> String {
    text.split_whitespace()
        .filter(|word| {
            let lower = word.to_ascii_lowercase();
            if ["//", "www.", "mailto:", "tel:", "data:"]
                .iter()
                .any(|prefix| lower.contains(prefix))
            {
                return false;
            }
            // A pasted invite may omit its scheme, even inside punctuation.
            !lower
                .split(['/', '?', '#', ':', '(', ')', '[', ']', '<', '>', ','])
                .any(|part| {
                    part.trim_matches('.')
                        .rsplit_once('.')
                        .is_some_and(|(host, suffix)| {
                            !host.is_empty()
                                && suffix.len() >= 2
                                && suffix.bytes().all(|b| b.is_ascii_alphabetic())
                        })
                })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn desktop_time(
    now: Timestamp,
    start: &Zoned,
    end: Timestamp,
    all_day: bool,
    badge: &str,
) -> String {
    let zone = start.time_zone();
    let today = now.to_zoned(zone.clone()).date() == start.date();
    let prefix = if !today {
        start.strftime("%b %-d").to_string()
    } else if all_day {
        return "All day".into();
    } else if let Some(minutes) = badge.strip_suffix('m') {
        format!("{minutes} min")
    } else {
        badge.to_owned()
    };
    if all_day {
        return format!("{prefix} · All day");
    }
    let mut label = format!("{prefix} · {}", start.strftime("%H:%M"));
    if end > start.timestamp() {
        let end = end.to_zoned(zone.clone());
        let fmt = if end.date() == start.date() {
            "%H:%M"
        } else {
            "%b %-d %H:%M"
        };
        label.push_str(&format!("–{}", end.strftime(fmt)));
    }
    label
}

fn desktop_row(row: &CatalogEntry) -> (String, String) {
    let subtitle = row.subtitle.as_deref().unwrap_or_default();
    let detail = subtitle
        .strip_prefix(&row.category)
        .unwrap_or(subtitle)
        .trim_start_matches(" · ");
    let mut title = desktop_text(&row.title);
    if title.is_empty() {
        title = "Untitled".into();
    }
    (title, desktop_text(detail))
}

/// A private instance keeps background refreshes from invalidating action IDs
/// in an open Widget Previews list.
pub struct DesktopWidgets(Widgets);

impl DesktopWidgets {
    pub fn new(config: &AeroCastConfig, backend: Arc<dyn PlatformBackend>) -> Option<Self> {
        if config
            .plugin_overrides
            .get(WIDGETS)?
            .preferences
            .get("desktop")?
            != "true"
        {
            return None;
        }
        let mut widgets = configured_widgets(config, backend);
        widgets.calendar.display.desktop = true;
        (!widgets.order.is_empty()).then_some(Self(widgets))
    }

    pub fn interval(&self) -> Duration {
        self.0.calendar.display.menu.as_ref().unwrap().refresh
    }

    pub fn refresh(&self, cancelled: &dyn Fn() -> bool) -> Vec<cast_protocol::DesktopSection> {
        let widgets = &self.0;
        if cancelled() || widgets.calendar.backend.is_session_locked() {
            return vec![];
        }
        widgets.calendar.clear_session();
        widgets.load(cancelled);
        let result = widgets.search("", 32, cancelled);
        if cancelled() || widgets.calendar.backend.is_session_locked() {
            widgets.clear_session();
            return vec![];
        }
        let snapshot = widgets.snapshot.lock().unwrap();
        widgets
            .order
            .iter()
            .map(|kind| {
                let heading = kind.label();
                let items = result
                    .iter()
                    .flatten()
                    .filter(|r| r.category == heading)
                    .map(desktop_row)
                    .collect();
                let empty = match kind {
                    Kind::Today if snapshot.task_error.is_some() => "Check your Todoist connection",
                    Kind::Today => "No more tasks due today",
                    Kind::Playing => "No track available",
                    _ if snapshot.calendar_failed => "Check your calendar sources",
                    Kind::Next => "No upcoming events",
                    Kind::Schedule => "Nothing else scheduled",
                };
                cast_protocol::DesktopSection {
                    heading,
                    title_lines: if *kind == Kind::Next { 2 } else { 1 },
                    items,
                    empty,
                }
            })
            .collect()
    }
}

fn preview() -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(WIDGETS),
        stable_key: StableCommandKey::new(WIDGETS, "preview"),
        title: "Widget Previews".into(),
        subtitle: Some("View your enabled widgets".into()),
        keywords: vec![
            "calendar widgets".into(),
            "next event".into(),
            "schedule".into(),
            "agenda".into(),
            "today for todoist".into(),
            "now playing".into(),
        ],
        actions: vec![
            action("preview", "Show Widgets"),
            action("refresh-desktop", "Refresh Desktop Widgets"),
        ],
        ..command()
    }
}

#[cfg(any(unix, test))]
fn track(runner: &impl Runner, mac: bool) -> Option<(String, String)> {
    let raw = if mac {
        runner.run("nowplaying-cli", &["get", "title", "artist"])
    } else {
        runner.run(
            "playerctl",
            &["metadata", "--format", "{{title}}\n{{artist}}"],
        )
    }
    .ok()?;
    let mut lines = raw
        .lines()
        .map(|s| {
            s.trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(256)
                .collect::<String>()
        })
        .map(|s| {
            if matches!(s.as_str(), "null" | "(null)" | "nil") {
                String::new()
            } else {
                s
            }
        });
    let title = lines.next().filter(|s| !s.is_empty())?;
    Some((title, lines.next().unwrap_or_default()))
}

fn track_row(title: String, artist: &str) -> CatalogEntry {
    let label = Kind::Playing.label();
    CatalogEntry {
        title,
        subtitle: Some(if artist.is_empty() {
            label.into()
        } else {
            format!("{label} · {artist}")
        }),
        category: label.into(),
        actions: vec![
            action("toggle", "Play / Pause"),
            secondary_action("copy-track", "Copy Track Info", None),
        ],
        icon: IconSpec::Symbol("♫".into()),
        ..preview()
    }
}

impl Widgets {
    fn has_calendar(&self) -> bool {
        self.order
            .iter()
            .any(|kind| matches!(kind, Kind::Next | Kind::Schedule))
    }

    fn load(&self, cancelled: &dyn Fn() -> bool) -> PluginActionOutcome {
        let mut snapshot = Snapshot::default();
        if let Some(tasks) = &self.tasks {
            let result = tasks.execute_cancellable(
                &StableCommandKey::new(TODOIST, "my-tasks"),
                "open",
                &BTreeMap::new(),
                None,
                cancelled,
            );
            snapshot.task_error = match result {
                PluginActionOutcome::PushSearch { .. } => None,
                PluginActionOutcome::Error(message) => Some(message),
                _ => Some("Run Connect Todoist to view tasks".into()),
            };
        }
        if self.order.contains(&Kind::Playing) && !cancelled() {
            let start = Instant::now();
            let stop = || cancelled() || start.elapsed() > Duration::from_secs(2);
            #[cfg(unix)]
            {
                snapshot.track = track(
                    &system_runner::Native(&stop),
                    self.calendar.backend.profile() == OsProfile::Macos,
                );
            }
            #[cfg(windows)]
            {
                snapshot.track = self.calendar.backend.now_playing(&stop);
            }
        }
        let mut current = self.snapshot.lock().unwrap();
        if cancelled() || self.calendar.backend.is_session_locked() {
            drop(current);
            self.clear_session();
            return PluginActionOutcome::Error("Cancelled".into());
        }
        *current = snapshot;
        PluginActionOutcome::PushSearch {
            placeholder: HINT.into(),
        }
    }

    fn today(
        &self,
        query: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let Some(tasks) = &self.tasks else {
            return Ok(vec![]);
        };
        let today = Zoned::now().date().to_string();
        // The provider prefixes subtitles with an ISO due date, then @labels.
        // Filter the entire bounded snapshot before limiting the preview.
        Ok(tasks
            .search(query, 500, cancelled)?
            .into_iter()
            .filter(|row| {
                row.subtitle
                    .as_deref()
                    .and_then(|s| s.split_whitespace().next())
                    == Some(today.as_str())
            })
            .take(10)
            .map(|mut row| {
                row.payload.insert("source-key".into(), row.stable_key.0);
                row.stable_key = StableCommandKey::new(WIDGETS, "preview");
                row.plugin_id = PluginId::new(WIDGETS);
                row.category = Kind::Today.label().into();
                row.subtitle = Some(format!(
                    "{} · {}",
                    row.category,
                    row.subtitle.unwrap_or_default()
                ));
                row.actions = vec![action("open-task", "Open in Todoist")];
                row
            })
            .collect())
    }
}

impl BuiltinPlugin for Widgets {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            WIDGETS,
            "Widgets",
            "Preview calendar events, tasks and media",
            vec![CommandContribution {
                id: "preview".into(),
                title: preview().title,
                subtitle: preview().subtitle,
                mode: CommandMode::View,
                keywords: preview().keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        );
        if self.has_calendar() {
            manifest.capabilities = self.calendar.manifest().capabilities;
            manifest.capabilities.filesystem_write.clear();
        }
        if let Some(tasks) = &self.tasks {
            let caps = tasks.manifest().capabilities;
            manifest
                .capabilities
                .network_domains
                .extend(caps.network_domains);
            manifest
                .capabilities
                .exec_binaries
                .extend(caps.exec_binaries);
            manifest.capabilities.exec_binaries.sort();
            manifest.capabilities.exec_binaries.dedup();
        }
        if self.order.contains(&Kind::Playing) && self.calendar.backend.profile() != OsProfile::Windows {
            manifest.capabilities.exec_binaries.push(
                if self.calendar.backend.profile() == OsProfile::Macos {
                    "nowplaying-cli".into()
                } else {
                    "playerctl".into()
                },
            );
        }
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        if !self.order.is_empty() {
            vec![preview()]
        } else {
            vec![]
        }
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.widgets:preview"
            && action == "preview"
            && self.has_calendar()
            && self.tasks.is_none()
            && !self.order.contains(&Kind::Playing))
        .then_some(HINT)
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn clear_session(&self) {
        self.calendar.clear_session();
        if let Some(tasks) = &self.tasks {
            tasks.clear_session();
        }
        *self.snapshot.lock().unwrap() = Snapshot::default();
    }

    fn search_root(
        &self,
        _: &str,
        _: usize,
        _: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        Ok(vec![])
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if self.order.is_empty() || limit == 0 || cancelled() {
            return Ok(vec![]);
        }
        if self.calendar.backend.is_session_locked() {
            self.clear_session();
            return Ok(vec![]);
        }
        let mut next = None;
        let mut schedule = vec![];
        let mut errors = Vec::new();
        if self.has_calendar() {
            let count = if self.order.contains(&Kind::Schedule) {
                10
            } else {
                1
            };
            match self.calendar.search(query, count, cancelled) {
                Ok(events) => {
                    for (i, mut row) in events.into_iter().enumerate() {
                        let first = i == 0 && self.order.contains(&Kind::Next);
                        let kind = if first { Kind::Next } else { Kind::Schedule };
                        row.plugin_id = PluginId::new(WIDGETS);
                        row.stable_key = StableCommandKey::new(WIDGETS, "preview");
                        row.category = kind.label().into();
                        row.subtitle = Some(format!(
                            "{} · {}",
                            row.category,
                            row.subtitle.take().unwrap_or_default()
                        ));
                        if first {
                            next = Some(row);
                        } else {
                            schedule.push(row);
                        }
                    }
                }
                Err(message) => {
                    if self.calendar.display.desktop {
                        self.snapshot.lock().unwrap().calendar_failed = true;
                    }
                    errors.push(message);
                }
            }
        }
        let mut rows = vec![];
        for kind in &self.order {
            if cancelled() || self.calendar.backend.is_session_locked() {
                return Ok(vec![]);
            }
            match kind {
                Kind::Next => rows.extend(next.take()),
                Kind::Schedule => rows.append(&mut schedule),
                Kind::Today => {
                    if let Some(error) = self.snapshot.lock().unwrap().task_error.clone() {
                        errors.push(error);
                    } else {
                        rows.extend(self.today(query, cancelled)?);
                    }
                }
                Kind::Playing => {
                    if let Some((title, artist)) = self.snapshot.lock().unwrap().track.clone() {
                        if format!("{title} {artist}")
                            .to_lowercase()
                            .contains(&query.trim().to_lowercase())
                        {
                            let mut row = track_row(title, &artist);
                            row.actions
                                .extend(self.media_controls.iter().map(|(id, label, _)| {
                                    secondary_action(id, *label, Some("Playback"))
                                }));
                            rows.push(row);
                        }
                    } else {
                        errors.push(
                            "No media metadata. Start playback and check your media helper.".into(),
                        );
                    }
                }
            }
            if rows.len() >= limit {
                break;
            }
        }
        rows.truncate(limit);
        if rows.is_empty() && !errors.is_empty() && query.trim().is_empty() {
            return Err(errors.join(" · "));
        }
        Ok(rows)
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        fallback: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(key, action, payload, fallback, &|| false)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        fallback: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if key.as_str() != "builtin.widgets:preview"
            || self.order.is_empty()
            || cancelled()
            || self.calendar.backend.is_session_locked()
        {
            return PluginActionOutcome::Error("Widget unavailable".into());
        }
        match action {
            "preview" => return self.load(cancelled),
            "toggle" | "media-next" | "media-previous" | "copy-track"
                if self.order.contains(&Kind::Playing)
                    && self.snapshot.lock().unwrap().track.is_some() =>
            {
                if action == "copy-track" {
                    let Some((title, artist)) = self.snapshot.lock().unwrap().track.clone() else {
                        return PluginActionOutcome::Error("No track available".into());
                    };
                    return PluginActionOutcome::CopyToClipboard {
                        text: if artist.is_empty() {
                            title
                        } else {
                            format!("{title} — {artist}")
                        },
                        concealed: true,
                        hud: Some("Copied track info".into()),
                        hide_overlay: true,
                    };
                }
                let operation = if action == "toggle" {
                    &SystemAction::MediaPlayPause
                } else if let Some((_, _, operation)) =
                    self.media_controls.iter().find(|(id, _, _)| *id == action)
                {
                    operation
                } else {
                    return PluginActionOutcome::Error("Media control unavailable".into());
                };
                let Some(system) = self.calendar.backend.system() else {
                    return PluginActionOutcome::Error("No media controls".into());
                };
                return match system.perform(operation, cancelled) {
                    Ok(()) => PluginActionOutcome::Done {
                        hide_overlay: false,
                        hud: None,
                        toast: None,
                    },
                    Err(message) => PluginActionOutcome::Error(message),
                };
            }
            "open-task" => {
                if let Some(tasks) = &self.tasks
                    && let Some(source) = payload.get("source-key")
                    && source.starts_with("builtin.todoist:task-")
                {
                    return tasks.execute_cancellable(
                        &StableCommandKey(source.clone()),
                        "open",
                        payload,
                        None,
                        cancelled,
                    );
                }
                return PluginActionOutcome::Error("Unknown task".into());
            }
            "copy"
            | "copy-event"
            | "copy-meeting"
            | "copy-location"
            | "copy-notes"
            | "join"
            | "confirm-join"
            | "open"
            | "detail"
            | "open-link"
            | "open-maps"
            | "duplicate"
                if self.has_calendar() => {}
            _ => return PluginActionOutcome::Error("Unknown widget action".into()),
        }
        self.calendar.execute_cancellable(
            &StableCommandKey::new(ID, "search"),
            action,
            payload,
            fallback,
            cancelled,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_meetings_use_local_dates_rooms_and_no_private_links() {
        let backend = Arc::new(cast_platform::MockPlatformBackend::default());
        let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
        cfg.calendar.eventkit = "off".into();
        cfg.plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences
            .insert("disable-local".into(), "true".into());
        cfg.plugin_overrides
            .entry(WIDGETS.into())
            .or_default()
            .preferences
            .insert("desktop".into(), "true".into());
        let widgets = DesktopWidgets::new(&cfg, backend).unwrap();
        let now: Timestamp = "2026-03-01T23:38:00Z".parse().unwrap();
        let local = TimeZone::get("America/New_York").unwrap();
        let mut events = ConnectedEvents::default();
        let title = "Product planning with London and Montreal teams";
        for (minutes, room) in [(10_i64, "Studio 2"), (600, "https://zoom.us/j/123")] {
            let at = |n: i64| {
                now.checked_add(n.minutes())
                    .unwrap()
                    .to_zoned(local.clone())
            };
            events.add(
                title.into(),
                (at(minutes), at(minutes + 30)),
                false,
                room.into(),
                "Private notes".into(),
                vec!["https://meet.google.com/abc-defg-hij".into()],
            );
        }
        let rows = widgets
            .0
            .calendar
            .agenda_with("", 10, &|| false, now, local, &events, false)
            .unwrap();
        assert_eq!(rows[0].title, title);
        assert_eq!(
            rows[0].subtitle.as_deref(),
            Some("In 10 min · 18:48–19:18 · Studio 2")
        );
        assert_eq!(rows[1].subtitle.as_deref(), Some("Mar 2 · 04:38–05:08"));
    }

    #[test]
    fn desktop_task_and_media_rows_hide_links_in_both_fields() {
        let title = "Planning https://zoom.us/j/123?pwd=secret";
        let detail = "Team meet.google.com/abc-defg-hij";
        let task = CatalogEntry {
            title: title.into(),
            category: Kind::Today.label().into(),
            subtitle: Some(format!("{} · {detail}", Kind::Today.label())),
            ..preview()
        };
        for row in [task, track_row(title.into(), detail)] {
            assert_eq!(desktop_row(&row), ("Planning".into(), "Team".into()));
        }
    }

    #[test]
    fn desktop_redacts_embedded_links_from_titles_and_rooms() {
        let backend = Arc::new(cast_platform::MockPlatformBackend::default());
        let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
        cfg.calendar.eventkit = "off".into();
        cfg.plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences
            .insert("disable-local".into(), "true".into());
        let mut calendar = configured(&cfg, backend);
        calendar.display.desktop = true;
        let now: Timestamp = "2026-03-01T23:38:00Z".parse().unwrap();
        let at = |n: i64| {
            now.checked_add(n.minutes())
                .unwrap()
                .to_zoned(TimeZone::UTC)
        };
        let mut events = ConnectedEvents::default();
        for (i, link) in ["meet.google.com/abc-defg-hij", "https://zoom.us/j/123"]
            .into_iter()
            .enumerate()
        {
            events.add(
                format!("Planning ({link})"),
                (at(10 + i as i64), at(40)),
                false,
                format!("Studio 2 {link}"),
                String::new(),
                vec![],
            );
        }
        let rows = calendar
            .agenda_with("", 10, &|| false, now, TimeZone::UTC, &events, false)
            .unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row.title, "Planning");
            let detail = row.subtitle.unwrap();
            assert!(detail.ends_with(" · Studio 2"), "{detail}");
            assert!(!detail.contains("google") && !detail.contains("zoom"));
        }
    }

    #[test]
    fn desktop_local_midnight_and_dst_use_wall_clock_ranges() {
        let zone = TimeZone::get("America/New_York").unwrap();
        let now: Timestamp = "2026-03-08T04:45:00Z".parse().unwrap();
        let at = |n: i64| now.checked_add(n.minutes()).unwrap();
        let label = |n, end| {
            desktop_time(
                now,
                &at(n).to_zoned(zone.clone()),
                at(end),
                false,
                &relative_time_badge(now, at(n), &zone),
            )
        };
        assert_eq!(label(10, 40), "In 10 min · 23:55–Mar 8 00:25");
        assert_eq!(label(20, 50), "Mar 8 · 00:05–00:35");
        assert_eq!(label(105, 165), "Mar 8 · 01:30–03:30");
    }

    #[test]
    fn desktop_task_success_does_not_mask_calendar_failure() {
        let backend = Arc::new(cast_platform::MockPlatformBackend::default());
        let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
        cfg.calendar.eventkit = "off".into();
        let mut widgets = configured_widgets(&cfg, backend);
        widgets.calendar.sources = vec!["missing.ics".into()];
        widgets.calendar.display.desktop = true;
        widgets.order = vec![Kind::Today, Kind::Next, Kind::Schedule];
        widgets.tasks = Some(Box::new(Tasks));
        let sections = DesktopWidgets(widgets).refresh(&|| false);
        assert_eq!(sections[0].items[0].0, "Email Sam");
        assert_eq!(sections[1].empty, "Check your calendar sources");
        assert_eq!(sections[2].empty, "Check your calendar sources");
    }

    #[test]
    fn desktop_follows_order_interval_lock_and_dependency_state() {
        let backend = Arc::new(cast_platform::MockPlatformBackend::default());
        let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
        assert!(DesktopWidgets::new(&cfg, backend.clone()).is_none());
        let prefs = &mut cfg
            .plugin_overrides
            .entry(WIDGETS.into())
            .or_default()
            .preferences;
        prefs.insert("desktop".into(), "true".into());
        prefs.insert("refresh".into(), "2".into());
        prefs.insert("order".into(), "schedule,next-event".into());
        cfg.calendar.eventkit = "off".into();
        cfg.plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences
            .insert("disable-local".into(), "true".into());
        let widgets = DesktopWidgets::new(&cfg, backend.clone()).unwrap();
        assert_eq!(widgets.interval(), Duration::from_secs(120));
        let sections = widgets.refresh(&|| false);
        assert_eq!(sections[0].title_lines, 1);
        assert_eq!(sections[1].title_lines, 2);
        assert_eq!(
            sections.iter().map(|s| s.heading).collect::<Vec<_>>(),
            ["My Schedule", "Next Event"]
        );
        *backend.locked.lock().unwrap() = true;
        assert!(widgets.refresh(&|| false).is_empty());
        cfg.search
            .disabled_commands
            .insert("builtin.calendar:search".into());
        assert!(DesktopWidgets::new(&cfg, backend).is_none());
    }

    #[test]
    fn reads_media_metadata_with_the_native_helper_and_ignores_missing_titles() {
        struct Media;
        impl Runner for Media {
            fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
                match program {
                    "playerctl" => {
                        assert_eq!(args[0], "metadata");
                        Ok("Track\nArtist\n".into())
                    }
                    "nowplaying-cli" => {
                        assert_eq!(args, ["get", "title", "artist"]);
                        Ok("(null)\n(null)\n".into())
                    }
                    _ => unreachable!(),
                }
            }
        }
        assert_eq!(
            track(&Media, false),
            Some(("Track".into(), "Artist".into()))
        );
        assert_eq!(track(&Media, true), None);
    }

    struct Tasks;
    impl BuiltinPlugin for Tasks {
        fn manifest(&self) -> PluginManifest {
            builtin_manifest(TODOIST, "Todoist", "Test", vec![])
        }
        fn search(
            &self,
            _: &str,
            _: usize,
            _: &dyn Fn() -> bool,
        ) -> Result<Vec<CatalogEntry>, String> {
            let today = Zoned::now().date();
            Ok([
                format!("{today} · @work"),
                "@not-due".into(),
                today.tomorrow().unwrap().to_string(),
            ]
            .into_iter()
            .map(|subtitle| CatalogEntry {
                title: "Email Sam".into(),
                subtitle: Some(subtitle),
                stable_key: StableCommandKey::new(TODOIST, "task-2-0"),
                payload: BTreeMap::from([("task".into(), "123".into())]),
                ..preview()
            })
            .collect())
        }
        fn execute(
            &self,
            key: &StableCommandKey,
            action: &str,
            payload: &BTreeMap<String, String>,
            _: Option<&str>,
        ) -> PluginActionOutcome {
            if key.as_str() == "builtin.todoist:my-tasks" && action == "open" {
                return PluginActionOutcome::PushSearch {
                    placeholder: HINT.into(),
                };
            }
            assert_eq!(key.as_str(), "builtin.todoist:task-2-0");
            assert_eq!(action, "open");
            assert_eq!(payload["task"], "123");
            PluginActionOutcome::Done {
                hide_overlay: true,
                hud: None,
                toast: None,
            }
        }
    }

    #[test]
    fn previews_are_ordered_private_and_delegate_only_open_to_the_task_provider() {
        let backend = Arc::new(cast_platform::MockPlatformBackend::default());
        let cfg = AeroCastConfig::default_for_profile(backend.profile());
        let widgets = Widgets {
            calendar: configured(&cfg, backend),
            order: vec![Kind::Playing, Kind::Today],
            media_controls: vec![("media-next", "Next Track", SystemAction::MediaNext)],
            tasks: Some(Box::new(Tasks)),
            snapshot: Mutex::new(Snapshot {
                track: Some(("Track".into(), "Artist".into())),
                ..Snapshot::default()
            }),
        };
        assert!(widgets.search_root("", 10, &|| false).unwrap().is_empty());
        let rows = widgets.search("", 10, &|| false).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "Track");
        assert!(rows[0].actions.iter().any(|a| a.id.0 == "media-next"));
        assert!(
            matches!(widgets.execute(&rows[0].stable_key, "copy-track", &rows[0].payload, None),
            PluginActionOutcome::CopyToClipboard { text, concealed: true, .. } if text == "Track — Artist")
        );
        let task = &rows[1];
        assert_eq!(task.title, "Email Sam");
        assert_eq!(task.stable_key.as_str(), "builtin.widgets:preview");
        assert_eq!(task.actions.len(), 1);
        assert!(matches!(
            widgets.execute(&task.stable_key, "open-task", &task.payload, None),
            PluginActionOutcome::Done { .. }
        ));
        assert!(matches!(
            widgets.execute(&task.stable_key, "complete", &task.payload, None),
            PluginActionOutcome::Error(_)
        ));
        assert_eq!(widgets.search("", 1, &|| false).unwrap().len(), 1);
        widgets.clear_session();
        assert!(widgets.snapshot.lock().unwrap().track.is_none());
    }

    #[test]
    fn todoist_requires_both_opt_ins_and_the_my_tasks_command() {
        let backend = Arc::new(cast_platform::MockPlatformBackend::default());
        let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
        cfg.plugin_overrides.entry(ID.into()).or_default().enabled = false;
        cfg.plugin_overrides
            .entry(WIDGETS.into())
            .or_default()
            .preferences
            .insert("today".into(), "true".into());
        assert!(plugin(&cfg, backend.clone()).root_items().is_empty());
        cfg.plugin_overrides
            .entry(TODOIST.into())
            .or_default()
            .enabled = true;
        let widgets = plugin(&cfg, backend.clone());
        assert_eq!(
            widgets.manifest().capabilities.network_domains,
            ["api.todoist.com"]
        );
        assert!(
            widgets
                .search_placeholder(&preview().stable_key, "preview")
                .is_none()
        );
        cfg.search
            .disabled_commands
            .insert("builtin.todoist:my-tasks".into());
        assert!(plugin(&cfg, backend).root_items().is_empty());
    }

    #[test]
    fn widget_windows_are_inclusive_and_disabled_widgets_skip_sources() {
        let menu = Menu {
            before: 30,
            after: 5,
            refresh: Duration::from_secs(60),
        };
        let now = Timestamp::from_second(0).unwrap();
        for (delta, expected) in [(-301, false), (-300, true), (1800, true), (1801, false)] {
            assert_eq!(
                menu.visible(now, Timestamp::from_second(delta).unwrap()),
                expected
            );
        }
        let backend = Arc::new(cast_platform::MockPlatformBackend::default());
        let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
        cfg.calendar.sources.push("/not/a/real/file.ics".into());
        cfg.plugin_overrides.entry(ID.into()).or_default().enabled = false;
        let widgets = plugin(&cfg, backend);
        assert!(widgets.root_items().is_empty());
        assert!(widgets.search("", 5, &|| false).unwrap().is_empty());
    }
}
