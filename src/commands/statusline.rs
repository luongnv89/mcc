//! `mcc statusline` — an opt-in Claude Code status-line shim.
//!
//! `mcc statusline install` puts the shim in the default profile's
//! `settings.json` as `statusLine` (backing the file up first) and keeps the
//! previous `statusLine` in `~/.mcc/state/default/statusline.json`. Profiles
//! receive the shim with their settings on the next `mcc sync`; when
//! `[sync] exclude` has `settings`, `install` offers to add it to each profile
//! directly, which keeps that profile's own `statusLine` in
//! `~/.mcc/state/<alias>/statusline.json`. `install --all-profiles` puts it
//! in every subscription (OAuth) profile's own `settings.json` the same way,
//! synced or not, so each keeps and chains its own `statusLine` (#154); `mcc
//! doctor` and `mcc add` offer that once, at a terminal, and the answer is
//! kept in `[statusline] all_profiles` ([`ask_offer`]).
//!
//! Claude Code runs the shim (bare `mcc statusline`) on every status-line
//! refresh with the session's JSON on stdin. It works out the profile from
//! `CLAUDE_CONFIG_DIR`, saves `rate_limits` to
//! `~/.mcc/state/<profile>/usage.json` and its public export,
//! `~/.mcc/share/usage/<profile>.json` ([`crate::usage_export`]) (for an API-key profile, which has
//! none, the session's cost to its ledger: [`crate::cost`]), then runs the previous `statusLine`
//! command with the same stdin and prints its output. That path runs many
//! times a minute: it never takes the config lock, never writes
//! `~/.mcc/config.toml`, never logs, and never fails because of mcc's own
//! bookkeeping.

use std::ffi::OsStr;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};

use crate::cli::{StatuslineAction, StatuslineArgs};
use crate::config::{self, Config};
use crate::copy::{self, Rewriter};
use crate::error::CliError;
use crate::paths::Paths;
use crate::{fsutil, ui};

use super::sync::Ask;

/// The default profile's name in `~/.mcc/state/`.
pub const DEFAULT_PROFILE: &str = "default";
/// The cached rate limits, inside a profile's state dir.
pub const USAGE_FILE: &str = "usage.json";
/// The `statusLine` the shim replaced, inside a profile's state dir.
pub const RECORD_FILE: &str = "statusline.json";
/// Set for the wrapped command, so a shim that ends up wrapping itself
/// prints instead of recursing.
const NESTED_ENV: &str = "MCC_STATUSLINE_NESTED";

pub fn run(paths: &Paths, cfg: &mut Config, args: &StatuslineArgs) -> Result<()> {
    match &args.action {
        Some(StatuslineAction::Install {
            prefix,
            yes,
            all_profiles,
        }) => install(paths, cfg, *prefix, *yes, *all_profiles),
        // Uninstall always covers every profile; the flag is for symmetry.
        Some(StatuslineAction::Uninstall { .. }) => uninstall(paths, cfg),
        None => render(paths, args.prefix),
    }
}

// ---------------------------------------------------------------------------
// The shim (hot path)
// ---------------------------------------------------------------------------

/// The shim itself: cache the rate limits, run the wrapped command, print.
pub fn render(paths: &Paths, prefix: bool) -> Result<()> {
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(CliError::usage(
            "`mcc statusline` reads Claude Code's status-line JSON on stdin",
        )
        .hint("run `mcc statusline install` to have Claude Code call it")
        .into());
    }
    let mut input = Vec::new();
    stdin.read_to_end(&mut input).context("reading stdin")?;

    // Read-only and lock-free: the config is only used to name the profile.
    let cfg = Config::load(&paths.config_file).unwrap_or_default();
    let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR");
    let profile = profile_for(paths, &cfg, config_dir.as_deref());
    // `CLAUDE_CONFIG_DIR` set to the default dir: Claude Code keeps that
    // session's login apart (its state in `<dir>/.claude.json`, its own
    // Keychain entry), not the `~/.claude.json` account the default
    // profile's export names, so its numbers may be another account's: no
    // export (#152), and its cache names no account. It is still written.
    let own_login = config_dir.as_deref().is_some_and(|d| !d.is_empty())
        && profile.as_deref() == Some(DEFAULT_PROFILE);

    if let Some(name) = &profile
        && let Ok(status) = serde_json::from_slice::<Value>(&input)
    {
        let now = chrono::Utc::now();
        if let Some(mut usage) = usage_record(name, &status, now) {
            // The account these numbers are, read once for the record and
            // the export (#152): the record names it, so the `--remote`
            // merge exports them again only under that account. Read first:
            // a state file naming another account than before (an
            // in-session `/login`) records a switch (#160), checked next.
            let identity = (!own_login)
                .then(|| crate::usage_export::session_identity(paths, &cfg, name, now))
                .flatten();
            // A session started before this profile's account changed (`mcc
            // default`, `mcc login`, `/login`) may still report the old
            // account's numbers: neither cached nor exported under the new
            // one (#152, #160).
            let skip = crate::usage_export::predates_switch(paths, name, &status, &usage, now);
            let identity = identity.filter(|_| !skip);
            if let Some(identity) = &identity {
                crate::usage_export::stamp(&mut usage, identity);
            }
            // Best effort: a full disk must not blank the status line.
            // Merged with what another session wrote (#153): numbers never
            // step backwards within a window. One small read, no lock.
            let path = paths.profile_state_dir(name).join(USAGE_FILE);
            if !skip
                && let Ok(usage) = crate::usage_export::save_cache(&path, usage, now)
                && let Some(identity) = &identity
            {
                // The public export other apps read (#152).
                let _ = crate::usage_export::write_for_session(paths, name, identity, &usage, now);
            }
        } else if cfg.profiles.get(name).is_some_and(|p| p.is_api_key()) {
            // An API key has no rate limits: its session's cost instead (#132).
            crate::cost::record(paths, name, &status, now);
        }
    }

    let output = match wrapped_command(paths, &cfg, profile.as_deref()) {
        Some(cmd) if std::env::var_os(NESTED_ENV).is_none() => run_wrapped(&cmd, &input),
        _ => Vec::new(),
    };
    let text = String::from_utf8_lossy(&output);
    let shown = match profile.as_deref().filter(|_| prefix) {
        Some(name) => with_prefix(
            &segment(
                name,
                super::shown_label(&cfg, name),
                super::profile_color(&cfg, name),
            ),
            &text,
        ),
        None => text.into_owned(),
    };
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(shown.as_bytes());
    let _ = out.flush();
    Ok(())
}

/// The profile a `CLAUDE_CONFIG_DIR` value belongs to: unset or empty is the
/// default profile, as for Claude Code itself; a registered profile's dir is
/// its alias; any other dir under `~/.mcc/profiles` is its directory name.
/// `None` for a directory mcc doesn't manage.
pub fn profile_for(paths: &Paths, cfg: &Config, config_dir: Option<&OsStr>) -> Option<String> {
    let dir = match config_dir.filter(|d| !d.is_empty()) {
        None => return Some(DEFAULT_PROFILE.into()),
        Some(d) => PathBuf::from(d),
    };
    let dir = expand_tilde(paths, &dir);
    if same_dir(&dir, &paths.default_dir) {
        return Some(DEFAULT_PROFILE.into());
    }
    if let Some((alias, _)) = cfg.profiles.iter().find(|(_, p)| same_dir(&dir, &p.dir)) {
        return Some(alias.clone());
    }
    let parent = dir.parent()?;
    if same_dir(parent, &paths.profiles_dir) {
        let name = dir.file_name()?.to_str()?;
        if !name.is_empty()
            && !name.starts_with('.')
            && name != DEFAULT_PROFILE
            && !cfg.profiles.contains_key(name)
        {
            return Some(name.to_string());
        }
    }
    None
}

pub(crate) fn expand_tilde(paths: &Paths, p: &Path) -> PathBuf {
    match p.strip_prefix("~") {
        Ok(rest) => paths.home.join(rest),
        Err(_) => p.to_path_buf(),
    }
}

/// Equal paths, ignoring trailing slashes, `.` parts and symlinks.
pub(crate) fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.components().collect::<PathBuf>();
    if norm(a) == norm(b) {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// What `usage.json` holds, or `None` when the status JSON has no rate limits
/// (API-key logins, or before the session's first response).
pub fn usage_record(
    profile: &str,
    status: &Value,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<Value> {
    let limits = status.get("rate_limits")?.as_object()?;
    let window = |key: &str| {
        let w = limits.get(key)?.as_object()?;
        let mut out = Map::new();
        for field in ["used_percentage", "resets_at"] {
            out.insert(field.into(), w.get(field).cloned().unwrap_or(Value::Null));
        }
        Some(Value::Object(out))
    };
    let (five_hour, seven_day) = (window("five_hour"), window("seven_day"));
    if five_hour.is_none() && seven_day.is_none() {
        return None;
    }
    Some(json!({
        "profile": profile,
        "updated_at": now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "five_hour": five_hour,
        "seven_day": seven_day,
    }))
}

/// The command the shim wraps for `profile`: its own record, else (for a
/// profile that got the shim through `mcc sync`) the default profile's, with
/// paths rewritten the way sync rewrites them.
fn wrapped_command(paths: &Paths, cfg: &Config, profile: Option<&str>) -> Option<String> {
    let profile = profile.unwrap_or(DEFAULT_PROFILE);
    if let Some(rec) = read_record(paths, profile) {
        return command_of(rec.original.as_ref()).map(str::to_string);
    }
    if profile == DEFAULT_PROFILE {
        return None;
    }
    let rec = read_record(paths, DEFAULT_PROFILE)?;
    let cmd = command_of(rec.original.as_ref())?;
    let dir = cfg
        .profiles
        .get(profile)
        .map(|p| p.dir.clone())
        .unwrap_or_else(|| paths.profile_dir(profile));
    Some(Rewriter::new(paths, &dir, &cfg.sync).apply(cmd))
}

/// A `statusLine`'s command, when it is a command (and not the shim).
fn command_of(status_line: Option<&Value>) -> Option<&str> {
    let cmd = status_line?.get("command")?.as_str()?;
    (!cmd.trim().is_empty() && !is_shim(cmd)).then_some(cmd)
}

/// Run `cmd` through `sh -c` with `input` on stdin; its stdout, whatever
/// its exit status. Its stderr goes to Claude Code like the shim's.
fn run_wrapped(cmd: &str, input: &[u8]) -> Vec<u8> {
    let child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .env(NESTED_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn();
    let Ok(mut child) = child else {
        return Vec::new();
    };
    // Feed stdin from a thread so a command that prints before reading all
    // of it can't deadlock against a full pipe.
    let writer = child.stdin.take().map(|mut w| {
        let input = input.to_vec();
        std::thread::spawn(move || {
            let _ = w.write_all(&input);
        })
    });
    let out = child
        .wait_with_output()
        .map(|o| o.stdout)
        .unwrap_or_default();
    if let Some(w) = writer {
        let _ = w.join();
    }
    out
}

/// The `--prefix` segment: `[work]`, `[work · Acme]` with a label, in the
/// profile's color unless `--no-color` or `NO_COLOR` is set (Claude Code
/// renders the escapes; stdout is never a terminal here).
pub fn segment(name: &str, label: Option<&str>, color: Option<&str>) -> String {
    let text = match label {
        Some(l) => format!("[{name} · {l}]"),
        None => format!("[{name}]"),
    };
    ui::paint_forced(&text, color)
}

/// `segment` and a space before the first line (just `segment` when there
/// is no output).
pub fn with_prefix(segment: &str, text: &str) -> String {
    if text.trim().is_empty() {
        segment.to_string()
    } else {
        format!("{segment} {text}")
    }
}

// ---------------------------------------------------------------------------
// Recognizing and writing the shim's statusLine
// ---------------------------------------------------------------------------

/// Whether a statusLine command is the mcc shim: an `mcc` binary (any
/// path, quoted or not) followed by `statusline` and no subcommand.
pub fn is_shim(cmd: &str) -> bool {
    let words = shell_words(cmd);
    let mut it = words.iter().map(String::as_str);
    let Some(bin) = it.next() else {
        return false;
    };
    let is_mcc = Path::new(bin).file_name().is_some_and(|n| n == "mcc");
    is_mcc
        && it.next() == Some("statusline")
        && !matches!(it.next(), Some("install" | "uninstall" | "help"))
}

/// Split a command line on unquoted whitespace, removing quotes. Enough to
/// read back the commands this module writes, plus hand-typed variants.
fn shell_words(cmd: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                has = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                has = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => cur.extend(chars.next()),
                        c => cur.push(c),
                    }
                }
            }
            '\\' => {
                has = true;
                cur.extend(chars.next());
            }
            c if c.is_whitespace() => {
                if has {
                    words.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                has = true;
                cur.push(c);
            }
        }
    }
    if has {
        words.push(cur);
    }
    words
}

/// The command written as `statusLine.command`.
pub fn shim_command(bin: &Path, prefix: bool) -> String {
    let bin = bin.to_string_lossy();
    let bin = if bin
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c))
    {
        bin.into_owned()
    } else {
        crate::shell::sh_quote(&bin)
    };
    if prefix {
        format!("{bin} statusline --prefix")
    } else {
        format!("{bin} statusline")
    }
}

/// The mcc to call from settings: the `mcc` on PATH when it is this binary
/// (a stable path such as Homebrew's, which survives upgrades), else this
/// executable's own path.
fn shim_binary() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("locating the mcc binary")?;
    let real = std::fs::canonicalize(&exe).unwrap_or_else(|_| exe.clone());
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let cand = dir.join("mcc");
            if fsutil::is_executable(&cand) && std::fs::canonicalize(&cand).is_ok_and(|c| c == real)
            {
                return Ok(cand);
            }
        }
    }
    Ok(exe)
}

// ---------------------------------------------------------------------------
// The statusLine record
// ---------------------------------------------------------------------------

/// What `install` replaced in one profile.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Record {
    /// The settings file the shim was written to.
    pub settings: PathBuf,
    /// The previous `statusLine` value (`None`: there was none).
    pub original: Option<Value>,
    pub installed_at: String,
}

fn record_path(paths: &Paths, profile: &str) -> PathBuf {
    paths.profile_state_dir(profile).join(RECORD_FILE)
}

fn read_record(paths: &Paths, profile: &str) -> Option<Record> {
    let bytes = std::fs::read(record_path(paths, profile)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn write_json(path: &Path, v: &Value) -> Result<()> {
    let mut text = serde_json::to_string_pretty(v).context("serializing JSON")?;
    text.push('\n');
    fsutil::write_atomic(path, text.as_bytes())
}

/// Copy a settings file to `~/.mcc/backups/` before changing it; never
/// overwrites an earlier backup. Returns where it went.
fn backup_settings(paths: &Paths, profile: &str, settings: &Path) -> Result<Option<PathBuf>> {
    let bytes = match std::fs::read(settings) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", settings.display())),
    };
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f");
    let base = format!("settings.json.{profile}.{stamp}");
    let mut dest = paths.backups_dir.join(&base);
    let mut n = 1;
    while dest.exists() {
        dest = paths.backups_dir.join(format!("{base}.{n}"));
        n += 1;
    }
    fsutil::write_atomic(&dest, &bytes)?;
    Ok(Some(dest))
}

/// A settings file as a JSON object (`{}` when missing).
fn read_settings(path: &Path) -> Result<Map<String, Value>> {
    match copy::read_json(path)? {
        None => Ok(Map::new()),
        Some(Value::Object(m)) => Ok(m),
        Some(_) => Err(
            CliError::input(format!("{} is not a JSON object", path.display()))
                .hint("fix the file by hand, then retry")
                .into(),
        ),
    }
}

/// Write a settings file in place. A symlinked file (e.g. from a dotfiles
/// manager) stays a symlink: its target is written instead.
fn write_settings(path: &Path, settings: &Map<String, Value>) -> Result<()> {
    write_json(&link_target(path), &Value::Object(settings.clone()))
}

/// The file a symlink finally points at (`path` itself when not a link).
fn link_target(path: &Path) -> PathBuf {
    let mut p = path.to_path_buf();
    // Bounded, so a symlink loop can't spin forever.
    for _ in 0..40 {
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => match std::fs::read_link(&p) {
                Ok(t) if t.is_absolute() => p = t,
                Ok(t) => p = p.parent().unwrap_or(Path::new("/")).join(t),
                Err(_) => break,
            },
            _ => break,
        }
    }
    p
}

/// Whether the settings file at `path` sets the shim as its statusLine
/// (`false` when it is missing or unreadable).
pub(crate) fn shim_set_in(path: &Path) -> bool {
    read_settings(path)
        .ok()
        .and_then(|s| statusline_command(&s).map(is_shim))
        .unwrap_or(false)
}

fn statusline_command(settings: &Map<String, Value>) -> Option<&str> {
    settings.get("statusLine")?.get("command")?.as_str()
}

// ---------------------------------------------------------------------------
// install / uninstall
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum Installed {
    /// The shim replaced the previous statusLine (backed up to the path).
    New(Option<PathBuf>),
    /// The shim was there with other flags; only its command changed.
    Updated(Option<PathBuf>),
    /// The shim was already there, exactly.
    Already,
}

/// Put the shim into one profile's `settings.json`, never wrapping it twice.
fn install_into(
    paths: &Paths,
    profile: &str,
    settings_path: &Path,
    cmd: &str,
) -> Result<Installed> {
    install_into_with(paths, profile, settings_path, cmd, true)
}

/// Whether putting the shim into profile `alias`'s `settings_path` (for
/// `--all-profiles` or `mcc add` after a yes) records its statusLine. Not
/// when its settings are synced and it has no `statusLine` of its own: like
/// a profile that got the shim through `mcc sync`, it then follows the
/// default's previous statusLine (rewritten), in the shim and on
/// `uninstall`, which an empty record of its own would hide.
fn records_own(cfg: &Config, settings_path: &Path) -> bool {
    cfg.sync.exclude.iter().any(|g| g == "settings")
        || read_settings(settings_path).map_or(true, |s| s.contains_key("statusLine"))
}

/// [`install_into`], writing the record of what the shim replaced only when
/// `record` is set.
fn install_into_with(
    paths: &Paths,
    profile: &str,
    settings_path: &Path,
    cmd: &str,
    record: bool,
) -> Result<Installed> {
    let mut settings = read_settings(settings_path)?;
    let current = settings.get("statusLine").cloned();
    if let Some(existing) = statusline_command(&settings).filter(|c| is_shim(c)) {
        if existing == cmd {
            return Ok(Installed::Already);
        }
        let backup = backup_settings(paths, profile, settings_path)?;
        if let Some(Value::Object(sl)) = settings.get_mut("statusLine") {
            sl.insert("command".into(), Value::String(cmd.into()));
        }
        write_settings(settings_path, &settings)?;
        return Ok(Installed::Updated(backup));
    }
    let backup = backup_settings(paths, profile, settings_path)?;
    if record {
        let record = Record {
            settings: settings_path.to_path_buf(),
            original: current.clone(),
            installed_at: chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        };
        write_json(
            &record_path(paths, profile),
            &serde_json::to_value(&record).context("serializing the statusLine record")?,
        )?;
    }
    // Keep the previous statusLine's other fields (such as `padding`).
    let mut sl = match current {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    sl.insert("type".into(), Value::String("command".into()));
    sl.insert("command".into(), Value::String(cmd.into()));
    settings.insert("statusLine".into(), Value::Object(sl));
    write_settings(settings_path, &settings)?;
    Ok(Installed::New(backup))
}

/// Give the API-key profile `alias` (at `dir`) the shim, so its spend is
/// recorded (#132): in its `settings.json` (wrapping the statusLine it has,
/// recorded as `install` does), then the same `statusLine` in its settings
/// overlay (`settings.mcc.json`). Overlay keys are the profile's own: `mcc
/// sync` and the launch-time catch-up never replace them, and never take
/// them into the default or other profiles. A shim already there (cloned
/// from a default that has it) is kept as it is.
pub(crate) fn install_in_overlay(paths: &Paths, alias: &str, dir: &Path) -> Result<()> {
    let settings_path = dir.join(copy::SETTINGS_FILE);
    let has_shim = read_settings(&settings_path)?
        .get("statusLine")
        .and_then(|v| v.get("command"))
        .and_then(Value::as_str)
        .is_some_and(is_shim);
    if !has_shim {
        let cmd = shim_command(&shim_binary()?, false);
        install_into(paths, alias, &settings_path, &cmd)?;
    }
    let status_line = read_settings(&settings_path)?
        .get("statusLine")
        .cloned()
        .context("the statusLine just installed")?;
    let overlay_path = dir.join(copy::OVERLAY_FILE);
    let mut overlay = read_settings(&overlay_path)?;
    overlay.insert("statusLine".into(), status_line);
    write_json(&overlay_path, &Value::Object(overlay))
}

fn install(
    paths: &Paths,
    cfg: &mut Config,
    prefix: bool,
    yes: bool,
    all_profiles: bool,
) -> Result<()> {
    ui::header("Install the mcc statusline");
    if !paths.default_dir.is_dir() {
        return Err(CliError::usage(format!(
            "the default profile ({}) doesn't exist",
            paths.display(&paths.default_dir)
        ))
        .hint("run `claude` once (or `mcc add`) to create it")
        .into());
    }
    let cmd = shim_command(&shim_binary()?, prefix);
    let settings = paths.default_dir.join("settings.json");
    let outcome = install_into(paths, DEFAULT_PROFILE, &settings, &cmd)?;
    report(paths, "default profile", &settings, &outcome);

    let excluded = cfg.sync.exclude.iter().any(|g| g == "settings");
    let mut warnings = 0;
    let profiles: Vec<(&String, &crate::config::Profile)> = cfg
        .profiles
        .iter()
        .filter(|(_, p)| p.dir.is_dir())
        .collect();
    if all_profiles {
        // Asking for every profile is the consent: nothing more is asked.
        warnings += install_in_profiles(paths, cfg, &cmd);
    } else if !excluded {
        if !profiles.is_empty() {
            ui::hint(
                "profiles get it with their settings on the next `mcc sync` (e.g. `mcc sync --all --only settings`)",
            );
        }
    } else {
        let mut skipped = Vec::new();
        for (alias, p) in &profiles {
            let path = p.dir.join("settings.json");
            let already = read_settings(&path)
                .ok()
                .and_then(|s| statusline_command(&s).map(|c| c == cmd))
                .unwrap_or(false);
            if already {
                report(
                    paths,
                    &format!("profile \"{alias}\""),
                    &path,
                    &Installed::Already,
                );
                continue;
            }
            let add = if yes {
                true
            } else if ui::is_interactive() {
                ui::confirm(
                    &format!(
                        "\"{alias}\" doesn't sync settings ([sync] exclude). Add the statusline to {} too?",
                        paths.display(&path)
                    ),
                    true,
                    "pass --yes",
                )?
            } else {
                false
            };
            if add {
                match install_into(paths, alias, &path, &cmd) {
                    Ok(outcome) => report(paths, &format!("profile \"{alias}\""), &path, &outcome),
                    Err(e) => {
                        warnings += 1;
                        ui::warn(&format!("profile \"{alias}\": {e:#} — not added"));
                    }
                }
            } else {
                skipped.push(alias.as_str());
            }
        }
        if !skipped.is_empty() {
            ui::hint(&format!(
                "not added to {} (settings aren't synced); run `mcc statusline install --yes` to add it",
                skipped.join(", ")
            ));
        }
    }
    ui::result(
        warnings == 0,
        &if warnings == 0 {
            "Claude Code shows the statusline from its next refresh".to_string()
        } else {
            format!("statusline installed with {warnings} warning(s) — see above")
        },
    );
    ui::kv(
        "Rate limits",
        &format!("{}/<profile>/{USAGE_FILE}", paths.display(&paths.state_dir)),
    );
    ui::hint("undo with `mcc statusline uninstall`");
    if all_profiles && let Err(e) = record_answer(paths, cfg, true) {
        ui::warn(&format!(
            "could not record the answer in [statusline]: {e:#}"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Every profile (#154)
// ---------------------------------------------------------------------------

/// The profiles `--all-profiles` installs in, with their `settings.json`:
/// each subscription (OAuth) profile whose directory exists. Then the ones
/// it skips, and why: an API-key profile, which `mcc add` gives the shim
/// through its settings overlay, and a profile whose overlay sets a
/// `statusLine` of its own, which `mcc sync` would put back.
type Targets = (Vec<(String, PathBuf)>, Vec<(String, &'static str)>);

fn profile_targets(cfg: &Config) -> Targets {
    let (mut targets, mut skipped) = (Vec::new(), Vec::new());
    for (alias, p) in cfg.profiles.iter().filter(|(_, p)| p.dir.is_dir()) {
        if p.is_api_key() {
            skipped.push((
                alias.clone(),
                "an API-key profile (`mcc add` puts the statusline in its settings overlay)",
            ));
        } else if copy::settings_overlay(p.settings.as_ref(), &p.dir)
            .ok()
            .flatten()
            .is_some_and(|o| o.contains_key("statusLine"))
        {
            skipped.push((
                alias.clone(),
                "its settings overlay sets its own statusLine, which `mcc sync` puts back",
            ));
        } else {
            targets.push((alias.clone(), p.dir.join(copy::SETTINGS_FILE)));
        }
    }
    (targets, skipped)
}

/// Put the shim (`cmd`) in each of [`profile_targets`], reporting each;
/// returns the number of warnings.
fn install_in_profiles(paths: &Paths, cfg: &Config, cmd: &str) -> usize {
    let (targets, skipped) = profile_targets(cfg);
    let mut warnings = 0;
    for (alias, path) in &targets {
        let who = format!("profile \"{alias}\"");
        match install_into_with(paths, alias, path, cmd, records_own(cfg, path)) {
            Ok(outcome) => report(paths, &who, path, &outcome),
            Err(e) => {
                warnings += 1;
                ui::warn(&format!("{who}: {e:#} — not added"));
            }
        }
    }
    for (alias, why) in &skipped {
        ui::info(&format!("profile \"{alias}\": skipped, {why}"));
    }
    warnings
}

/// Where the shim is missing: the default profile and each of
/// [`profile_targets`] whose `settings.json` doesn't set it.
fn missing(paths: &Paths, cfg: &Config) -> Vec<String> {
    let mut out = Vec::new();
    if paths.default_dir.is_dir() && !shim_set_in(&paths.default_dir.join(copy::SETTINGS_FILE)) {
        out.push(DEFAULT_PROFILE.to_string());
    }
    out.extend(
        profile_targets(cfg)
            .0
            .into_iter()
            .filter(|(_, path)| !shim_set_in(path))
            .map(|(alias, _)| alias),
    );
    out
}

/// The shim command to add where it's missing: the default profile's, when
/// it has one (keeping its `--prefix`), else `bin statusline`.
fn shim_command_for_all(paths: &Paths, bin: &Path) -> String {
    read_settings(&paths.default_dir.join(copy::SETTINGS_FILE))
        .ok()
        .and_then(|s| {
            statusline_command(&s)
                .filter(|c| is_shim(c))
                .map(str::to_string)
        })
        .unwrap_or_else(|| shim_command(bin, false))
}

/// Keep the answer to "every profile?" in `[statusline]`, so it isn't asked
/// again. Needs the config lock.
fn record_answer(paths: &Paths, cfg: &mut Config, yes: bool) -> Result<()> {
    if cfg.statusline.all_profiles == Some(yes) {
        return Ok(());
    }
    cfg.statusline.all_profiles = Some(yes);
    cfg.statusline.all_profiles_answered_at =
        Some(chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
    cfg.save(&paths.config_file)
}

/// The one-time offer to install the shim in every profile: asked through
/// `ask` (no by default), only when it is unanswered, someone is there to
/// answer, the default profile exists and the shim is missing somewhere.
/// `None` when nothing was asked. Asks only: [`answer_offer`] acts on it.
pub(crate) fn ask_offer(paths: &Paths, cfg: &Config, ask: &mut dyn Ask) -> Result<Option<bool>> {
    if cfg.statusline.all_profiles.is_some() || !ask.interactive() || !paths.default_dir.is_dir() {
        return Ok(None);
    }
    let missing = missing(paths, cfg);
    if missing.is_empty() {
        return Ok(None);
    }
    let prompt = format!(
        "Install the mcc statusline in {}? It keeps each profile's own status line and caches its usage in {}, with no network. Asked once",
        missing.join(", "),
        paths.display(&paths.state_dir)
    );
    ask.confirm(&prompt).map(Some)
}

/// Act on the offer's answer (config lock held): record it, then on yes
/// install the shim wherever [`missing`]. `bin` is the mcc to call when the
/// default profile has no shim yet.
pub(crate) fn answer_offer(paths: &Paths, cfg: &mut Config, yes: bool, bin: &Path) -> Result<()> {
    record_answer(paths, cfg, yes)?;
    if !yes {
        ui::hint("not asked again; `mcc statusline install --all-profiles` installs it any time");
        return Ok(());
    }
    let cmd = shim_command_for_all(paths, bin);
    let settings = paths.default_dir.join(copy::SETTINGS_FILE);
    let outcome = install_into(paths, DEFAULT_PROFILE, &settings, &cmd)?;
    report(paths, "default profile", &settings, &outcome);
    let warnings = install_in_profiles(paths, cfg, &cmd);
    if warnings > 0 {
        ui::warn(&format!(
            "statusline installed with {warnings} warning(s) — see above"
        ));
    }
    ui::hint("undo with `mcc statusline uninstall`");
    Ok(())
}

/// After `mcc add ALIAS` (config lock held). With a yes recorded, the new
/// profile gets the shim too, said so on screen; unanswered, the offer
/// (through `ask`: [`super::sync::Unattended`] for `--yes`). `bin` as for
/// [`answer_offer`].
pub(crate) fn after_add(
    paths: &Paths,
    cfg: &mut Config,
    alias: &str,
    ask: &mut dyn Ask,
    bin: &Path,
) -> Result<()> {
    match cfg.statusline.all_profiles {
        Some(false) => Ok(()),
        Some(true) => {
            let Some((_, path)) = profile_targets(cfg).0.into_iter().find(|(a, _)| a == alias)
            else {
                return Ok(());
            };
            if shim_set_in(&path) {
                return Ok(());
            }
            let cmd = shim_command_for_all(paths, bin);
            let record = records_own(cfg, &path);
            let outcome = install_into_with(paths, alias, &path, &cmd, record)?;
            report(paths, &format!("profile \"{alias}\""), &path, &outcome);
            ui::hint(
                "you chose the mcc statusline in every profile ([statusline] all_profiles); undo with `mcc statusline uninstall`",
            );
            Ok(())
        }
        None => match ask_offer(paths, cfg, ask)? {
            Some(yes) => answer_offer(paths, cfg, yes, bin),
            None => Ok(()),
        },
    }
}

/// `mcc add ALIAS`'s call: [`after_add`] at the terminal (no one asked with
/// `--yes`).
pub(crate) fn offer_after_add(
    paths: &Paths,
    cfg: &mut Config,
    alias: &str,
    yes: bool,
) -> Result<()> {
    let ask: &mut dyn Ask = if yes {
        &mut super::sync::Unattended
    } else {
        &mut super::sync::Terminal
    };
    after_add(paths, cfg, alias, ask, &shim_binary()?)
}

/// `mcc doctor`'s call, after its report: the offer at the terminal. Doctor
/// holds no lock and writes nothing else; the lock is taken only once
/// answered, never while the question is open.
pub(crate) fn offer_from_doctor(paths: &Paths, cfg: &Config) -> Result<()> {
    let Some(yes) = ask_offer(paths, cfg, &mut super::sync::Terminal)? else {
        return Ok(());
    };
    let _lock = config::lock(paths)?;
    let mut cfg = Config::load(&paths.config_file)?;
    if cfg.statusline.all_profiles.is_some() {
        // Answered by another mcc while the question was open.
        return Ok(());
    }
    answer_offer(paths, &mut cfg, yes, &shim_binary()?)
}

fn report(paths: &Paths, who: &str, settings: &Path, outcome: &Installed) {
    let backup = |b: &Option<PathBuf>| match b {
        Some(b) => format!(" (backup: {})", paths.display(b)),
        None => String::new(),
    };
    match outcome {
        Installed::New(b) => ui::success(&format!(
            "{who}: set statusLine in {}{}",
            paths.display(settings),
            backup(b)
        )),
        Installed::Updated(b) => ui::success(&format!(
            "{who}: updated the statusline in {}{}",
            paths.display(settings),
            backup(b)
        )),
        Installed::Already => ui::info(&format!(
            "{who}: already installed in {}",
            paths.display(settings)
        )),
    }
}

fn uninstall(paths: &Paths, cfg: &mut Config) -> Result<()> {
    ui::header("Uninstall the mcc statusline");
    let default_record = read_record(paths, DEFAULT_PROFILE);
    let mut targets: Vec<(String, PathBuf, Option<PathBuf>)> = vec![(
        DEFAULT_PROFILE.to_string(),
        paths.default_dir.join("settings.json"),
        None,
    )];
    for (alias, p) in &cfg.profiles {
        targets.push((
            alias.clone(),
            p.dir.join("settings.json"),
            Some(p.dir.clone()),
        ));
    }

    let mut restored = 0;
    let mut warnings = 0;
    // Records still needed because a target couldn't be read: dropping them
    // would lose the only copy of its previous statusLine.
    let mut keep: Vec<&str> = Vec::new();
    for (name, settings_path, dir) in &targets {
        let who = if dir.is_some() {
            format!("profile \"{name}\"")
        } else {
            "default profile".to_string()
        };
        let own = read_record(paths, name);
        if !settings_path.exists() {
            continue;
        }
        let mut settings = match read_settings(settings_path) {
            Ok(s) => s,
            Err(e) => {
                ui::warn(&format!(
                    "{who}: {e:#} — left as is; fix it and run `mcc statusline uninstall` again"
                ));
                warnings += 1;
                keep.push(name);
                if dir.is_some() {
                    keep.push(DEFAULT_PROFILE);
                }
                continue;
            }
        };
        let Some(current) = statusline_command(&settings) else {
            if own.is_some() {
                ui::warn(&format!(
                    "{who}: statusLine in {} was changed since install — left as is",
                    paths.display(settings_path)
                ));
                warnings += 1;
            }
            continue;
        };
        if !is_shim(current) {
            if own.is_some() {
                ui::warn(&format!(
                    "{who}: statusLine in {} was changed since install — left as is",
                    paths.display(settings_path)
                ));
                warnings += 1;
            }
            continue;
        }
        // A profile that got the shim through `mcc sync` gets the default's
        // previous statusLine back, rewritten as sync would.
        let original = match (&own, dir, &default_record) {
            (Some(rec), _, _) => Some(rec.original.clone()),
            (None, Some(dir), Some(rec)) => Some(rec.original.as_ref().map(|v| {
                let text = serde_json::to_string(v).unwrap_or_default();
                serde_json::from_str(&Rewriter::new(paths, dir, &cfg.sync).apply(&text))
                    .unwrap_or_else(|_| v.clone())
            })),
            _ => None,
        };
        let backup = backup_settings(paths, name, settings_path)?;
        match &original {
            Some(Some(v)) => {
                settings.insert("statusLine".into(), v.clone());
            }
            _ => {
                settings.remove("statusLine");
            }
        }
        write_settings(settings_path, &settings)?;
        restored += 1;
        let what = match &original {
            Some(Some(_)) => "restored the previous statusLine",
            Some(None) => "removed the statusline (there was none before)",
            None => {
                warnings += 1;
                "removed the statusline (the previous one wasn't recorded)"
            }
        };
        ui::success(&format!(
            "{who}: {what} in {}{}",
            paths.display(settings_path),
            backup
                .map(|b| format!(" (backup: {})", paths.display(&b)))
                .unwrap_or_default()
        ));
    }
    for (name, _, _) in targets
        .iter()
        .filter(|(n, _, _)| !keep.contains(&n.as_str()))
    {
        let rec = record_path(paths, name);
        if rec.exists() {
            fsutil::remove_any(&rec)?;
        }
    }
    if restored == 0 && warnings == 0 {
        ui::result(true, "the mcc statusline isn't installed — nothing to do");
    } else {
        ui::result(
            warnings == 0,
            &format!(
                "statusline uninstalled{}",
                if warnings > 0 {
                    format!(" with {warnings} warning(s) — see above")
                } else {
                    String::new()
                }
            ),
        );
    }
    // Taken out by hand: neither offered again nor added to new profiles.
    if let Err(e) = record_answer(paths, cfg, false) {
        ui::warn(&format!(
            "could not record the answer in [statusline]: {e:#}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Profile;

    fn paths() -> Paths {
        Paths::new(PathBuf::from("/h"))
    }

    #[test]
    fn profile_from_config_dir() {
        let p = paths();
        let mut cfg = Config::default();
        cfg.profiles.insert(
            "job".into(),
            Profile {
                dir: PathBuf::from("/h/.mcc/profiles/work"),
                mode: "clone".into(),
                created_at: String::new(),
                wrapper: None,
                rc_file: None,
                last_sync: None,
                share_sessions: false,
                share_note_acknowledged_at: None,
                share_group: None,
                share_cross_org_allowed_at: None,
                label: None,
                color: None,
                account: None,
                settings: None,
                link: Vec::new(),
                auto_sync: None,
                auth: None,
                api_budget_usd: None,
            },
        );
        let f = |d: Option<&str>| profile_for(&p, &cfg, d.map(OsStr::new));
        assert_eq!(f(None).as_deref(), Some("default"));
        assert_eq!(f(Some("")).as_deref(), Some("default"));
        assert_eq!(f(Some("/h/.claude")).as_deref(), Some("default"));
        assert_eq!(f(Some("/h/.claude/")).as_deref(), Some("default"));
        assert_eq!(f(Some("~/.claude")).as_deref(), Some("default"));
        // A renamed profile keeps its directory: the alias wins.
        assert_eq!(f(Some("/h/.mcc/profiles/work")).as_deref(), Some("job"));
        assert_eq!(f(Some("/h/.mcc/profiles/lab/")).as_deref(), Some("lab"));
        assert_eq!(f(Some("/elsewhere/x")), None);
        assert_eq!(f(Some("/h/.mcc/profiles/.hidden")), None);
        assert_eq!(f(Some("/")), None);
    }

    #[test]
    fn usage_record_keeps_the_two_windows() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-10-20T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let status = json!({
            "model": {"id": "x"},
            "rate_limits": {
                "five_hour": {"used_percentage": 23.5, "resets_at": 1792500000, "extra": 1},
                "seven_day": {"used_percentage": 41}
            }
        });
        let rec = usage_record("work", &status, now).unwrap();
        assert_eq!(
            rec,
            json!({
                "profile": "work",
                "updated_at": "2026-10-20T10:00:00Z",
                "five_hour": {"used_percentage": 23.5, "resets_at": 1792500000},
                "seven_day": {"used_percentage": 41, "resets_at": null}
            })
        );
        assert!(usage_record("w", &json!({"model": {}}), now).is_none());
        assert!(usage_record("w", &json!({"rate_limits": {}}), now).is_none());
        assert!(usage_record("w", &json!({"rate_limits": null}), now).is_none());
    }

    #[test]
    fn shim_detection() {
        assert!(is_shim("mcc statusline"));
        assert!(is_shim("/opt/homebrew/bin/mcc statusline --prefix"));
        assert!(is_shim("'/Users/me/my tools/mcc' statusline"));
        assert!(is_shim("  \"/x/mcc\"   statusline"));
        assert!(!is_shim("mcc statusline install"));
        assert!(!is_shim("~/.claude/statusline.sh"));
        assert!(!is_shim("bash -c 'mcc statusline'"));
        assert!(!is_shim("mccx statusline"));
        assert!(!is_shim(""));
        for (bin, prefix) in [("/usr/local/bin/mcc", false), ("/a b/it's/mcc", true)] {
            let cmd = shim_command(Path::new(bin), prefix);
            assert!(is_shim(&cmd), "{cmd}");
            assert_eq!(shell_words(&cmd)[0], bin);
            assert_eq!(cmd.ends_with("--prefix"), prefix);
        }
    }

    /// [`Ask`] with scripted answers, recording every prompt; asking past
    /// the script fails the test.
    struct Scripted(Vec<bool>, Vec<String>);

    impl Ask for Scripted {
        fn interactive(&self) -> bool {
            true
        }

        fn confirm(&mut self, prompt: &str) -> Result<bool> {
            self.1.push(prompt.to_string());
            assert!(!self.0.is_empty(), "asked once too often: {prompt}");
            Ok(self.0.remove(0))
        }
    }

    const BIN: &str = "/usr/local/bin/mcc";

    fn profile(dir: PathBuf) -> Profile {
        Profile {
            dir,
            mode: "fresh".into(),
            created_at: String::new(),
            wrapper: None,
            rc_file: None,
            last_sync: None,
            share_sessions: false,
            share_note_acknowledged_at: None,
            share_group: None,
            share_cross_org_allowed_at: None,
            label: None,
            color: None,
            account: None,
            settings: None,
            link: Vec::new(),
            auto_sync: None,
            auth: None,
            api_budget_usd: None,
        }
    }

    /// A temp home with the default profile and profile `work`, each with
    /// a statusLine of its own; and one config dir mcc doesn't register.
    fn home() -> (tempfile::TempDir, Paths, Config) {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path().to_path_buf());
        let mut cfg = Config::default();
        for (name, dir) in [
            (DEFAULT_PROFILE, paths.default_dir.clone()),
            ("work", paths.profile_dir("work")),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(copy::SETTINGS_FILE),
                json!({"statusLine": {"command": format!("echo {name}-own")}}).to_string(),
            )
            .unwrap();
            if name != DEFAULT_PROFILE {
                cfg.profiles.insert(name.into(), profile(dir));
            }
        }
        cfg.save(&paths.config_file).unwrap();
        (d, paths, cfg)
    }

    fn command_in(dir: &Path) -> String {
        read_settings(&dir.join(copy::SETTINGS_FILE)).unwrap()["statusLine"]["command"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// AC of #154: a declined offer is recorded and never asked again, and
    /// nothing is installed.
    #[test]
    fn a_declined_offer_is_not_asked_again() {
        let (_d, paths, mut cfg) = home();
        let mut ask = Scripted(vec![false], Vec::new());
        let answer = ask_offer(&paths, &cfg, &mut ask).unwrap();
        assert_eq!(answer, Some(false));
        assert_eq!(ask.1.len(), 1);
        assert!(
            ask.1[0].starts_with("Install the mcc statusline in default, work?"),
            "{:?}",
            ask.1
        );
        answer_offer(&paths, &mut cfg, false, Path::new(BIN)).unwrap();
        assert_eq!(command_in(&paths.default_dir), "echo default-own");
        assert_eq!(command_in(&paths.profile_dir("work")), "echo work-own");

        // Recorded in the file: a later run, with the config read afresh,
        // doesn't ask (Scripted fails the test if it does).
        let cfg = Config::load(&paths.config_file).unwrap();
        assert_eq!(cfg.statusline.all_profiles, Some(false));
        assert!(cfg.statusline.all_profiles_answered_at.is_some());
        let mut ask = Scripted(Vec::new(), Vec::new());
        assert_eq!(ask_offer(&paths, &cfg, &mut ask).unwrap(), None);
        let mut cfg = cfg;
        after_add(&paths, &mut cfg, "work", &mut ask, Path::new(BIN)).unwrap();
        assert!(ask.1.is_empty());
        assert_eq!(command_in(&paths.profile_dir("work")), "echo work-own");
    }

    /// A yes installs the shim in every profile, each keeping its own
    /// statusLine to chain, and is not asked again either.
    #[test]
    fn an_accepted_offer_installs_everywhere_once() {
        let (_d, paths, mut cfg) = home();
        let mut ask = Scripted(vec![true], Vec::new());
        let yes = ask_offer(&paths, &cfg, &mut ask).unwrap().unwrap();
        answer_offer(&paths, &mut cfg, yes, Path::new(BIN)).unwrap();
        let shim = shim_command(Path::new(BIN), false);
        for (name, dir) in [
            (DEFAULT_PROFILE, paths.default_dir.clone()),
            ("work", paths.profile_dir("work")),
        ] {
            assert_eq!(command_in(&dir), shim);
            let rec = read_record(&paths, name).unwrap();
            assert_eq!(
                rec.original,
                Some(json!({"command": format!("echo {name}-own")}))
            );
        }
        let cfg = Config::load(&paths.config_file).unwrap();
        assert_eq!(cfg.statusline.all_profiles, Some(true));
        let mut ask = Scripted(Vec::new(), Vec::new());
        assert_eq!(ask_offer(&paths, &cfg, &mut ask).unwrap(), None);
    }

    /// Nothing is asked, and nothing recorded, with no one to ask (no
    /// terminal, `--yes`); nor when the shim is everywhere already, or the
    /// only profile left without it is an API-key one.
    #[test]
    fn no_offer_without_someone_to_ask_or_anything_missing() {
        let (_d, paths, cfg) = home();
        let before = std::fs::read_to_string(&paths.config_file).unwrap();
        assert_eq!(
            ask_offer(&paths, &cfg, &mut crate::commands::sync::Unattended).unwrap(),
            None
        );
        let mut c = cfg.clone();
        after_add(
            &paths,
            &mut c,
            "work",
            &mut crate::commands::sync::Unattended,
            Path::new(BIN),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&paths.config_file).unwrap(), before);
        assert_eq!(command_in(&paths.default_dir), "echo default-own");

        let shim = shim_command(Path::new(BIN), true);
        for dir in [paths.default_dir.clone(), paths.profile_dir("work")] {
            install_into(&paths, "x", &dir.join(copy::SETTINGS_FILE), &shim).unwrap();
        }
        let mut cfg = cfg;
        let api = paths.profile_dir("api");
        std::fs::create_dir_all(&api).unwrap();
        std::fs::write(
            api.join(copy::SETTINGS_FILE),
            json!({"apiKeyHelper": "echo k"}).to_string(),
        )
        .unwrap();
        cfg.profiles.insert("api".into(), profile(api));
        assert!(missing(&paths, &cfg).is_empty());
        let mut ask = Scripted(Vec::new(), Vec::new());
        assert_eq!(ask_offer(&paths, &cfg, &mut ask).unwrap(), None);
    }

    /// After a yes, a profile added later gets the default's shim (its
    /// `--prefix` kept), wrapping the profile's own statusLine.
    #[test]
    fn after_add_with_a_yes_installs_in_the_new_profile() {
        let (_d, paths, mut cfg) = home();
        let shim = shim_command(Path::new(BIN), true);
        install_into(
            &paths,
            DEFAULT_PROFILE,
            &paths.default_dir.join(copy::SETTINGS_FILE),
            &shim,
        )
        .unwrap();
        cfg.statusline.all_profiles = Some(true);
        let mut ask = Scripted(Vec::new(), Vec::new());
        after_add(
            &paths,
            &mut cfg,
            "work",
            &mut ask,
            Path::new("/elsewhere/mcc"),
        )
        .unwrap();
        assert_eq!(command_in(&paths.profile_dir("work")), shim);
        assert_eq!(
            read_record(&paths, "work").unwrap().original,
            Some(json!({"command": "echo work-own"}))
        );
        // Again: already there, nothing changes.
        let text = std::fs::read_to_string(paths.profile_dir("work").join(copy::SETTINGS_FILE));
        after_add(&paths, &mut cfg, "work", &mut ask, Path::new(BIN)).unwrap();
        assert_eq!(
            std::fs::read_to_string(paths.profile_dir("work").join(copy::SETTINGS_FILE)).unwrap(),
            text.unwrap()
        );
        assert!(ask.1.is_empty());
    }

    #[test]
    fn prefix() {
        let work = segment("work", None, None);
        assert_eq!(work, "[work]");
        assert_eq!(
            with_prefix(&work, "Opus 5 | 12%\n"),
            "[work] Opus 5 | 12%\n"
        );
        assert_eq!(with_prefix(&work, "a\nb"), "[work] a\nb");
        assert_eq!(with_prefix(&work, ""), "[work]");
        assert_eq!(with_prefix(&work, " \n"), "[work]");
        assert_eq!(
            segment("work", Some("Acme (work)"), None),
            "[work · Acme (work)]"
        );
    }
}
