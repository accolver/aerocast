use super::*;
use serde_json::json;

struct Fixture {
    op: &'static str,
    offset: &'static str,
    limit: &'static str,
    reply: Result<Value>,
    cancelled: bool,
}

impl Client for Fixture {
    fn get(&mut self, op: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(op, self.op);
        assert_eq!(params, &[("offset", self.offset), ("limit", self.limit)]);
        std::mem::replace(&mut self.reply, Err(Error::Invalid))
    }

    fn check(&self) -> Result<()> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn fixture(op: &'static str, value: Value) -> Fixture {
    Fixture {
        op,
        offset: "0",
        limit: "3",
        reply: Ok(value),
        cancelled: false,
    }
}

fn bounds() -> Bounds {
    Bounds {
        now: 1_735_689_600,
        remaining: 3,
    }
}

#[test]
fn selected_users_are_bound_to_both_operations() {
    let def = PagerDuty.definition();
    assert_eq!(
        def.scopes,
        &["users.read", "oncalls.read", "incidents.read"]
    );
    assert_eq!(
        def.operations[1].query,
        &["user_ids[]={resource}", "offset", "limit"]
    );
    assert_eq!(
        def.operations[2].query,
        &[
            "user_ids[]={resource}",
            "date_range=all",
            "statuses[]=triggered",
            "statuses[]=acknowledged",
            "offset",
            "limit"
        ]
    );
    let mut c = fixture(
        "users",
        json!({"users":[{"id":"PA","name":"Alex"}],"offset":0,"more":true}),
    );
    c.limit = "50";
    let first = PagerDuty.discover(&mut c, None).unwrap();
    assert_eq!(first.items[0].label, "Alex (PA)");
    assert_eq!(first.next.as_deref(), Some("1"));
    c.offset = "1";
    c.reply = Ok(json!({"users":[],"offset":1,"more":false}));
    let last = PagerDuty.discover(&mut c, first.next.as_deref()).unwrap();
    assert!(last.items.is_empty() && last.next.is_none());
}

fn oncall(start: Value, end: Value) -> Value {
    json!({
        "start":start,"end":end,"escalation_level":1,
        "user":{"id":"PA","summary":"Alex"},
        "escalation_policy":{"summary":"Checkout"},
        "html_url":"https://other.pagerduty.com/login"
    })
}

#[test]
fn current_shifts_only_then_active_assignments() {
    let now = json!("2025-01-01T00:00:00Z");
    let later = json!("2025-01-01T05:00:00Z");
    let mut c = fixture(
        "oncalls",
        json!({"offset":0,"more":true,"oncalls":[
            oncall(Value::Null,now.clone()),oncall(later.clone(),Value::Null),
            oncall(now,later)
        ]}),
    );
    let first = PagerDuty.fetch(&mut c, "PA", bounds(), None).unwrap();
    assert_eq!(first.items.len(), 1);
    assert!(
        PagerDuty
            .present(&first.items[0])
            .detail
            .contains("05:00:00")
    );
    assert!(matches!(PagerDuty.act(&first.items[0]), Action::None));
    assert_eq!(first.next.as_deref(), Some("oncalls:3"));

    c.offset = "3";
    c.limit = "2";
    c.reply = Ok(json!({"offset":3,"more":false,"oncalls":[oncall(Value::Null,Value::Null)]}));
    let second = PagerDuty
        .fetch(
            &mut c,
            "PA",
            Bounds {
                remaining: 2,
                ..bounds()
            },
            first.next.as_deref(),
        )
        .unwrap();
    assert!(
        PagerDuty
            .present(&second.items[0])
            .detail
            .contains("no end time")
    );
    assert_eq!(second.next.as_deref(), Some("incidents:0"));

    let mut c = fixture(
        "incidents",
        json!({"offset":0,"more":true,"incidents":[{
            "incident_number":42,"title":"Queue stalled","status":"acknowledged",
            "assignments":[{"assignee":{"id":"PA","summary":"Alex"}}],
            "body":{"details":"private"},"html_url":"https://evil.invalid/"
        }]}),
    );
    c.limit = "1";
    let last = PagerDuty
        .fetch(
            &mut c,
            "PA",
            Bounds {
                remaining: 1,
                ..bounds()
            },
            second.next.as_deref(),
        )
        .unwrap();
    let row = PagerDuty.present(&last.items[0]);
    assert_eq!(row.title, "#42 Queue stalled");
    assert_eq!(row.detail, "Acknowledged · Alex");
    assert!(matches!(PagerDuty.act(&last.items[0]), Action::None));
    assert!(last.next.is_none());
}

#[test]
fn empty_shifts_still_reach_incidents_and_accounts_stay_separate() {
    let mut empty = fixture("oncalls", json!({"offset":0,"more":false,"oncalls":[]}));
    let shifts = PagerDuty.fetch(&mut empty, "PB", bounds(), None).unwrap();
    assert!(shifts.items.is_empty());
    let response = json!({"offset":0,"more":false,"incidents":[{"status":"resolved"},{
        "incident_number":7,"title":"Errors","status":"triggered",
        "assignments":[{"assignee":{"id":"PB","summary":"Blair"}}]
    }]});
    let mut a = fixture("incidents", response.clone());
    let mut b = fixture("incidents", response);
    let cursor = shifts.next.as_deref();
    assert!(matches!(
        PagerDuty.fetch(&mut a, "PA", bounds(), cursor),
        Err(Error::Denied)
    ));
    let rows = PagerDuty.fetch(&mut b, "PB", bounds(), cursor).unwrap();
    assert_eq!(rows.items.len(), 1);
    assert_eq!(
        PagerDuty.present(&rows.items[0]).detail,
        "Triggered · Blair"
    );
}

#[test]
fn rejects_bad_pages_and_foreign_cursors() {
    for bad in [
        json!({"offset":0,"oncalls":[],"more":true}),
        json!({"offset":1,"oncalls":[],"more":false}),
        json!({"offset":0,"oncalls":[oncall(json!("invalid"),Value::Null)],"more":false}),
        json!({"offset":0,"oncalls":{},"more":false}),
    ] {
        let mut c = fixture("oncalls", bad);
        assert!(matches!(
            PagerDuty.fetch(&mut c, "PA", bounds(), None),
            Err(Error::Invalid)
        ));
    }
    let mut c = fixture("no request", Value::Null);
    for cursor in [
        "https://evil.invalid/",
        "users:0",
        "incidents:-1",
        "oncalls:500",
    ] {
        assert!(matches!(
            PagerDuty.fetch(&mut c, "PA", bounds(), Some(cursor)),
            Err(Error::Invalid)
        ));
    }
    assert!(
        PagerDuty
            .fetch(
                &mut c,
                "PA",
                Bounds {
                    remaining: 0,
                    ..bounds()
                },
                None
            )
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn broker_errors_propagate() {
    for error in [
        Error::Reconnect,
        Error::Limited,
        Error::Offline,
        Error::Denied,
    ] {
        let mut c = fixture("oncalls", Value::Null);
        c.reply = Err(error);
        assert_eq!(
            PagerDuty.fetch(&mut c, "PA", bounds(), None).err(),
            Some(error)
        );
    }
    let mut c = fixture("no request", Value::Null);
    c.cancelled = true;
    assert_eq!(
        PagerDuty.fetch(&mut c, "PA", bounds(), None).err(),
        Some(Error::Cancelled)
    );
}
