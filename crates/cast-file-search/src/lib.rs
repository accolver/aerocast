#![forbid(unsafe_code)]

//! Bounded native adapters. Called only on the daemon's search thread.
use cast_platform::{MAX_SEARCH_QUERY_BYTES, PlatformError, valid_file_search_path};
use std::{collections::HashSet, path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};

type Results = Result<Vec<String>, PlatformError>;

fn failed() -> PlatformError {
    PlatformError::Failed("File search failed or timed out".into())
}

fn validate(query: &str, limit: usize, cancelled: &dyn Fn() -> bool) -> Result<(), PlatformError> {
    if query.trim().is_empty()
        || query.len() > MAX_SEARCH_QUERY_BYTES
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
    run(find(query, home), limit, cancelled)
}

fn find(query: &str, home: &Path) -> Command {
    let mut cmd = Command::new("/usr/bin/find");
    cmd.arg("-H")
        .arg(home)
        .args(["-mindepth", "1", "-name", ".*", "-prune", "-o", "-ipath"])
        .arg(format!("*{}*", escaped(query, r"\*?[]")))
        .arg("-print0");
    cmd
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

fn runtime() -> Result<&'static tokio::runtime::Runtime, PlatformError> {
    // Keep the process driver alive for detached waits even between searches.
    static RUNTIME: std::sync::OnceLock<std::io::Result<tokio::runtime::Runtime>> =
        std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|_| failed())
}

async fn reap(wait: impl Future<Output = ()> + Send + 'static) {
    // Dropping a timed-out JoinHandle detaches the wait, not the process.
    let _ = tokio::time::timeout(Duration::from_millis(100), tokio::spawn(wait)).await;
}

fn collect(
    mut cmd: Command,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
    filter: Option<&str>,
) -> Results {
    static CAPACITY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
    let rt = runtime()?;
    rt.block_on(async {
        // Allow a concurrent short-lived opener to finish, but never wait
        // indefinitely for slots held by stalled reapers.
        let permit = tokio::time::timeout(Duration::from_millis(100), CAPACITY.acquire())
            .await.map_err(|_| failed())?.map_err(|_| failed())?;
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
                        && valid_file_search_path(path)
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
        if !matches!(child.try_wait(), Ok(Some(_))) {
            let _ = child.start_kill();
            reap(async move {
                let _ = child.wait().await;
                drop(permit);
            }).await;
        }
        result
    })
}

#[cfg(test)]
mod tests;

#[test]
fn stalled_reapers_keep_their_capacity_until_completion() {
    runtime().unwrap().block_on(async {
        let capacity = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let permit = capacity.clone().try_acquire_owned().unwrap();
        let (release, wait) = tokio::sync::oneshot::channel();
        reap(async move {
            let _ = wait.await;
            drop(permit);
        }).await;
        assert!(capacity.try_acquire().is_err());
        release.send(()).unwrap();
        let _permit = tokio::time::timeout(Duration::from_secs(1), capacity.acquire())
            .await.unwrap().unwrap();
    });
}
