use super::system::*;

#[test]
fn proc_handles_closing_parentheses_and_uses_real_tick_and_page_units() {
    let stat = "42 (weird ) demo) S 4 5 6 7 8 9 10 11 12 13 150 50 16 17 18 19 20 21 1200 23 512";
    let row = parse_stat(stat, 100, 4096, 22.).unwrap();
    assert_eq!(row.name, "weird ) demo");
    assert_eq!(row.id.start, "1200");
    assert_eq!(row.cpu, 20.);
    assert_eq!(row.rss_kib, 2048);
    assert!(parse_stat(&stat.replace("1200", "bad"), 100, 4096, 22.).is_none());
    assert!(parse_stat(&stat.replace("512", "-1"), 100, 4096, 22.).is_none());
    assert!(parse_stat("42 (bad) S", 100, 4096, 22.).is_none());
}
#[test]
fn proc_identity_is_exact_even_for_same_pid() {
    let stat = "42 (demo) S 4 5 6 7 8 9 10 11 12 13 150 50 16 17 18 19 20 21 1200 23 512";
    let mut id = parse_stat(stat, 100, 4096, 22.).unwrap().id;
    assert!(same_process(&id, stat));
    id.start = "1201".into();
    assert!(!same_process(&id, stat));
    id.start = "1200".into();
    id.pid = 43;
    assert!(!same_process(&id, stat));
    assert!(!same_process(&id, ""));
}
