#![forbid(unsafe_code)]

//! Bounded native adapters. Called only on the daemon's search thread.
use cast_platform::PlatformError;
use std::{collections::HashSet, path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};

type Results = Result<Vec<String>, PlatformError>;

fn failed() -> PlatformError {
    PlatformError::Failed("File search failed or timed out".into())
}

fn validate(query: &str, limit: usize, cancelled: &dyn Fn() -> bool) -> Result<(), PlatformError> {
    if query.trim().is_empty()
        || query.len() > 1024
        || query.chars().any(char::is_control)
        || limit == 0
        || cancelled()
    {
        return Err(failed());
    }
    Ok(())
}

fn fd(binary: &str, query: &str, home: &Path) -> Command {
    let mut cmd = Command::new(binary);
    cmd.args([
        "--fixed-strings",
        "--full-path",
        "--ignore-case",
        "--print0",
        "--color",
        "never",
        "--threads",
        "2",
        "--",
        query,
    ])
    .arg(home);
    cmd
}

fn escaped(text: &str, special: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if special.contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub fn linux(query: &str, home: &Path, limit: usize, cancelled: &dyn Fn() -> bool) -> Results {
    validate(query, limit, cancelled)?;
    if !home.is_absolute() || home.parent().is_none() {
        return Err(failed());
    }
    for binary in ["/usr/bin/fd", "/usr/bin/fdfind"] {
        if Path::new(binary).is_file() {
            return run(fd(binary, query, home), limit, cancelled);
        }
    }
    let mut cmd = Command::new("/usr/bin/find");
    cmd.arg(home)
        .args(["-mindepth", "1", "-name", ".*", "-prune", "-o", "-ipath"])
        .arg(format!("*{}*", escaped(query, r"\*?[]")))
        .arg("-print0");
    run(cmd, limit, cancelled)
}

fn spotlight(name: &str) -> Command {
    let mut cmd = Command::new("/usr/bin/mdfind");
    cmd.arg("-0").arg(format!(
        r#"kMDItemFSName == "*{}*"cd"#,
        escaped(name, "\\\"*?")
    ));
    cmd
}

pub fn macos(query: &str, limit: usize, cancelled: &dyn Fn() -> bool) -> Results {
    validate(query, limit, cancelled)?;
    // Spotlight does not index kMDItemPath for predicates. Narrow by basename,
    // then check path-qualified input before counting a result.
    let name = query.rsplit('/').next().unwrap_or_default();
    let path = query.contains('/').then(|| query.to_lowercase());
    collect(spotlight(name), limit, cancelled, path.as_deref())
}

fn run(cmd: Command, limit: usize, cancelled: &dyn Fn() -> bool) -> Results {
    collect(cmd, limit, cancelled, None)
}

fn collect(
    mut cmd: Command,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
    filter: Option<&str>,
) -> Results {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| failed())?;
    rt.block_on(async {
        if cancelled() { return Err(failed()); }
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
            .kill_on_drop(true).spawn().map_err(|_| failed())?;
        let mut pipe = child.stdout.take().ok_or_else(failed)?;
        let read = async {
            let mut paths = Vec::new();
            let mut seen = HashSet::new();
            let mut record = Vec::new();
            let mut chunk = [0; 8192];
            let mut bytes = 0;
            loop {
                let n = pipe.read(&mut chunk).await.map_err(|_| failed())?;
                bytes += n;
                if bytes > 4 * 1024 * 1024 { return Err(failed()); }
                if n == 0 {
                    if !record.is_empty() || !child.wait().await.map_err(|_| failed())?.success() {
                        return Err(failed());
                    }
                    return Ok(paths);
                }
                for &byte in &chunk[..n] {
                    if byte != 0 {
                        if record.len() >= 4096 { return Err(failed()); }
                        record.push(byte);
                        continue;
                    }
                    if let Ok(path) = std::str::from_utf8(&record)
                        && Path::new(path).is_absolute() && path.trim() == path
                        && !path.chars().any(char::is_control)
                        && filter.is_none_or(|q| path.to_lowercase().contains(q))
                        && seen.insert(path.to_owned()) {
                        paths.push(path.to_owned());
                        if paths.len() >= limit.min(100) { return Ok(paths); }
                    }
                    record.clear();
                }
            }
        };
        let result = tokio::select! {
            result = read => result,
            _ = tokio::time::sleep(Duration::from_secs(5)) => Err(failed()),
            _ = async { while !cancelled() { tokio::time::sleep(Duration::from_millis(15)).await; } } => Err(failed()),
        };
        // Also stop and reap on early success (row limit).
        let _ = child.kill().await;
        result
    })
}

#[cfg(test)]
mod tests;
