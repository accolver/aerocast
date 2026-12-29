use super::*;
use serde_json::json;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbb";

struct Fixture {
    operation: &'static str,
    reply: Option<Result<Value>>,
    cancel_after_get: bool,
}

impl Fixture {
    fn new(operation: &'static str, reply: Result<Value>) -> Self {
        Self {
            operation,
            reply: Some(reply),
            cancel_after_get: false,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(operation, self.operation);
        match operation {
            "boards" => assert!(params.is_empty()),
            "cards" => assert_eq!(params, &[("limit", "1")]),
            _ => panic!("unexpected operation"),
        }
        self.reply.take().expect("unexpected additional request")
    }

    fn check(&self) -> Result<()> {
        if self.cancel_after_get && self.reply.is_none() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn one() -> Bounds {
    Bounds {
        now: 0,
        remaining: 1,
    }
}

#[test]
fn only_selected_board_titles_and_canonical_links() {
    let spec = Trello.definition();
    assert_eq!(spec.scopes, &["read:board:trello"]);
    assert_eq!(spec.operations[0].path, "/1/members/me/boards");
    assert_eq!(spec.operations[0].query, &["filter=open", "fields=name"]);
    assert_eq!(spec.operations[1].path, "/1/boards/{resource}/cards");
    assert_eq!(
        spec.operations[1].query,
        &["filter=open", "fields=name,idBoard,shortLink", "limit"]
    );
    for (id, title, key) in [(A, "Alpha", "abc123XY"), (B, "Beta", "Z9yx8765")] {
        let mut picker = Fixture::new("boards", Ok(json!([{"id":id,"name":title}])));
        let boards = Trello.discover(&mut picker, None).unwrap();
        assert_eq!(boards.items[0].label, title);
        assert_eq!(boards.items[0].id, id);
        assert!(boards.next.is_none());
        let mut cards = Fixture::new(
            "cards",
            Ok(json!([{
                "idBoard":id, "name":title, "shortLink":key,
                "url":"https://trello.com/login", "shortUrl":"https://evil.invalid/",
                "desc":"private", "next":"https://evil.invalid/page"
            }, {"name":"over budget"}])),
        );
        let page = Trello
            .fetch(&mut cards, &boards.items[0].id, one(), None)
            .unwrap();
        assert!(page.next.is_none());
        assert_eq!(page.items.len(), 1);
        let row = Trello.present(&page.items[0]);
        assert_eq!(row.title, title);
        assert_eq!(row.detail, "Trello card");
        assert!(
            matches!(Trello.act(&page.items[0]), Action::Open(u) if u == format!("https://trello.com/c/{key}"))
        );
    }
}

#[test]
fn malformed_or_cross_board_data_fails_closed() {
    for data in [json!({}), json!([{"id":"../me","name":"bad"}])] {
        let mut c = Fixture::new("boards", Ok(data));
        assert_eq!(Trello.discover(&mut c, None).err(), Some(Error::Invalid));
    }
    for data in [
        json!({"items":[]}),
        json!([{"idBoard":B,"name":"wrong","shortLink":"ABCD1234"}]),
        json!([{"idBoard":A,"name":" ","shortLink":"ABCD1234"}]),
        json!([{"idBoard":A,"name":"bad","shortLink":"../login"}]),
        json!([{"idBoard":A,"name":"bad","shortLink":"abcd?x=y"}]),
        json!([{"idBoard":A,"name":"bad","shortLink":"https://evil.invalid"}]),
    ] {
        let mut c = Fixture::new("cards", Ok(data));
        assert_eq!(
            Trello.fetch(&mut c, A, one(), None).err(),
            Some(Error::Invalid)
        );
    }
}

#[test]
fn empty_and_no_continuation_requests() {
    let mut picker = Fixture::new("boards", Ok(json!([])));
    assert!(Trello.discover(&mut picker, None).unwrap().items.is_empty());
    let mut cards = Fixture::new("cards", Ok(json!([])));
    let zero = Bounds {
        now: 0,
        remaining: 0,
    };
    assert!(
        Trello
            .fetch(&mut cards, A, zero, None)
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        Trello.fetch(&mut cards, A, one(), Some("page2")).err(),
        Some(Error::Invalid)
    );
    assert!(
        Trello
            .fetch(&mut cards, A, one(), None)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(cards.reply.is_none());
}

#[test]
fn propagates_failures_and_drops_cancelled_replies() {
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Locked,
    ] {
        let mut c = Fixture::new("cards", Err(error));
        assert_eq!(Trello.fetch(&mut c, A, one(), None).err(), Some(error));
    }
    let mut c = Fixture::new("cards", Ok(json!([])));
    c.cancel_after_get = true;
    assert_eq!(
        Trello.fetch(&mut c, A, one(), None).err(),
        Some(Error::Cancelled)
    );
}
