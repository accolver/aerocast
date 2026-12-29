use super::*;
use serde_json::json;

struct Fixture {
    operation: &'static str,
    params: &'static [(&'static str, &'static str)],
    reply: Result<Value>,
    cancelled: bool,
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert!(!self.cancelled);
        assert_eq!(operation, self.operation);
        assert_eq!(params, self.params);
        self.reply.clone()
    }

    fn check(&self) -> Result<()> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn page(nodes: Value, more: bool, end: Value) -> Fixture {
    Fixture {
        operation: "assigned",
        params: &[("first", "2")],
        reply: Ok(json!({"data":{"viewer":{"id":"user-a","assignedIssues":{
            "nodes":nodes, "pageInfo":{"hasNextPage":more,"endCursor":end}
        }}}})),
        cancelled: false,
    }
}

fn bounds() -> Bounds {
    Bounds {
        now: 0,
        remaining: 2,
    }
}

#[test]
fn selection_is_bound_to_viewer() {
    let spec = Linear.definition();
    assert_eq!(spec.scopes, &["read"]);
    assert!(spec.links.is_empty());
    for op in spec.operations {
        assert_eq!(op.origin, "https://api.linear.app");
        assert_eq!(op.path, "/graphql");
        assert!(op.query[0].starts_with("query=query "));
    }
    assert!(spec.operations[1].query.contains(&"viewer={resource}"));
    for user in ["user-a", "user-b"] {
        let mut c = Fixture {
            operation: "viewer",
            params: &[],
            reply: Ok(json!({"data":{"viewer":{"id":user}}})),
            cancelled: false,
        };
        let selection = Linear.discover(&mut c, None).unwrap();
        assert_eq!(selection.items[0].id, user);
        assert!(selection.next.is_none());
    }
    let mut c = page(json!([]), false, Value::Null);
    assert!(matches!(
        Linear.fetch(&mut c, "user-b", bounds(), None),
        Err(Error::Denied)
    ));
}

#[test]
fn local_search_fields_only_and_opaque_pagination() {
    let mut c = page(
        json!([{
            "identifier":"APP-4", "title":"Fix <layout>",
            "url":"https://linear.app.evil.invalid/redirect", "description":"not a display field"
        }]),
        true,
        json!("a+/="),
    );
    let first = Linear.fetch(&mut c, "user-a", bounds(), None).unwrap();
    assert_eq!(first.next.as_deref(), Some("a+/="));
    let issue = &first.items[0];
    assert_eq!(Linear.present(issue).title, "APP-4 Fix <layout>");
    assert!(matches!(Linear.act(issue), Action::None));

    let mut c = page(json!([]), false, Value::Null);
    c.params = &[("first", "1"), ("after", "a+/=")];
    let last = Linear
        .fetch(
            &mut c,
            "user-a",
            Bounds {
                now: 0,
                remaining: 1,
            },
            first.next.as_deref(),
        )
        .unwrap();
    assert!(last.items.is_empty() && last.next.is_none());
}

#[test]
fn rejects_malformed_and_partial_pages() {
    for mut c in [
        page(json!([{"identifier":"APP-1"}]), false, Value::Null),
        page(json!([]), true, Value::Null),
        page(json!([]), true, json!("https://evil.invalid")),
    ] {
        assert!(matches!(
            Linear.fetch(&mut c, "user-a", bounds(), None),
            Err(Error::Invalid)
        ));
    }
    for (code, expected) in [
        ("RATELIMITED", Error::Limited),
        ("UNAUTHENTICATED", Error::Reconnect),
        ("UNKNOWN", Error::Invalid),
    ] {
        let mut c = page(json!([]), false, Value::Null);
        c.reply.as_mut().unwrap()["errors"] = json!([{"extensions":{"code":code}}]);
        assert_eq!(
            Linear.fetch(&mut c, "user-a", bounds(), None).err(),
            Some(expected)
        );
    }
}

#[test]
fn transport_and_cancellation() {
    let mut c = page(json!([]), false, Value::Null);
    for error in [
        Error::Offline,
        Error::Reconnect,
        Error::Limited,
        Error::Denied,
    ] {
        c.reply = Err(error);
        assert_eq!(
            Linear.fetch(&mut c, "user-a", bounds(), None).err(),
            Some(error)
        );
    }
    c.cancelled = true;
    assert!(matches!(
        Linear.fetch(&mut c, "user-a", bounds(), None),
        Err(Error::Cancelled)
    ));
}
