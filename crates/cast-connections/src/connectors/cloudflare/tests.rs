use super::*;
use serde_json::{Value, json};

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FIRST: &str = "11111111111111111111111111111111";
const SECOND: &str = "22222222222222222222222222222222";

struct Fixture {
    page: Option<&'static str>,
    reply: Option<Result<Value>>,
    cancel_after_get: bool,
}

impl Fixture {
    fn new(page: Option<&'static str>, reply: Result<Value>) -> Self {
        Self {
            page,
            reply: Some(reply),
            cancel_after_get: false,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        if let Some(page) = self.page {
            assert_eq!(operation, "zones");
            assert_eq!(params, &[("page", page)]);
        } else {
            assert_eq!(operation, "zone");
            assert!(params.is_empty());
        }
        self.reply.take().expect("unexpected request")
    }

    fn check(&self) -> Result<()> {
        if self.cancel_after_get && self.reply.is_none() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn zone(id: &str, account: &str) -> Value {
    json!({
        "id": id, "account": {"id": account}, "name": "example.test",
        "url": "https://dash.cloudflare.com/login?redirect=https://evil.test",
        "name_servers": ["private.test"]
    })
}

fn listing(page: u32, total: u32, items: Vec<Value>) -> Fixture {
    let body = json!({
        "success": true, "result": items,
        "result_info": {"page": page, "total_pages": total}
    });
    Fixture::new(Some(if page == 1 { "1" } else { "2" }), Ok(body))
}

fn details(record: Value) -> Fixture {
    Fixture::new(None, Ok(json!({"success": true, "result": record})))
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

#[test]
fn selected_zones_open_in_their_own_accounts() -> Result<()> {
    let connector = connector();
    let definition = connector.definition();
    assert_eq!(definition.scopes, &["zone.read"]);
    assert_eq!(definition.operations[0].query, &["per_page=50", "page"]);
    assert_eq!(definition.operations[1].path, "/client/v4/zones/{resource}");
    let mut cursor = None;
    for (page, id, account) in [(1, FIRST, A), (2, SECOND, B)] {
        let mut client = listing(page, 2, vec![zone(id, account)]);
        let choices = connector.discover(&mut client, cursor.as_deref())?;
        assert_eq!(choices.items[0].id, id);
        assert!(choices.items[0].label.contains(account));
        cursor = choices.next;
        assert_eq!(cursor.as_deref(), (page == 1).then_some("2"));
        let mut client = details(zone(id, account));
        let result = connector.fetch(&mut client, id, bounds(1), None)?;
        assert!(result.next.is_none());
        let record = &result.items[0];
        let display = connector.present(record);
        assert_eq!(display.title, "example.test");
        assert_eq!(display.detail, format!("Cloudflare · {account}"));
        assert!(matches!(connector.act(record), Action::Open(link)
            if link == format!("https://dash.cloudflare.com/{account}/example.test/")));
    }
    Ok(())
}

#[test]
fn empty_and_bounded_requests() -> Result<()> {
    let empty = connector().discover(&mut listing(1, 0, vec![]), None)?;
    assert!(empty.items.is_empty() && empty.next.is_none());
    let mut unused = details(zone(FIRST, A));
    assert!(
        connector()
            .fetch(&mut unused, FIRST, bounds(0), None)?
            .items
            .is_empty()
    );
    for cursor in ["0", "11", "02", "1&account.id=other"] {
        assert!(matches!(
            connector().discover(&mut unused, Some(cursor)),
            Err(Error::Invalid)
        ));
    }
    assert!(unused.reply.is_some());
    Ok(())
}

#[test]
fn rejects_wrong_zone_and_unsafe_paths() {
    let mut records = vec![zone(SECOND, B), zone(FIRST, "../login"), Value::Null];
    for name in [
        "login",
        "../x.test",
        "x.test?to=evil",
        "x.test%2f",
        "x..test",
    ] {
        let mut record = zone(FIRST, A);
        record["name"] = json!(name);
        records.push(record);
    }
    for record in records {
        assert!(matches!(
            connector().fetch(&mut details(record), FIRST, bounds(1), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn errors_and_cancellation_never_publish_rows() {
    for error in [
        Error::Reconnect,
        Error::Denied,
        Error::Limited,
        Error::Offline,
    ] {
        let mut client = Fixture::new(None, Err(error));
        assert_eq!(
            connector().fetch(&mut client, FIRST, bounds(1), None).err(),
            Some(error)
        );
    }
    let mut client = listing(1, 1, vec![zone(FIRST, A)]);
    client.cancel_after_get = true;
    assert_eq!(
        connector().discover(&mut client, None).err(),
        Some(Error::Cancelled)
    );
    let failed = json!({"success":false, "result":[], "result_info":{"page":1,"total_pages":1}});
    let mut client = Fixture::new(Some("1"), Ok(failed));
    assert_eq!(
        connector().discover(&mut client, None).err(),
        Some(Error::Invalid)
    );
}
