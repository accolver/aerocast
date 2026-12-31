use super::*;
use cast_platform::{KeychainBackend, KeychainError};
use cast_storage::KeyStateKind;
use serde_json::{Value, json};
use std::{cell::Cell, io::Write, net::TcpStream};

#[test]
fn reviewed_registry_only_and_separate_meet_view() {
    let mut ids = HashSet::new();
    for a in modules() {
        let d = a.spec();
        assert!(ids.insert(d.id));
        if d.id == "microsoft.sharepoint" && option_env!("AEROCAST_SHAREPOINT_ORIGIN").is_none() {
            assert_eq!(validate(d), Err(Error::Unsupported));
        } else {
            assert_eq!(validate(d), Ok(()), "{}", d.id);
        }
        let mut elevated = d;
        elevated.scopes = &["write"];
        assert!(validate(elevated).is_err());
    }
    assert_eq!(
        ids,
        HashSet::from([
            "google.calendar",
            "google.gmail",
            "google.drive",
            "google.tasks",
            "google.youtube",
            "microsoft.calendar",
            "microsoft.mail",
            "microsoft.teams",
            "microsoft.todo",
            "microsoft.onenote",
            "microsoft.onedrive",
            "microsoft.sharepoint",
            "spotify.playlists",
        ])
    );
    validate(connector_google_meet::connector().definition()).unwrap();
    assert!(meet_view(connector_gmail::connector().definition()).is_err());
    let expected = ids
        .into_iter()
        .filter(|id| enabled(id))
        .filter(|id| {
            *id != "microsoft.sharepoint" || option_env!("AEROCAST_SHAREPOINT_ORIGIN").is_some()
        })
        .collect::<HashSet<_>>();
    assert_eq!(
        registry()
            .unwrap()
            .iter()
            .map(|a| a.spec().id)
            .collect::<HashSet<_>>(),
        expected
    );
    let active = available();
    for id in expected {
        let issuer = id.split_once('.').unwrap().0;
        assert_eq!(
            active.iter().any(|d| d.id == id),
            provider(issuer).unwrap().registration().is_ok()
        );
    }
    assert!(!active.iter().any(|d| d.id == "google.meet"));
}

#[test]
fn meet_uses_selected_calendar_without_extra_consent_or_calendar_link_fields() {
    let calendar = connector_google_calendar::connector();
    let meet = connector_google_meet::connector();
    assert_eq!(meet.definition().scopes, calendar.definition().scopes);
    assert_eq!(
        meet_view(calendar.definition()).is_ok(),
        enabled("google.meet")
    );
    for adapter in [&calendar as &dyn Adapter, &meet] {
        let d = adapter.spec();
        let mut calls = 0;
        let mut wire = Scoped {
            spec: d,
            resource: Some("selected"),
            children: HashSet::new(),
            cancelled: &|| false,
            read: &mut |url| {
                calls += 1;
                assert_eq!(url.host_str(), Some("www.googleapis.com"));
                assert_eq!(url.path(), "/calendar/v3/calendars/selected/events");
                let fields = url.query_pairs().find(|(k, _)| k == "fields").unwrap().1;
                assert_eq!(fields.contains("hangoutLink"), d.id == "google.meet");
                assert_eq!(fields.contains("conferenceData"), d.id == "google.meet");
                Ok(json!({"items":[]}))
            },
        };
        adapter
            .records(
                &mut wire,
                "selected",
                Bounds {
                    now: 0,
                    remaining: 50,
                },
                None,
            )
            .unwrap();
        assert_eq!(calls, 1);
    }
}

#[test]
fn spotify_requires_immutable_subject_even_when_a_display_name_exists() {
    struct Profile(Value);
    impl Transport for Profile {
        fn send(&mut self, url: Url, request: Request<'_>) -> Result<Value> {
            assert_eq!(url.as_str(), "https://api.spotify.com/v1/me");
            assert!(matches!(request, Request::Get(_)));
            Ok(self.0.clone())
        }
    }
    let p = provider("spotify").unwrap();
    let token = Token {
        access: Zeroizing::new("synthetic".into()),
        refresh: None,
        expires: Instant::now() + Duration::from_secs(60),
        scopes: vec!["playlist-read-private".into()],
    };
    let mut profile = Profile(json!({"id":"mutable","display_name":"same"}));
    assert!(matches!(
        identify(&p, &mut profile, &token),
        Err(Error::Denied)
    ));
    profile.0["account_id"] = json!("stable");
    assert_eq!(
        identify(&p, &mut profile, &token).unwrap().subject,
        "stable"
    );
}

struct Key(bool);
impl KeychainBackend for Key {
    fn get_master_key(&self) -> std::result::Result<Option<Zeroizing<[u8; 32]>>, KeychainError> {
        if !self.0 {
            return Err(KeychainError::AccessDenied);
        }
        Ok(Some(Zeroizing::new([42; 32])))
    }
    fn store_master_key(&self, _: &Zeroizing<[u8; 32]>) -> std::result::Result<(), KeychainError> {
        Ok(())
    }
}
pub(super) fn db() -> Store {
    let mut db = Store::memory().unwrap();
    assert_eq!(
        db.unlock_with_keychain(&Key(true), 1),
        KeyStateKind::Unlocked
    );
    db
}
const SCOPE: &str = "https://www.googleapis.com/auth/gmail.metadata";
struct Mail;
impl Connector for Mail {
    type Record = String;
    fn definition(&self) -> Definition {
        Definition {
            id: "google.gmail",
            provider: "google",
            version: 1,
            title: "Mail",
            permission: "Read headers",
            scopes: &[SCOPE],
            links: &["https://mail.google.com"],
            operations: &[
                Operation {
                    name: "labels",
                    phase: Phase::Discover,
                    origin: "https://gmail.googleapis.com",
                    path: "/gmail/v1/users/me/labels",
                    query: &["fields=labels(id,name)"],
                },
                Operation {
                    name: "messages",
                    phase: Phase::Fetch,
                    origin: "https://gmail.googleapis.com",
                    path: "/gmail/v1/users/me/messages",
                    query: &[
                        "labelIds={resource}",
                        "fields=messages(id),nextPageToken",
                        "maxResults",
                        "pageToken",
                    ],
                },
                Operation {
                    name: "header",
                    phase: Phase::Fetch,
                    origin: "https://gmail.googleapis.com",
                    path: "/gmail/v1/users/me/messages/{message}",
                    query: &[
                        "format=metadata",
                        "metadataHeaders=From",
                        "metadataHeaders=Subject",
                        "fields=id,threadId,labelIds,internalDate,payload(headers)",
                    ],
                },
            ],
        }
    }
    fn discover(&self, c: &mut dyn Client, _: Option<&str>) -> Result<Page<Resource>> {
        c.get("labels", &[])?;
        Ok(Page {
            items: vec![Resource {
                id: "Selected & private".into(),
                label: "Inbox".into(),
            }],
            next: None,
        })
    }
    fn fetch(
        &self,
        c: &mut dyn Client,
        _: &str,
        _: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<String>> {
        let data = c.get("messages", &[("pageToken", cursor.unwrap_or(""))])?;
        Ok(Page {
            items: vec![data["title"].as_str().ok_or(Error::Invalid)?.into()],
            next: None,
        })
    }
    fn present(&self, r: &String) -> Display {
        Display {
            title: r.clone(),
            detail: "Unread".into(),
        }
    }
    fn act(&self, _: &String) -> Action {
        Action::Open("https://mail.google.com/mail/".into())
    }
}
struct Fake {
    subject: &'static str,
    scope: &'static str,
    reads: usize,
    renewals: usize,
    revoked: usize,
    failure: Option<Error>,
}
impl Default for Fake {
    fn default() -> Self {
        Self {
            subject: "one",
            scope: SCOPE,
            reads: 0,
            renewals: 0,
            revoked: 0,
            failure: None,
        }
    }
}
impl Transport for Fake {
    fn send(&mut self, url: Url, request: Request<'_>) -> Result<Value> {
        assert_eq!(url.scheme(), "https");
        match request {
            Request::InsertEvent(..) => panic!("Unexpected calendar write"),
            Request::Form(fields) => {
                assert_eq!(url.host_str(), Some("oauth2.googleapis.com"));
                let fields: HashMap<_, _> = fields.iter().copied().collect();
                if url.path() == "/revoke" {
                    assert!(!fields.contains_key("client_secret"));
                    self.revoked += 1;
                    return Ok(Value::Null);
                }
                assert_eq!(fields.get("client_secret"), Some(&"offline-public-secret"));
                if fields["grant_type"] == "refresh_token" {
                    self.renewals += 1;
                } else {
                    assert_eq!(fields["code"], "fake-code");
                    assert_eq!(fields["code_verifier"].len(), 43);
                }
                Ok(
                    json!({"access_token":"session-only","refresh_token":format!("rotated-{}",self.renewals),"token_type":"Bearer","scope":self.scope,"expires_in":3600}),
                )
            }
            Request::Get(bearer) => {
                assert_eq!(bearer, "session-only");
                if url.host_str() == Some("openidconnect.googleapis.com") {
                    return Ok(
                        json!({"sub":self.subject,"email_verified":true,"email":"same@example.invalid"}),
                    );
                }
                assert_eq!(url.host_str(), Some("gmail.googleapis.com"));
                if url.path().ends_with("/labels") {
                    return Ok(json!({}));
                }
                self.reads += 1;
                assert!(
                    url.query_pairs()
                        .any(|(k, v)| k == "labelIds" && v == "Selected & private")
                );
                if let Some(e) = self.failure.take() {
                    return Err(e);
                }
                Ok(json!({"title":"Synthetic header"}))
            }
        }
    }
}
fn browser(url: &str) -> Result<()> {
    callback(url, SCOPE)
}
fn callback(url: &str, scope: &str) -> Result<()> {
    let url = Url::parse(url).unwrap();
    assert_eq!(url.host_str(), Some("accounts.google.com"));
    let params: HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(params["code_challenge_method"], "S256");
    assert!(!params.contains_key("client_secret"));
    assert_eq!(params["scope"], format!("openid email {scope}"));
    let redirect = Url::parse(&params["redirect_uri"]).unwrap();
    let host = format!("127.0.0.1:{}", redirect.port().unwrap());
    let req = format!(
        "GET {}?code=fake-code&state={} HTTP/1.1\r\nHost: {host}\r\n\r\n",
        redirect.path(),
        params["state"]
    );
    let mut stream = TcpStream::connect(&host).unwrap();
    stream.write_all(req.as_bytes()).unwrap();
    Ok(())
}

#[test]
fn calendar_upgrade_limits_inserts_to_selected_writable_calendars() {
    struct CalendarApi {
        scopes: String,
        posts: Vec<(Url, Value)>,
    }
    impl Transport for CalendarApi {
        fn send(&mut self, url: Url, request: Request<'_>) -> Result<Value> {
            match request {
                Request::Form(_) => Ok(json!({"access_token":"test","refresh_token":"refresh",
                    "token_type":"Bearer","scope":self.scopes,"expires_in":3600})),
                Request::Get("test") if url.host_str() == Some("openidconnect.googleapis.com") => {
                    Ok(json!({"sub":"account","email_verified":true,"email":"work@example.org"}))
                }
                Request::Get("test") => {
                    assert_eq!(url.path(), "/calendar/v3/users/me/calendarList");
                    assert!(url.as_str().contains("accessRole"));
                    Ok(json!({"items":[
                        {"id":"team@example.org","summary":"Team","accessRole":"writer"},
                        {"id":"holidays","summary":"Holidays","accessRole":"reader"},
                        {"id":"personal","summary":"Personal","accessRole":"owner"}
                    ]}))
                }
                Request::InsertEvent("test", body) => {
                    self.posts.push((url, body.clone()));
                    Ok(json!({"id":"created"}))
                }
                _ => panic!("Unexpected calendar request"),
            }
        }
    }
    let mut db = db();
    let mut s = Session::default();
    let calendar = connector_google_calendar::connector();
    let read = calendar.definition();
    let write = calendar::write_spec(read).unwrap();
    let adapters: Vec<Box<dyn Adapter>> = vec![Box::new(calendar)];
    let mut api = CalendarApi {
        scopes: read.scopes.join(" "),
        posts: vec![],
    };
    let run = |s: &mut Session, db: &mut Store, api: &mut CalendarApi, cmd| {
        let scopes = api.scopes.clone();
        s.execute(
            db,
            Intent(cmd),
            &|| false,
            &|url| callback(url, &scopes),
            api,
            &adapters,
        )
    };
    for cmd in [Connect(read.id, None), Toggle(0), Save] {
        run(&mut s, &mut db, &mut api, cmd).unwrap();
    }
    let old = saved(&db).remove(0);
    assert!(!old.matches(&provider("google").unwrap(), write));
    let review = run(&mut s, &mut db, &mut api, ReviewWrite(old.id.clone())).unwrap();
    assert!(review[1].detail.contains("create, edit and delete"));
    api.scopes = write.scopes.join(" ");
    for cmd in [review[0].intent.0.clone(), Toggle(1), Save] {
        run(&mut s, &mut db, &mut api, cmd).unwrap();
    }
    let g = saved(&db).remove(0);
    assert!(g.matches(&provider("google").unwrap(), read));
    let targets: Vec<_> = g.destinations().collect();
    assert_eq!(targets.len(), 1);
    let key = targets[0].0.clone();
    assert!(targets[0].2.contains("Team"));
    let mut event = CalendarEvent {
        title: "Meeting".into(),
        date: jiff::civil::Date::constant(2026, 12, 31),
        start: Some("2026-12-31T23:45:00Z".parse().unwrap()),
        minutes: 30,
        attendees: vec!["a@example.org".into()],
        location: "Office".into(),
        notes: "Agenda".into(),
    };
    run(
        &mut s,
        &mut db,
        &mut api,
        Insert(key.clone(), event.clone()),
    )
    .unwrap();
    let (url, body) = &api.posts[0];
    assert_eq!(
        url.as_str(),
        "https://www.googleapis.com/calendar/v3/calendars/team@example.org/events?fields=id&sendUpdates=all"
    );
    assert_eq!(body["end"]["dateTime"], "2027-01-01T00:15:00Z");
    assert_eq!(body["attendees"][0]["email"], "a@example.org");
    event.start = None;
    event.attendees.clear();
    run(
        &mut s,
        &mut db,
        &mut api,
        Insert(key.clone(), event.clone()),
    )
    .unwrap();
    assert_eq!(api.posts[1].1["end"], json!({"date":"2027-01-01"}));
    for cmd in [Configure(g.id.clone()), Toggle(0), Save] {
        run(&mut s, &mut db, &mut api, cmd).unwrap();
    }
    assert!(matches!(
        run(&mut s, &mut db, &mut api, Insert(key, event)),
        Err(Error::Denied)
    ));
    assert_eq!(api.posts.len(), 2);
}
fn run(s: &mut Session, db: &mut Store, f: &mut Fake, cmd: Command) -> Result<Vec<Row>> {
    s.execute(db, Intent(cmd), &|| false, &browser, f, &[Box::new(Mail)])
}
fn saved(db: &Store) -> Vec<Grant> {
    serde_json::from_slice(&db.connection_vault().unwrap().unwrap()).unwrap()
}
fn setup(s: &mut Session, db: &mut Store, f: &mut Fake) {
    let rows = run(s, db, f, Connect("google.gmail", None)).unwrap();
    assert!(!rows.iter().any(|r| r.action == "Save"));
    run(s, db, f, Toggle(0)).unwrap();
    run(s, db, f, Save).unwrap();
}
#[test]
fn cached_record_actions_recheck_consent_and_do_not_fetch_or_copy_account_labels() {
    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    setup(&mut s, &mut db, &mut f);
    let id = saved(&db)[0].id.clone();
    run(&mut s, &mut db, &mut f, Read(id.clone())).unwrap();
    let rows = run(&mut s, &mut db, &mut f, Read(id.clone())).unwrap();
    let mail = rows.iter().find(|r| r.title == "Synthetic header").unwrap();
    let action = |name| {
        mail.alternatives
            .iter()
            .find(|(label, _)| *label == name)
            .unwrap()
            .1
            .0
            .clone()
    };
    let details = run(&mut s, &mut db, &mut f, action("View details")).unwrap();
    assert!(details.iter().any(|r| r.action == "Copy subject"));
    let copy = action("Copy message details");
    let Record(snapshot, op) = &copy else {
        panic!("expected a record")
    };
    assert_eq!(snapshot.copy_value(*op), Some("Unread"));
    run(&mut s, &mut db, &mut f, copy.clone()).unwrap();
    assert_eq!(f.reads, 1);
    run(&mut s, &mut db, &mut f, Confirm(id, true)).unwrap();
    for stale in [copy, action("View details"), mail.intent.0.clone()] {
        assert!(matches!(
            run(&mut s, &mut db, &mut f, stale),
            Err(Error::Denied)
        ));
    }
}

#[test]
fn invalid_destination_only_offers_clean_display_fields() {
    let row = records::connected(
        Mail.definition(),
        "private",
        1,
        "inbox",
        "account",
        Presented {
            display: Display {
                title: "A\nB".into(),
                detail: "Unread".into(),
            },
            action: Action::Open("https://evil.example/secret".into()),
            field: Some(("Copy sender", "a\u{202e}@example.org".into())),
        },
    );
    assert_eq!(row.action, "View details");
    assert_eq!(row.title, "AB");
    assert!(
        !row.alternatives
            .iter()
            .any(|(label, _)| *label == "Copy link")
    );
    let (_, sender) = row
        .alternatives
        .iter()
        .find(|(label, _)| *label == "Copy sender")
        .unwrap();
    let Record(snapshot, op) = &sender.0 else {
        panic!("expected a record")
    };
    assert_eq!(snapshot.copy_value(*op), Some("a@example.org"));
}

#[test]
fn two_subjects_denial_rotation_retry_and_disconnect() {
    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    setup(&mut s, &mut db, &mut f);
    let id = saved(&db)[0].id.clone();
    f.subject = "two";
    assert!(matches!(
        run(
            &mut s,
            &mut db,
            &mut f,
            Connect("google.gmail", Some(id.clone()))
        ),
        Err(Error::Denied)
    ));
    f.scope = "openid";
    assert!(matches!(
        run(&mut s, &mut db, &mut f, Connect("google.gmail", None)),
        Err(Error::Denied)
    ));
    assert_eq!(saved(&db).len(), 1);
    f.scope = SCOPE;
    setup(&mut s, &mut db, &mut f);
    assert_ne!(saved(&db)[0].account, saved(&db)[1].account);
    assert_eq!(f.reads, 0);
    f.subject = "one";
    let rows = run(&mut s, &mut db, &mut f, Read(id.clone())).unwrap();
    assert!(rows.iter().any(|r| r.title == "Synthetic header"));
    assert_eq!(saved(&db)[0].refresh, "rotated-1");
    let bytes = db.connection_vault().unwrap().unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("session-only"));
    assert!(!String::from_utf8_lossy(&bytes).contains("Synthetic header"));
    assert!(!String::from_utf8_lossy(&bytes).contains("offline-public-secret"));
    run(&mut s, &mut db, &mut f, Read(id.clone())).unwrap();
    assert_eq!(f.reads, 1);
    f.failure = Some(Error::Reconnect);
    run(&mut s, &mut db, &mut f, Refresh(id.clone())).unwrap();
    assert_eq!((f.renewals, f.reads), (2, 3));
    f.failure = Some(Error::Offline);
    let stale = run(&mut s, &mut db, &mut f, Refresh(id.clone())).unwrap();
    assert!(stale.iter().any(|r| r.title == "Synthetic header"));
    run(&mut s, &mut db, &mut f, Confirm(id.clone(), true)).unwrap();
    assert_eq!(f.revoked, 1);
    assert_eq!(saved(&db).len(), 1);
    assert!(s.cache.is_empty() && s.access.is_empty());
    assert!(run(&mut s, &mut db, &mut f, Read(id)).is_err());
}
#[test]
fn cancellation_scope_reduction_and_keychain_denial_fail_closed() {
    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    run(&mut s, &mut db, &mut f, Connect("google.gmail", None)).unwrap();
    run(&mut s, &mut db, &mut f, Cancel).unwrap();
    assert!(db.connection_vault().unwrap().is_none());
    setup(&mut s, &mut db, &mut f);
    let id = saved(&db)[0].id.clone();
    let lock = Cell::new(false);
    struct Interrupt<'a>(&'a mut Fake, &'a Cell<bool>);
    impl Transport for Interrupt<'_> {
        fn send(&mut self, url: Url, r: Request<'_>) -> Result<Value> {
            let result = self.0.send(url, r);
            self.1.set(true);
            result
        }
    }
    let reply = s.execute(
        &mut db,
        Intent(Read(id.clone())),
        &|| lock.get(),
        &browser,
        &mut Interrupt(&mut f, &lock),
        &[Box::new(Mail)],
    );
    assert!(matches!(reply, Err(Error::Cancelled)));
    assert_eq!(saved(&db)[0].refresh, "rotated-0");
    f.scope = "openid";
    assert!(matches!(
        run(&mut s, &mut db, &mut f, Read(id)),
        Err(Error::Denied)
    ));
    assert!(saved(&db)[0].reconnect);
    assert_eq!(f.reads, 0);
    db.lock_and_zeroize(KeyStateKind::Locked);
    assert!(db.connection_vault().is_err());
    assert_eq!(
        db.unlock_with_keychain(&Key(false), 2),
        KeyStateKind::AccessDenied
    );
    assert!(db.save_connection_vault(None, b"unsafe").is_err());
}
#[test]
fn operation_phase_origin_resource_and_link_policy() {
    let mut d = Mail.definition();
    validate(d).unwrap();
    assert!(destination(d, "https://mail.google.com.evil.invalid/").is_err());
    assert!(destination(d, "https://user@mail.google.com/").is_err());
    let mut c = Scoped {
        spec: d,
        resource: Some("only"),
        children: HashSet::new(),
        cancelled: &|| false,
        read: &mut |_| panic!("unexpected dispatch"),
    };
    for (op, k, v) in [
        ("labels", "x", ""),
        ("unknown", "x", ""),
        ("messages", "resource", "other"),
        ("messages", "q", "search"),
        ("messages", "maxResults", "100"),
        ("header", "message", "not-in-label"),
        ("messages", "pageToken", "https://elsewhere.invalid/"),
    ] {
        assert!(c.get(op, &[(k, v)]).is_err());
    }
    d.scopes = &["mail.readwrite"];
    assert!(validate(d).is_err());
}

#[test]
fn metadata_only_for_ids_from_selected_label() {
    let mut c = Scoped {
        spec: Mail.definition(),
        resource: Some("Chosen & label"),
        children: HashSet::new(),
        cancelled: &|| false,
        read: &mut |url| {
            if url.path().ends_with("/messages") {
                assert!(
                    url.query_pairs()
                        .any(|(k, v)| k == "labelIds" && v == "Chosen & label")
                );
                return Ok(json!({"messages":[{"id":"in-label"}]}));
            }
            assert!(url.path().ends_with("/messages/in-label"));
            assert!(
                url.query_pairs()
                    .any(|(k, v)| k == "format" && v == "metadata")
            );
            assert!(!url.as_str().contains("body"));
            Ok(json!({}))
        },
    };
    c.get("messages", &[]).unwrap();
    assert_eq!(
        c.get("header", &[("message", "another")]).unwrap_err(),
        Error::Denied
    );
    c.get("header", &[("message", "in-label")]).unwrap();
}

#[test]
fn stale_picker_cannot_resurrect_disconnected_grant() {
    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    setup(&mut s, &mut db, &mut f);
    let id = saved(&db)[0].id.clone();
    run(&mut s, &mut db, &mut f, Configure(id.clone())).unwrap();
    run(&mut Session::default(), &mut db, &mut f, Confirm(id, true)).unwrap();
    assert!(matches!(
        run(&mut s, &mut db, &mut f, Save),
        Err(Error::Cancelled)
    ));
    assert!(saved(&db).is_empty());
}

#[test]
fn rotation_follows_only_shared_credentials_and_local_disable_never_revokes() {
    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    setup(&mut s, &mut db, &mut f);
    let mut grants = saved(&db);
    let id = grants[0].id.clone();
    let mut other = grants[0].clone();
    other.id = "calendar-grant".into();
    other.feature = "google.calendar".into();
    grants.push(other);
    let previous = db.connection_vault().unwrap().unwrap();
    db.save_connection_vault(Some(&previous), &serde_json::to_vec(&grants).unwrap())
        .unwrap();
    run(&mut s, &mut db, &mut f, Read(id.clone())).unwrap();
    assert!(saved(&db).iter().all(|g| g.refresh == "rotated-1"));
    run(&mut s, &mut db, &mut f, Confirm(id, false)).unwrap();
    assert_eq!(f.revoked, 0);
    assert!(s.cache.is_empty());
    assert_eq!(saved(&db)[0].feature, "google.calendar");
}

#[test]
fn google_requires_desktop_secret_and_non_google_omits_it() {
    let mut half = provider("google").unwrap();
    half.client_secret = None;
    assert_eq!(half.registration().err(), Some(Error::Unsupported));
    half.client_secret = Some("   ");
    assert_eq!(half.registration().err(), Some(Error::Unsupported));

    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    setup(&mut s, &mut db, &mut f);
    let g = saved(&db).pop().unwrap();
    assert!(!g.matches(&half, Mail.definition()));

    let mut spotify = provider("spotify").unwrap();
    spotify.client = Some("spotify-public-id");
    assert!(spotify.registration().unwrap().client_secret.is_none());
    struct AssertNoSecret;
    impl Transport for AssertNoSecret {
        fn send(&mut self, url: Url, request: Request<'_>) -> Result<Value> {
            assert_eq!(url.as_str(), "https://accounts.spotify.com/api/token");
            let Request::Form(fields) = request else {
                panic!("expected form post");
            };
            assert!(!fields.iter().any(|(k, _)| *k == "client_secret"));
            Ok(json!({
                "access_token": "tok",
                "refresh_token": "ref",
                "token_type": "Bearer",
                "scope": "playlist-read-private",
                "expires_in": 3600
            }))
        }
    }
    let d = connector_spotify::connector().definition();
    let tok = renew(
        &spotify,
        d,
        &mut AssertNoSecret,
        "old-ref",
        &["playlist-read-private".into()],
    )
    .unwrap();
    assert_eq!(tok.access.as_str(), "tok");
}

#[test]
fn manage_lists_clean_connector_titles_without_add_account_prefix() {
    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    let rows = run(&mut s, &mut db, &mut f, Manage).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "Mail");
    assert!(!rows[0].title.starts_with("Add account"));
    assert_eq!(rows[0].action, "Set up");
    assert_eq!(rows[0].group.as_deref(), Some("Available"));
    assert_eq!(rows[0].icon, "brand-gmail");
}

#[test]
fn setup_and_manage_views_use_plain_language_sections_and_status() {
    let no_raw = |rows: &[Row]| {
        for r in rows {
            for text in [&r.title, &r.detail] {
                assert!(!text.contains("://"), "{text}");
                for id in ["google.", "microsoft.", "spotify."] {
                    assert!(!text.contains(id), "{text}");
                }
            }
        }
    };
    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    let consent = run(&mut s, &mut db, &mut f, Consent("google.gmail", None)).unwrap();
    no_raw(&consent);
    assert_eq!(consent[0].title, "Continue with Google");
    assert_eq!(
        consent[1].detail,
        "Your account email, Email senders, subjects and labels (no message bodies)"
    );

    let picker = run(&mut s, &mut db, &mut f, Connect("google.gmail", None)).unwrap();
    no_raw(&picker);
    let section = Some("Choose what Mail shows · same@example.invalid");
    let inbox = picker.iter().find(|r| r.title == "Inbox").unwrap();
    assert_eq!(inbox.group.as_deref(), section);
    assert_eq!(inbox.checked, Some(false));
    // Nothing selected yet: no Save anywhere, and Save re-renders the picker.
    assert!(picker.iter().all(|r| r.alternatives.is_empty()));
    assert_eq!(picker.last().unwrap().title, "Cancel setup");
    let again = run(&mut s, &mut db, &mut f, Save).unwrap();
    assert!(
        again
            .iter()
            .any(|r| r.title == "Inbox" && r.checked == Some(false))
    );

    let picked = run(&mut s, &mut db, &mut f, Toggle(0)).unwrap();
    let inbox = picked.iter().find(|r| r.title == "Inbox").unwrap();
    assert_eq!(inbox.checked, Some(true));
    assert_eq!(inbox.action, "Deselect");
    // Every picker row, including Setup rows, can save with ⌘↵.
    assert!(picked.iter().all(|r| {
        r.alternatives
            .first()
            .is_some_and(|(label, _)| *label == "Save")
    }));
    assert_eq!(picked.len(), picker.len(), "row positions stay stable");

    let manage = run(&mut s, &mut db, &mut f, Save).unwrap();
    no_raw(&manage);
    let mail = manage
        .iter()
        .find(|r| r.title == "Mail" && r.badge.is_some())
        .unwrap();
    assert_eq!(mail.badge.as_deref(), Some("Connected"));
    assert_eq!(mail.group.as_deref(), Some("same@example.invalid · Google"));
    assert_eq!(mail.action, "Open");
    assert_eq!(
        manage
            .iter()
            .filter(|r| r.title == "Disconnect account")
            .count(),
        1
    );
    // A connected tool is offered only as "another account", not as fresh setup.
    assert!(
        !manage
            .iter()
            .any(|r| r.group.as_deref() == Some("Available"))
    );
    let another = manage
        .iter()
        .find(|r| r.group.as_deref() == Some("Add another account"))
        .unwrap();
    assert_eq!(another.title, "Mail");
}

#[test]
fn manage_groups_by_account_and_disambiguates_same_email() {
    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    setup(&mut s, &mut db, &mut f);
    // Second Google account (different subject) that reports the same email.
    f.subject = "two";
    setup(&mut s, &mut db, &mut f);
    // A second, renamed grant on the first account for a tool missing from
    // this build must stay under the first account's heading.
    let mut grants = saved(&db);
    let mut orphan = grants[0].clone();
    orphan.id = "orphan".into();
    orphan.feature = "google.legacy".into();
    orphan.label = "renamed@example.invalid".into();
    grants.push(orphan);
    let previous = db.connection_vault().unwrap().unwrap();
    db.save_connection_vault(Some(&previous), &serde_json::to_vec(&grants).unwrap())
        .unwrap();

    let rows = run(&mut s, &mut db, &mut f, Manage).unwrap();
    let first = "same@example.invalid · Google";
    let second = "same@example.invalid · Google · account 2";
    let groups: Vec<_> = rows.iter().filter_map(|r| r.group.as_deref()).collect();
    // Each heading is contiguous so cast-core renders it once.
    let mut order: Vec<&str> = vec![];
    for g in &groups {
        if order.last() != Some(g) {
            assert!(!order.contains(g), "split section {g}");
            order.push(g);
        }
    }
    assert_eq!(order, vec![first, second, "Add another account"]);
    let disconnects: Vec<_> = rows
        .iter()
        .filter(|r| r.title == "Disconnect account")
        .map(|r| r.group.as_deref().unwrap())
        .collect();
    assert_eq!(disconnects, vec![first, second]);
    // The renamed orphan grant stays under an existing account heading.
    assert!(rows.iter().any(|r| r.title == "Turn off this tool"
        && matches!(r.group.as_deref(), Some(g) if g == first || g == second)));
    assert!(!rows.iter().any(|r| r.title.contains("google.legacy")));

    // Filtering to one tool keeps the account heading and account actions.
    let filtered = run(&mut s, &mut db, &mut f, Feature("google.gmail".into())).unwrap();
    assert_eq!(
        filtered
            .iter()
            .filter(|r| r.title == "Disconnect account")
            .count(),
        2
    );
    assert!(!filtered.iter().any(|r| r.title == "Turn off this tool"));
}

#[test]
fn unknown_scopes_never_render_raw() {
    assert_eq!(
        scope_label("https://example.invalid/auth/secret.write"),
        "Other read-only access"
    );
    assert_eq!(
        permission_summary(&[
            "openid",
            "email",
            "https://www.googleapis.com/auth/userinfo.email"
        ]),
        "Your account email"
    );
}

#[test]
fn stay_without_active_picker_fails_closed() {
    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    assert!(matches!(
        run(&mut s, &mut db, &mut f, Stay),
        Err(Error::Cancelled)
    ));
}

#[test]
fn consent_reopens_pending_picker_instead_of_restarting_oauth() {
    let (mut s, mut db, mut f) = (Session::default(), db(), Fake::default());
    run(&mut s, &mut db, &mut f, Connect("google.gmail", None)).unwrap();
    let reopened = run(&mut s, &mut db, &mut f, Consent("google.gmail", None)).unwrap();
    assert!(
        reopened
            .iter()
            .any(|r| r.title == "Inbox" && r.checked == Some(false))
    );
    assert!(!reopened.iter().any(|r| r.title == "Continue with Google"));
}
