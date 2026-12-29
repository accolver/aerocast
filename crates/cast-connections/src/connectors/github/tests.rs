use super::*;
use serde_json::{Value, json};

struct Fixture {
    response: Result<Value>,
    page: &'static str,
    called: bool,
    cancelled: bool,
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert!(!self.called);
        assert_eq!(operation, "work");
        assert_eq!(params, &[("page", self.page)]);
        self.called = true;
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

fn fixture(response: Result<Value>) -> Fixture {
    Fixture {
        response,
        page: "1",
        called: false,
        cancelled: false,
    }
}

fn row(owner: &str, n: u64, review: bool) -> Value {
    let path = if review { "pull" } else { "issues" };
    let mut item = json!({
        "number": n, "state": "open", "title": format!("Fix {owner}"),
        "repository_url": format!("https://api.github.com/repos/{owner}/demo"),
        "html_url": format!("https://github.com/{owner}/demo/{path}/{n}"),
        "body": "never display"
    });
    if review {
        item["pull_request"] = json!({});
    }
    item
}

fn response(items: Vec<Value>, total: usize) -> Result<Value> {
    Ok(json!({"items": items, "total_count": total, "incomplete_results": false}))
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

#[test]
fn only_fixed_public_queues() {
    let connector = connector();
    let spec = connector.definition();
    assert!(spec.scopes.is_empty());
    assert_eq!(spec.operations.len(), 1);
    let op = spec.operations[0];
    assert!(op.phase == Phase::Fetch);
    assert_eq!(op.origin, "https://api.github.com");
    assert_eq!(op.path, "/search/issues");
    assert_eq!(
        op.query,
        &[
            "q={resource}",
            "sort=updated",
            "order=desc",
            "per_page=10",
            "page"
        ]
    );
    let mut c = fixture(Err(Error::Offline));
    let choices = connector.discover(&mut c, None).unwrap();
    assert_eq!(choices.items.len(), 2);
    assert_eq!(
        choices.items[0].id,
        "is:public is:open is:pr review-requested:@me"
    );
    assert_eq!(
        choices.items[1].id,
        "is:public is:open is:issue assignee:@me"
    );
    assert!(matches!(
        connector.fetch(&mut c, "is:private", bounds(50), None),
        Err(Error::Denied)
    ));
    assert!(matches!(
        connector.fetch(&mut c, REVIEWS, bounds(50), Some("2&q=x")),
        Err(Error::Invalid)
    ));
    assert!(
        connector
            .fetch(&mut c, ASSIGNED, bounds(0), None)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(!c.called);
}

#[test]
fn independent_account_clients_and_links() {
    let connector = connector();
    let mut first = fixture(response(vec![row("alpha", 1, true)], 1));
    let mut second = fixture(response(vec![row("beta", 2, false)], 1));
    let a = connector
        .fetch(&mut first, REVIEWS, bounds(50), None)
        .unwrap();
    let b = connector
        .fetch(&mut second, ASSIGNED, bounds(50), None)
        .unwrap();
    assert_eq!(connector.present(&a.items[0]).title, "Fix alpha");
    assert_eq!(
        connector.present(&b.items[0]).detail,
        "beta/demo #2 · Assigned to me"
    );
    assert!(
        matches!(connector.act(&a.items[0]), Action::Open(s) if s == "https://github.com/alpha/demo/pull/1")
    );
    assert!(
        matches!(connector.act(&b.items[0]), Action::Open(s) if s == "https://github.com/beta/demo/issues/2")
    );
}

#[test]
fn bounded_pages_and_disconnect() {
    let connector = connector();
    let mut c = fixture(response(
        (1..=10).map(|n| row("alpha", n, false)).collect(),
        12,
    ));
    let first = connector.fetch(&mut c, ASSIGNED, bounds(50), None).unwrap();
    let cursor = first.next.as_deref();
    assert_eq!(cursor, Some("2"));
    let mut next = fixture(response(
        vec![row("alpha", 11, false), row("alpha", 12, false)],
        12,
    ));
    next.page = "2";
    next.cancelled = true;
    assert!(matches!(
        connector.fetch(&mut next, ASSIGNED, bounds(40), cursor),
        Err(Error::Cancelled)
    ));
    assert!(!next.called);
    next.cancelled = false;
    let last = connector
        .fetch(&mut next, ASSIGNED, bounds(1), cursor)
        .unwrap();
    assert_eq!(last.items.len(), 1);
    assert!(last.next.is_none());
    let mut empty = fixture(response(vec![], 0));
    let page = connector
        .fetch(&mut empty, REVIEWS, bounds(50), None)
        .unwrap();
    assert!(page.items.is_empty() && page.next.is_none());
}

#[test]
fn rejects_wrong_repository_kind_number_and_hostile_paths() {
    for url in [
        "https://github.com/beta/demo/issues/1",
        "https://github.com/alpha/demo/issues/2",
        "https://github.com/alpha/demo/pull/1",
        "https://github.com/alpha/demo/issues/1?next=evil",
        "https://github.com@evil.invalid/alpha/demo/issues/1",
        "https://github.com/login",
    ] {
        let mut item = row("alpha", 1, false);
        item["html_url"] = json!(url);
        assert!(matches!(work_item(&item, false), Err(Error::Invalid)));
    }
    for owner in ["login", "redirect", "a%2fb", "../login", "a\\b"] {
        assert!(matches!(
            work_item(&row(owner, 1, false), false),
            Err(Error::Invalid)
        ));
    }
    assert!(matches!(
        work_item(&row("alpha", 1, true), false),
        Err(Error::Invalid)
    ));
}

#[test]
fn malformed_partial_and_transport_failures() {
    for (result, expected) in [
        (Ok(json!({})), Error::Invalid),
        (
            response(vec![json!({"title":"Missing fields"})], 1),
            Error::Invalid,
        ),
        (Ok(json!({"incomplete_results":true})), Error::Limited),
        (Err(Error::Reconnect), Error::Reconnect),
        (Err(Error::Limited), Error::Limited),
        (Err(Error::Denied), Error::Denied),
        (Err(Error::Offline), Error::Offline),
        (Err(Error::Cancelled), Error::Cancelled),
    ] {
        let mut c = fixture(result);
        assert_eq!(
            connector().fetch(&mut c, REVIEWS, bounds(50), None).err(),
            Some(expected)
        );
    }
}
