use super::*;
use serde_json::{Value, json};

type Call = (String, Vec<(String, String)>);

struct Fixture {
    response: Result<Value>,
    calls: Vec<Call>,
    cancel_after_get: bool,
}

impl Fixture {
    fn new(value: Value) -> Self {
        Self {
            response: Ok(value),
            calls: vec![],
            cancel_after_get: false,
        }
    }
}

impl Client for Fixture {
    fn check(&self) -> Result<()> {
        if self.cancel_after_get && !self.calls.is_empty() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    fn get(&mut self, op: &str, params: &[(&str, &str)]) -> Result<Value> {
        self.calls.push((
            op.into(),
            params.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
        ));
        self.response.clone()
    }
}

fn bounds() -> Bounds {
    Bounds {
        now: 0,
        remaining: 50,
    }
}

fn event(id: &str) -> Value {
    json!({
        "id":id, "subject":"Review", "isCancelled":false, "isAllDay":false,
        "start":{"dateTime":"1970-01-02T11:00:00.0000000","timeZone":"UTC"},
        "end":{"dateTime":"1970-01-02T12:00:00.0000000","timeZone":"UTC"},
        "webLink":"https://outlook.office365.com/calendar/item/OtherAccount",
        "onlineMeeting":{"joinUrl":"https://evil.invalid/login"},
        "body":{"content":"private"}
    })
}

#[test]
fn calendar_projects_teams_link_but_not_body_or_declines() {
    let mut accepted = event("Accepted");
    accepted["onlineMeeting"]["joinUrl"] = json!("https://teams.microsoft.com/meet/123");
    let mut declined = event("Declined");
    declined["responseStatus"] = json!({"response":"declined"});
    let mut client = Fixture::new(json!({"value":[declined, accepted]}));
    let mut page = Outlook.fetch(&mut client, "Work", bounds(), None).unwrap();
    assert_eq!(page.items.len(), 1);
    let occurrence = page.items.pop().unwrap().occurrence().unwrap();
    assert_eq!(occurrence.video, ["https://teams.microsoft.com/meet/123"]);
    assert!(occurrence.description.is_empty());
    assert_eq!(
        occurrence.open_url.as_deref(),
        Some("https://outlook.office365.com/calendar/item/Accepted")
    );
    assert_eq!(occurrence.source_app.as_deref(), Some("Outlook Calendar"));
}

#[test]
fn discovery_only_lists_calendars_and_replays_cursor() {
    let adapter = connector();
    let d = adapter.definition();
    assert_eq!(d.scopes, &["Calendars.ReadBasic"]);
    assert_eq!(d.operations[0].path, "/v1.0/me/calendars");
    assert_eq!(
        d.operations[1].path,
        "/v1.0/me/calendars/{resource}/calendarView"
    );
    assert_eq!(
        d.operations[1].query[0],
        "$select=id,subject,start,end,isAllDay,isCancelled,onlineMeeting,location,responseStatus"
    );
    let mut c = Fixture::new(json!({
        "value":[{"id":"Work=","name":"Work"}],
        "@odata.nextLink":"https://graph.microsoft.com/v1.0/me/calendars?%24top=50&$select=id%2Cname&$skip=50"
    }));
    let page = adapter.discover(&mut c, None).unwrap();
    assert_eq!(page.items[0].id, "Work=");
    assert_eq!(page.items[0].label, "Work");
    c.response = Ok(json!({"value":[]}));
    assert!(
        adapter
            .discover(&mut c, page.next.as_deref())
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(c.calls[0], ("calendars".into(), vec![]));
    assert_eq!(c.calls[1].1, vec![("$skip".into(), "50".into())]);
}

const NEXT: &str = concat!(
    "https://graph.microsoft.com/v1.0/me/calendars/Work%3D/calendarView?",
    "$select=id,subject,start,end,isAllDay,isCancelled,onlineMeeting,location,responseStatus&$orderby=start%2FdateTime&$top=50",
    "&startDateTime=1970-01-01T00:00:00Z&endDateTime=1970-01-08T00:00:00Z&$skiptoken=A%2BB%3D"
);

#[test]
fn stable_window_and_remaining_budget() {
    let adapter = connector();
    let mut cancelled = event("Gone");
    cancelled["isCancelled"] = json!(true);
    let mut c = Fixture::new(json!({"value":[cancelled],"@odata.nextLink":NEXT}));
    let page = adapter.fetch(&mut c, "Work=", bounds(), None).unwrap();
    assert!(page.items.is_empty());
    assert_eq!(c.calls[0].0, "calendar_view");
    assert_eq!(
        c.calls[0].1,
        vec![
            ("startDateTime".into(), "1970-01-01T00:00:00Z".into()),
            ("endDateTime".into(), "1970-01-08T00:00:00Z".into()),
        ]
    );
    c.response = Ok(json!({"value":[event("First"),event("Second")]}));
    let page = adapter
        .fetch(
            &mut c,
            "Work=",
            Bounds {
                now: 3,
                remaining: 1,
            },
            page.next.as_deref(),
        )
        .unwrap();
    assert_eq!(c.calls[1].1[..2], c.calls[0].1[..]);
    assert_eq!(c.calls[1].1[2], ("$skiptoken".into(), "A+B=".into()));
    assert_eq!(page.items.len(), 1);
    assert!(page.next.is_none());
}

#[test]
fn ongoing_all_day_event_but_not_finished_or_future_window() {
    let mut ongoing = event("AllDay");
    ongoing["start"]["dateTime"] = json!("1969-12-31T00:00:00");
    ongoing["end"]["dateTime"] = json!("1970-01-02T00:00:00");
    ongoing["isAllDay"] = json!(true);
    ongoing["subject"] = Value::Null;
    let mut finished = ongoing.clone();
    finished["end"]["dateTime"] = json!("1970-01-01T00:00:00");
    let mut future = event("Later");
    future["start"]["dateTime"] = json!("1970-01-08T00:00:00");
    future["end"]["dateTime"] = json!("1970-01-08T01:00:00");
    let mut c = Fixture::new(json!({"value":[finished, ongoing, future]}));
    let page = Outlook.fetch(&mut c, "Work", bounds(), None).unwrap();
    assert_eq!(page.items.len(), 1);
    let display = Outlook.present(&page.items[0]);
    assert_eq!(display.title, "Untitled event");
    assert!(display.detail.ends_with("All day"));
}

#[test]
fn reject_changed_or_ambiguous_next_links() {
    for link in [
        NEXT.replace("graph.microsoft.com", "graph.microsoft.com@evil.invalid"),
        NEXT.replace("Work%3D", "Other"),
        NEXT.replace("subject", "body"),
        NEXT.replace("01-08", "01-09"),
        NEXT.replace("$top=50", "$top=500"),
        NEXT.replace("$orderby=start%2FdateTime&", ""),
        format!("{NEXT}&$skip=1"),
        format!("{NEXT}&$expand=attachments"),
        format!("{NEXT}#fragment"),
    ] {
        let mut c = Fixture::new(json!({"value":[],"@odata.nextLink":link}));
        assert!(matches!(
            Outlook.fetch(&mut c, "Work=", bounds(), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn same_calendar_name_two_mailboxes_only_open_their_own_item() {
    let adapter = connector();
    for (id, encoded) in [("Alice+1=", "Alice%2B1%3D"), ("Bob2", "Bob2")] {
        let mut c = Fixture::new(json!({"value":[event(id)]}));
        let page = adapter.fetch(&mut c, "Work", bounds(), None).unwrap();
        let row = &page.items[0];
        let display = adapter.present(row);
        assert_eq!(display.title, "Review");
        assert!(!display.detail.contains("private"));
        assert!(matches!(adapter.act(row), Action::Open(url)
            if url == format!("https://outlook.office365.com/calendar/item/{encoded}")));
    }
}

#[test]
fn empty_malformed_and_hostile_records() {
    let mut c = Fixture::new(json!({"value":[]}));
    assert!(
        Outlook
            .fetch(&mut c, "Work", bounds(), None)
            .unwrap()
            .items
            .is_empty()
    );
    let mut bad_time = event("One");
    bad_time["start"]["timeZone"] = json!("Unknown");
    for value in [
        json!({}),
        json!({"value":[bad_time]}),
        json!({"value":[event("../login")]}),
        json!({"value":[event("ID?redirect=evil")]}),
        json!({"value":[event("%2Fother")]}),
    ] {
        c.response = Ok(value);
        assert!(matches!(
            Outlook.fetch(&mut c, "Work", bounds(), None),
            Err(Error::Invalid)
        ));
    }
    c.response = Ok(json!({"value":[{"name":"Missing ID"}]}));
    assert!(matches!(
        Outlook.discover(&mut c, None),
        Err(Error::Invalid)
    ));
}

#[test]
fn broker_errors_and_cancellation_stop_reads() {
    let mut c = Fixture::new(json!({"value":[]}));
    c.cancel_after_get = true;
    assert!(matches!(
        Outlook.discover(&mut c, None),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        Outlook.fetch(&mut c, "Work", bounds(), None),
        Err(Error::Cancelled)
    ));
    assert_eq!(c.calls.len(), 1);
    c.cancel_after_get = false;
    for e in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Locked,
    ] {
        c.response = Err(e);
        assert!(matches!(Outlook.fetch(&mut c, "Work", bounds(), None), Err(err) if err == e));
    }
}
