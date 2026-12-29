use super::*;

const SITE: &str = "demo.webex.com";
const ROOM: &str = "https://demo.webex.com/meet/test.user";
const CALL: &str = "https://demo.webex.com/demo/j.php?MTID=m0123456789abcdef0123456789abcdef";

fn event(account: &'static str, start_unix: i64, meeting_url: &'static str) -> Occurrence<'static> {
    Occurrence {
        account,
        start_unix,
        meeting_url,
    }
}

#[test]
fn picks_next_valid_meeting_per_account_without_assuming_order() {
    let events = [
        event("a", 150, ROOM),
        event("b", 100, ROOM),
        event("a", 99, ROOM),
        event("a", 101, "https://other.webex.com/meet/user"),
        event("a", 110, CALL),
    ];
    let next = next_meeting("a", SITE, 100, &events).unwrap();
    assert_eq!(next.start_unix, 110);
    assert_eq!(next.destination(), CALL);
    assert_eq!(
        next_meeting("b", SITE, 100, &events).unwrap().destination(),
        ROOM
    );
    assert!(next_meeting("c", SITE, 100, &events).is_none());
}

#[test]
fn empty_and_outside_window() {
    assert!(next_meeting("a", SITE, 0, &[]).is_none());
    let events = [event("a", 604_800, ROOM)];
    assert!(next_meeting("a", SITE, 0, &events).is_none());
    assert!(next_meeting("a", SITE, 1, &events).is_some());
}

#[test]
fn scheduled_instance_and_hostile_links() {
    assert!(valid_link(
        SITE,
        "https://demo.webex.com/demo/j.php?MTID=0123456789abcdef0123456789abcdef_I_123"
    ));
    for link in [
        "http://demo.webex.com/meet/user",
        "https://demo.webex.com@evil.example/meet/user",
        "https://demo.webex.com.evil.example/meet/user",
        "https://demo.webex.com/login",
        "https://demo.webex.com/meet/..",
        "https://demo.webex.com/meet/user%2Flogin",
        "https://demo.webex.com/meet/user?next=evil",
        "https://demo.webex.com/demo/j.php?MTID=",
        "https://demo.webex.com/../j.php?MTID=0123456789abcdef0123456789abcdef",
    ] {
        assert!(!valid_link(SITE, link));
    }
    assert!(!valid_link(SITE, &format!("{CALL}&redirect=evil")));
    assert!(!valid_link(SITE, &format!("{CALL}#fragment")));
    assert!(
        next_meeting(
            "a",
            "evil.example",
            0,
            &[event("a", 1, "https://evil.example/meet/x")]
        )
        .is_none()
    );
}
