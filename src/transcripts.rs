//! Claude Code's session transcripts on disk, for `mcc transcripts`: which
//! sessions there are, whose, how big and when they were last active.
//!
//! Claude Code keeps a session of project directory `D` (its path with every
//! character but ASCII letters and digits turned into `-`) as
//! `projects/D/<id>.jsonl` (the conversation) and `projects/D/<id>/` (its
//! details: subagent transcripts and spilled tool outputs). Only names that
//! start with a session id (a UUID) are ever looked at: a project's
//! `memory/` and any file of the user's own are neither counted nor deleted.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::fs::Metadata;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use walkdir::WalkDir;

use crate::config::Config;
use crate::paths::Paths;

/// The name `mcc transcripts` gives ~/.claude.
pub const DEFAULT_ACCOUNT: &str = "default";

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
    #[allow(dead_code)] // the session view and `clean` read it
    pub id: String,
    /// The newest modification time of its files.
    pub last: SystemTime,
    /// Disk space of all its files.
    pub bytes: u64,
    /// The part of `bytes` that is details (everything but the conversation).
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
                scan_project(&mut out, i, &dir.path());
            }
        }
    }
    out.stores = stores;
    out
}

fn scan_project(out: &mut Scan, store: usize, dir: &Path) {
    let Some(project_dir) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return;
    };
    let mut found: BTreeMap<String, Session> = BTreeMap::new();
    let mut transcripts: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in WalkDir::new(dir)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() != 1 || session_id(&e.file_name().to_string_lossy()).is_some())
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
        // A transcript Claude Code set aside (`<id>.orphaned-….jsonl`) is
        // conversation too: only the session's folder is details.
        if entry.depth() > 1 {
            s.details += bytes;
        }
    }
    out.sessions.extend(found.into_values());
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
}
