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
//! The shim calls [`write`] many times a minute, so it is bounded and
//! lock-free: the config is the one the caller already loaded; the
//! profile's state file is parsed (for its identifiers only, the rest
//! skipped) only when it or the config changed since the last export, else
//! the export's identity is kept; then one atomic write. It never logs, and
//! the callers ignore its errors.
//!
//! The contract (README, `docs/mcc-usage-1.schema.json`): fields are only
//! ever added; a change that breaks readers bumps the `schema` major.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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

/// The identity of profile `alias`: the account its state file's
/// `oauthAccount` names (what Claude Code is signed in to, so whose numbers
/// these are), completed from its `[profiles.<alias>.account]` record when
/// that is the same login (never mixing two organizations' fields, as
/// [`crate::metrics::profile_account`] does); the record alone when the
/// state file names no account. The default profile's state file is
/// `~/.claude.json`, and it has no record. A state file that can't be read
/// or parsed right now (Claude Code rewriting it) keeps the identity of the
/// export already there, else the record's. Unknown fields are `None`.
pub fn identity(paths: &Paths, cfg: &Config, alias: &str) -> Identity {
    let (recorded, state_json) = if alias == DEFAULT_PROFILE {
        (None, paths.default_json.clone())
    } else {
        match cfg.profiles.get(alias) {
            Some(p) => (p.account.clone(), p.dir.join(".claude.json")),
            None => (None, paths.profile_dir(alias).join(".claude.json")),
        }
    };
    if let Some(same) = unchanged(paths, alias, &state_json) {
        return same;
    }
    let of_record = |r: Option<Account>| r.as_ref().map(Identity::of).unwrap_or_default();
    match state_account(&state_json) {
        StateRead::Account(s) => Identity::of(&s.or_recorded(recorded)),
        StateRead::NoAccount => of_record(recorded),
        StateRead::Unreadable => previous(paths, alias).unwrap_or_else(|| of_record(recorded)),
    }
}

/// The identity in `alias`'s current export when neither the state file
/// nor `config.toml` changed since it was written, so the shim doesn't
/// parse a state file of several megabytes on every refresh for nothing.
fn unchanged(paths: &Paths, alias: &str, state_json: &Path) -> Option<Identity> {
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let exported = mtime(&path(paths, alias))?;
    let newer = |p: &Path| mtime(p).is_some_and(|t| exported > t);
    (newer(state_json) && newer(&paths.config_file))
        .then(|| previous(paths, alias))
        .flatten()
}

/// The identity in `alias`'s current export, if any.
fn previous(paths: &Paths, alias: &str) -> Option<Identity> {
    let e: Export = serde_json::from_slice(&std::fs::read(path(paths, alias)).ok()?).ok()?;
    Some(Identity {
        account_uuid: e.account_uuid,
        org_uuid: e.org_uuid,
        org_type: e.org_type,
    })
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

/// The account in a Claude Code state file, parsed for its identifiers
/// alone: the rest of the file (often megabytes of project history) is
/// skipped without being kept. The email is read only to tell whether it
/// is the recorded login ([`Account::or_recorded`]); it is never written.
fn state_account(state_json: &Path) -> StateRead {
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
    let bytes = match std::fs::read(state_json) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return StateRead::NoAccount,
        Err(_) => return StateRead::Unreadable,
    };
    let Ok(state) = serde_json::from_slice::<State>(&bytes) else {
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

/// Write `alias`'s export from the cache `record` just written for it.
/// Only for the default profile and registered profiles: nothing for a
/// directory mcc no longer manages (a deleted profile's session still
/// running) nor for an API-key profile. The folders are made 0755 and the file
/// 0644, written atomically (a temp file, `.<alias>.json.mcc-tmp-<pid>`,
/// renamed over it). Never logs: the status-line shim calls it.
pub fn write(
    paths: &Paths,
    cfg: &Config,
    alias: &str,
    record: &Value,
    source: Source,
    now: DateTime<Utc>,
) -> Result<()> {
    let managed = alias == DEFAULT_PROFILE || cfg.profiles.contains_key(alias);
    if !managed || cfg.profiles.get(alias).is_some_and(|p| p.is_api_key()) {
        return Ok(());
    }
    let identity = identity(paths, cfg, alias);
    let Some(export) = build(alias, &identity, record, source, now) else {
        return Ok(());
    };
    save(paths, &export)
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
/// goes; the new one is rewritten from the old with `alias` changed, its
/// other fields (times, source) as they were. Nothing when there was none.
pub fn rename(paths: &Paths, old: &str, new: &str) -> Result<()> {
    let from = path(paths, old);
    let Ok(bytes) = std::fs::read(&from) else {
        return Ok(());
    };
    if let Ok(mut export) = serde_json::from_slice::<Export>(&bytes) {
        export.alias = new.into();
        save(paths, &export)?;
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
}
