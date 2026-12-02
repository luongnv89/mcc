//! `mcc sync ALIAS --with PEER` (#141): two profiles on this machine synced
//! with each other, both ways, without the default.
//!
//! Each direction is the engine of `mcc sync` ([`copy::plan_with`]) with
//! the other profile as the source: paths are rewritten from one profile's dir
//! to the other's ([`Rewriter::between`]) and compared three-way against what
//! the pair sync last wrote into (or found shared by) the profile, kept in its
//! own `.mcc-sync.json` per peer ([`Manifest::pairs`]). So a path, MCP server or
//! settings key changed in one profile only is copied to the other; one
//! changed in both, or on the first pair sync one they have differently, is a
//! conflict kept in both. Nothing only one profile has is removed (there is
//! no `--prune`; a file or symlink standing where the other has a folder is
//! replaced once the user confirms), and no conflict is overwritten (there is
//! no `--force`).
//!
//! Neither profile may be the default: its MCP servers live in
//! `~/.claude.json`, and profiles link to it and share its plugins. Items either
//! profile links to the default, and the plugins when either shares the
//! default's, are left out. The default, every other profile, their records
//! and `config.toml` are never written (settings changed in profiles are not
//! gathered into the default, as `mcc sync ALIAS` does). Both profiles are
//! written under one transaction: when either fails, both are rolled back
//! and neither record moves.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::sync::{self as sync_cmd, Ask, Consent};
use crate::cli::SyncArgs;
use crate::config::Config;
use crate::copy::{self, Action, Base, Plan, Rewriter, Secrets, Spec};
use crate::error::CliError;
use crate::manifest::{self, Manifest};
use crate::paths::Paths;
use crate::settings_sync::{Category, Outcome};
use crate::txn::{self, Transaction};
use crate::{fsutil, ui};

/// A profile's MCP servers file, in its dir.
const MCP_FILE: &str = ".claude.json";

/// One of the two profiles, as the side that receives the other's changes.
struct Side {
    alias: String,
    dir: PathBuf,
    /// Its whole sync record: the default's part and every pair's, saved
    /// back with only this pair's base replaced.
    record: Manifest,
    /// What the pair sync last wrote into it from the other profile, with
    /// every item of this sync tracked ([`pair_base`]).
    base: Manifest,
    /// The other profile's paths, rewritten to this one's.
    rw: Rewriter,
    /// The shared secrets the user agreed to copy into it, and what was
    /// asked.
    consent: Consent,
    plan: Plan,
}

impl Side {
    /// Plan what it takes from the profile at `from`.
    fn plan_from(&self, from: &Path, spec: &Spec) -> Result<Plan> {
        plan_into(
            &self.dir,
            &self.rw,
            &self.base,
            from,
            spec,
            &self.consent.agreed,
        )
    }
}

/// [`copy::plan_with`] from the profile at `from` into the one at `into`,
/// three-way against `base`, never pruning or forcing; shared secrets held
/// except `approved`.
fn plan_into(
    into: &Path,
    rw: &Rewriter,
    base: &Manifest,
    from: &Path,
    spec: &Spec,
    approved: &BTreeSet<String>,
) -> Result<Plan> {
    copy::plan_with(
        from,
        &from.join(MCP_FILE),
        into,
        spec,
        rw,
        false,
        &Base {
            manifest: Some(base),
            force: false,
            secrets: Secrets::HeldExcept(approved),
        },
    )
}

pub(crate) fn run(
    paths: &Paths,
    cfg: &Config,
    args: &SyncArgs,
    peer: &str,
    ask: &mut dyn Ask,
) -> Result<()> {
    for (set, flag, hint) in [
        (
            args.all,
            "--all",
            "`mcc sync --all` syncs every profile from the default; --with syncs two named profiles",
        ),
        (
            args.force,
            "--force",
            "a conflict is kept in both profiles: give it the same content in both, then sync them again",
        ),
        (
            args.prune,
            "--prune",
            "a pair sync never removes what only one profile has: remove the path from both profiles yourself",
        ),
    ] {
        if set {
            return Err(CliError::usage(format!(
                "--with can't be used with {flag}: a pair sync never {}",
                match flag {
                    "--all" => "names more than two profiles",
                    "--force" => "overwrites a conflict",
                    _ => "removes what only one profile has",
                }
            ))
            .hint(hint)
            .into());
        }
    }
    let alias = args.alias.as_deref().expect("clap requires alias or --all");
    for (name, other) in [(alias, peer), (peer, alias)] {
        if matches!(name, "default" | "claude") {
            return Err(CliError::usage(
                "the default profile can't be synced with --with: it is the source of every other sync",
            )
            .hint(format!("`mcc sync {other}` syncs \"{other}\" from the default"))
            .into());
        }
    }
    if alias == peer {
        return Err(CliError::usage(format!(
            "--with names \"{alias}\" itself; name another profile"
        ))
        .hint(format!("example: mcc sync {alias} --with OTHER"))
        .into());
    }
    for name in [alias, peer] {
        if !cfg.profiles.contains_key(name) {
            return Err(super::unknown_profile(name));
        }
        let dir = &cfg.profiles[name].dir;
        if !dir.is_dir() {
            return Err(CliError::runtime(format!(
                "profile directory {} is missing",
                paths.display(dir)
            ))
            .hint(format!(
                "remove the stale entry with `mcc delete {name} --yes`"
            ))
            .into());
        }
    }
    let (a_dir, b_dir) = (
        cfg.profiles[alias].dir.clone(),
        cfg.profiles[peer].dir.clone(),
    );
    if a_dir == b_dir {
        return Err(CliError::usage(format!(
            "\"{alias}\" and \"{peer}\" are the same directory, {}",
            paths.display(&a_dir)
        ))
        .hint("name two profiles with directories of their own")
        .into());
    }
    let full = copy::spec(args.only.as_deref(), &cfg.sync)?;
    // Items either profile links to the default (the plugins too, when
    // either shares the default's): writing them would write through the
    // link into the default.
    let mut linked = super::link::linked(cfg, &a_dir);
    linked.extend(super::link::linked(cfg, &b_dir));
    linked.sort();
    linked.dedup();
    linked.retain(|g| full.items.iter().any(|i| &i.group == g));
    if !linked.is_empty() {
        ui::info(&format!(
            "linked to the default profile in \"{alias}\" or \"{peer}\": {} (a pair sync leaves them alone)",
            linked.join(", ")
        ));
    }
    let spec = full.without(&linked);

    let (a_record, b_record) = (
        load_record(paths, alias, &a_dir)?,
        load_record(paths, peer, &b_dir)?,
    );
    // A record of the pair is used only while both profiles have theirs:
    // one alone (the other's lost, or a new profile under the peer's
    // alias) would let its side's content win where the other can't tell.
    let paired = a_record.pairs.contains_key(peer) && b_record.pairs.contains_key(alias);
    let side =
        |name: &str, dir: &Path, record: Manifest, other: &str, other_dir: &Path| -> Result<Side> {
            let previous = record.pairs.get(other).filter(|_| paired);
            let base = pair_base(previous, &spec, dir);
            Ok(Side {
                alias: name.to_string(),
                dir: dir.to_path_buf(),
                record,
                base,
                rw: Rewriter::between(paths, cfg, other_dir, dir)?,
                consent: Consent::default(),
                plan: Plan::default(),
            })
        };
    let mut a = side(alias, &a_dir, a_record, peer, &b_dir)?;
    let mut b = side(peer, &b_dir, b_record, alias, &a_dir)?;
    for (into, from) in [(&mut a, &b_dir), (&mut b, &a_dir)] {
        let source = format!("\"{}\"", if into.alias == alias { peer } else { alias });
        let (plan, consent) = sync_cmd::plan_asking(
            &source,
            &into.alias,
            &BTreeSet::new(),
            Some(&into.base),
            args.dry_run,
            ask,
            &mut |approved| plan_into(&into.dir, &into.rw, &into.base, from, &spec, approved),
        )?;
        into.plan = plan;
        into.consent = consent;
    }
    reconcile(&mut a, &mut b, &spec)?;
    for (into, from) in [(&a, peer), (&b, alias)] {
        for rel in &into.plan.unreadable {
            ui::warn(&format!(
                "\"{from}\"'s {} is not a JSON object (or not valid JSON), so it is not synced to \"{}\": the keys tied to one account in it can't be told apart; fix it, then sync them again",
                rel.display(),
                into.alias
            ));
        }
    }

    report(&a, peer, args.dry_run);
    report(&b, alias, args.dry_run);
    let (na, nb) = (a.plan.status(), b.plan.status());
    let conflicts = na.conflicts.max(nb.conflicts);
    if conflicts > 0 {
        ui::hint(&format!(
            "a conflict is kept in both profiles until they agree: give it the same content in both (or remove it from one), then run `mcc sync {alias} --with {peer}` again"
        ));
    }
    let kept = if conflicts > 0 {
        format!(
            ", except {} (kept in both)",
            if conflicts == 1 {
                "1 conflict".to_string()
            } else {
                format!("{conflicts} conflicts")
            }
        )
    } else {
        String::new()
    };
    if args.dry_run {
        ui::result(
            true,
            &format!(
                "dry run — {} change(s) would be made in \"{alias}\" and {} in \"{peer}\"{kept}; nothing was written",
                na.behind, nb.behind
            ),
        );
        return Ok(());
    }
    let removals = a.plan.deletes(&a.dir) + b.plan.deletes(&b.dir);
    if removals > 0 && !args.yes {
        ui::require_interactive(
            "confirmation to remove files",
            "pass --yes to allow the removals",
        )?;
        if !ui::confirm(
            &format!("Remove {removals} item(s) that stand where a synced directory goes?"),
            false,
            "",
        )? {
            return Err(CliError::runtime("cancelled — nothing was written")
                .hint(format!(
                    "re-run `mcc sync {alias} --with {peer}` and confirm, or pass --yes"
                ))
                .into());
        }
    }
    let changed = a.plan.actionable() + b.plan.actionable();
    let mut txn = Transaction::new();
    if let Err(e) = apply_both(&mut a, &mut b, &spec, &mut txn) {
        let failures = txn.rollback(&txn::RESTORE, |u| undo(paths, u));
        let rolled = if failures.is_empty() {
            "both profiles were rolled back"
        } else {
            "rolling back left some paths as they were (see above)"
        };
        return Err(
            CliError::runtime(format!("the pair sync failed: {e:#}; {rolled}"))
                .hint(format!(
                    "fix the error, then run `mcc sync {alias} --with {peer}` again"
                ))
                .into(),
        );
    }
    txn.commit();
    ui::result(
        true,
        &if changed == 0 {
            format!("\"{alias}\" and \"{peer}\" are already in sync{kept}")
        } else {
            format!("\"{alias}\" and \"{peer}\" are now in sync{kept}")
        },
    );
    Ok(())
}

/// The profile's whole sync record (an empty one when it has none). One
/// that can't be read is refused: saving the pair's base would replace it.
fn load_record(paths: &Paths, alias: &str, dir: &Path) -> Result<Manifest> {
    match manifest::load_record(dir) {
        manifest::Loaded::Found(m) => Ok(m),
        manifest::Loaded::Missing => Ok(Manifest::default()),
        manifest::Loaded::Invalid(why) => Err(CliError::runtime(format!(
            "{} can't be read ({why}), so \"{alias}\" can't be synced with another profile",
            paths.display(&dir.join(manifest::FILE))
        ))
        .hint(format!(
            "run `mcc sync {alias}` to record it afresh from the default, or remove the file"
        ))
        .into()),
    }
}

/// The base a profile is compared with in a pair sync: what the pair sync
/// last wrote into it from that peer (`previous`; an empty record the first
/// time), with every item of `spec` tracked. An untracked item would be
/// compared two-way and overwritten; tracked with no record, what the
/// profile has there differently is a conflict.
fn pair_base(previous: Option<&Manifest>, spec: &Spec, dir: &Path) -> Manifest {
    let mut base = previous.cloned().unwrap_or_default();
    base.items
        .extend(spec.items.iter().map(|i| manifest::key(&i.rel)));
    if spec.mcp {
        base.items.insert(manifest::MCP_ITEM.into());
    }
    // Per-key settings only where the profile has a settings.json: with a
    // per-key record, a missing one reads as deleted there, and it would
    // never get the other's.
    if spec
        .items
        .iter()
        .any(|i| i.rel == Path::new(copy::SETTINGS_FILE))
        && std::fs::symlink_metadata(dir.join(copy::SETTINGS_FILE)).is_ok()
    {
        base.items.insert(manifest::SETTINGS_ITEM.into());
    }
    base
}

/// What both directions would write: paths, settings keys and MCP servers
/// each profile would take from the other. Each side changed it since the
/// pair's records (or they disagree): neither may win.
#[derive(Debug, Default, PartialEq)]
struct Overlap {
    files: BTreeSet<String>,
    keys: BTreeSet<String>,
    servers: BTreeSet<String>,
}

impl Overlap {
    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.keys.is_empty() && self.servers.is_empty()
    }
}

fn overlap(a: &Plan, b: &Plan) -> Overlap {
    // settings.json key by key on both sides: two keys taken each way
    // write the one file without a conflict.
    let per_key = a.settings.is_some() && b.settings.is_some();
    let files = |p: &Plan| -> BTreeSet<String> {
        p.changes
            .iter()
            .filter(|c| {
                !c.action.kept() && !c.dir && !(per_key && c.rel == Path::new(copy::SETTINGS_FILE))
            })
            .map(|c| manifest::key(&c.rel))
            .collect()
    };
    // Taken from the other profile: a key the profile's overlay sets is
    // its own (not in `categories`), whatever the other has.
    let keys = |p: &Plan| -> BTreeSet<String> {
        p.settings.as_ref().map_or_else(BTreeSet::new, |s| {
            s.added
                .iter()
                .chain(&s.updated)
                .chain(&s.removed)
                .filter(|k| s.categories.contains_key(*k))
                .cloned()
                .collect()
        })
    };
    let servers = |p: &Plan| -> BTreeSet<String> {
        p.mcp.as_ref().map_or_else(BTreeSet::new, |m| {
            m.added.iter().chain(&m.updated).cloned().collect()
        })
    };
    Overlap {
        files: files(a).intersection(&files(b)).cloned().collect(),
        keys: keys(a).intersection(&keys(b)).cloned().collect(),
        servers: servers(a).intersection(&servers(b)).cloned().collect(),
    }
}

/// `base` without what `o` names: with no record, each reads as changed on
/// both sides, a conflict.
fn forget(base: &mut Manifest, o: &Overlap) {
    for f in &o.files {
        base.files.remove(f);
    }
    for k in &o.keys {
        base.settings.remove(k);
    }
    for s in &o.servers {
        base.mcp.remove(s);
    }
}

/// Make anything both directions would write a conflict on both sides:
/// forget it from both bases and plan again. A path that still is
/// (a settings file one side syncs whole, say) is kept in both.
fn reconcile(a: &mut Side, b: &mut Side, spec: &Spec) -> Result<()> {
    for _ in 0..2 {
        let o = overlap(&a.plan, &b.plan);
        if o.is_empty() {
            return Ok(());
        }
        forget(&mut a.base, &o);
        forget(&mut b.base, &o);
        a.plan = a.plan_from(&b.dir, spec)?;
        b.plan = b.plan_from(&a.dir, spec)?;
    }
    let o = overlap(&a.plan, &b.plan);
    if !o.keys.is_empty() || !o.servers.is_empty() {
        return Err(CliError::runtime(format!(
            "\"{}\" and \"{}\" would each take the other's {}; nothing was written",
            a.alias,
            b.alias,
            o.keys
                .iter()
                .map(|k| format!("settings key {k}"))
                .chain(o.servers.iter().map(|s| format!("MCP server \"{s}\"")))
                .collect::<Vec<_>>()
                .join(", ")
        ))
        .hint("give them the same value in both profiles, then sync them again")
        .into());
    }
    for plan in [&mut a.plan, &mut b.plan] {
        for c in &mut plan.changes {
            if !c.action.kept() && !c.dir && o.files.contains(&manifest::key(&c.rel)) {
                c.action = Action::Conflict;
                c.forced = false;
            }
        }
    }
    Ok(())
}

/// One profile's section of the output: what it gets from `from` (would get,
/// in a dry run), what it keeps as only it changed it, and the conflicts.
/// Settings keys and MCP servers by name, never a value.
fn report(side: &Side, from: &str, dry_run: bool) {
    let plan = &side.plan;
    let into = &side.alias;
    ui::header(&format!("Sync \"{from}\" → \"{into}\""));
    let per_key = plan.settings.is_some();
    let mut lines = Vec::new();
    for c in &plan.changes {
        if c.dir || (per_key && c.rel == Path::new(copy::SETTINGS_FILE)) {
            continue;
        }
        let rel = c.rel.display();
        lines.push(match c.action {
            Action::Add => format!("+ {rel}"),
            Action::Update => format!("~ {rel}"),
            Action::Remove => format!("- {rel}"),
            Action::LocalEdit => format!("= {rel} (changed only in \"{into}\"; kept)"),
            Action::Conflict => {
                format!("! {rel} (conflict: changed in both profiles; kept in both)")
            }
            Action::Extra => continue,
        });
    }
    if let Some(m) = &plan.mcp {
        lines.extend(m.added.iter().map(|s| format!("+ MCP server \"{s}\"")));
        lines.extend(m.updated.iter().map(|s| format!("~ MCP server \"{s}\"")));
        lines.extend(m.conflicts.iter().map(|s| {
            format!("! MCP server \"{s}\" (conflict: changed in both profiles; kept in both)")
        }));
    }
    if let Some(s) = &plan.settings {
        let taken = s
            .added
            .iter()
            .chain(&s.updated)
            .map(|k| {
                (
                    k,
                    if side.consent.agreed.contains(k) {
                        Outcome::Approved
                    } else {
                        Outcome::Synced
                    },
                )
            })
            .chain(s.removed.iter().map(|k| (k, Outcome::Removed)));
        for (key, outcome) in taken {
            if let Some(category) = s.categories.get(key) {
                lines.push(format!(
                    "{} {key}: {} · from \"{from}\" · {}",
                    copy::SETTINGS_FILE,
                    category.as_str(),
                    outcome.describe(dry_run, false)
                ));
            }
        }
        lines.extend(s.conflicts.iter().map(|k| {
            format!(
                "! {} {k} (conflict: changed in both profiles; kept in both)",
                copy::SETTINGS_FILE
            )
        }));
    }
    for (h, outcome) in &side.consent.held {
        if *outcome == Outcome::Approved && h.file == copy::SETTINGS_FILE && per_key {
            continue;
        }
        lines.push(format!(
            "{}: {} · from \"{from}\" · {}",
            h.label(),
            Category::SharedSecret.as_str(),
            outcome.describe(dry_run, false)
        ));
    }
    let limit = if ui::settings().verbose {
        usize::MAX
    } else {
        15
    };
    for line in lines.iter().take(limit) {
        ui::info(line);
    }
    if lines.len() > limit {
        ui::hint(&format!(
            "…and {} more (use --verbose to list all)",
            lines.len() - limit
        ));
    }
    let status = plan.status();
    ui::info(&format!(
        "\"{into}\": {} change(s) {}{}",
        status.behind,
        if dry_run { "would be made" } else { "to make" },
        if status.conflicts > 0 {
            format!(", {} conflict(s) kept", status.conflicts)
        } else {
            String::new()
        }
    ));
    if side
        .consent
        .held
        .iter()
        .any(|(_, o)| matches!(o, Outcome::Skipped(_)))
    {
        ui::hint(&format!(
            "a shared secret reaches the other profile only once you agree: run `mcc sync {into} --with {from}` at a terminal to be offered it (--yes never agrees)"
        ));
    }
}

/// Write both profiles, each from the other, then each one's record of the
/// pair, recording in `txn` how to undo each profile before it is written.
fn apply_both(a: &mut Side, b: &mut Side, spec: &Spec, txn: &mut Transaction<Undo>) -> Result<()> {
    let progress = ui::is_interactive() && !ui::settings().quiet;
    for (into, from) in [(&*a, &b.dir), (&*b, &a.dir)] {
        txn.record(prepare(into)?);
        if into.plan.actionable() > 0 {
            copy::apply(&into.plan, from, &into.dir, &into.rw, progress)?;
        }
    }
    // What each profile now has as the other gives it: planned again after
    // both are written, so what one took from the other is in both records.
    let next_a = a.plan_from(&b.dir, spec)?;
    let next_b = b.plan_from(&a.dir, spec)?;
    let (a_alias, b_alias) = (a.alias.clone(), b.alias.clone());
    for (side, next, peer) in [(&mut *a, next_a, b_alias), (&mut *b, next_b, a_alias)] {
        let mut base = next.manifest(Some(&side.base));
        base.declined_secrets
            .extend(side.consent.declined.iter().cloned());
        base.pairs.clear();
        side.record.pairs.insert(peer, base);
        side.record.save(&side.dir)?;
    }
    Ok(())
}

/// How to undo what a pair sync wrote into one profile.
struct Undo {
    dir: PathBuf,
    /// The backup of what it overwrites, and those paths.
    backup: Option<PathBuf>,
    restore: Vec<PathBuf>,
    /// What it creates, outermost first.
    added: Vec<PathBuf>,
    /// The sync record's bytes before, `None` when it had none.
    record: Option<Vec<u8>>,
}

/// Back up what applying `side`'s plan overwrites (as `mcc sync` does, to
/// `<profile>/.mcc-backup/<timestamp>/`), and note what it creates.
fn prepare(side: &Side) -> Result<Undo> {
    let record_path = side.dir.join(manifest::FILE);
    let record = match std::fs::read(&record_path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("reading {}", record_path.display())),
    };
    let mut undo = Undo {
        dir: side.dir.clone(),
        backup: None,
        restore: Vec::new(),
        added: Vec::new(),
        record,
    };
    if side.plan.actionable() == 0 {
        return Ok(undo);
    }
    let rels: Vec<PathBuf> = sync_cmd::BACKED_UP
        .iter()
        .map(PathBuf::from)
        .chain(side.plan.backup_paths(&side.dir))
        .collect();
    undo.restore = copy::outermost_existing(&side.dir, rels.clone());
    undo.added = added_paths(&side.plan, &side.dir);
    undo.backup = sync_cmd::backup_rels(&side.dir, rels)?;
    Ok(undo)
}

/// The paths applying `plan` creates in `dir`: for each path written, the
/// outermost part of it the profile lacks now.
fn added_paths(plan: &Plan, dir: &Path) -> Vec<PathBuf> {
    let missing = |rel: &Path| std::fs::symlink_metadata(dir.join(rel)).is_err();
    let mut out = BTreeSet::new();
    for c in &plan.changes {
        if !matches!(c.action, Action::Add | Action::Update) {
            continue;
        }
        let mut acc = PathBuf::new();
        for part in c.rel.components() {
            acc.push(part);
            if missing(&acc) {
                out.insert(acc);
                break;
            }
        }
    }
    if plan.mcp.as_ref().is_some_and(|m| !m.is_empty()) && missing(Path::new(MCP_FILE)) {
        out.insert(PathBuf::from(MCP_FILE));
    }
    out.into_iter().collect()
}

/// Undo one profile ([`Undo`]): remove what was created, put back what was
/// overwritten, and its sync record as it was.
fn undo(paths: &Paths, u: Undo) -> (String, Result<()>) {
    let res = (|| -> Result<()> {
        for rel in &u.added {
            fsutil::remove_any(&u.dir.join(rel))?;
        }
        if let Some(backup) = &u.backup {
            for rel in &u.restore {
                let dst = u.dir.join(rel);
                fsutil::remove_any(&dst)?;
                fsutil::copy_path(&backup.join(rel), &dst)?;
            }
        }
        let record = u.dir.join(manifest::FILE);
        match &u.record {
            Some(bytes) => fsutil::write_atomic(&record, bytes),
            None => fsutil::remove_any(&record),
        }
    })();
    (paths.display(&u.dir), res)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::copy::{Change, McpChange, SettingsChange};

    fn change(action: Action, rel: &str) -> Change {
        Change {
            action,
            rel: PathBuf::from(rel),
            group: "g".into(),
            rewrite: false,
            dir: false,
            forced: false,
        }
    }

    fn settings(updated: &[&str], taken: &[&str]) -> SettingsChange {
        let mut s = SettingsChange::default();
        s.updated = updated.iter().map(|k| k.to_string()).collect();
        s.categories = taken
            .iter()
            .map(|k| (k.to_string(), Category::Basic))
            .collect::<BTreeMap<_, _>>();
        s
    }

    fn plan(changes: Vec<Change>, settings: Option<SettingsChange>) -> Plan {
        let mut p = Plan::default();
        p.changes = changes;
        p.settings = settings;
        p
    }

    fn mcp(added: &[&str], updated: &[&str]) -> Option<McpChange> {
        let mut m = McpChange::default();
        m.added = added.iter().map(|s| s.to_string()).collect();
        m.updated = updated.iter().map(|s| s.to_string()).collect();
        Some(m)
    }

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// Only what each direction would write, both ways, is an overlap:
    /// kept paths, directories, settings keys a profile's own overlay sets,
    /// and settings.json as a file when both sync it key by key are not.
    #[test]
    fn overlap_is_what_both_directions_would_write() {
        let mut dir = change(Action::Add, "skills/x");
        dir.dir = true;
        let mut a = plan(
            vec![
                change(Action::Update, "CLAUDE.md"),
                change(Action::Update, "settings.json"),
                change(Action::LocalEdit, "agents/y.md"),
                dir.clone(),
            ],
            Some(settings(
                &["model", "theme", "env.X"],
                &["model", "theme", "env.X"],
            )),
        );
        a.mcp = mcp(&["fs"], &[]);
        // env.X is b's overlay's: its own, not taken from a.
        let mut b = plan(
            vec![
                change(Action::Update, "CLAUDE.md"),
                change(Action::Update, "settings.json"),
                change(Action::Update, "agents/y.md"),
                dir,
            ],
            Some(settings(&["model", "env.X"], &["model"])),
        );
        b.mcp = mcp(&[], &["fs", "other"]);
        let o = overlap(&a, &b);
        assert_eq!(
            o,
            Overlap {
                files: set(&["CLAUDE.md"]),
                keys: set(&["model"]),
                servers: set(&["fs"]),
            }
        );
        // Forgotten from a base, each is changed on both sides next time.
        let mut base = Manifest::default();
        base.files.insert("CLAUDE.md".into(), "h".into());
        base.files.insert("agents/y.md".into(), "h".into());
        base.settings.insert("model".into(), "h".into());
        base.settings.insert("theme".into(), "h".into());
        base.mcp.insert("fs".into(), "h".into());
        forget(&mut base, &o);
        assert_eq!(base.files.keys().collect::<Vec<_>>(), ["agents/y.md"]);
        assert_eq!(base.settings.keys().collect::<Vec<_>>(), ["theme"]);
        assert!(base.mcp.is_empty());

        // settings.json synced whole on one side: the file is an overlap.
        a.settings = None;
        assert_eq!(overlap(&a, &b).files, set(&["CLAUDE.md", "settings.json"]));
        assert!(overlap(&Plan::default(), &b).is_empty());
    }

    /// Every item is tracked, so what a profile has differently with no
    /// record is a conflict; per-key settings only with a settings.json.
    #[test]
    fn pair_base_tracks_every_item() {
        let d = tempfile::tempdir().unwrap();
        let spec = copy::spec(None, &Default::default()).unwrap();
        let base = pair_base(None, &spec, d.path());
        for i in &spec.items {
            assert!(base.items.contains(&manifest::key(&i.rel)), "{:?}", i.rel);
        }
        assert!(base.items.contains(manifest::MCP_ITEM));
        assert!(!base.items.contains(manifest::SETTINGS_ITEM));
        assert!(base.files.is_empty());

        std::fs::write(d.path().join(copy::SETTINGS_FILE), "{}").unwrap();
        let mut previous = Manifest::default();
        previous.files.insert("CLAUDE.md".into(), "h".into());
        let only = copy::spec(Some(&["claude-md".into()]), &Default::default()).unwrap();
        let base = pair_base(Some(&previous), &spec, d.path());
        assert!(base.items.contains(manifest::SETTINGS_ITEM));
        assert_eq!(base.files["CLAUDE.md"], "h");
        let base = pair_base(Some(&previous), &only, d.path());
        assert_eq!(base.items, set(&["CLAUDE.md"]));
    }

    /// What a rollback removes: the outermost new path of each write.
    #[test]
    fn added_paths_are_the_outermost_new_ones() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("skills/old")).unwrap();
        std::fs::write(d.path().join("CLAUDE.md"), "x").unwrap();
        let mut new_dir = change(Action::Add, "skills/new");
        new_dir.dir = true;
        let mut p = plan(
            vec![
                new_dir,
                change(Action::Add, "skills/new/SKILL.md"),
                change(Action::Add, "skills/old/SKILL.md"),
                change(Action::Update, "CLAUDE.md"),
                change(Action::Add, "agents/deep/x.md"),
                change(Action::Conflict, "commands/c.md"),
            ],
            None,
        );
        assert_eq!(
            added_paths(&p, d.path()),
            ["agents", "skills/new", "skills/old/SKILL.md"].map(PathBuf::from)
        );
        p.mcp = mcp(&["fs"], &[]);
        assert!(added_paths(&p, d.path()).contains(&PathBuf::from(MCP_FILE)));
    }
}
