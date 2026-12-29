use super::*;
use serde_json::json;

struct Fixture {
    operation: &'static str,
    params: Vec<(&'static str, &'static str)>,
    response: Result<Value>,
    cancelled: bool,
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(operation, self.operation);
        assert_eq!(params, self.params.as_slice());
        self.response.clone()
    }

    fn check(&self) -> Result<()> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn fixture(operation: &'static str, response: Value) -> Fixture {
    Fixture {
        operation,
        params: vec![],
        response: Ok(response),
        cancelled: false,
    }
}

fn bounds(remaining: usize) -> Bounds {
    Bounds { now: 0, remaining }
}

fn due(title: &str) -> Value {
    json!({
        "title": title, "status": "inProgress",
        "dueDateTime": {"dateTime": "2028-02-29T00:00:00.0000000", "timeZone": "Tokyo Standard Time"},
        "body": {"content": "private"},
        "linkedResources": [{"webUrl": "https://evil.invalid/redirect"}]
    })
}

#[test]
fn discovery_only_requests_list_choices() -> Result<()> {
    let adapter = connector();
    let def = adapter.definition();
    assert_eq!(def.scopes, &["Tasks.Read"]);
    assert!(def.links.is_empty());
    assert_eq!(def.operations[0].query[0], "$select=id,displayName");
    assert_eq!(
        def.operations[1].path,
        "/v1.0/me/todo/lists/{resource}/tasks"
    );
    assert_eq!(
        def.operations[1].query[0],
        "$select=title,status,dueDateTime"
    );
    let mut c = fixture(
        "lists",
        json!({
            "value": [{"id":"abc=", "displayName":"Home"}],
            "@odata.nextLink":"https://graph.microsoft.com/v1.0/me/todo/lists?$select=id,displayName&$top=50&$skip=1"
        }),
    );
    let page = adapter.discover(&mut c, None)?;
    assert_eq!(page.items[0].label, "Home");
    assert_eq!(page.items[0].id, "abc=");
    c.params.push(("$skip", "1"));
    c.response = Ok(json!({"value":[]}));
    let last = adapter.discover(&mut c, page.next.as_deref())?;
    assert!(last.items.is_empty() && last.next.is_none());
    Ok(())
}

#[test]
fn filtered_pages_continue_and_keep_account_local_due_days() -> Result<()> {
    let adapter = connector();
    let mut first = fixture(
        "tasks",
        json!({
            "value": [{"status":"completed"}, {"status":"notStarted","dueDateTime":null}],
            "@odata.nextLink":"https://graph.microsoft.com/v1.0/me/todo/lists/shared/tasks?%24top=50&$select=title%2Cstatus%2CdueDateTime&$skiptoken=a%2Bb%3D"
        }),
    );
    let empty = adapter.fetch(&mut first, "shared", bounds(1), None)?;
    assert!(empty.items.is_empty());
    let mut second = fixture("tasks", json!({"value":[due("Other account")]}));
    let other = adapter.fetch(&mut second, "shared", bounds(1), None)?;
    first.params.push(("$skiptoken", "a+b="));
    first.response = Ok(json!({"value":[due("First account"), due("Beyond limit")]}));
    let page = adapter.fetch(&mut first, "shared", bounds(1), empty.next.as_deref())?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(adapter.present(&other.items[0]).title, "Other account");
    let row = adapter.present(&page.items[0]);
    assert_eq!(row.title, "First account");
    assert_eq!(row.detail, "Due 2028-02-29");
    assert!(matches!(adapter.act(&page.items[0]), Action::None));
    Ok(())
}

#[test]
fn reject_changed_continuation_requests() {
    let valid = "https://graph.microsoft.com/v1.0/me/todo/lists/a/tasks?$select=title,status,dueDateTime&$top=50&$skip=2";
    for link in [
        valid.replace("graph.microsoft.com", "graph.microsoft.com.evil.invalid"),
        valid.replace("/a/", "/b/"),
        valid.replace("title", "body"),
        valid.replace("$top=50&", ""),
        format!("{valid}&$skiptoken=x"),
        format!("{valid}#fragment"),
        format!("{valid}&$expand=attachments"),
    ] {
        let mut c = fixture("tasks", json!({"value":[], "@odata.nextLink":link}));
        assert!(matches!(
            MicrosoftToDo.fetch(&mut c, "a", bounds(50), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn malformed_data_and_client_failures() {
    let mut c = fixture(
        "lists",
        json!({"value":[{"id":"../other", "displayName":"Work"}]}),
    );
    assert!(matches!(
        MicrosoftToDo.discover(&mut c, None),
        Err(Error::Invalid)
    ));
    let mut bad = due("Invalid date");
    bad["dueDateTime"]["dateTime"] = json!("2027-02-29T00:00:00");
    for data in [json!({}), json!({"value":[bad]}), json!({"value":[42]})] {
        let mut c = fixture("tasks", data);
        assert!(matches!(
            MicrosoftToDo.fetch(&mut c, "a", bounds(50), None),
            Err(Error::Invalid)
        ));
    }
    let mut c = fixture("tasks", Value::Null);
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
    ] {
        c.response = Err(error);
        assert_eq!(
            MicrosoftToDo.fetch(&mut c, "a", bounds(50), None).err(),
            Some(error)
        );
    }
    assert!(MicrosoftToDo.fetch(&mut c, "a", bounds(0), None).is_ok());
    c.cancelled = true;
    assert_eq!(
        MicrosoftToDo
            .fetch(&mut c, "a", bounds(50), Some("$skip=2"))
            .err(),
        Some(Error::Cancelled)
    );
}
