use super::*;
use serde_json::json;

struct Fixture {
    response: Result<Value>,
    calls: Vec<(String, Vec<(String, String)>)>,
    cancel_after_get: bool,
}

impl Fixture {
    fn new(data: Value) -> Self {
        Self {
            response: Ok(data),
            calls: vec![],
            cancel_after_get: false,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, op: &str, args: &[(&str, &str)]) -> Result<Value> {
        self.calls.push((
            op.into(),
            args.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
        ));
        self.response.clone()
    }

    fn check(&self) -> Result<()> {
        if self.cancel_after_get && !self.calls.is_empty() {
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
        "sender": {"emailAddress": {"name":"Sam", "address":"sam@example.invalid"}},
        "subject":subject, "isRead":false, "receivedDateTime":"2026-01-02T03:04:05Z",
        "bodyPreview":"private preview", "webLink":"https://outlook.office.com/mail/other-account/"
    })
}

#[test]
fn selected_folder_headers_only() {
    let d = connector().definition();
    assert_eq!(d.id, "microsoft.mail");
    assert_eq!(d.scopes, &["Mail.ReadBasic"]);
    assert!(d.links.is_empty());
    assert_eq!(d.operations.len(), 2);
    assert_eq!(d.operations[0].path, "/v1.0/me/mailFolders");
    assert_eq!(d.operations[0].query[0], "$select=id,displayName");
    assert_eq!(
        d.operations[1].path,
        "/v1.0/me/mailFolders/{resource}/messages"
    );
    assert_eq!(
        d.operations[1].query,
        &[
            "$select=sender,subject,receivedDateTime,isRead",
            "$orderby=receivedDateTime desc",
            "$top",
            "$skip",
            "$skiptoken"
        ]
    );
    let mut c = Fixture::new(json!({
        "value":[{"id":"AA==","displayName":"Inbox"}],
        "@odata.nextLink":"https://graph.microsoft.com/v1.0/me/mailFolders?%24top=50&$select=id%2CdisplayName&$skiptoken=A%2BB%3D"
    }));
    let adapter = connector();
    let p = adapter.discover(&mut c, None).unwrap();
    assert_eq!(p.items[0].label, "Inbox");
    assert_eq!(p.items[0].id, "AA==");
    assert_eq!(p.next.as_deref(), Some("$skiptoken=A+B="));
    c.response = Ok(json!({"value":[]}));
    let end = adapter.discover(&mut c, p.next.as_deref()).unwrap();
    assert!(end.items.is_empty() && end.next.is_none());
    assert_eq!(
        c.calls,
        vec![
            ("folders".into(), vec![]),
            ("folders".into(), vec![("$skiptoken".into(), "A+B=".into())])
        ]
    );
}

const NEXT: &str = "https://graph.microsoft.com/v1.0/me/mailFolders/AA==/messages?$select=sender,subject,receivedDateTime,isRead&$orderby=receivedDateTime%20desc&$top=2&$skip=19";

#[test]
fn opaque_skip_and_remaining_budget() {
    let adapter = connector();
    let mut c = Fixture::new(json!({"value":[message("Update")], "@odata.nextLink":NEXT}));
    let first = adapter.fetch(&mut c, "AA==", bounds(2), None).unwrap();
    assert_eq!(first.next.as_deref(), Some("$skip=19"));
    let row = adapter.present(&first.items[0]);
    assert_eq!(row.title, "Update");
    assert_eq!(
        row.detail,
        "Unread · 2026-01-02 03:04 UTC · Sam <sam@example.invalid>"
    );
    assert!(matches!(adapter.act(&first.items[0]), Action::None));
    let mut second = message("");
    second["isRead"] = json!(true);
    second["sender"] = Value::Null;
    second["webLink"] = json!("https://evil.invalid/redirect");
    c.response = Ok(json!({"value":[second, message("over budget")]}));
    let end = adapter
        .fetch(&mut c, "AA==", bounds(1), first.next.as_deref())
        .unwrap();
    assert_eq!(end.items.len(), 1);
    let row = adapter.present(&end.items[0]);
    assert_eq!(row.title, "(No subject)");
    assert!(row.detail.starts_with("Read ·"));
    assert!(matches!(adapter.act(&end.items[0]), Action::None));
    assert!(
        adapter
            .fetch(&mut c, "AA==", bounds(0), None)
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        c.calls,
        vec![
            ("messages".into(), vec![("$top".into(), "2".into())]),
            (
                "messages".into(),
                vec![("$top".into(), "1".into()), ("$skip".into(), "19".into())]
            )
        ]
    );
}

#[test]
fn same_folder_id_in_two_account_clients() {
    let adapter = connector();
    let mut work = Fixture::new(json!({"value":[message("Work")]}));
    let mut home = Fixture::new(json!({"value":[message("Home")]}));
    for (client, subject) in [(&mut work, "Work"), (&mut home, "Home")] {
        let p = adapter.fetch(client, "AA==", bounds(100), None).unwrap();
        assert_eq!(adapter.present(&p.items[0]).title, subject);
        assert_eq!(client.calls[0].1[0].1, "50");
    }
}

#[test]
fn rejects_changed_continuations() {
    for bad in [
        NEXT.replace("graph.microsoft.com", "graph.microsoft.com.evil.invalid"),
        NEXT.replace("/me/", "/users/other/"),
        NEXT.replace("AA==", "BB=="),
        NEXT.replace("subject", "body"),
        NEXT.replace("desc", "asc"),
        NEXT.replace("$top=2&", ""),
        NEXT.replace("$top=2", "$top=50"),
        NEXT.replace("$skip=19", "$skip=-1"),
        format!("{NEXT}&$skiptoken=other"),
        format!("{NEXT}&$select=body"),
        format!("{NEXT}#fragment"),
    ] {
        let mut c = Fixture::new(json!({"value":[], "@odata.nextLink":bad}));
        assert!(matches!(
            connector().fetch(&mut c, "AA==", bounds(2), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn malformed_and_empty() {
    let adapter = connector();
    let mut c = Fixture::new(json!({"value":[]}));
    assert!(
        adapter
            .fetch(&mut c, "AA==", bounds(50), None)
            .unwrap()
            .items
            .is_empty()
    );
    for invalid in [
        json!({}),
        json!({"value":{}}),
        json!({"value":[{"id":"../other","displayName":"Inbox"}]}),
    ] {
        c.response = Ok(invalid);
        assert!(matches!(
            adapter.discover(&mut c, None),
            Err(Error::Invalid)
        ));
    }
    for key in ["receivedDateTime", "isRead", "subject", "sender"] {
        let mut row = message("Bad");
        row[key] = json!(42);
        c.response = Ok(json!({"value":[row]}));
        assert!(matches!(
            adapter.fetch(&mut c, "AA==", bounds(1), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn broker_errors_and_cancellation_propagate() {
    let adapter = connector();
    let mut c = Fixture::new(json!({"value":[]}));
    c.cancel_after_get = true;
    assert!(matches!(
        adapter.fetch(&mut c, "AA==", bounds(1), None),
        Err(Error::Cancelled)
    ));
    c.cancel_after_get = false;
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Locked,
    ] {
        c.response = Err(error);
        assert_eq!(adapter.discover(&mut c, None).err(), Some(error));
        assert_eq!(
            adapter.fetch(&mut c, "AA==", bounds(1), None).err(),
            Some(error)
        );
    }
}
