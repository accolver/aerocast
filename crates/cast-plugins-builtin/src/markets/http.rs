use super::*;
use std::io::Read;
use std::process::Stdio;
use std::time::{Duration, Instant};

const MAX_BODY: u64 = 262_144;

// Run only on the cancellable search worker. Drain concurrently so even an
// older curl without a streaming size check cannot fill a pipe or our heap.
pub(super) fn get(
    url: &str,
    query: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value, String> {
    if cancelled() {
        return Err("Cancelled".into());
    }
    let mut curl = Command::new("curl");
    curl.args([
        "-q",
        "--fail",
        "--silent",
        "--globoff",
        "--proto",
        "=https",
        "--connect-timeout",
        "3",
        "--max-time",
        "4",
        "--max-filesize",
        &MAX_BODY.to_string(),
        "--user-agent",
        "Mozilla/5.0 AeroCast",
    ]);
    if let Some(query) = query {
        curl.args(["--get", "--data-urlencode", &format!("q={query}")]);
    }
    let mut child = curl
        .args(["--", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Install curl to fetch market data")?;
    let stdout = child.stdout.take().expect("piped stdout");
    let reader = std::thread::Builder::new().spawn(move || {
        let mut bytes = vec![];
        stdout.take(MAX_BODY + 1).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let started = Instant::now();
    let success = loop {
        if reader.is_err() || cancelled() || started.elapsed() >= Duration::from_secs(5) {
            break false;
        }
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break false,
        }
    };
    if !success {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Market data unavailable. Try again later.".into());
    }
    let bytes = reader
        .ok()
        .and_then(|r| r.join().ok())
        .and_then(Result::ok)
        .filter(|b| b.len() as u64 <= MAX_BODY)
        .ok_or("Invalid market response")?;
    parse(&bytes).ok_or_else(|| "Invalid market response".into())
}

// serde_json's default Number converts fractional tokens to f64. Validate the
// original document, then quote numeric tokens outside strings for Decimal.
fn parse(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice::<serde::de::IgnoredAny>(bytes).ok()?;
    let mut out = Vec::with_capacity(bytes.len());
    let mut quoted = false;
    let mut iter = bytes.iter().copied().peekable();
    while let Some(b) = iter.next() {
        if !quoted && (b == b'-' || b.is_ascii_digit()) {
            out.extend([b'"', b]);
            while let Some(n) = iter.next_if(|n| n.is_ascii_digit() || b".eE+-".contains(n)) {
                out.push(n);
            }
            out.push(b'"');
        } else {
            out.push(b);
            if quoted && b == b'\\' {
                out.push(iter.next()?);
            } else if b == b'"' {
                quoted = !quoted;
            }
        }
    }
    serde_json::from_slice(&out).ok()
}

pub(super) fn decimal(value: &Value) -> Option<Decimal> {
    let text = value.as_str()?;
    if text.len() > 48 || text.contains('_') {
        return None;
    }
    let number = if text.contains(['e', 'E']) {
        Decimal::from_scientific(text).ok()?
    } else {
        Decimal::from_str_exact(text).ok()?
    };
    (number > Decimal::ZERO).then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_price_tokens_and_escaped_strings() {
        let data =
            parse(br#"{"name":"1 \"2\"","price":123456789.123456789,"small":2e-8}"#).unwrap();
        assert_eq!(data["name"], "1 \"2\"");
        assert_eq!(
            decimal(&data["price"]).unwrap().to_string(),
            "123456789.123456789"
        );
        assert_eq!(decimal(&data["small"]), Some(Decimal::new(2, 8)));
        assert!(parse(br#"{"price":1.2.3}"#).is_none());
    }
}
