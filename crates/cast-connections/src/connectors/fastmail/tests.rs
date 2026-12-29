use super::*;

struct Fixture {
    account: &'static str,
    mailbox: Option<&'static str>,
    reply: Result<Value>,
    session: Value,
    calls: Vec<Value>,
    cancel_after_session: bool,
    started: bool,
}

impl Fixture {
    fn new(account: &'static str, mailbox: Option<&'static str>, rows: Value) -> Self {
        let kind = if mailbox.is_some() {
            "Email"
        } else {
            "Mailbox"
        };
        let ids: Vec<_> = rows.as_array().unwrap().iter().map(|r| &r["id"]).collect();
        Self {
            account,
            mailbox,
            session: json!({
                "apiUrl": "https://api.fastmail.com/jmap/api/",
                "primaryAccounts": {(MAIL): account},
                "accounts": {(account): {"accountCapabilities": {(MAIL): {}}}},
                "capabilities": {(CORE): {"maxObjectsInGet": 2, "maxCallsInRequest": 8}}
            }),
            reply: Ok(json!({"methodResponses": [
                [format!("{kind}/query"), {"accountId": account, "position": 0, "ids": ids}, "q"],
                [format!("{kind}/get"), {"accountId": account, "list": rows}, "g"]
            ]})),
            calls: vec![],
            cancel_after_session: false,
            started: false,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, op: &str, params: &[(&str, &str)]) -> Result<Value> {
        if params.is_empty() {
            assert_eq!(
                op,
                if self.mailbox.is_some() {
                    "mail_session"
                } else {
                    "folder_session"
                }
            );
            self.started = true;
            return Ok(self.session.clone());
        }
        assert!(self.started);
        self.calls
            .push(jmap_request(self.account, self.mailbox, op, params)?);
        self.reply.clone()
    }

    fn check(&self) -> Result<()> {
        if self.started && self.cancel_after_session {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

#[test]
fn discovery_and_empty_mailbox() {
    let mut c = Fixture::new("a", None, json!([{"id":"work","name":"Work"}]));
    let folders = Fastmail.discover(&mut c, None).unwrap();
    assert_eq!(folders.items[0].label, "Work");
    assert_eq!(folders.items[0].id, "work");
    assert_eq!(c.calls[0]["methodCalls"][0][0], "Mailbox/query");
    assert_eq!(
        c.calls[0]["methodCalls"][1][1]["properties"],
        json!(["id", "name"])
    );
    let mut c = Fixture::new("a", Some("work"), json!([]));
    let empty = Fastmail.fetch(&mut c, "work", bounds(50), None).unwrap();
    assert!(empty.items.is_empty() && empty.next.is_none());
}

#[test]
fn selected_only_recent_headers_in_query_order() {
    let mut c = Fixture::new(
        "a",
        Some("work"),
        json!([
            {"id":"b","subject":null,"from":null},
            {"id":"a","subject":"https://evil.invalid/login","from":[{"name":"A","email":"a@example.invalid"}]}
        ]),
    );
    c.reply.as_mut().unwrap()["methodResponses"][0][1]["ids"] = json!(["a", "b"]);
    let first = Fastmail.fetch(&mut c, "work", bounds(3), None).unwrap();
    assert_eq!(first.next.as_deref(), Some("2"));
    assert_eq!(
        c.calls[0],
        json!({
            "using":[CORE,MAIL],
            "methodCalls":[
                ["Email/query",{"accountId":"a","position":0,"limit":2,"filter":{"inMailbox":"work"},
                    "sort":[{"property":"receivedAt","isAscending":false}]},"q"],
                ["Email/get",{"accountId":"a","properties":["id","subject","from"],
                    "#ids":{"resultOf":"q","name":"Email/query","path":"/ids"}},"g"]
            ]
        })
    );
    assert_eq!(
        Fastmail.present(&first.items[0]).detail,
        "A <a@example.invalid>"
    );
    assert!(matches!(Fastmail.act(&first.items[0]), Action::None));
    assert_eq!(Fastmail.present(&first.items[1]).title, "(No subject)");
    let mut c = Fixture::new("a", Some("work"), json!([{"id":"c","subject":"Last"}]));
    c.reply.as_mut().unwrap()["methodResponses"][0][1]["position"] = json!(2);
    let last = Fastmail
        .fetch(&mut c, "work", bounds(1), first.next.as_deref())
        .unwrap();
    assert_eq!(c.calls[0]["methodCalls"][0][1]["limit"], 1);
    assert_eq!(c.calls[0]["methodCalls"][0][1]["position"], 2);
    assert!(last.next.is_none());
}

#[test]
fn rejects_foreign_accounts_ids_and_api_urls() {
    let mut c = Fixture::new("a", Some("inbox"), json!([{"id":"one"}]));
    c.reply = Fixture::new("b", Some("inbox"), json!([{"id":"two"}])).reply;
    assert!(matches!(
        Fastmail.fetch(&mut c, "inbox", bounds(50), None),
        Err(Error::Invalid)
    ));
    let mut c = Fixture::new("b", Some("inbox"), json!([{"id":"two"}]));
    c.reply.as_mut().unwrap()["methodResponses"][0][1]["ids"] = json!(["foreign"]);
    assert!(matches!(
        Fastmail.fetch(&mut c, "inbox", bounds(50), None),
        Err(Error::Invalid)
    ));
    c.session["apiUrl"] = json!("https://api.fastmail.com.evil.invalid/jmap/api/");
    assert!(matches!(
        Fastmail.fetch(&mut c, "inbox", bounds(50), None),
        Err(Error::Denied)
    ));
    assert_eq!(c.calls.len(), 1);
}

#[test]
fn broker_errors_and_cancellation_stop_reads() {
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Locked,
    ] {
        let mut c = Fixture::new("a", Some("work"), json!([]));
        c.reply = Err(error);
        assert_eq!(
            Fastmail.fetch(&mut c, "work", bounds(50), None).err(),
            Some(error)
        );
    }
    let mut c = Fixture::new("a", Some("work"), json!([]));
    c.cancel_after_session = true;
    assert!(matches!(
        Fastmail.fetch(&mut c, "work", bounds(50), None),
        Err(Error::Cancelled)
    ));
    assert!(c.calls.is_empty());
}
