use super::*;
use serde_json::json;
use std::collections::VecDeque;

const A: &str = "appAAAAAAAAAAAAAA";
const B: &str = "appBBBBBBBBBBBBBB";
const TABLE: &str = "tblTTTTTTTTTTTTTT";
const FIELD: &str = "fldFFFFFFFFFFFFFF";
const VIEW: &str = "viwVVVVVVVVVVVVVV";
const KEY: &str = "recRRRRRRRRRRRRRR";

type Step = (
    &'static str,
    Vec<(&'static str, &'static str)>,
    Result<Value>,
);

struct Fixture {
    steps: VecDeque<Step>,
    cancel_after_last: bool,
}

impl Fixture {
    fn new(steps: Vec<Step>) -> Self {
        Self {
            steps: steps.into(),
            cancel_after_last: false,
        }
    }
}

impl Client for Fixture {
    fn check(&self) -> Result<()> {
        if self.cancel_after_last && self.steps.is_empty() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    fn get(&mut self, op: &str, params: &[(&str, &str)]) -> Result<Value> {
        let (expected, args, result) = self.steps.pop_front().expect("unexpected request");
        assert_eq!(op, expected);
        assert_eq!(params, args.as_slice());
        result
    }
}

fn schema() -> Value {
    json!({"tables":[{"id":TABLE,"name":"Projects","primaryFieldId":FIELD,
        "views":[{"id":VIEW,"type":"grid"}]}]})
}

fn records(data: Value) -> Step {
    (
        "records",
        vec![("table", TABLE), ("fields[]", FIELD), ("pageSize", "2")],
        Ok(data),
    )
}

fn bounds() -> Bounds {
    Bounds {
        now: 0,
        remaining: 2,
    }
}

#[test]
fn accounts_bind_discovered_tables_and_only_display_primary_values() {
    for base in [A, B] {
        let mut c = Fixture::new(vec![
            (
                "bases",
                vec![],
                Ok(json!({"bases":[{"id":base,"name":"Office"}],"offset":"itr/a"})),
            ),
            ("tables", vec![("base", base)], Ok(schema())),
            ("bases", vec![("offset", "itr/a")], Ok(json!({"bases":[]}))),
            ("schema", vec![], Ok(schema())),
            records(json!({"records":[
                {"id":KEY,"fields":{(FIELD):"Plan","notes":"private"},"url":"https://evil.invalid"},
                {"id":KEY,"fields":{}}
            ],"offset":"itr/b"})),
            ("schema", vec![], Ok(schema())),
            (
                "records",
                vec![
                    ("table", TABLE),
                    ("fields[]", FIELD),
                    ("pageSize", "1"),
                    ("offset", "itr/b"),
                ],
                Ok(json!({"records":[]})),
            ),
        ]);
        let page = Airtable.discover(&mut c, None).unwrap();
        let choice = &page.items[0];
        assert_eq!(choice.id, format!("{base}:{TABLE}:{FIELD}"));
        assert_eq!(choice.label, "Office / Projects");
        assert_eq!(bound_base(&choice.id, "schema", &[]), Ok(base));
        assert!(
            Airtable
                .discover(&mut c, page.next.as_deref())
                .unwrap()
                .items
                .is_empty()
        );
        let page = Airtable.fetch(&mut c, &choice.id, bounds(), None).unwrap();
        assert_eq!(page.items.len(), 1);
        let row = &page.items[0];
        assert_eq!(Airtable.present(row).title, "Plan");
        assert_eq!(Airtable.present(row).detail, "Projects");
        assert!(matches!(Airtable.act(row), Action::Open(url)
            if url == format!("https://airtable.com/{base}/{TABLE}/{VIEW}/{KEY}")));
        let last = Airtable
            .fetch(
                &mut c,
                &choice.id,
                Bounds {
                    remaining: 1,
                    now: 0,
                },
                page.next.as_deref(),
            )
            .unwrap();
        assert!(last.items.is_empty() && last.next.is_none() && c.steps.is_empty());
    }
}

#[test]
fn reject_substitutions_and_stale_primary_before_reading_records() {
    let resource = format!("{A}:{TABLE}:{FIELD}");
    for args in [
        [("table", "tblXXXXXXXXXXXXXX"), ("fields[]", FIELD)],
        [("table", TABLE), ("fields[]", "fldXXXXXXXXXXXXXX")],
    ] {
        assert_eq!(bound_base(&resource, "records", &args), Err(Error::Denied));
    }
    let mut changed = schema();
    changed["tables"][0]["primaryFieldId"] = json!("fldXXXXXXXXXXXXXX");
    let mut c = Fixture::new(vec![("schema", vec![], Ok(changed))]);
    assert!(matches!(
        Airtable.fetch(&mut c, &resource, bounds(), None),
        Err(Error::Denied)
    ));
    assert!(matches!(
        Airtable.fetch(&mut c, "app../login:tbl:fld", bounds(), None),
        Err(Error::Invalid)
    ));
    assert!(
        Airtable
            .fetch(
                &mut c,
                &resource,
                Bounds {
                    now: 0,
                    remaining: 0
                },
                None
            )
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn malformed_pages_and_hostile_ids_fail_closed() {
    let resource = format!("{A}:{TABLE}:{FIELD}");
    for data in [
        json!({"records":{}}),
        json!({"records":[],"offset":"https://evil.invalid/next"}),
        json!({"records":[{"id":"rec../redirect","fields":{(FIELD):"Title"}}]}),
        json!({"records":[{"id":KEY,"fields":{(FIELD):{"url":"https://evil.invalid"}}}]}),
    ] {
        let mut c = Fixture::new(vec![("schema", vec![], Ok(schema())), records(data)]);
        assert!(matches!(
            Airtable.fetch(&mut c, &resource, bounds(), None),
            Err(Error::Invalid)
        ));
    }
    let mut hostile = schema();
    hostile["tables"][0]["views"][0]["id"] = json!("viw/login?next=x");
    let mut c = Fixture::new(vec![("schema", vec![], Ok(hostile))]);
    assert!(matches!(
        Airtable.fetch(&mut c, &resource, bounds(), None),
        Err(Error::Invalid)
    ));
}

#[test]
fn errors_and_cancellation_stop_pagination() {
    let resource = format!("{A}:{TABLE}:{FIELD}");
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Locked,
        Error::Denied,
    ] {
        let mut c = Fixture::new(vec![("schema", vec![], Err(error))]);
        assert_eq!(
            Airtable
                .fetch(&mut c, &resource, bounds(), Some("itr/b"))
                .err(),
            Some(error)
        );
    }
    let mut c = Fixture::new(vec![("schema", vec![], Ok(schema()))]);
    c.cancel_after_last = true;
    assert!(matches!(
        Airtable.fetch(&mut c, &resource, bounds(), None),
        Err(Error::Cancelled)
    ));
}
