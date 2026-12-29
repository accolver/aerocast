use super::*;
use serde_json::{Value, json};

struct Fixture {
    operation: &'static str,
    response: Option<Result<Value>>,
    cancelled: bool,
}

impl Fixture {
    fn new(operation: &'static str, data: Value) -> Self {
        Self {
            operation,
            response: Some(Ok(data)),
            cancelled: false,
        }
    }
}

impl Client for Fixture {
    fn get(&mut self, operation: &str, params: &[(&str, &str)]) -> Result<Value> {
        assert_eq!(operation, self.operation);
        assert!(params.is_empty());
        self.response.take().expect("unexpected extra request")
    }

    fn check(&self) -> Result<()> {
        if self.cancelled {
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
fn discover_only_readable_supported_objects() {
    assert_eq!(OPERATIONS[0].path, "/services/data/v68.0/sobjects");
    assert_eq!(
        OPERATIONS[1].path,
        "/services/data/v68.0/sobjects/{resource}"
    );
    assert_eq!(connector().definition().scopes, &["api"]);
    let mut c = Fixture::new(
        "objects",
        json!({"sobjects": [
            {"name":"Account", "retrieveable":true},
            {"name":"Opportunity", "retrieveable":false},
            {"name":"Contact", "retrieveable":true},
            {"name":"Account", "retrieveable":true}
        ]}),
    );
    let page = Salesforce.discover(&mut c, None).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, "Account");
    assert!(page.next.is_none());
    let mut malformed = Fixture::new("objects", json!({"sobjects":[{"name":"Account"}]}));
    assert!(matches!(
        Salesforce.discover(&mut malformed, None),
        Err(Error::Invalid)
    ));
}

#[test]
fn recent_names_are_scoped_bounded_and_inert() {
    for (resource, name) in [("Account", "North"), ("Opportunity", "South renewal")] {
        let mut c = Fixture::new(
            "recent",
            json!({
                "objectDescribe":{"name":resource},
                "recentItems":[
                    {"attributes":{"type":resource, "url":"https://evil.invalid/login"},
                     "Name":name, "Description":"private"},
                    {"attributes":{"type":resource}, "Name":"Over budget"}
                ],
                "nextRecordsUrl":"https://other.my.salesforce.com/redirect"
            }),
        );
        let page = Salesforce.fetch(&mut c, resource, bounds(1), None).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(Salesforce.present(&page.items[0]).title, name);
        assert!(matches!(Salesforce.act(&page.items[0]), Action::None));
        assert!(page.next.is_none());
    }
}

#[test]
fn empty_selection_budget_and_unexpected_pagination() {
    let mut c = Fixture::new(
        "recent",
        json!({
            "objectDescribe":{"name":"Account"}, "recentItems":[]
        }),
    );
    assert!(matches!(
        Salesforce.fetch(&mut c, "Contact", bounds(1), None),
        Err(Error::Denied)
    ));
    assert!(matches!(
        Salesforce.fetch(&mut c, "Account", bounds(1), Some("next")),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        Salesforce.discover(&mut c, Some("next")),
        Err(Error::Invalid)
    ));
    for n in [0, 50] {
        assert!(
            Salesforce
                .fetch(&mut c, "Account", bounds(n), None)
                .unwrap()
                .items
                .is_empty()
        );
    }
    assert!(c.response.is_none());
}

#[test]
fn malformed_or_cross_object_responses_fail_closed() {
    for data in [
        json!({"objectDescribe":{"name":"Opportunity"}, "recentItems":[]}),
        json!({"objectDescribe":{"name":"Account"}, "recentItems":null}),
        json!({"objectDescribe":{"name":"Account"}, "recentItems":[
            {"attributes":{"type":"Contact"}, "Name":"Wrong type"}
        ]}),
        json!({"objectDescribe":{"name":"Account"}, "recentItems":[
            {"attributes":{"type":"Account"}, "Name":"  "}
        ]}),
    ] {
        let mut c = Fixture::new("recent", data);
        assert!(matches!(
            Salesforce.fetch(&mut c, "Account", bounds(1), None),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn errors_propagate_without_retries() {
    for error in [
        Error::Reconnect,
        Error::Denied,
        Error::Limited,
        Error::Offline,
        Error::Cancelled,
    ] {
        let mut c = Fixture {
            operation: "recent",
            response: Some(Err(error)),
            cancelled: error == Error::Cancelled,
        };
        assert_eq!(
            Salesforce.fetch(&mut c, "Account", bounds(50), None).err(),
            Some(error)
        );
        assert_eq!(c.response.is_some(), c.cancelled);
    }
}

#[test]
fn origin_is_a_single_production_my_domain() {
    assert!(production_domain("https://north.my.salesforce.com"));
    for bad in [
        "",
        "https://login.salesforce.com",
        "http://north.my.salesforce.com",
        "https://north.my.salesforce.com.evil.invalid",
        "https://evil.invalid/@north.my.salesforce.com",
        "https://north.my.salesforce.com:443",
    ] {
        assert!(!production_domain(bad));
    }
}
