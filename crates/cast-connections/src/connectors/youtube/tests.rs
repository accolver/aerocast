use super::*;
use serde_json::{Value, json};
use std::collections::VecDeque;

const A: &str = "UCaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "UCbbbbbbbbbbbbbbbbbbbbbb";

type Request = (
    &'static str,
    &'static str,
    Option<&'static str>,
    Result<Value>,
);

struct Fixture(VecDeque<Request>);

impl Client for Fixture {
    fn get(&mut self, op: &str, params: &[(&str, &str)]) -> Result<Value> {
        let (name, size, token, reply) = self.0.pop_front().expect("unexpected request");
        assert_eq!(op, name);
        let mut expected = vec![("maxResults", size)];
        if let Some(value) = token {
            expected.push(("pageToken", value));
        }
        assert_eq!(params, expected.as_slice());
        reply
    }

    fn check(&self) -> Result<()> {
        Ok(())
    }
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

fn playlist(owner: &str, id: &str) -> Value {
    json!({"items":[{"id":id,"snippet":{"channelId":owner,"title":"<Favorites>"}}]})
}

fn subscription(owner: &str, target: &str) -> Value {
    json!({"items":[{"snippet":{"channelId":owner,"title":"Science",
        "resourceId":{"kind":"youtube#channel","channelId":target}}}]})
}

#[test]
fn selects_owned_channels_and_keeps_feeds_separate() -> Result<()> {
    let yt = connector();
    let mut playlists = playlist(A, "PL_one-1");
    playlists["nextPageToken"] = json!("P=");
    let mut subscriptions = subscription(A, B);
    subscriptions["nextPageToken"] = json!("S=");
    let empty = json!({"items":[]});
    let mut c = Fixture(VecDeque::from([
        (
            "channels",
            "50",
            None,
            Ok(json!({"items":[{"id":A,"snippet":{"title":"Mine"}}],"nextPageToken":"C"})),
        ),
        ("channels", "50", Some("C"), Ok(empty.clone())),
        ("playlists", "25", None, Ok(playlists)),
        ("subscriptions", "49", None, Ok(subscriptions)),
        ("playlists", "24", Some("P="), Ok(empty.clone())),
        (
            "subscriptions",
            "48",
            Some("S="),
            Ok(json!({"items":[],"nextPageToken":"S2"})),
        ),
        ("subscriptions", "48", Some("S2"), Ok(empty)),
    ]));
    let channels = yt.discover(&mut c, None)?;
    assert_eq!(channels.items[0].id, A);
    assert_eq!(channels.items[0].label, "Mine");
    assert!(
        yt.discover(&mut c, channels.next.as_deref())?
            .items
            .is_empty()
    );
    let first = yt.fetch(&mut c, A, bounds(50), None)?;
    assert_eq!(yt.present(&first.items[0]).title, "<Favorites>");
    assert_eq!(yt.present(&first.items[1]).detail, "Subscribed channel");
    assert!(
        matches!(yt.act(&first.items[0]), Action::Open(url) if url == "https://www.youtube.com/playlist?list=PL_one-1")
    );
    assert!(
        matches!(yt.act(&first.items[1]), Action::Open(url) if url == format!("https://www.youtube.com/channel/{B}"))
    );
    let second = yt.fetch(&mut c, A, bounds(48), first.next.as_deref())?;
    let last = yt.fetch(&mut c, A, bounds(48), second.next.as_deref())?;
    assert!(last.items.is_empty() && last.next.is_none() && c.0.is_empty());
    Ok(())
}

#[test]
fn rejects_cross_account_rows_and_hostile_links() -> Result<()> {
    for (selected, other) in [(A, B), (B, A)] {
        let mut c = Fixture(VecDeque::from([
            ("playlists", "1", None, Ok(playlist(other, "PL1"))),
            ("playlists", "1", None, Ok(json!({"items":[]}))),
            (
                "subscriptions",
                "1",
                None,
                Ok(subscription(other, selected)),
            ),
            ("playlists", "1", None, Ok(playlist(selected, "PL2"))),
        ]));
        for _ in 0..2 {
            assert!(matches!(
                YouTube.fetch(&mut c, selected, bounds(1), None),
                Err(Error::Denied)
            ));
        }
        assert_eq!(
            YouTube
                .fetch(&mut c, selected, bounds(1), None)?
                .items
                .len(),
            1
        );
        assert!(c.0.is_empty());
    }
    for bad in [
        "../redirect",
        "PL&next=https://bad.invalid",
        "https://bad.invalid/",
        "UC%2F",
        "",
    ] {
        let mut c = Fixture(VecDeque::from([
            ("playlists", "1", None, Ok(playlist(A, bad))),
            ("playlists", "1", None, Ok(json!({"items":[]}))),
            ("subscriptions", "1", None, Ok(subscription(A, bad))),
        ]));
        for _ in 0..2 {
            assert!(matches!(
                YouTube.fetch(&mut c, A, bounds(1), None),
                Err(Error::Invalid)
            ));
        }
        assert!(c.0.is_empty());
    }
    Ok(())
}

#[test]
fn rejects_malformed_pages_and_propagates_broker_errors() -> Result<()> {
    for bad in [
        json!({}),
        json!({"items":[{"id":"PL1","snippet":{"title":"Missing owner"}}]}),
        json!({"items":[],"nextPageToken":"https://bad.invalid/"}),
    ] {
        let mut c = Fixture(VecDeque::from([("playlists", "1", None, Ok(bad))]));
        assert!(matches!(
            YouTube.fetch(&mut c, A, bounds(1), None),
            Err(Error::Invalid)
        ));
    }
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Cancelled,
        Error::Denied,
    ] {
        let mut c = Fixture(VecDeque::from([
            ("playlists", "1", None, Ok(playlist(A, "PL1"))),
            ("subscriptions", "1", None, Err(error)),
        ]));
        assert_eq!(YouTube.fetch(&mut c, A, bounds(2), None).err(), Some(error));
    }
    let mut c = Fixture(VecDeque::new());
    assert!(YouTube.fetch(&mut c, A, bounds(0), None)?.items.is_empty());
    Ok(())
}
