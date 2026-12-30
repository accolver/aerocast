use super::{providers::Provider, transport::*, *};
use serde::Deserialize;
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::TcpListener,
    time::{Duration, Instant},
};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

pub(crate) type Secret = Zeroizing<String>;
pub(crate) struct Token {
    pub access: Secret,
    pub refresh: Option<Secret>,
    pub expires: Instant,
    pub scopes: Vec<String>,
}
pub(crate) struct Identity {
    pub subject: String,
    pub label: String,
}
fn endpoint(s: &str) -> Result<Url> {
    Url::parse(s).map_err(|_| Error::Invalid)
}

#[test]
fn callback_binds_origin_path_issuer_state_and_consumes_listener() {
    use std::net::TcpStream;
    let p = providers::provider("google").unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let host = listener.local_addr().unwrap();
    let redirect = endpoint(&format!("http://{host}/oauth/google")).unwrap();
    let good = format!("GET /oauth/google?code=abc&state=xyz HTTP/1.1\r\nHost: {host}\r\n\r\n");
    for bad in [
        good.replace("GET", "POST"),
        good.replace("google", "other"),
        good.replace("xyz", "bad"),
        good.replace("xyz", "xyz&iss=wrong"),
        good.replace("xyz", "xyz&state=xyz"),
        good.replace("abc", "abc&code=b"),
        good.replace("Host:", "Host: bad\r\nHost:"),
        good.replace("127.0.0.1", "localhost"),
    ] {
        assert!(callback(&bad, &redirect, &p.issuer, "xyz").is_err());
    }
    let mut browser = TcpStream::connect(host).unwrap();
    browser.write_all(good.as_bytes()).unwrap();
    assert_eq!(
        listen(listener, &redirect, &p, "xyz", &|| false)
            .unwrap()
            .as_str(),
        "abc"
    );
    let mut page = String::new();
    browser.read_to_string(&mut page).unwrap();
    assert!(page.contains("no-store") && !page.contains("abc"));
    assert!(TcpStream::connect(host).is_err());
}

#[test]
fn listen_handles_delayed_fragmented_loopback_request() {
    use std::net::TcpStream;
    let p = providers::provider("google").unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let host = listener.local_addr().unwrap();
    let redirect = endpoint(&format!("http://{host}/oauth/google")).unwrap();
    let client = std::thread::spawn(move || {
        let mut s = TcpStream::connect(host).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        s.write_all(b"GET /oauth/google?code=frag&state=xyz ").unwrap();
        std::thread::sleep(Duration::from_millis(30));
        s.write_all(format!("HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
            .unwrap();
    });
    let start = Instant::now();
    let code = listen(listener, &redirect, &p, "xyz", &|| false).unwrap();
    client.join().unwrap();
    assert_eq!(code.as_str(), "frag");
    assert!(start.elapsed() < Duration::from_secs(2));
}

fn callback(raw: &str, redirect: &Url, issuer: &str, state: &str) -> Result<Secret> {
    let mut lines = raw.split("\r\n");
    let target = lines
        .next()
        .and_then(|s| s.strip_prefix("GET "))
        .and_then(|s| s.strip_suffix(" HTTP/1.1"))
        .ok_or(Error::Invalid)?;
    let (path, query) = target.split_once('?').ok_or(Error::Invalid)?;
    if path != redirect.path() || target.contains(['#', ' ']) {
        return Err(Error::Invalid);
    }
    let mut host = None;
    for line in lines.take_while(|s| !s.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(Error::Invalid)?;
        if name.trim() != name
            || (name.eq_ignore_ascii_case("Host") && host.replace(value.trim()).is_some())
        {
            return Err(Error::Invalid);
        }
    }
    if host != Some(&redirect[url::Position::BeforeHost..url::Position::AfterPort]) {
        return Err(Error::Invalid);
    }
    let mut pairs = HashMap::new();
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if pairs.insert(key, value).is_some() {
            return Err(Error::Invalid);
        }
    }
    if !pairs.get("state").is_some_and(|s| s == state)
        || pairs.get("iss").is_some_and(|s| s != issuer)
        || pairs.contains_key("error")
    {
        return Err(Error::Denied);
    }
    pairs
        .remove("code")
        .filter(|s| !s.is_empty())
        .map(|s| Zeroizing::new(s.into_owned()))
        .ok_or(Error::Invalid)
}

fn listen(
    listener: TcpListener,
    redirect: &Url,
    p: &Provider,
    state: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<Secret> {
    listener.set_nonblocking(true).map_err(|_| Error::Offline)?;
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline && !cancelled() {
        let mut stream = match listener.accept() {
            Ok((s, peer)) if peer.ip().is_loopback() => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(40));
                continue;
            }
            _ => return Err(Error::Offline),
        };
        // On macOS/BSD, accepted sockets inherit O_NONBLOCK from the listener;
        // restore blocking mode so read/write timeouts work as intended.
        stream.set_nonblocking(false).map_err(|_| Error::Offline)?;
        let timeout = Some(Duration::from_millis(500));
        stream
            .set_read_timeout(timeout)
            .map_err(|_| Error::Offline)?;
        stream
            .set_write_timeout(timeout)
            .map_err(|_| Error::Offline)?;
        let mut raw = Zeroizing::new([0u8; 16384]);
        let mut used = 0;
        while used < raw.len() && !cancelled() && Instant::now() < deadline {
            let Ok(n) = stream.read(&mut raw[used..]) else {
                break;
            };
            if n == 0 {
                break;
            }
            used += n;
            if raw[..used].windows(4).any(|w| w == b"\r\n\r\n") {
                let code = callback(
                    std::str::from_utf8(&raw[..used]).map_err(|_| Error::Invalid)?,
                    redirect,
                    &p.issuer,
                    state,
                );
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nSign-in finished. You can close this tab and return to AeroCast.");
                if cancelled() || Instant::now() >= deadline {
                    return Err(Error::Cancelled);
                }
                return code;
            }
        }
    }
    Err(Error::Cancelled)
}

pub(crate) fn authorize(
    p: &Provider,
    d: Definition,
    http: &mut dyn Transport,
    cancelled: &dyn Fn() -> bool,
    open: &dyn Fn(&str) -> Result<()>,
) -> Result<(Token, Identity)> {
    let reg = p.registration()?;
    let client = reg.client_id;
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| Error::Offline)?;
    let addr = listener.local_addr().map_err(|_| Error::Offline)?;
    let redirect = endpoint(&format!("http://{addr}/oauth/{}", p.id))?;
    let pkce = cast_ext_host::generate_pkce().map_err(|_| Error::Invalid)?;
    let verifier = Zeroizing::new(pkce.code_verifier);
    let state = Zeroizing::new(pkce.state);
    let mut url = endpoint(&p.authorize)?;
    let scopes = [p.baseline, d.scopes].concat().join(" ");
    url.query_pairs_mut().extend_pairs([
        ("client_id", client),
        ("redirect_uri", redirect.as_str()),
        ("response_type", "code"),
        ("scope", &scopes),
        ("state", &state),
        ("code_challenge", &pkce.code_challenge),
        ("code_challenge_method", "S256"),
    ]);
    if p.id == "spotify" {
        url.query_pairs_mut().append_pair("show_dialog", "true");
    } else {
        url.query_pairs_mut().append_pair("prompt", "consent");
    }
    if p.id == "google" {
        url.query_pairs_mut().append_pair("access_type", "offline");
    }
    if cancelled() {
        return Err(Error::Cancelled);
    }
    open(url.as_str())?;
    let code = listen(listener, &redirect, p, &state, cancelled)?;
    let token = exchange(
        p,
        d,
        http,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", client),
            ("code", &code),
            ("redirect_uri", redirect.as_str()),
            ("code_verifier", &verifier),
        ],
        None,
    )?;
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let identity = identify(p, http, &token)?;
    Ok((token, identity))
}

pub(crate) fn identify(p: &Provider, http: &mut dyn Transport, t: &Token) -> Result<Identity> {
    let v = http.send(endpoint(p.identity)?, Request::Get(&t.access))?;
    let (subject, label) = match p.id {
        "google" if v["email_verified"] == true => ("sub", "email"),
        "microsoft" => ("id", "userPrincipalName"),
        "spotify" => ("account_id", "display_name"),
        _ => return Err(Error::Denied),
    };
    let field = |key: &str| {
        v[key]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 512)
            .map(str::to_owned)
            .ok_or(Error::Denied)
    };
    let subject = field(subject)?;
    let label = if p.id == "spotify" {
        field(label).unwrap_or_else(|_| subject.clone())
    } else {
        field(label)?
    };
    Ok(Identity { subject, label })
}

pub(crate) fn renew(
    p: &Provider,
    d: Definition,
    http: &mut dyn Transport,
    refresh: &str,
    scopes: &[String],
) -> Result<Token> {
    let reg = p.registration()?;
    exchange(
        p,
        d,
        http,
        &[
            ("client_id", reg.client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
        ],
        Some(scopes),
    )
}

#[derive(Deserialize, Zeroize)]
#[zeroize(drop)]
struct Response {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
    token_type: String,
    scope: Option<String>,
    aud: Option<String>,
}
fn exchange(
    p: &Provider,
    d: Definition,
    http: &mut dyn Transport,
    fields: &[(&str, &str)],
    previous: Option<&[String]>,
) -> Result<Token> {
    let reg = p.registration()?;
    let mut form = fields.to_vec();
    if let Some(secret) = reg.client_secret {
        form.push(("client_secret", secret));
    }
    let v = http.send(endpoint(&p.token)?, Request::Form(&form))?;
    let mut r: Response = serde_json::from_value(v).map_err(|_| Error::Invalid)?;
    let scopes = r
        .scope
        .as_ref()
        .map(|s| {
            s.split_ascii_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .or_else(|| previous.map(|s| s.to_vec()))
        .ok_or(Error::Denied)?;
    if !r.token_type.eq_ignore_ascii_case("bearer")
        || r.access_token.is_empty()
        || r.refresh_token.as_ref().is_some_and(String::is_empty)
        || (previous.is_none() && r.refresh_token.is_none())
        || !(31..=86400).contains(&r.expires_in)
        || r.aud
            .as_deref()
            .is_some_and(|a| a != p.audience && Some(a) != p.client)
        || !d.scopes.iter().all(|s| scopes.iter().any(|a| a == s))
    {
        return Err(Error::Denied);
    }
    Ok(Token {
        access: Zeroizing::new(std::mem::take(&mut r.access_token)),
        refresh: r.refresh_token.take().map(Zeroizing::new),
        expires: Instant::now() + Duration::from_secs(r.expires_in - 30),
        scopes,
    })
}
