//! `mcc transcripts`: what session transcripts take on disk, and deleting them.

mod common;

use std::time::{Duration, SystemTime};

use common::{Sandbox, json, stdout_of, with_profile};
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

// ---- filters and views --------------------------------------------------------

/// The sessions `args` select, as their digits, in order: "13".
fn picked(sb: &Sandbox, args: &[&str]) -> String {
    let mut ids: Vec<char> = rows(sb, &[&["--by", "session", "--limit", "0"], args].concat())
        .iter()
        .map(|r| r[0].chars().next().unwrap())
        .collect();
    ids.sort_unstable();
    ids.into_iter().collect()
}

/// The day `days` days ago, as --since and --until take it.
fn day(days: i64) -> String {
    (chrono::Local::now() - chrono::Duration::days(days))
        .format("%Y-%m-%d")
        .to_string()
}

#[test]
fn filters_narrow_each_other() {
    let sb = sandbox();
    for (args, want) in [
        (&[][..], "1234"),
        (&["--account", "work"], "12"),
        (&["--account", "work", "--account", "default"], "124"),
        (&["--account", "lab,claude"], "34"),
        (&["--project", "app"], "13"),
        (&["--project", "/src/app/"], "13"),
        (
            &["--project", "/src/site/../notes", "--project", "site"],
            "24",
        ),
        (&["--project", "/src"], ""),
        (&["--older-than", "14d"], "13"),
        (&["--older-than", "1m"], "3"),
        (&["--since", &day(9)], "24"),
        (&["--until", &day(9)], "134"),
        (&["--since", &day(20), "--until", &day(9)], "14"),
        (&["--larger-than", "500KB"], "13"),
        (&["--larger-than", "1MB"], "1"),
        (&["--session", "22222222"], "2"),
        (&["--session", &id(3), "--session", "44444444"], "34"),
        (
            &[
                "--account",
                "work",
                "--project",
                "app",
                "--older-than",
                "2w",
            ],
            "1",
        ),
        (&["--account", "lab", "--project", "site"], ""),
    ] {
        assert_eq!(picked(&sb, args), want, "{args:?}");
    }
}

#[test]
fn the_current_directory_is_a_project() {
    let sb = Sandbox::new();
    sb.write(".claude/settings.json", "{}");
    std::fs::create_dir_all(sb.path("code/app/sub")).unwrap();
    // As Claude Code records it: with symlinks resolved.
    let real = sb.path("code/app").canonicalize().unwrap();
    let name: String = real
        .to_str()
        .unwrap()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    put(
        &sb,
        &format!(".claude/projects/{name}/{}.jsonl", id(1)),
        KB,
        DAY,
    );
    let count = |dir: &str, project: &str| {
        stdout_of(sb.mcc().current_dir(sb.path(dir)).args([
            "transcripts",
            "--by",
            "session",
            "--project",
            project,
        ]))
        .lines()
        .count()
    };
    assert_eq!(count("code/app", "."), 1);
    assert_eq!(count("code/app/sub", ".."), 1);
    assert_eq!(count("code/app/sub", "."), 0);
    assert_eq!(count("code", "~/code/app"), 1);
}

#[test]
fn bad_filters_are_usage_errors() {
    let sb = sandbox();
    for args in [
        &["--account", "ghost"][..],
        &["--older-than", "soon"],
        &["--since", "2026-31-12"],
        &["--since", "2026-12-02", "--until", "2026-12-01"],
        &["--larger-than", "100"],
        &["--session", "abc"],
        &["--project", ""],
    ] {
        for clean in [&[][..], &["clean", "--yes"]] {
            sb.mcc()
                .arg("transcripts")
                .args(clean)
                .args(args)
                .assert()
                .code(2)
                .stdout("");
        }
    }
}

#[test]
fn dates_are_newest_first() {
    let sb = sandbox();
    let names = |by: &str| -> Vec<String> {
        rows(&sb, &["--by", by])
            .into_iter()
            .map(|mut r| r.remove(0))
            .collect()
    };
    assert_eq!(names("day"), [day(2), day(9), day(20), day(40)]);
    assert_eq!(names("date"), names("day"));
    for by in ["week", "month"] {
        let got = names(by);
        assert!(got.is_sorted_by(|a, b| a > b), "{by}: {got:?}");
        let sessions: usize = rows(&sb, &["--by", by])
            .iter()
            .map(|r| r[4].parse::<usize>().unwrap())
            .sum();
        assert_eq!(sessions, 4, "{by}");
    }
}

#[test]
fn sessions_show_whose_they_are() {
    let sb = sandbox();
    assert_eq!(
        rows(&sb, &["--by", "session", "--limit", "1"]),
        [[
            "11111111", "/src/app", "work", "2.0 MB", "1.6 MB", "20d ago"
        ]]
    );
}

#[test]
fn the_overview_has_three_lists() {
    let sb = sandbox();
    let rows = rows(&sb, &[]);
    let count = |list: &str| rows.iter().filter(|r| r[0] == list).count();
    assert_eq!((count("account"), count("project")), (3, 3));
    assert_eq!(rows.len(), 6 + count("week"));
}

#[test]
fn limit_says_what_it_leaves_out() {
    let sb = sandbox();
    sb.mcc()
        .args(["transcripts", "--by", "account", "--limit", "1"])
        .assert()
        .success()
        .stdout(predicate::function(|o: &str| o.lines().count() == 1))
        .stderr(predicate::str::contains("2 more accounts (1.2 MB)"));
    sb.mcc()
        .args(["transcripts", "--by", "account", "--limit", "0"])
        .assert()
        .success()
        .stdout(predicate::function(|o: &str| o.lines().count() == 3))
        .stderr(predicate::str::contains("more account").not());
}

#[test]
fn json_has_exact_sizes() {
    let sb = sandbox();
    let get = |args: &[&str]| {
        let raw = stdout_of(sb.mcc().arg("transcripts").args(args).arg("--json"));
        assert!(!raw.contains('\x1b'));
        json(raw.as_bytes())
    };
    let v = get(&[]);
    assert_eq!((&v["schema"], &v["by"]), (&2.into(), &"account".into()));
    assert_eq!(v["total"]["sessions"], 4);
    let sum: u64 = v["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["bytes"].as_u64().unwrap())
        .sum();
    assert_eq!(v["total"]["bytes"], sum);
    assert_eq!(v["groups"][0]["accounts"], serde_json::json!(["work"]));

    let v = get(&["--by", "session", "--session", &id(1)]);
    let s = &v["groups"][0];
    assert_eq!(
        (&s["name"], &s["project"]),
        (&id(1).into(), &"/src/app".into())
    );
    assert!(s["last_active"].as_str().unwrap().ends_with('Z'), "{s}");

    let none = get(&["--project", "nowhere"]);
    assert_eq!(none["groups"], serde_json::json!([]));
}

// ---- clean ----------------------------------------------------------------------

/// Every file and folder under the config directories' projects, and what
/// Claude Code keeps per session beside them.
fn tree(sb: &Sandbox) -> Vec<String> {
    let mut all = Vec::new();
    let mut todo = vec![sb.path(".claude"), sb.path(".mcc/profiles")];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                todo.push(e.path());
            }
            let rel = e.path().strip_prefix(sb.home()).unwrap().to_path_buf();
            all.push(rel.display().to_string());
        }
    }
    all.sort();
    all
}

fn clean(sb: &Sandbox, args: &[&str]) -> assert_cmd::assert::Assert {
    sb.mcc().args(["transcripts", "clean"]).args(args).assert()
}

#[test]
fn clean_deletes_whole_sessions_and_nothing_else() {
    let sb = sandbox();
    for (dir, n) in [(WORK, 1), (WORK, 2), (LAB, 3)] {
        let id = id(n);
        sb.write(&format!("{dir}/file-history/{id}/a@v1"), "old");
        sb.write(&format!("{dir}/tasks/{id}/1.json"), "{}");
        sb.write(&format!("{dir}/session-env/{id}/env"), "");
        sb.write(&format!("{dir}/debug/{id}.txt"), "");
    }
    sb.write(&format!("{WORK}/history.jsonl"), "{}\n");
    let aside = format!("{WORK}/projects/-src-app/{}.orphaned-1-a.jsonl", id(1));
    put(&sb, &aside, KB, 20 * DAY);
    let before = tree(&sb);

    clean(&sb, &["--older-than", "14d", "--yes"])
        .success()
        .stdout("")
        .stderr(predicate::str::contains("from 2 sessions"));

    assert_eq!(picked(&sb, &[]), "24");
    let after = tree(&sb);
    let gone: Vec<&String> = before.iter().filter(|p| !after.contains(p)).collect();
    assert!(
        gone.iter().all(|p| p.contains(&id(1))
            || p.contains(&id(3))
            || **p == format!("{LAB}/projects/-src-app")),
        "{gone:?}"
    );
    assert!(
        !after
            .iter()
            .any(|p| p.contains(&id(1)) || p.contains(&id(3)))
    );
    for kept in ["memory/MEMORY.md", "NOTES.md"] {
        assert!(
            sb.exists(&format!("{WORK}/projects/-src-app/{kept}")),
            "{kept}"
        );
    }
}

#[test]
fn details_only_keeps_the_conversation() {
    let sb = sandbox();
    let at = format!("{WORK}/projects/-src-app/{}", id(1));
    let conversation = sb.read(&format!("{at}.jsonl"));
    // Something a resumed session needs.
    put(&sb, &format!("{at}/mcp-tasks/t.json"), 10, 20 * DAY);
    sb.write(&format!("{WORK}/file-history/{}/a@v1", id(1)), "old");

    clean(&sb, &["--older-than", "1d", "--details-only", "--yes"]).success();

    assert_eq!(picked(&sb, &[]), "1234", "every session is still there");
    assert_eq!(sb.read(&format!("{at}.jsonl")), conversation);
    assert!(sb.exists(&format!("{at}/mcp-tasks/t.json")));
    assert!(sb.exists(&format!("{WORK}/file-history/{}/a@v1", id(1))));
    assert!(!sb.exists(&format!("{at}/subagents")) && !sb.exists(&format!("{at}/tool-results")));
    // A folder left empty goes.
    assert!(!sb.exists(&format!(".claude/projects/-src-notes/{}", id(4))));
    clean(&sb, &["--all", "--details-only", "--yes"])
        .success()
        .stderr(predicate::str::contains("nothing to delete"));
}

#[test]
fn a_dry_run_changes_nothing() {
    let sb = sandbox();
    let before = tree(&sb);
    clean(&sb, &["--all", "--dry-run"])
        .success()
        .stdout("")
        .stderr(predicate::str::contains("3.5 MB · 4 sessions"))
        .stderr(predicate::str::contains("/src/app (2.7 MB)"))
        .stderr(predicate::str::contains("nothing was deleted"));
    assert_eq!(tree(&sb), before);
}

#[test]
fn running_and_recent_sessions_stay() {
    let sb = sandbox();
    // This test's own process stands in for a running Claude Code.
    sb.write(
        &format!("{LAB}/sessions/{}.json", std::process::id()),
        &format!("{{\"pid\":1,\"sessionId\":\"{}\"}}", id(3)),
    );
    // Old conversation, but a subagent wrote a minute ago.
    put(
        &sb,
        &format!("{WORK}/projects/-src-app/{}/subagents/agent-2.jsonl", id(1)),
        10,
        60,
    );
    clean(&sb, &["--all", "--yes"])
        .success()
        .stderr(predicate::str::contains(
            "1 running, 1 active in the last hour",
        ));
    assert_eq!(picked(&sb, &[]), "13");
}

#[test]
fn clean_needs_to_be_told_what_and_asked() {
    let sb = sandbox();
    let before = tree(&sb);
    // No filter: refused, with --yes too.
    for args in [
        &[][..],
        &["--yes"],
        &["--dry-run"],
        &["--details-only", "--yes"],
    ] {
        clean(&sb, args)
            .code(2)
            .stderr(predicate::str::contains("nothing says which"));
    }
    // A filter, but nobody to confirm.
    clean(&sb, &["--older-than", "14d"])
        .code(2)
        .stderr(predicate::str::contains("--yes"));
    // --all leaves no room for a filter.
    clean(&sb, &["--all", "--account", "work", "--yes"]).code(2);
    assert_eq!(tree(&sb), before);
}

#[test]
fn sharing_accounts_are_cleaned_together_or_not_at_all() {
    let sb = sandbox();
    for alias in ["work", "lab"] {
        sb.mcc().args(["share", alias]).assert().success();
    }
    clean(&sb, &["--account", "work", "--older-than", "14d", "--yes"])
        .code(2)
        .stderr(predicate::str::contains("shares its sessions with lab"));
    assert_eq!(picked(&sb, &[]), "1234");
    clean(
        &sb,
        &["--account", "work,lab", "--older-than", "14d", "--yes"],
    )
    .success();
    assert_eq!(picked(&sb, &[]), "24");
}

#[cfg(unix)]
#[test]
fn a_session_that_cannot_be_deleted_fails_the_run_not_the_others() {
    use std::os::unix::fs::PermissionsExt;
    let sb = sandbox();
    let locked = sb.path(&format!("{LAB}/projects/-src-app"));
    let mode = |m| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    if std::fs::write(locked.join("probe"), "").is_ok() {
        return; // Root may write anywhere.
    }
    let run = clean(&sb, &["--older-than", "14d", "--yes"]);
    mode(0o755);
    run.code(1)
        .stderr(predicate::str::contains("1 session could not be deleted"))
        .stderr(predicate::str::contains(id(3)));
    assert_eq!(picked(&sb, &[]), "234");
}

#[cfg(unix)]
#[test]
fn clean_never_follows_a_symlink() {
    for args in [&["--yes"][..], &["--yes", "--details-only"]] {
        let sb = sandbox();
        put(&sb, "outside/subagents/mine.txt", KB, 30 * DAY);
        let at = format!("{LAB}/projects/-src-app/{}", id(3));
        std::os::unix::fs::symlink(sb.path("outside"), sb.path(&at)).unwrap();
        // An old link, or the session would be kept as a recent one.
        let status = sb
            .command("touch")
            .args(["-h", "-t", "202001010000"])
            .arg(sb.path(&at))
            .status()
            .unwrap();
        assert!(status.success());
        clean(&sb, &[&["--session", &id(3)], args].concat()).success();
        assert!(sb.exists("outside/subagents/mine.txt"), "{args:?}");
        // Whole sessions go, the link included; details-only finds none.
        assert_eq!(sb.exists(&at), args.len() == 2, "{args:?}");
    }
}

/// --quiet never hides what is about to be deleted.
#[test]
fn quiet_still_shows_the_preview() {
    let sb = sandbox();
    clean(&sb, &["--older-than", "14d", "--dry-run", "--quiet"])
        .success()
        .stderr(predicate::str::contains("2.7 MB · 2 sessions"));
}

#[test]
fn clean_help_keeps_options_and_filters_apart() {
    let sb = Sandbox::new();
    for (args, own) in [
        (
            &["transcripts", "--help"][..],
            &["--by", "--limit", "--json"][..],
        ),
        (
            &["transcripts", "clean", "--help"],
            &["--all", "--details-only", "--dry-run", "--yes"],
        ),
    ] {
        let help = stdout_of(sb.mcc().args(args));
        let (options, filters) = help.split_once("\nFilters:").unwrap();
        for o in own {
            assert!(options.contains(o), "{o} is not among the options:\n{help}");
        }
        assert!(filters.contains("--older-than"), "{help}");
    }
}
