use super::*;
use serde_json::{Value, json};

struct Fixture {
    replies: std::vec::IntoIter<Result<Value>>,
    calls: Vec<(String, String)>,
    cancel_after: Option<usize>,
}

impl Fixture {
    fn new(replies: Vec<Result<Value>>) -> Self {
        Self {
            replies: replies.into_iter(),
            calls: vec![],
            cancel_after: None,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, name: &str, params: &[(&str, &str)]) -> Result<Value> {
        let arg = match (name, params) {
            ("projects", [("page", p)]) => *p,
            ("project", []) => "",
            ("merges" | "failures", [("per_page", n)]) => *n,
            _ => panic!("unexpected operation or arguments"),
        };
        self.calls.push((name.into(), arg.into()));
        self.replies.next().expect("unexpected request")
    }

    fn check(&self) -> Result<()> {
        if self.cancel_after == Some(self.calls.len()) {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn project() -> Value {
    json!({"id":7,"path_with_namespace":"team/sub/app"})
}

fn merges() -> Value {
    json!([{"project_id":7,"iid":3,"id":99,"title":"Fix parsing","state":"opened",
        "description":"not for display","web_url":"https://gitlab.com/team/sub/app/-/merge_requests/3"}])
}

fn failures() -> Value {
    json!([{"project_id":7,"id":42,"iid":2,"ref":"topic/update","status":"failed",
        "web_url":"https://gitlab.com/team/sub/app/-/pipelines/42"}])
}

fn fetch(c: &mut Fixture, remaining: usize) -> Result<Page<Record>> {
    GitLab.fetch(c, "7", Bounds { now: 0, remaining }, None)
}

#[test]
fn project_pages_are_local_and_bounded() {
    let projects: Vec<_> = (1..=50)
        .map(|i| json!({"id":i,"path_with_namespace":format!("team/p{i}")}))
        .collect();
    let mut c = Fixture::new(vec![Ok(json!(projects)), Ok(json!([]))]);
    let first = GitLab.discover(&mut c, None).unwrap();
    assert_eq!(first.items[0].id, "1");
    assert_eq!(first.items[0].label, "team/p1");
    let last = GitLab.discover(&mut c, first.next.as_deref()).unwrap();
    assert!(last.items.is_empty() && last.next.is_none());
    assert_eq!(
        c.calls,
        [
            ("projects".into(), "1".into()),
            ("projects".into(), "2".into())
        ]
    );
    for cursor in ["11", "0", "https://other.invalid/"] {
        assert!(matches!(
            GitLab.discover(&mut c, Some(cursor)),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn selected_project_activity_uses_local_mr_iid_and_global_pipeline_id() {
    let definition = GitLab.definition();
    assert_eq!(definition.scopes, &["read_api"]);
    assert!(definition.operations[0].query.contains(&"membership=true"));
    assert!(definition.operations[2].query.contains(&"state=opened"));
    assert!(definition.operations[3].query.contains(&"status=failed"));
    let mut c = Fixture::new(vec![Ok(project()), Ok(merges()), Ok(failures())]);
    let page = fetch(&mut c, 50).unwrap();
    assert_eq!(
        c.calls,
        [
            ("project".into(), "".into()),
            ("merges".into(), "25".into()),
            ("failures".into(), "25".into())
        ]
    );
    assert!(page.next.is_none());
    assert_eq!(page.items.len(), 2);
    assert_eq!(GitLab.present(&page.items[0]).title, "Fix parsing");
    assert_eq!(
        GitLab.present(&page.items[1]).detail,
        "team/sub/app · topic/update"
    );
    assert!(
        matches!(GitLab.act(&page.items[0]), Action::Open(url) if url == "https://gitlab.com/team/sub/app/-/merge_requests/3")
    );
    assert!(
        matches!(GitLab.act(&page.items[1]), Action::Open(url) if url == "https://gitlab.com/team/sub/app/-/pipelines/42")
    );
}

#[test]
fn empty_and_small_budgets() {
    let mut c = Fixture::new(vec![Ok(project()), Ok(json!([])), Ok(json!([]))]);
    assert!(fetch(&mut c, 0).unwrap().items.is_empty());
    assert!(c.calls.is_empty());
    assert!(fetch(&mut c, 50).unwrap().items.is_empty());
    let mut c = Fixture::new(vec![Ok(project()), Ok(merges())]);
    assert_eq!(fetch(&mut c, 1).unwrap().items.len(), 1);
    assert_eq!(c.calls[1].1, "1");
}

#[test]
fn other_account_and_hostile_destinations_are_rejected() {
    let mut a = Fixture::new(vec![Ok(json!([project()]))]);
    let mut b = Fixture::new(vec![Ok(
        json!([{"id":9,"path_with_namespace":"other/app"}]),
    )]);
    let selected = GitLab.discover(&mut a, None).unwrap().items.remove(0);
    let other = GitLab.discover(&mut b, None).unwrap().items.remove(0);
    assert_ne!(selected.id, other.id);
    let mut b = Fixture::new(vec![Ok(project())]);
    assert!(matches!(
        GitLab.fetch(
            &mut b,
            &other.id,
            Bounds {
                now: 0,
                remaining: 50
            },
            None
        ),
        Err(Error::Invalid)
    ));
    for link in [
        "https://gitlab.com@other.invalid/team/sub/app/-/merge_requests/3",
        "https://gitlab.com/users/sign_in?redirect_to=/team/sub/app/-/merge_requests/3",
        "https://gitlab.com/other/app/-/merge_requests/3",
        "https://gitlab.com/team/sub/app/-/merge_requests/99",
        "https://gitlab.com/team/sub/app/-/merge_requests/3#redirect",
    ] {
        let mut mr = merges();
        mr[0]["web_url"] = json!(link);
        let mut c = Fixture::new(vec![Ok(project()), Ok(mr)]);
        assert!(matches!(fetch(&mut c, 50), Err(Error::Invalid)));
    }
    let mut run = failures();
    run[0]["project_id"] = json!(9);
    let mut c = Fixture::new(vec![Ok(project()), Ok(json!([])), Ok(run)]);
    assert!(matches!(fetch(&mut c, 50), Err(Error::Invalid)));
}

#[test]
fn malformed_and_interrupted_reads_fail_closed() {
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
    ] {
        let mut c = Fixture::new(vec![Ok(project()), Ok(merges()), Err(error)]);
        assert_eq!(fetch(&mut c, 50).err(), Some(error));
    }
    let mut c = Fixture::new(vec![Ok(project()), Ok(merges())]);
    c.cancel_after = Some(2);
    assert!(matches!(fetch(&mut c, 50), Err(Error::Cancelled)));
    let mut c = Fixture::new(vec![Ok(project()), Ok(json!([{"iid":3}]))]);
    assert!(matches!(fetch(&mut c, 50), Err(Error::Invalid)));
    let mut c = Fixture::new(vec![Ok(
        json!({"id":7,"path_with_namespace":"team/../app"}),
    )]);
    assert!(matches!(fetch(&mut c, 50), Err(Error::Invalid)));
}
