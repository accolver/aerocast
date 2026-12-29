use super::*;
use cast_platform::{KeychainBackend, KeychainError};
use cast_storage::KeyStateKind;
use serde_json::{Value, json};
use std::{cell::Cell, io::Write, net::TcpStream};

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
fn db() -> Store {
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
            Request::Form(fields) => {
                assert_eq!(url.host_str(), Some("oauth2.googleapis.com"));
                let fields: HashMap<_, _> = fields.iter().copied().collect();
                assert!(!fields.contains_key("client_secret"));
                if url.path() == "/revoke" {
                    self.revoked += 1;
                    return Ok(Value::Null);
                }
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
    let url = Url::parse(url).unwrap();
    assert_eq!(url.host_str(), Some("accounts.google.com"));
    let params: HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(params["scope"], format!("openid email {SCOPE}"));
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
