use super::*;
use serde_json::{Value, json};
use std::collections::VecDeque;

const APP: Basecamp = Basecamp {
    account: Some("12"),
};

#[derive(Default)]
struct Fixture {
    replies: VecDeque<(&'static str, Result<Value>)>,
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
        let (expected, reply) = self.replies.pop_front().expect("unexpected request");
        assert_eq!(op, expected);
        if op == "authorization" {
            assert!(params.is_empty());
        } else {
            assert_eq!(params, &[("account", "12")]);
        }
        reply
    }
}

fn auth(account: u64, scope: &str) -> Value {
    json!({"scope":scope, "accounts":[{
        "product":"bc3", "id":account, "resource":format!("urn:bc:account:{account}")
    }]})
}

fn todo() -> Value {
    json!({"type":"Todo","status":"active","id":34,"bucket":{"id":23},
        "title":"Check proof","completed":false,"description":"Private body",
        "app_url":"https://3.basecamp.com/12/buckets/23/todos/34"})
}

fn fetch(reply: Result<Value>) -> Result<Page<Todo>> {
    let mut c = Fixture::default();
    c.replies.push_back(("todos", reply));
    APP.fetch(
        &mut c,
        "23",
        Bounds {
            now: 0,
            remaining: 1,
        },
        None,
    )
}

#[test]
fn discovers_only_enabled_projects_with_a_single_read_grant() {
    let mut c = Fixture::default();
    for bad in [
        auth(99, "read"),
        auth(12, "full"),
        auth(12, "read full"),
        json!({"accounts":[]}),
    ] {
        c.replies.push_back(("authorization", Ok(bad)));
        assert!(matches!(APP.discover(&mut c, None), Err(Error::Denied)));
    }
    c.replies
        .push_back(("authorization", Ok(auth(12, "read offline_access"))));
    c.replies.push_back((
        "projects",
        Ok(json!([
            {"id":23,"name":"Print","status":"active","dock":[{"name":"todoset","enabled":true}]},
            {"id":24,"name":"Draft","status":"active","dock":[{"name":"todoset","enabled":false}]}
        ])),
    ));
    let page = APP.discover(&mut c, None).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, "23");
    assert_eq!(page.items[0].label, "Print");
    assert!(page.next.is_none());
    assert!(c.replies.is_empty());
}

#[test]
fn binds_project_filters_completed_and_bounds_pending_rows() {
    let op = APP.definition().operations[2];
    assert_eq!(op.path, "/{account}/projects/recordings.json");
    assert_eq!(
        op.query,
        &["type=Todo", "bucket={resource}", "status=active"]
    );
    let mut done = todo();
    done["completed"] = json!(true);
    let page = fetch(Ok(json!([done, todo(), null]))).unwrap();
    assert_eq!(page.items.len(), 1);
    let row = &page.items[0];
    assert_eq!(APP.present(row).title, "Check proof");
    assert!(
        matches!(APP.act(row), Action::Open(s) if s == "https://3.basecamp.com/12/buckets/23/todos/34")
    );
    assert!(page.next.is_none());
    assert!(fetch(Ok(json!([]))).unwrap().items.is_empty());
}

#[test]
fn rejects_malformed_rows_and_cross_account_or_redirect_links() {
    for url in [
        "https://3.basecamp.com/99/buckets/23/todos/34",
        "https://3.basecamp.com/12/buckets/24/todos/34",
        "https://3.basecamp.com/12/buckets/23/todos/35",
        "https://3.basecamp.com@evil.invalid/12/buckets/23/todos/34",
        "https://app.basecamp.com/12/buckets/23/todos/34?redirect=evil",
    ] {
        let mut row = todo();
        row["app_url"] = json!(url);
        assert!(matches!(fetch(Ok(json!([row]))), Err(Error::Invalid)));
    }
    for field in ["bucket", "title", "completed", "id"] {
        let mut row = todo();
        row[field] = Value::Null;
        assert!(matches!(fetch(Ok(json!([row]))), Err(Error::Invalid)));
    }
}

#[test]
fn propagates_failures_and_never_invents_page_numbers() {
    for e in [Error::Offline, Error::Reconnect, Error::Limited] {
        assert!(matches!(fetch(Err(e)), Err(err) if err == e));
    }
    let mut c = Fixture::default();
    let bounds = || Bounds {
        now: 0,
        remaining: 1,
    };
    assert!(matches!(
        APP.fetch(&mut c, "23", bounds(), Some("2")),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        APP.fetch(&mut c, "23,24", bounds(), None),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        APP.discover(&mut c, Some("2")),
        Err(Error::Invalid)
    ));
    c.cancelled = true;
    assert!(matches!(
        APP.fetch(&mut c, "23", bounds(), None),
        Err(Error::Cancelled)
    ));
}
