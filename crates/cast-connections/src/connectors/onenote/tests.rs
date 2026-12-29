use super::*;
use serde_json::json;

const NEXT: &str = concat!(
    "https://graph.microsoft.com/v1.0/me/onenote/sections/1-abc!7/pages?",
    "%24skip=20&$select=title&",
    "$expand=parentNotebook($select=displayName),parentSection($select=id,displayName)"
);

struct Fixture {
    operation: &'static str,
    params: Vec<(&'static str, &'static str)>,
    response: Option<Result<Value>>,
    cancel_after_get: bool,
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(operation, self.operation);
        assert_eq!(params, self.params.as_slice());
        self.response.take().ok_or(Error::Invalid)?
    }

    fn check(&self) -> Result<()> {
        if self.cancel_after_get && self.response.is_none() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn fixture(operation: &'static str, data: Value) -> Fixture {
    Fixture {
        operation,
        params: vec![],
        response: Some(Ok(data)),
        cancel_after_get: false,
    }
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

fn page(book: &str, title: &str) -> Value {
    json!({
        "title": title,
        "parentNotebook": {"displayName": book},
        "parentSection": {"id": "1-abc!7", "displayName": "Plans"},
        "content": "private body",
        "links": {"oneNoteWebUrl": {"href": "https://evil.invalid/login"}}
    })
}

#[test]
fn picker_uses_notebook_and_section_and_only_resumes_by_offset() -> Result<()> {
    let adapter = connector();
    let def = adapter.definition();
    assert_eq!(def.scopes, &["Notes.Read"]);
    assert!(def.links.is_empty());
    assert_eq!(def.operations[0].path, "/v1.0/me/onenote/sections");
    assert_eq!(
        def.operations[1].path,
        "/v1.0/me/onenote/sections/{resource}/pages"
    );
    assert_eq!(def.operations[1].query[0], "$select=title");
    let mut first = fixture(
        "sections",
        json!({
            "value": [{
                "id": "1-abc!7", "displayName": "Plans",
                "parentNotebook": {"displayName": "Work"}
            }],
            "@odata.nextLink": "https://graph.microsoft.com/v1.0/me/onenote/sections?$select=id,displayName&$expand=parentNotebook($select=displayName)&$skip=1"
        }),
    );
    let choices = adapter.discover(&mut first, None)?;
    assert_eq!(choices.items[0].id, "1-abc!7");
    assert_eq!(choices.items[0].label, "Work / Plans");
    assert_eq!(choices.next.as_deref(), Some("1"));
    let mut last = fixture("sections", json!({"value":[]}));
    last.params.push(("$skip", "1"));
    let end = adapter.discover(&mut last, choices.next.as_deref())?;
    assert!(end.items.is_empty() && end.next.is_none());
    Ok(())
}

#[test]
fn account_scoped_titles_ignore_bodies_and_hostile_links() -> Result<()> {
    let adapter = connector();
    for (book, title) in [("Personal", "Trip"), ("Work", "Roadmap")] {
        let mut client = fixture(
            "pages",
            json!({"value":[page(book, title)], "@odata.nextLink": NEXT}),
        );
        let result = adapter.fetch(&mut client, "1-abc!7", bounds(50), None)?;
        let display = adapter.present(&result.items[0]);
        assert_eq!(display.title, title);
        assert_eq!(display.detail, format!("{book} / Plans"));
        assert!(matches!(adapter.act(&result.items[0]), Action::None));
        assert_eq!(result.next.as_deref(), Some("20"));

        let mut last = fixture(
            "pages",
            json!({"value":[page(book, ""), page(book, "Over budget")],
                "@odata.nextLink": NEXT.replace("skip=20", "skip=40")}),
        );
        last.params.push(("$skip", "20"));
        let end = adapter.fetch(&mut last, "1-abc!7", bounds(1), result.next.as_deref())?;
        assert_eq!(end.items.len(), 1);
        assert_eq!(adapter.present(&end.items[0]).title, "Untitled page");
        assert!(end.next.is_none());
    }
    Ok(())
}

#[test]
fn rejects_substituted_requests_and_untrusted_cursors() {
    for link in [
        NEXT.replace("graph.microsoft.com", "graph.microsoft.com.evil.invalid"),
        NEXT.replace("1-abc!7", "other"),
        NEXT.replace("title", "content"),
        NEXT.replace("$select=title&", ""),
        NEXT.replace("skip=20", "skip=-1"),
        NEXT.replace("skip=20", "skip=0"),
        format!("{NEXT}&$skip=30"),
        format!("{NEXT}&$filter=other"),
        format!("{NEXT}#fragment"),
    ] {
        let mut c = fixture("pages", json!({"value":[], "@odata.nextLink":link}));
        assert!(matches!(
            OneNote.fetch(&mut c, "1-abc!7", bounds(50), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn malformed_metadata_or_wrong_section_fails_closed() {
    let mut c = fixture("sections", json!({"value":[{"id":"../other"}]}));
    assert!(matches!(
        OneNote.discover(&mut c, None),
        Err(Error::Invalid)
    ));
    for data in [
        json!({"value":{}}),
        json!({"value":[{"title":"missing parents"}]}),
        json!({"value":[page("Book", "bad\nname")]}),
    ] {
        let mut c = fixture("pages", data);
        assert!(matches!(
            OneNote.fetch(&mut c, "1-abc!7", bounds(50), None),
            Err(Error::Invalid)
        ));
    }
    let mut c = fixture("pages", json!({"value":[page("Book", "Title")]}));
    assert!(matches!(
        OneNote.fetch(&mut c, "different", bounds(50), None),
        Err(Error::Invalid)
    ));
}

#[test]
fn invalid_inputs_and_exhausted_budget_do_not_request() -> Result<()> {
    let mut c = fixture("pages", json!({"value":[]}));
    for (id, cursor) in [("../other", None), ("safe", Some(NEXT))] {
        assert!(matches!(
            OneNote.fetch(&mut c, id, bounds(50), cursor),
            Err(Error::Invalid)
        ));
    }
    let empty = OneNote.fetch(&mut c, "safe", bounds(0), None)?;
    assert!(empty.items.is_empty() && empty.next.is_none());
    assert!(c.response.is_some());
    Ok(())
}

#[test]
fn propagates_failures_and_discards_cancelled_results() {
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
        Error::Locked,
    ] {
        let mut c = fixture("pages", Value::Null);
        c.response = Some(Err(error));
        assert_eq!(
            OneNote.fetch(&mut c, "1-abc!7", bounds(50), None).err(),
            Some(error)
        );
    }
    let mut c = fixture("pages", json!({"value":[page("Book", "Title")]}));
    c.cancel_after_get = true;
    assert!(matches!(
        OneNote.fetch(&mut c, "1-abc!7", bounds(50), None),
        Err(Error::Cancelled)
    ));
}
