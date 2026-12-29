use super::*;
use serde_json::{Value, json};

const A: Sentry = Sentry {
    organization: Some("atlas"),
};
const B: Sentry = Sentry {
    organization: Some("boreal"),
};

struct Fixture {
    response: Result<Value>,
    cancel_after_get: bool,
    called: bool,
}

fn fixture(data: Value) -> Fixture {
    Fixture {
        response: Ok(data),
        cancel_after_get: false,
        called: false,
    }
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert!(!self.called);
        self.called = true;
        match operation {
            "projects" => assert_eq!(params, &[("organization", "atlas")]),
            "issues" => assert!(matches!(
                params,
                [("organization", "atlas" | "boreal"), ("limit", "1" | "50")]
                    | [
                        ("organization", "atlas"),
                        ("limit", "1"),
                        ("cursor", "123:0:0")
                    ]
            )),
            _ => panic!("unexpected operation"),
        }
        std::mem::replace(&mut self.response, Err(Error::Invalid))
    }

    fn check(&self) -> Result<()> {
        if self.called && self.cancel_after_get {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

fn issue(project: &str) -> Value {
    json!({
        "id": "42", "project": {"id": project, "slug": "web"},
        "title": "Invalid input", "status": "unresolved",
        "permalink": "https://sentry.io/auth/login/?next=https://evil.invalid/",
        "metadata": {"value": "private"}
    })
}

#[test]
fn selectors_and_fixed_filters() {
    let d = A.definition();
    assert_eq!(d.scopes, &["org:read", "event:read"]);
    assert_eq!(d.operations[0].query, &["per_page=100", "cursor"]);
    assert_eq!(
        d.operations[1].query,
        &[
            "project={resource}",
            "query=is:unresolved",
            "sort=date",
            "limit",
            "cursor"
        ]
    );
    let mut c = fixture(json!([
        {"id":"7", "slug":"web", "hasAccess":true},
        {"id":"8", "slug":"mobile", "hasAccess":false}
    ]));
    let p = A.discover(&mut c, None).unwrap();
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[0].id, "7");
    assert_eq!(p.items[0].label, "atlas/web");
    assert!(p.next.is_none());
    assert!(
        A.discover(&mut fixture(json!([])), None)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(matches!(
        A.discover(&mut fixture(json!([{}])), None),
        Err(Error::Invalid)
    ));
}

#[test]
fn account_bound_links_and_pages() {
    let mut c = fixture(json!([issue("7"), issue("7")]));
    let page = A.fetch(&mut c, "7", bounds(1), None).unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(page.next.is_none());
    let row = &page.items[0];
    assert_eq!(A.present(row).title, "Invalid input");
    assert_eq!(A.present(row).detail, "web · Unresolved");
    assert!(
        matches!(A.act(row), Action::Open(s) if s == "https://sentry.io/organizations/atlas/issues/42/")
    );
    let mut second = fixture(json!([]));
    assert!(
        A.fetch(&mut second, "7", bounds(1), Some("123:0:0"))
            .unwrap()
            .items
            .is_empty()
    );
    let mut other = issue("9");
    other["permalink"] = json!("https://sentry.io/organizations/atlas/issues/42/");
    let p = B
        .fetch(&mut fixture(json!([other])), "9", bounds(100), None)
        .unwrap();
    assert!(
        matches!(B.act(&p.items[0]), Action::Open(s) if s == "https://sentry.io/organizations/boreal/issues/42/")
    );
    assert!(matches!(
        B.fetch(&mut fixture(json!([issue("7")])), "9", bounds(1), None),
        Err(Error::Denied)
    ));
}

#[test]
fn invalid_input_and_zero_budget() {
    let mut c = fixture(json!([]));
    for id in ["", "-1", "1&project=-1", "0"] {
        assert!(matches!(
            A.fetch(&mut c, id, bounds(1), None),
            Err(Error::Invalid)
        ));
    }
    assert!(
        A.fetch(&mut c, "7", bounds(0), None)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        A.fetch(&mut c, "7", bounds(1), Some("https://evil.invalid"))
            .is_err()
    );
    assert!(
        Sentry { organization: None }
            .discover(&mut c, None)
            .is_err()
    );
    assert!(!c.called);
    for (field, value) in [("id", "../login"), ("status", "resolved"), ("title", "")] {
        let mut data = issue("7");
        data[field] = json!(value);
        assert!(matches!(
            A.fetch(&mut fixture(json!([data])), "7", bounds(1), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn broker_errors_and_late_cancellation() {
    for err in [
        Error::Reconnect,
        Error::Denied,
        Error::Offline,
        Error::Limited,
        Error::Locked,
    ] {
        let mut c = fixture(Value::Null);
        c.response = Err(err);
        assert_eq!(A.fetch(&mut c, "7", bounds(1), None).err(), Some(err));
    }
    let mut c = fixture(json!([issue("7")]));
    c.cancel_after_get = true;
    assert_eq!(
        A.fetch(&mut c, "7", bounds(1), None).err(),
        Some(Error::Cancelled)
    );
}
