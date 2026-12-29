use super::*;
use serde_json::{Value, json};
use std::collections::VecDeque;

type Step = (
    &'static str,
    &'static [(&'static str, &'static str)],
    Result<Value>,
);

struct Fixture {
    steps: VecDeque<Step>,
    cancel_after: Option<usize>,
}

impl Fixture {
    fn new(steps: Vec<Step>) -> Self {
        Self {
            steps: steps.into(),
            cancel_after: None,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        let (expected, args, reply) = self.steps.pop_front().expect("unexpected request");
        assert_eq!(operation, expected);
        assert_eq!(params, args);
        if let Some(left) = &mut self.cancel_after {
            *left -= 1;
        }
        reply
    }

    fn check(&self) -> Result<()> {
        if self.cancel_after == Some(0) {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

fn message(subject: &str) -> Value {
    json!({
        "id":"a1", "threadId":"https://evil.invalid/redirect", "internalDate":"1700000000000",
        "labelIds":["INBOX","UNREAD"], "snippet":"private",
        "payload":{"headers":[
            {"name":"fRoM","value":"A <a@example.invalid>"},
            {"name":"SUBJECT","value":subject},
            {"name":"Location","value":"https://mail.google.com/mail/u/0/#inbox/a1"}
        ],"body":{"data":"private"}}
    })
}

fn account(reply: Result<Value>) -> Fixture {
    Fixture::new(vec![
        (
            "messages",
            &[("maxResults", "50")],
            Ok(json!({"messages":[{"id":"a1"}]})),
        ),
        ("metadata", &[("message", "a1")], reply),
    ])
}

#[test]
fn discovery_and_empty_mailbox() {
    let mut c = Fixture::new(vec![
        (
            "labels",
            &[],
            Ok(json!({"labels":[{"id":"INBOX","name":"Inbox"}]})),
        ),
        ("messages", &[("maxResults", "50")], Ok(json!({}))),
    ]);
    let labels = Gmail.discover(&mut c, None).unwrap();
    assert_eq!(labels.items[0].label, "Inbox");
    assert_eq!(labels.items[0].id, "INBOX");
    assert!(labels.next.is_none());
    let page = Gmail.fetch(&mut c, "INBOX", bounds(100), None).unwrap();
    assert!(page.items.is_empty() && page.next.is_none());
    assert!(
        Gmail
            .fetch(&mut c, "INBOX", bounds(0), None)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(c.steps.is_empty());
}

#[test]
fn page_token_is_opaque_and_remaining_limits_metadata_reads() {
    let mut second = message("Second");
    second["id"] = json!("b2");
    second["labelIds"] = json!(["INBOX"]);
    second["payload"] = json!({});
    let mut c = Fixture::new(vec![
        (
            "messages",
            &[("maxResults", "2")],
            Ok(json!({
                "messages":[{"id":"a1"}],"nextPageToken":"p+/="
            })),
        ),
        ("metadata", &[("message", "a1")], Ok(message("First"))),
        (
            "messages",
            &[("maxResults", "1"), ("pageToken", "p+/=")],
            Ok(json!({"messages":[{"id":"b2"},{"id":"extra"}]})),
        ),
        ("metadata", &[("message", "b2")], Ok(second)),
    ]);
    let first = Gmail.fetch(&mut c, "INBOX", bounds(2), None).unwrap();
    let row = Gmail.present(&first.items[0]);
    assert_eq!(row.title, "First");
    assert!(row.detail.starts_with("Unread · "));
    assert!(row.detail.ends_with("A <a@example.invalid>"));
    assert!(!row.detail.contains("private"));
    let last = Gmail
        .fetch(&mut c, "INBOX", bounds(1), first.next.as_deref())
        .unwrap();
    assert_eq!(last.items.len(), 1);
    let row = Gmail.present(&last.items[0]);
    assert_eq!(row.title, "(No subject)");
    assert!(row.detail.starts_with("Read · "));
    assert!(last.next.is_none() && c.steps.is_empty());
}

#[test]
fn same_id_in_two_accounts_never_reuses_headers_or_opens_untrusted_links() {
    for subject in ["Personal", "https://mail.google.com/mail/u/0/#inbox/a1"] {
        let mut c = account(Ok(message(subject)));
        let page = Gmail.fetch(&mut c, "INBOX", bounds(50), None).unwrap();
        assert_eq!(Gmail.present(&page.items[0]).title, subject);
        assert!(matches!(Gmail.act(&page.items[0]), Action::None));
        assert!(c.steps.is_empty());
    }
}

#[test]
fn rejects_malformed_or_unbound_messages() {
    for (field, value) in [
        ("id", json!("b2")),
        ("labelIds", json!(["SENT"])),
        ("internalDate", json!("yesterday")),
        ("payload", json!({"headers":"bad"})),
    ] {
        let mut data = message("Test");
        data[field] = value;
        let mut c = account(Ok(data));
        assert!(matches!(
            Gmail.fetch(&mut c, "INBOX", bounds(50), None),
            Err(Error::Invalid)
        ));
    }
    let mut c = Fixture::new(vec![(
        "messages",
        &[("maxResults", "1")],
        Ok(json!({"messages":[{"id":"../login"}]})),
    )]);
    assert!(matches!(
        Gmail.fetch(&mut c, "INBOX", bounds(1), None),
        Err(Error::Invalid)
    ));
}

#[test]
fn stops_between_list_and_get_and_propagates_provider_errors() {
    let mut c = account(Ok(message("Never fetched")));
    c.cancel_after = Some(1);
    assert!(matches!(
        Gmail.fetch(&mut c, "INBOX", bounds(50), None),
        Err(Error::Cancelled)
    ));
    assert_eq!(c.steps.len(), 1);
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Locked,
    ] {
        let mut c = account(Err(error));
        assert_eq!(
            Gmail.fetch(&mut c, "INBOX", bounds(50), None).err(),
            Some(error)
        );
    }
}
