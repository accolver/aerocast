//! Windows Search supplies candidates, not trusted paths. The filesystem
//! walk uses the same literal matcher and exclusions as the index.
use super::*;
use std::{collections::VecDeque, fs, path::PathBuf, time::Instant};

pub(super) fn drive_query(q: &str) -> bool {
    matches!(q.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':']
        | [b'a'..=b'z' | b'A'..=b'Z', b':', b'/' | b'\\', ..])
}

// Exclude UNC, device/verbatim namespaces, drive-relative paths, alternate
// streams, and names that Win32 may silently resolve to a different target.
fn drive_path(path: &str) -> bool {
    drive_query(path)
        && path.len() > 2
        && !path[2..].contains([':', '"', '*', '?', '<', '>', '|'])
        && path[3..].split(['/', '\\']).all(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or("")
                .trim_end()
                .to_ascii_uppercase();
            !part.ends_with([' ', '.'])
                && !matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !stem
                    .strip_prefix("COM")
                    .or_else(|| stem.strip_prefix("LPT"))
                    .is_some_and(|n| {
                        matches!(
                            n,
                            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                        )
                    })
        })
}

pub(super) fn browse_target(mut path: String) -> Option<String> {
    if drive_query(&path) && path.len() == 2 {
        path.push('/');
    }
    // `report.` is a useful filename prefix. Never resolve it as `report`
    // through Win32's trailing-dot normalization.
    let dir = if path.ends_with('.') && !path.ends_with("..") {
        &path[..path.len() - 1]
    } else {
        &path
    };
    drive_path(dir).then_some(path)
}

pub(super) fn fold_options(options: &FileSearchOptions) -> FileSearchOptions {
    FileSearchOptions {
        scopes: options
            .scopes
            .iter()
            .map(|s| s.to_string_lossy().to_lowercase().into())
            .collect(),
        ignores: options.ignores.iter().map(|s| s.to_lowercase()).collect(),
        show_hidden: options.show_hidden,
        search_contents: false,
    }
}

pub(super) fn allows(folded: &FileSearchOptions, path: &Path, explicit: bool) -> bool {
    path.to_str().is_some_and(|s| {
        valid_file_search_path(s)
            && (!cfg!(windows) || drive_path(s))
            && folded.allows(Path::new(&s.to_lowercase()), explicit)
    })
}

pub(super) fn visible(meta: &fs::Metadata, show_hidden: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
        if !show_hidden && meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0 {
            return false;
        }
    }
    #[cfg(not(windows))]
    let _ = show_hidden;
    // Do not descend into symlinks or directory junctions.
    meta.is_file() || meta.is_dir()
}

struct Candidates {
    options: FileSearchOptions,
    needle: String,
    seen: HashSet<String>,
    paths: Vec<String>,
    cap: usize,
}

impl Candidates {
    fn new(options: &FileSearchOptions, query: &str, limit: usize) -> Self {
        Self {
            options: fold_options(options),
            needle: query
                .replace('\\', "/")
                .trim_end_matches('/')
                .to_lowercase(),
            seen: HashSet::new(),
            paths: Vec::new(),
            cap: candidate_limit(limit),
        }
    }

    fn matches(&self, path: &Path) -> bool {
        if self.needle.contains('/') {
            path.to_str()
                .is_some_and(|s| s.replace('\\', "/").to_lowercase().contains(&self.needle))
        } else {
            path.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.to_lowercase().contains(&self.needle))
        }
    }

    fn push(&mut self, path: &Path) {
        if let Some(text) = path.to_str()
            && self.seen.insert(text.to_lowercase())
        {
            self.paths.push(text.into());
        }
    }

    fn finish(self, home: &Path, limit: usize) -> Vec<String> {
        let name = self.needle.rsplit('/').next().unwrap_or_default();
        rank_search_paths(self.paths, name, Some(home), limit.min(50))
    }

    // A shallow pass preserves top-level folders even on a very broad
    // indexed query. If indexing isn't available, continue breadth-first.
    fn walk(&mut self, roots: &[PathBuf], recursive: bool, cancelled: &dyn Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_millis(if recursive { 250 } else { 35 });
        let mut budget = if recursive { 24_000 } else { 2_000 };
        let mut queue: VecDeque<_> = roots.iter().map(|p| (p.clone(), 0)).collect();
        while let Some((dir, depth)) = queue.pop_front() {
            if cancelled() || Instant::now() >= deadline || self.paths.len() >= self.cap {
                return;
            }
            if !allows(&self.options, &dir, false)
                || !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
            {
                continue;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries {
                if budget == 0
                    || cancelled()
                    || Instant::now() >= deadline
                    || self.paths.len() >= self.cap
                {
                    return;
                }
                budget -= 1;
                let Ok(entry) = entry else { continue };
                let path = entry.path();
                let hit = self.matches(&path);
                let descend = recursive
                    && depth < 16
                    && queue.len() < 2048
                    && entry.file_type().is_ok_and(|ft| ft.is_dir());
                if (!hit && !descend) || !allows(&self.options, &path, false) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else { continue };
                if !visible(&meta, self.options.show_hidden) {
                    continue;
                }
                if hit {
                    self.push(&path);
                }
                if descend && meta.is_dir() {
                    queue.push_back((path, depth + 1));
                }
            }
        }
    }
}

#[cfg(windows)]
mod index {
    use super::*;
    use windows::Storage::{
        Search::{FolderDepth, IndexedState, IndexerOption, QueryOptions},
        StorageFolder,
    };
    use windows::core::{HSTRING, RuntimeType};
    use windows_future::{AsyncStatus, IAsyncOperation};

    fn wait<T: RuntimeType + 'static>(
        op: IAsyncOperation<T>,
        stop: &dyn Fn() -> bool,
    ) -> Option<T> {
        while op.Status().ok()? == AsyncStatus::Started {
            if stop() {
                let _ = op.Cancel();
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        op.GetResults().ok()
    }

    // Return None on WinRT/service errors, or false for incomplete coverage.
    pub(super) fn search(
        root: &Path,
        found: &mut Candidates,
        stop: &dyn Fn() -> bool,
    ) -> Option<bool> {
        let folder = wait(
            StorageFolder::GetFolderFromPathAsync(&HSTRING::from(root)).ok()?,
            stop,
        )?;
        let options = QueryOptions::new().ok()?;
        options.SetFolderDepth(FolderDepth::Deep).ok()?;
        options
            .SetIndexerOption(IndexerOption::OnlyUseIndexer)
            .ok()?;
        // AQS contains, with a single quoted literal. Quotes, wildcards and
        // stream separators were rejected before invoking the index.
        let name = found.needle.rsplit('/').next()?;
        let filter = format!("System.FileName:~=\"{name}\"");
        options
            .SetApplicationSearchFilter(&HSTRING::from(filter))
            .ok()?;
        let query = folder.CreateItemQueryWithOptions(&options).ok()?;
        let mut start = 0;
        let mut checked = HashSet::new();
        let root_depth = root.components().count();
        while !stop() && start < 1024 && found.paths.len() < found.cap {
            let page = wait(query.GetItemsAsync(start, 128).ok()?, stop)?;
            let count = page.Size().ok()?;
            for i in 0..count {
                if stop() || found.paths.len() >= found.cap {
                    return None;
                }
                let Ok(raw) = page.GetAt(i).and_then(|item| item.Path()) else {
                    continue;
                };
                let Ok(text) = String::from_utf16(&raw) else {
                    continue;
                };
                let path = Path::new(&text);
                if !found.matches(path) || !allows(&found.options, path, false) {
                    continue;
                }
                // An indexed record may be stale, or underneath a hidden
                // folder. Check each ancestor below the scope only once.
                if path
                    .ancestors()
                    .take_while(|p| p.components().count() > root_depth)
                    .all(|p| {
                        checked.contains(p)
                            || (!stop()
                                && p.symlink_metadata()
                                    .is_ok_and(|m| visible(&m, found.options.show_hidden))
                                && checked.insert(p.to_owned()))
                    })
                {
                    found.push(path);
                }
            }
            if count < 128 {
                break;
            }
            start += count;
        }
        if stop() {
            return None;
        }
        Some(wait(folder.GetIndexedStateAsync().ok()?, stop)? == IndexedState::FullyIndexed)
    }
}

#[cfg(windows)]
fn search(
    query: &str,
    home: &Path,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
    mut options: FileSearchOptions,
) -> Results {
    if is_path_query(query) {
        return browse_with_options(query, Some(home), limit, cancelled, &options);
    }
    if query.starts_with('\\') || query.contains([':', '"', '*', '?', '<', '>', '|']) {
        return Ok(Vec::new());
    }
    if options.scopes.is_empty() {
        options.scopes.push(home.to_owned());
    }
    let mut found = Candidates::new(&options, query, limit);
    let roots: Vec<_> = options
        .scopes
        .iter()
        .filter(|p| allows(&found.options, p, false))
        .map(|p| PathBuf::from(p.to_string_lossy().replace('/', "\\")))
        .collect();
    found.walk(&roots, false, cancelled);
    let deadline = Instant::now() + Duration::from_millis(650);
    let stop = || cancelled() || Instant::now() >= deadline;
    let mut fallback = Vec::new();
    for root in roots {
        if cancelled() || found.paths.len() >= found.cap {
            break;
        }
        if stop() || index::search(&root, &mut found, &stop) != Some(true) {
            fallback.push(root);
        }
    }
    found.walk(&fallback, true, cancelled);
    if cancelled() {
        return Err(failed());
    }
    Ok(found.finish(home, limit))
}

#[cfg(windows)]
pub fn windows_with_options(
    query: &str,
    home: &Path,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
    options: &FileSearchOptions,
) -> Results {
    validate(query, limit, cancelled)?;
    let (query, home, options) = (query.trim().to_owned(), home.to_owned(), options.clone());
    bounded(cancelled, move |stop| {
        search(&query, &home, limit, stop, options)
    })
}

fn bounded(
    cancelled: &dyn Fn() -> bool,
    work: impl FnOnce(&dyn Fn() -> bool) -> Results + Send + 'static,
) -> Results {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    // Even a local-looking drive may stall inside a filesystem or COM call.
    // Let the search lane move on; stalled workers keep their capacity slot.
    static CAPACITY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let permit = CAPACITY.try_acquire().map_err(|_| failed())?;
    let (tx, rx) = mpsc::sync_channel(1);
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let deadline = Instant::now() + Duration::from_secs(2);
    runtime()?.spawn_blocking(move || {
        let _permit = permit;
        let cancelled = || flag.load(Ordering::Relaxed) || Instant::now() >= deadline;
        let _ = tx.send(work(&cancelled));
    });
    while !cancelled() && Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(10)) {
            Ok(result) if !cancelled() => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => break,
        }
    }
    stop.store(true, Ordering::Relaxed);
    Err(failed())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_releases_the_search_lane_during_a_blocked_native_call() {
        use std::sync::mpsc;
        let (started, active) = mpsc::channel();
        let (release, stalled) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let result = bounded(&|| active.try_recv().is_ok(), move |stop| {
            started.send(()).unwrap();
            let _ = stalled.recv_timeout(Duration::from_secs(3));
            done.send(stop()).unwrap();
            Ok(Vec::new())
        });
        assert!(result.is_err());
        // The worker is still in the call; another query can complete now.
        assert!(bounded(&|| false, |_| Ok(Vec::new())).is_ok());
        release.send(()).unwrap();
        assert!(finished.recv_timeout(Duration::from_secs(1)).unwrap());
    }

    #[test]
    fn drive_roots_and_partial_paths_are_distinct_from_devices_and_streams() {
        assert_eq!(browse_target("D:".into()).as_deref(), Some("D:/"));
        for valid in [
            r"C:\",
            "c:/Users/.",
            "C:/report.",
            r"d:\Music & Films\alb",
            "D:/CONcert",
        ] {
            assert_eq!(browse_target(valid.into()).as_deref(), Some(valid));
        }
        for invalid in [
            "c:relative",
            "1:/",
            r"\rooted",
            r"\\server\share",
            r"\\?\C:\file",
            r"\\.\pipe\x",
            "C:/x/../y",
            "C:/foo:stream",
            "C:/bad./x",
            "C:/NUL.txt",
            "C:/aux",
            "C:/COM¹",
            "C:/lpt3.doc",
            "C:/a /b",
            "C:/a?b",
            "file:///C:/x",
        ] {
            assert_eq!(browse_target(invalid.into()), None, "{invalid}");
        }
    }

    #[test]
    fn fallback_respects_exclusions_before_limits_and_finds_partial_folders() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Work");
        let proposals = root.join("Client").join("Proposals");
        fs::create_dir_all(&proposals).unwrap();
        for name in [
            "Client/prop",
            "Client/proposal.TMP",
            ".Private/prop",
            "Cache/prop",
            "Old/prop",
        ] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let options = FileSearchOptions {
            scopes: vec![temp.path().join("WORK")],
            ignores: vec![
                "cache".into(),
                "*.tmp".into(),
                root.join("OLD").display().to_string(),
            ],
            ..Default::default()
        };
        let roots = [root.clone(), root.join("Client")];
        for query in ["PrOp", "client/PROp", r"client\prop"] {
            let mut found = Candidates::new(&options, query, 1);
            found.walk(&roots, true, &|| false);
            assert_eq!(found.paths.len(), 2, "{query}: {:?}", found.paths);
            assert_eq!(found.finish(temp.path(), 1), [proposals.to_str().unwrap()]);
        }
    }

    #[test]
    fn fallback_stops_at_capacity_or_cancellation_and_skips_directory_links() {
        let root = tempfile::tempdir().unwrap();
        for i in 0..24 {
            fs::write(root.path().join(format!("match-{i}")), "").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.path(), root.path().join("match-link")).unwrap();
        let roots = [root.path().to_owned()];
        let options = FileSearchOptions {
            scopes: roots.to_vec(),
            ..Default::default()
        };
        let mut found = Candidates::new(&options, "match", 1);
        let calls = std::cell::Cell::new(0);
        found.walk(&roots, true, &|| {
            calls.set(calls.get() + 1);
            calls.get() > 6
        });
        assert!(!found.paths.is_empty() && found.paths.len() <= 5);
        found.cap = 8;
        found.walk(&roots, true, &|| false);
        assert_eq!(found.paths.len(), 8);
        found.cap = 150;
        found.walk(&roots, true, &|| false);
        assert_eq!(found.paths.len(), 24);
    }

    #[cfg(windows)]
    #[test]
    fn windows_browse_supports_both_separators_and_hidden_attributes() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;

        let temp = tempfile::tempdir().unwrap();
        let docs = temp.path().join("Documents");
        fs::create_dir(&docs).unwrap();
        fs::write(docs.join("Report.doc"), "").unwrap();
        fs::write(docs.join("report.tmp"), "").unwrap();
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .attributes(FILE_ATTRIBUTE_HIDDEN.0)
            .open(docs.join("report-hidden"))
            .unwrap();
        let options = FileSearchOptions {
            scopes: vec![temp.path().to_owned()],
            ignores: vec!["*.TMP".into()],
            ..Default::default()
        };
        let browse = |q| windows_with_options(q, temp.path(), 50, &|| false, &options).unwrap();
        assert_eq!(browse(r"~\Doc"), [docs.display().to_string()]);
        let file = docs.join("Report.doc").display().to_string();
        for query in [
            r"~\Documents",
            "~/Documents/reP",
            r"~\Documents\report.",
            docs.to_str().unwrap(),
        ] {
            assert_eq!(browse(query), [file.clone()]);
        }
        assert!(browse(temp.path().parent().unwrap().to_str().unwrap()).is_empty());
    }
}
