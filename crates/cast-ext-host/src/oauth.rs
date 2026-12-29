//! RFC 7636 OAuth 2.0 PKCE helper, pure-Rust RFC 6234 SHA-256, loopback callback server,
//! and encrypted token storage delegation via `HostBridge`.

use crate::host::HostBridge;
use cast_plugin_api::PluginId;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use url::Url;

/// Default timeout for interactive browser OAuth loopback callbacks.
pub const DEFAULT_OAUTH_TIMEOUT: Duration = Duration::from_secs(120);

/// Maximum HTTP request header bytes accepted on the loopback callback listener.
const MAX_CALLBACK_REQUEST_BYTES: usize = 16 * 1024;

#[derive(Debug, Error)]
pub enum OAuthError {
    #[error("CSPRNG failure: {0}")]
    Rng(String),
    #[error("I/O error on OAuth loopback listener: {0}")]
    Io(#[from] std::io::Error),
    #[error("OAuth authorization timed out")]
    Timeout,
    #[error("OAuth callback state mismatch")]
    StateMismatch,
    #[error("OAuth provider returned error '{code}': {description}")]
    ProviderError { code: String, description: String },
    #[error("OAuth callback missing authorization code")]
    MissingCode,
    #[error("invalid OAuth callback request: {0}")]
    InvalidCallback(String),
    #[error("OAuth token storage error: {0}")]
    Storage(String),
}

/// RFC 7636 PKCE verifier, S256 challenge, and anti-CSRF `state` nonce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkceChallenge {
    pub code_verifier: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthCallbackResult {
    pub authorization_code: String,
    pub state: String,
}

// ============================================================================
// Pure-Rust RFC 6234 SHA-256 (zero external crates, `#![forbid(unsafe_code)]`)
// ============================================================================

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Computes the standard RFC 6234 SHA-256 digest of `data`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut digest = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

/// RFC 4648 base64url encoder without padding (`=`).
pub fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
    }
    out
}

/// Computes RFC 7636 S256 `code_challenge` from a `code_verifier`.
pub fn compute_s256_challenge(verifier: &str) -> String {
    base64url_encode(&sha256(verifier.as_bytes()))
}

/// Generates a fresh RFC 7636 PKCE verifier/challenge pair and anti-CSRF state nonce.
pub fn generate_pkce() -> Result<PkceChallenge, OAuthError> {
    let mut verifier_bytes = [0u8; 32];
    getrandom::fill(&mut verifier_bytes).map_err(|e| OAuthError::Rng(e.to_string()))?;
    let mut state_bytes = [0u8; 24];
    getrandom::fill(&mut state_bytes).map_err(|e| OAuthError::Rng(e.to_string()))?;

    let code_verifier = base64url_encode(&verifier_bytes);
    let code_challenge = compute_s256_challenge(&code_verifier);
    let state = base64url_encode(&state_bytes);

    Ok(PkceChallenge {
        code_verifier,
        code_challenge,
        code_challenge_method: "S256".to_string(),
        state,
    })
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Parses and validates an OAuth callback URL (either loopback HTTP or `aerocast://oauth/callback`).
pub fn parse_callback_url(
    raw_url: &str,
    expected_state: &str,
) -> Result<OAuthCallbackResult, OAuthError> {
    let parsed = Url::parse(raw_url)
        .map_err(|e| OAuthError::InvalidCallback(format!("invalid URL: {e}")))?;
    if expected_state.trim().is_empty() {
        return Err(OAuthError::StateMismatch);
    }
    if parsed.path() != "/callback"
        || parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !matches!(
            (parsed.scheme(), parsed.host_str(), parsed.port()),
            ("aerocast", Some("oauth"), None) | ("http", Some("127.0.0.1"), Some(_))
        )
    {
        return Err(OAuthError::InvalidCallback(
            "unexpected callback endpoint".into(),
        ));
    }

    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    let mut error_code: Option<String> = None;
    let mut error_desc: Option<String> = None;

    for (k, v) in parsed.query_pairs() {
        let field = match k.as_ref() {
            "code" => &mut code,
            "state" => &mut state,
            "error" => &mut error_code,
            "error_description" => &mut error_desc,
            _ => continue,
        };
        if field.replace(v.into_owned()).is_some() {
            return Err(OAuthError::InvalidCallback(
                "duplicate callback parameter".into(),
            ));
        }
    }

    let returned_state = state.unwrap_or_default();
    if !constant_time_eq(returned_state.as_bytes(), expected_state.as_bytes()) {
        return Err(OAuthError::StateMismatch);
    }
    if code.is_some() && error_code.is_some() {
        return Err(OAuthError::InvalidCallback(
            "conflicting callback parameters".into(),
        ));
    }
    if let Some(err_code) = error_code {
        return Err(OAuthError::ProviderError {
            code: err_code,
            description: error_desc.unwrap_or_default(),
        });
    }

    let authorization_code = code
        .filter(|c| !c.is_empty())
        .ok_or(OAuthError::MissingCode)?;
    Ok(OAuthCallbackResult {
        authorization_code,
        state: returned_state,
    })
}

/// Ephemeral `127.0.0.1:0` loopback listener for RFC 8252 OAuth 2.0 native app authorization.
pub struct LoopbackOAuthServer {
    listener: TcpListener,
    port: u16,
}

impl LoopbackOAuthServer {
    pub async fn bind() -> Result<Self, OAuthError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        Ok(Self { listener, port })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}/callback", self.port)
    }

    /// Waits for a single loopback HTTP callback up to `timeout`.
    pub async fn wait_for_callback(
        self,
        expected_state: &str,
        timeout: Duration,
    ) -> Result<OAuthCallbackResult, OAuthError> {
        self.wait_for_callback_or_deeplink(expected_state, timeout, None)
            .await
    }

    /// Waits for either a loopback HTTP callback OR an `aerocast://oauth/callback` deeplink.
    pub async fn wait_for_callback_or_deeplink(
        self,
        expected_state: &str,
        timeout: Duration,
        deeplink_rx: Option<oneshot::Receiver<String>>,
    ) -> Result<OAuthCallbackResult, OAuthError> {
        if expected_state.trim().is_empty() {
            return Err(OAuthError::StateMismatch);
        }
        let fut = async move {
            // A browser may speculatively open an idle connection before sending
            // the callback on another one. Bound both concurrency and read time.
            let mut pending = tokio::task::JoinSet::new();
            let mut deeplink = deeplink_rx;
            loop {
                let result = tokio::select! {
                    conn = self.listener.accept(), if pending.len() < 8 => {
                        let (stream, _) = conn?;
                        let state = expected_state.to_owned();
                        let port = self.port;
                        pending.spawn(async move {
                            tokio::time::timeout(Duration::from_secs(2), Self::receive(stream, port, &state)).await
                        });
                        continue;
                    }
                    response = pending.join_next(), if !pending.is_empty() => {
                        let Some(Ok(Ok(result))) = response else { continue };
                        result
                    }
                    url = async { deeplink.as_mut().expect("guarded receiver").await }, if deeplink.is_some() => {
                        deeplink = None;
                        let Ok(url) = url else { continue };
                        if !url.starts_with("aerocast://oauth/callback?") { continue; }
                        parse_callback_url(&url, expected_state)
                    }
                };
                if matches!(result, Ok(_) | Err(OAuthError::ProviderError { .. })) {
                    return result;
                }
            }
        };
        tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| OAuthError::Timeout)?
    }

    async fn receive(
        mut stream: tokio::net::TcpStream,
        port: u16,
        expected: &str,
    ) -> Result<OAuthCallbackResult, OAuthError> {
        let mut buf = Vec::with_capacity(2048);
        let mut chunk = [0u8; 1024];
        loop {
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                return Err(OAuthError::InvalidCallback("incomplete request".into()));
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() > MAX_CALLBACK_REQUEST_BYTES {
                let _ = write_http_response(
                    &mut stream,
                    "431 Request Header Fields Too Large",
                    "Request too large.",
                )
                .await;
                return Err(OAuthError::InvalidCallback(
                    "HTTP callback exceeded 16 KiB limit".into(),
                ));
            }
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }

        let req_text = String::from_utf8_lossy(&buf);
        let request_line = req_text.lines().next().unwrap_or_default();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default();
        let target = parts.next().unwrap_or_default();
        if method != "GET" || !target.starts_with("/callback?") {
            let _ = write_http_response(
                &mut stream,
                "400 Bad Request",
                "Invalid OAuth callback request.",
            )
            .await;
            return Err(OAuthError::InvalidCallback(format!(
                "unexpected request line: {request_line}"
            )));
        }

        let full_url = format!("http://127.0.0.1:{port}{target}");
        match parse_callback_url(&full_url, expected) {
            Ok(res) => {
                let _ = write_http_response(
                    &mut stream,
                    "200 OK",
                    "Authorization complete. You may close this tab and return to AeroCast.",
                )
                .await;
                Ok(res)
            }
            Err(err) => {
                let _ = write_http_response(
                    &mut stream,
                    "400 Bad Request",
                    "Authorization failed. Please return to AeroCast.",
                )
                .await;
                Err(err)
            }
        }
    }
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    body_text: &str,
) -> std::io::Result<()> {
    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>AeroCast OAuth</title></head><body><p>{body_text}</p></body></html>"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await
}

/// Canonical secret storage key for OAuth tokens scoped per provider.
pub fn oauth_token_storage_key(provider_id: &str) -> String {
    format!("__oauth__:{provider_id}")
}

/// Stores OAuth tokens encrypted via `HostBridge::storage_set(..., is_secret = true)`.
pub fn store_tokens(
    bridge: &dyn HostBridge,
    plugin_id: &PluginId,
    provider_id: &str,
    tokens: &serde_json::Value,
) -> Result<(), OAuthError> {
    let serialized =
        serde_json::to_string(tokens).map_err(|e| OAuthError::Storage(e.to_string()))?;
    bridge
        .storage_set(
            plugin_id,
            &oauth_token_storage_key(provider_id),
            &serialized,
            true,
        )
        .map_err(OAuthError::Storage)
}

/// Loads OAuth tokens via `HostBridge::storage_get`.
pub fn load_tokens(
    bridge: &dyn HostBridge,
    plugin_id: &PluginId,
    provider_id: &str,
) -> Result<Option<serde_json::Value>, OAuthError> {
    let raw = bridge
        .storage_get(plugin_id, &oauth_token_storage_key(provider_id))
        .map_err(OAuthError::Storage)?;
    match raw {
        None => Ok(None),
        Some(s) => serde_json::from_str(&s)
            .map(Some)
            .map_err(|e| OAuthError::Storage(e.to_string())),
    }
}

/// Removes OAuth tokens via `HostBridge::storage_remove`.
pub fn remove_tokens(
    bridge: &dyn HostBridge,
    plugin_id: &PluginId,
    provider_id: &str,
) -> Result<(), OAuthError> {
    bridge
        .storage_remove(plugin_id, &oauth_token_storage_key(provider_id))
        .map_err(OAuthError::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpStream;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha256_matches_nist_and_rfc7636_vectors() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // RFC 7636 Appendix B test vector:
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            compute_s256_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn pkce_generation_and_deeplink_parsing() {
        let pkce = generate_pkce().unwrap();
        assert_eq!(pkce.code_verifier.len(), 43);
        assert_eq!(pkce.code_challenge_method, "S256");
        assert_eq!(
            pkce.code_challenge,
            compute_s256_challenge(&pkce.code_verifier)
        );

        let ok = parse_callback_url(
            &format!(
                "aerocast://oauth/callback?code=auth123&state={}",
                pkce.state
            ),
            &pkce.state,
        )
        .unwrap();
        assert_eq!(ok.authorization_code, "auth123");

        let mismatch = parse_callback_url(
            "aerocast://oauth/callback?code=auth123&state=wrong",
            &pkce.state,
        );
        assert!(matches!(mismatch, Err(OAuthError::StateMismatch)));
    }

    #[test]
    fn callback_authenticates_errors_and_rejects_ambiguous_responses() {
        let parse = |q: &str, state: &str| {
            parse_callback_url(&format!("aerocast://oauth/callback?{q}"), state)
        };
        assert!(parse("code=x", "").is_err());
        assert!(matches!(
            parse("error=denied&state=no", "ok"),
            Err(OAuthError::StateMismatch)
        ));
        assert!(matches!(
            parse("error=denied&state=ok", "ok"),
            Err(OAuthError::ProviderError { .. })
        ));
        assert!(parse("code=x&state=no&state=ok", "ok").is_err());
        assert!(parse("code=x&code=y&state=ok", "ok").is_err());
        assert!(parse_callback_url("https://example.org/callback?code=x&state=ok", "ok").is_err());
    }

    #[tokio::test]
    async fn loopback_oauth_server_validates_state_and_returns_code() {
        let server = LoopbackOAuthServer::bind().await.unwrap();
        let port = server.port();
        let state = "nonce_xyz";

        let handle = tokio::spawn(async move {
            server
                .wait_for_callback(state, Duration::from_secs(5))
                .await
        });

        let _idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        for target in [
            "/other?state=nonce_xyz&code=no",
            "/callback?error=denied&state=no",
        ] {
            let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            client
                .write_all(
                    format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes(),
                )
                .await
                .unwrap();
            let mut response = Vec::new();
            client.read_to_end(&mut response).await.unwrap();
            assert!(response.starts_with(b"HTTP/1.1 400"));
        }
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req = format!(
            "GET /callback?code=secret_code&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        );
        client.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        client.read_to_end(&mut resp).await.unwrap();
        let resp_str = String::from_utf8_lossy(&resp);
        assert!(resp_str.starts_with("HTTP/1.1 200 OK"));

        let res = handle.await.unwrap().unwrap();
        assert_eq!(res.authorization_code, "secret_code");
        assert_eq!(res.state, state);
    }
}
