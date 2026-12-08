//! The usage export (#152): `~/.mcc/share/usage/<alias>.json`, schema
//! `mcc-usage/1`, a public contract for other local apps (first: CUStats
//! for Mac, a sandboxed app that reads files only and never runs mcc).
//!
//! Every write of a profile's statusline cache (`state/<alias>/usage.json`)
//! also writes its export: the `mcc statusline` shim (`statusline`), `mcc
//! usage --all` (`live`) and the `--remote` merge (`remote`). The export
//! adds what the cache lacks: a schema, the account's identity (account
//! and organization UUIDs and the organization type, never the email) and
//! ISO-8601 UTC times. A window that has reset by the time it is written is
//! `null`, as `mcc usage` drops it. API-key profiles (no rate limits) and
//! Devin get none.
//!
//! The shim runs many times a minute ([`session_identity`],
//! [`write_for_session`]), so it is bounded and
//! lock-free: the config is the one the caller already loaded; the
//! profile's state file is parsed (for its identifiers only, the rest
//! skipped) only when its fingerprint (inode, size, mtime, ctime, taken
//! from the very file read, once it has been still for 2 seconds) differs
//! from the one remembered in `state/<alias>/export-identity.json`, and
//! read once for both its cache record and its export; then one atomic
//! write. After a profile's account changed (`mcc default`, `mcc login`,
//! or an in-session `/login` the shim itself notices: [`note_account`],
//! #160), the shim also checks when the session started
//! ([`predates_switch`]). It never
//! logs, and the callers ignore its errors. Whenever the identity is in
//! doubt, no export is written: the one there stays. So a session whose
//! `CLAUDE_CONFIG_DIR` is set to the default dir gets none (its cache
//! still): Claude Code keeps that login apart from `~/.claude.json`'s.
//!
//! `mcc usage --all` and the `--remote` merge get their numbers seconds or
//! minutes before they write them (a token refresh, an SSH fan-out). So
//! they take a [`Lookup`] first, recording each profile's account, and
//! write an export only for a profile whose account is still that one and
//! wasn't switched since: a `mcc default`, `mcc login` or in-session
//! `/login` meanwhile would otherwise pair one account's numbers with
//! another's identity.
//!
//! A cache record names the account that measured it ([`MeasuredBy`]).
//! The `--remote` merge exports another point (another machine's, or
//! another profile's of the same account) only when that point records the
//! same account (`account_uuid`, `org_uuid`) as the profile: its rows match
//! accounts by what their state files say now, which an account change
//! that left the cache in place would get wrong. A cache written by an
//! older mcc carries no account, so it is never exported.
//!
//! The status-line shim merges the cache and the export with what is
//! already there ([`save_cache`], [`merge_record`]), so that within one
//! account its sessions never step the numbers backwards inside a window
//! (#153). A live lookup (`mcc usage --all`) replaces both: it is what the
//! server says now.
//!
//! The contract (README, `docs/mcc-usage-1.schema.json`): fields are only
//! ever added; a change that breaks readers bumps the `schema` major.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use chrono::{DateTime, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::commands::statusline::DEFAULT_PROFILE;
use crate::config::{Account, Config};
use crate::paths::Paths;

/// The export's `schema` value. Its major changes only on a breaking change.
pub const SCHEMA: &str = "mcc-usage/1";

/// Which writer produced the numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Claude Code's status line, through the `mcc statusline` shim.
    Statusline,
    /// A live lookup (`mcc usage --all`).
    Live,
    /// The `mcc usage --remote` merge: newer numbers of the same account.
    Remote,
}

/// The account a profile is signed in to, as the export names it. No email
/// and no organization name: only opaque identifiers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub account_uuid: Option<String>,
    pub org_uuid: Option<String>,
    pub org_type: Option<String>,
}

impl Identity {
    fn of(a: &Account) -> Self {
        Self {
            account_uuid: a.uuid.clone(),
            org_uuid: a.organization_uuid.clone(),
            org_type: a.organization_type.clone(),
        }
    }
}

/// One window of the export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportWindow {
    pub used_percentage: f64,
    /// ISO-8601 UTC; `null` when Claude Code gave no reset time.
    pub resets_at: Option<String>,
}

/// The export file, field for field (and in this order).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Export {
    pub schema: String,
    pub alias: String,
    pub account_uuid: Option<String>,
    pub org_uuid: Option<String>,
    pub org_type: Option<String>,
    pub measured_at: String,
    pub written_at: String,
    pub source: Source,
    pub five_hour: Option<ExportWindow>,
    pub seven_day: Option<ExportWindow>,
}

/// `~/.mcc/share/usage/<alias>.json`.
pub fn path(paths: &Paths, alias: &str) -> PathBuf {
    paths.share_usage_dir.join(format!("{alias}.json"))
}

fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The export for `alias` from `record`, a statusline cache record
/// (`usage.json`: `updated_at`, and `five_hour` / `seven_day` with
/// `used_percentage` and `resets_at`, epoch seconds or RFC 3339). Its
/// `updated_at` is when the numbers were measured. A window that has reset
/// by `now` (or, without a reset time, is a whole window old) is `None`,
/// as [`crate::usage`] drops it when reading the cache. `None` when the
/// record has no `updated_at`.
pub fn build(
    alias: &str,
    identity: &Identity,
    record: &Value,
    source: Source,
    now: DateTime<Utc>,
) -> Option<Export> {
    let measured = record.get("updated_at").and_then(crate::usage::timestamp)?;
    let window = |key: &str, length: chrono::Duration| {
        let w = record.get(key)?;
        let used_percentage = w.get("used_percentage")?.as_f64()?;
        let resets_at = w.get("resets_at").and_then(crate::usage::timestamp);
        let ends = resets_at.unwrap_or(measured + length);
        (ends > now).then(|| ExportWindow {
            used_percentage,
            resets_at: resets_at.map(iso),
        })
    };
    Some(Export {
        schema: SCHEMA.into(),
        alias: alias.into(),
        account_uuid: identity.account_uuid.clone(),
        org_uuid: identity.org_uuid.clone(),
        org_type: identity.org_type.clone(),
        measured_at: iso(measured),
        written_at: iso(now),
        source,
        five_hour: window("five_hour", chrono::Duration::hours(5)),
        seven_day: window("seven_day", chrono::Duration::days(7)),
    })
}

/// In a profile's state dir (private): the account its state file named
/// when the shim last read it, with that file's [`Fingerprint`], so an
/// unchanged state file isn't parsed again on every refresh.
pub const IDENTITY_FILE: &str = "export-identity.json";

/// A file changed this recently (or later) is never taken as unchanged by
/// its [`Fingerprint`]: a second change within the same clock tick of a
/// coarse file system could leave its times and size as they were.
const SETTLE: Duration = Duration::from_secs(2);

/// What tells a state file's versions apart, captured from the open file
/// that is read: any rewrite (in place, or a new file renamed over it)
/// changes its inode, size, mtime or ctime (which nothing can set back).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Fingerprint {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}

impl Fingerprint {
    fn of(m: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            dev: m.dev(),
            ino: m.ino(),
            len: m.size(),
            mtime: m.mtime(),
            mtime_ns: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_ns: m.ctime_nsec(),
        }
    }

    /// Whether the file had been left alone for [`SETTLE`] at `at`.
    fn settled(&self, at: SystemTime) -> bool {
        let ns = |s: i64, n: i64| i128::from(s) * 1_000_000_000 + i128::from(n);
        let Ok(at) = at.duration_since(UNIX_EPOCH) else {
            return false;
        };
        let last = ns(self.mtime, self.mtime_ns).max(ns(self.ctime, self.ctime_ns));
        i128::try_from(at.as_nanos()).unwrap_or(i128::MAX) - last
            >= i128::try_from(SETTLE.as_nanos()).unwrap_or(i128::MAX)
    }
}

/// [`IDENTITY_FILE`]: what the state file `state_json` named, when its
/// fingerprint was `fingerprint`. `account` is `None` for no account (the
/// identity is then the record's, taken from the config each time), else
/// one whose three identifiers are all known, which no record can change.
#[derive(Debug, Serialize, Deserialize)]
struct Remembered {
    state_json: PathBuf,
    fingerprint: Fingerprint,
    account: Option<Identity>,
}

/// The identity of profile `alias`: the account its state file's
/// `oauthAccount` names (what Claude Code is signed in to, so whose numbers
/// these are), completed from its `[profiles.<alias>.account]` record when
/// that is the same login (never mixing two organizations' fields, as
/// [`crate::metrics::profile_account`] does); the record alone when the
/// state file names no account. The default profile's state file is
/// `~/.claude.json`, and it has no record. Unknown fields are `None`.
///
/// `None` when in doubt: the state file can't be read or parsed right now,
/// or kept changing while it was read (Claude Code rewriting it, as after
/// an in-session `/login`). Then no export is written: the one already
/// there stays, and the next refresh reads the file again.
///
/// With `remember` (the shim), a state file whose fingerprint is the one
/// [`IDENTITY_FILE`] recorded is not parsed again.
fn identity(paths: &Paths, cfg: &Config, alias: &str, remember: bool) -> Option<Identity> {
    identity_with(paths, cfg, alias, remember, &SystemTime::now, &mut || {}).map(|(i, _)| i)
}

/// [`identity`], with the clock and a hook run between reading the state
/// file and remembering it, for the tests. Also says whether the state
/// file named an account (`false`: the identity is the record's).
fn identity_with(
    paths: &Paths,
    cfg: &Config,
    alias: &str,
    remember: bool,
    now: &dyn Fn() -> SystemTime,
    after_read: &mut dyn FnMut(),
) -> Option<(Identity, bool)> {
    let (recorded, state_json) = if alias == DEFAULT_PROFILE {
        (None, paths.default_json.clone())
    } else {
        match cfg.profiles.get(alias) {
            Some(p) => (p.account.clone(), p.dir.join(".claude.json")),
            None => (None, paths.profile_dir(alias).join(".claude.json")),
        }
    };
    let of_record = || recorded.as_ref().map(Identity::of).unwrap_or_default();
    let memo = paths.profile_state_dir(alias).join(IDENTITY_FILE);
    if remember && let Some(r) = remembered(&memo, &state_json, now()) {
        let named = r.account.is_some();
        return Some((r.account.unwrap_or_else(of_record), named));
    }
    let (read, fingerprint) = read_state(&state_json)?;
    after_read();
    let named = matches!(read, StateRead::Account(_));
    let (identity, keep) = match read {
        StateRead::Account(a) => {
            let complete =
                a.uuid.is_some() && a.organization_uuid.is_some() && a.organization_type.is_some();
            let id = Identity::of(&a.or_recorded(recorded.clone()));
            let keep = complete.then(|| Some(id.clone()));
            (id, keep)
        }
        StateRead::NoAccount => (of_record(), Some(None)),
        StateRead::Unreadable => {
            let _ = std::fs::remove_file(&memo);
            return None;
        }
    };
    if remember {
        // Only a fingerprint taken from the file that was read, and only
        // once that file had settled: else read it again next time.
        match (fingerprint.filter(|f| f.settled(now())), keep) {
            (Some(fingerprint), Some(account)) => {
                let r = Remembered {
                    state_json,
                    fingerprint,
                    account,
                };
                if let Ok(bytes) = serde_json::to_vec(&r) {
                    let _ = crate::fsutil::write_atomic(&memo, &bytes);
                }
            }
            _ => {
                let _ = std::fs::remove_file(&memo);
            }
        }
    }
    Some((identity, named))
}

/// What [`IDENTITY_FILE`] remembers of `state_json`, when that file's
/// fingerprint is still the one it was read with, and had settled.
fn remembered(memo: &Path, state_json: &Path, now: SystemTime) -> Option<Remembered> {
    let r: Remembered = serde_json::from_slice(&std::fs::read(memo).ok()?).ok()?;
    let current = Fingerprint::of(&std::fs::metadata(state_json).ok()?);
    (r.state_json == state_json && r.fingerprint == current && current.settled(now)).then_some(r)
}
/// What a state file says about its account.
#[derive(Debug, PartialEq)]
enum StateRead {
    Account(Account),
    /// No file, or no account in it (signed out).
    NoAccount,
    /// The file is there but can't be read or parsed.
    Unreadable,
}

/// The state file `state_json` and the [`Fingerprint`] of the very file
/// read (`None` when there is none). The path is checked again after the
/// read: a file rewritten meanwhile is read again, at most three times, then
/// `None` (still changing: in doubt).
fn read_state(state_json: &Path) -> Option<(StateRead, Option<Fingerprint>)> {
    use std::io::Read;
    for _ in 0..3 {
        let mut file = match std::fs::File::open(state_json) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Some((StateRead::NoAccount, None));
            }
            Err(_) => return Some((StateRead::Unreadable, None)),
        };
        let Ok(before) = file.metadata().map(|m| Fingerprint::of(&m)) else {
            return Some((StateRead::Unreadable, None));
        };
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            return Some((StateRead::Unreadable, None));
        }
        let after = std::fs::metadata(state_json).map(|m| Fingerprint::of(&m));
        if after.is_ok_and(|a| a == before) {
            return Some((parse_state(&bytes), Some(before)));
        }
    }
    None
}

/// The account in a Claude Code state file, parsed for its identifiers
/// alone: the rest of the file (often megabytes of project history) is
/// skipped without being kept. The email is read only to tell whether it
/// is the recorded login ([`Account::or_recorded`]); it is never written.
fn parse_state(bytes: &[u8]) -> StateRead {
    #[derive(Deserialize)]
    struct State {
        #[serde(rename = "oauthAccount", default)]
        oauth: Option<OAuth>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct OAuth {
        #[serde(default, deserialize_with = "lenient")]
        email_address: Option<String>,
        #[serde(default, deserialize_with = "lenient")]
        account_uuid: Option<String>,
        #[serde(default, deserialize_with = "lenient")]
        organization_uuid: Option<String>,
        #[serde(default, deserialize_with = "lenient")]
        organization_type: Option<String>,
    }
    /// A string, or `None` for anything else, so one odd field doesn't
    /// lose the others.
    fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        Ok(match Value::deserialize(d)? {
            Value::String(s) if !s.is_empty() => Some(s),
            _ => None,
        })
    }
    let Ok(state) = serde_json::from_slice::<State>(bytes) else {
        return StateRead::Unreadable;
    };
    let Some(o) = state.oauth else {
        return StateRead::NoAccount;
    };
    let a = Account {
        email: o.email_address,
        uuid: o.account_uuid,
        organization: None,
        organization_uuid: o.organization_uuid,
        organization_type: o.organization_type,
        recorded_at: None,
    };
    if a == Account::default() {
        StateRead::NoAccount
    } else {
        StateRead::Account(a)
    }
}

/// Whether `alias` has an export: the default profile and registered
/// profiles, unless Claude Code uses an API key there (no rate limits).
/// `mcc doctor` reports the export's health for these (#155).
pub(crate) fn exported(paths: &Paths, cfg: &Config, alias: &str) -> bool {
    match cfg.profiles.get(alias) {
        Some(p) => !p.is_api_key(),
        None => {
            alias == DEFAULT_PROFILE && !crate::config::settings_use_api_key(&paths.default_dir)
        }
    }
}

/// Write `alias`'s export from the cache `record` just written for it, by
/// a writer other than the shim ([`write_for_session`]). Only for the
/// profiles [`exported`] accepts: nothing for a directory mcc no longer
/// manages (a deleted profile's session still running) nor for an API-key
/// profile (the default one included). Nothing either when its identity is
/// in doubt ([`identity`], read from the state file each time): a wrong
/// identity is worse than an old file. Nor when the account is no longer
/// the one the [`Lookup`] (taken before the numbers were got) recorded
/// ([`Lookup::vouches_for`]); and for numbers measured elsewhere
/// ([`Guard::Borrowed`]), unless the record names the very account
/// ([`MeasuredBy`]). The folders are made 0755 and the file 0644, written
/// atomically (a temp file, `.<alias>.json.mcc-tmp-<pid>`, renamed over
/// it). Never logs.
pub fn write(
    paths: &Paths,
    cfg: &Config,
    alias: &str,
    record: &Value,
    source: Source,
    now: DateTime<Utc>,
    guard: Guard<'_>,
) -> Result<()> {
    if !exported(paths, cfg, alias) {
        return Ok(());
    }
    let Some(identity) = identity(paths, cfg, alias, false) else {
        return Ok(());
    };
    let (lookup, borrowed) = match guard {
        Guard::Own(l) => (l, false),
        Guard::Borrowed(l) => (l, true),
    };
    if !lookup.vouches_for(paths, alias, &identity) {
        return Ok(());
    }
    if borrowed && !MeasuredBy::of_record(record).is_some_and(|m| m.is_exactly(&identity)) {
        return Ok(());
    }
    // Never merged (#153), as their cache write replaced the cache's numbers
    // too: a live lookup is what the server says now, lower than what is
    // stored or not (limits reset inside a window), and the organization
    // type of numbers measured elsewhere is not known.
    write_as(paths, alias, &identity, record, source, now, false)
}

/// What [`write`] checks before it writes.
#[derive(Debug, Clone, Copy)]
pub enum Guard<'a> {
    /// The profile's own numbers, got since the lookup started (`mcc
    /// usage --all`): its account must be unchanged since.
    Own(&'a Lookup),
    /// Numbers measured elsewhere, another machine's or another profile's
    /// of the same account (the `--remote` merge): also, the record must
    /// name the profile's account and organization ([`MeasuredBy`]), both
    /// known. A record that names none (an older mcc's, or a session whose
    /// login is its own) is in doubt.
    Borrowed(&'a Lookup),
}

/// The status-line shim's identity for `alias`, read once a refresh for
/// both its cache record ([`MeasuredBy`]) and its export
/// ([`write_for_session`]): `None` when `alias` has no export
/// ([`exported`]) or its identity is in doubt. The identity
/// [`IDENTITY_FILE`] remembers is reused. When the state file names
/// another account than the one the shim saw last, that is an in-session
/// `/login` (or any sign-in mcc didn't make): it is recorded as an account
/// switch at `now` ([`note_account`], #160), before the caller checks
/// [`predates_switch`].
pub fn session_identity(
    paths: &Paths,
    cfg: &Config,
    alias: &str,
    now: DateTime<Utc>,
) -> Option<Identity> {
    if !exported(paths, cfg, alias) {
        return None;
    }
    let (identity, named) = identity_with(paths, cfg, alias, true, &SystemTime::now, &mut || {})?;
    if named {
        note_account(paths, alias, &identity, now);
    }
    Some(identity)
}

/// The shim's export of `alias`, from the cache `record` it just wrote,
/// under the identity [`session_identity`] gave. Never logs.
pub fn write_for_session(
    paths: &Paths,
    alias: &str,
    identity: &Identity,
    record: &Value,
    now: DateTime<Utc>,
) -> Result<()> {
    write_as(
        paths,
        alias,
        identity,
        record,
        Source::Statusline,
        now,
        true,
    )
}

fn write_as(
    paths: &Paths,
    alias: &str,
    identity: &Identity,
    record: &Value,
    source: Source,
    now: DateTime<Utc>,
    merge: bool,
) -> Result<()> {
    let Some(export) = build(alias, identity, record, source, now) else {
        return Ok(());
    };
    if !merge {
        return save(paths, &export);
    }
    let stored =
        read_small(&path(paths, alias)).and_then(|b| serde_json::from_slice::<Export>(&b).ok());
    save(paths, &merge_export(stored.as_ref(), export, now))
}

// ---------------------------------------------------------------------------
// Numbers that never step backwards within a window (#153)
// ---------------------------------------------------------------------------
//
// Several Claude Code sessions on one profile write the same cache and
// export, each with what it saw last; a session that refreshed a little
// earlier would write lower numbers back. Between sessions usage only
// rises inside a window, so the shim reads what is there and merges it
// with what it is about to write, per window:
//
// - the same `resets_at` (the same window; resets less than
//   [`SAME_WINDOW`] apart are one, as two writers may round it apart): the
//   higher `used_percentage`;
// - a later `resets_at` (a new window): the new one;
// - an earlier `resets_at` (an old window): ignored, the stored one stays;
// - one side without that window, or without a reset time: the incoming
//   side, except that a stored window still current at `now` is kept when
//   the incoming side has none.
//
// Stored numbers win over incoming ones only while the stored file's time
// (`updated_at`, `measured_at`) is at most [`MERGE_MAX_AGE`] older than the
// incoming numbers' and than `now` (and not later than `now`). While a file carries
// stored numbers its time stays as it was: so numbers that should not be
// there (a session still signed in to the old account after a `/login`,
// whose numbers are stamped with the new one) give way within that time
// once their writer stops, as they did before #153 at the next write.
// Otherwise the time only moves forward, never past `now`.
//
// Only ever within one account: both sides must name the same account,
// organization and organization type (a plan change starts over), all
// known. Otherwise, or when the stored file can't be read, the incoming
// numbers replace it, as before #153: a merge never puts one account's
// numbers under another's name. The points the `--remote` merge saves
// (another machine's or another profile's numbers, whose organization
// type is not known) never merge, in the cache (they name no `org_type`)
// or in the export ([`Guard::Borrowed`], and `source` `remote` on either
// side): they replace what is there, as before.
//
// Nor does a live lookup (`mcc usage --all`, [`Guard::Own`]): the server's
// answer now is newer than anything a session saw, and it is the only way
// a number lowered inside a window (limits reset early, the same
// `resets_at`) reaches the files. Merged, the stored 100% would win over
// the live 0% for [`MERGE_MAX_AGE`], again after each lookup that left the
// file's time where it was.
//
// No lock: a read, a merge and the same atomic write as before. Two writers
// racing may still lose one's merge (the last rename wins), never more.

/// A file read for a merge is at most this big (the cache and the export
/// are a few hundred bytes): anything bigger is not one, and is replaced.
const MERGE_READ_MAX: u64 = 64 * 1024;

/// Resets this close are the same window: the usage API gives fractions of
/// a second, which the cache cuts, where Claude Code's status line gives
/// whole seconds. Two windows of one kind are at least 5 hours apart.
const SAME_WINDOW: chrono::Duration = chrono::Duration::minutes(5);

/// Stored numbers older than this (by their file's time, against the
/// incoming numbers') no longer win: the incoming ones replace them.
const MERGE_MAX_AGE: chrono::Duration = chrono::Duration::minutes(10);

/// The cache key (#153) next to [`MeasuredBy`]'s: the organization type of
/// the account that measured a record's numbers, so a plan change within a
/// window is never merged with the old plan's numbers. Local only: it does
/// not travel with the numbers to another machine.
const ORG_TYPE_KEY: &str = "org_type";

/// The contents of `path` when it is a regular file of at most
/// [`MERGE_READ_MAX`] bytes. Opened without blocking, so a FIFO put there
/// can't hold up the status line.
fn read_small(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MERGE_READ_MAX + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MERGE_READ_MAX).then_some(bytes)
}

/// One window, as the merge compares it.
#[derive(Debug, Clone, Copy)]
struct Point {
    used_percentage: f64,
    resets_at: Option<DateTime<Utc>>,
}

/// What the merge of one window keeps.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Keep {
    /// The incoming window as it is (`None` included).
    Incoming,
    /// The stored window as it is.
    Stored,
    /// The incoming window, with this (the higher, stored) percentage.
    Higher(f64),
}

impl Keep {
    /// Whether it keeps stored numbers.
    fn stored(self) -> bool {
        self != Keep::Incoming
    }
}

/// The merge of one window, `stored` and `incoming` being the same
/// account's (see above).
fn keep(stored: Option<Point>, incoming: Option<Point>, now: DateTime<Utc>) -> Keep {
    let Some(s) = stored else {
        return Keep::Incoming;
    };
    let Some(s_reset) = s.resets_at else {
        return Keep::Incoming;
    };
    let current = s_reset > now;
    let Some(i) = incoming else {
        return if current {
            Keep::Stored
        } else {
            Keep::Incoming
        };
    };
    let Some(i_reset) = i.resets_at else {
        return Keep::Incoming;
    };
    if (i_reset - s_reset).abs() < SAME_WINDOW {
        if s.used_percentage > i.used_percentage {
            Keep::Higher(s.used_percentage)
        } else {
            Keep::Incoming
        }
    } else if i_reset < s_reset && current {
        Keep::Stored
    } else {
        Keep::Incoming
    }
}

/// Whether stored numbers measured at `stored` may still win over
/// incoming ones measured at `incoming`: at most [`MERGE_MAX_AGE`] older
/// than both them and `now` (so a file whose incoming time was itself held
/// back can't keep them longer), and not later than `now`.
fn fresh(
    stored: Option<DateTime<Utc>>,
    incoming: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    matches!((stored, incoming), (Some(s), Some(i)) if s <= now && now - s <= MERGE_MAX_AGE && i - s <= MERGE_MAX_AGE)
}

/// The merged file's time: the stored one while stored numbers are kept,
/// else the later of the two; never later than `now`. `None` to leave the
/// incoming one as it is.
fn merged_time(
    stored: Option<DateTime<Utc>>,
    incoming: Option<DateTime<Utc>>,
    kept_stored: bool,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let (s, i) = (stored?, incoming?);
    let t = if kept_stored { s } else { s.max(i) };
    let t = t.min(now);
    (t != i).then_some(t)
}

/// A cache record's window `key` as a [`Point`]: `None` when it has no
/// percentage.
fn record_point(record: &Value, key: &str) -> Option<Point> {
    let w = record.get(key)?;
    Some(Point {
        used_percentage: w.get("used_percentage")?.as_f64()?,
        resets_at: w.get("resets_at").and_then(crate::usage::timestamp),
    })
}

/// The account, organization and organization type a cache record names,
/// when it names all three.
fn record_account(record: &Value) -> Option<(&str, &str, &str)> {
    let text = |key: &str| record.get(key)?.as_str().filter(|s| !s.is_empty());
    Some((
        text("account_uuid")?,
        text("org_uuid")?,
        text(ORG_TYPE_KEY)?,
    ))
}

/// Put in the cache `record` the account that measured its numbers:
/// [`MeasuredBy`] (when its UUID is known) and, for the merge (#153), its
/// organization type.
pub fn stamp(record: &mut Value, identity: &Identity) {
    let Some(m) = MeasuredBy::of(identity) else {
        return;
    };
    m.stamp(record);
    if let (Some(t), Some(map)) = (&identity.org_type, record.as_object_mut()) {
        map.insert(ORG_TYPE_KEY.into(), Value::from(t.clone()));
    }
}

/// The cache record to write: `incoming`, merged window by window with
/// `stored` (the record there now) when both are the same account's. It is
/// `incoming` but for its windows and its `updated_at`, so whatever else
/// `stored` has (another machine's time beside its numbers) is not kept.
pub fn merge_record(stored: Option<&Value>, mut incoming: Value, now: DateTime<Utc>) -> Value {
    let Some(stored) = stored else {
        return incoming;
    };
    let same = record_account(stored).is_some_and(|s| record_account(&incoming) == Some(s));
    if !same {
        return incoming;
    }
    let time = |r: &Value| r.get("updated_at").and_then(crate::usage::timestamp);
    let (s_time, i_time) = (time(stored), time(&incoming));
    let fresh = fresh(s_time, i_time, now);
    let mut kept_stored = false;
    for key in ["five_hour", "seven_day"] {
        let k = if fresh {
            keep(record_point(stored, key), record_point(&incoming, key), now)
        } else {
            Keep::Incoming
        };
        kept_stored |= k.stored();
        let merged = match k {
            Keep::Incoming => continue,
            Keep::Stored => stored.get(key).cloned().unwrap_or(Value::Null),
            Keep::Higher(p) => {
                let mut w = incoming.get(key).cloned().unwrap_or(Value::Null);
                if let Some(map) = w.as_object_mut() {
                    map.insert("used_percentage".into(), Value::from(p));
                }
                w
            }
        };
        if let Some(map) = incoming.as_object_mut() {
            map.insert(key.into(), merged);
        }
    }
    if let Some(t) = merged_time(s_time, i_time, kept_stored, now)
        && let Some(map) = incoming.as_object_mut()
    {
        map.insert("updated_at".into(), Value::from(iso(t)));
    }
    incoming
}

/// Write the cache `record` to `path` (a profile's `usage.json`), merged
/// with the one there ([`merge_record`]); returns what was written, for its
/// export.
pub fn save_cache(path: &Path, record: Value, now: DateTime<Utc>) -> Result<Value> {
    let stored = read_small(path).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let merged = merge_record(stored.as_ref(), record, now);
    crate::commands::statusline::write_json(path, &merged)?;
    Ok(merged)
}

/// The export to write: `incoming`, merged window by window with `stored`
/// (the export there now) when both name the same account, organization
/// and organization type, all known, and neither is a `--remote` point.
/// `source` and `written_at` are the incoming writer's.
fn merge_export(stored: Option<&Export>, mut incoming: Export, now: DateTime<Utc>) -> Export {
    let Some(stored) = stored else {
        return incoming;
    };
    let known =
        |e: &Export| e.account_uuid.is_some() && e.org_uuid.is_some() && e.org_type.is_some();
    let same = known(stored)
        && stored.account_uuid == incoming.account_uuid
        && stored.org_uuid == incoming.org_uuid
        && stored.org_type == incoming.org_type
        && stored.source != Source::Remote
        && incoming.source != Source::Remote;
    if !same {
        return incoming;
    }
    let time = |s: &str| crate::usage::timestamp(&Value::from(s));
    let (s_time, i_time) = (time(&stored.measured_at), time(&incoming.measured_at));
    let fresh = fresh(s_time, i_time, now);
    let point = |w: &Option<ExportWindow>| {
        w.as_ref().map(|w| Point {
            used_percentage: w.used_percentage,
            resets_at: w
                .resets_at
                .as_deref()
                .and_then(|s| crate::usage::timestamp(&Value::from(s))),
        })
    };
    let mut kept_stored = false;
    let mut merge = |s: &Option<ExportWindow>, i: &mut Option<ExportWindow>| {
        let k = if fresh {
            keep(point(s), point(i), now)
        } else {
            Keep::Incoming
        };
        kept_stored |= k.stored();
        match k {
            Keep::Incoming => {}
            Keep::Stored => *i = s.clone(),
            Keep::Higher(p) => {
                if let Some(w) = i.as_mut() {
                    w.used_percentage = p;
                }
            }
        }
    };
    merge(&stored.five_hour, &mut incoming.five_hour);
    merge(&stored.seven_day, &mut incoming.seven_day);
    if let Some(t) = merged_time(s_time, i_time, kept_stored, now) {
        incoming.measured_at = iso(t);
    }
    incoming
}

/// The account that measured a cache record's numbers, as the record
/// names it (its `account_uuid` and `org_uuid` keys; never an email). The
/// shim and `mcc usage --all` write it when they know it; it goes with
/// the numbers wherever they are saved again (the `--remote` merge, to
/// another profile or machine), so they are exported only under that
/// account ([`Guard::Borrowed`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasuredBy {
    pub account_uuid: String,
    pub org_uuid: Option<String>,
}

impl MeasuredBy {
    /// `identity`'s account, when its UUID is known.
    pub fn of(identity: &Identity) -> Option<Self> {
        Some(Self {
            account_uuid: identity.account_uuid.clone()?,
            org_uuid: identity.org_uuid.clone(),
        })
    }

    /// What a cache record names, if anything.
    pub fn of_record(record: &Value) -> Option<Self> {
        let text = |key: &str| {
            record
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Some(Self {
            account_uuid: text("account_uuid")?,
            org_uuid: text("org_uuid"),
        })
    }

    /// Put it in the cache `record`.
    pub fn stamp(&self, record: &mut Value) {
        if let Some(map) = record.as_object_mut() {
            map.insert(
                "account_uuid".into(),
                Value::from(self.account_uuid.clone()),
            );
            map.insert("org_uuid".into(), Value::from(self.org_uuid.clone()));
        }
    }

    /// Whether it is `identity`'s account in `identity`'s organization,
    /// both known on both sides.
    fn is_exactly(&self, identity: &Identity) -> bool {
        identity.account_uuid.as_deref() == Some(self.account_uuid.as_str())
            && self.org_uuid.is_some()
            && identity.org_uuid == self.org_uuid
    }
}

/// What a writer other than the shim knew of each profile's account before
/// it got that profile's numbers: `mcc usage --all` and the `--remote`
/// merge take one first, and [`write`] checks it again when it writes,
/// which may be minutes later (a token refresh, an SSH fan-out).
#[derive(Debug)]
pub struct Lookup {
    /// When it was taken: before any identity was read.
    at: DateTime<Utc>,
    /// Each profile's identity then; `None` when it was in doubt.
    identities: HashMap<String, Option<Identity>>,
}

impl Lookup {
    /// Record now, then the identity of each of `aliases` that has an
    /// export ([`exported`]), read from its state file. Taken before any
    /// of their numbers are looked up, read or received.
    pub fn start<'a>(
        paths: &Paths,
        cfg: &Config,
        aliases: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let at = Utc::now();
        let identities = aliases
            .into_iter()
            .filter(|a| exported(paths, cfg, a))
            .map(|a| (a.to_string(), identity(paths, cfg, a, false)))
            .collect();
        Self { at, identities }
    }

    /// The account that measured `alias`'s numbers got since this lookup
    /// started, for its cache record ([`stamp`]): its identity read now,
    /// when the lookup vouches for it.
    pub fn measured_identity(&self, paths: &Paths, cfg: &Config, alias: &str) -> Option<Identity> {
        if !exported(paths, cfg, alias) {
            return None;
        }
        let now = identity(paths, cfg, alias, false)?;
        self.vouches_for(paths, alias, &now).then_some(now)
    }

    /// Whether numbers got since this lookup started are `alias`'s account
    /// `now` (its identity read just now): the lookup knew `alias`, its
    /// identity was certain then and is the same now, and the account was
    /// not switched since ([`SWITCHED_FILE`], whose whole seconds are given
    /// [`SWITCH_MARGIN`]). An account that changed and changed back is the
    /// same account. `false` whenever it can't tell.
    fn vouches_for(&self, paths: &Paths, alias: &str, now: &Identity) -> bool {
        let same = self
            .identities
            .get(alias)
            .and_then(Option::as_ref)
            .is_some_and(|then| then == now);
        same && match switched_at(paths, alias) {
            Switch::Never => true,
            Switch::At(t) => t + SWITCH_MARGIN <= self.at,
            Switch::Unknown => false,
        }
    }
}

/// Remove the exports no profile should have: a profile deleted while one
/// of its sessions was still writing (or whose `mcc delete` stopped early),
/// or one that uses an API key now. Temp files (`.`-names) are left to
/// their writers. Every command but the shim calls it, with a config that
/// loaded; a failure is logged.
pub fn prune(paths: &Paths, cfg: &Config) {
    let Ok(entries) = std::fs::read_dir(&paths.share_usage_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(alias) = name
            .to_str()
            .filter(|n| !n.starts_with('.'))
            .and_then(|n| n.strip_suffix(".json"))
        else {
            continue;
        };
        if exported(paths, cfg, alias) {
            continue;
        }
        match crate::fsutil::remove_any(&entry.path()) {
            Ok(()) => crate::log::write(
                "INFO",
                &format!("usage export of {alias} removed: no Claude login profile has it"),
            ),
            Err(e) => crate::log::write(
                "WARN",
                &format!("could not remove the usage export of {alias}: {e:#}"),
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Sessions started before `mcc default` changed a profile's account
// ---------------------------------------------------------------------------

/// In a profile's state dir: when `mcc default` last changed its account
/// (RFC 3339), written by [`mark_switched`].
pub const SWITCHED_FILE: &str = "account-switched-at";

/// A session (or a [`Lookup`]) must have started this long after the
/// switch to count as after it: process start times are only as exact as
/// the clock, and the switch is recorded to the whole second, so up to a
/// second early.
const SWITCH_MARGIN: chrono::Duration = chrono::Duration::seconds(5);

/// A process this young is the per-refresh one between Claude Code and
/// the shim (or Claude Code just started, whose parent is older still).
const RECENT: chrono::Duration = chrono::Duration::seconds(5);

/// Record that `alias`'s account changed at `now` (`mcc default`, or `mcc
/// login` onto another account). A Claude Code session started before then
/// keeps the old account's login, so the shim writes nothing for it after
/// this ([`predates_switch`]); nor does a [`Lookup`] started before then.
/// What the shim saw of the account ([`SEEN_FILE`]) is forgotten with it:
/// mcc made this switch, so the shim must not take it for an in-session
/// `/login` and let any older session through.
pub fn mark_switched(paths: &Paths, alias: &str, now: DateTime<Utc>) -> Result<()> {
    write_switched(paths, alias, now)?;
    let seen = paths.profile_state_dir(alias).join(SEEN_FILE);
    match std::fs::remove_file(&seen) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("removing {}", seen.display()))
        }
        _ => Ok(()),
    }
}

fn write_switched(paths: &Paths, alias: &str, now: DateTime<Utc>) -> Result<()> {
    let path = paths.profile_state_dir(alias).join(SWITCHED_FILE);
    crate::fsutil::write_atomic(&path, format!("{}\n", iso(now)).as_bytes())
}

// ---------------------------------------------------------------------------
// An in-session `/login` (#160)
// ---------------------------------------------------------------------------
//
// `/login` in a running Claude Code session rewrites the profile's state
// file, so the shim reads the new account's identity at once, while other
// sessions of the profile, started before, may still report the old
// account's numbers. So when the shim sees the state file name another
// account than the one it saw last ([`SEEN_FILE`]), it records the switch
// as `mcc default` does ([`SWITCHED_FILE`], so [`predates_switch`] and
// [`Lookup`] hold every older session back), once per change of account.
//
// The session that ran `/login` started before the switch too, yet it
// reports the new account's numbers from its next response on. It can't be
// told apart from the others but by its numbers, and only by what proves
// they are not the old account's: the shim keeps the old account's
// windows as its export had them at the switch. While the old weekly
// window is still current, every reading of the old account carries its
// `resets_at`; a reading whose weekly window is current too (its
// `resets_at` still ahead) and another (more than [`SAME_WINDOW`] apart;
// and its 5-hour one too while the old 5-hour window is current) is not the
// old account's. A reading whose weekly window has already reset proves
// nothing: a session idle since before the old account's last weekly reset
// still carries that past `resets_at`. Such a reading from a session
// started after the switch before this one ([`ShimSwitch::since`]), when
// the profile was on the old account, is the new account's, and is
// written. The first reading after `/login` (its last response was still
// the old account's) is held back; the next one, after a response from
// the new account, is written. Anything else stays held back: the old
// windows unknown or no longer current, a reading without a current weekly
// window, a switch mcc made, or a session older than the switch before.

/// In a profile's state dir (private): the account the shim last saw the
/// state file name, and the switch it recorded when that account replaced
/// another (#160).
pub const SEEN_FILE: &str = "session-account.json";

/// [`SEEN_FILE`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Seen {
    /// Both UUIDs known.
    account: Identity,
    /// The switch the shim recorded when it saw `account` replace another;
    /// `None` when it saw none.
    switch: Option<ShimSwitch>,
}

/// A switch the shim recorded: an in-session `/login`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ShimSwitch {
    /// When, as written to [`SWITCHED_FILE`].
    at: String,
    /// [`SWITCHED_FILE`]'s text before (`None`: there was none): the
    /// switch since which the profile was on the old account.
    since: Option<String>,
    /// The old account's windows' `resets_at` in its export at the switch.
    five_hour_resets_at: Option<String>,
    seven_day_resets_at: Option<String>,
}

/// The account and organization of `identity`, when both are known.
fn uuids(identity: &Identity) -> Option<(&str, &str)> {
    Some((
        identity.account_uuid.as_deref()?,
        identity.org_uuid.as_deref()?,
    ))
}

/// The shim read `identity` from `alias`'s state file at `now`: when it is
/// another account than the one it saw last (or, the first time, than the
/// one the export or the cache names), record the switch ([`ShimSwitch`]).
/// Only a known account and organization count, so an older cache without
/// them or a half-known login never makes one. One small read when nothing
/// changed; a write only when something did. Best effort, never logs.
fn note_account(paths: &Paths, alias: &str, identity: &Identity, now: DateTime<Utc>) {
    let Some(ids) = uuids(identity) else {
        return;
    };
    let dir = paths.profile_state_dir(alias);
    let file = dir.join(SEEN_FILE);
    let seen = read_small(&file).and_then(|b| serde_json::from_slice::<Seen>(&b).ok());
    let stored =
        || read_small(&path(paths, alias)).and_then(|b| serde_json::from_slice::<Export>(&b).ok());
    let before = match &seen {
        Some(s) => Some(s.account.clone()),
        None => stored()
            .map(|e| Identity {
                account_uuid: e.account_uuid,
                org_uuid: e.org_uuid,
                org_type: e.org_type,
            })
            .filter(|i| uuids(i).is_some())
            .or_else(|| {
                // Only a record this machine measured for this profile: it
                // has the local-only organization type, which a point the
                // `--remote` merge saved (maybe another account's) lacks.
                let cache = read_small(&dir.join(crate::commands::statusline::USAGE_FILE))
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())?;
                let (account, org, org_type) = record_account(&cache)?;
                Some(Identity {
                    account_uuid: Some(account.into()),
                    org_uuid: Some(org.into()),
                    org_type: Some(org_type.into()),
                })
            }),
    };
    let save = |s: &Seen| {
        if let Ok(bytes) = serde_json::to_vec(s) {
            let _ = crate::fsutil::write_atomic(&file, &bytes);
        }
    };
    let Some(before) = before.filter(|b| uuids(b).is_some_and(|b| b != ids)) else {
        // The same account (or nothing known before): remember it, keeping
        // the switch recorded, when it isn't remembered as it is.
        if seen.as_ref().is_none_or(|s| &s.account != identity) {
            save(&Seen {
                account: identity.clone(),
                switch: seen.and_then(|s| s.switch),
            });
        }
        return;
    };
    // Another account: the old one's windows, when its export is still
    // the old account's, and the switch before this one.
    let (five_hour_resets_at, seven_day_resets_at) = stored()
        .filter(|e| {
            uuids(&Identity {
                account_uuid: e.account_uuid.clone(),
                org_uuid: e.org_uuid.clone(),
                org_type: None,
            }) == uuids(&before)
        })
        .map(|e| {
            let reset = |w: Option<ExportWindow>| w.and_then(|w| w.resets_at);
            (reset(e.five_hour), reset(e.seven_day))
        })
        .unwrap_or_default();
    let since = match std::fs::read_to_string(dir.join(SWITCHED_FILE)) {
        Ok(s) => Some(s.trim().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        // Unreadable: in doubt, so no reading from before gets through.
        Err(_) => Some(String::new()),
    };
    let at = now.with_nanosecond(0).unwrap_or(now);
    if write_switched(paths, alias, at).is_err() {
        return;
    }
    save(&Seen {
        account: identity.clone(),
        switch: Some(ShimSwitch {
            at: iso(at),
            since,
            five_hour_resets_at,
            seven_day_resets_at,
        }),
    });
}

/// Whether `record`, a reading from a session that started at `started`,
/// before `alias`'s last switch at `switched`, can only be the new
/// account's (see above): that switch is one the shim recorded, the session
/// started after the one before it, and the reading's windows are not the
/// old account's current ones, its weekly window being current too (a
/// weekly `resets_at` already past, from a stale reading, proves nothing).
fn after_login(
    paths: &Paths,
    alias: &str,
    switched: DateTime<Utc>,
    started: DateTime<Utc>,
    record: &Value,
    now: DateTime<Utc>,
) -> bool {
    let Some(s) = read_small(&paths.profile_state_dir(alias).join(SEEN_FILE))
        .and_then(|b| serde_json::from_slice::<Seen>(&b).ok())
        .and_then(|s| s.switch)
    else {
        return false;
    };
    let time = |t: &str| {
        DateTime::parse_from_rfc3339(t.trim())
            .ok()
            .map(|t| t.with_timezone(&Utc))
    };
    if time(&s.at) != Some(switched) {
        return false;
    }
    let after_since = match &s.since {
        None => true,
        Some(t) => time(t).is_some_and(|t| started > t + SWITCH_MARGIN),
    };
    if !after_since {
        return false;
    }
    let old = |r: &Option<String>| r.as_deref().and_then(time).filter(|t| *t > now);
    let reset = |key: &str| record_point(record, key).and_then(|p| p.resets_at);
    let apart = |a: DateTime<Utc>, b: DateTime<Utc>| (a - b).abs() >= SAME_WINDOW;
    let new7 = reset("seven_day").filter(|t| *t > now);
    let (Some(old7), Some(new7)) = (old(&s.seven_day_resets_at), new7) else {
        return false;
    };
    let five_apart = match (old(&s.five_hour_resets_at), reset("five_hour")) {
        (Some(old5), Some(new5)) => apart(old5, new5),
        _ => true,
    };
    apart(old7, new7) && five_apart
}

/// What [`SWITCHED_FILE`] says of `alias`'s last account switch.
enum Switch {
    /// No marker: the account never switched (one failed `open`).
    Never,
    /// At this time, to the whole second.
    At(DateTime<Utc>),
    /// A marker that can't be read or parsed: in doubt.
    Unknown,
}

/// Whether `alias`'s account may have switched at or after `t`, so that
/// what was saved at `t` may be the old account's: `true` when the switch
/// is at or after `t`'s whole second, or the marker can't be read.
pub fn switched_since(paths: &Paths, alias: &str, t: DateTime<Utc>) -> bool {
    match switched_at(paths, alias) {
        Switch::Never => false,
        Switch::At(s) => s + chrono::Duration::seconds(1) > t,
        Switch::Unknown => true,
    }
}

/// `alias`'s [`SWITCHED_FILE`], read for [`predates_switch`] (the shim) and
/// [`Lookup::vouches_for`] (the other writers).
fn switched_at(paths: &Paths, alias: &str) -> Switch {
    match std::fs::read_to_string(paths.profile_state_dir(alias).join(SWITCHED_FILE)) {
        Ok(s) => match DateTime::parse_from_rfc3339(s.trim()) {
            Ok(t) => Switch::At(t.with_timezone(&Utc)),
            Err(_) => Switch::Unknown,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Switch::Never,
        Err(_) => Switch::Unknown,
    }
}

/// Whether the session that sent `status` (its cache `record`) may have
/// started before `alias`'s last account switch, so that its numbers may
/// be the old account's: then the shim writes neither the export nor the
/// cache, which the `--remote` merge would export again. `false` when the
/// account never switched (one failed `open`), or when the switch was an
/// in-session `/login` and `record` can only be the new account's
/// ([`after_login`]); `true` whenever it can't tell.
///
/// The session started at the earlier of its Claude Code process's start
/// ([`session_process_start`]) and `now - cost.total_duration_ms` when the
/// status gives it. Each can only err towards an earlier start, so towards
/// skipping.
pub fn predates_switch(
    paths: &Paths,
    alias: &str,
    status: &Value,
    record: &Value,
    now: DateTime<Utc>,
) -> bool {
    let switched = match switched_at(paths, alias) {
        Switch::Never => return false,
        Switch::At(t) => t,
        Switch::Unknown => return true,
    };
    let Some(process) = session_process_start(now) else {
        return true;
    };
    let by_status = status
        .pointer("/cost/total_duration_ms")
        .and_then(Value::as_f64)
        .filter(|ms| ms.is_finite() && *ms >= 0.0)
        .and_then(|ms| chrono::Duration::try_milliseconds(ms as i64))
        .map(|d| now - d);
    let started = by_status.map_or(process, |s| s.min(process));
    started <= switched + SWITCH_MARGIN
        && !after_login(paths, alias, switched, started, record, now)
}

/// When the Claude Code process the shim runs under started: the nearest
/// ancestor that is neither a shell nor younger than [`RECENT`] (the
/// `sh -c` Claude Code runs the status line through, a wrapper started for
/// this refresh). Each one skipped is younger than its parent, so a wrong
/// pick is always an older process. `None` when it can't tell (an
/// unsupported system, an orphan).
fn session_process_start(now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    const SHELLS: [&str; 9] = [
        "sh", "bash", "zsh", "dash", "ksh", "mksh", "fish", "tcsh", "csh",
    ];
    let mut pid = i32::try_from(std::os::unix::process::parent_id()).ok()?;
    for _ in 0..32 {
        if pid <= 1 {
            return None;
        }
        let p = process(pid)?;
        let shell = SHELLS.contains(&p.name.trim_start_matches('-'));
        if !shell && now - p.start > RECENT {
            return Some(p.start);
        }
        pid = p.parent;
    }
    None
}

/// What [`session_process_start`] needs of a process.
struct Process {
    parent: i32,
    name: String,
    start: DateTime<Utc>,
}

#[cfg(target_os = "macos")]
fn process(pid: i32) -> Option<Process> {
    let size = std::mem::size_of::<libc::proc_bsdinfo>();
    // SAFETY: proc_bsdinfo is plain data; proc_pidinfo writes at most
    // `size` bytes into it and returns how many it wrote.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast(),
            i32::try_from(size).ok()?,
        )
    };
    if usize::try_from(n).ok()? != size {
        return None;
    }
    let name: Vec<u8> = info
        .pbi_comm
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    let micros = u32::try_from(info.pbi_start_tvusec).ok()?;
    Some(Process {
        parent: i32::try_from(info.pbi_ppid).ok()?,
        name: String::from_utf8_lossy(&name).into_owned(),
        start: DateTime::from_timestamp(i64::try_from(info.pbi_start_tvsec).ok()?, micros * 1000)?,
    })
}

#[cfg(target_os = "linux")]
fn process(pid: i32) -> Option<Process> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
    // SAFETY: sysconf reads a constant.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    (hz > 0).then_some(())?;
    linux_process(&stat, &uptime, hz as f64, Utc::now())
}

/// A process from its `/proc/<pid>/stat` line, as of `now`: its start, in
/// clock ticks (`hz` a second) since boot, made an age with `/proc/uptime`
/// (the same clock), so the wall clock's adjustments since boot don't
/// matter. Plain parsing, so it is tested everywhere.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_process(stat: &str, uptime: &str, hz: f64, now: DateTime<Utc>) -> Option<Process> {
    // The name is between the first `(` and the last `)`: it may hold both.
    let (open, close) = (stat.find('(')?, stat.rfind(')')?);
    let name = stat.get(open + 1..close)?.to_string();
    let fields: Vec<&str> = stat.get(close + 1..)?.split_whitespace().collect();
    // Fields 3 (state) onwards: 4 is the parent, 22 the start time.
    let parent = fields.get(1)?.parse().ok()?;
    let ticks: f64 = fields.get(19)?.parse().ok()?;
    let uptime: f64 = uptime.split_whitespace().next()?.parse().ok()?;
    let age = chrono::Duration::try_milliseconds(((uptime - ticks / hz) * 1000.0) as i64)?;
    Some(Process {
        parent,
        name,
        start: now - age,
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn process(_pid: i32) -> Option<Process> {
    None
}

fn save(paths: &Paths, export: &Export) -> Result<()> {
    ensure_dirs(paths)?;
    let mut text = serde_json::to_string_pretty(export).context("serializing the usage export")?;
    text.push('\n');
    write_public(&path(paths, &export.alias), text.as_bytes())
}

/// `~/.mcc/share` and `~/.mcc/share/usage`, readable by other apps (0755).
fn ensure_dirs(paths: &Paths) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let share = paths
        .share_usage_dir
        .parent()
        .unwrap_or(&paths.share_usage_dir);
    for dir in [share, paths.share_usage_dir.as_path()] {
        if !dir.is_dir() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))
                .with_context(|| format!("chmod 755 {}", dir.display()))?;
        }
    }
    Ok(())
}

/// [`crate::fsutil::write_atomic`], with the file 0644 whatever the umask
/// or the mode of the file it replaces.
fn write_public(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.mcc-tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    let done = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))
        .with_context(|| format!("chmod 644 {}", tmp.display()))
        .and_then(|()| {
            std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
        });
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Remove `alias`'s export (a deleted profile, or one whose account
/// changed: `mcc default`). Missing is fine.
pub fn remove(paths: &Paths, alias: &str) -> Result<()> {
    crate::fsutil::remove_any(&path(paths, alias))
}

/// `mcc rename`: the export follows the profile's new name. The old file
/// goes; the new one is built again from it ([`build`], as of `now`), with
/// `alias` changed and its identity, `measured_at` and `source` as they
/// were: so a window that has reset since is `null`, as in any export,
/// and `written_at` is `now`. Nothing when there was none.
pub fn rename(paths: &Paths, old: &str, new: &str, now: DateTime<Utc>) -> Result<()> {
    let from = path(paths, old);
    let Ok(bytes) = std::fs::read(&from) else {
        return Ok(());
    };
    if let Ok(e) = serde_json::from_slice::<Export>(&bytes) {
        let window = |w: &Option<ExportWindow>| {
            w.as_ref().map(|w| {
                serde_json::json!({"used_percentage": w.used_percentage, "resets_at": w.resets_at})
            })
        };
        let record = serde_json::json!({
            "updated_at": e.measured_at,
            "five_hour": window(&e.five_hour),
            "seven_day": window(&e.seven_day),
        });
        let identity = Identity {
            account_uuid: e.account_uuid,
            org_uuid: e.org_uuid,
            org_type: e.org_type,
        };
        if let Some(moved) = build(new, &identity, &record, e.source, now) {
            save(paths, &moved)?;
        }
    }
    remove(paths, old)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn build_converts_times_and_drops_reset_windows() {
        let now = at("2026-12-02T20:10:29Z");
        let ident = Identity {
            account_uuid: Some("acc".into()),
            org_uuid: Some("org".into()),
            org_type: Some("claude_max".into()),
        };
        // Epoch seconds from Claude Code; one window already reset.
        let record = json!({
            "profile": "work",
            "updated_at": "2026-12-02T20:00:00Z",
            "five_hour": {"used_percentage": 2, "resets_at": at("2026-12-02T20:00:00Z").timestamp()},
            "seven_day": {"used_percentage": 33.5, "resets_at": at("2026-12-04T07:00:00Z").timestamp()},
        });
        let e = build("work", &ident, &record, Source::Live, now).unwrap();
        assert_eq!(e.schema, "mcc-usage/1");
        assert_eq!(e.measured_at, "2026-12-02T20:00:00Z");
        assert_eq!(e.written_at, "2026-12-02T20:10:29Z");
        assert_eq!(e.five_hour, None);
        assert_eq!(
            e.seven_day,
            Some(ExportWindow {
                used_percentage: 33.5,
                resets_at: Some("2026-12-04T07:00:00Z".into())
            })
        );
        assert_eq!(e.account_uuid.as_deref(), Some("acc"));

        // No reset time: current for a whole window after it was measured.
        let record = json!({
            "updated_at": "2026-12-02T15:00:00Z",
            "five_hour": {"used_percentage": 9, "resets_at": null},
            "seven_day": {"used_percentage": 10},
        });
        let e = build("w", &Identity::default(), &record, Source::Statusline, now).unwrap();
        assert_eq!(e.five_hour, None, "measured more than 5 hours ago");
        assert_eq!(
            e.seven_day,
            Some(ExportWindow {
                used_percentage: 10.0,
                resets_at: None
            })
        );
        // A window without a percentage is no window.
        let record =
            json!({"updated_at": "2026-12-02T20:00:00Z", "five_hour": {"resets_at": null}});
        let e = build("w", &Identity::default(), &record, Source::Live, now).unwrap();
        assert_eq!((e.five_hour, e.seven_day), (None, None));
        // No time: nothing to export.
        assert!(build("w", &Identity::default(), &json!({}), Source::Live, now).is_none());
    }

    #[test]
    fn the_serialized_keys_are_the_schema_fields_in_order() {
        let now = at("2026-12-02T20:10:29Z");
        let record = json!({"updated_at": "2026-12-02T20:10:29Z",
            "five_hour": {"used_percentage": 2.0, "resets_at": "2026-12-03T00:40:00Z"}});
        let e = build(
            "csdaisy",
            &Identity::default(),
            &record,
            Source::Remote,
            now,
        )
        .unwrap();
        let v = serde_json::to_value(&e).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "schema",
                "alias",
                "account_uuid",
                "org_uuid",
                "org_type",
                "measured_at",
                "written_at",
                "source",
                "five_hour",
                "seven_day"
            ]
        );
        assert_eq!(v["source"], "remote");
        assert_eq!(v["account_uuid"], Value::Null);
    }

    #[test]
    fn state_account_reads_only_the_identifiers() {
        let state_account = |f: &Path| read_state(f).unwrap().0;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(".claude.json");
        std::fs::write(
            &f,
            r#"{"projects":{"/x":{"history":[1,2,3]}},"oauthAccount":{"emailAddress":"me@x.io","accountUuid":"acc","organizationUuid":"org","organizationType":"claude_team","organizationName":"Acme","extra":{"a":1}}}"#,
        )
        .unwrap();
        let StateRead::Account(a) = state_account(&f) else {
            panic!("no account")
        };
        assert_eq!(a.uuid.as_deref(), Some("acc"));
        assert_eq!(a.organization_uuid.as_deref(), Some("org"));
        assert_eq!(a.organization_type.as_deref(), Some("claude_team"));
        assert_eq!(a.organization, None);
        // An odd field loses only itself.
        std::fs::write(
            &f,
            r#"{"oauthAccount":{"accountUuid":5,"organizationUuid":"org"}}"#,
        )
        .unwrap();
        let StateRead::Account(a) = state_account(&f) else {
            panic!("no account")
        };
        assert_eq!(
            (a.uuid, a.organization_uuid.as_deref()),
            (None, Some("org"))
        );
        std::fs::write(&f, r#"{"oauthAccount":{}}"#).unwrap();
        assert_eq!(state_account(&f), StateRead::NoAccount);
        std::fs::write(&f, r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(state_account(&f), StateRead::NoAccount);
        assert_eq!(
            state_account(&d.path().join("missing")),
            StateRead::NoAccount
        );
        // Half written: unreadable, not signed out.
        std::fs::write(&f, r#"{"oauthAccount":{"accountUuid":"ac"#).unwrap();
        assert_eq!(state_account(&f), StateRead::Unreadable);
    }

    const ACC_A: &str = r#"{"oauthAccount":{"accountUuid":"acc-aaaa","organizationUuid":"org-aaaa","organizationType":"claude_max"}}"#;
    const ACC_B: &str = r#"{"oauthAccount":{"accountUuid":"acc-bbbb","organizationUuid":"org-bbbb","organizationType":"claude_max"}}"#;
    const ACC_C: &str = r#"{"oauthAccount":{"accountUuid":"acc-cccc","organizationUuid":"org-cccc","organizationType":"claude_max"}}"#;

    /// A sandbox home, with `~/.claude.json` naming `state`.
    fn home(state: &str) -> (tempfile::TempDir, Paths) {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path().to_path_buf());
        std::fs::write(&paths.default_json, state).unwrap();
        (d, paths)
    }

    /// Rewrite `f` in place with `text` (the same size here), its mtime set
    /// back to `mtime`: as a change within one tick of a coarse clock.
    fn rewrite_keeping_mtime(f: &Path, text: &str, mtime: SystemTime) {
        std::fs::write(f, text).unwrap();
        std::fs::File::options()
            .write(true)
            .open(f)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
    }

    fn account_of(id: Option<(Identity, bool)>) -> Option<String> {
        id.and_then(|(i, _)| i.account_uuid)
    }

    #[test]
    fn a_state_file_rewritten_between_read_and_write_is_read_again() {
        // An in-session `/login` rewrites ~/.claude.json after the shim read
        // it and before it remembered it: same size, same mtime. The
        // fingerprint taken from the file read must not pass for the new
        // file's, so the next refresh reads the new account.
        let (_d, paths) = home(ACC_A);
        let cfg = Config::default();
        let mtime = std::fs::metadata(&paths.default_json)
            .unwrap()
            .modified()
            .unwrap();
        // A clock far enough ahead that every file has settled.
        let later = || SystemTime::now() + Duration::from_secs(3600);
        let f = paths.default_json.clone();
        let read = identity_with(&paths, &cfg, "default", true, &later, &mut || {
            rewrite_keeping_mtime(&f, ACC_B, mtime)
        });
        assert_eq!(account_of(read).as_deref(), Some("acc-aaaa"));
        let memo = paths.profile_state_dir("default").join(IDENTITY_FILE);
        assert!(memo.exists(), "what was read is remembered");
        assert_eq!(
            std::fs::metadata(&f).unwrap().modified().unwrap(),
            mtime,
            "the rewrite left the mtime as it was"
        );
        let next = identity_with(&paths, &cfg, "default", true, &later, &mut || {});
        assert_eq!(account_of(next).as_deref(), Some("acc-bbbb"));

        // A new file renamed over it (atomic write) is a new file too.
        let tmp = paths.home.join(".claude.json.tmp");
        std::fs::write(&tmp, ACC_C).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&tmp)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        std::fs::rename(&tmp, &f).unwrap();
        let next = identity_with(&paths, &cfg, "default", true, &later, &mut || {});
        assert_eq!(account_of(next).as_deref(), Some("acc-cccc"));
    }

    #[test]
    fn a_state_file_changing_twice_within_a_second_is_read_each_time() {
        // With the real clock: a file changed less than 2 seconds ago is
        // never remembered, whatever its fingerprint, so two changes in the
        // same second are both seen.
        let (_d, paths) = home(ACC_A);
        let cfg = Config::default();
        let f = paths.default_json.clone();
        let mtime = std::fs::metadata(&f).unwrap().modified().unwrap();
        let memo = paths.profile_state_dir("default").join(IDENTITY_FILE);
        let now = &SystemTime::now;
        let id = identity_with(&paths, &cfg, "default", true, now, &mut || {});
        assert_eq!(account_of(id).as_deref(), Some("acc-aaaa"));
        assert!(!memo.exists(), "a file just written is not remembered");
        rewrite_keeping_mtime(&f, ACC_B, mtime);
        let id = identity_with(&paths, &cfg, "default", true, now, &mut || {});
        assert_eq!(account_of(id).as_deref(), Some("acc-bbbb"));
        rewrite_keeping_mtime(&f, ACC_C, mtime);
        let id = identity_with(&paths, &cfg, "default", true, now, &mut || {});
        assert_eq!(account_of(id).as_deref(), Some("acc-cccc"));
        assert!(!memo.exists());
    }

    #[test]
    fn an_unchanged_settled_state_file_is_not_parsed_again() {
        let (_d, paths) = home(ACC_A);
        let cfg = Config::default();
        let later = || SystemTime::now() + Duration::from_secs(3600);
        let id = identity_with(&paths, &cfg, "default", true, &later, &mut || {});
        assert_eq!(account_of(id).as_deref(), Some("acc-aaaa"));
        // What is remembered is used: the file isn't read again (a tampered
        // memo shows it). Without `remember` (mcc usage), it always is.
        let memo = paths.profile_state_dir("default").join(IDENTITY_FILE);
        let text = std::fs::read_to_string(&memo).unwrap();
        assert!(!text.contains('@'), "{text}");
        std::fs::write(&memo, text.replace("acc-aaaa", "acc-memo")).unwrap();
        let id = identity_with(&paths, &cfg, "default", true, &later, &mut || {});
        assert_eq!(account_of(id).as_deref(), Some("acc-memo"));
        let id = identity_with(&paths, &cfg, "default", false, &later, &mut || {});
        assert_eq!(account_of(id).as_deref(), Some("acc-aaaa"));
        // A state file without all three identifiers is never remembered:
        // the record could fill it differently next time.
        std::fs::write(
            &paths.default_json,
            r#"{"oauthAccount":{"accountUuid":"acc-part"}}"#,
        )
        .unwrap();
        let id = identity_with(&paths, &cfg, "default", true, &later, &mut || {});
        assert_eq!(account_of(id).as_deref(), Some("acc-part"));
        assert!(!memo.exists());
    }

    #[test]
    fn an_unreadable_state_file_means_no_identity() {
        let (_d, paths) = home(ACC_A);
        let cfg = Config::default();
        let later = || SystemTime::now() + Duration::from_secs(3600);
        identity_with(&paths, &cfg, "default", true, &later, &mut || {}).unwrap();
        std::fs::write(&paths.default_json, r#"{"oauthAccount":{"accountUu"#).unwrap();
        assert_eq!(
            identity_with(&paths, &cfg, "default", true, &later, &mut || {}),
            None
        );
        let memo = paths.profile_state_dir("default").join(IDENTITY_FILE);
        assert!(!memo.exists());
    }

    #[test]
    fn a_fingerprint_settles_two_seconds_after_its_last_change() {
        let fp = |mtime: i64, ctime: i64| Fingerprint {
            dev: 1,
            ino: 2,
            len: 3,
            mtime,
            mtime_ns: 500,
            ctime,
            ctime_ns: 500,
        };
        let at = |s: u64| UNIX_EPOCH + Duration::from_secs(s);
        assert!(!fp(100, 100).settled(at(100)));
        assert!(!fp(100, 100).settled(at(101)));
        assert!(fp(100, 100).settled(at(103)));
        // A later ctime (an mtime set back) counts.
        assert!(!fp(10, 100).settled(at(101)));
        // A time in the future never has.
        assert!(!fp(200, 200).settled(at(100)));
    }

    #[test]
    fn a_session_is_after_a_switch_only_when_shown_to_be() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path().to_path_buf());
        let now = Utc::now();
        let status = json!({"rate_limits": {}});
        // Never switched: as before.
        assert!(!predates_switch(&paths, "work", &status, &json!({}), now));
        // Switched just now: this process's session (the test runner) is
        // older.
        mark_switched(&paths, "work", now).unwrap();
        assert!(predates_switch(&paths, "work", &status, &json!({}), now));
        // Switched long before anything here started: after it.
        mark_switched(&paths, "work", at("2000-01-01T00:00:00Z")).unwrap();
        assert!(!predates_switch(&paths, "work", &status, &json!({}), now));
        // ...unless the status says the session is older than the switch.
        let marker = paths.profile_state_dir("work").join(SWITCHED_FILE);
        std::fs::write(
            &marker,
            format!("{}\n", iso(now - chrono::Duration::hours(1))),
        )
        .unwrap();
        let old = json!({"cost": {"total_duration_ms": 2.0 * 3600.0 * 1000.0}});
        assert!(predates_switch(&paths, "work", &old, &json!({}), now));
        // A marker that can't be read: in doubt.
        std::fs::write(&marker, "garbage").unwrap();
        assert!(predates_switch(&paths, "work", &status, &json!({}), now));
    }

    /// A cache record with windows resetting at `r5` and `r7`.
    fn reading(now: DateTime<Utc>, r5: DateTime<Utc>, r7: DateTime<Utc>) -> Value {
        json!({
            "updated_at": iso(now),
            "five_hour": {"used_percentage": 10, "resets_at": r5.timestamp()},
            "seven_day": {"used_percentage": 20, "resets_at": r7.timestamp()},
        })
    }

    fn seen(paths: &Paths) -> Option<Seen> {
        let raw = std::fs::read(paths.profile_state_dir("default").join(SEEN_FILE)).ok()?;
        Some(serde_json::from_slice(&raw).unwrap())
    }

    fn marker(paths: &Paths) -> Option<String> {
        std::fs::read_to_string(paths.profile_state_dir("default").join(SWITCHED_FILE)).ok()
    }

    #[test]
    fn an_in_session_login_is_recorded_once_with_the_old_accounts_windows() {
        let (_d, paths) = home(ACC_A);
        let cfg = Config::default();
        let now = Utc::now().with_nanosecond(0).unwrap();
        let (r5, r7) = (
            now + chrono::Duration::hours(2),
            now + chrono::Duration::days(3),
        );
        // The first read remembers A: no switch.
        let a = session_identity(&paths, &cfg, "default", now).unwrap();
        write_for_session(&paths, "default", &a, &reading(now, r5, r7), now).unwrap();
        assert_eq!(seen(&paths).unwrap().account, a);
        assert_eq!(seen(&paths).unwrap().switch, None);
        assert_eq!(marker(&paths), None);

        // `/login` to B: the switch is recorded now, with A's windows.
        std::fs::write(&paths.default_json, ACC_B).unwrap();
        let b = session_identity(&paths, &cfg, "default", now).unwrap();
        assert_eq!(b.account_uuid.as_deref(), Some("acc-bbbb"));
        assert_eq!(marker(&paths), Some(format!("{}\n", iso(now))));
        let s = seen(&paths).unwrap();
        assert_eq!(s.account, b);
        let sw = s.switch.unwrap();
        assert_eq!(sw.at, iso(now));
        assert_eq!(sw.since, None);
        assert_eq!(sw.five_hour_resets_at, Some(iso(r5)));
        assert_eq!(sw.seven_day_resets_at, Some(iso(r7)));

        // Later refreshes (held back, so the export still names A) don't
        // move it: once per change of account.
        let later = now + chrono::Duration::minutes(3);
        session_identity(&paths, &cfg, "default", later).unwrap();
        assert_eq!(marker(&paths), Some(format!("{}\n", iso(now))));
        assert_eq!(seen(&paths).unwrap().switch.unwrap().at, iso(now));

        // A plan change of the same account is no switch, and keeps it.
        std::fs::write(
            &paths.default_json,
            ACC_B.replace("claude_max", "claude_pro"),
        )
        .unwrap();
        session_identity(&paths, &cfg, "default", later).unwrap();
        assert_eq!(marker(&paths), Some(format!("{}\n", iso(now))));
        let s = seen(&paths).unwrap();
        assert_eq!(s.account.org_type.as_deref(), Some("claude_pro"));
        assert_eq!(s.switch.unwrap().at, iso(now));

        // Back to A: another switch, since the one before.
        std::fs::write(&paths.default_json, ACC_A).unwrap();
        session_identity(&paths, &cfg, "default", later).unwrap();
        assert_eq!(marker(&paths), Some(format!("{}\n", iso(later))));
        let sw = seen(&paths).unwrap().switch.unwrap();
        assert_eq!(sw.since, Some(iso(now)));
        // The export is A's, not B's: B's windows are not known.
        assert_eq!(sw.seven_day_resets_at, None);

        // `mcc default` / `mcc login` forget what the shim saw.
        mark_switched(&paths, "default", later).unwrap();
        assert!(seen(&paths).is_none());
    }

    #[test]
    fn only_two_known_accounts_make_a_switch() {
        let now = Utc::now().with_nanosecond(0).unwrap();
        let cfg = Config::default();
        let (r5, r7) = (
            now + chrono::Duration::hours(2),
            now + chrono::Duration::days(3),
        );
        // Nothing seen, exported or cached before: remembered, no switch.
        let (_d, paths) = home(ACC_B);
        session_identity(&paths, &cfg, "default", now).unwrap();
        assert_eq!(marker(&paths), None);
        assert!(seen(&paths).unwrap().switch.is_none());

        // Nothing seen yet (an mcc from before #160), but the export names
        // another account: a switch.
        let (_d, paths) = home(ACC_A);
        let a = identity(&paths, &cfg, "default", false).unwrap();
        write_for_session(&paths, "default", &a, &reading(now, r5, r7), now).unwrap();
        std::fs::write(&paths.default_json, ACC_B).unwrap();
        session_identity(&paths, &cfg, "default", now).unwrap();
        assert!(marker(&paths).is_some());
        assert!(seen(&paths).unwrap().switch.is_some());

        // Nor an export, but a cache that names another account.
        let (_d, paths) = home(ACC_B);
        let cache = paths.profile_state_dir("default").join("usage.json");
        let mut record = reading(now, r5, r7);
        stamp(&mut record, &a);
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(&cache, record.to_string()).unwrap();
        session_identity(&paths, &cfg, "default", now).unwrap();
        assert!(marker(&paths).is_some());

        // A point the `--remote` merge saved, naming another account but
        // no organization type (it may have been matched by mistake): no
        // switch.
        let (_d, paths) = home(ACC_B);
        let cache = paths.profile_state_dir("default").join("usage.json");
        let mut record = reading(now, r5, r7);
        MeasuredBy::of(&a).unwrap().stamp(&mut record);
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(&cache, record.to_string()).unwrap();
        session_identity(&paths, &cfg, "default", now).unwrap();
        assert_eq!(marker(&paths), None);

        // An older cache that names no account: no switch.
        let (_d, paths) = home(ACC_B);
        let cache = paths.profile_state_dir("default").join("usage.json");
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(&cache, reading(now, r5, r7).to_string()).unwrap();
        session_identity(&paths, &cfg, "default", now).unwrap();
        assert_eq!(marker(&paths), None);

        // A login without its organization: neither remembered nor a
        // switch.
        let (_d, paths) = home(r#"{"oauthAccount":{"accountUuid":"acc-cccc"}}"#);
        write_for_session(&paths, "default", &a, &reading(now, r5, r7), now).unwrap();
        session_identity(&paths, &cfg, "default", now).unwrap();
        assert_eq!(marker(&paths), None);
        assert!(seen(&paths).is_none());
    }

    #[test]
    fn after_a_login_only_numbers_that_cannot_be_the_old_accounts_get_through() {
        let (_d, paths) = home(ACC_A);
        let cfg = Config::default();
        let now = Utc::now().with_nanosecond(0).unwrap();
        let h = chrono::Duration::hours;
        let (a5, a7) = (now + h(2), now + h(72));
        let (b5, b7) = (now + h(4), now + h(120));
        let status = json!({});
        let a = session_identity(&paths, &cfg, "default", now).unwrap();
        write_for_session(&paths, "default", &a, &reading(now, a5, a7), now).unwrap();
        std::fs::write(&paths.default_json, ACC_B).unwrap();
        session_identity(&paths, &cfg, "default", now).unwrap();
        // This test's process started before the switch.
        let held =
            |r: &Value, at: DateTime<Utc>| predates_switch(&paths, "default", &status, r, at);

        // Still the old account's windows (another session, or the
        // `/login` session before its next response): held back.
        assert!(held(&reading(now, a5, a7), now));
        // A rolled-over 5-hour window, the weekly one still A's: held.
        assert!(held(&reading(now, now + h(5), a7), now));
        // Another weekly window but A's current 5-hour one: held.
        assert!(held(&reading(now, a5, b7), now));
        // Within 5 minutes of A's: the same window, held.
        let near = a7 + chrono::Duration::minutes(4);
        assert!(held(&reading(now, b5, near), now));
        // No weekly window: can't tell, held.
        let no_week = json!({"five_hour": {"used_percentage": 1, "resets_at": b5.timestamp()}});
        assert!(held(&no_week, now));
        // A stale reading whose weekly window has already reset (a session
        // idle since before A's last weekly reset): proves nothing, held.
        assert!(held(&reading(now, b5, now - h(1)), now));
        // Neither window is A's: the new account's, written.
        assert!(!held(&reading(now, b5, b7), now));
        // ...also once A's 5-hour window is over (the weekly one decides).
        assert!(!held(&reading(now, b5, b7), a5 + h(1)));
        // Once A's weekly window is over, a reading of A's next week can't be
        // told apart: held.
        assert!(held(&reading(now, b5, b7), a7 + h(1)));

        // A session older than the switch before this one: held.
        let file = paths.profile_state_dir("default").join(SEEN_FILE);
        let mut s = seen(&paths).unwrap();
        s.switch.as_mut().unwrap().since = Some(iso(now - chrono::Duration::seconds(1)));
        std::fs::write(&file, serde_json::to_vec(&s).unwrap()).unwrap();
        assert!(held(&reading(now, b5, b7), now));
        // The switch before unreadable: held.
        s.switch.as_mut().unwrap().since = Some(String::new());
        std::fs::write(&file, serde_json::to_vec(&s).unwrap()).unwrap();
        assert!(held(&reading(now, b5, b7), now));
        // Long before anything here started: through again.
        s.switch.as_mut().unwrap().since = Some("2000-01-01T00:00:00Z".into());
        std::fs::write(&file, serde_json::to_vec(&s).unwrap()).unwrap();
        assert!(!held(&reading(now, b5, b7), now));

        // A later switch mcc made (`mcc default`, `mcc login`): held.
        mark_switched(&paths, "default", now + chrono::Duration::seconds(1)).unwrap();
        assert!(held(&reading(now, b5, b7), now));
        // A seen file left from another switch than the last: held.
        std::fs::write(&file, serde_json::to_vec(&s).unwrap()).unwrap();
        assert!(held(&reading(now, b5, b7), now));
    }

    #[test]
    fn a_lookup_writes_nothing_once_the_account_changed_during_it() {
        // `mcc usage --all` / `--remote`: the numbers were got after the
        // lookup started, the export written later. A login or a switch in
        // between must not pair the old account's numbers with the new
        // account's identity.
        let (_d, paths) = home(ACC_A);
        let cfg = Config::default();
        let now = Utc::now();
        let record = json!({
            "updated_at": iso(now),
            "seven_day": {"used_percentage": 30, "resets_at": (now + chrono::Duration::days(2)).timestamp()},
        });
        let out = path(&paths, "default");
        let write_live = |l: &Lookup| {
            write(
                &paths,
                &cfg,
                "default",
                &record,
                Source::Live,
                now,
                Guard::Own(l),
            )
            .unwrap();
        };
        let exported_account = || {
            let e: Export = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
            e.account_uuid
        };

        // Signed in to B while A's numbers were looked up: nothing.
        let lookup = Lookup::start(&paths, &cfg, ["default"]);
        std::fs::write(&paths.default_json, ACC_B).unwrap();
        write_live(&lookup);
        assert!(!out.exists(), "A's numbers under B's identity");
        // An alias the lookup didn't take: nothing.
        let none = Lookup::start(&paths, &cfg, []);
        write_live(&none);
        assert!(!out.exists());
        // The same account throughout: written.
        let lookup = Lookup::start(&paths, &cfg, ["default"]);
        write_live(&lookup);
        assert_eq!(exported_account().as_deref(), Some("acc-bbbb"));

        // Switched after the lookup started (`mcc default`), even back to
        // the same account: nothing.
        std::fs::remove_file(&out).unwrap();
        let lookup = Lookup::start(&paths, &cfg, ["default"]);
        mark_switched(&paths, "default", lookup.at + chrono::Duration::seconds(10)).unwrap();
        write_live(&lookup);
        assert!(!out.exists());
        // Recorded to the whole second: just before the lookup is in doubt.
        mark_switched(&paths, "default", lookup.at).unwrap();
        write_live(&lookup);
        assert!(!out.exists());
        // A marker that can't be read: in doubt.
        let marker = paths.profile_state_dir("default").join(SWITCHED_FILE);
        std::fs::write(&marker, "garbage").unwrap();
        write_live(&lookup);
        assert!(!out.exists());
        // Switched long before it: written.
        mark_switched(&paths, "default", at("2000-01-01T00:00:00Z")).unwrap();
        write_live(&lookup);
        assert_eq!(exported_account().as_deref(), Some("acc-bbbb"));

        // An identity in doubt when the lookup started: nothing.
        std::fs::remove_file(&out).unwrap();
        std::fs::write(&paths.default_json, r#"{"oauthAccount":{"accountUu"#).unwrap();
        let lookup = Lookup::start(&paths, &cfg, ["default"]);
        std::fs::write(&paths.default_json, ACC_B).unwrap();
        write_live(&lookup);
        assert!(!out.exists());
        // The shim checks no lookup: unchanged.
        let id = session_identity(&paths, &cfg, "default", now).unwrap();
        write_for_session(&paths, "default", &id, &record, now).unwrap();
        assert_eq!(exported_account().as_deref(), Some("acc-bbbb"));
    }

    #[test]
    fn a_borrowed_point_is_exported_only_under_the_account_it_records() {
        let (_d, paths) = home(ACC_B);
        let cfg = Config::default();
        let now = Utc::now();
        let out = path(&paths, "default");
        let lookup = Lookup::start(&paths, &cfg, ["default"]);
        let borrowed = |record: &Value| {
            let g = Guard::Borrowed(&lookup);
            write(&paths, &cfg, "default", record, Source::Remote, now, g).unwrap();
        };
        let mut record = json!({
            "updated_at": iso(now),
            "seven_day": {"used_percentage": 30, "resets_at": (now + chrono::Duration::days(2)).timestamp()},
        });
        // No account recorded (an older mcc's cache): in doubt.
        borrowed(&record);
        assert!(!out.exists());
        // Another account's numbers, matched to this profile by mistake.
        let a = MeasuredBy {
            account_uuid: "acc-aaaa".into(),
            org_uuid: Some("org-aaaa".into()),
        };
        a.stamp(&mut record);
        borrowed(&record);
        assert!(!out.exists());
        // The same account in another organization, or one not known.
        let mut b = MeasuredBy {
            account_uuid: "acc-bbbb".into(),
            org_uuid: Some("org-aaaa".into()),
        };
        b.stamp(&mut record);
        borrowed(&record);
        assert!(!out.exists());
        b.org_uuid = None;
        b.stamp(&mut record);
        assert_eq!(MeasuredBy::of_record(&record), Some(b.clone()));
        borrowed(&record);
        assert!(!out.exists());
        // This profile's very account: written.
        b.org_uuid = Some("org-bbbb".into());
        b.stamp(&mut record);
        borrowed(&record);
        assert!(out.exists());
        // What a lookup vouches for is what the record names.
        assert_eq!(
            lookup
                .measured_identity(&paths, &cfg, "default")
                .as_ref()
                .and_then(MeasuredBy::of),
            Some(b)
        );
        std::fs::write(&paths.default_json, ACC_A).unwrap();
        assert_eq!(lookup.measured_identity(&paths, &cfg, "default"), None);
    }

    // -- #153: numbers never step backwards within a window ----------------

    fn ident(account: &str, org: &str, org_type: &str) -> Identity {
        Identity {
            account_uuid: Some(account.into()),
            org_uuid: Some(org.into()),
            org_type: Some(org_type.into()),
        }
    }

    /// A cache record as the shim writes it, measured at `measured`, each
    /// window `(used_percentage, resets_at epoch seconds)`, stamped with
    /// `by` when given.
    fn rec(
        measured: DateTime<Utc>,
        five: Option<(f64, i64)>,
        seven: Option<(f64, i64)>,
        by: Option<&Identity>,
    ) -> Value {
        let w = |x: Option<(f64, i64)>| {
            x.map_or(
                Value::Null,
                |(p, r)| json!({"used_percentage": p, "resets_at": r}),
            )
        };
        let mut r = json!({
            "profile": "work",
            "updated_at": iso(measured),
            "five_hour": w(five),
            "seven_day": w(seven),
        });
        if let Some(by) = by {
            stamp(&mut r, by);
        }
        r
    }

    fn pct(r: &Value, key: &str) -> Option<f64> {
        r.get(key)?.get("used_percentage")?.as_f64()
    }

    #[test]
    fn out_of_order_writes_in_one_window_keep_the_higher_numbers() {
        let now = at("2026-12-03T10:00:00Z");
        let a = ident("acc-a", "org-a", "claude_max");
        let (r5, r7) = (
            (now + chrono::Duration::hours(2)).timestamp(),
            (now + chrono::Duration::days(3)).timestamp(),
        );
        // Session 1 wrote 40/60 at 10:00; session 2, which refreshed a
        // little earlier, writes 35/55 after it (measured 09:59).
        let stored = rec(now, Some((40.0, r5)), Some((60.0, r7)), Some(&a));
        let late = now - chrono::Duration::minutes(1);
        let incoming = rec(late, Some((35.0, r5)), Some((55.0, r7)), Some(&a));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(
            (pct(&m, "five_hour"), pct(&m, "seven_day")),
            (Some(40.0), Some(60.0))
        );
        assert_eq!(m["five_hour"]["resets_at"], r5);
        assert_eq!(
            m["updated_at"],
            iso(now),
            "the measuring time only moves forward"
        );
        // Higher numbers in the same window win, whichever side has them.
        let incoming = rec(now, Some((45.0, r5)), Some((50.0, r7)), Some(&a));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(
            (pct(&m, "five_hour"), pct(&m, "seven_day")),
            (Some(45.0), Some(60.0))
        );
        // The same reset given as RFC 3339 (`mcc usage --all`'s other
        // writers) is the same window.
        let mut incoming = rec(now, Some((10.0, r5)), None, Some(&a));
        incoming["five_hour"]["resets_at"] = json!(iso(DateTime::from_timestamp(r5, 0).unwrap()));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(pct(&m, "five_hour"), Some(40.0));
    }

    #[test]
    fn a_new_window_replaces_the_old_one_and_an_older_one_is_ignored() {
        let now = at("2026-12-03T10:00:00Z");
        let a = ident("acc-a", "org-a", "claude_max");
        let r5 = (now + chrono::Duration::minutes(10)).timestamp();
        let r7 = (now + chrono::Duration::days(3)).timestamp();
        let stored = rec(now, Some((90.0, r5)), Some((60.0, r7)), Some(&a));
        // The 5-hour window reset: a later `resets_at`, a lower number.
        let next = r5 + 5 * 3600;
        let incoming = rec(now, Some((3.0, next)), Some((60.0, r7)), Some(&a));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(pct(&m, "five_hour"), Some(3.0));
        assert_eq!(m["five_hour"]["resets_at"], next);
        // A session still on the old window writes after that: ignored.
        let newer = m;
        let incoming = rec(now, Some((95.0, r5)), Some((61.0, r7)), Some(&a));
        let m = merge_record(Some(&newer), incoming, now);
        assert_eq!(pct(&m, "five_hour"), Some(3.0));
        assert_eq!(m["five_hour"]["resets_at"], next);
        // ...while its other window, the same one, still counts.
        assert_eq!(pct(&m, "seven_day"), Some(61.0));
    }

    #[test]
    fn a_null_window_on_one_side_takes_the_others_while_it_is_current() {
        let now = at("2026-12-03T10:00:00Z");
        let a = ident("acc-a", "org-a", "claude_max");
        let r5 = (now + chrono::Duration::hours(2)).timestamp();
        let r7 = (now + chrono::Duration::days(3)).timestamp();
        // The incoming record has no 5-hour window: the stored one stays.
        let stored = rec(now, Some((40.0, r5)), Some((60.0, r7)), Some(&a));
        let incoming = rec(now, None, Some((61.0, r7)), Some(&a));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(
            (pct(&m, "five_hour"), pct(&m, "seven_day")),
            (Some(40.0), Some(61.0))
        );
        // The stored record had none: the incoming one is taken.
        let stored = rec(now, None, Some((60.0, r7)), Some(&a));
        let incoming = rec(now, Some((5.0, r5)), Some((59.0, r7)), Some(&a));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(
            (pct(&m, "five_hour"), pct(&m, "seven_day")),
            (Some(5.0), Some(60.0))
        );
        // A stored window that has reset is not brought back.
        let gone = (now - chrono::Duration::minutes(1)).timestamp();
        let stored = rec(now, Some((40.0, gone)), Some((60.0, r7)), Some(&a));
        let incoming = rec(now, None, Some((60.0, r7)), Some(&a));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(m["five_hour"], Value::Null);
        // Nor one without a reset time: no window to compare.
        let mut stored = rec(now, None, Some((60.0, r7)), Some(&a));
        stored["five_hour"] = json!({"used_percentage": 80.0, "resets_at": null});
        let incoming = rec(now, Some((5.0, r5)), None, Some(&a));
        let m = merge_record(Some(&stored), incoming.clone(), now);
        assert_eq!(pct(&m, "five_hour"), Some(5.0));
        let incoming = rec(now, None, None, Some(&a));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(m["five_hour"], Value::Null);
        assert_eq!(pct(&m, "seven_day"), Some(60.0));
    }

    #[test]
    fn numbers_of_another_account_or_plan_are_never_merged() {
        let now = at("2026-12-03T10:00:00Z");
        let a = ident("acc-a", "org-a", "claude_max");
        let r5 = (now + chrono::Duration::hours(2)).timestamp();
        let stored = rec(now, Some((90.0, r5)), None, Some(&a));
        // Same window, another account, organization or plan: the incoming
        // numbers, as they are.
        for other in [
            ident("acc-b", "org-a", "claude_max"),
            ident("acc-a", "org-b", "claude_max"),
            ident("acc-a", "org-a", "claude_pro"),
        ] {
            let incoming = rec(now, Some((10.0, r5)), None, Some(&other));
            let m = merge_record(Some(&stored), incoming, now);
            assert_eq!(pct(&m, "five_hour"), Some(10.0), "{other:?}");
            assert_eq!(m["account_uuid"], other.account_uuid.unwrap().as_str());
        }
        // Either side naming no account (an older mcc's cache, a session
        // whose login is its own, a point from another machine): in doubt.
        let unstamped = rec(now, Some((90.0, r5)), None, None);
        let incoming = rec(now, Some((10.0, r5)), None, Some(&a));
        assert_eq!(
            pct(&merge_record(Some(&unstamped), incoming, now), "five_hour"),
            Some(10.0)
        );
        let incoming = rec(now, Some((10.0, r5)), None, None);
        assert_eq!(
            pct(&merge_record(Some(&stored), incoming, now), "five_hour"),
            Some(10.0)
        );
        let mut remote = rec(now, Some((10.0, r5)), None, None);
        MeasuredBy::of(&a).unwrap().stamp(&mut remote);
        assert_eq!(
            pct(&merge_record(Some(&stored), remote, now), "five_hour"),
            Some(10.0)
        );
        // A partial identity is never stamped as a merge key.
        let mut r = json!({});
        stamp(
            &mut r,
            &Identity {
                account_uuid: None,
                ..a.clone()
            },
        );
        assert_eq!(r, json!({}));
    }

    #[test]
    fn the_merged_record_keeps_nothing_else_of_the_stored_one() {
        // Another machine's time beside its numbers (#130) goes when the
        // status line writes, merged or not: `local_failure` relies on it.
        let now = at("2026-12-03T10:00:00Z");
        let a = ident("acc-a", "org-a", "claude_max");
        let r5 = (now + chrono::Duration::hours(2)).timestamp();
        let mut stored = rec(now, Some((40.0, r5)), None, Some(&a));
        stored["own_updated_at"] = json!(iso(now));
        stored["extra"] = json!(1);
        let incoming = rec(now, Some((30.0, r5)), None, Some(&a));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(pct(&m, "five_hour"), Some(40.0));
        assert!(
            m.get("own_updated_at").is_none() && m.get("extra").is_none(),
            "{m}"
        );
    }

    #[test]
    fn save_cache_merges_with_the_file_and_replaces_one_it_cannot_read() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("state/work/usage.json");
        let now = Utc::now();
        let a = ident("acc-a", "org-a", "claude_max");
        let r5 = (now + chrono::Duration::hours(2)).timestamp();
        save_cache(&f, rec(now, Some((40.0, r5)), None, Some(&a)), now).unwrap();
        let w = save_cache(&f, rec(now, Some((30.0, r5)), None, Some(&a)), now).unwrap();
        assert_eq!(pct(&w, "five_hour"), Some(40.0));
        let on_disk: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!(on_disk, w);
        // Garbage, or a file far bigger than a cache record: replaced.
        for junk in ["{\"five_hour\":".to_string(), " ".repeat(70 * 1024)] {
            std::fs::write(&f, junk).unwrap();
            let w = save_cache(&f, rec(now, Some((30.0, r5)), None, Some(&a)), now).unwrap();
            assert_eq!(pct(&w, "five_hour"), Some(30.0));
        }
    }

    #[test]
    fn the_export_never_steps_backwards_within_one_identity() {
        let (_d, paths) = home(ACC_A);
        let now = Utc::now();
        let a = ident("acc-aaaa", "org-aaaa", "claude_max");
        let r7 = (now + chrono::Duration::days(3)).timestamp();
        let out = path(&paths, "default");
        let read = || -> Export { serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap() };
        let seven = |e: &Export| e.seven_day.as_ref().map(|w| w.used_percentage);
        // Two writers' exports land out of order (their cache merges raced):
        // the export merges on its own too.
        write_for_session(
            &paths,
            "default",
            &a,
            &rec(now, None, Some((60.0, r7)), None),
            now,
        )
        .unwrap();
        let earlier = now - chrono::Duration::minutes(2);
        let rec_late = rec(earlier, None, Some((55.0, r7)), None);
        write_for_session(&paths, "default", &a, &rec_late, now).unwrap();
        let e = read();
        assert_eq!(seven(&e), Some(60.0));
        assert_eq!(e.measured_at, iso(now), "measured_at only moves forward");
        assert_eq!(e.written_at, iso(now));
        // A newer window replaces it.
        let next = r7 + 7 * 86400;
        write_for_session(
            &paths,
            "default",
            &a,
            &rec(now, None, Some((1.0, next)), None),
            now,
        )
        .unwrap();
        assert_eq!(seven(&read()), Some(1.0));
        // Another account, organization or plan: its own numbers, as they are.
        for other in [
            ident("acc-bbbb", "org-aaaa", "claude_max"),
            ident("acc-aaaa", "org-bbbb", "claude_max"),
            ident("acc-aaaa", "org-aaaa", "claude_pro"),
        ] {
            write_for_session(
                &paths,
                "default",
                &a,
                &rec(now, None, Some((50.0, next)), None),
                now,
            )
            .unwrap();
            let r = rec(earlier, None, Some((2.0, next)), None);
            write_for_session(&paths, "default", &other, &r, now).unwrap();
            let e = read();
            assert_eq!(seven(&e), Some(2.0), "{other:?}");
            assert_eq!(e.measured_at, iso(earlier));
            assert_eq!(
                (e.account_uuid, e.org_uuid, e.org_type),
                (other.account_uuid, other.org_uuid, other.org_type)
            );
        }
        // An export that names no account is never merged either.
        let none = Identity::default();
        write_for_session(
            &paths,
            "default",
            &none,
            &rec(now, None, Some((50.0, next)), None),
            now,
        )
        .unwrap();
        write_for_session(
            &paths,
            "default",
            &none,
            &rec(now, None, Some((2.0, next)), None),
            now,
        )
        .unwrap();
        assert_eq!(seven(&read()), Some(2.0));
    }

    #[test]
    fn resets_a_moment_apart_are_the_same_window() {
        // The usage API's `15:59:59.9` is cut to `15:59:59` in the cache;
        // Claude Code's status line says `16:00:00`. One window.
        let now = at("2026-12-03T10:00:00Z");
        let a = ident("acc-a", "org-a", "claude_max");
        let r5 = (now + chrono::Duration::hours(6)).timestamp();
        let stored = rec(now, Some((60.0, r5)), None, Some(&a));
        for delta in [-1, 1, -299, 299] {
            let incoming = rec(now, Some((50.0, r5 + delta)), None, Some(&a));
            let m = merge_record(Some(&stored), incoming, now);
            assert_eq!(pct(&m, "five_hour"), Some(60.0), "{delta}");
            assert_eq!(m["five_hour"]["resets_at"], r5 + delta, "{delta}");
        }
        // Further apart: a later window replaces it, an earlier is ignored.
        let incoming = rec(now, Some((50.0, r5 + 300)), None, Some(&a));
        assert_eq!(
            pct(&merge_record(Some(&stored), incoming, now), "five_hour"),
            Some(50.0)
        );
        let incoming = rec(now, Some((70.0, r5 - 300)), None, Some(&a));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(
            (pct(&m, "five_hour"), m["five_hour"]["resets_at"].as_i64()),
            (Some(60.0), Some(r5))
        );
    }

    #[test]
    fn numbers_that_should_not_be_there_give_way_within_the_max_age() {
        // A session still signed in to account X after an in-session
        // `/login` to A writes X's numbers stamped as A's: a later window
        // (which would make A's own writes "an older window") and a higher
        // number in A's very window. A's own writes, one a minute, take
        // over within MERGE_MAX_AGE once that session stops, in the cache
        // and in the export alike.
        let (_d, paths) = home(ACC_A);
        let a = ident("acc-aaaa", "org-aaaa", "claude_max");
        // Whole seconds, as the files keep times.
        let t0 =
            DateTime::from_timestamp((Utc::now() - chrono::Duration::minutes(30)).timestamp(), 0)
                .unwrap();
        let (a5, a7) = (
            (t0 + chrono::Duration::hours(4)).timestamp(),
            (t0 + chrono::Duration::days(2)).timestamp(),
        );
        let x7 = (t0 + chrono::Duration::days(5)).timestamp();
        let cache = paths
            .profile_state_dir("default")
            .join(crate::commands::statusline::USAGE_FILE);
        let wrong = rec(t0, Some((95.0, a5)), Some((80.0, x7)), Some(&a));
        let w = save_cache(&cache, wrong, t0).unwrap();
        write_for_session(&paths, "default", &a, &w, t0).unwrap();
        let mut last = (None, None, None, None);
        for minute in 1..=12 {
            let now = t0 + chrono::Duration::minutes(minute);
            let right = rec(now, Some((10.0, a5)), Some((20.0, a7)), Some(&a));
            let w = save_cache(&cache, right, now).unwrap();
            write_for_session(&paths, "default", &a, &w, now).unwrap();
            let e: Export =
                serde_json::from_slice(&std::fs::read(path(&paths, "default")).unwrap()).unwrap();
            last = (
                pct(&w, "five_hour"),
                pct(&w, "seven_day"),
                e.five_hour.map(|w| w.used_percentage),
                e.seven_day.map(|w| w.used_percentage),
            );
            if minute <= 10 {
                // Kept meanwhile, and the file's time doesn't move forward
                // while it carries them.
                assert_eq!(
                    last,
                    (Some(95.0), Some(80.0), Some(95.0), Some(80.0)),
                    "{minute}"
                );
                assert_eq!(w["updated_at"], iso(t0), "{minute}");
                assert_eq!(e.measured_at, iso(t0), "{minute}");
            }
        }
        assert_eq!(last, (Some(10.0), Some(20.0), Some(10.0), Some(20.0)));
    }

    #[test]
    fn a_merged_time_is_never_later_than_now() {
        let now = at("2026-12-03T10:00:00Z");
        let a = ident("acc-a", "org-a", "claude_max");
        let r5 = (now + chrono::Duration::hours(2)).timestamp();
        // A stored time in the future (another machine's clock ahead) is
        // neither kept nor a reason for its numbers to win.
        let ahead = now + chrono::Duration::hours(1);
        let stored = rec(ahead, Some((90.0, r5)), None, Some(&a));
        let incoming = rec(now, Some((10.0, r5)), None, Some(&a));
        let m = merge_record(Some(&stored), incoming, now);
        assert_eq!(pct(&m, "five_hour"), Some(10.0));
        assert_eq!(m["updated_at"], iso(now));
    }

    #[test]
    fn a_remote_point_never_merges_into_the_export() {
        // Its organization type is not known: whichever side it is on, the
        // incoming export replaces the stored one.
        let now = at("2026-12-03T10:00:00Z");
        let a = ident("acc-a", "org-a", "claude_max");
        let r7 = (now + chrono::Duration::days(2)).timestamp();
        let export = |p: f64, source: Source| {
            build("w", &a, &rec(now, None, Some((p, r7)), None), source, now).unwrap()
        };
        let seven = |e: Export| e.seven_day.map(|w| w.used_percentage);
        let m = merge_export(
            Some(&export(60.0, Source::Remote)),
            export(50.0, Source::Statusline),
            now,
        );
        assert_eq!(seven(m), Some(50.0));
        let m = merge_export(
            Some(&export(60.0, Source::Statusline)),
            export(50.0, Source::Remote),
            now,
        );
        assert_eq!(seven(m), Some(50.0));
        let m = merge_export(
            Some(&export(60.0, Source::Live)),
            export(50.0, Source::Statusline),
            now,
        );
        assert_eq!(seven(m), Some(60.0));
    }

    #[test]
    fn stored_numbers_older_than_the_max_age_by_the_clock_never_win() {
        // The incoming time may itself be held back (a cache carrying older
        // numbers): the stored file is judged against `now` too.
        let t0 = at("2026-12-03T10:00:00Z");
        let a = ident("acc-a", "org-a", "claude_max");
        let r7 = (t0 + chrono::Duration::days(2)).timestamp();
        let export = |p: f64, measured: DateTime<Utc>, now: DateTime<Utc>| {
            build(
                "w",
                &a,
                &rec(measured, None, Some((p, r7)), None),
                Source::Statusline,
                now,
            )
            .unwrap()
        };
        let seven = |e: Export| e.seven_day.map(|w| w.used_percentage);
        let stored = export(80.0, t0, t0);
        let held = t0 + chrono::Duration::minutes(9);
        let now = t0 + chrono::Duration::minutes(9);
        assert_eq!(
            seven(merge_export(Some(&stored), export(20.0, held, now), now)),
            Some(80.0)
        );
        let now = t0 + chrono::Duration::minutes(15);
        let m = merge_export(Some(&stored), export(20.0, held, now), now);
        assert_eq!(m.measured_at, iso(held));
        assert_eq!(seven(m), Some(20.0));
        // The same for the cache.
        let stored = rec(t0, None, Some((80.0, r7)), Some(&a));
        let incoming = rec(held, None, Some((20.0, r7)), Some(&a));
        assert_eq!(
            pct(&merge_record(Some(&stored), incoming, now), "seven_day"),
            Some(20.0)
        );
    }

    #[test]
    fn a_point_saved_from_elsewhere_replaces_the_export() {
        // `mcc usage --remote` saves another profile's (or machine's) point
        // of the same account: it is exported as it is, never merged, as its
        // organization type is not known (and the cache was replaced too).
        let (_d, paths) = home(ACC_A);
        let cfg = Config::default();
        let now = Utc::now();
        let a = ident("acc-aaaa", "org-aaaa", "claude_max");
        let r7 = (now + chrono::Duration::days(2)).timestamp();
        let out = path(&paths, "default");
        let seven = || {
            let e: Export = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
            e.seven_day.map(|w| w.used_percentage)
        };
        write_for_session(
            &paths,
            "default",
            &a,
            &rec(now, None, Some((60.0, r7)), None),
            now,
        )
        .unwrap();
        let lookup = Lookup::start(&paths, &cfg, ["default"]);
        let mut point = rec(now, None, Some((50.0, r7)), None);
        MeasuredBy::of(&a).unwrap().stamp(&mut point);
        let g = Guard::Borrowed(&lookup);
        write(&paths, &cfg, "default", &point, Source::Statusline, now, g).unwrap();
        assert_eq!(seven(), Some(50.0));
        // So does the profile's own live lookup, lower or not; a session's
        // lower numbers after it still merge.
        let g = Guard::Own(&lookup);
        let own = rec(now, None, Some((40.0, r7)), None);
        write(&paths, &cfg, "default", &own, Source::Live, now, g).unwrap();
        assert_eq!(seven(), Some(40.0));
        write_for_session(
            &paths,
            "default",
            &a,
            &rec(now, None, Some((30.0, r7)), None),
            now,
        )
        .unwrap();
        assert_eq!(seven(), Some(40.0));
    }

    #[test]
    fn a_fifo_is_not_read_for_a_merge() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("usage.json");
        let c = std::ffi::CString::new(f.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a valid C path; mkfifo only creates the node.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert_eq!(read_small(&f), None, "returns at once, without blocking");
    }

    #[test]
    fn the_session_process_is_an_older_ancestor() {
        let now = Utc::now();
        let start = session_process_start(now).expect("macOS and Linux tell");
        assert!(now - start > RECENT, "{start}");
    }

    #[test]
    fn a_linux_proc_stat_line_gives_the_parent_name_and_start() {
        let now = at("2026-12-02T20:00:00Z");
        // Started 1000 s after boot (100 ticks a second), up 4600 s: an hour ago.
        let stat = "4242 (node (claude)) S 4200 4242 4242 0 -1 4194560 1 0 0 0 1 2 0 0 20 0 11 0 100000 1 2 3";
        let p = linux_process(stat, "4600.00 9000.00\n", 100.0, now).unwrap();
        assert_eq!(p.parent, 4200);
        assert_eq!(p.name, "node (claude)");
        assert_eq!(p.start, at("2026-12-02T19:00:00Z"));
        assert!(linux_process("4242 (x) S", "1.0", 100.0, now).is_none());
        assert!(linux_process("garbage", "1.0", 100.0, now).is_none());
    }
}
