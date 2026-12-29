//! Automatic joining uses a dedicated agenda. It never changes the live picker.
use super::*;

pub struct AutoJoin {
    calendar: Calendar,
    lead: i64,
}

/// One automatic launch per start time, including across reloads and unlocks.
/// Retain no titles, participants, or meeting URLs.
#[derive(Clone, Default)]
pub struct JoinedMeetings(Arc<Mutex<Vec<i64>>>);

pub(super) fn due(now: i64, start: i64, lead: i64) -> bool {
    (0..60).contains(&(now - (start - lead)))
}

impl AutoJoin {
    pub fn new(config: &AeroCastConfig, backend: Arc<dyn PlatformBackend>) -> Option<Self> {
        let prefs = &config.plugin_overrides.get(ID)?.preferences;
        if !config.is_plugin_enabled(ID)
            || config
                .search
                .disabled_commands
                .contains("builtin.calendar:search")
            || prefs.get("auto-join")?.as_str() != "true"
            || prefs.get("confirm-join").is_some_and(|v| v == "true")
        {
            return None;
        }
        let lead = match prefs.get("join-before") {
            Some(value) => value.parse::<i64>().ok().filter(|v| (0..=15).contains(v))? * 60,
            None => 0,
        };
        let mut calendar = configured(config, backend);
        calendar.days = 1;
        calendar.display.hide_all_day = true;
        calendar.display.meetings_only = true;
        // A timer may run a few seconds after the start; this display filter
        // must not cancel a scheduled join during that short grace period.
        calendar.display.hide_ongoing = false;
        calendar.display.auto_lead = Some(lead);
        Some(Self { calendar, lead })
    }

    pub fn tick(
        &self,
        joined: &JoinedMeetings,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, &'static str> {
        self.check(joined, cancelled, Timestamp::now)
    }

    fn check(
        &self,
        joined: &JoinedMeetings,
        cancelled: &dyn Fn() -> bool,
        clock: impl Fn() -> Timestamp,
    ) -> Result<bool, &'static str> {
        let backend = &self.calendar.backend;
        if cancelled() || backend.is_session_locked() {
            return Ok(false);
        }
        let rows = self
            .calendar
            .agenda("", 100, cancelled, clock(), TimeZone::system())
            .map_err(|_| "Calendar unavailable")?;
        let Some(row) = rows.first() else {
            return Ok(false);
        };
        let Some(link) = row.payload.get("meeting").and_then(|url| meeting(url)) else {
            return Ok(false);
        };
        let seconds = |key| row.payload.get(key).and_then(|s| s.parse::<i64>().ok());
        let (Some(start), Some(end)) = (seconds("start"), seconds("end")) else {
            return Ok(false);
        };
        // Duplicate feeds can describe the same meeting. Never guess between
        // competing invitations, even if one of them sorts first.
        if rows
            .iter()
            .any(|r| r.payload.get("meeting") != row.payload.get("meeting"))
        {
            return Ok(false);
        }
        let stale = || {
            let now = clock().as_second();
            cancelled() || !due(now, start, self.lead) || (end > start && now >= end)
        };
        if stale() || backend.is_session_locked() {
            return Ok(false);
        }
        if joined.0.lock().unwrap().contains(&start) {
            return Ok(false);
        }
        // The discovery pass can reuse cached feeds. Re-read every source
        // before launching so cancellations and moved meetings win.
        self.calendar.clear_session();
        let fresh = self
            .calendar
            .agenda("", 100, cancelled, clock(), TimeZone::system())
            .map_err(|_| "Calendar unavailable")?;
        if fresh.is_empty() || fresh.len() == 100 || fresh.iter().any(|r| r.payload != row.payload)
        {
            return Ok(false);
        }
        {
            let mut seen = joined.0.lock().unwrap();
            seen.retain(|time| *time >= clock().as_second() - 86400);
            if seen.contains(&start) || stale() {
                return Ok(false);
            }
            seen.push(start);
        }
        // Reuse the manual browser selection, URL allowlist and final lock
        // check. Never use the confirmation-bypass action.
        match self
            .calendar
            .execute_cancellable(&row.stable_key, "join", &row.payload, None, &stale)
        {
            PluginActionOutcome::OpenTarget { target, .. } if target == link.as_str() => {
                if stale() || backend.is_session_locked() {
                    return Ok(false);
                }
                backend
                    .open_url_or_path(&target)
                    .map_err(|_| "Meeting browser unavailable")?;
            }
            PluginActionOutcome::Done { .. } => {}
            _ => return Err("Meeting could not be opened"),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    const MEETING: &str = "BEGIN:VEVENT\nDTSTART:20260302T120000Z\nDTEND:20260302T123000Z\nSUMMARY:Call\nLOCATION:https://meet.google.com/abc-defg-hij\nEND:VEVENT";

    fn fixture(events: &str) -> (tempfile::TempDir, AeroCastConfig) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meetings.ics");
        fs::write(&path, format!("BEGIN:VCALENDAR\n{events}\nEND:VCALENDAR\n")).unwrap();
        let mut cfg = AeroCastConfig::parse_for_profile(
            "[calendar]\neventkit='off'\n[plugins.'builtin.calendar'.preferences]\nauto-join='true'\njoin-before='5'",
            OsProfile::Macos,
        ).unwrap();
        cfg.calendar
            .sources
            .push(path.to_string_lossy().into_owned());
        (dir, cfg)
    }

    #[test]
    fn cancellation_between_discovery_and_launch_wins() {
        let (_dir, cfg) = fixture(MEETING);
        let mock = Arc::new(MockPlatformBackend::default());
        let service = AutoJoin::new(&cfg, mock.clone()).unwrap();
        let first = std::cell::Cell::new(true);
        let clock = || {
            if !first.replace(false) {
                fs::write(&cfg.calendar.sources[0], "BEGIN:VCALENDAR\nEND:VCALENDAR\n").unwrap();
            }
            "2026-03-02T11:55:12Z".parse().unwrap()
        };
        assert!(
            !service
                .check(&JoinedMeetings::default(), &|| false, clock)
                .unwrap()
        );
        assert!(mock.opened.lock().unwrap().is_empty());
    }

    #[test]
    fn joins_a_verified_occurrence_once_across_refresh_and_reload() {
        let (_dir, cfg) = fixture(MEETING);
        let mock = Arc::new(MockPlatformBackend::default());
        let service = AutoJoin::new(&cfg, mock.clone()).unwrap();
        let seen = JoinedMeetings::default();
        let at = || "2026-03-02T11:55:12Z".parse().unwrap();
        assert!(
            !service
                .check(&seen, &|| false, || "2026-03-02T11:54:59Z".parse().unwrap())
                .unwrap()
        );
        assert!(!service.check(&seen, &|| true, at).unwrap());
        *mock.locked.lock().unwrap() = true;
        assert!(!service.check(&seen, &|| false, at).unwrap());
        *mock.locked.lock().unwrap() = false;
        assert!(service.check(&seen, &|| false, at).unwrap());
        let reloaded = AutoJoin::new(&cfg, mock.clone()).unwrap();
        assert!(!reloaded.check(&seen, &|| false, at).unwrap());
        assert_eq!(
            *mock.opened.lock().unwrap(),
            ["https://meet.google.com/abc-defg-hij"]
        );
    }

    #[test]
    fn at_start_handles_an_instantaneous_event_but_not_an_ended_call() {
        let mock = Arc::new(MockPlatformBackend::default());
        for (events, expected) in [
            (MEETING.replace("DTEND:20260302T123000Z\n", ""), true),
            (MEETING.replace("123000Z", "120005Z"), false),
        ] {
            let (_dir, mut cfg) = fixture(&events);
            cfg.plugin_overrides
                .get_mut(ID)
                .unwrap()
                .preferences
                .remove("join-before");
            let service = AutoJoin::new(&cfg, mock.clone()).unwrap();
            assert_eq!(
                service
                    .check(&JoinedMeetings::default(), &|| false, || {
                        "2026-03-02T12:00:12Z".parse().unwrap()
                    })
                    .unwrap(),
                expected
            );
        }
        assert_eq!(mock.opened.lock().unwrap().len(), 1);
    }

    #[test]
    fn refuses_untrusted_cancelled_ambiguous_and_late_invitations() {
        let mock = Arc::new(MockPlatformBackend::default());
        for events in [
            format!("METHOD:CANCEL\n{MEETING}"),
            MEETING.replace("meet.google.com", "meet.google.com.example.org"),
            MEETING.replace("SUMMARY:", "STATUS:CANCELLED\nSUMMARY:"),
            format!(
                "{MEETING}\n{}",
                MEETING.replace("abc-defg-hij", "abc-defg-xyz")
            ),
        ] {
            let (_dir, cfg) = fixture(&events);
            let service = AutoJoin::new(&cfg, mock.clone()).unwrap();
            assert!(
                !service
                    .check(&JoinedMeetings::default(), &|| false, || {
                        "2026-03-02T11:55:01Z".parse().unwrap()
                    })
                    .unwrap()
            );
        }
        let (_dir, mut cfg) = fixture(MEETING);
        let service = AutoJoin::new(&cfg, mock.clone()).unwrap();
        assert!(
            !service
                .check(&JoinedMeetings::default(), &|| false, || {
                    "2026-03-02T11:56:00Z".parse().unwrap()
                })
                .unwrap()
        );
        cfg.plugin_overrides
            .get_mut(ID)
            .unwrap()
            .preferences
            .insert("confirm-join".into(), "true".into());
        assert!(AutoJoin::new(&cfg, mock.clone()).is_none());
        assert!(mock.opened.lock().unwrap().is_empty());
    }
}
