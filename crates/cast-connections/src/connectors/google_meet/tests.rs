use super::*;
use serde_json::{Value, json};

struct Fixture {
    reply: Result<Value>,
    calls: Vec<(String, Vec<(String, String)>)>,
    cancel_after_get: bool,
}

impl Fixture {
    fn new(data: Value) -> Self {
        Self {
            reply: Ok(data),
            calls: vec![],
            cancel_after_get: false,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        self.calls.push((
            operation.into(),
            params.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
        ));
        self.reply.clone()
    }

    fn check(&self) -> Result<()> {
        if self.cancel_after_get && !self.calls.is_empty() {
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

fn event(link: &str) -> Value {
    json!({
        "status":"confirmed", "summary":"Standup",
        "start":{"dateTime":"1970-01-01T01:00:00+01:00"},
        "end":{"dateTime":"1970-01-01T00:30:00Z"},
        "hangoutLink":link
    })
}

#[test]
fn account_scoped_choices_and_actions() {
    let d = GoogleMeet.definition();
    assert_eq!(d.links, &["https://meet.google.com"]);
    assert_eq!(d.scopes.len(), 2);
    assert_eq!(d.operations[0].path, "/calendar/v3/users/me/calendarList");
    assert_eq!(
        d.operations[1].path,
        "/calendar/v3/calendars/{resource}/events"
    );
    assert!(d.operations[1].query.contains(&"singleEvents=true"));
    let mut records = vec![];
    for (account, code) in [
        ("a@example.invalid", "aaa-bbbb-ccc"),
        ("b@example.invalid", "ddd-eeee-fff"),
    ] {
        let mut c = Fixture::new(
            json!({"items":[{"id":account,"summary":"Default","summaryOverride":"Work"}],"nextPageToken":"more"}),
        );
        let page = GoogleMeet.discover(&mut c, Some("opaque")).unwrap();
        assert_eq!(page.next.as_deref(), Some("more"));
        assert_eq!(page.items[0].id, account);
        assert_eq!(page.items[0].label, "Work");
        assert_eq!(
            c.calls[0],
            (
                "list_calendars".into(),
                vec![("pageToken".into(), "opaque".into())]
            )
        );
        let link = format!("{PREFIX}{code}");
        c.reply = Ok(json!({"items":[event(&link)]}));
        let page = GoogleMeet.fetch(&mut c, account, bounds(), None).unwrap();
        assert_eq!(GoogleMeet.present(&page.items[0]).title, "Standup");
        records.push((page.items.into_iter().next().unwrap(), link));
    }
    for (row, expected) in records {
        assert!(matches!(GoogleMeet.act(&row),Action::Open(url) if url == expected));
    }
}

#[test]
fn empty_page_then_video_entry_preserves_window_and_limit() {
    let mut c = Fixture::new(json!({"items":[],"nextPageToken":"p:2"}));
    let page = GoogleMeet.fetch(&mut c, "work", bounds(), None).unwrap();
    assert!(page.items.is_empty());
    let meeting = json!({
        "status":"tentative", "start":{"date":"1970-01-02"}, "end":{"date":"1970-01-03"},
        "conferenceData":{"entryPoints":[
            {"entryPointType":"phone","uri":"tel:123"},
            {"entryPointType":"video","uri":"https://meet.google.com/abc-defg-hij"}
        ]}
    });
    c.reply = Ok(json!({"items":[meeting,meeting]}));
    let page = GoogleMeet
        .fetch(
            &mut c,
            "work",
            Bounds {
                now: 20,
                remaining: 1,
            },
            page.next.as_deref(),
        )
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].code, "abc-defg-hij");
    assert!(
        GoogleMeet
            .present(&page.items[0])
            .detail
            .contains("1970-01-02")
    );
    assert_eq!(
        c.calls[1],
        (
            "list_events".into(),
            vec![
                ("timeMin".into(), "1970-01-01T00:00:00Z".into()),
                ("timeMax".into(), "1970-01-08T00:00:00Z".into()),
                ("maxResults".into(), "1".into()),
                ("pageToken".into(), "p:2".into())
            ]
        )
    );
    GoogleMeet
        .fetch(
            &mut c,
            "work",
            Bounds {
                now: 20,
                remaining: 0,
            },
            None,
        )
        .unwrap();
    assert_eq!(c.calls.len(), 2);
}

#[test]
fn no_action_for_ambiguous_untrusted_or_inactive_events() {
    let mut items: Vec<_> = [
        "https://meet.google.com.evil.invalid/abc-defg-hij",
        "https://meet.google.com@evil.invalid/abc-defg-hij",
        "http://meet.google.com/abc-defg-hij",
        "https://meet.google.com/lookup/abc-defg-hij",
        "https://meet.google.com/abc-defg-hij?authuser=other",
        "https://meet.google.com/abc-defg-hij#fragment",
        "https://meet.google.com/%2e%2e/abc-defg-hij",
        "https://meet.google.com/abc-defg-hi1",
    ]
    .into_iter()
    .map(event)
    .collect();
    let mut conflict = event("https://meet.google.com/abc-defg-hij");
    conflict["conferenceData"] = json!({"entryPoints":[{"entryPointType":"video","uri":"https://meet.google.com/xyz-aaaa-bbb"}]});
    let mut future = event("https://meet.google.com/abc-defg-hij");
    future["start"]["dateTime"] = json!("1970-01-08T00:00:00Z");
    future["end"]["dateTime"] = json!("1970-01-08T00:30:00Z");
    items.extend([
        future,
        conflict,
        json!({"status":"cancelled"}),
        json!({"status":"confirmed","summary":"https://meet.google.com/abc-defg-hij"}),
    ]);
    let mut c = Fixture::new(json!({"items":items}));
    assert!(
        GoogleMeet
            .fetch(&mut c, "work", bounds(), None)
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn malformed_and_broker_failures_produce_no_page() {
    for data in [
        json!({"items":{}}),
        json!({"items":[],"nextPageToken":"https://evil.invalid"}),
        json!({"items":[{"status":"confirmed","hangoutLink":"https://meet.google.com/abc-defg-hij"}]}),
    ] {
        assert!(matches!(
            GoogleMeet.fetch(&mut Fixture::new(data), "work", bounds(), None),
            Err(Error::Invalid)
        ));
    }
    let mut c = Fixture::new(json!({"items":[{"id":"../other","summary":"Work"}]}));
    assert!(matches!(
        GoogleMeet.discover(&mut c, None),
        Err(Error::Invalid)
    ));
    for err in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Locked,
    ] {
        c.reply = Err(err);
        assert_eq!(
            GoogleMeet.fetch(&mut c, "work", bounds(), None).err(),
            Some(err)
        );
    }
    let mut c = Fixture::new(json!({"items":[event("https://meet.google.com/abc-defg-hij")]}));
    c.cancel_after_get = true;
    assert!(matches!(
        GoogleMeet.fetch(&mut c, "work", bounds(), None),
        Err(Error::Cancelled)
    ));
    assert_eq!(c.calls.len(), 1);
}
