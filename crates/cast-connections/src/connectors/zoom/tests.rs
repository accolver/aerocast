use super::*;
use serde_json::{Value, json};

struct Fixture {
    host: &'static str,
    page: Result<Value>,
    calls: Vec<String>,
    cancel_after: Option<usize>,
}

fn fixture(page: Value) -> Fixture {
    Fixture {
        host: "work",
        page: Ok(page),
        calls: vec![],
        cancel_after: None,
    }
}

impl Client for Fixture {
    fn check(&self) -> Result<()> {
        if self.cancel_after == Some(self.calls.len()) {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    fn get(&mut self, op: &str, params: &[(&str, &str)]) -> Result<Value> {
        self.calls.push(format!("{op} {params:?}"));
        match op {
            "profile" | "host" => {
                assert!(params.is_empty());
                Ok(json!({"id": self.host}))
            }
            "meetings" => self.page.clone(),
            _ => Err(Error::Denied),
        }
    }
}

fn bounds() -> Bounds {
    Bounds {
        now: 1_735_689_600,
        remaining: 2,
    }
}

fn meeting() -> Value {
    json!({
        "id": 12345678901_u64, "host_id": "work", "type": 2,
        "start_time": "2025-01-01T01:00:00Z", "topic": "Planning",
        "join_url": "https://us02web.zoom.us/j/12345678901?pwd=test_only",
        "agenda": "private", "start_url": "https://zoom.us/s/12345678901"
    })
}

#[test]
fn discovery_and_paginated_hosted_meetings() {
    let d = connector().definition();
    assert_eq!(d.scopes, ["user:read:user", "meeting:read:list_meetings"]);
    assert!(
        d.operations
            .iter()
            .all(|op| op.origin == "https://api.zoom.us")
    );
    let [profile, host, meetings] = d.operations else {
        panic!("unexpected operations")
    };
    assert!(
        profile.phase == Phase::Discover
            && host.phase == Phase::Fetch
            && meetings.phase == Phase::Fetch
    );
    assert_eq!(profile.path, "/v2/users/me");
    assert_eq!(host.path, "/v2/users/{resource}");
    assert_eq!(meetings.path, "/v2/users/{resource}/meetings");
    assert_eq!(
        meetings.query,
        ["type=upcoming", "page_size", "next_page_token"]
    );

    let mut c = fixture(json!({"meetings":[meeting()], "next_page_token":"a+b="}));
    let selection = Zoom.discover(&mut c, None).unwrap();
    assert_eq!(selection.items[0].id, "me");
    let first = Zoom.fetch(&mut c, "me", bounds(), None).unwrap();
    let row = &first.items[0];
    assert_eq!(Zoom.present(row).title, "Planning");
    assert!(!Zoom.present(row).detail.contains("test_only"));
    assert!(
        matches!(Zoom.act(row), Action::Open(url) if url == "https://us02web.zoom.us/j/12345678901?pwd=test_only")
    );
    c.page = Ok(json!({"meetings":[], "next_page_token":""}));
    let last = Zoom
        .fetch(&mut c, "me", bounds(), first.next.as_deref())
        .unwrap();
    assert!(last.items.is_empty() && last.next.is_none());
    assert_eq!(
        c.calls,
        [
            "profile []",
            "host []",
            r#"meetings [("page_size", "2")]"#,
            "host []",
            r#"meetings [("page_size", "2"), ("next_page_token", "a+b=")]"#
        ]
    );
}

#[test]
fn selection_and_host_are_bound_to_the_active_account() {
    let mut personal = fixture(json!({"meetings":[meeting()]}));
    personal.host = "personal";
    assert!(matches!(
        Zoom.fetch(&mut personal, "work", bounds(), None),
        Err(Error::Denied)
    ));
    assert!(personal.calls.is_empty());
    assert!(matches!(
        Zoom.fetch(&mut personal, "me", bounds(), None),
        Err(Error::Denied)
    ));
    let mut own = meeting();
    own["host_id"] = json!("personal");
    personal.page = Ok(json!({"meetings":[own]}));
    assert_eq!(
        Zoom.fetch(&mut personal, "me", bounds(), None)
            .unwrap()
            .items
            .len(),
        1
    );
}

#[test]
fn rejects_unsafe_actions_without_falling_back_to_start_link() {
    for link in [
        "https://zoom.us.evil.invalid/j/12345678901",
        "https://zoom.us@evil.invalid/j/12345678901",
        "http://zoom.us/j/12345678901",
        "https://zoom.us/j/12345678902",
        "https://zoom.us/login/../j/12345678901",
        "https://zoom.us/j/12345678901?pwd=x&redirect=https://evil.invalid",
        "https://zoom.us/j/12345678901?pwd=x%26zak",
        "https://zoom.us/j/12345678901#fragment",
        "https://zoom.us/s/12345678901",
    ] {
        let mut row = meeting();
        row["join_url"] = json!(link);
        let mut c = fixture(json!({"meetings":[row]}));
        let page = Zoom.fetch(&mut c, "me", bounds(), None).unwrap();
        assert!(matches!(Zoom.act(&page.items[0]), Action::None));
    }
}

#[test]
fn window_and_remaining_are_enforced_locally() {
    let mut past = meeting();
    past["start_time"] = json!("2024-12-31T23:59:59Z");
    let mut later = meeting();
    later["start_time"] = json!("2025-01-08T00:00:00Z");
    let mut c = fixture(json!({"meetings":[past, later]}));
    assert!(
        Zoom.fetch(&mut c, "me", bounds(), None)
            .unwrap()
            .items
            .is_empty()
    );
    c.page = Ok(json!({"meetings":[meeting(),meeting(),meeting()]}));
    assert_eq!(
        Zoom.fetch(&mut c, "me", bounds(), None)
            .unwrap()
            .items
            .len(),
        2
    );
}

#[test]
fn invalid_pages_and_broker_failures() {
    for page in [
        json!({}),
        json!({"meetings": [ {"host_id":"work"} ]}),
        json!({"meetings":[], "next_page_token":42}),
    ] {
        assert!(matches!(
            Zoom.fetch(&mut fixture(page), "me", bounds(), None),
            Err(Error::Invalid)
        ));
    }
    let mut c = fixture(json!({"meetings":[]}));
    c.cancel_after = Some(1);
    assert!(matches!(
        Zoom.fetch(&mut c, "me", bounds(), None),
        Err(Error::Cancelled)
    ));
    assert_eq!(c.calls, ["host []"]);
    c.cancel_after = None;
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Cancelled,
    ] {
        c.page = Err(error);
        assert!(matches!(Zoom.fetch(&mut c, "me", bounds(), None), Err(e) if e == error));
    }
}
