use super::*;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

const BRANCH: &str = "refs/heads/aerocast-settings";
const BASE: &str = "refs/aerocast/baseline";
const REMOTE: &str = "refs/aerocast/remote";
const LIMIT: u64 = 4096;

pub(super) struct Repo<'a> {
    path: &'a Path,
    cancelled: &'a dyn Fn() -> bool,
}

impl<'a> Repo<'a> {
    pub fn open(path: &'a Path, cancelled: &'a dyn Fn() -> bool) -> Result<Self, String> {
        let repo = Self { path, cancelled };
        if !path.is_absolute()
            || !path.join("HEAD").is_file()
            || repo.git(&["rev-parse", "--is-bare-repository"], "")?.trim() != "true"
        {
            return Err(SETUP.into());
        }
        Ok(repo)
    }

    pub fn baseline(&self) -> Result<Option<String>, String> {
        let id = self.git(&["for-each-ref", "--format=%(objectname)", BASE], "")?;
        if id.is_empty() {
            Ok(None)
        } else {
            oid(&id).map(Some)
        }
    }

    pub fn fetch(&self) -> Result<Option<String>, String> {
        let listing = self.git(&["ls-remote", "--refs", "origin", BRANCH], "")?;
        if parse_ls_remote(&listing)?.is_none() {
            return Ok(None);
        }
        let refspec = format!("+{BRANCH}:{REMOTE}");
        self.git(
            &[
                "fetch",
                "--no-tags",
                "--no-prune",
                "--no-write-fetch-head",
                "--no-recurse-submodules",
                "origin",
                &refspec,
            ],
            "",
        )?;
        let resolved = self.git(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{REMOTE}^{{commit}}"),
            ],
            "",
        )?;
        oid(&resolved).map(Some)
    }

    pub fn require_ancestor(&self, base: &str, head: &str) -> Result<(), String> {
        self.git(&["merge-base", "--is-ancestor", base, head], "")
            .map_err(|_| {
                "Git settings history diverged; review origin before syncing".to_string()
            })?;
        Ok(())
    }

    pub fn snapshot(&self, commit: &str) -> Result<String, String> {
        let tree = self.git(&["ls-tree", commit], "")?;
        let blob = tree
            .strip_prefix("100644 blob ")
            .and_then(|s| s.strip_suffix("\tsettings.toml\n"))
            .ok_or("Expected only settings.toml on the Git settings branch")?;
        let id = oid(blob)?;
        self.git(&["cat-file", "blob", &id], "")
    }

    pub fn publish(&self, settings: &str, parent: Option<&str>) -> Result<String, String> {
        let blob = oid(&self.git(&["hash-object", "-w", "--stdin"], settings)?)?;
        let tree = oid(&self.git(&["mktree"], &format!("100644 blob {blob}\tsettings.toml\n"))?)?;
        let mut args = vec!["commit-tree", &tree, "-m", "Sync AeroCast preferences"];
        if let Some(id) = parent {
            args.extend(["-p", id]);
        }
        let commit = oid(&self.git(&args, "")?)?;
        self.git(
            &[
                "push",
                "--no-follow-tags",
                "--recurse-submodules=no",
                "origin",
                &format!("{commit}:{BRANCH}"),
            ],
            "",
        )?;
        Ok(commit)
    }

    pub fn remember(&self, commit: &str, previous: Option<&str>) -> Result<(), String> {
        self.git(&["update-ref", BASE, commit, previous.unwrap_or("")], "")?;
        Ok(())
    }

    // Avoid passing remote URLs, stderr, or Git credentials through the UI.
    fn git(&self, args: &[&str], input: &str) -> Result<String, String> {
        let failure = format!(
            "Git {} failed. Check origin, authentication and branch state, then retry.",
            args[0]
        );
        let mut cmd = Command::new("git");
        for key in [
            "GIT_DIR",
            "GIT_COMMON_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        ] {
            cmd.env_remove(key);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let child = cmd
            .current_dir(self.path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_AUTHOR_NAME", "AeroCast")
            .env("GIT_AUTHOR_EMAIL", "settings@aerocast.invalid")
            .env("GIT_COMMITTER_NAME", "AeroCast")
            .env("GIT_COMMITTER_EMAIL", "settings@aerocast.invalid")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "push.gpgSign=false",
                "-c",
                "protocol.ext.allow=never",
                "-c",
                "transfer.fsckObjects=true",
            ])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if (self.cancelled)() {
            return Err("Cancelled".into());
        }
        let mut process = child
            .spawn()
            .map_err(|_| "Cannot start Git; check installation and repository")?;
        #[cfg(unix)]
        let group = rustix::process::Pid::from_raw(process.id() as i32);
        let stdout = process.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut output = String::new();
            stdout
                .take(LIMIT + 1)
                .read_to_string(&mut output)
                .map(|_| output)
        });
        let start = Instant::now();
        let result = (|| {
            process
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .map_err(|_| failure.clone())?;
            loop {
                if (self.cancelled)() {
                    return Err("Cancelled".into());
                }
                if start.elapsed() > Duration::from_secs(30) {
                    return Err("Git timed out".into());
                }
                if let Some(status) = process.try_wait().map_err(|_| failure.clone())? {
                    if !status.success() {
                        return Err(failure.clone());
                    }
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        })();
        if let Err(error) = result {
            #[cfg(unix)]
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = process.kill();
            let _ = process.wait();
            let _ = reader.join();
            return Err(error);
        }
        let output = reader
            .join()
            .map_err(|_| failure.clone())?
            .map_err(|_| failure)?;
        if output.len() as u64 > LIMIT {
            return Err("Oversized Git settings data".into());
        }
        Ok(output)
    }
}

pub(super) fn parse_ls_remote(listing: &str) -> Result<Option<String>, String> {
    let mut matched = None;
    for line in listing.lines().filter(|l| !l.trim().is_empty()) {
        let (raw_oid, raw_ref) = line.split_once('\t').ok_or("Invalid Git listing")?;
        if raw_ref.trim() == BRANCH {
            let commit = oid(raw_oid)?;
            if matched.replace(commit).is_some() {
                return Err("Ambiguous remote settings branch".into());
            }
        }
    }
    Ok(matched)
}

fn oid(raw: &str) -> Result<String, String> {
    let id = raw.trim();
    if !matches!(id.len(), 40 | 64) || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Invalid Git object ID".into());
    }
    Ok(id.into())
}
