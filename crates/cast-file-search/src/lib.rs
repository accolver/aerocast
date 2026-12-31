#![forbid(unsafe_code)]

//! Bounded native adapters. Called only on the daemon's search thread.
use cast_platform::{
    FileSearchOptions, MAX_SEARCH_QUERY_BYTES, PlatformError, valid_file_search_path,
};
use std::{collections::HashSet, path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};

#[cfg(any(windows, test))]
mod windows_search;
#[cfg(windows)]
pub use windows_search::windows_with_options;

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

fn fd(binary: &str, query: &str, options: &FileSearchOptions) -> Command {
    let mut cmd = Command::new(binary);
    if options.show_hidden {
        cmd.arg("--hidden");
    }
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
    .args(&options.scopes);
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

pub fn is_path_query(query: &str) -> bool {
    let q = query.trim();
    #[cfg(windows)]
    if windows_search::drive_query(q) || q.starts_with("~\\") {
        return true;
    }
    q == "~" || q.starts_with("~/") || q.starts_with('/')
}

fn expand_tilde(query: &str, home: Option<&Path>) -> Option<String> {
    let q = query.trim();
    if q == "~" || q.starts_with("~/") {
        let h = home.filter(|p| p.is_absolute() && p.parent().is_some())?;
        let hs = h.to_str()?;
        if q == "~" {
            return Some(format!("{}/", hs.trim_end_matches('/')));
        }
        if let Some(rest) = q.strip_prefix("~/") {
            return Some(format!("{}/{}", hs.trim_end_matches('/'), rest));
        }
    }
    Some(q.to_owned())
}

pub fn browse_path(
    query: &str,
    home: Option<&Path>,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
) -> Results {
    browse_with_options(query, home, limit, cancelled, &FileSearchOptions::default())
}

fn browse_with_options(
    query: &str,
    home: Option<&Path>,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
    options: &FileSearchOptions,
) -> Results {
    validate(query, limit, cancelled)?;
    #[cfg(windows)]
    let normalized = query.replace('\\', "/");
    #[cfg(windows)]
    let query = normalized.as_str();
    let Some(expanded) = expand_tilde(query, home) else {
        return Ok(Vec::new());
    };
    #[cfg(windows)]
    let Some(expanded) = windows_search::browse_target(expanded) else {
        return Ok(Vec::new());
    };
    let (dir, prefix, show_hidden) = if expanded.ends_with("/.") {
        // Keep the root separator: `C:` alone means a drive-relative path.
        let parent = &expanded[..expanded.len() - 1];
        (Path::new(parent).to_path_buf(), ".".to_string(), true)
    } else if expanded.ends_with('/') {
        (Path::new(&expanded).to_path_buf(), String::new(), false)
    } else {
        let p = Path::new(&expanded);
        if !(cfg!(windows) && expanded.ends_with('.')) && p.is_dir() {
            (p.to_path_buf(), String::new(), false)
        } else {
            let parent = p
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("/"));
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string();
            let hidden = name.starts_with('.');
            (parent.to_path_buf(), name, hidden)
        }
    };

    #[cfg(windows)]
    let dir = std::path::PathBuf::from(dir.to_string_lossy().replace('/', "\\"));
    #[cfg(windows)]
    let folded = windows_search::fold_options(options);
    #[cfg(windows)]
    let allows = |path: &Path| windows_search::allows(&folded, path, true);
    #[cfg(not(windows))]
    let allows = |path: &Path| options.allows(path, true);
    if !allows(&dir) {
        return Ok(Vec::new());
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let prefix_lower = prefix.to_lowercase();
    let scan_cap = if prefix.is_empty() { 500 } else { 2000 };
    let mut matches: Vec<(u8, u8, String, String)> = Vec::new();
    let mut seen = HashSet::new();

    for (idx, entry) in entries.enumerate() {
        if idx >= scan_cap {
            break;
        }
        if idx % 64 == 0 && cancelled() {
            return Err(failed());
        }
        let Ok(entry) = entry else {
            continue;
        };
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if !show_hidden && !options.show_hidden && name.starts_with('.') {
            continue;
        }
        #[cfg(windows)]
        if !entry
            .metadata()
            .is_ok_and(|meta| windows_search::visible(&meta, options.show_hidden || show_hidden))
        {
            continue;
        }
        let name_lower = name.to_lowercase();
        let match_rank = if name_lower.starts_with(&prefix_lower) {
            0
        } else if !show_hidden && name_lower.contains(&prefix_lower) {
            1
        } else {
            continue;
        };
        let path = entry.path();
        let Some(path_str) = path.to_str() else {
            continue;
        };
        if !valid_file_search_path(path_str) || !allows(&path) || !seen.insert(path_str.to_owned())
        {
            continue;
        }
        let is_dir = entry
            .file_type()
            .map(|ft| ft.is_dir() || (ft.is_symlink() && path.is_dir()))
            .unwrap_or(false);
        let dir_rank = u8::from(!is_dir);
        matches.push((match_rank, dir_rank, name_lower, path_str.to_owned()));
    }

    matches.sort_by(|a, b| (a.0, a.1, &a.2, &a.3).cmp(&(b.0, b.1, &b.2, &b.3)));
    Ok(matches
        .into_iter()
        .take(limit.min(50))
        .map(|(_, _, _, p)| p)
        .collect())
}

pub fn linux(query: &str, home: &Path, limit: usize, cancelled: &dyn Fn() -> bool) -> Results {
    linux_with_options(query, home, limit, cancelled, &FileSearchOptions::default())
}

pub fn linux_with_options(
    query: &str,
    home: &Path,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
    options: &FileSearchOptions,
) -> Results {
    validate(query, limit, cancelled)?;
    if !home.is_absolute() || home.parent().is_none() {
        return Err(failed());
    }
    if is_path_query(query) {
        return browse_with_options(query, Some(home), limit, cancelled, options);
    }
    let mut options = options.clone();
    if options.scopes.is_empty() {
        options.scopes.push(home.into());
    }
    if options
        .scopes
        .iter()
        .any(|p| !p.is_absolute() || p.parent().is_none())
    {
        return Err(failed());
    }
    let cmd = ["/usr/bin/fd", "/usr/bin/fdfind"]
        .into_iter()
        .find(|binary| Path::new(binary).is_file())
        .map_or_else(
            || find(query, &options),
            |binary| fd(binary, query, &options),
        );
    if query.contains('/') {
        return collect_filtered(cmd, limit, cancelled, None, &options);
    }
    let paths = collect_filtered(cmd, candidate_limit(limit), cancelled, None, &options)?;
    rank_name_matches(paths, query, Some(home), limit, cancelled, &options)
}

fn candidate_limit(limit: usize) -> usize {
    (limit.saturating_mul(10)).clamp(150, 400)
}

fn find(query: &str, options: &FileSearchOptions) -> Command {
    let mut cmd = Command::new("/usr/bin/find");
    cmd.arg("-H").args(&options.scopes).args(["-mindepth", "1"]);
    if !options.show_hidden {
        cmd.args(["-name", ".*", "-prune", "-o"]);
    }
    cmd.arg("-ipath")
        .arg(format!("*{}*", escaped(query, r"\*?[]")))
        .arg("-print0");
    cmd
}

#[cfg(test)]
fn spotlight(name: &str) -> Command {
    spotlight_in(name, None, false)
}

fn spotlight_in(name: &str, scope: Option<&Path>, contents: bool) -> Command {
    let mut cmd = Command::new("/usr/bin/mdfind");
    if let Some(dir) = scope {
        cmd.arg("-onlyin").arg(dir);
    }
    let term = escaped(name, "\\\"*?");
    let mut predicate = format!(r#"kMDItemFSName == "*{term}*"cd"#);
    if contents {
        predicate.push_str(&format!(r#" || kMDItemTextContent == "*{term}*"cd"#));
    }
    cmd.arg("-0").arg(predicate);
    cmd
}

fn path_priority_tier(path: &str, home: Option<&Path>) -> u8 {
    let p = Path::new(path);
    let Some(h) = home.filter(|h| h.is_absolute() && h.parent().is_some()) else {
        return if path.starts_with("/Library/")
            || path.starts_with("/System/")
            || path.starts_with("/usr/")
            || path.starts_with("/private/")
        {
            3
        } else {
            0
        };
    };
    let Ok(rel) = p.strip_prefix(h) else {
        return 3;
    };
    let mut components = rel.components().filter_map(|c| c.as_os_str().to_str());
    let first = components.next().unwrap_or("");
    if first == "Library" {
        return 2;
    }
    let has_hidden_or_build = std::iter::once(first).chain(components).any(|seg| {
        seg.starts_with('.')
            || matches!(
                seg,
                "node_modules" | "target" | "__pycache__" | "DerivedData" | "dist"
            )
    });
    if has_hidden_or_build { 1 } else { 0 }
}

// Native searches can fill their candidate budget entirely inside a single
// dependency tree. Include matching folders at each search root independently.
fn rank_name_matches(
    mut paths: Vec<String>,
    query: &str,
    home: Option<&Path>,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
    options: &FileSearchOptions,
) -> Results {
    let needle = query.to_lowercase();
    let roots = options.scopes.iter().map(|p| p.as_path());
    for root in roots.chain(home.filter(|_| options.scopes.is_empty())) {
        if !options.allows(root, false) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.take(2000).flatten() {
            if cancelled() {
                return Err(failed());
            }
            if !entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.to_lowercase().contains(&needle))
            {
                continue;
            }
            let path = entry.path();
            if let Some(text) = path.to_str()
                && valid_file_search_path(text)
                && options.allows(&path, false)
                && path.is_dir()
                && !paths.iter().any(|p| Path::new(p) == path)
            {
                paths.push(text.to_owned());
            }
        }
    }
    Ok(rank_search_paths(paths, query, home, limit))
}

pub(crate) fn rank_search_paths(
    paths: Vec<String>,
    query_name: &str,
    home: Option<&Path>,
    limit: usize,
) -> Vec<String> {
    let needle = query_name.to_lowercase();
    let mut ranked: Vec<_> = paths
        .into_iter()
        .map(|path| {
            let tier = path_priority_tier(&path, home);
            let file_name = Path::new(&path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();
            let name_rank = if file_name == needle {
                0
            } else if file_name.starts_with(&needle) {
                1
            } else if file_name.contains(&needle) {
                2
            } else {
                3
            };
            let depth = Path::new(&path).components().count();
            let directory = name_rank < 3 && Path::new(&path).is_dir();
            let lower = path.to_lowercase();
            (tier, !directory, name_rank, depth, lower, path)
        })
        .collect();
    ranked.sort_unstable();
    ranked.into_iter().take(limit).map(|r| r.5).collect()
}

pub fn macos(query: &str, limit: usize, cancelled: &dyn Fn() -> bool) -> Results {
    macos_with_options(query, limit, cancelled, &FileSearchOptions::default())
}

pub fn macos_with_options(
    query: &str,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
    options: &FileSearchOptions,
) -> Results {
    validate(query, limit, cancelled)?;
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .filter(|h| h.is_absolute() && h.parent().is_some());
    if is_path_query(query) {
        return browse_with_options(query, home.as_deref(), limit, cancelled, options);
    }
    // Spotlight does not index kMDItemPath for predicates. Narrow by basename,
    // then check path-qualified input before counting a result.
    let trimmed = query.trim_end_matches('/');
    let name = trimmed.rsplit('/').next().unwrap_or_default();
    if name.is_empty() {
        return Ok(Vec::new());
    }
    let path_filter = query.contains('/').then(|| query.to_lowercase());
    let contents = options.search_contents && path_filter.is_none();
    let candidate_cap = candidate_limit(limit);
    let mut collected = Vec::new();
    let mut seen = HashSet::new();

    // Search inside $HOME first so user files are never crowded out by /System or /Library.
    // Propagate errors/cancellations immediately instead of spawning a second 5s mdfind.
    let scopes = if options.scopes.is_empty() {
        home.as_slice()
    } else {
        &options.scopes
    };
    let start = std::time::Instant::now();
    for h in scopes {
        if collected.len() >= candidate_cap {
            break;
        }
        let home_hits = collect_filtered(
            spotlight_in(name, Some(h), contents),
            candidate_cap,
            &|| cancelled() || start.elapsed() >= Duration::from_secs(5),
            path_filter.as_deref(),
            options,
        )?;
        for p in home_hits {
            if seen.insert(p.clone()) {
                collected.push(p);
            }
        }
    }

    if cancelled() {
        return Err(failed());
    }

    // Only fall back to global Spotlight if $HOME did not already satisfy `limit`.
    if options.scopes.is_empty() && collected.len() < limit {
        match collect_filtered(
            spotlight_in(name, None, contents),
            candidate_cap,
            cancelled,
            path_filter.as_deref(),
            options,
        ) {
            Ok(global_hits) => {
                for p in global_hits {
                    if seen.insert(p.clone()) {
                        collected.push(p);
                    }
                }
            }
            Err(e) if collected.is_empty() || cancelled() => return Err(e),
            Err(_) => {}
        }
    }

    if cancelled() {
        return Err(failed());
    }
    if path_filter.is_some() {
        return Ok(rank_search_paths(collected, name, home.as_deref(), limit));
    }
    rank_name_matches(collected, name, home.as_deref(), limit, cancelled, options)
}

#[cfg(all(test, unix))]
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

#[cfg(all(test, unix))]
fn collect(
    cmd: Command,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
    filter: Option<&str>,
) -> Results {
    collect_filtered(
        cmd,
        limit,
        cancelled,
        filter,
        &FileSearchOptions {
            show_hidden: true,
            ..Default::default()
        },
    )
}

fn collect_filtered(
    mut cmd: Command,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
    filter: Option<&str>,
    options: &FileSearchOptions,
) -> Results {
    static CAPACITY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
    let is_find = cmd.as_std().get_program() == "/usr/bin/find";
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
                    if !record.is_empty() {
                        return Err(failed());
                    }
                    let status = child.wait().await.map_err(|_| failed())?;
                    // find reports inaccessible subtrees even after printing valid hits.
                    if !status.success() && !(is_find && status.code() == Some(1) && !paths.is_empty()) {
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
                        && options.allows(Path::new(path), false)
                        && filter.is_none_or(|q| path.to_lowercase().contains(q))
                        && seen.insert(path.to_owned()) {
                        paths.push(path.to_owned());
                        if paths.len() >= limit.min(400) { return Ok(paths); }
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
        })
        .await;
        assert!(capacity.try_acquire().is_err());
        release.send(()).unwrap();
        let _permit = tokio::time::timeout(Duration::from_secs(1), capacity.acquire())
            .await
            .unwrap()
            .unwrap();
    });
}
