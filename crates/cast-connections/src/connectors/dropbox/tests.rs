use super::*;

struct Fixture<'a> {
    folder: Option<&'a str>,
    expected: Option<&'a str>,
    operation: &'a str,
    body: Value,
    response: Result<Value>,
}

impl Client for Fixture<'_> {
    fn check(&self) -> Result<()> {
        if matches!(self.response, Err(Error::Cancelled)) {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(operation, self.operation);
        assert_eq!(
            rpc_body(operation, self.folder, params, self.expected)?,
            self.body
        );
        self.response.clone()
    }
}

fn bounds() -> Bounds {
    Bounds {
        now: 0,
        remaining: 2,
    }
}

fn listing(entries: Value, more: bool) -> Value {
    json!({"entries": entries, "cursor": "page+2==", "has_more": more})
}

fn files(folder: &str, response: Result<Value>) -> Fixture<'_> {
    Fixture {
        folder: Some(folder),
        expected: None,
        operation: "files",
        body: json!({"path": folder, "recursive": false, "limit": 2}),
        response,
    }
}

fn file(name: &str) -> Value {
    json!({
        ".tag": "file", "id": "id:test_file", "name": name,
        "server_modified": "2025-01-02T03:04:05Z",
        "preview_url": "https://www.dropbox.com/login?redirect=https://evil.invalid",
        "path_display": "/Private/hidden", "content_hash": "hidden"
    })
}

#[test]
fn discover_only_folders_across_pages() {
    let mut c = Fixture {
        folder: None,
        expected: None,
        operation: "folders",
        body: json!({"path":"","recursive":false,"limit":50}),
        response: Ok(listing(json!([file("private")]), true)),
    };
    let first = Dropbox.discover(&mut c, None).unwrap();
    assert!(first.items.is_empty());
    c.operation = "more_folders";
    c.expected = Some("page+2==");
    c.body = json!({"cursor":"page+2=="});
    c.response = Ok(listing(
        json!([
            {".tag":"folder","name":"Work","id":"id:work-1"},
            {".tag":"deleted","name":"old"}
        ]),
        false,
    ));
    let second = Dropbox.discover(&mut c, first.next.as_deref()).unwrap();
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].id, "id:work-1");
    assert_eq!(second.items[0].label, "Work");
    assert!(second.next.is_none());
}

#[test]
fn selected_folders_and_rows_stay_separate() {
    for (folder, title) in [("id:A", "one.txt"), ("id:B", "two.txt")] {
        let mut c = files(folder, Ok(listing(json!([file(title)]), true)));
        let first = Dropbox.fetch(&mut c, folder, bounds(), None).unwrap();
        let row = Dropbox.present(&first.items[0]);
        assert_eq!(row.title, title);
        assert_eq!(row.detail, "Modified 2025-01-02T03:04:05Z");
        assert!(matches!(Dropbox.act(&first.items[0]), Action::None));
        c.operation = "more_files";
        c.expected = Some("page+2==");
        c.body = json!({"cursor":"page+2=="});
        c.response = Ok(json!({
            "entries":[{".tag":"folder"},file("next"),file("excess")],
            "cursor":"third","has_more":true
        }));
        let second = Dropbox
            .fetch(
                &mut c,
                folder,
                Bounds {
                    remaining: 1,
                    ..bounds()
                },
                first.next.as_deref(),
            )
            .unwrap();
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].name, "next");
        assert!(second.next.is_none());
    }
}

#[test]
fn reject_cursor_substitution_and_unselected_paths() {
    for (folder, expected) in [
        (None, Some("a")),
        (Some("id:B"), Some("b")),
        (Some("id:A"), None),
    ] {
        assert_eq!(
            rpc_body("more_files", folder, &[("cursor", "a")], expected),
            Err(Error::Denied)
        );
    }
    for bad in ["", "/Other", "id:", "id:foo/Other", "ns:123"] {
        let mut c = files(bad, Err(Error::Offline));
        assert!(matches!(
            Dropbox.fetch(&mut c, bad, bounds(), None),
            Err(Error::Denied)
        ));
    }
}

#[test]
fn empty_malformed_and_failures() {
    let mut c = files("id:A", Ok(listing(json!([]), false)));
    let empty = Dropbox.fetch(&mut c, "id:A", bounds(), None).unwrap();
    assert!(empty.items.is_empty() && empty.next.is_none());
    for bad in [
        json!({}),
        json!({"entries":[],"has_more":true,"cursor":"https://evil.invalid"}),
        listing(json!([{".tag":"file","id":"id:A","name":"bad"}]), false),
        listing(json!([file("bad\nname")]), false),
    ] {
        c.response = Ok(bad);
        assert!(matches!(
            Dropbox.fetch(&mut c, "id:A", bounds(), None),
            Err(Error::Invalid)
        ));
    }
    for error in [
        Error::Denied,
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Cancelled,
    ] {
        c.response = Err(error);
        if error == Error::Cancelled {
            c.operation = "must not dispatch";
        }
        assert_eq!(
            Dropbox.fetch(&mut c, "id:A", bounds(), None).err(),
            Some(error)
        );
    }
}
