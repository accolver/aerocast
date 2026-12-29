use super::*;
use serde_json::json;
use std::collections::VecDeque;

const PROJECT: Project = Project {
    org: "sample-org",
    id: "11111111-1111-4111-8111-111111111111",
};
const QUERY: &str = "22222222-2222-4222-8222-222222222222";
const A: &str = "33333333-3333-4333-8333-333333333333";
const B: &str = "44444444-4444-4444-8444-444444444444";
const REPO: &str = "55555555-5555-4555-8555-555555555555";
const AT: &str = "2026-01-01T00:00:00Z";
const WORK: Assigned = Assigned {
    project: PROJECT,
    query: QUERY,
};
const REVIEWS: Reviews = Reviews(PROJECT);

fn bounds() -> Bounds {
    Bounds {
        now: 0,
        remaining: 2,
    }
}

type Step = (
    &'static str,
    Vec<(&'static str, &'static str)>,
    Result<Value>,
);

#[derive(Default)]
struct Fixture {
    steps: VecDeque<Step>,
    cancel_when_empty: bool,
}

impl Client for Fixture {
    fn get(&mut self, name: &str, args: &[(&str, &str)]) -> Result<Value> {
        let (op, expected, response) = self.steps.pop_front().expect("unexpected request");
        assert_eq!(name, op);
        assert_eq!(args, expected.as_slice());
        response
    }
    fn check(&self) -> Result<()> {
        if self.cancel_when_empty && self.steps.is_empty() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn fixture(steps: impl IntoIterator<Item = Step>) -> Fixture {
    Fixture {
        steps: steps.into_iter().collect(),
        ..Fixture::default()
    }
}

fn verify() -> Step {
    (
        "verify_assignment",
        vec![("org", PROJECT.org), ("query", QUERY)],
        Ok(json!({"id":QUERY,"wiql":ASSIGNED})),
    )
}

fn assigned(rows: Value) -> Step {
    (
        "assigned",
        vec![("org", PROJECT.org), ("query", QUERY), ("$top", "2")],
        Ok(json!({"queryType":"flat","workItems":rows,"asOf":AT})),
    )
}

#[test]
fn saved_query_and_snapshot_only_expose_requested_summaries() {
    assert_eq!(connector().definition().scopes, &["vso.work"]);
    let mut client = fixture([
        (
            "assignment_source",
            vec![
                ("org", PROJECT.org),
                ("query", QUERY),
                ("project", PROJECT.id),
            ],
            Ok(json!({"id":QUERY,"wiql":ASSIGNED.to_lowercase()})),
        ),
        verify(),
        assigned(json!([{"id":7},{"id":4},{"id":9}])),
        (
            "summaries",
            vec![("org", PROJECT.org), ("ids", "7,4"), ("asOf", AT)],
            Ok(json!({"value":[
                {"id":4,"fields":{"System.Title":"Second","System.State":"New"}},
                {"id":7,"fields":{"System.Title":"First","System.State":"Active","System.Description":"private"},
                 "_links":{"html":{"href":"https://dev.azure.com/other/login"}}}
            ]})),
        ),
    ]);
    let project = WORK.discover(&mut client, None).unwrap().items.remove(0);
    assert_eq!(project.id, PROJECT.id);
    let page = WORK
        .fetch(&mut client, &project.id, bounds(), None)
        .unwrap();
    assert!(client.steps.is_empty() && page.next.is_none());
    assert_eq!(page.items.len(), 2);
    let row = WORK.present(&page.items[0]);
    assert_eq!(row.title, "First");
    assert_eq!(row.detail, "#7 · Active");
    assert!(
        matches!(WORK.act(&page.items[0]), Action::Open(url) if url == format!("{}/_workitems/edit/7",PROJECT.web()))
    );
}

#[test]
fn empty_changed_malformed_and_unselected_assignments() {
    let mut client = fixture([verify(), assigned(json!([]))]);
    assert!(
        WORK.fetch(&mut client, PROJECT.id, bounds(), None)
            .unwrap()
            .items
            .is_empty()
    );
    let mut changed = verify();
    changed.2 = Ok(json!({"id":QUERY,"wiql":"SELECT [System.Id] FROM WorkItems"}));
    assert_eq!(
        WORK.fetch(&mut fixture([changed]), PROJECT.id, bounds(), None)
            .err(),
        Some(Error::Denied)
    );
    for bad in [
        json!([{"id":"1,2"}]),
        json!([{"id":2},{"id":2}]),
        Value::Null,
    ] {
        assert_eq!(
            WORK.fetch(
                &mut fixture([verify(), assigned(bad)]),
                PROJECT.id,
                bounds(),
                None
            )
            .err(),
            Some(Error::Invalid)
        );
    }
    assert_eq!(
        WORK.fetch(&mut Fixture::default(), B, bounds(), None).err(),
        Some(Error::Denied)
    );
    let mut cancelled = fixture([verify(), assigned(json!([{"id":7}]))]);
    cancelled.cancel_when_empty = true;
    assert_eq!(
        WORK.fetch(&mut cancelled, PROJECT.id, bounds(), None).err(),
        Some(Error::Cancelled)
    );
}

fn requests(skip: &'static str, rows: Value) -> Step {
    (
        "requests",
        vec![
            ("org", PROJECT.org),
            ("project", PROJECT.id),
            ("$top", "2"),
            ("$skip", skip),
        ],
        Ok(json!({"value":rows})),
    )
}

fn pr(reviewer: &str, vote: i32) -> Value {
    json!({"pullRequestId":12,"title":"Fix layout","description":"private","status":"active",
        "repository":{"id":REPO,"name":"Client","project":{"id":PROJECT.id}},
        "reviewers":[{"id":reviewer,"vote":vote}],"url":"https://evil.invalid/login"})
}

#[test]
fn reviews_follow_account_and_advance_past_filtered_rows() {
    let spec = reviews().definition();
    assert_eq!(spec.scopes, &["vso.profile", "vso.code"]);
    assert!(
        spec.operations[1]
            .query
            .contains(&"searchCriteria.reviewerId={resource}")
    );
    for (me, other) in [(A, B), (B, A)] {
        let mut client = fixture([
            ("reviewer", vec![], Ok(json!({"id":me}))),
            requests("0", json!([pr(other, 0), pr(me, 10)])),
            requests("2", json!([pr(me, 0)])),
        ]);
        let selector = REVIEWS.discover(&mut client, None).unwrap().items.remove(0);
        assert_eq!(selector.id, me);
        let first = REVIEWS.fetch(&mut client, me, bounds(), None).unwrap();
        assert!(first.items.is_empty());
        assert_eq!(first.next.as_deref(), Some("2"));
        let last = REVIEWS
            .fetch(&mut client, me, bounds(), first.next.as_deref())
            .unwrap();
        assert!(client.steps.is_empty() && last.next.is_none());
        assert_eq!(REVIEWS.present(&last.items[0]).detail, "Client · PR #12");
        assert!(
            matches!(REVIEWS.act(&last.items[0]),Action::Open(url) if url == format!("{}/_git/{REPO}/pullrequest/12",PROJECT.web()))
        );
    }
}

#[test]
fn rejects_path_injection_and_other_projects() {
    let mut row = pr(A, 0);
    row["repository"]["id"] = json!("../login");
    let mut foreign = pr(A, 0);
    foreign["repository"]["project"]["id"] = json!(B);
    for bad in [row, foreign] {
        assert_eq!(
            REVIEWS
                .fetch(
                    &mut fixture([requests("0", json!([bad]))]),
                    A,
                    bounds(),
                    None
                )
                .err(),
            Some(Error::Denied)
        );
    }
    assert_eq!(
        REVIEWS
            .fetch(
                &mut Fixture::default(),
                A,
                bounds(),
                Some("https://evil.invalid")
            )
            .err(),
        Some(Error::Invalid)
    );
}

#[test]
fn failures_are_not_empty_pages_or_retried() {
    for error in [
        Error::Reconnect,
        Error::Denied,
        Error::Limited,
        Error::Offline,
        Error::Cancelled,
        Error::Locked,
    ] {
        let mut client = fixture([("reviewer", vec![], Err(error))]);
        assert_eq!(REVIEWS.discover(&mut client, None).err(), Some(error));
        let mut step = assigned(json!([]));
        step.2 = Err(error);
        assert_eq!(
            WORK.fetch(&mut fixture([verify(), step]), PROJECT.id, bounds(), None)
                .err(),
            Some(error)
        );
    }
}
