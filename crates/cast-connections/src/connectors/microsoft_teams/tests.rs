use super::*;
use serde_json::{Value, json};
use std::collections::VecDeque;

const A: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
const GROUP: &str = "11111111-1111-1111-1111-111111111111";
const OTHER: &str = "22222222-2222-2222-2222-222222222222";
const BOUNDS: Bounds = Bounds {
    now: 0,
    remaining: 50,
};

struct Fixture {
    replies: VecDeque<(&'static str, Option<&'static str>, Result<Value>)>,
    cancel_after: Option<usize>,
}

impl Client for Fixture {
    fn get(&mut self, op: &str, params: &[(&str, &str)]) -> Result<Value> {
        let (expected, token, reply) = self.replies.pop_front().expect("unexpected request");
        assert_eq!(op, expected);
        assert_eq!(params, token.map(|s| ("$skiptoken", s)).as_slice());
        reply
    }
    fn check(&self) -> Result<()> {
        if self.cancel_after == Some(self.replies.len()) {
            return Err(Error::Cancelled);
        }
        Ok(())
    }
}

fn fixture() -> Fixture {
    Fixture {
        replies: VecDeque::new(),
        cancel_after: None,
    }
}

fn team(tenant: &str, id: &str) -> Value {
    json!({"id":id,"tenantId":tenant,"displayName":"Design",
           "webUrl":"https://teams.microsoft.com/login?redirect=https://evil.invalid"})
}

fn channel(tenant: &str, kind: &str) -> Value {
    json!({"id":"19:abc-D_1@thread.tacv2","tenantId":tenant,"displayName":"Q & A",
           "membershipType":kind,"webUrl":"https://evil.invalid/channel"})
}

fn first(tenant: &str, group: &str) -> Fixture {
    let mut c = fixture();
    c.replies.push_back(("team", None, Ok(team(tenant, group))));
    c.replies.push_back((
        "primary_channel",
        None,
        Ok(json!({"id":"19:main@thread.tacv2"})),
    ));
    c
}

#[test]
fn discovery_is_tenant_bound_and_replays_only_the_token() {
    let adapter = Teams { tenant: A };
    let mut c = fixture();
    c.replies.push_back((
        "joined_teams",
        None,
        Ok(json!({
            "value":[team(A,GROUP),team(B,OTHER)],
            "@odata.nextLink":"https://graph.microsoft.com/v1.0/me/joinedTeams?%24skiptoken=a%2Bb"
        })),
    ));
    c.replies
        .push_back(("joined_teams", Some("a+b"), Ok(json!({"value":[]}))));
    let p = adapter.discover(&mut c, None).unwrap();
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[0].id, GROUP);
    assert_eq!(p.items[0].label, "Design");
    let end = adapter.discover(&mut c, p.next.as_deref()).unwrap();
    assert!(end.items.is_empty() && end.next.is_none() && c.replies.is_empty());
}

#[test]
fn two_accounts_build_scoped_links_and_ignore_remote_urls() {
    for (tenant, group, foreign) in [(A, GROUP, B), (B, OTHER, A)] {
        let adapter = Teams { tenant };
        let mut c = first(tenant, group);
        c.replies.push_back(("channels", None, Ok(json!({
            "value":[channel(foreign,"standard"),channel(tenant,"shared"),channel(tenant,"private")],
            "@odata.nextLink":format!("{GRAPH}/v1.0/teams/{group}/channels?$skiptoken=x&$select=id,displayName,tenantId,membershipType")
        }))));
        c.replies.push_back(("team", None, Ok(team(tenant, group))));
        c.replies.push_back((
            "channels",
            Some("x"),
            Ok(json!({"value":[channel(tenant,"standard")]})),
        ));
        let p = adapter.fetch(&mut c, group, BOUNDS, None).unwrap();
        assert_eq!(p.items.len(), 2);
        let target = format!("groupId={group}&tenantId={tenant}");
        assert!(
            matches!(adapter.act(&p.items[0]), Action::Open(s) if s == format!("{TEAMS}/l/team/19%3Amain%40thread.tacv2/conversations?{target}"))
        );
        let row = adapter.present(&p.items[1]);
        assert_eq!(
            (row.title.as_str(), row.detail.as_str()),
            ("Q & A", "Design")
        );
        let link = format!("{TEAMS}/l/channel/19%3Aabc-D_1%40thread.tacv2/Q%20%26%20A?{target}");
        assert!(
            matches!(adapter.act(&p.items[1]), Action::Open(s) if s == format!("{link}&ngc=true"))
        );
        let end = adapter
            .fetch(&mut c, group, BOUNDS, p.next.as_deref())
            .unwrap();
        assert_eq!(end.items.len(), 1);
        assert!(matches!(adapter.act(&end.items[0]), Action::Open(s) if s == link));
        assert!(end.next.is_none() && c.replies.is_empty());
    }
}

#[test]
fn rejects_mismatched_team_and_malformed_fields() {
    let adapter = Teams { tenant: A };
    for mut c in [first(B, GROUP), first(A, OTHER)] {
        assert!(matches!(
            adapter.fetch(&mut c, GROUP, BOUNDS, None),
            Err(Error::Denied)
        ));
    }
    for (key, value) in [
        ("id", "19:../login@thread.tacv2"),
        ("displayName", ".."),
        ("displayName", "%2fredirect"),
    ] {
        let mut c = first(A, GROUP);
        let mut bad = channel(A, "standard");
        bad[key] = json!(value);
        c.replies
            .push_back(("channels", None, Ok(json!({"value":[bad]}))));
        assert!(matches!(
            adapter.fetch(&mut c, GROUP, BOUNDS, None),
            Err(Error::Invalid)
        ));
    }
    let mut c = fixture();
    c.replies
        .push_back(("joined_teams", None, Ok(json!({"value":[{}]}))));
    assert!(matches!(
        adapter.discover(&mut c, None),
        Err(Error::Invalid)
    ));
}

#[test]
fn rejects_retargeted_or_expanded_continuations() {
    let valid = format!(
        "{GRAPH}/v1.0/teams/{GROUP}/channels?$select=id,displayName,tenantId,membershipType&$skiptoken=x"
    );
    for bad in [
        valid.replace(GROUP, OTHER),
        valid.replace(GRAPH, "https://evil.invalid"),
        valid.replace("displayName", "email"),
        format!("{valid}&$expand=messages"),
        format!("{valid}&$skiptoken=y"),
        format!("{valid}#login"),
    ] {
        assert_eq!(continuation(&bad, CHANNELS, GROUP), Err(Error::Invalid));
    }
}

#[test]
fn respects_budget_and_stops_on_errors_or_cancellation() {
    let adapter = Teams { tenant: A };
    let mut c = first(A, GROUP);
    let one = Bounds {
        remaining: 1,
        ..BOUNDS
    };
    assert_eq!(
        adapter.fetch(&mut c, GROUP, one, None).unwrap().items.len(),
        1
    );
    assert!(c.replies.is_empty());
    for error in [
        Error::Reconnect,
        Error::Denied,
        Error::Limited,
        Error::Offline,
    ] {
        let mut c = first(A, GROUP);
        c.replies.push_back(("channels", None, Err(error)));
        assert_eq!(
            adapter.fetch(&mut c, GROUP, BOUNDS, None).err(),
            Some(error)
        );
    }
    let mut c = first(A, GROUP);
    c.cancel_after = Some(1);
    assert!(matches!(
        adapter.fetch(&mut c, GROUP, BOUNDS, None),
        Err(Error::Cancelled)
    ));
    assert_eq!(c.replies.len(), 1);
}
