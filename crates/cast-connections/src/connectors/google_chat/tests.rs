use super::*;
use serde_json::{Value, json};

struct Fixture {
    reply: Result<Value>,
    calls: usize,
    cancel_after: Option<usize>,
}

impl Fixture {
    fn new(reply: Result<Value>) -> Self {
        Self {
            reply,
            calls: 0,
            cancel_after: None,
        }
    }
}

impl Client for Fixture {
    fn check(&self) -> Result<()> {
        if self.cancel_after == Some(self.calls) {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    fn get(&mut self, op: &str, params: &[(&str, &str)]) -> Result<Value> {
        match (op, self.calls) {
            ("spaces" | "space", 0) => {
                assert!(params.is_empty());
                if let Ok(data) = &self.reply {
                    assert_eq!(op == "space", data.get("name").is_some());
                }
            }
            ("spaces", 1) => assert_eq!(params, &[("pageToken", "a+/=")]),
            _ => panic!("unexpected request"),
        }
        self.calls += 1;
        self.reply.clone()
    }
}

fn space(title: &str) -> Value {
    json!({"name":"spaces/A_1-b","displayName":title,"spaceType":"SPACE"})
}

const ONE: Bounds = Bounds {
    now: 0,
    remaining: 1,
};

#[test]
fn named_spaces_only() -> Result<()> {
    let d = GoogleChat.definition();
    assert_eq!(
        d.scopes,
        &["https://www.googleapis.com/auth/chat.spaces.readonly"]
    );
    assert!(d.links.is_empty());
    let [list, get] = d.operations else {
        return Err(Error::Invalid);
    };
    assert_eq!(list.origin, "https://chat.googleapis.com");
    assert_eq!(get.origin, list.origin);
    assert!(list.phase == Phase::Discover && get.phase == Phase::Fetch);
    assert_eq!((list.name, list.path), ("spaces", "/v1/spaces"));
    assert_eq!(
        list.query,
        &[
            "filter=spaceType = \"SPACE\"",
            "fields=spaces(name,displayName,spaceType),nextPageToken",
            "pageSize=50",
            "pageToken",
        ]
    );
    assert_eq!((get.name, get.path), ("space", "/v1/spaces/{resource}"));
    assert_eq!(get.query, &["fields=name,displayName,spaceType"]);

    let mut c = Fixture::new(Ok(json!({"nextPageToken":"a+/="})));
    let first = GoogleChat.discover(&mut c, None)?;
    assert!(first.items.is_empty());
    c.reply = Ok(json!({"spaces":[space("Design")]}));
    let last = GoogleChat.discover(&mut c, first.next.as_deref())?;
    assert!(last.next.is_none());
    assert_eq!(last.items.len(), 1);
    assert_eq!(last.items[0].id, "A_1-b");
    assert_eq!(last.items[0].label, "Design");
    let empty = GoogleChat.discover(&mut Fixture::new(Ok(json!({}))), None)?;
    assert!(empty.items.is_empty() && empty.next.is_none());
    Ok(())
}

#[test]
fn account_scoped_rows_never_follow_browser_links() -> Result<()> {
    for (title, url) in [
        ("First", "https://chat.google.com/u/1/space/A_1-b"),
        ("Second", "https://chat.google.com.evil.invalid/redirect"),
    ] {
        let mut data = space(title);
        data["spaceUri"] = json!(url);
        let mut c = Fixture::new(Ok(data));
        let page = GoogleChat.fetch(&mut c, "A_1-b", ONE, None)?;
        assert_eq!(page.items.len(), 1);
        assert!(page.next.is_none());
        assert_eq!(GoogleChat.present(&page.items[0]).title, title);
        assert!(matches!(GoogleChat.act(&page.items[0]), Action::None));
    }
    Ok(())
}

#[test]
fn reject_malformed_pages_and_selection_mismatches() {
    for data in [
        json!({"spaces":null}),
        json!({"spaces":[space(" ")]}),
        json!({"spaces":[{"name":"spaces/../x","displayName":"X","spaceType":"SPACE"}]}),
        json!({"spaces":[{"name":"spaces/X","displayName":"X","spaceType":"DIRECT_MESSAGE"}]}),
        json!({"nextPageToken":"https://evil.invalid"}),
    ] {
        let mut c = Fixture::new(Ok(data));
        assert_eq!(
            GoogleChat.discover(&mut c, None).err(),
            Some(Error::Invalid)
        );
    }
    let mut c = Fixture::new(Ok(space("Other")));
    assert_eq!(
        GoogleChat.fetch(&mut c, "B", ONE, None).err(),
        Some(Error::Invalid)
    );
}

#[test]
fn respect_budget_cancellation_and_provider_failures() -> Result<()> {
    let mut c = Fixture::new(Ok(space("Design")));
    let zero = Bounds {
        remaining: 0,
        ..ONE
    };
    assert!(
        GoogleChat
            .fetch(&mut c, "A_1-b", zero, None)?
            .items
            .is_empty()
    );
    assert!(GoogleChat.fetch(&mut c, "../x", ONE, None).is_err());
    assert_eq!(c.calls, 0);
    c.cancel_after = Some(1);
    assert_eq!(
        GoogleChat.fetch(&mut c, "A_1-b", ONE, None).err(),
        Some(Error::Cancelled)
    );
    assert_eq!(
        GoogleChat.discover(&mut c, None).err(),
        Some(Error::Cancelled)
    );
    assert_eq!(c.calls, 1);
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Locked,
    ] {
        let mut c = Fixture::new(Err(error));
        assert_eq!(
            GoogleChat.fetch(&mut c, "A_1-b", ONE, None).err(),
            Some(error)
        );
        assert_eq!(
            GoogleChat
                .discover(&mut Fixture::new(Err(error)), None)
                .err(),
            Some(error)
        );
    }
    Ok(())
}
