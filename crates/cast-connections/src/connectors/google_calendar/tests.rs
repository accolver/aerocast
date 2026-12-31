use super::*;
use serde_json::{Value, json};

struct Fixture {
    response: Result<Value>,
    calls: Vec<(String, Vec<(String, String)>)>,
    cancelled: bool,
}

fn fixture(value: Value) -> Fixture {
    Fixture {
        response: Ok(value),
        calls: Vec::new(),
        cancelled: false,
    }
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        self.calls.push((
            operation.into(),
            params.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
        ));
        self.response.clone()
    }

    fn check(&self) -> Result<()> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn bounds() -> Bounds {
    Bounds {
        now: 0,
        remaining: 50,
    }
}

#[test]
fn discovery_is_account_scoped_and_uses_only_the_page_token() {
    let mut work = fixture(json!({
        "items": [{"id":"shared@example.invalid","summary":"Shared","summaryOverride":"Team"}],
        "nextPageToken":"a+b="
    }));
    let mut home = fixture(json!({
        "items": [{"id":"shared@example.invalid","summary":"Shared"}]
    }));
    let first = GoogleCalendar.discover(&mut work, None).unwrap();
    let other = GoogleCalendar.discover(&mut home, None).unwrap();
    assert_eq!(first.items[0].label, "Team");
    assert_eq!(other.items[0].label, "Shared");
    assert_eq!(work.calls, home.calls);
    assert_eq!(work.calls[0], ("list_calendars".into(), vec![]));
    work.response = Ok(json!({"items":[]}));
    let last = GoogleCalendar
        .discover(&mut work, first.next.as_deref())
        .unwrap();
    assert!(last.items.is_empty() && last.next.is_none());
    assert_eq!(work.calls[1].1, vec![("pageToken".into(), "a+b=".into())]);
    assert_eq!(home.calls.len(), 1);
}

#[test]
fn calendar_agenda_projects_video_and_skips_declined_invites() {
    let mut event = json!({"status":"confirmed","summary":"Review",
        "htmlLink":"https://www.google.com/calendar/event?eid=YWJjMTIz",
        "start":{"dateTime":"1970-01-01T00:30:00Z"}, "end":{"dateTime":"1970-01-01T01:00:00Z"},
        "conferenceData":{"entryPoints":[{"entryPointType":"phone","uri":"tel:123"},
            {"entryPointType":"video","uri":"https://zoom.us/j/123"}]}});
    let accepted = event.clone();
    event["attendees"] = json!([{"self":true,"responseStatus":"declined"}]);
    let mut client = fixture(json!({"items":[event,accepted]}));
    let mut page = GoogleCalendar
        .fetch(&mut client, "selected", bounds(), None)
        .unwrap();
    assert_eq!(page.items.len(), 1);
    let occurrence = page.items.pop().unwrap().occurrence().unwrap();
    assert_eq!(occurrence.video, ["https://zoom.us/j/123"]);
    assert_eq!(occurrence.start.timestamp().as_second(), 1800);
    assert_eq!(
        occurrence.open_url.as_deref(),
        Some("https://calendar.google.com/calendar/event?eid=YWJjMTIz")
    );
    assert_eq!(occurrence.source_app.as_deref(), Some("Google Calendar"));

    // Hostile or account-indexed htmlLink falls back to a clean day URL.
    let hostile = json!({"status":"confirmed","summary":"Hostile",
        "htmlLink":"https://calendar.google.com/calendar/u/1/r",
        "start":{"date":"2026-12-31"}, "end":{"date":"2027-01-01"}});
    let mut client = fixture(json!({"items":[hostile]}));
    let mut page = GoogleCalendar
        .fetch(&mut client, "selected", bounds(), None)
        .unwrap();
    let occurrence = page.items.pop().unwrap().occurrence().unwrap();
    assert_eq!(
        occurrence.open_url.as_deref(),
        Some("https://calendar.google.com/calendar/r/day/2026/12/31")
    );
}

#[test]
fn events_pin_the_window_and_respect_remaining_across_pages() {
    let spec = connector().definition();
    let events = &spec.operations[1];
    assert_eq!(events.path, "/calendar/v3/calendars/{resource}/events");
    assert!(events.query.contains(&"singleEvents=true"));
    assert!(events.query.contains(&"orderBy=startTime"));
    assert!(spec.links.is_empty());
    let mut client = fixture(json!({
        "items":[
            {"status":"cancelled"},
            {"status":"confirmed","summary":"Overlapping",
             "start":{"dateTime":"1970-01-01T00:30:00+01:00"},
             "end":{"dateTime":"1970-01-01T01:30:00+01:00"},
             "htmlLink":"https://calendar.google.com/calendar/u/1/r",
             "hangoutLink":"https://meet.google.com.evil.invalid/aaa-bbbb-ccc"},
            {"status":"confirmed","start":{"dateTime":"1970-01-08T00:00:00Z"},
             "end":{"dateTime":"1970-01-08T01:00:00Z"}}
        ],
        "nextPageToken":"x:y+z="
    }));
    let first = GoogleCalendar
        .fetch(&mut client, "selected", bounds(), None)
        .unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(GoogleCalendar.present(&first.items[0]).title, "Overlapping");
    assert!(matches!(GoogleCalendar.act(&first.items[0]), Action::None));
    assert_eq!(client.calls[0].0, "list_events");
    let mut args: Vec<(String, String)> = vec![
        ("timeMin".into(), "1970-01-01T00:00:00Z".into()),
        ("timeMax".into(), "1970-01-08T00:00:00Z".into()),
        ("maxResults".into(), "50".into()),
    ];
    assert_eq!(client.calls[0].1, args);
    client.response = Ok(json!({"items":[
        {"status":"tentative","start":{"date":"1970-01-02"},"end":{"date":"1970-01-04"}},
        {"status":"confirmed","start":{"date":"1970-01-05"},"end":{"date":"1970-01-06"}}
    ]}));
    let last = GoogleCalendar
        .fetch(
            &mut client,
            "selected",
            Bounds {
                now: 42,
                remaining: 1,
            },
            first.next.as_deref(),
        )
        .unwrap();
    args[2].1 = "1".into();
    args.push(("pageToken".into(), "x:y+z=".into()));
    assert_eq!(client.calls[1].1, args);
    assert_eq!(last.items.len(), 1);
    let row = GoogleCalendar.present(&last.items[0]);
    assert_eq!(row.title, "Untitled event");
    assert_eq!(row.detail, "1970-01-02 – 1970-01-03 · All day");
}

#[test]
fn omitted_items_field_treated_as_empty_page() {
    let mut client = fixture(json!({}));
    let page = GoogleCalendar.fetch(&mut client, "selected", bounds(), None).unwrap();
    assert!(page.items.is_empty());
    assert!(page.next.is_none());
}

#[test]
fn empty_and_invalid_pages_are_distinct() {
    let mut client = fixture(json!({"items":[]}));
    let page = GoogleCalendar
        .fetch(&mut client, "id", bounds(), None)
        .unwrap();
    assert!(page.items.is_empty() && page.next.is_none());
    for value in [
        json!({"items":[],"nextPageToken":"https://evil.invalid"}),
        json!({"items":[{"status":"confirmed","start":{"date":"2026-02-30"},"end":{"date":"2026-03-03"}}]}),
        json!({"items":[{"status":"confirmed","start":{"date":"2026-01-01"},"end":{"dateTime":"2026-01-02T00:00:00Z"}}]}),
    ] {
        assert!(matches!(
            GoogleCalendar.fetch(&mut fixture(value), "id", bounds(), None),
            Err(Error::Invalid)
        ));
    }
    let mut bad = fixture(json!({"items":[{"id":"../other","summary":"Bad"}]}));
    assert!(matches!(
        GoogleCalendar.discover(&mut bad, None),
        Err(Error::Invalid)
    ));
}

#[test]
fn broker_errors_propagate_and_cancellation_stops_pagination() {
    let mut client = fixture(json!({"items":[],"nextPageToken":"p"}));
    let first = GoogleCalendar
        .fetch(&mut client, "id", bounds(), None)
        .unwrap();
    client.cancelled = true;
    assert!(matches!(
        GoogleCalendar.fetch(&mut client, "id", bounds(), first.next.as_deref()),
        Err(Error::Cancelled)
    ));
    assert_eq!(client.calls.len(), 1);
    client.cancelled = false;
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
    ] {
        client.response = Err(error);
        assert_eq!(
            GoogleCalendar.discover(&mut client, None).err(),
            Some(error)
        );
        assert_eq!(
            GoogleCalendar
                .fetch(&mut client, "id", bounds(), None)
                .err(),
            Some(error)
        );
    }
}
