//! `mcc transcripts` — how much disk space Claude Code's session transcripts
//! take, by account, project, date or session, and `mcc transcripts clean`,
//! which deletes the ones the user chooses.
//!
//! The rows go to stdout, everything else (notes, previews, prompts) to
//! stderr.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Result;
use chrono::{DateTime, Datelike, Days, SecondsFormat, Utc};
use serde_json::{Value, json};

use crate::cli::{
    TranscriptsAction, TranscriptsArgs, TranscriptsBy as By, TranscriptsCleanArgs,
    TranscriptsFilter,
};
use crate::config::Config;
use crate::error::CliError;
use crate::paths::Paths;
use crate::table::{Cell, Column, Table};
use crate::transcripts::{self, Deleted, Filter, Kept, Live, ProjectMatch, Scan, Session};
use crate::{metrics, ui};

const LIMIT: usize = 20;
/// The overview's lists and how long each is.
const OVERVIEW: [(By, usize); 3] = [(By::Account, LIMIT), (By::Project, 5), (By::Week, 8)];
/// How much of a session id the views show, enough for `--session`.
const SHORT_ID: usize = 8;

pub fn run(paths: &Paths, cfg: &Config, args: &TranscriptsArgs) -> Result<()> {
    if let Some(TranscriptsAction::Clean(args)) = &args.action {
        return clean(paths, cfg, args);
    }
    let filter = filter(paths, cfg, &args.filter)?;
    let scan = transcripts::scan(transcripts::stores(paths, cfg));
    let now = SystemTime::now();
    let sessions: Vec<&Session> = scan
        .sessions
        .iter()
        .filter(|s| filter.matches(&scan, s, now))
        .collect();
    if args.json {
        let by = args.by.unwrap_or(By::Account);
        let mut groups = group(paths, &scan, &sessions, by);
        groups.truncate(args.limit.filter(|&n| n > 0).unwrap_or(usize::MAX));
        print_json(&scan, by, &groups, &sessions)?;
    } else if sessions.is_empty() {
        ui::info(if filter.is_empty() {
            "no transcripts"
        } else {
            "no transcripts match"
        });
    } else {
        match args.by {
            Some(by) => {
                let groups = group(paths, &scan, &sessions, by);
                print_view(paths, &scan, by, &groups, args.limit.unwrap_or(LIMIT), None)?;
            }
            None => {
                for (i, (by, limit)) in OVERVIEW.into_iter().enumerate() {
                    if i > 0 && styled() {
                        println!();
                    }
                    let groups = group(paths, &scan, &sessions, by);
                    let limit = args.limit.unwrap_or(limit);
                    print_view(paths, &scan, by, &groups, limit, Some(noun(by)))?;
                }
            }
        }
        ui::info(&format!(
            "{} in {} · {} of it details (subagent transcripts and tool outputs)",
            ui::human_size(bytes(&sessions)),
            plural(sessions.len(), "session"),
            ui::human_size(details(&sessions)),
        ));
        ui::hint("delete some with `mcc transcripts clean`");
    }
    unreadable_note(&scan);
    Ok(())
}

fn bytes(sessions: &[&Session]) -> u64 {
    sessions.iter().map(|s| s.bytes).sum()
}

fn details(sessions: &[&Session]) -> u64 {
    sessions.iter().map(|s| s.details).sum()
}

// ---- filters ----------------------------------------------------------------

/// The filter options, checked: accounts exist, paths are absolute.
fn filter(paths: &Paths, cfg: &Config, args: &TranscriptsFilter) -> Result<Filter> {
    let mut accounts = Vec::new();
    for a in &args.account {
        // ~/.claude goes by both names, as in `mcc doctor`.
        let name = match a.as_str() {
            "claude" => transcripts::DEFAULT_ACCOUNT,
            a => a,
        };
        if name != transcripts::DEFAULT_ACCOUNT && !cfg.profiles.contains_key(name) {
            return Err(super::unknown_profile(name));
        }
        accounts.push(name.to_string());
    }
    if let (Some(since), Some(until)) = (args.since, args.until)
        && since > until
    {
        return Err(
            CliError::usage(format!("--since {since} is after --until {until}"))
                .hint("swap the two dates")
                .into(),
        );
    }
    Ok(Filter {
        accounts,
        projects: args
            .project
            .iter()
            .map(|p| project_match(paths, p))
            .collect::<Result<_>>()?,
        older_than: args.older_than,
        since: args.since,
        until: args.until,
        larger_than: args.larger_than,
        sessions: args.session.clone(),
    })
}

/// A path when it looks like one, else the name of a project's folder.
fn project_match(paths: &Paths, text: &str) -> Result<ProjectMatch> {
    if text.trim().is_empty() {
        return Err(CliError::usage("--project is empty")
            .hint("give a path (. for this directory) or a folder's name")
            .into());
    }
    let path = if let Some(rest) = text.strip_prefix("~/") {
        paths.home.join(rest)
    } else if text == "~" {
        paths.home.clone()
    } else if text.contains('/') || text == "." || text == ".." {
        std::path::absolute(text)?
    } else {
        return Ok(ProjectMatch::Name(text.to_string()));
    };
    // Claude Code may have recorded it with its symlinks resolved. One that
    // is gone is matched as given: its transcripts are still there.
    let mut all = vec![tidy(&path)];
    all.extend(path.canonicalize().ok());
    Ok(ProjectMatch::Path(
        all.iter().map(|p| p.display().to_string()).collect(),
    ))
}

/// `path` without a trailing slash and `..` taken out.
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        if c == std::path::Component::ParentDir {
            out.pop();
        } else {
            out.push(c);
        }
    }
    out
}

// ---- views ------------------------------------------------------------------

/// The sessions of one row.
struct Group<'a> {
    name: String,
    sessions: Vec<&'a Session>,
}

impl Group<'_> {
    fn last(&self) -> SystemTime {
        self.sessions
            .iter()
            .map(|s| s.last)
            .max()
            .unwrap_or(SystemTime::UNIX_EPOCH)
    }
}

fn noun(by: By) -> &'static str {
    match by {
        By::Account => "account",
        By::Project => "project",
        By::Day => "day",
        By::Week => "week",
        By::Month => "month",
        By::Session => "session",
    }
}

fn key(paths: &Paths, scan: &Scan, s: &Session, by: By) -> String {
    let day = transcripts::day(s.last);
    match by {
        By::Account => scan.store(s).label(),
        By::Project => paths.display(Path::new(scan.project(s))),
        By::Day => day.to_string(),
        By::Week => (day - Days::new(day.weekday().num_days_from_monday().into())).to_string(),
        By::Month => day.format("%Y-%m").to_string(),
        By::Session => s.id.clone(),
    }
}

/// The sessions by `by`: dates newest first, anything else biggest first.
fn group<'a>(paths: &Paths, scan: &Scan, sessions: &[&'a Session], by: By) -> Vec<Group<'a>> {
    let mut groups: BTreeMap<(String, usize), Vec<&Session>> = BTreeMap::new();
    for (i, &s) in sessions.iter().enumerate() {
        // The same id may be in two accounts (a copied session): two rows.
        let row = if by == By::Session { i } else { 0 };
        groups
            .entry((key(paths, scan, s, by), row))
            .or_default()
            .push(s);
    }
    let mut groups: Vec<Group> = groups
        .into_iter()
        .map(|((name, _), sessions)| Group { name, sessions })
        .collect();
    match by {
        By::Day | By::Week | By::Month => groups.reverse(),
        _ => groups.sort_by_key(|g| Reverse(bytes(&g.sessions))),
    }
    groups
}

fn table(paths: &Paths, scan: &Scan, by: By, groups: &[Group], total: u64) -> Table {
    let text = |s: String| Cell::Text(s);
    let size = |g: &Group| text(ui::human_size(bytes(&g.sessions)));
    let detail = |g: &Group| text(ui::human_size(details(&g.sessions)));
    let last = |g: &Group| text(metrics::ago(Some(g.last())));
    if by == By::Session {
        return Table {
            columns: vec![
                Column::left("SESSION"),
                Column::left("PROJECT"),
                Column::left("ACCOUNT").keep(2),
                Column::right("SIZE"),
                Column::right("DETAILS").keep(0),
                Column::left("LAST").keep(1),
            ],
            rows: groups
                .iter()
                .map(|g| {
                    let s = g.sessions[0];
                    vec![
                        text(s.id[..SHORT_ID].to_string()),
                        text(paths.display(Path::new(scan.project(s)))),
                        text(scan.store(s).label()),
                        size(g),
                        detail(g),
                        last(g),
                    ]
                })
                .collect(),
            wraps: 1,
        };
    }
    Table {
        columns: vec![
            Column::left(match by {
                By::Account => "ACCOUNT",
                By::Project => "PROJECT",
                By::Day => "DAY",
                By::Week => "WEEK OF",
                By::Month => "MONTH",
                By::Session => "SESSION",
            }),
            Column::left("SHARE"),
            Column::right("SIZE"),
            Column::right("DETAILS").keep(0),
            Column::right("SESSIONS"),
            Column::left("LAST").keep(1),
        ],
        rows: groups
            .iter()
            .map(|g| {
                vec![
                    text(g.name.clone()),
                    Cell::Share(share(bytes(&g.sessions), total)),
                    size(g),
                    detail(g),
                    text(g.sessions.len().to_string()),
                    last(g),
                ]
            })
            .collect(),
        wraps: 0,
    }
}

fn share(bytes: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        bytes as f64 / total as f64 * 100.0
    }
}

/// The first `limit` groups (0: all), and a note on how many more there are.
/// Columns and bars on a terminal; anywhere else a line per row, its first
/// field `list` when there are several lists.
fn print_view(
    paths: &Paths,
    scan: &Scan,
    by: By,
    groups: &[Group],
    limit: usize,
    list: Option<&str>,
) -> Result<()> {
    let total = groups.iter().map(|g| bytes(&g.sessions)).sum();
    let shown = if limit == 0 { groups.len() } else { limit }.min(groups.len());
    let table = table(paths, scan, by, &groups[..shown], total);
    let mut out = std::io::stdout().lock();
    let mut hidden = Vec::new();
    if styled() {
        let r = table.styled(ui::terminal_width().unwrap_or(80).max(20));
        for l in &r.lines {
            writeln!(out, "{l}")?;
        }
        hidden = r.hidden;
    } else {
        for l in table.plain() {
            match list {
                Some(list) => writeln!(out, "{list}\t{l}")?,
                None => writeln!(out, "{l}")?,
            }
        }
    }
    drop(out);
    if !hidden.is_empty() {
        ui::hint(&format!(
            "hidden: {} · all fields: --json",
            hidden.join(", ").to_lowercase()
        ));
    }
    let rest = &groups[shown..];
    if !rest.is_empty() {
        let more: u64 = rest.iter().map(|g| bytes(&g.sessions)).sum();
        let how = match list {
            Some(noun) => format!("--by {noun} --limit 0"),
            None => "--limit 0".into(),
        };
        ui::hint(&format!(
            "{} more {}{} ({}) · all: {how}",
            rest.len(),
            noun(by),
            if rest.len() == 1 { "" } else { "s" },
            ui::human_size(more)
        ));
    }
    Ok(())
}

fn styled() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("TERM").is_none_or(|t| t != "dumb")
}

fn print_json(scan: &Scan, by: By, groups: &[Group], sessions: &[&Session]) -> Result<()> {
    let time = |t: SystemTime| DateTime::<Utc>::from(t).to_rfc3339_opts(SecondsFormat::Secs, true);
    let rows: Vec<Value> = groups
        .iter()
        .map(|g| {
            let first = g.sessions[0];
            let mut row = json!({
                "name": match by {
                    By::Project => scan.project(first),
                    _ => &g.name,
                },
                "bytes": bytes(&g.sessions),
                "details_bytes": details(&g.sessions),
                "sessions": g.sessions.len(),
                "last_active": time(g.last()),
            });
            if matches!(by, By::Account | By::Session) {
                row["accounts"] = json!(scan.store(first).accounts);
            }
            if by == By::Session {
                row["project"] = json!(scan.project(first));
            }
            row
        })
        .collect();
    super::write_json_with(
        &mut std::io::stdout().lock(),
        "groups",
        &rows,
        true,
        &[
            ("by", json!(noun(by))),
            (
                "total",
                json!({
                    "bytes": bytes(sessions),
                    "details_bytes": details(sessions),
                    "sessions": sessions.len(),
                }),
            ),
        ],
    )
}

fn unreadable_note(scan: &Scan) {
    if scan.unreadable > 0 {
        ui::warn(&format!(
            "{} could not be read and is not counted",
            plural(scan.unreadable, "item")
        ));
    }
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

// ---- clean ------------------------------------------------------------------

/// The sessions to delete, and how many are kept although they were asked for.
#[derive(Default)]
struct Plan<'a> {
    delete: Vec<&'a Session>,
    running: usize,
    recent: usize,
}

impl Plan<'_> {
    fn kept(&self) -> Option<String> {
        let running = (self.running > 0).then(|| format!("{} running", self.running));
        let recent = (self.recent > 0).then(|| format!("{} active in the last hour", self.recent));
        let parts: Vec<String> = running.into_iter().chain(recent).collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

fn plan<'a>(scan: &'a Scan, filter: &Filter, details_only: bool, now: SystemTime) -> Plan<'a> {
    let live: Vec<Live> = scan
        .stores
        .iter()
        .map(|s| Live::read(&s.config_dirs))
        .collect();
    let mut plan = Plan::default();
    for s in &scan.sessions {
        if !filter.matches(scan, s, now) || (details_only && s.details == 0) {
            continue;
        }
        match live[s.store].keeps(s, now) {
            Some(Kept::Running) => plan.running += 1,
            Some(Kept::Recent) => plan.recent += 1,
            None => plan.delete.push(s),
        }
    }
    plan
}

fn clean(paths: &Paths, cfg: &Config, args: &TranscriptsCleanArgs) -> Result<()> {
    let filter = filter(paths, cfg, &args.filter)?;
    let pick = filter.is_empty() && !args.all;
    if pick && (args.yes || !ui::is_interactive()) {
        return Err(CliError::usage("nothing says which transcripts to delete")
            .hint("add a filter such as --older-than 14d, or --all; at a terminal, `mcc transcripts clean` alone lets you choose")
            .into());
    }
    let scan = transcripts::scan(transcripts::stores(paths, cfg));
    refuse_half_a_share(&scan, &filter)?;
    let mut plan = plan(&scan, &filter, args.details_only, SystemTime::now());
    let mut details_only = args.details_only;

    ui::header("Clean transcripts");
    if plan.delete.is_empty() {
        unreadable_note(&scan);
        ui::info(&match plan.kept() {
            Some(kept) => format!("nothing to delete (kept: {kept})"),
            None => "nothing to delete".to_string(),
        });
        return Ok(());
    }
    if pick {
        plan.delete = choose(paths, &scan, &plan.delete)?;
        if !plan.delete.is_empty() && !details_only {
            details_only = choose_details_only(&plan.delete)?;
        }
        if details_only {
            plan.delete.retain(|s| s.details > 0);
        }
        if plan.delete.is_empty() {
            ui::info("nothing chosen — nothing was deleted");
            return Ok(());
        }
    }

    let n = plan.delete.len();
    let size = ui::human_size(if details_only {
        details(&plan.delete)
    } else {
        bytes(&plan.delete)
    });
    preview(paths, &scan, &plan, details_only, &size);
    unreadable_note(&scan);
    if args.dry_run {
        ui::result(
            true,
            &format!("dry run — {size} would be freed; nothing was deleted"),
        );
        return Ok(());
    }
    if !args.yes {
        let what = plural(n, "session");
        let question = if details_only {
            format!("Permanently delete the details of {what} ({size})?")
        } else {
            format!("Permanently delete {what} ({size})?")
        };
        if !ui::confirm(&question, false, "pass --yes to delete without a prompt")? {
            ui::info("nothing was deleted");
            return Ok(());
        }
    }
    delete(&scan, &plan.delete, details_only)
}

/// Accounts that share a store lose its sessions together: naming only some
/// of them is refused.
fn refuse_half_a_share(scan: &Scan, filter: &Filter) -> Result<()> {
    if filter.accounts.is_empty() {
        return Ok(());
    }
    for store in &scan.stores {
        let (named, others): (Vec<&String>, Vec<&String>) = store
            .accounts
            .iter()
            .partition(|a| filter.accounts.contains(a));
        if let (Some(first), false) = (named.first(), others.is_empty()) {
            let others: Vec<&str> = others.iter().map(|a| a.as_str()).collect();
            return Err(CliError::usage(format!(
                "\"{first}\" shares its sessions with {}: deleting them deletes them for all",
                others.join(", ")
            ))
            .hint(format!(
                "to delete them for all, add --account {}",
                others.join(",")
            ))
            .into());
        }
    }
    Ok(())
}

fn preview(paths: &Paths, scan: &Scan, plan: &Plan, details_only: bool, size: &str) {
    let of = |g: &Group| {
        let b = if details_only {
            details(&g.sessions)
        } else {
            bytes(&g.sessions)
        };
        format!("{} ({})", ui::visible(&g.name), ui::human_size(b))
    };
    let list = |by: By, most: usize| {
        let mut groups = group(paths, scan, &plan.delete, by);
        if details_only {
            groups.sort_by_key(|g| Reverse(details(&g.sessions)));
        }
        let mut parts: Vec<String> = groups.iter().take(most).map(of).collect();
        if groups.len() > most {
            parts.push(format!("{} more", groups.len() - most));
        }
        parts.join(", ")
    };
    ui::kv_always(
        "Delete",
        &format!("{size} · {}", plural(plan.delete.len(), "session")),
    );
    ui::kv_always(
        "What",
        if details_only {
            "subagent transcripts and saved tool outputs, images and long messages; the conversations stay"
        } else {
            "whole sessions, with their undo snapshots; they can't be resumed any more"
        },
    );
    ui::kv_always("Accounts", &list(By::Account, usize::MAX));
    ui::kv_always("Projects", &list(By::Project, 5));
    let days = || plan.delete.iter().map(|s| transcripts::day(s.last));
    if let (Some(from), Some(to)) = (days().min(), days().max()) {
        ui::kv_always("Last active", &format!("{from} to {to}"));
    }
    if let Some(kept) = plan.kept() {
        ui::kv_always("Kept", &kept);
    }
}

/// Let the user tick accounts, projects or weeks; their sessions.
fn choose<'a>(paths: &Paths, scan: &Scan, from: &[&'a Session]) -> Result<Vec<&'a Session>> {
    const HINT: &str = "say what to delete with a filter such as --older-than 14d";
    const VIEWS: [By; 3] = [By::Project, By::Account, By::Week];
    let view = ui::select(
        "Choose what to delete by",
        &["project", "account", "week last active"],
        0,
        HINT,
    )?;
    let groups = group(paths, scan, from, VIEWS[view]);
    // The prompt marks each line in front, and a wrapped one garbles it.
    let width = console::Term::stderr().size().1 as usize;
    let items = choices(&groups, width.saturating_sub(6).max(20));
    let ticked = ui::multi_select("Delete (space ticks, enter goes on)", &items, HINT)?;
    Ok(ticked_sessions(&groups, &ticked))
}

/// `  1.9 GB   42 sessions  ~/code/app`, cut to `width` columns.
fn choices(groups: &[Group], width: usize) -> Vec<String> {
    groups
        .iter()
        .map(|g| {
            let line = format!(
                "{:>9}  {:>5} {}  {}",
                ui::human_size(bytes(&g.sessions)),
                g.sessions.len(),
                if g.sessions.len() == 1 {
                    "session "
                } else {
                    "sessions"
                },
                ui::visible(&g.name)
            );
            console::truncate_str(&line, width, "…").into_owned()
        })
        .collect()
}

fn ticked_sessions<'a>(groups: &[Group<'a>], ticked: &[usize]) -> Vec<&'a Session> {
    ticked
        .iter()
        .flat_map(|&i| groups[i].sessions.iter().copied())
        .collect()
}

fn choose_details_only(sessions: &[&Session]) -> Result<bool> {
    if details(sessions) == 0 {
        return Ok(false);
    }
    let whole = format!(
        "whole sessions ({}): they can't be resumed any more",
        ui::human_size(bytes(sessions))
    );
    let only = format!(
        "only details ({}): subagent transcripts, saved tool outputs; the conversations stay",
        ui::human_size(details(sessions))
    );
    Ok(ui::select("Delete", &[&whole, &only], 0, "pass --details-only")? == 1)
}

fn delete(scan: &Scan, sessions: &[&Session], details_only: bool) -> Result<()> {
    const SHOWN: usize = 5;
    let (mut freed, mut done, mut kept) = (0, 0, 0);
    let mut failed: Vec<String> = Vec::new();
    let step = ui::Steps::new(1).start("Delete transcripts");
    for s in sessions {
        match transcripts::delete(scan.store(s), s, details_only) {
            Ok(Deleted::Freed(b)) => {
                freed += b;
                done += 1;
            }
            Ok(Deleted::Kept(_)) => kept += 1,
            Ok(Deleted::Gone) => {}
            Err(e) => failed.push(format!("{}: {e:#}", s.id)),
        }
    }
    let note = format!(
        "freed {} from {}",
        ui::human_size(freed),
        plural(done, "session")
    );
    if failed.is_empty() {
        step.ok(&note);
    } else {
        step.warn(&note);
    }
    if kept > 0 {
        ui::info(&format!(
            "kept {} in use again since the preview",
            plural(kept, "session")
        ));
    }
    for f in failed.iter().take(SHOWN) {
        ui::warn(f);
    }
    if !failed.is_empty() {
        return Err(CliError::runtime(format!(
            "{} could not be deleted",
            plural(failed.len(), "session")
        ))
        .hint("check the permissions of the files named above, then run the same command again")
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(n: u64) -> Session {
        Session {
            store: 0,
            project_dir: "-p".into(),
            id: format!("{n}"),
            last: SystemTime::UNIX_EPOCH,
            bytes: n << 20,
            details: 0,
        }
    }

    /// The picker deletes exactly the sessions of the ticked lines.
    #[test]
    fn ticks_pick_whole_groups() {
        let (a, b, c) = (session(300), session(200), session(5));
        let groups = [
            Group {
                name: "~/code/app\x1b[2J".into(),
                sessions: vec![&a, &c],
            },
            Group {
                name: "~/code/site".into(),
                sessions: vec![&b],
            },
        ];
        let ids = |ticked: &[usize]| -> Vec<&str> {
            ticked_sessions(&groups, ticked)
                .into_iter()
                .map(|s| s.id.as_str())
                .collect()
        };
        assert_eq!(ids(&[]), [""; 0]);
        assert_eq!(ids(&[1]), ["200"]);
        assert_eq!(ids(&[0, 1]), ["300", "5", "200"]);
        assert_eq!(
            choices(&groups, 80),
            [
                " 305.0 MB      2 sessions  ~/code/app\\x1b[2J",
                " 200.0 MB      1 session   ~/code/site",
            ]
        );
        for line in choices(&groups, 30) {
            assert!(console::measure_text_width(&line) <= 30, "{line}");
        }
    }

    #[test]
    fn paths_are_tidied() {
        let t = |p: &str| tidy(Path::new(p)).display().to_string();
        assert_eq!(t("/a/b/"), "/a/b");
        assert_eq!(t("/a/./b/../c"), "/a/c");
        assert_eq!(t("/.."), "/");
    }
}
