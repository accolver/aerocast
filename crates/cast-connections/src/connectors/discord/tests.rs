use super::*;
use serde_json::{Value, json};

struct Fixture {
    operation: &'static str,
    reply: Option<Result<Value>>,
    cancelled: bool,
}

impl Fixture {
    fn new(operation: &'static str, reply: Result<Value>) -> Self {
        Self {
            operation,
            reply: Some(reply),
            cancelled: false,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(operation, self.operation);
        assert!(params.is_empty());
        self.reply.take().expect("unexpected additional request")
    }

    fn check(&self) -> Result<()> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn bounds() -> Bounds {
    Bounds {
        now: 0,
        remaining: 1,
    }
}

#[test]
fn scoped_operations_and_exact_membership() -> Result<()> {
    let adapter = connector();
    let d = adapter.definition();
    assert_eq!(d.scopes, &["guilds"]);
    assert_eq!(d.links, &["https://discord.com"]);
    assert_eq!(d.operations.len(), 2);
    for op in d.operations {
        assert_eq!(op.origin, "https://discord.com");
        assert_eq!(op.path, "/api/v10/users/@me/guilds");
    }
    let [list, read] = [d.operations[0], d.operations[1]];
    assert!(list.phase == Phase::Discover && read.phase == Phase::Fetch);
    assert_eq!(list.name, "guilds");
    assert_eq!(read.name, "membership");
    assert_eq!(list.query, &["limit=200"]);
    assert_eq!(read.query, &["after={resource}", "limit=200"]);

    let mut picker = Fixture::new(
        "guilds",
        Ok(json!([
            {"id":"9007199254740993", "name":"Game night"}
        ])),
    );
    let choices = adapter.discover(&mut picker, None)?;
    let selected = &choices.items[0];
    assert_eq!(selected.label, "Game night");
    assert_eq!(selected.id, "9007199254740992");
    let mut first = Fixture::new(
        "membership",
        Ok(json!([
            {"id":"9007199254740994", "name":"Neighbor"},
            {"id":"9007199254740993", "name":"Board games", "icon":"https://bad.invalid",
             "url":"https://discord.com/login?redirect_to=https://bad.invalid"}
        ])),
    );
    let page = adapter.fetch(&mut first, &selected.id, bounds(), None)?;
    assert_eq!(page.items.len(), 1);
    assert!(page.next.is_none());
    assert_eq!(adapter.present(&page.items[0]).title, "Board games");
    assert!(matches!(adapter.act(&page.items[0]), Action::Open(url)
        if url == "https://discord.com/channels/9007199254740993"));

    let mut other = Fixture::new(
        "membership",
        Ok(json!([
            {"id":"9007199254740994", "name":"Board games"}
        ])),
    );
    assert!(
        adapter
            .fetch(&mut other, &selected.id, bounds(), None)?
            .items
            .is_empty()
    );
    Ok(())
}

#[test]
fn empty_full_and_invalid_pages() -> Result<()> {
    for size in [0, 200, 201] {
        let data = (1..=size)
            .map(|i| json!({"id":i.to_string(), "name":"Server"}))
            .collect();
        let mut c = Fixture::new("guilds", Ok(Value::Array(data)));
        let result = Discord.discover(&mut c, None);
        if size > 200 {
            assert!(matches!(result, Err(Error::Invalid)));
        } else {
            let page = result?;
            assert_eq!(page.items.len(), size);
            assert!(page.next.is_none());
        }
    }
    for bad in [
        json!({"next":"https://bad.invalid"}),
        json!([{"id":"1/../../login","name":"Server"}]),
        json!([{"id":"0","name":"Server"}]),
        json!([{"id":"01","name":"Server"}]),
        json!([{"id":"1","name":" "}]),
        json!([{"id":"1","name":"A"},{"id":"1","name":"B"}]),
    ] {
        let mut c = Fixture::new("membership", Ok(bad));
        assert!(matches!(
            Discord.fetch(&mut c, "0", bounds(), None),
            Err(Error::Invalid)
        ));
    }
    Ok(())
}

#[test]
fn no_network_for_invalid_selection_cursor_or_exhausted_budget() -> Result<()> {
    let mut c = Fixture::new("unexpected", Err(Error::Offline));
    for id in ["", "-1", "+1", "18446744073709551615", "1&after=2"] {
        assert!(matches!(
            Discord.fetch(&mut c, id, bounds(), None),
            Err(Error::Invalid)
        ));
    }
    assert!(matches!(
        Discord.discover(&mut c, Some("next")),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        Discord.fetch(&mut c, "1", bounds(), Some("next")),
        Err(Error::Invalid)
    ));
    let empty = Bounds {
        remaining: 0,
        ..bounds()
    };
    assert!(Discord.fetch(&mut c, "1", empty, None)?.items.is_empty());
    c.cancelled = true;
    assert!(matches!(
        Discord.fetch(&mut c, "1", bounds(), None),
        Err(Error::Cancelled)
    ));
    Ok(())
}

#[test]
fn broker_errors_propagate_without_retry() {
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Cancelled,
    ] {
        let mut c = Fixture::new("membership", Err(error));
        assert_eq!(
            Discord.fetch(&mut c, "1", bounds(), None).err(),
            Some(error)
        );
    }
}
