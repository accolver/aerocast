use super::*;
use serde_json::{Value, json};

struct Fixture {
    reply: Result<Value>,
    request: Option<(usize, usize)>,
    cancelled: bool,
}

impl Fixture {
    fn page(limit: usize, offset: usize, reply: Value) -> Self {
        Self {
            reply: Ok(reply),
            request: Some((limit, offset)),
            cancelled: false,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        match self.request {
            None => {
                assert_eq!(operation, "profile");
                assert!(params.is_empty());
            }
            Some((limit, offset)) => {
                assert_eq!(operation, "playlists");
                let expected: &[(&str, &str)] = &[
                    ("limit", &limit.to_string()),
                    ("offset", &offset.to_string()),
                ];
                assert_eq!(params, expected);
            }
        }
        std::mem::replace(&mut self.reply, Err(Error::Invalid))
    }

    fn check(&self) -> Result<()> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

fn playlist(id: &str, name: &str) -> Value {
    json!({
        "id": id, "name": name,
        "external_urls": {"spotify": format!("https://open.spotify.com/playlist/{id}")},
        "description": "private", "images": [{"url": "https://example.invalid/image"}]
    })
}

const A: &str = "AAAAAAAAAAAAAAAAAAAAAA";
const B: &str = "BBBBBBBBBBBBBBBBBBBBBB";

#[test]
fn account_scoped_library_and_canonical_actions() -> Result<()> {
    let d = Spotify.definition();
    assert_eq!(d.scopes, &["playlist-read-private"]);
    assert_eq!(d.operations[0].path, "/v1/me");
    for (account, name, id) in [("one", "Anne", A), ("two", "Ben", B)] {
        let mut profile = Fixture {
            reply: Ok(json!({"account_id": account, "display_name": name})),
            request: None,
            cancelled: false,
        };
        let choices = Spotify.discover(&mut profile, None)?;
        assert_eq!(choices.items.len(), 1);
        let choice = &choices.items[0];
        assert_eq!(choice.label, format!("Saved playlists for {name}"));
        assert_eq!(
            d.operations[1].path.replace("{resource}", &choice.id),
            "/v1/me/playlists"
        );
        let mut client = Fixture::page(
            50,
            0,
            json!({"items":[playlist(id, name)], "offset":0, "limit":50, "next":null}),
        );
        let page = Spotify.fetch(&mut client, &choice.id, bounds(60), None)?;
        assert!(page.next.is_none());
        let row = &page.items[0];
        assert_eq!(Spotify.present(row).title, name);
        assert!(matches!(Spotify.act(row), Action::Open(url)
            if url == format!("https://open.spotify.com/playlist/{id}")));
    }
    Ok(())
}

#[test]
fn follows_only_validated_offsets_and_respects_remaining() -> Result<()> {
    let mut first = Fixture::page(
        1,
        0,
        json!({"items":[playlist(A,"Rain")], "offset":0, "limit":1,
            "next":"https://api.spotify.com/v1/me/playlists?offset=1&limit=1"}),
    );
    let page = Spotify.fetch(&mut first, LIBRARY, bounds(1), None)?;
    assert_eq!(page.next.as_deref(), Some("1"));
    let mut second = Fixture::page(
        1,
        1,
        json!({"items":[], "offset":1, "limit":1, "next":null}),
    );
    let empty = Spotify.fetch(&mut second, LIBRARY, bounds(1), page.next.as_deref())?;
    assert!(empty.items.is_empty() && empty.next.is_none());
    Ok(())
}

#[test]
fn rejects_malformed_pages_and_untrusted_destinations() {
    let valid = json!({"items":[playlist(A,"Rain")], "offset":0, "limit":1, "next":null});
    for url in [
        "https://api.spotify.com.evil.invalid/v1/me/playlists?offset=1&limit=1",
        "https://api.spotify.com/v1/me/playlists?offset=0&limit=1",
        "https://api.spotify.com/v1/me/playlists?offset=1&limit=1&extra=1",
    ] {
        let mut bad = valid.clone();
        bad["next"] = json!(url);
        assert!(matches!(
            Spotify.fetch(&mut Fixture::page(1, 0, bad), LIBRARY, bounds(1), None),
            Err(Error::Invalid)
        ));
    }
    for url in [
        format!("https://open.spotify.com/playlist/{B}"),
        format!("https://open.spotify.com@evil.invalid/playlist/{A}"),
        format!("https://open.spotify.com/playlist/{A}?redirect=evil"),
    ] {
        let mut row = playlist(A, "Rain");
        row["external_urls"]["spotify"] = json!(url);
        assert!(matches!(Playlist::parse(&row), Err(Error::Invalid)));
    }
    for item in [Value::Null, playlist("../login", "Rain"), playlist(A, " ")] {
        let mut bad = valid.clone();
        bad["items"][0] = item;
        assert!(matches!(
            Spotify.fetch(&mut Fixture::page(1, 0, bad), LIBRARY, bounds(1), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn local_guards_and_broker_errors() -> Result<()> {
    let mut c = Fixture::page(1, 0, Value::Null);
    assert!(
        Spotify
            .fetch(&mut c, LIBRARY, bounds(0), None)?
            .items
            .is_empty()
    );
    assert!(matches!(
        Spotify.fetch(&mut c, "tracks", bounds(1), None),
        Err(Error::Denied)
    ));
    for cursor in ["-1", "1&limit=50", "100001", "0"] {
        assert!(matches!(
            Spotify.fetch(&mut c, LIBRARY, bounds(1), Some(cursor)),
            Err(Error::Invalid)
        ));
    }
    c.cancelled = true;
    assert!(matches!(
        Spotify.fetch(&mut c, LIBRARY, bounds(1), None),
        Err(Error::Cancelled)
    ));
    assert!(c.reply.is_ok());
    c.cancelled = false;
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
    ] {
        c.reply = Err(error);
        assert_eq!(
            Spotify.fetch(&mut c, LIBRARY, bounds(1), None).err(),
            Some(error)
        );
    }
    Ok(())
}
