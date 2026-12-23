//! Claude Code's session transcripts on disk, for `mcc transcripts`: which
//! sessions there are, whose, how big and when they were last active.
//!
//! Claude Code keeps a session of project directory `D` (its path with every
//! character but ASCII letters and digits turned into `-`) as
//! `projects/D/<id>.jsonl` (the conversation) and `projects/D/<id>/`, which
//! holds its details (subagent transcripts and spilled tool outputs, in
//! [`DETAILS`]) and now and then something a resumed session needs. Only names that
//! start with a session id (a UUID) are ever looked at: a project's
//! `memory/` and any file of the user's own are neither counted nor deleted.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::Metadata;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Result;
use chrono::{DateTime, Local, NaiveDate};
use walkdir::WalkDir;

use crate::config::Config;
use crate::fsutil;
use crate::paths::Paths;

/// The name `mcc transcripts` gives ~/.claude.
pub const DEFAULT_ACCOUNT: &str = "default";

/// The folders of a session's directory that hold its details. Claude Code
/// puts images MCP tools returned and very long messages of the user in
/// `tool-results/` too. A session still resumes without them.
pub const DETAILS: [&str; 2] = ["subagents", "tool-results"];

/// A session active this recently is never deleted: it may be running where
/// Claude Code's list of sessions doesn't show it.
pub const RECENT: Duration = Duration::from_secs(60 * 60);

/// One `projects/` directory: an account's own, or the one several accounts
/// share (`mcc share`), which is counted once.
#[derive(Debug, Clone)]
pub struct Store {
    pub accounts: Vec<String>,
    /// Their config directories, in the same order.
    pub config_dirs: Vec<PathBuf>,
    /// The directory itself, symlinks resolved.
    pub projects: PathBuf,
}

impl Store {
    /// "work", or "work + lab" when they share it.
    pub fn label(&self) -> String {
        self.accounts.join(" + ")
    }
}

#[derive(Debug, Clone)]
pub struct Session {
    /// Index in [`Scan::stores`].
    pub store: usize,
    /// The project's directory name under `projects/`.
    pub project_dir: String,
    pub id: String,
    /// The newest modification time of its files.
    pub last: SystemTime,
    /// Disk space of all its files.
    pub bytes: u64,
    /// The part of `bytes` that is details ([`DETAILS`]).
    pub details: u64,
}

#[derive(Debug, Default)]
pub struct Scan {
    pub stores: Vec<Store>,
    pub sessions: Vec<Session>,
    /// Project directory name → the project's path, where a transcript
    /// tells it.
    project_paths: HashMap<String, String>,
    /// Files and directories that could not be read, so are not counted.
    pub unreadable: usize,
}

impl Scan {
    /// The project's path, else Claude Code's name for it.
    pub fn project<'a>(&'a self, s: &'a Session) -> &'a str {
        self.project_paths
            .get(&s.project_dir)
            .unwrap_or(&s.project_dir)
    }

    pub fn store(&self, s: &Session) -> &Store {
        &self.stores[s.store]
    }
}

/// The transcript directories of the default profile and every mcc profile,
/// one entry per real directory.
pub fn stores(paths: &Paths, cfg: &Config) -> Vec<Store> {
    let all = std::iter::once((DEFAULT_ACCOUNT, &paths.default_dir))
        .chain(cfg.profiles.iter().map(|(name, p)| (name.as_str(), &p.dir)));
    let mut out: Vec<Store> = Vec::new();
    for (name, dir) in all {
        // Missing: an account that never had a session.
        let Ok(projects) = dir.join("projects").canonicalize() else {
            continue;
        };
        match out.iter_mut().find(|s| s.projects == projects) {
            Some(s) => {
                s.accounts.push(name.to_string());
                s.config_dirs.push(dir.clone());
            }
            None => out.push(Store {
                accounts: vec![name.to_string()],
                config_dirs: vec![dir.clone()],
                projects,
            }),
        }
    }
    out
}

/// Every session in `stores`. Symlinks below a store are never followed.
pub fn scan(stores: Vec<Store>) -> Scan {
    let mut out = Scan::default();
    for (i, store) in stores.iter().enumerate() {
        let Ok(dirs) = std::fs::read_dir(&store.projects) else {
            out.unreadable += 1;
            continue;
        };
        for dir in dirs.flatten() {
            if dir.file_type().is_ok_and(|t| t.is_dir()) {
                scan_project(&mut out, i, &dir.path(), None);
            }
        }
    }
    out.stores = stores;
    out
}

/// The sessions of the project directory `dir`, or `only` the one with this id.
fn scan_project(out: &mut Scan, store: usize, dir: &Path, only: Option<&str>) {
    let Some(project_dir) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return;
    };
    let mut found: BTreeMap<String, Session> = BTreeMap::new();
    let mut transcripts: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in WalkDir::new(dir)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            e.depth() != 1
                || session_id(&e.file_name().to_string_lossy())
                    .is_some_and(|id| only.is_none_or(|o| o == id))
        })
    {
        let Ok(entry) = entry else {
            out.unreadable += 1;
            continue;
        };
        if entry.file_type().is_dir() {
            continue;
        }
        let Some(top) = entry
            .path()
            .strip_prefix(dir)
            .ok()
            .and_then(|p| p.components().next())
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
        else {
            continue;
        };
        let Some(id) = session_id(&top) else { continue };
        let Some((meta, modified)) = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok().map(|t| (m, t)))
        else {
            out.unreadable += 1;
            continue;
        };
        let bytes = disk_bytes(&meta);
        let conversation = entry.depth() == 1 && top == format!("{id}.jsonl");
        if conversation {
            transcripts.push((modified, entry.path().to_path_buf()));
        }
        let s = found.entry(id.to_string()).or_insert_with(|| Session {
            store,
            project_dir: project_dir.clone(),
            id: id.to_string(),
            last: modified,
            bytes: 0,
            details: 0,
        });
        s.last = s.last.max(modified);
        s.bytes += bytes;
        if is_details(entry.path().strip_prefix(dir.join(id)).ok()) {
            s.details += bytes;
        }
    }
    out.sessions.extend(found.into_values());
    if only.is_some() {
        return;
    }
    if let Entry::Vacant(e) = out.project_paths.entry(project_dir) {
        transcripts.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
        if let Some(path) = transcripts
            .iter()
            .take(3)
            .find_map(|(_, p)| recorded_path(p, e.key()))
        {
            e.insert(path);
        }
    }
}

/// Whether a path below a session's directory is one of its details.
fn is_details(below: Option<&Path>) -> bool {
    below
        .and_then(|p| p.components().next())
        .is_some_and(|c| DETAILS.iter().any(|d| c.as_os_str() == *d))
}

/// The local calendar day `t` falls on.
pub fn day(t: SystemTime) -> NaiveDate {
    DateTime::<Local>::from(t).date_naive()
}

/// Which project `--project` means.
#[derive(Debug, Clone)]
pub enum ProjectMatch {
    /// The project at one of these paths (as given, and with symlinks
    /// resolved).
    Path(Vec<String>),
    /// Every project whose folder has this name.
    Name(String),
}

impl ProjectMatch {
    pub fn matches(&self, scan: &Scan, s: &Session) -> bool {
        let project = scan.project(s);
        match self {
            Self::Path(paths) => paths
                .iter()
                .any(|p| p == project || encode_project(p) == s.project_dir),
            Self::Name(name) => {
                name == project || Path::new(project).file_name().is_some_and(|f| f == &**name)
            }
        }
    }
}

/// What the filter options select: a session every given one matches, where
/// an option given several times matches any of its values.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub accounts: Vec<String>,
    pub projects: Vec<ProjectMatch>,
    pub older_than: Option<Duration>,
    pub since: Option<NaiveDate>,
    pub until: Option<NaiveDate>,
    pub larger_than: Option<u64>,
    /// Session ids, or their first characters.
    pub sessions: Vec<String>,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty()
            && self.projects.is_empty()
            && self.older_than.is_none()
            && self.since.is_none()
            && self.until.is_none()
            && self.larger_than.is_none()
            && self.sessions.is_empty()
    }

    pub fn matches(&self, scan: &Scan, s: &Session, now: SystemTime) -> bool {
        let of = &scan.store(s).accounts;
        (self.accounts.is_empty() || self.accounts.iter().any(|a| of.contains(a)))
            && (self.projects.is_empty() || self.projects.iter().any(|p| p.matches(scan, s)))
            && (self.sessions.is_empty()
                || self.sessions.iter().any(|id| s.id.starts_with(id.as_str())))
            && self
                .older_than
                .is_none_or(|age| idle(s.last, now).is_some_and(|i| i > age))
            && self.since.is_none_or(|d| day(s.last) >= d)
            && self.until.is_none_or(|d| day(s.last) <= d)
            && self.larger_than.is_none_or(|b| s.bytes > b)
    }
}

/// How long ago `last` was; `None` when it is in the future (a clock that
/// changed), which counts as just now.
fn idle(last: SystemTime, now: SystemTime) -> Option<Duration> {
    now.duration_since(last).ok()
}

/// `12h`, `14d`, `2w` or `3m` (months of 30 days).
pub fn parse_age(text: &str) -> std::result::Result<Duration, String> {
    let err = || "expected a number and h, d, w or m, such as 14d, 2w or 3m (months)".to_string();
    let unit = text.chars().last().ok_or_else(err)?;
    let hours: u64 = match unit.to_ascii_lowercase() {
        'h' => 1,
        'd' => 24,
        'w' => 24 * 7,
        'm' => 24 * 30,
        _ => return Err(err()),
    };
    let n: u32 = text[..text.len() - unit.len_utf8()]
        .parse()
        .map_err(|_| err())?;
    if n == 0 {
        return Err("must be more than 0".into());
    }
    Ok(Duration::from_secs(u64::from(n) * hours * 3600))
}

/// `500KB`, `100MB`, `1.5GB` (powers of 1024, as mcc shows sizes).
pub fn parse_size(text: &str) -> std::result::Result<u64, String> {
    let err = || "expected a number and KB, MB or GB, such as 100MB or 1.5GB".to_string();
    let upper = text.to_ascii_uppercase();
    let split = upper
        .find(|c: char| c.is_ascii_alphabetic())
        .ok_or_else(err)?;
    let (number, unit) = upper.split_at(split);
    let scale: f64 = match unit {
        "K" | "KB" => 1024.0,
        "M" | "MB" => 1024.0 * 1024.0,
        "G" | "GB" => 1024.0 * 1024.0 * 1024.0,
        _ => return Err(err()),
    };
    let n: f64 = number.trim().parse().map_err(|_| err())?;
    if !n.is_finite() || n < 0.0 {
        return Err(err());
    }
    Ok((n * scale) as u64)
}

/// `YYYY-MM-DD`.
pub fn parse_date(text: &str) -> std::result::Result<NaiveDate, String> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map_err(|_| "expected a date such as 2026-12-31".to_string())
}

/// The first characters of a session id, at least 8, so a slip of the
/// finger can't match many.
pub fn parse_session(text: &str) -> std::result::Result<String, String> {
    let id = text.to_ascii_lowercase();
    if (8..=36).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        Ok(id)
    } else {
        Err("expected a session id, or at least its first 8 characters".into())
    }
}

/// Why a session is not deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    Running,
    /// Active within [`RECENT`].
    Recent,
}

/// The sessions Claude Code has running in some config directories.
#[derive(Debug, Default)]
pub struct Live {
    ids: HashSet<String>,
    /// The start of the oldest running Claude Code whose session can't be
    /// told: any session active since may be its.
    unknown_since: Option<SystemTime>,
}

impl Live {
    /// From `sessions/<pid>.json`, which Claude Code keeps while a session
    /// runs. A process with only its `<pid>.….key` file, or a file that
    /// doesn't read, is running a session mcc can't name.
    pub fn read(config_dirs: &[PathBuf]) -> Self {
        let mut live = Self::default();
        for dir in config_dirs {
            let Ok(files) = std::fs::read_dir(dir.join("sessions")) else {
                continue;
            };
            let mut unknown: HashMap<i32, SystemTime> = HashMap::new();
            let mut known: HashSet<i32> = HashSet::new();
            for f in files.flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                let Some(pid) = name.split('.').next().and_then(|p| p.parse().ok()) else {
                    continue;
                };
                if !is_alive(pid) {
                    continue;
                }
                let id = (name == format!("{pid}.json"))
                    .then(|| std::fs::read(f.path()).ok())
                    .flatten()
                    .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                    .and_then(|v| Some(v.get("sessionId")?.as_str()?.to_string()));
                if let Some(id) = id {
                    live.ids.insert(id);
                    known.insert(pid);
                } else {
                    // When the file was made, should it be written again.
                    let since = f
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok().into_iter().chain(m.created()).min())
                        .unwrap_or(SystemTime::UNIX_EPOCH);
                    let t = unknown.entry(pid).or_insert(since);
                    *t = since.min(*t);
                }
            }
            let oldest = unknown
                .into_iter()
                .filter(|(pid, _)| !known.contains(pid))
                .map(|(_, t)| t)
                .min();
            live.unknown_since = live.unknown_since.into_iter().chain(oldest).min();
        }
        live
    }

    /// Why `s` must be kept, if it must.
    pub fn keeps(&self, s: &Session, now: SystemTime) -> Option<Kept> {
        if self.ids.contains(&s.id) || self.unknown_since.is_some_and(|t| s.last >= t) {
            Some(Kept::Running)
        } else if idle(s.last, now).is_none_or(|i| i < RECENT) {
            Some(Kept::Recent)
        } else {
            None
        }
    }
}

/// Whether process `pid` runs, whoever owns it.
#[cfg(unix)]
fn is_alive(pid: i32) -> bool {
    // SAFETY: signal 0 sends nothing, it only checks the process exists. A
    // pid of 0 or less would mean a group of processes.
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

#[cfg(not(unix))]
fn is_alive(_: i32) -> bool {
    true
}

/// What [`delete`] did with a session.
#[derive(Debug, PartialEq, Eq)]
pub enum Deleted {
    /// The disk space freed.
    Freed(u64),
    /// Left alone: it started, or was used, since the scan.
    Kept(Kept),
    /// Nothing of it was left.
    Gone,
}

/// Delete session `s`, or with `details_only` just its details. It is looked
/// at again first, so one resumed since the scan is kept.
///
/// A whole session goes with what Claude Code keeps for it elsewhere (undo
/// snapshots, task list, debug log), its conversation last: a deletion cut
/// short leaves a session mcc still lists, to be deleted again.
pub fn delete(store: &Store, s: &Session, details_only: bool) -> Result<Deleted> {
    let project = store.projects.join(&s.project_dir);
    let mut seen = Scan::default();
    scan_project(&mut seen, s.store, &project, Some(&s.id));
    let Some(now) = seen.sessions.into_iter().find(|n| n.id == s.id) else {
        return Ok(Deleted::Gone);
    };
    if let Some(why) = Live::read(&store.config_dirs).keeps(&now, SystemTime::now()) {
        return Ok(Deleted::Kept(why));
    }
    let dir = project.join(&s.id);
    // Never through a symlink in the session's place.
    let real_dir = std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir());
    if details_only {
        if real_dir {
            for d in DETAILS {
                fsutil::remove_any(&dir.join(d))?;
            }
            // Fails when it holds anything else, which stays.
            let _ = std::fs::remove_dir(&dir);
        }
        return Ok(Deleted::Freed(now.details));
    }
    fsutil::remove_any(&dir)?;
    for config in &store.config_dirs {
        for kind in ["file-history", "tasks", "session-env"] {
            fsutil::remove_any(&config.join(kind).join(&s.id))?;
        }
        fsutil::remove_any(&config.join("debug").join(format!("{}.txt", s.id)))?;
    }
    let conversation = format!("{}.jsonl", s.id);
    for entry in std::fs::read_dir(&project)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if session_id(&name) == Some(&*s.id) && name != conversation {
            fsutil::remove_any(&entry.path())?;
        }
    }
    fsutil::remove_any(&project.join(conversation))?;
    // The project's folder too once empty; its memory keeps it.
    let _ = std::fs::remove_dir(&project);
    Ok(Deleted::Freed(now.bytes))
}

/// The session id `name` starts with: a lowercase UUID that is the whole
/// name or is followed by a `.`.
fn session_id(name: &str) -> Option<&str> {
    let id = name.get(..36)?;
    let uuid = id.bytes().enumerate().all(|(i, b)| match i {
        8 | 13 | 18 | 23 => b == b'-',
        _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
    });
    (uuid && matches!(name.as_bytes().get(36), None | Some(b'.'))).then_some(id)
}

/// The space the file takes on disk (what deleting it frees), not its length.
#[cfg(unix)]
fn disk_bytes(meta: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks() * 512
}

#[cfg(not(unix))]
fn disk_bytes(meta: &Metadata) -> u64 {
    meta.len()
}

/// Claude Code's directory name for the project at `path` (JavaScript counts
/// UTF-16 units, so a character outside the BMP becomes two dashes).
pub fn encode_project(path: &str) -> String {
    path.encode_utf16()
        .map(|u| match u8::try_from(u) {
            Ok(b) if b.is_ascii_alphanumeric() => b as char,
            _ => '-',
        })
        .collect()
}

/// The working directory the transcript records near its start, when it is
/// the one `project_dir` stands for (a session may have moved since). A name
/// Claude Code shortened (over 200 characters) is matched by its start.
fn recorded_path(transcript: &Path, project_dir: &str) -> Option<String> {
    const LINES: usize = 60;
    const BYTES: u64 = 4 * 1024 * 1024;
    const SHORTENED: usize = 200;
    let file = std::fs::File::open(transcript).ok()?;
    BufReader::new(file.take(BYTES))
        .lines()
        .take(LINES)
        .map_while(Result::ok)
        .filter_map(|l| {
            let v: serde_json::Value = serde_json::from_str(&l).ok()?;
            Some(v.get("cwd")?.as_str()?.to_string())
        })
        .find(|cwd| {
            let name = encode_project(cwd);
            name == project_dir
                || (name.len() > SHORTENED
                    && project_dir.len() > SHORTENED
                    && project_dir.get(..SHORTENED) == name.get(..SHORTENED))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0a0a0a0a-1111-4222-8333-444444444444";
    const B: &str = "0b0b0b0b-1111-4222-8333-444444444444";

    fn put(root: &Path, rel: &str, bytes: usize) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![b'x'; bytes]).unwrap();
    }

    fn store(projects: &Path) -> Store {
        Store {
            accounts: vec!["work".into()],
            config_dirs: vec![projects.parent().unwrap().to_path_buf()],
            projects: projects.to_path_buf(),
        }
    }

    #[test]
    fn session_ids() {
        assert_eq!(session_id(A), Some(A));
        assert_eq!(session_id(&format!("{A}.jsonl")), Some(A));
        assert_eq!(session_id(&format!("{A}.orphaned-1-x.jsonl")), Some(A));
        for name in [
            "memory",
            "NOTES.md",
            "",
            "session1.jsonl",
            &format!("{A}x"),
            &A.to_uppercase(),
            "ééééééééééééééééééééééééééééééééééééé",
        ] {
            assert_eq!(session_id(name), None, "{name}");
        }
    }

    #[test]
    fn a_session_is_its_transcript_and_its_folder() {
        let d = tempfile::tempdir().unwrap();
        let projects = d.path().join("projects");
        put(&projects, &format!("-p/{A}.jsonl"), 10_000);
        put(
            &projects,
            &format!("-p/{A}/subagents/agent-1.jsonl"),
            50_000,
        );
        put(&projects, &format!("-p/{A}/tool-results/b.txt"), 20_000);
        put(&projects, &format!("-p/{B}.jsonl"), 10_000);
        put(&projects, "-p/memory/MEMORY.md", 90_000);
        put(&projects, "-p/NOTES.md", 90_000);
        put(&projects, "stray.txt", 90_000);
        let scan = scan(vec![store(&projects)]);
        assert_eq!(scan.unreadable, 0);
        let ids: Vec<&str> = scan.sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, [A, B]);
        let a = &scan.sessions[0];
        // Disk blocks: at least the length, and not the 90 kB of memory.
        assert!((70_000..90_000).contains(&a.details), "{a:?}");
        assert!((80_000..110_000).contains(&a.bytes), "{a:?}");
        assert_eq!(scan.sessions[1].details, 0);
        assert_eq!(scan.project(a), "-p", "no transcript tells the path");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_followed() {
        let d = tempfile::tempdir().unwrap();
        let (projects, outside) = (d.path().join("projects"), d.path().join("outside"));
        put(&outside, &format!("{A}/big.txt"), 500_000);
        put(&projects, &format!("-p/{B}.jsonl"), 10);
        std::os::unix::fs::symlink(&outside, projects.join("-linked")).unwrap();
        std::os::unix::fs::symlink(outside.join(A), projects.join("-p").join(A)).unwrap();
        let scan = scan(vec![store(&projects)]);
        assert!(scan.sessions.iter().all(|s| s.project_dir == "-p"));
        assert!(scan.sessions.iter().all(|s| s.bytes < 100_000));
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_folder_is_counted_and_skipped() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let projects = d.path().join("projects");
        put(&projects, &format!("-p/{A}.jsonl"), 10);
        put(&projects, &format!("-p/{B}/subagents/a.jsonl"), 10);
        let locked = projects.join("-p").join(B);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads it anyway.
        let blocked = std::fs::read_dir(&locked).is_err();
        let scan = scan(vec![store(&projects)]);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(scan.sessions.iter().any(|s| s.id == A));
        assert_eq!(scan.unreadable, usize::from(blocked));
    }

    #[test]
    fn project_paths_come_from_the_transcripts() {
        let d = tempfile::tempdir().unwrap();
        let projects = d.path().join("projects");
        let dir = projects.join("-u-my-app-v2");
        std::fs::create_dir_all(&dir).unwrap();
        // The first cwd is another folder's (the session moved): skipped.
        std::fs::write(
            dir.join(format!("{A}.jsonl")),
            "{\"type\":\"summary\"}\nnot json\n{\"cwd\":\"/elsewhere\"}\n{\"cwd\":\"/u/my app.v2\"}\n",
        )
        .unwrap();
        let scan = scan(vec![store(&projects)]);
        assert_eq!(scan.project(&scan.sessions[0]), "/u/my app.v2");
        assert_eq!(encode_project("/u/my app.v2"), "-u-my-app-v2");
        assert_eq!(encode_project("/é😀"), "----");
    }

    #[cfg(unix)]
    #[test]
    fn accounts_sharing_a_store_are_one() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path().canonicalize().unwrap());
        let shared = paths.shared_projects_dir();
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::create_dir_all(paths.default_dir.join("projects")).unwrap();
        let mut toml = String::new();
        for name in ["lab", "solo", "work"] {
            let dir = paths.profile_dir(name);
            std::fs::create_dir_all(&dir).unwrap();
            if name != "solo" {
                std::os::unix::fs::symlink(&shared, dir.join("projects")).unwrap();
            }
            toml.push_str(&format!(
                "[profiles.{name}]\ndir = {:?}\nmode = \"fresh\"\ncreated_at = \"2026-01-01T00:00:00Z\"\n",
                dir.display().to_string()
            ));
        }
        let cfg = Config::parse(&toml).unwrap();
        let labels: Vec<String> = stores(&paths, &cfg).iter().map(Store::label).collect();
        // `solo` has no projects/ yet.
        assert_eq!(labels, ["default", "lab + work"]);
    }

    #[test]
    fn ages_sizes_dates_and_ids() {
        let days = |n: u64| Ok(Duration::from_secs(n * 86_400));
        assert_eq!(parse_age("14d"), days(14));
        assert_eq!(parse_age("2W"), days(14));
        assert_eq!(parse_age("3m"), days(90));
        assert_eq!(parse_age("12h"), Ok(Duration::from_secs(43_200)));
        for bad in [
            "",
            "d",
            "14",
            "0d",
            "-1d",
            "1.5d",
            "14 days",
            "9é",
            "99999999999d",
        ] {
            assert!(parse_age(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_size("100MB"), Ok(100 << 20));
        assert_eq!(parse_size("1.5g"), Ok(3 << 29));
        assert_eq!(parse_size("2 KB"), Ok(2048));
        for bad in ["", "100", "MB", "-1MB", "1TB", "1e3MB", "NaNMB", "infMB"] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
        assert!(parse_date("2026-12-31").is_ok());
        for bad in ["2026-13-01", "31/12/2026", "yesterday"] {
            assert!(parse_date(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_session(&A.to_uppercase()), Ok(A.to_string()));
        for bad in ["", "0a0a", "not-an-id!", &format!("{A}0")] {
            assert!(parse_session(bad).is_err(), "{bad}");
        }
    }

    /// Age and date limits at their edges.
    #[test]
    fn filter_edges() {
        let d = tempfile::tempdir().unwrap();
        let projects = d.path().join("projects");
        put(&projects, &format!("-u-app/{A}.jsonl"), 10_000);
        let scan = scan(vec![store(&projects)]);
        let s = &scan.sessions[0];
        let hit = |f: Filter, now| f.matches(&scan, s, now);
        let age = Duration::from_secs(1000);
        let older = Filter {
            older_than: Some(age),
            ..Filter::default()
        };
        assert!(!hit(older.clone(), s.last + age));
        assert!(hit(older.clone(), s.last + age + Duration::from_secs(1)));
        assert!(!hit(older, s.last - age), "a time in the future is not old");
        let (today, now) = (day(s.last), s.last);
        for (since, until, want) in [
            (Some(today), Some(today), true),
            (today.succ_opt(), None, false),
            (None, today.pred_opt(), false),
        ] {
            let f = Filter {
                since,
                until,
                ..Filter::default()
            };
            assert_eq!(hit(f, now), want, "{since:?} {until:?}");
        }
        let larger = |b| Filter {
            larger_than: Some(b),
            ..Filter::default()
        };
        assert!(hit(larger(s.bytes - 1), now) && !hit(larger(s.bytes), now));
        let project = |p| Filter {
            projects: vec![p],
            ..Filter::default()
        };
        assert!(hit(project(ProjectMatch::Path(vec!["/u/app".into()])), now));
        assert!(!hit(project(ProjectMatch::Path(vec!["/u".into()])), now));
        assert!(Filter::default().is_empty() && hit(Filter::default(), now));
    }

    #[cfg(unix)]
    #[test]
    fn running_and_recent_sessions_are_kept() {
        let d = tempfile::tempdir().unwrap();
        let dirs = [d.path().to_path_buf()];
        let now = SystemTime::now();
        let session = |id: &str, idle: u64| Session {
            store: 0,
            project_dir: "-p".into(),
            id: id.into(),
            last: now - Duration::from_secs(idle),
            bytes: 0,
            details: 0,
        };
        let me = std::process::id();
        let keeps = |s: &Session| Live::read(&dirs).keeps(s, now);
        assert_eq!(keeps(&session(A, 3601)), None);
        assert_eq!(keeps(&session(A, 3599)), Some(Kept::Recent));

        put(d.path(), "sessions/notes.txt", 1);
        std::fs::write(
            d.path().join(format!("sessions/{me}.json")),
            format!("{{\"sessionId\":\"{A}\"}}"),
        )
        .unwrap();
        put(d.path(), &format!("sessions/{me}.abc.key"), 1);
        // A crashed one's file: no such process.
        std::fs::write(
            d.path().join("sessions/2147483646.json"),
            format!("{{\"sessionId\":\"{B}\"}}"),
        )
        .unwrap();
        assert_eq!(keeps(&session(A, 9999)), Some(Kept::Running));
        assert_eq!(keeps(&session(B, 9999)), None);

        // Only a key file: any session active since it started may be its.
        std::fs::remove_file(d.path().join(format!("sessions/{me}.json"))).unwrap();
        std::fs::File::options()
            .write(true)
            .open(d.path().join(format!("sessions/{me}.abc.key")))
            .unwrap()
            .set_modified(now - Duration::from_secs(20_000))
            .unwrap();
        assert_eq!(keeps(&session(A, 9999)), Some(Kept::Running));
        assert_eq!(keeps(&session(A, 30_000)), None);
    }

    /// The scan is only a hint: `delete` looks again.
    #[test]
    fn a_session_used_since_the_scan_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let projects = d.path().join("projects");
        let rel = format!("-p/{A}.jsonl");
        put(&projects, &rel, 10);
        let store = store(&projects);
        let mut old = scan(vec![store.clone()]).sessions.remove(0);
        old.last = SystemTime::now() - Duration::from_secs(1_000_000);
        let got = delete(&store, &old, false).unwrap();
        assert_eq!(got, Deleted::Kept(Kept::Recent));
        assert!(projects.join(&rel).exists());
        std::fs::remove_file(projects.join(&rel)).unwrap();
        assert_eq!(delete(&store, &old, false).unwrap(), Deleted::Gone);
    }
}
