use super::*;
use serde_json::{Value, json};
use std::collections::VecDeque;

const A: &str = "11111111-1111-4111-8111-111111111111";
const B: &str = "22222222-2222-4222-8222-222222222222";

struct Fixture {
    operation: &'static str,
    replies: VecDeque<Result<Value>>,
    calls: usize,
    cancelled: bool,
}

impl Fixture {
    fn new(operation: &'static str, replies: impl IntoIterator<Item = Result<Value>>) -> Self {
        Self {
            operation,
            replies: replies.into_iter().collect(),
            calls: 0,
            cancelled: false,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, name: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(name, self.operation);
        if self.calls == 0 {
            assert!(params.is_empty());
        } else {
            assert_eq!(params, &[("page[cursor]", "more+/=")]);
        }
        self.calls += 1;
        self.replies.pop_front().expect("unexpected request")
    }

    fn check(&self) -> Result<()> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn run(project: &str, number: u64, branch: &str, end: &str) -> Value {
    json!({
        "references": {"project":{"id":project},"event":{"attributes":{"vcs":{
            "branch":branch, "commit":{"url":"https://evil.invalid/", "body":"private"}
        }}}},
        "attributes":{"number":number, "workflows":{"is_truncated":false,"items":[
            {"name":"build","outcome":"failed","ended_at":end,
             "url":"https://app.circleci.com/login?redirect=https://evil.invalid"},
            {"name":"deploy","outcome":"succeeded","ended_at":"2026-09-01T18:00:00Z"}
        ]}}
    })
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

#[test]
fn followed_projects_and_opaque_pagination() {
    let d = CircleCi.definition();
    assert_eq!(d.operations[0].path, "/api/v3/projects");
    assert!(d.operations[0].query.contains(&"filter[following]=true"));
    assert_eq!(d.operations[1].path, "/api/v3/runs");
    assert!(
        d.operations[1]
            .query
            .contains(&"filter[project_id]={resource}")
    );
    let mut c = Fixture::new(
        "projects",
        [
            Ok(json!({"data":[],"page":{"next":"more+/="}})),
            Ok(json!({"data":[{
            "id":A, "attributes":{"name":"api","is_followed":true},
            "references":{"org":{"attributes":{"name":"team"}}}
        }],"page":{"next":null}})),
        ],
    );
    let first = CircleCi.discover(&mut c, None).unwrap();
    assert!(first.items.is_empty());
    let second = CircleCi.discover(&mut c, first.next.as_deref()).unwrap();
    assert_eq!(second.items[0].id, A);
    assert_eq!(second.items[0].label, "team / api");
    assert!(second.next.is_none());
}

#[test]
fn newest_completion_per_branch_across_pages_and_no_remote_links() {
    for limit in [1, 2] {
        let mut c = Fixture::new(
            "runs",
            [
                Ok(json!({"data":[
                run(A, 9, "fix/api", "2026-08-01T11:00:00+02:00"),
                run(A, 8, "main", "2026-08-01T09:20:00Z")
            ],"page":{"next":"more+/="}})),
                Ok(
                    json!({"data":[run(A, 7, "fix/api", "2026-08-01T10:00:00Z")],
                "page":{"next":"outside-window"}}),
                ),
            ],
        );
        let page = CircleCi.fetch(&mut c, A, bounds(limit), None).unwrap();
        assert!(page.next.is_none());
        assert_eq!(page.items.len(), limit);
        let row = CircleCi.present(&page.items[0]);
        assert_eq!(row.title, "fix/api · build");
        assert!(row.detail.starts_with("Run #7 · Failed at "));
        assert!(matches!(CircleCi.act(&page.items[0]), Action::None));
        if limit == 2 {
            assert_eq!(page.items[1].branch, "main");
        }
    }
}

#[test]
fn separate_accounts_reject_cross_project_data() {
    let response = |id| Ok(json!({"data":[run(id, 1, "main", "2026-08-01T09:00:00Z")],"page":{}}));
    for id in [A, B] {
        let mut c = Fixture::new("runs", [response(id)]);
        assert_eq!(
            CircleCi
                .fetch(&mut c, id, bounds(1), None)
                .unwrap()
                .items
                .len(),
            1
        );
    }
    let mut c = Fixture::new("runs", [response(B)]);
    assert!(matches!(
        CircleCi.fetch(&mut c, A, bounds(1), None),
        Err(Error::Denied)
    ));
}

#[test]
fn empty_malformed_and_hostile_pages() {
    let mut c = Fixture::new("runs", [Ok(json!({"data":[],"page":{"next":null}}))]);
    for remaining in [0, 1] {
        assert!(
            CircleCi
                .fetch(&mut c, A, bounds(remaining), None)
                .unwrap()
                .items
                .is_empty()
        );
    }
    assert_eq!(c.calls, 1);
    for bad in [
        json!({"data":{},"page":{}}),
        json!({"data":[run(A, 1, "main", "bad")],"page":{}}),
        json!({"data":[],"page":{"next":"https://evil.invalid/page"}}),
    ] {
        let mut c = Fixture::new("runs", [Ok(bad)]);
        assert!(matches!(
            CircleCi.fetch(&mut c, A, bounds(1), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn broker_failures_never_return_partial_results() {
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
    ] {
        let mut c = Fixture::new(
            "runs",
            [
                Ok(
                    json!({"data":[run(A, 1, "main", "2026-08-01T09:00:00Z")],"page":{"next":"more+/="}}),
                ),
                Err(error),
            ],
        );
        assert_eq!(
            CircleCi.fetch(&mut c, A, bounds(1), None).err(),
            Some(error)
        );
    }
    let mut c = Fixture::new("runs", []);
    c.cancelled = true;
    assert_eq!(
        CircleCi.fetch(&mut c, A, bounds(1), None).err(),
        Some(Error::Cancelled)
    );
}
