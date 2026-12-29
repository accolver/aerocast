use super::*;

#[test]
fn same_ticket_number_stays_in_selected_workspace() {
    for (workspace, input, host) in [
        ("North-1", "#0042", "north-1.zendesk.com"),
        ("south", "42", "south.zendesk.com"),
    ] {
        let Ok((row, Action::Open(url))) = shortcut(workspace, input) else {
            panic!("expected a ticket shortcut");
        };
        assert_eq!(row.title, "Zendesk ticket #42");
        assert_eq!(
            row.detail,
            format!("Open in app · {host} · Browser account")
        );
        assert_eq!(url, format!("https://{host}/agent/tickets/42"));
    }
}

#[test]
fn rejects_non_tenant_hosts() {
    for workspace in [
        "",
        "-north",
        "north-",
        "north.evil",
        "north@evil",
        "north:443",
        "https://north.zendesk.com",
        "north/login",
        "north\\evil",
        "north%2eevil",
        "XN--bcher-kva",
        "nörth",
        &"a".repeat(64),
    ] {
        assert!(matches!(shortcut(workspace, "42"), Err(Error::Invalid)));
    }
}

#[test]
fn ticket_field_cannot_change_route_or_account() {
    for ticket in [
        "",
        "#",
        "0",
        "#000",
        "+1",
        "-1",
        "##42",
        "４２",
        "42\n",
        "18446744073709551616",
        "../login",
        "42?next=evil",
        "42#fragment",
        "https://south.zendesk.com/agent/tickets/42",
    ] {
        assert!(matches!(shortcut("north", ticket), Err(Error::Invalid)));
    }
}
