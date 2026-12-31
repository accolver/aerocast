use super::*;
use std::io::{Read, Write};
use std::process::Stdio;
use std::time::Duration;

const FAILURE: &str = "Quick AI request failed. Check the provider, model and credentials.";
const MAX_RESPONSE: u64 = 512 * 1024;

fn sanitized_path() -> Option<std::ffi::OsString> {
    let path = std::env::var_os("PATH")?;
    let absolute: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|entry| entry.is_absolute())
        .collect();
    if absolute.is_empty() {
        None
    } else {
        std::env::join_paths(absolute).ok()
    }
}

pub(super) fn submit(
    settings: &Settings,
    body: &Value,
    cancelled: &dyn Fn() -> bool,
) -> Result<String, &'static str> {
    // curl's quoted config syntax recognizes \" and \\. Quote the already
    // serialized JSON again so user input cannot introduce config directives.
    let mut input = format!("data-binary = {}\n", Value::String(body.to_string()));
    if settings.openai {
        let key = std::env::var("AEROCAST_AI_KEY")
            .ok()
            .filter(|key| {
                !key.is_empty()
                    && key.len() <= 4096
                    && key
                        .bytes()
                        .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
            })
            .ok_or("Set AEROCAST_AI_KEY in the AeroCast daemon environment")?;
        input.push_str(&format!("header = \"Authorization: Bearer {key}\"\n"));
    }
    if cancelled() {
        return Err("Cancelled");
    }
    // No curlrc, proxy environment, URL globbing, redirects, or sensitive argv.
    // Preserve sanitized absolute PATH entries and TLS CA variables so Homebrew/NixOS
    // curl binaries and custom CA bundles keep working without leaking other env vars.
    #[cfg(windows)]
    let mut cmd = Command::new(r"C:\Windows\System32\curl.exe");
    #[cfg(not(windows))]
    let mut cmd = Command::new("curl");
    crate::clear_transport_environment(&mut cmd);
    if let Some(path) = sanitized_path() {
        cmd.env("PATH", path);
    }
    for var in ["SSL_CERT_FILE", "CURL_CA_BUNDLE", "SSL_CERT_DIR"] {
        if let Some(val) = std::env::var_os(var)
            && !val.is_empty()
        {
            cmd.env(var, val);
        }
    }
    let mut child = cmd
        .args([
            "-q",
            "--noproxy",
            "*",
            "--silent",
            "--fail",
            "--globoff",
            "--connect-timeout",
            "5",
            "--max-time",
            "60",
            "--header",
            "Content-Type: application/json",
            "--config",
            "-",
            "--url",
            settings.endpoint.as_str(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Install curl to use Quick AI")?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let bytes = std::thread::scope(|scope| {
        let reader = scope.spawn(move || {
            let mut bytes = Vec::new();
            stdout.take(MAX_RESPONSE + 1).read_to_end(&mut bytes)?;
            Ok::<_, std::io::Error>(bytes)
        });
        let sent = !cancelled() && stdin.write_all(input.as_bytes()).is_ok();
        drop(stdin);
        while sent && !cancelled() {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    return reader.join().map_err(|_| FAILURE)?.map_err(|_| FAILURE);
                }
                Ok(Some(_)) => {
                    if let Ok(Ok(bytes)) = reader.join()
                        && bytes.len() as u64 > MAX_RESPONSE
                    {
                        return Err("AI response too large");
                    }
                    return Err(FAILURE);
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(30)),
                Err(_) => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        Err(if cancelled() { "Cancelled" } else { FAILURE })
    })?;
    parse(&bytes, settings.openai)
}

fn parse(bytes: &[u8], openai: bool) -> Result<String, &'static str> {
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err("AI response too large");
    }
    let response: Value = serde_json::from_slice(bytes).map_err(|_| FAILURE)?;
    let path = if openai {
        "/choices/0/message/content"
    } else {
        "/message/content"
    };
    let text = response
        .pointer(path)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
        .ok_or(FAILURE)?;
    if text.len() > 32 * 1024 {
        return Err("AI answer too long. Ask for a shorter response.");
    }
    Ok(text.to_owned())
}

#[cfg(test)]
#[test]
fn response_formats_and_errors() {
    assert_eq!(
        parse(br#"{"choices":[{"message":{"content":"yes"}}]}"#, true).unwrap(),
        "yes"
    );
    assert_eq!(
        parse(br#"{"message":{"content":"local"}}"#, false).unwrap(),
        "local"
    );
    assert_eq!(
        parse(br#"{"error":"private information"}"#, true),
        Err(FAILURE)
    );
    assert!(parse(&vec![0; MAX_RESPONSE as usize + 1], false).is_err());
}
