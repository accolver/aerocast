use super::*;
use serde_json::{Value, json};
use std::collections::VecDeque;

const SP: SharePoint = SharePoint {
    origins: &["https://example.sharepoint.com"],
};
const ID: &str = "example.sharepoint.com,11111111-1111-1111-1111-111111111111,22222222-2222-2222-2222-222222222222";
const ROOT: &str = "https://example.sharepoint.com/teams/Engineering";

struct Fixture {
    calls: VecDeque<(&'static str, Option<&'static str>, Result<Value>)>,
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

    fn get(&mut self, op: &str, args: &[(&str, &str)]) -> Result<Value> {
        let (expected, token, result) = self.calls.pop_front().unwrap();
        assert_eq!(op, expected);
        assert_eq!(args, token.map(|t| ("$skiptoken", t)).as_slice());
        result
    }
}

fn site() -> Value {
    json!({"id":ID,"displayName":"Engineering","webUrl":ROOT})
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

fn fixture<const N: usize>(
    calls: [(&'static str, Option<&'static str>, Result<Value>); N],
) -> Fixture {
    Fixture {
        calls: calls.into(),
        cancelled: false,
    }
}

#[test]
fn followed_sites_and_libraries_use_only_opaque_tokens() {
    let mut c = fixture([
        (
            "followed_sites",
            None,
            Ok(json!({
                "value": [],
                "@odata.nextLink": format!("{GRAPH}/v1.0/me/followedSites?%24select=id%2CdisplayName%2CwebUrl&$skiptoken=a%2Bb")
            })),
        ),
        ("followed_sites", Some("a+b"), Ok(json!({"value":[site()]}))),
        ("site", None, Ok(site())),
        (
            "libraries",
            None,
            Ok(json!({
                "value": [],
                "@odata.nextLink": format!("{GRAPH}/v1.0/sites/{ID}/drives?$skipToken=two&$select=name,driveType,webUrl")
            })),
        ),
        ("site", None, Ok(site())),
        (
            "libraries",
            Some("two"),
            Ok(json!({"value":[
                {"driveType":"documentLibrary","name":"Docs","webUrl":format!("{ROOT}/Shared%20Documents")},
                {"driveType":"documentLibrary","name":"More","webUrl":format!("{ROOT}/More")}
            ]})),
        ),
    ]);
    let empty = SP.discover(&mut c, None).unwrap();
    assert!(empty.items.is_empty());
    let choices = SP.discover(&mut c, empty.next.as_deref()).unwrap();
    assert_eq!(choices.items[0].id, ID);
    let first = SP.fetch(&mut c, ID, bounds(2), None).unwrap();
    assert!(matches!(SP.act(&first.items[0]), Action::Open(url) if url == ROOT));
    let last = SP
        .fetch(&mut c, ID, bounds(1), first.next.as_deref())
        .unwrap();
    assert_eq!(last.items.len(), 1);
    assert_eq!(SP.present(&last.items[0]).title, "Docs");
    assert!(
        matches!(SP.act(&last.items[0]), Action::Open(url) if url == format!("{ROOT}/Shared%20Documents"))
    );
    assert!(c.calls.is_empty());
}

#[test]
fn account_and_selected_site_must_match() {
    let other = SharePoint {
        origins: &["https://other.sharepoint.com"],
    };
    let mut c = fixture([("followed_sites", None, Ok(json!({"value":[site()]})))]);
    assert!(other.discover(&mut c, None).unwrap().items.is_empty());
    assert!(matches!(
        other.fetch(&mut c, ID, bounds(5), None),
        Err(Error::Denied)
    ));
    let mut wrong = site();
    wrong["id"] = json!(ID.replace('2', "3"));
    let mut c = fixture([("site", None, Ok(wrong))]);
    assert!(matches!(
        SP.fetch(&mut c, ID, bounds(5), None),
        Err(Error::Denied)
    ));
}

#[test]
fn no_foreign_or_redirect_actions() {
    let bad: Vec<_> = [
        "https://example.sharepoint.com.evil.invalid/teams/Engineering/Docs",
        "https://example.sharepoint.com@evil.invalid/teams/Engineering/Docs",
        "https://example.sharepoint.com/teams/Engineering2/Docs",
        "https://example.sharepoint.com/teams/Engineering/Docs?redirect=evil",
        "https://example.sharepoint.com/teams/Engineering/%2e%2e%2fDocs",
        "https://example.sharepoint.com/teams/Engineering/login",
        "https://example.sharepoint.com/teams/Engineering/_layouts/15/redirect.aspx",
    ]
    .into_iter()
    .map(|url| json!({"name":"Docs","webUrl":url,"driveType":"documentLibrary"}))
    .collect();
    let mut c = fixture([
        ("site", None, Ok(site())),
        ("libraries", None, Ok(json!({"value":bad}))),
    ]);
    assert_eq!(
        SP.fetch(&mut c, ID, bounds(50), None).unwrap().items.len(),
        1
    );
}

#[test]
fn rejects_changed_paging_contract() {
    let good = format!("{GRAPH}/v1.0/sites/{ID}/drives?$select=name,driveType,webUrl&$skiptoken=t");
    for bad in [
        good.replace(GRAPH, "https://evil.invalid"),
        good.replace(ID, "root"),
        good.replace("name,", ""),
        format!("{good}&$skiptoken=z"),
        format!("{good}&$expand=items"),
    ] {
        assert_eq!(continuation(Some(bad), LIBRARIES, ID), Err(Error::Invalid));
    }
}

#[test]
fn malformed_expired_throttled_offline_denied_and_cancelled() {
    for (response, expected) in [
        (
            Ok(json!({"value":[{"name":"missing site id"}]})),
            Error::Invalid,
        ),
        (Err(Error::Reconnect), Error::Reconnect),
        (Err(Error::Limited), Error::Limited),
        (Err(Error::Offline), Error::Offline),
        (Err(Error::Denied), Error::Denied),
    ] {
        let mut c = fixture([("followed_sites", None, response)]);
        assert_eq!(SP.discover(&mut c, None).err(), Some(expected));
    }
    let mut c = fixture([("site", None, Ok(site()))]);
    assert_eq!(
        SP.fetch(&mut c, ID, bounds(1), None).unwrap().items.len(),
        1
    );
    c.cancelled = true;
    assert_eq!(
        SP.fetch(&mut c, ID, bounds(3), Some("next")).err(),
        Some(Error::Cancelled)
    );
}
