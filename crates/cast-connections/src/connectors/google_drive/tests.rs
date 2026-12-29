use super::*;
use serde_json::{Value, json};

struct Fixture {
    response: Result<Value>,
    calls: usize,
    cancel_after_get: bool,
    expected: &'static str,
    args: &'static [(&'static str, &'static str)],
}

impl Fixture {
    fn files(data: Value) -> Self {
        Self {
            response: Ok(data),
            calls: 0,
            cancel_after_get: false,
            expected: "recent",
            args: &[("pageSize", "50")],
        }
    }
}

impl Client for Fixture {
    fn check(&self) -> Result<()> {
        if self.cancel_after_get && self.calls > 0 {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    fn get(&mut self, op: &str, args: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(op, self.expected);
        assert_eq!(args, self.args);
        self.calls += 1;
        self.response.clone()
    }
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

fn doc(id: &str) -> Value {
    json!({
        "id": id, "name": format!("Plan {id}"),
        "mimeType": "application/vnd.google-apps.document",
        "modifiedTime": "2026-02-01T13:30:00+01:00",
        "webViewLink": format!("https://docs.google.com/document/d/{id}/edit?usp=drivesdk"),
        "description": "private", "webContentLink": "https://example.invalid/download"
    })
}

#[test]
fn discovery_only_checks_the_requesting_user() {
    let drive = connector();
    let d = drive.definition();
    assert_eq!(d.id, "google.drive");
    assert_eq!(
        d.scopes,
        &["https://www.googleapis.com/auth/drive.metadata.readonly"]
    );
    assert_eq!(d.operations.len(), 2);
    assert_eq!(d.operations[0].path, "/drive/v3/about");
    assert_eq!(d.operations[0].query, &["fields=user(me)"]);
    assert_eq!(d.operations[1].path, "/drive/v3/files");
    assert!(
        d.operations
            .iter()
            .all(|op| op.origin == "https://www.googleapis.com")
    );
    let query = d.operations[1].query;
    assert!(query.contains(&"spaces={resource}"));
    assert!(query.contains(&"orderBy=modifiedTime desc"));
    assert!(
        query
            .iter()
            .any(|q| q.starts_with("q=trashed = false and "))
    );
    assert!(
        query.contains(&"fields=nextPageToken,files(id,name,mimeType,modifiedTime,webViewLink)")
    );
    let mut c = Fixture {
        expected: "about",
        args: &[],
        ..Fixture::files(json!({"user":{"me":true}}))
    };
    let page = drive.discover(&mut c, None).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, "drive");
    assert!(page.next.is_none());
    c.response = Ok(json!({"user":{"me":false}}));
    assert!(matches!(drive.discover(&mut c, None), Err(Error::Invalid)));
    assert!(matches!(
        drive.fetch(&mut c, "appDataFolder", bounds(50), None),
        Err(Error::Denied)
    ));
    assert!(
        drive
            .fetch(&mut c, "drive", bounds(0), None)
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(c.calls, 2);
}

#[test]
fn empty_partial_page_and_bounded_followup() {
    let drive = connector();
    let mut c = Fixture::files(json!({"files":[], "nextPageToken":"opaque+/="}));
    let first = drive.fetch(&mut c, "drive", bounds(100), None).unwrap();
    assert!(first.items.is_empty());
    c.args = &[("pageSize", "1"), ("pageToken", "opaque+/=")];
    c.response = Ok(json!({"files":[doc("file_1"), doc("extra")]}));
    let last = drive
        .fetch(&mut c, "drive", bounds(1), first.next.as_deref())
        .unwrap();
    assert_eq!(last.items.len(), 1);
    assert!(last.next.is_none());
    let row = drive.present(&last.items[0]);
    assert_eq!(row.title, "Plan file_1");
    assert_eq!(row.detail, "Doc · Modified 2026-02-01 12:30 UTC");
}

#[test]
fn account_results_open_only_their_own_objects() {
    let drive = connector();
    let mut a = Fixture::files(json!({"files":[doc("a")]}));
    let mut b = Fixture::files(json!({"files":[doc("b")]}));
    let first = drive.fetch(&mut a, "drive", bounds(50), None).unwrap();
    let second = drive.fetch(&mut b, "drive", bounds(50), None).unwrap();
    for (page, id) in [(first, "a"), (second, "b")] {
        assert!(matches!(drive.act(&page.items[0]), Action::Open(url)
            if url == format!("https://docs.google.com/document/d/{id}/edit")));
    }
}

#[test]
fn hostile_or_unbound_links_stay_display_only() {
    let drive = connector();
    for url in [
        "https://docs.google.com/document/d/b/edit",
        "https://docs.google.com.evil.invalid/document/d/a/edit",
        "https://docs.google.com/document/u/1/d/a/edit",
        "https://docs.google.com/document/d/a/edit?authuser=other",
        "https://drive.google.com/open?id=a",
        "https://accounts.google.com/login?continue=https://evil.invalid",
    ] {
        let mut file = doc("a");
        file["webViewLink"] = json!(url);
        let mut c = Fixture::files(json!({"files":[file]}));
        let page = drive.fetch(&mut c, "drive", bounds(50), None).unwrap();
        assert!(matches!(drive.act(&page.items[0]), Action::None));
    }
}

#[test]
fn malformed_pages_and_failures_do_not_produce_rows() {
    let drive = connector();
    for data in [
        json!({}),
        json!({"files":[doc("../other")]}),
        json!({"files":[{"name":"missing metadata"}]}),
        json!({"files":[], "nextPageToken":"https://evil.invalid"}),
    ] {
        let mut c = Fixture::files(data);
        assert!(matches!(
            drive.fetch(&mut c, "drive", bounds(50), None),
            Err(Error::Invalid)
        ));
    }
    let mut c = Fixture::files(json!({"files":[doc("a")]}));
    c.cancel_after_get = true;
    assert!(matches!(
        drive.fetch(&mut c, "drive", bounds(50), None),
        Err(Error::Cancelled)
    ));
    for error in [Error::Reconnect, Error::Limited, Error::Offline] {
        let mut c = Fixture {
            response: Err(error),
            ..Fixture::files(Value::Null)
        };
        assert!(matches!(drive.fetch(&mut c, "drive", bounds(50), None), Err(e) if e == error));
        assert_eq!(c.calls, 1);
    }
}
