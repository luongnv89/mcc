//! `mcc transcripts`: what session transcripts take on disk.

mod common;

use std::time::{Duration, SystemTime};

use common::{Sandbox, stdout_of, with_profile};
use predicates::prelude::*;

const KB: usize = 1024;
const DAY: u64 = 86_400;

/// The session id made of digit `n`.
fn id(n: u8) -> String {
    let d = |len: usize| char::from(b'0' + n).to_string().repeat(len);
    format!("{}-{}-{}-{}-{}", d(8), d(4), d(4), d(4), d(12))
}

/// `bytes` long, last modified `age` seconds ago.
fn put(sb: &Sandbox, rel: &str, bytes: usize, age: u64) {
    sb.write(rel, &"x".repeat(bytes));
    set_age(sb, rel, age);
}

fn set_age(sb: &Sandbox, rel: &str, age: u64) {
    std::fs::File::options()
        .write(true)
        .open(sb.path(rel))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(age))
        .unwrap();
}

/// A session of `dir` (a config directory) in project /src/`project`: `talk`
/// kB of conversation and `details` kB of subagents and tool outputs.
fn session(sb: &Sandbox, dir: &str, project: &str, n: u8, talk: usize, details: usize, age: u64) {
    let at = format!("{dir}/projects/-src-{project}/{}", id(n));
    let head = format!("{{\"cwd\":\"/src/{project}\"}}\n");
    let transcript = format!("{at}.jsonl");
    sb.write(&transcript, &(head + &"x".repeat(talk * KB - 100)));
    set_age(sb, &transcript, age);
    if details > 0 {
        let half = details * KB / 2;
        put(sb, &format!("{at}/subagents/agent-1.jsonl"), half, age);
        put(sb, &format!("{at}/tool-results/a.txt"), half, age);
    }
}

const WORK: &str = ".mcc/profiles/work";
const LAB: &str = ".mcc/profiles/lab";

/// The default account and two profiles, `work` and `lab`:
///
/// | id | account | project | kB        | age     |
/// |----|---------|---------|-----------|---------|
/// | 1  | work    | app     | 400 + 1600| 20 days |
/// | 2  | work    | site    | 400       | 2 days  |
/// | 3  | lab     | app     | 800       | 40 days |
/// | 4  | default | notes   | 200 + 200 | 9 days  |
fn sandbox() -> Sandbox {
    let sb = Sandbox::new();
    sb.write(".claude/settings.json", "{}");
    with_profile(&sb, "work", "--fresh");
    with_profile(&sb, "lab", "--fresh");
    session(&sb, WORK, "app", 1, 400, 1600, 20 * DAY);
    session(&sb, WORK, "site", 2, 400, 0, 2 * DAY);
    session(&sb, LAB, "app", 3, 800, 0, 40 * DAY);
    session(&sb, ".claude", "notes", 4, 200, 200, 9 * DAY);
    put(
        &sb,
        &format!("{WORK}/projects/-src-app/memory/MEMORY.md"),
        9000 * KB,
        0,
    );
    put(
        &sb,
        &format!("{WORK}/projects/-src-app/NOTES.md"),
        9000 * KB,
        0,
    );
    sb
}

/// The rows of a piped `mcc transcripts ARGS`, their fields split.
fn rows(sb: &Sandbox, args: &[&str]) -> Vec<Vec<String>> {
    stdout_of(sb.mcc().arg("transcripts").args(args))
        .lines()
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

#[test]
fn by_account_adds_up() {
    let sb = sandbox();
    assert_eq!(
        rows(&sb, &["--by", "account"]),
        [
            ["work", "67%", "2.3 MB", "1.6 MB", "2", "2d ago"],
            ["lab", "22%", "800.0 KB", "0 B", "1", "40d ago"],
            ["default", "11%", "400.0 KB", "200.0 KB", "1", "9d ago"],
        ]
    );
}

#[test]
fn by_project_joins_accounts_and_shows_real_paths() {
    let sb = sandbox();
    let rows = rows(&sb, &["--by", "project"]);
    let got: Vec<(&str, &str)> = rows.iter().map(|r| (&*r[0], &*r[4])).collect();
    assert_eq!(
        got,
        [("/src/app", "2"), ("/src/notes", "1"), ("/src/site", "1")]
    );
}

#[test]
fn accounts_that_share_are_counted_once() {
    let sb = sandbox();
    for alias in ["work", "lab"] {
        sb.mcc().args(["share", alias]).assert().success();
    }
    let rows = rows(&sb, &["--by", "account"]);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!((&*rows[0][0], &*rows[0][4]), ("lab + work", "3"));
}

#[test]
fn the_summary_and_notes_stay_off_stdout() {
    let sb = sandbox();
    sb.mcc()
        .args(["transcripts", "--by", "account"])
        .assert()
        .success()
        .stderr(predicate::str::contains("in 4 sessions"))
        .stdout(predicate::str::contains("in 4 sessions").not());
}

#[test]
fn piped_output_is_plain_at_any_width() {
    let sb = sandbox();
    let at = |cols: &str| {
        stdout_of(sb.mcc().env("COLUMNS", cols).env_remove("NO_COLOR").args([
            "transcripts",
            "--by",
            "project",
        ]))
    };
    let narrow = at("40");
    assert_eq!(narrow, at("200"));
    assert!(
        !narrow.contains('\x1b') && !narrow.contains('█'),
        "{narrow}"
    );
}

#[test]
fn no_transcripts_is_not_an_error() {
    let sb = Sandbox::new();
    sb.write(".claude/settings.json", "{}");
    sb.mcc()
        .args(["transcripts", "--by", "account"])
        .assert()
        .success()
        .stdout("")
        .stderr(predicate::str::contains("no transcripts"));
}

#[test]
fn help_version_and_bad_options() {
    let sb = Sandbox::new();
    sb.mcc()
        .args(["transcripts", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--by"));
    sb.mcc()
        .args(["transcripts", "--version"])
        .assert()
        .success();
    sb.mcc()
        .args(["transcripts", "--by", "nothing"])
        .assert()
        .code(2);
}
