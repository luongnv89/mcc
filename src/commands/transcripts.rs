//! `mcc transcripts` — how much disk space Claude Code's session transcripts
//! take, by account or project.
//!
//! The rows go to stdout, everything else to stderr.

use std::cmp::Reverse;
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::time::SystemTime;

use anyhow::Result;

use crate::cli::{TranscriptsArgs, TranscriptsBy};
use crate::config::Config;
use crate::paths::Paths;
use crate::table::{Cell, Column, Table};
use crate::transcripts::{self, Scan, Session};
use crate::{metrics, ui};

/// The sessions of one row.
#[derive(Debug)]
struct Group {
    name: String,
    bytes: u64,
    details: u64,
    sessions: usize,
    last: SystemTime,
}

pub fn run(paths: &Paths, cfg: &Config, args: &TranscriptsArgs) -> Result<()> {
    let scan = transcripts::scan(transcripts::stores(paths, cfg));
    let sessions: Vec<&Session> = scan.sessions.iter().collect();
    if sessions.is_empty() {
        ui::info("no transcripts");
    } else {
        let by = args.by.unwrap_or(TranscriptsBy::Account);
        let groups = group(paths, &scan, &sessions, by);
        print_table(&table(by, &groups))?;
        summary(&sessions);
    }
    unreadable_note(&scan);
    Ok(())
}

fn key(paths: &Paths, scan: &Scan, s: &Session, by: TranscriptsBy) -> String {
    match by {
        TranscriptsBy::Project => paths.display(Path::new(scan.project(s))),
        TranscriptsBy::Account => scan.store(s).label(),
    }
}

/// One group per account or project, the biggest first.
fn group(paths: &Paths, scan: &Scan, sessions: &[&Session], by: TranscriptsBy) -> Vec<Group> {
    let mut groups: std::collections::BTreeMap<String, Group> = Default::default();
    for s in sessions {
        let name = key(paths, scan, s, by);
        let g = groups.entry(name.clone()).or_insert(Group {
            name,
            bytes: 0,
            details: 0,
            sessions: 0,
            last: s.last,
        });
        g.bytes += s.bytes;
        g.details += s.details;
        g.sessions += 1;
        g.last = g.last.max(s.last);
    }
    let mut groups: Vec<Group> = groups.into_values().collect();
    groups.sort_by_key(|g| Reverse(g.bytes));
    groups
}

fn table(by: TranscriptsBy, groups: &[Group]) -> Table {
    let name = match by {
        TranscriptsBy::Account => "ACCOUNT",
        TranscriptsBy::Project => "PROJECT",
    };
    let total: u64 = groups.iter().map(|g| g.bytes).sum();
    Table {
        columns: vec![
            Column::left(name),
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
                    Cell::Text(g.name.clone()),
                    Cell::Share(share(g.bytes, total)),
                    Cell::Text(ui::human_size(g.bytes)),
                    Cell::Text(ui::human_size(g.details)),
                    Cell::Text(g.sessions.to_string()),
                    Cell::Text(metrics::ago(Some(g.last))),
                ]
            })
            .collect(),
    }
}

fn share(bytes: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        bytes as f64 / total as f64 * 100.0
    }
}

/// Columns and bars on a terminal, tab-separated lines anywhere else.
fn print_table(table: &Table) -> Result<()> {
    let mut out = std::io::stdout().lock();
    if !styled() {
        for l in table.plain() {
            writeln!(out, "{l}")?;
        }
        return Ok(());
    }
    let r = table.styled(ui::terminal_width().unwrap_or(80).max(20));
    for l in &r.lines {
        writeln!(out, "{l}")?;
    }
    drop(out);
    if !r.hidden.is_empty() {
        ui::hint(&format!(
            "hidden: {} · widen the terminal to see them",
            r.hidden.join(", ").to_lowercase()
        ));
    }
    Ok(())
}

fn styled() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("TERM").is_none_or(|t| t != "dumb")
}

fn summary(sessions: &[&Session]) {
    let sum = |f: fn(&Session) -> u64| sessions.iter().map(|s| f(s)).sum::<u64>();
    ui::info(&format!(
        "{} in {} · {} of it details (subagent transcripts and tool outputs)",
        ui::human_size(sum(|s| s.bytes)),
        plural(sessions.len(), "session"),
        ui::human_size(sum(|s| s.details)),
    ));
}

fn unreadable_note(scan: &Scan) {
    if scan.unreadable > 0 {
        ui::warn(&format!(
            "{} could not be read and is not counted",
            plural(scan.unreadable, "file or folder")
        ));
    }
}

fn plural(n: usize, one: &str) -> String {
    match (n, one) {
        (1, _) => format!("1 {one}"),
        (_, "file or folder") => format!("{n} files or folders"),
        _ => format!("{n} {one}s"),
    }
}
