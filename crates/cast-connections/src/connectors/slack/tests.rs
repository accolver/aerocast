use super::*;
use serde_json::json;

struct Fixture {
    operation: &'static str,
    cursor: Option<&'static str>,
    reply: Option<Result<Value>>,
    cancelled: bool,
}

impl Fixture {
    fn new(operation: &'static str, data: Value) -> Self {
        Self {
            operation,
            cursor: None,
            reply: Some(Ok(data)),
            cancelled: false,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(operation, self.operation);
        match self.cursor {
            Some(c) => assert_eq!(params, &[("cursor", c)]),
            None => assert!(params.is_empty()),
        }
        self.reply.take().expect("unexpected request")
    }

    fn check(&self) -> Result<()> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

const ONE: Bounds = Bounds {
    now: 0,
    remaining: 1,
};

fn info(team: &str) -> Value {
    json!({"ok":true,"channel":{
        "context_team_id":team,"id":"C123","name":"design",
        "is_channel":true,"is_private":false,"is_archived":false,
        "latest":{"text":"discard me"},"url":"https://evil.invalid/login"
    }})
}

#[test]
fn discovery_continues_past_empty_pages_and_binds_selected_channel() {
    let api = connector();
    let d = api.definition();
    assert_eq!(d.scopes, &["channels:read"]);
    assert_eq!(
        d.operations[0].query,
        &[
            "types=public_channel",
            "exclude_archived=true",
            "limit=50",
            "cursor"
        ]
    );
    assert_eq!(d.operations[1].query, &["channel={resource}"]);
    let mut first = Fixture::new(
        "conversations.list",
        json!({
            "ok":true,"channels":[],"response_metadata":{"next_cursor":"YWJjZA=="}
        }),
    );
    let page = api.discover(&mut first, None).unwrap();
    assert!(page.items.is_empty());
    assert_eq!(page.next.as_deref(), Some("YWJjZA=="));
    let mut second = Fixture::new(
        "conversations.list",
        json!({
            "ok":true,"channels":[info("T123")["channel"]],"response_metadata":{"next_cursor":""}
        }),
    );
    second.cursor = Some("YWJjZA==");
    let page = api.discover(&mut second, page.next.as_deref()).unwrap();
    assert!(page.next.is_none());
    assert_eq!(page.items[0].id, "C123");
    assert_eq!(page.items[0].label, "#design");
}

#[test]
fn shared_channel_opens_in_each_accounts_context_ignoring_response_urls() {
    let api = connector();
    for team in ["T123", "T456"] {
        let mut client = Fixture::new("conversations.info", info(team));
        let page = api.fetch(&mut client, "C123", ONE, None).unwrap();
        assert!(page.next.is_none());
        assert_eq!(page.items.len(), 1);
        let row = &page.items[0];
        assert_eq!(api.present(row).title, "#design");
        assert!(matches!(api.act(row), Action::Open(url)
            if url == format!("https://app.slack.com/client/{team}/C123")));
    }
}

#[test]
fn rejects_substitution_private_channels_and_hostile_inputs() {
    let api = connector();
    for (key, value, error) in [
        ("id", json!("C456"), Error::Denied),
        ("context_team_id", json!("T123/../login"), Error::Invalid),
        ("context_team_id", Value::Null, Error::Invalid),
        ("is_private", json!(true), Error::Invalid),
        ("name", json!(42), Error::Invalid),
    ] {
        let mut data = info("T123");
        data["channel"][key] = value;
        let mut client = Fixture::new("conversations.info", data);
        assert_eq!(api.fetch(&mut client, "C123", ONE, None).err(), Some(error));
    }
    for data in [
        json!({"ok":true,"channels":{}}),
        json!({"channels":[]}),
        json!({"ok":true,"channels":[],"response_metadata":{"next_cursor":"https://evil.invalid"}}),
    ] {
        let mut client = Fixture::new("conversations.list", data);
        assert_eq!(api.discover(&mut client, None).err(), Some(Error::Invalid));
    }
}

#[test]
fn skips_archives_and_respects_bounds_and_cancellation() {
    let api = connector();
    let mut archived = info("T123");
    archived["channel"]["is_archived"] = json!(true);
    let mut client = Fixture::new("conversations.info", archived);
    let zero = Bounds {
        remaining: 0,
        ..ONE
    };
    assert!(
        api.fetch(&mut client, "C123", zero, None)
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        api.fetch(&mut client, "C123?redirect=1", ONE, None).err(),
        Some(Error::Invalid)
    );
    assert!(client.reply.is_some());
    assert!(
        api.fetch(&mut client, "C123", ONE, None)
            .unwrap()
            .items
            .is_empty()
    );
    client.cancelled = true;
    assert_eq!(
        api.discover(&mut client, Some("YWJjZA==")).err(),
        Some(Error::Cancelled)
    );
}

#[test]
fn maps_slack_failures_and_propagates_transport_errors() {
    let api = connector();
    for (code, error) in [
        ("missing_scope", Error::Denied),
        ("token_expired", Error::Reconnect),
        ("ratelimited", Error::Limited),
        ("unknown", Error::Invalid),
    ] {
        let mut client = Fixture::new("conversations.info", json!({"ok":false,"error":code}));
        assert_eq!(api.fetch(&mut client, "C123", ONE, None).err(), Some(error));
    }
    let mut client = Fixture::new("conversations.list", Value::Null);
    client.reply = Some(Err(Error::Offline));
    assert_eq!(api.discover(&mut client, None).err(), Some(Error::Offline));
}
