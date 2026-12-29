use super::*;
use serde_json::{Value, json};
use std::collections::VecDeque;

struct Fixture {
    replies: VecDeque<Result<Value>>,
    calls: Vec<(String, Vec<(String, String)>)>,
    cancel_after: usize,
}

impl Fixture {
    fn new(replies: impl IntoIterator<Item = Result<Value>>) -> Self {
        Self {
            replies: replies.into_iter().collect(),
            calls: vec![],
            cancel_after: usize::MAX,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, op: &str, params: &[(&str, &str)]) -> Result<Value> {
        self.calls.push((
            op.into(),
            params.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
        ));
        self.replies.pop_front().expect("unexpected request")
    }

    fn check(&self) -> Result<()> {
        if self.calls.len() >= self.cancel_after {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn bounds(remaining: usize) -> Bounds {
    Bounds {
        now: 1_735_689_600,
        remaining,
    }
}

#[test]
fn discovery_only_reads_list_names_and_forwards_tokens() {
    let mut c = Fixture::new([
        Ok(json!({"items":[{"id":"a","title":"Home"}],"nextPageToken":"a+/="})),
        Ok(json!({})),
    ]);
    let first = GoogleTasks.discover(&mut c, None).unwrap();
    assert_eq!(first.items[0].id, "a");
    assert_eq!(first.items[0].label, "Home");
    let last = GoogleTasks.discover(&mut c, first.next.as_deref()).unwrap();
    assert!(last.items.is_empty() && last.next.is_none());
    assert_eq!(
        c.calls[1],
        (
            "lists".into(),
            vec![
                ("maxResults".into(), "50".into()),
                ("pageToken".into(), "a+/=".into())
            ]
        )
    );
}

#[test]
fn filtered_page_continues_to_deadlines_and_calendar_dates() {
    let mut c = Fixture::new([
        Ok(json!({"items":[
            {"status":"completed","due":"2024-01-03T00:00:00Z"},
            {"status":"needsAction"},
            {"status":"needsAction","hidden":true,"due":"2024-02-01T00:00:00Z"}
        ],"nextPageToken":"p2"})),
        Ok(json!({"items":[
            {"title":"Later","status":"needsAction","due":"2026-01-01T00:00:00Z"},
            {"title":"Earlier","status":"needsAction","due":"2026-01-02T00:00:00Z",
             "deadline":{"date":{"year":2024,"month":2,"day":29}},
             "webViewLink":"https://evil.invalid/","notes":"private"}
        ]})),
        Ok(json!({"id":"a","title":"Home"})),
    ]);
    let first = GoogleTasks.fetch(&mut c, "a", bounds(3), None).unwrap();
    assert!(first.items.is_empty());
    let next = GoogleTasks
        .fetch(&mut c, "a", bounds(3), first.next.as_deref())
        .unwrap();
    assert_eq!(
        c.calls[1],
        (
            "tasks".into(),
            vec![
                ("maxResults".into(), "3".into()),
                ("pageToken".into(), "p2".into())
            ]
        )
    );
    assert_eq!(c.calls[2], ("list".into(), vec![]));
    assert_eq!(
        GoogleTasks.present(&next.items[0]).detail,
        "Home · Overdue 2024-02-29"
    );
    assert_eq!(
        GoogleTasks.present(&next.items[1]).detail,
        "Home · Scheduled 2026-01-01"
    );
    assert!(matches!(GoogleTasks.act(&next.items[0]), Action::None));
}

#[test]
fn same_list_id_in_two_accounts_uses_current_client() {
    for name in ["Personal", "Work"] {
        let mut c = Fixture::new([
            Ok(json!({"items":[{"status":"needsAction","due":"2022-01-01T00:00:00Z"}]})),
            Ok(json!({"id":"same","title":name})),
        ]);
        let rows = GoogleTasks.fetch(&mut c, "same", bounds(1), None).unwrap();
        assert_eq!(rows.items[0].list, name);
        assert_eq!(rows.items[0].timing, "Past scheduled date");
    }
}

#[test]
fn invalid_dates_tokens_and_mismatched_lists_fail_closed() {
    for data in [
        json!({"items":[{"status":"needsAction","due":"bad"}]}),
        json!({"items":[{"status":"needsAction","deadline":{"date":{"year":2025,"month":2,"day":29}}}]}),
        json!({"nextPageToken":"https://evil.invalid/"}),
        json!({"items":[{"status":"needsAction","due":"2025-02-01T00:00:00Z"}]}),
    ] {
        let mut c = Fixture::new([Ok(data), Ok(json!({"id":"other","title":"Other"}))]);
        assert!(matches!(
            GoogleTasks.fetch(&mut c, "a", bounds(1), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn errors_and_cancellation_stop_reads() {
    for err in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
    ] {
        let mut c = Fixture::new([Err(err)]);
        assert_eq!(
            GoogleTasks.fetch(&mut c, "a", bounds(1), None).err(),
            Some(err)
        );
    }
    let mut c = Fixture::new([Ok(
        json!({"items":[{"status":"needsAction","due":"2024-04-01T00:00:00Z"}]}),
    )]);
    assert!(
        GoogleTasks
            .fetch(&mut c, "a", bounds(0), None)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(c.calls.is_empty());
    c.cancel_after = 1;
    assert!(matches!(
        GoogleTasks.fetch(&mut c, "a", bounds(1), None),
        Err(Error::Cancelled)
    ));
}
