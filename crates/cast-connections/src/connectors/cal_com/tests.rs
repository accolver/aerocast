use super::*;
use serde_json::json;

struct Fixture {
    operation: &'static str,
    response: Option<Result<Value>>,
    cancel_after_get: bool,
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(operation, self.operation);
        assert!(params.is_empty());
        self.response.take().expect("unexpected second request")
    }

    fn check(&self) -> Result<()> {
        if self.cancel_after_get && self.response.is_none() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn fixture(operation: &'static str, data: Value) -> Fixture {
    Fixture {
        operation,
        response: Some(Ok(json!({"status":"success","data":data}))),
        cancel_after_get: false,
    }
}

fn event(id: u64, name: &str) -> Value {
    json!({
        "ownerId":id, "users":[{"username":name,"id":id}],
        "title":"Office hours", "slug":"office-hours", "hidden":false,
        "bookingUrl":format!("https://cal.com/{name}/office-hours"),
        "successRedirectUrl":"https://evil.invalid", "description":"private notes"
    })
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

#[test]
fn personal_links_are_selected_per_account() {
    let def = CalCom.definition();
    assert_eq!(def.scopes, &["EVENT_TYPE_READ"]);
    assert_eq!(def.operations[1].query, &["username={resource}"]);
    for (id, name) in [(1, "ada"), (2, "bea")] {
        let mut profile = fixture("profile", json!({"id":id,"username":name}));
        let choices = CalCom.discover(&mut profile, None).unwrap();
        assert_eq!(choices.items[0].id, name);
        assert!(choices.next.is_none());
        let mut hidden = event(id, name);
        hidden["hidden"] = json!(true);
        hidden["title"] = json!("Hidden");
        let mut client = fixture("event_types", json!([hidden, event(id, name), {}]));
        let page = CalCom.fetch(&mut client, name, bounds(1), None).unwrap();
        assert!(page.next.is_none());
        assert_eq!(page.items.len(), 1);
        let row = CalCom.present(&page.items[0]);
        assert_eq!(row.title, "Office hours");
        assert_eq!(row.detail, format!("https://cal.com/{name}/office-hours"));
        assert!(matches!(CalCom.act(&page.items[0]), Action::Open(url) if url == row.detail));
    }
}

#[test]
fn reject_cross_account_and_hostile_links() {
    for (key, value) in [
        (
            "bookingUrl",
            "https://cal.com.evil.invalid/ada/office-hours",
        ),
        ("bookingUrl", "https://cal.com/bea/office-hours"),
        ("bookingUrl", "https://cal.com/auth/login"),
        (
            "bookingUrl",
            "https://cal.com/ada/office-hours?redirect=evil",
        ),
        ("slug", "%2e%2e"),
        ("slug", "login"),
        ("slug", "../redirect"),
    ] {
        let mut item = event(1, "ada");
        item[key] = json!(value);
        assert!(booking_link(&item, "ada").is_err());
    }
    assert!(booking_link(&event(2, "bea"), "ada").is_err());
    let mut item = event(1, "ada");
    item["ownerId"] = json!(2);
    assert!(booking_link(&item, "ada").is_err());
    let mut org = fixture(
        "profile",
        json!({"username":"ada","id":1,"organizationId":9}),
    );
    assert_eq!(
        CalCom.discover(&mut org, None).err(),
        Some(Error::Unsupported)
    );
}

#[test]
fn no_pagination_or_unbounded_reads() {
    let mut client = fixture("event_types", json!([]));
    let fetch = |c: &mut Fixture, limit, cursor| CalCom.fetch(c, "ada", bounds(limit), cursor);
    assert_eq!(
        fetch(&mut client, 1, Some("next")).err(),
        Some(Error::Invalid)
    );
    assert!(fetch(&mut client, 0, None).unwrap().items.is_empty());
    assert!(client.response.is_some());
    assert!(fetch(&mut client, 1, None).unwrap().items.is_empty());
    for malformed in [json!({}), json!([{}]), Value::Null] {
        let mut client = fixture("event_types", malformed);
        assert_eq!(fetch(&mut client, 1, None).err(), Some(Error::Invalid));
    }
}

#[test]
fn propagate_failures_and_discard_cancelled_results() {
    let mut client = fixture("event_types", json!([event(1, "ada")]));
    client.cancel_after_get = true;
    let fetch = |c: &mut Fixture| CalCom.fetch(c, "ada", bounds(1), None).err();
    assert_eq!(fetch(&mut client), Some(Error::Cancelled));
    client.cancel_after_get = false;
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Locked,
    ] {
        client.response = Some(Err(error));
        assert_eq!(fetch(&mut client), Some(error));
    }
}
