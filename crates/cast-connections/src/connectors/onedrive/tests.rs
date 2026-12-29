use super::*;
use serde_json::json;
use std::collections::VecDeque;

struct Fixture {
    replies: VecDeque<(&'static str, Option<&'static str>, Result<Value>)>,
    cancelled: bool,
}

impl Client for Fixture {
    fn check(&self) -> Result<()> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    fn get(&mut self, op: &str, params: &[(&str, &str)]) -> Result<Value> {
        let (expected, token, result) = self.replies.pop_front().expect("unexpected request");
        assert_eq!(op, expected);
        match token {
            Some(value) => assert_eq!(params, &[("$skiptoken", value)]),
            None => assert!(params.is_empty()),
        }
        result
    }
}

const ORIGIN: &str = "https://example-my.sharepoint.com";
const BOUNDS: Bounds = Bounds {
    now: 0,
    remaining: 50,
};

fn folder(account: &str) -> Value {
    json!({"id":"docs","name":"Notes","folder":{},"parentReference":{"driveId":account},
        "webUrl":format!("{ORIGIN}/personal/{account}/Documents/Notes")})
}

fn file(account: &str) -> Value {
    json!({"name":"Plan A.pdf","file":{}, "lastModifiedDateTime":"2026-01-01T00:00:00Z",
        "parentReference":{"id":"docs","driveId":account},
        "webUrl":format!("{ORIGIN}/personal/{account}/Documents/Notes/Plan%20A.pdf")})
}

fn fixture(data: Value) -> Fixture {
    Fixture {
        replies: [
            ("folder", None, Ok(folder("alice"))),
            ("files", None, Ok(data)),
        ]
        .into(),
        cancelled: false,
    }
}

#[test]
fn root_and_local_folders_only() {
    let mut c = Fixture {
        replies: [
            ("root", None, Ok(json!({"id":"root-id"}))),
            ("folders", None, Ok(json!({"value":[file("alice"),folder("alice"),{"folder":{},"remoteItem":{}}],
                "@odata.nextLink":format!("{GRAPH}/v1.0/me/drive/root/children?{FOLDERS}&$top=49&$skipToken=x")}))),
            ("folders", Some("x"), Ok(json!({"value":[]}))),
        ].into(), cancelled: false,
    };
    let adapter = connector();
    let page = adapter.discover(&mut c, None).unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].id, "root-id");
    assert_eq!(page.items[1].id, "docs");
    assert_eq!(page.next.as_deref(), Some("x"));
    assert!(
        adapter
            .discover(&mut c, page.next.as_deref())
            .unwrap()
            .items
            .is_empty()
    );
    assert!(c.replies.is_empty());
}

#[test]
fn newest_in_sample_across_pages() {
    let mut c = fixture(
        json!({"value":[file("alice"),folder("alice"),{"file":{},"remoteItem":{}}],
        "@odata.nextLink":format!("{GRAPH}/v1.0/me/drive/items/docs/children?{FILES}&$top=50&$skiptoken=a%2Bb")}),
    );
    let mut newer = file("alice");
    newer["lastModifiedDateTime"] = json!("2026-01-02T00:00:00Z");
    newer["name"] = json!("new.pdf");
    c.replies
        .push_back(("files", Some("a+b"), Ok(json!({"value":[newer]}))));
    let adapter = connector();
    let page = adapter
        .fetch(
            &mut c,
            "docs",
            Bounds {
                remaining: 1,
                ..BOUNDS
            },
            None,
        )
        .unwrap();
    assert!(page.next.is_none() && c.replies.is_empty());
    assert_eq!(page.items.len(), 1);
    assert_eq!(adapter.present(&page.items[0]).title, "new.pdf");
    assert!(matches!(adapter.act(&page.items[0]), Action::None));
}

#[test]
fn reject_unbound_pages_and_files() {
    let path = "/v1.0/me/drive/items/docs/children";
    let good = format!("{GRAPH}{path}?{FILES}&$top=50&$skiptoken=x");
    for bad in [
        good.replace(GRAPH, "https://graph.microsoft.com.invalid"),
        good.replace("docs", "other"),
        good.replace(FILES, "$select=name"),
        good.replace("50", "500"),
        format!("{good}&$skiptoken=y"),
        format!("{good}&q=extra"),
    ] {
        let mut c = fixture(json!({"value":[],"@odata.nextLink":bad}));
        assert!(matches!(
            OneDrive.fetch(&mut c, "docs", BOUNDS, None),
            Err(Error::Invalid)
        ));
    }
    let mut c = fixture(json!({"value":[file("bob")]}));
    assert!(matches!(
        OneDrive.fetch(&mut c, "docs", BOUNDS, None),
        Err(Error::Denied)
    ));
}

#[test]
fn only_exact_direct_links_for_selected_account() {
    let alice = folder("alice");
    let valid = file("alice");
    assert_eq!(
        original(ORIGIN, &alice, &valid, "Plan A.pdf").as_deref(),
        valid["webUrl"].as_str()
    );
    assert!(original(ORIGIN, &alice, &file("bob"), "Plan A.pdf").is_none());
    for url in [
        "https://example-my.sharepoint.com.evil.invalid/personal/alice/Documents/Notes/Plan%20A.pdf",
        "https://example-my.sharepoint.com/personal/alice/Documents/Notes/Plan%20A.pdf?redirect=evil",
        "https://example-my.sharepoint.com/_layouts/15/Doc.aspx",
        "https://login.microsoftonline.com/",
        "javascript:alert(1)",
    ] {
        assert!(original(ORIGIN, &alice, &json!({"webUrl":url}), "Plan A.pdf").is_none());
    }
}

#[test]
fn empty_malformed_and_broker_failures() {
    let mut empty = fixture(json!({"value":[]}));
    assert!(
        OneDrive
            .fetch(&mut empty, "docs", BOUNDS, None)
            .unwrap()
            .items
            .is_empty()
    );
    for data in [json!({}), json!({"value":[{"file":{}}]})] {
        assert!(matches!(
            OneDrive.fetch(&mut fixture(data), "docs", BOUNDS, None),
            Err(Error::Invalid)
        ));
    }
    for reason in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Locked,
        Error::Cancelled,
    ] {
        let mut c = Fixture {
            replies: [("folder", None, Err(reason))].into(),
            cancelled: reason == Error::Cancelled,
        };
        assert_eq!(
            OneDrive.fetch(&mut c, "docs", BOUNDS, None).err(),
            Some(reason)
        );
        assert_eq!(c.replies.len(), usize::from(c.cancelled));
    }
}
