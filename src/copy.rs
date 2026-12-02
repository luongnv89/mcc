//! Whitelist-based, one-way copy of Claude Code setup from the default profile
//! into another profile. Used by `add --clone` and `sync`.
//!
//! Only setup is copied — never credentials, identity, history, or caches.
//! Absolute `~/.claude` paths in config files are rewritten to the target dir.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use indicatif::{ProgressBar, ProgressStyle};
use regex::Regex;
use serde_json::{Map, Value};
use walkdir::WalkDir;

use crate::config::{Config, SyncConfig};
use crate::error::CliError;
use crate::fsutil;
use crate::manifest::{self, Manifest};
use crate::paths::Paths;
use crate::settings_sync::{self, Category, Classifier, KeyBase, KeyState, SettingsView};

/// One whitelisted path inside a config dir.
#[derive(Debug, Clone)]
pub struct Item {
    pub group: String,
    pub rel: PathBuf,
    /// Rewrite `~/.claude` paths inside this file (config files only).
    pub rewrite: bool,
}

/// Built-in sync groups: (group, relative path, rewrite paths?).
const BUILTIN: &[(&str, &str, bool)] = &[
    ("settings", "settings.json", true),
    ("settings", "settings.local.json", true),
    ("claude-md", "CLAUDE.md", false),
    ("keybindings", "keybindings.json", true),
    ("statusline", "statusline.conf", true),
    ("agents", "agents", false),
    ("skills", "skills", false),
    ("commands", "commands", false),
    ("hooks", "hooks", false),
    ("output-styles", "output-styles", false),
    ("plugins", "plugins/installed_plugins.json", true),
    ("plugins", "plugins/known_marketplaces.json", true),
    ("plugins", "plugins/marketplaces", false),
    ("plugins", "plugins/cache", false),
];

/// Pseudo-group for MCP servers stored in `.claude.json`.
pub const MCP_GROUP: &str = "mcp";

/// Folder inside a profile where `mcc sync` backs up what it overwrites or
/// removes. Never part of the sync set.
pub const BACKUP_DIR: &str = ".mcc-backup";

/// The settings file a profile's overlay is merged onto.
pub const SETTINGS_FILE: &str = "settings.json";

/// The local settings file: synced as a whole file, but like
/// `settings.json` never with the default's account-bound keys, and
/// keeping the profile's own ([`desired_bytes`]).
pub const LOCAL_SETTINGS_FILE: &str = "settings.local.json";

/// A profile's own settings overlay file, inside the profile dir. Never part
/// of the sync set.
pub const OVERLAY_FILE: &str = "settings.mcc.json";

/// A profile's settings overlay: `table` (`[profiles.<alias>.settings]` in
/// `~/.mcc/config.toml`) with `<dir>/settings.mcc.json` deep-merged on top,
/// so the file wins where both set a key. `None` when neither sets anything,
/// in which case `settings.json` is copied byte for byte as before.
pub fn settings_overlay(
    table: Option<&toml::Table>,
    dir: &Path,
) -> Result<Option<Map<String, Value>>> {
    let mut overlay = Map::new();
    if let Some(t) = table {
        let Value::Object(m) = toml_to_json(&toml::Value::Table(t.clone())) else {
            unreachable!("a table converts to an object");
        };
        overlay = m;
    }
    let file = dir.join(OVERLAY_FILE);
    match read_json(&file)? {
        None => {}
        Some(Value::Object(m)) => {
            // Merged as is: a `null` in the file must still reach (and
            // remove) the default's key, so it is kept, not applied here.
            for (k, v) in m {
                match (overlay.get_mut(&k), v) {
                    (Some(Value::Object(old)), Value::Object(new)) => merge_overlays(old, new),
                    (_, v) => {
                        overlay.insert(k, v);
                    }
                }
            }
        }
        Some(_) => {
            return Err(CliError::input(format!(
                "{} must hold a JSON object, like settings.json",
                file.display()
            ))
            .hint("e.g. {\"model\": \"opus\"}; or remove the file")
            .into());
        }
    }
    Ok((!overlay.is_empty()).then_some(overlay))
}

/// Merge overlay `new` into overlay `old`: like [`deep_merge`], except a
/// `null` is kept (it still has to remove the key from the default's
/// settings).
fn merge_overlays(old: &mut Map<String, Value>, new: Map<String, Value>) {
    for (k, v) in new {
        match (old.get_mut(&k), v) {
            (Some(Value::Object(o)), Value::Object(n)) => merge_overlays(o, n),
            (_, v) => {
                old.insert(k, v);
            }
        }
    }
}

/// Deep-merge `overlay` onto `base`: objects merge key by key, recursively;
/// a `null` removes the key; anything else (a string, number, bool or
/// array) replaces the base's value whole. Arrays are not concatenated, so
/// an overlay `permissions.allow` is the profile's whole list.
pub fn deep_merge(base: &mut Map<String, Value>, overlay: &Map<String, Value>) {
    for (k, v) in overlay {
        match (base.get_mut(k), v) {
            (_, Value::Null) => {
                base.remove(k);
            }
            (Some(Value::Object(b)), Value::Object(o)) => deep_merge(b, o),
            (_, Value::Object(o)) => {
                // A new object: merged onto nothing, so its nulls are dropped.
                let mut fresh = Map::new();
                deep_merge(&mut fresh, o);
                base.insert(k.clone(), Value::Object(fresh));
            }
            (_, v) => {
                base.insert(k.clone(), v.clone());
            }
        }
    }
}

/// A TOML value as JSON; datetimes become their RFC 3339 text.
fn toml_to_json(v: &toml::Value) -> Value {
    match v {
        toml::Value::String(s) => Value::String(s.clone()),
        toml::Value::Integer(i) => Value::from(*i),
        toml::Value::Float(f) => {
            serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number)
        }
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Datetime(d) => Value::String(d.to_string()),
        toml::Value::Array(a) => Value::Array(a.iter().map(toml_to_json).collect()),
        toml::Value::Table(t) => Value::Object(
            t.iter()
                .map(|(k, v)| (k.clone(), toml_to_json(v)))
                .collect(),
        ),
    }
}

/// The default's `settings.json` (already path-rewritten) with `overlay`
/// merged on, as pretty JSON.
fn overlaid(bytes: &[u8], overlay: &Map<String, Value>, src: &Path) -> Result<Vec<u8>> {
    let mut base = match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(m)) => m,
        Ok(_) => {
            return Err(CliError::input(format!(
                "{} is not a JSON object, so the profile's settings overlay can't be merged onto it",
                src.display()
            ))
            .hint("fix the default's settings.json, or remove the profile's overlay")
            .into());
        }
        Err(e) => {
            return Err(CliError::input(format!(
                "{} is not valid JSON ({e}), so the profile's settings overlay can't be merged onto it",
                src.display()
            ))
            .hint("fix the default's settings.json, or remove the profile's overlay")
            .into());
        }
    };
    deep_merge(&mut base, overlay);
    let mut out = serde_json::to_vec_pretty(&Value::Object(base))?;
    out.push(b'\n');
    Ok(out)
}

pub fn group_names() -> Vec<&'static str> {
    let mut v: Vec<&str> = BUILTIN.iter().map(|b| b.0).collect();
    v.dedup();
    v.push(MCP_GROUP);
    v
}

/// The sync items that can be linked instead of copied (`mcc link`): the
/// read-mostly ones, which are used as they are and never rewritten.
/// Settings are merged (paths rewritten, overlays applied), so they are not.
pub const LINKABLE: &[&str] = &["claude-md", "agents", "skills", "commands", "output-styles"];

/// The path of a built-in sync group that is a single path (every
/// [`LINKABLE`] group is), relative to the config dir.
pub fn group_path(group: &str) -> Option<PathBuf> {
    let mut paths = BUILTIN.iter().filter(|(g, _, _)| *g == group);
    match (paths.next(), paths.next()) {
        (Some((_, p, _)), None) => Some(PathBuf::from(p)),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct Spec {
    pub items: Vec<Item>,
    pub mcp: bool,
}

impl Spec {
    /// This spec without the items of `groups` (a profile's linked items,
    /// which sync never compares, writes or prunes).
    pub fn without(&self, groups: &[String]) -> Spec {
        Spec {
            items: self
                .items
                .iter()
                .filter(|i| !groups.contains(&i.group))
                .cloned()
                .collect(),
            mcp: self.mcp,
        }
    }
}

/// Resolve which items to copy from `--only` and the config's include/exclude.
pub fn spec(only: Option<&[String]>, cfg: &SyncConfig) -> Result<Spec> {
    let known = group_names();
    for g in only.unwrap_or_default().iter().chain(cfg.exclude.iter()) {
        if !known.contains(&g.as_str()) {
            return Err(CliError::usage(format!("unknown sync item \"{g}\""))
                .hint(format!("valid items: {}", known.join(", ")))
                .into());
        }
    }
    let wanted = |g: &str| {
        only.is_none_or(|o| o.iter().any(|x| x == g)) && !cfg.exclude.iter().any(|x| x == g)
    };
    let mut items: Vec<Item> = BUILTIN
        .iter()
        .filter(|(g, _, _)| wanted(g))
        .map(|(g, p, rw)| Item {
            group: g.to_string(),
            rel: PathBuf::from(p),
            rewrite: *rw,
        })
        .collect();
    if only.is_none() {
        for extra in &cfg.extra {
            let rel = PathBuf::from(extra);
            // None for "" or ".", which name the config dir itself.
            let first = rel.components().find_map(|c| match c {
                std::path::Component::Normal(name) => Some(name),
                _ => None,
            });
            if rel.is_absolute()
                || first.is_none()
                || rel
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err(CliError::input(format!(
                    "sync.extra entry \"{extra}\" must be a relative path inside the config dir"
                ))
                .hint("edit [sync] extra in ~/.mcc/config.toml, e.g. extra = [\"rules\"]")
                .into());
            }
            // Syncing the backups would prune or overwrite them.
            if first.is_some_and(|name| name.eq_ignore_ascii_case(BACKUP_DIR)) {
                return Err(CliError::input(format!(
                    "sync.extra entry \"{extra}\" points into {BACKUP_DIR}, where sync keeps its backups"
                ))
                .hint("edit [sync] extra in ~/.mcc/config.toml, e.g. extra = [\"rules\"]")
                .into());
            }
            // The sync manifest records this profile's own sync state.
            if first.is_some_and(|name| name.eq_ignore_ascii_case(manifest::FILE)) {
                return Err(CliError::input(format!(
                    "sync.extra entry \"{extra}\" is {}, where sync records what it wrote",
                    manifest::FILE
                ))
                .hint("edit [sync] extra in ~/.mcc/config.toml, e.g. extra = [\"rules\"]")
                .into());
            }
            // The overlay is the profile's own; syncing it would replace it.
            if first.is_some_and(|name| name.eq_ignore_ascii_case(OVERLAY_FILE)) {
                return Err(CliError::input(format!(
                    "sync.extra entry \"{extra}\" is {OVERLAY_FILE}, the profile's own settings overlay"
                ))
                .hint("edit [sync] extra in ~/.mcc/config.toml, e.g. extra = [\"rules\"]")
                .into());
            }
            items.push(Item {
                group: "extra".into(),
                rel,
                rewrite: false,
            });
        }
    }
    Ok(Spec {
        items,
        mcp: wanted(MCP_GROUP),
    })
}

/// Rewrites default-profile paths to a target profile dir. Only paths that the
/// profile actually receives (whitelisted items) are rewritten; anything else,
/// e.g. `~/.claude/statusline/x.sh`, keeps pointing at the default profile.
pub struct Rewriter {
    re: Regex,
    copied: Vec<String>,
    abs_to: String,
    home_rel_to: Option<String>,
    /// The source dir relative to home (`.claude` for the default), so
    /// [`Rewriter::unapply`] can map `~` paths back.
    home_rel_from: Option<String>,
    from_dir: PathBuf,
    from_dir_real: PathBuf,
    to_dir: PathBuf,
    /// The profile's settings overlay, merged onto the default's
    /// `settings.json` after paths are rewritten (see [`settings_overlay`]).
    overlay: Option<Map<String, Value>>,
    /// Maps the profile's paths back to the default's (see [`Rewriter::to_default`]).
    back: Regex,
    /// Sorts `settings.json` keys: account-bound ones are never copied.
    classifier: Classifier,
    /// The flat `settings.json` keys the source profile's own overlay sets
    /// in a pair sync ([`Rewriter::between`]): its own, so they never
    /// reach the other profile, which keeps its values. Empty from the
    /// default.
    source_own: BTreeSet<String>,
    /// The source profile's overlay replaces `env` whole: every
    /// `env.NAME` is its own.
    source_own_env: bool,
}

impl Rewriter {
    pub fn new(paths: &Paths, to_dir: &Path, sync_cfg: &SyncConfig) -> Self {
        let copied = spec(None, sync_cfg)
            .map(|s| {
                s.items
                    .iter()
                    .map(|i| i.rel.to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();
        let home = regex::escape(&paths.home.to_string_lossy());
        let re = Regex::new(&format!(
            r#"(?P<p>{home}|~|\$HOME|\$\{{HOME\}})/\.claude(?P<b>$|[/"'\s),;:\]}}])"#
        ))
        .expect("static regex");
        let home_rel_to = to_dir
            .strip_prefix(&paths.home)
            .ok()
            .map(|r| r.to_string_lossy().to_string());
        let abs_to = regex::escape(&to_dir.to_string_lossy());
        let rel_to = match &home_rel_to {
            Some(rel) => format!(r"|(?P<p>~|\$HOME|\$\{{HOME\}})/{}", regex::escape(rel)),
            None => String::new(),
        };
        let back = Regex::new(&format!(r#"(?:{abs_to}{rel_to})(?P<b>$|[/"'\s),;:\]}}])"#))
            .expect("static regex");
        Self {
            re,
            copied,
            abs_to: to_dir.to_string_lossy().to_string(),
            home_rel_to,
            home_rel_from: Some(".claude".into()),
            from_dir: paths.default_dir.clone(),
            from_dir_real: std::fs::canonicalize(&paths.default_dir)
                .unwrap_or_else(|_| paths.default_dir.clone()),
            to_dir: to_dir.to_path_buf(),
            overlay: None,
            back,
            classifier: Classifier::new(sync_cfg),
            source_own: BTreeSet::new(),
            source_own_env: false,
        }
    }

    /// The rewriter for a pair sync (`mcc sync ALIAS --with PEER`, #141)
    /// from the profile at `from_dir` to the profile at `to_dir`, both
    /// registered profiles (never the default): `from_dir`'s paths (absolute,
    /// or from `~`/`$HOME`) pointing at what is synced become `to_dir`'s,
    /// so content that differs only in its profile's path is the same.
    /// `to_dir`'s overlay is applied as [`Rewriter::for_profile`] does, and
    /// the keys `from_dir`'s overlay sets are left as `to_dir` has them
    /// ([`Rewriter::source_owns`]). Fails when either overlay is invalid.
    pub fn between(paths: &Paths, cfg: &Config, from_dir: &Path, to_dir: &Path) -> Result<Self> {
        let mut rw = Self::for_profile(paths, cfg, to_dir)?;
        let from = cfg.profiles.values().find(|p| p.dir == from_dir);
        if from.is_some_and(crate::plugins::shared) {
            rw = rw.sharing_plugins();
        }
        let home_rel_from = from_dir
            .strip_prefix(&paths.home)
            .ok()
            .map(|r| r.to_string_lossy().to_string());
        let rel_from = match &home_rel_from {
            Some(rel) => format!(r"|(?P<p>~|\$HOME|\$\{{HOME\}})/{}", regex::escape(rel)),
            None => String::new(),
        };
        rw.re = Regex::new(&format!(
            r#"(?:{}{rel_from})(?P<b>$|[/"'\s),;:\]}}])"#,
            regex::escape(&from_dir.to_string_lossy())
        ))
        .expect("escaped regex");
        rw.home_rel_from = home_rel_from;
        rw.from_dir = from_dir.to_path_buf();
        rw.from_dir_real =
            std::fs::canonicalize(from_dir).unwrap_or_else(|_| from_dir.to_path_buf());
        if let Some(own) = settings_overlay(from.and_then(|p| p.settings.as_ref()), from_dir)? {
            for (k, v) in own {
                match (k.as_str(), v) {
                    ("env", Value::Object(vars)) => rw.source_own.extend(
                        vars.keys()
                            .map(|n| format!("{}{n}", settings_sync::ENV_PREFIX)),
                    ),
                    ("env", _) => rw.source_own_env = true,
                    _ => {
                        rw.source_own.insert(k);
                    }
                }
            }
        }
        Ok(rw)
    }

    /// Whether the flat settings key `key` is the source profile's own in a
    /// pair sync: set by its overlay, so never copied ([`Rewriter::between`]).
    fn source_owns(&self, key: &str) -> bool {
        self.source_own.contains(key)
            || (self.source_own_env && (key == "env" || key.starts_with(settings_sync::ENV_PREFIX)))
    }

    /// The default's settings object `obj` as it may reach this profile:
    /// without the keys [`Classifier::shared`] leaves out (account-bound),
    /// everything else as it is, in its order. The `bool` says whether any
    /// key was left out.
    fn shared_settings(&self, obj: Map<String, Value>) -> (Map<String, Value>, bool) {
        let flat = settings_sync::flatten(&obj);
        let shared = self.classifier.shared(flat.clone()).into_map();
        let mut kept = obj;
        let mut dropped = false;
        for k in flat.keys().filter(|k| !shared.contains_key(*k)) {
            settings_sync::set_flat(&mut kept, k, None);
            dropped = true;
        }
        (kept, dropped)
    }

    /// How this profile's `settings.json` keys are sorted.
    pub fn classifier(&self) -> &Classifier {
        &self.classifier
    }

    /// The rewriter for the profile at `to_dir`, with its settings overlay
    /// (`[profiles.<alias>.settings]` of the profile registered with that
    /// dir, then `<to_dir>/settings.mcc.json`). Fails when the overlay is
    /// invalid, so nothing is written from a half-read overlay.
    pub fn for_profile(paths: &Paths, cfg: &Config, to_dir: &Path) -> Result<Self> {
        let profile = cfg.profiles.values().find(|p| p.dir == to_dir);
        let table = profile.and_then(|p| p.settings.as_ref());
        let overlay = settings_overlay(table, to_dir)?;
        let rw = Self {
            overlay,
            ..Self::new(paths, to_dir, &cfg.sync)
        };
        Ok(if profile.is_some_and(crate::plugins::shared) {
            rw.sharing_plugins()
        } else {
            rw
        })
    }

    /// This rewriter for a profile that shares the default's plugins: it has
    /// no `plugins/` of its own, so `~/.claude/plugins/…` paths keep pointing
    /// at the default's.
    pub fn sharing_plugins(mut self) -> Self {
        self.copied
            .retain(|rel| !Path::new(rel).starts_with(crate::plugins::DIR));
        self
    }

    /// Whether the profile's overlay sets the flat settings key `key`.
    fn overlay_sets(&self, key: &str) -> bool {
        let Some(overlay) = &self.overlay else {
            return false;
        };
        match key.strip_prefix(settings_sync::ENV_PREFIX) {
            Some(name) => match overlay.get("env") {
                Some(Value::Object(vars)) => vars.contains_key(name),
                Some(_) => true,
                None => false,
            },
            None => overlay.contains_key(key),
        }
    }

    /// Whether the profile has a settings overlay.
    pub fn has_overlay(&self) -> bool {
        self.overlay.is_some()
    }

    /// Whether `src` is the default's `settings.json` (a file, or a symlink
    /// to one, which is then written as a file) and this profile has an
    /// overlay for it.
    pub fn overlays(&self, src: &Path) -> bool {
        self.overlay.is_some() && self.settings_file(src)
    }

    /// Whether `src` is the default's `settings.json`, a file or a symlink
    /// to one: always written as a file, without the default's
    /// account-bound keys ([`desired_bytes`]).
    fn settings_file(&self, src: &Path) -> bool {
        src == self.from_dir.join(SETTINGS_FILE) && src.is_file()
    }

    /// Whether `src` is the default's `settings.json` or
    /// `settings.local.json`, a file or a symlink to one: written as a
    /// file, never with the default's account-bound keys.
    pub fn settings_like(&self, src: &Path) -> bool {
        (self.settings_file(src) || self.local_settings_file(src)) && src.is_file()
    }

    /// Whether `src` is the default's `settings.local.json`.
    fn local_settings_file(&self, src: &Path) -> bool {
        src == self.from_dir.join(LOCAL_SETTINGS_FILE)
    }

    /// The account-bound keys of this profile's own `settings.json` or
    /// `settings.local.json` (flattened), kept when the default's is copied
    /// over it whole-file. None when it is missing, not a JSON object, or
    /// the default's own file (a symlink to it, as an older mcc left it):
    /// what is read through it is the default's.
    fn own_account_keys(&self, src: &Path) -> Map<String, Value> {
        let Some(name) = src.file_name() else {
            return Map::new();
        };
        let dst = self.to_dir.join(name);
        if same_file(&dst, src) {
            return Map::new();
        }
        match std::fs::read(&dst)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        {
            Some(Value::Object(m)) => settings_sync::flatten(&m)
                .into_iter()
                .filter(|(k, _)| self.classifier.is_account_bound(k))
                .collect(),
            _ => Map::new(),
        }
    }

    pub fn apply(&self, text: &str) -> String {
        self.re
            .replace_all(text, |c: &regex::Captures| {
                let whole = c.get(0).expect("match");
                if &c["b"] == "/" {
                    // `~/.claude/<rest>`: only rewrite when <rest> is copied.
                    let rest: String = text[whole.end()..]
                        .chars()
                        .take_while(|ch| {
                            !matches!(ch, '"' | '\'' | ')' | ',' | ';' | ':' | ']' | '}')
                                && !ch.is_whitespace()
                        })
                        .collect();
                    let copied = self.copied.iter().any(|rel| {
                        rest == *rel
                            || rest
                                .strip_prefix(rel.as_str())
                                .is_some_and(|r| r.starts_with('/'))
                    });
                    if !copied {
                        return whole.as_str().to_string();
                    }
                }
                // A pair's absolute source path has no `p`.
                let target = match (&self.home_rel_to, c.name("p").map(|p| p.as_str())) {
                    (Some(rel), Some(p @ ("~" | "$HOME" | "${HOME}"))) => format!("{p}/{rel}"),
                    _ => self.abs_to.clone(),
                };
                format!("{target}{}", &c["b"])
            })
            .into_owned()
    }

    /// [`Rewriter::apply`] undone: the profile's paths in `text` pointing
    /// at what it receives from the default, back to the default's.
    fn unapply(&self, text: &str) -> String {
        self.back
            .replace_all(text, |c: &regex::Captures| {
                let whole = c.get(0).expect("match");
                if &c["b"] == "/" {
                    let rest: String = text[whole.end()..]
                        .chars()
                        .take_while(|ch| {
                            !matches!(ch, '"' | '\'' | ')' | ',' | ';' | ':' | ']' | '}')
                                && !ch.is_whitespace()
                        })
                        .collect();
                    let copied = self.copied.iter().any(|rel| {
                        rest == *rel
                            || rest
                                .strip_prefix(rel.as_str())
                                .is_some_and(|r| r.starts_with('/'))
                    });
                    if !copied {
                        return whole.as_str().to_string();
                    }
                }
                let from = match (c.name("p"), &self.home_rel_from) {
                    (Some(p), Some(rel)) => format!("{}/{rel}", p.as_str()),
                    _ => self.from_dir.to_string_lossy().to_string(),
                };
                format!("{from}{}", &c["b"])
            })
            .into_owned()
    }

    /// The profile's `settings.json` value `v` as the default would hold
    /// it: its paths mapped back to the default's. `None` when that can't
    /// be done exactly (rewriting the result for the profile again would
    /// not give `v`).
    pub fn to_default(&self, v: &Value) -> Option<Value> {
        let text = serde_json::to_string(v).ok()?;
        let back = self.unapply(&text);
        let out = serde_json::from_str(&back).ok()?;
        (self.apply(&back) == text).then_some(out)
    }

    /// Where a copy of the symlink `link` (pointing at `target`) should point.
    /// Relative targets are resolved from the link's real location, since the
    /// copy lives at a different depth (`../../.agents/skills/x` would break).
    /// Targets inside the default dir are mapped into the profile.
    fn link_target(&self, link: &Path, target: &Path) -> PathBuf {
        let resolved = if target.is_absolute() {
            target.to_path_buf()
        } else {
            let parent = link.parent().unwrap_or(Path::new("/"));
            let base = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
            normalize(&base.join(target))
        };
        for from in [&self.from_dir, &self.from_dir_real] {
            if let Ok(rest) = resolved.strip_prefix(from) {
                return self.to_dir.join(rest);
            }
        }
        resolved
    }
}

/// Lexically resolve `.` and `..` (the target may not exist, so no canonicalize).
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Add,
    Update,
    Remove,
    /// Exists only in the target; kept because `--prune` was not given.
    Extra,
    /// Edited in the profile since mcc last wrote it (or deleted there), while
    /// the default still has what mcc wrote: kept as it is.
    LocalEdit,
    /// Changed in the default *and* edited in the profile since mcc last
    /// wrote it: kept as it is (`--force` overwrites it instead).
    Conflict,
}

impl Action {
    /// Kept as it is in the profile: nothing is written for it.
    pub fn kept(self) -> bool {
        matches!(self, Action::Extra | Action::LocalEdit | Action::Conflict)
    }
}

#[derive(Debug, Clone)]
pub struct Change {
    pub action: Action,
    pub rel: PathBuf,
    pub group: String,
    pub(crate) rewrite: bool,
    /// A directory (its contents are listed as their own changes).
    pub dir: bool,
    /// A conflict that `--force` overwrites (`action` is `Add` or `Update`).
    pub forced: bool,
}

#[derive(Debug, Default)]
pub struct McpChange {
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub removed: Vec<String>,
    /// Servers edited (or removed) in the profile only; kept.
    pub local: Vec<String>,
    /// Servers changed on both sides; kept unless `--force`.
    pub conflicts: Vec<String>,
    /// Conflicts that `--force` overwrites (also in `added`/`updated`).
    pub forced: Vec<String>,
    merged: Option<Value>,
    /// Hash of every default server, as the profile receives it.
    hashes: BTreeMap<String, String>,
}

impl McpChange {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.updated.is_empty() && self.removed.is_empty()
    }
}

/// What three-way sync compares against (see [`plan_with`]).
#[derive(Debug, Default, Clone, Copy)]
pub struct Base<'a> {
    /// What mcc last wrote into the profile; `None` compares two-way only.
    pub manifest: Option<&'a Manifest>,
    /// Overwrite conflicts instead of keeping them.
    pub force: bool,
    /// Whether a shared secret new or changed in the default's
    /// `settings.json` is written into the profile.
    pub secrets: Secrets<'a>,
}

/// How a shared secret ([`Category::SharedSecret`]) new or changed in the
/// default's `settings.json` reaches a profile's, key by key (#129).
#[derive(Debug, Default, Clone, Copy)]
pub enum Secrets<'a> {
    /// Held ([`SettingsChange::held`]): never written; `mcc sync` asks
    /// about each, auto sync leaves them to it.
    #[default]
    Held,
    /// Held, except the keys in this set, which the user agreed to.
    HeldExcept(&'a BTreeSet<String>),
    /// Copied as any key is: items `mcc link` copies back from the
    /// default when a profile stops linking them.
    Copied,
}

impl Secrets<'_> {
    /// Whether the shared secret `key` is held.
    fn holds(&self, key: &str) -> bool {
        match self {
            Secrets::Held => true,
            Secrets::HeldExcept(approved) => !approved.contains(key),
            Secrets::Copied => false,
        }
    }
}

/// How a profile compares with the default, in counts of files, symlinks
/// and MCP servers (directories are not counted).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Status {
    /// Paths and servers the next sync would add, update or remove.
    pub behind: usize,
    /// Profile edits a sync keeps.
    pub local_edits: usize,
    /// Changed on both sides; a sync keeps them unless `--force`.
    pub conflicts: usize,
}

/// How a profile's `settings.json` compares with the default's, key by
/// key (see `settings_sync`): keys only, never their values.
#[derive(Debug, Default)]
pub struct SettingsChange {
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub removed: Vec<String>,
    /// Keys changed (or removed) in the profile only; kept.
    pub local: Vec<String>,
    /// Keys changed on both sides; kept unless `--force`.
    pub conflicts: Vec<String>,
    /// Conflicts that `--force` overwrites (also in added/updated/removed).
    pub forced: Vec<String>,
    /// Shared secrets new or changed in the default, not written: held
    /// until the user agrees ([`Secrets`]). Their record is left as it is,
    /// so they are held again next time; a held forced conflict is also
    /// in `conflicts`.
    pub held: Vec<String>,
    /// What to write to the profile's `settings.json`; `None` when it
    /// already has it.
    merged: Option<Vec<u8>>,
    /// The category of each key taken from (or held by) the default, the
    /// overlay's left out: for sync's report.
    pub categories: BTreeMap<String, Category>,
    /// Hash of every key of the profile's settings once synced.
    hashes: BTreeMap<String, String>,
    /// The base to record for a kept key the previous record has none for.
    kept_base: BTreeMap<String, String>,
    /// Hash of the whole file once synced (as [`Manifest::files`] has it).
    file_hash: String,
    /// The default's side, as the profile receives it, with the profile's
    /// own account-bound keys (so they never show as a difference), and
    /// the profile's side; flattened. For `mcc diff`.
    pub want: Map<String, Value>,
    pub have: Map<String, Value>,
}

impl SettingsChange {
    /// Nothing to add, update or remove.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.updated.is_empty() && self.removed.is_empty()
    }

    /// The profile differs in some key sync deals with.
    pub fn differs(&self) -> bool {
        !self.is_empty()
            || !self.local.is_empty()
            || !self.conflicts.is_empty()
            || !self.held.is_empty()
    }
}

#[derive(Debug, Default)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub unchanged: usize,
    pub mcp: Option<McpChange>,
    /// `settings.json` key by key; `None` when it is synced as a whole
    /// file (it isn't a JSON object on one side, or isn't synced).
    pub settings: Option<SettingsChange>,
    /// The default's settings files left out because they aren't a JSON
    /// object (a trailing comma left mid-edit, say): never copied, as
    /// their account-bound keys can't be told apart; the profile's are
    /// left as they are, and so is their record.
    pub unreadable: Vec<PathBuf>,
    /// Shared secrets a settings file copied whole (`settings.local.json`,
    /// or `settings.json` when the profile's isn't a JSON object) sets that
    /// the profile's lacks or has differently, held ([`Secrets`]): left out
    /// of what is written (the profile's own value kept), so held again
    /// next time. Only when the file is written or already as the default
    /// gives it.
    file_held: Vec<Held>,
    /// What to write for a path instead of copying it: a settings file
    /// copied whole, with its held shared secrets left out.
    prepared: BTreeMap<PathBuf, Vec<u8>>,
    /// Hash of every default file or symlink in the sync set, as the profile
    /// receives it (what a sync writes, or finds already there).
    hashes: BTreeMap<PathBuf, String>,
    /// The manifest items this plan covers (see [`Manifest::items`]).
    items: Vec<String>,
}

/// A shared secret the default sets that a plan holds ([`Secrets`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    /// What the user's answer is kept by ([`Secrets::HeldExcept`],
    /// `declined_secrets`): the key, prefixed with [`LOCAL_PREFIX`] for
    /// `settings.local.json`.
    pub id: String,
    /// The key, as `settings_sync` flattens it (`env.NAME`).
    pub key: String,
    /// The settings file it is in.
    pub file: &'static str,
    /// The mark a decline is recorded by
    /// ([`settings_sync::declined_from_default`]).
    pub mark: String,
}

impl Held {
    /// How it is named to the user: `env.NAME`, or `env.NAME in
    /// settings.local.json`.
    pub fn label(&self) -> String {
        if self.file == SETTINGS_FILE {
            self.key.clone()
        } else {
            format!("{} in {}", self.key, self.file)
        }
    }
}

/// The prefix of a [`Held::id`] of `settings.local.json`.
pub const LOCAL_PREFIX: &str = "settings.local.json:";

impl Plan {
    /// Every shared secret this plan holds: `settings.json`'s, then
    /// `settings.local.json`'s.
    pub fn held(&self) -> Vec<Held> {
        let mut out: Vec<Held> = self
            .settings
            .iter()
            .flat_map(|s| {
                s.held.iter().map(|k| Held {
                    id: k.clone(),
                    key: k.clone(),
                    file: SETTINGS_FILE,
                    mark: settings_sync::declined_from_default(s.want.get(k)),
                })
            })
            .collect();
        out.extend(self.file_held.iter().cloned());
        out
    }

    pub fn count(&self, a: Action) -> usize {
        self.changes.iter().filter(|c| c.action == a).count()
    }

    pub fn actionable(&self) -> usize {
        self.changes.iter().filter(|c| !c.action.kept()).count()
            + self.mcp.as_ref().map_or(0, |m| usize::from(!m.is_empty()))
    }

    /// The summary `mcc list` and `mcc diff` show.
    /// With per-key settings, `settings.json` counts its keys, not itself.
    pub fn status(&self) -> Status {
        let per_key = self.settings.is_some();
        let files = |f: &dyn Fn(Action) -> bool| {
            self.changes
                .iter()
                .filter(|c| {
                    !c.dir && f(c.action) && !(per_key && c.rel == Path::new(SETTINGS_FILE))
                })
                .count()
        };
        let mcp = self.mcp.as_ref();
        let s = self.settings.as_ref();
        Status {
            behind: files(&|a| matches!(a, Action::Add | Action::Update | Action::Remove))
                + mcp.map_or(0, |m| m.added.len() + m.updated.len() + m.removed.len())
                + s.map_or(0, |s| s.added.len() + s.updated.len() + s.removed.len()),
            local_edits: files(&|a| a == Action::LocalEdit)
                + mcp.map_or(0, |m| m.local.len())
                + s.map_or(0, |s| s.local.len()),
            conflicts: files(&|a| a == Action::Conflict)
                + mcp.map_or(0, |m| m.conflicts.len())
                + s.map_or(0, |s| s.conflicts.len()),
        }
    }

    /// Changes per group: (group, add, update, remove, extra, local, conflict).
    #[allow(clippy::type_complexity)]
    pub fn by_group(&self) -> Vec<(String, usize, usize, usize, usize, usize, usize)> {
        let mut groups: Vec<String> = Vec::new();
        for c in &self.changes {
            if !groups.contains(&c.group) {
                groups.push(c.group.clone());
            }
        }
        groups
            .into_iter()
            .map(|g| {
                let n = |a| {
                    self.changes
                        .iter()
                        .filter(|c| c.group == g && c.action == a)
                        .count()
                };
                (
                    g.clone(),
                    n(Action::Add),
                    n(Action::Update),
                    n(Action::Remove),
                    n(Action::Extra),
                    n(Action::LocalEdit),
                    n(Action::Conflict),
                )
            })
            .collect()
    }

    /// The manifest to record once this plan is applied: `previous` (if any)
    /// with every path and server the profile now has as the default does,
    /// and without what was removed. Kept local edits and conflicts keep
    /// their previous entry, so the next sync classifies them the same way.
    pub fn manifest(&self, previous: Option<&Manifest>) -> Manifest {
        let mut m = previous.cloned().unwrap_or_default();
        m.items.extend(self.items.iter().cloned());
        for c in &self.changes {
            if c.action == Action::Remove {
                m.files.retain(|k, _| !Path::new(k).starts_with(&c.rel));
            }
        }
        let kept: Vec<&PathBuf> = self
            .changes
            .iter()
            .filter(|c| c.action.kept())
            .map(|c| &c.rel)
            .collect();
        for (rel, h) in &self.hashes {
            if !kept.iter().any(|k| rel.starts_with(k)) {
                m.files.insert(manifest::key(rel), h.clone());
            }
        }
        if let Some(mcp) = &self.mcp {
            for k in &mcp.removed {
                m.mcp.remove(k);
            }
            for (k, h) in &mcp.hashes {
                if !mcp.local.contains(k) && !mcp.conflicts.contains(k) {
                    m.mcp.insert(k.clone(), h.clone());
                }
            }
        }
        if let Some(s) = &self.settings {
            let mut next: BTreeMap<String, String> = s
                .hashes
                .iter()
                .filter(|(k, _)| !s.local.contains(k) && !s.conflicts.contains(k))
                .map(|(k, h)| (k.clone(), h.clone()))
                .collect();
            for k in s.local.iter().chain(&s.conflicts) {
                if let Some(h) = m.settings.get(k).or_else(|| s.kept_base.get(k)) {
                    next.insert(k.clone(), h.clone());
                }
            }
            m.settings = next;
        }
        m
    }

    /// How many paths [`apply`] would delete from `dst_dir` (MCP servers not
    /// counted): every removal, every file or symlink of the profile the
    /// default's directory replaces, and every file or non-dir symlink
    /// standing where a copied path needs its parent dir (see
    /// `blocks_parent`).
    pub fn deletes(&self, dst_dir: &Path) -> usize {
        let mut deleted: BTreeSet<&Path> = BTreeSet::new();
        for c in &self.changes {
            if c.action == Action::Remove || (c.action == Action::Update && c.dir) {
                deleted.insert(&c.rel);
            }
            if matches!(c.action, Action::Add | Action::Update)
                && let Some(parent) = c.rel.parent()
                && !parent.as_os_str().is_empty()
                && blocks_parent(&dst_dir.join(parent))
            {
                deleted.insert(parent);
            }
        }
        deleted.len()
    }

    /// Paths, relative to `dst_dir`, that [`apply`] will overwrite or delete
    /// and that exist now: every update or removal, a file standing where a
    /// copied path needs its parent dir (see `blocks_parent`), and
    /// `.claude.json` when its MCP servers change. Paths only added are never
    /// listed: they are missing, or sit below a listed path (e.g. a symlinked
    /// dir that is replaced), and must not be read through it.
    pub fn backup_paths(&self, dst_dir: &Path) -> Vec<PathBuf> {
        let mut rels = Vec::new();
        for c in &self.changes {
            if matches!(c.action, Action::Update | Action::Remove) {
                rels.push(c.rel.clone());
            }
            if matches!(c.action, Action::Add | Action::Update)
                && let Some(parent) = c.rel.parent()
                && !parent.as_os_str().is_empty()
                && blocks_parent(&dst_dir.join(parent))
            {
                rels.push(parent.to_path_buf());
            }
        }
        if self.mcp.as_ref().is_some_and(|m| !m.is_empty()) {
            rels.push(PathBuf::from(".claude.json"));
        }
        outermost_existing(dst_dir, rels)
    }
}

/// The paths in `rels` that exist under `dir` (symlinks not followed), each
/// once, without any path that lies inside another one of them: copying the
/// outer path already covers it, and nothing may be copied below a symlink.
pub fn outermost_existing(dir: &Path, rels: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut rels: Vec<PathBuf> = rels
        .into_iter()
        .filter(|r| std::fs::symlink_metadata(dir.join(r)).is_ok())
        .collect();
    rels.sort_by_key(|r| r.components().count());
    let mut out: Vec<PathBuf> = Vec::new();
    for r in rels {
        if !out.iter().any(|o| r.starts_with(o)) {
            out.push(r);
        }
    }
    out
}

pub(crate) fn is_noise(name: &str) -> bool {
    name == ".DS_Store"
        || name == ".trash"
        || name.starts_with("temp_git_")
        || name.starts_with("temp_subdir_")
        || name.contains(".mcc-tmp-")
}

#[derive(PartialEq)]
enum Kind {
    File,
    Dir,
    Link(PathBuf),
    Missing,
}

fn kind(p: &Path) -> Kind {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => {
            Kind::Link(std::fs::read_link(p).unwrap_or_default())
        }
        Ok(m) if m.is_dir() => Kind::Dir,
        Ok(_) => Kind::File,
        Err(_) => Kind::Missing,
    }
}

/// The hash of what copying `src` gives the profile ([`manifest`] hashes):
/// its content (with paths rewritten when `rewrite`), or for a symlink, the
/// target the copy points at. `None` for a directory or a missing path.
fn desired_hash(src: &Path, rewrite: bool, rw: &Rewriter) -> Result<Option<String>> {
    if rw.settings_like(src) {
        return Ok(Some(manifest::hash_file(&desired_bytes(src, rewrite, rw)?)));
    }
    Ok(match kind(src) {
        Kind::Link(target) => Some(manifest::hash_link(&rw.link_target(src, &target))),
        Kind::File => Some(manifest::hash_file(&desired_bytes(src, rewrite, rw)?)),
        Kind::Dir | Kind::Missing => None,
    })
}

/// [`desired_hash`] as mcc before per-key settings (#129) recorded the
/// default's `settings.json`: a symlink by its target, account-bound keys
/// kept. What an older sync record is compared with.
fn legacy_desired_hash(src: &Path, rewrite: bool, rw: &Rewriter) -> Result<Option<String>> {
    if !rw.overlays(src)
        && let Kind::Link(target) = kind(src)
    {
        return Ok(Some(manifest::hash_link(&rw.link_target(src, &target))));
    }
    let bytes = rewritten_src(src, rewrite, rw)?;
    let bytes = match &rw.overlay {
        Some(overlay) if rw.overlays(src) => overlaid(&bytes, overlay, src)?,
        _ => bytes,
    };
    Ok(Some(manifest::hash_file(&bytes)))
}

/// The file `src`, with paths rewritten when `rewrite`.
fn rewritten_src(src: &Path, rewrite: bool, rw: &Rewriter) -> Result<Vec<u8>> {
    let bytes = std::fs::read(src).with_context(|| format!("reading {}", src.display()))?;
    Ok(if rewrite {
        rewritten(&bytes, rw)
    } else {
        bytes
    })
}

/// What copying the file `src` writes into the profile. The default's
/// `settings.json` or `settings.local.json` loses its account-bound keys
/// first (they never reach another profile), and is otherwise kept byte
/// for byte; `settings.local.json` then gets the profile's own
/// account-bound keys back; then the profile's overlay is merged on. One
/// that isn't a JSON object is never copied (an error; [`plan_with`]
/// leaves it out first). This is the whole-file copy: always for
/// `settings.local.json`, and for `settings.json` when the profile's
/// can't be synced key by key (it isn't a JSON object).
pub fn desired_bytes(src: &Path, rewrite: bool, rw: &Rewriter) -> Result<Vec<u8>> {
    let mut bytes = rewritten_src(src, rewrite, rw)?;
    if rw.settings_like(src) && !rw.overlays(src) && !is_json_object(&bytes) {
        return Err(not_an_object(src).into());
    }
    if rw.settings_like(src)
        && let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(&bytes)
    {
        let (mut kept, mut changed) = rw.shared_settings(m);
        for (k, v) in rw.own_account_keys(src) {
            settings_sync::set_flat(&mut kept, &k, Some(v));
            changed = true;
        }
        if rw.settings_file(src) {
            for k in settings_sync::flatten(&kept).keys() {
                if rw.source_owns(k) {
                    settings_sync::set_flat(&mut kept, k, None);
                    changed = true;
                }
            }
        }
        if changed {
            bytes = serde_json::to_vec_pretty(&Value::Object(kept))?;
            bytes.push(b'\n');
        }
    }
    match &rw.overlay {
        Some(overlay) if rw.overlays(src) => overlaid(&bytes, overlay, src),
        _ => Ok(bytes),
    }
}

/// [`desired_bytes`] for the default's settings file `src` copied whole,
/// with each shared secret the profile's (`dst`) lacks or has differently
/// left as the profile has it, unless `secrets` lets it through; and those
/// held. Keys the profile's overlay sets are its own. A profile file that
/// isn't a JSON object counts as empty; one that is the default's own file
/// (a symlink to it) already has every value.
fn held_desired(
    src: &Path,
    dst: &Path,
    rewrite: bool,
    rw: &Rewriter,
    secrets: &Secrets,
) -> Result<(Vec<u8>, Vec<Held>)> {
    let bytes = desired_bytes(src, rewrite, rw)?;
    let Ok(Value::Object(mut want)) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok((bytes, Vec::new()));
    };
    if same_file(dst, src) {
        return Ok((bytes, Vec::new()));
    }
    let have = match std::fs::read(dst)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    {
        Some(Value::Object(m)) => settings_sync::flatten(&m),
        _ => Map::new(),
    };
    let local = rw.local_settings_file(src);
    let mut held = Vec::new();
    for (key, v) in settings_sync::flatten(&want) {
        let id = if local {
            format!("{LOCAL_PREFIX}{key}")
        } else {
            key.clone()
        };
        if have.get(&key) != Some(&v)
            && !(rw.overlays(src) && rw.overlay_sets(&key))
            && rw.classifier.category(&key, Some(&v)) == Category::SharedSecret
            && secrets.holds(&id)
        {
            settings_sync::set_flat(&mut want, &key, have.get(&key).cloned());
            held.push(Held {
                id,
                mark: settings_sync::declined_from_default(Some(&v)),
                key,
                file: if local {
                    LOCAL_SETTINGS_FILE
                } else {
                    SETTINGS_FILE
                },
            });
        }
    }
    if held.is_empty() {
        return Ok((bytes, held));
    }
    let mut out = serde_json::to_vec_pretty(&Value::Object(want))?;
    out.push(b'\n');
    Ok((out, held))
}

/// Whether `bytes` parse as a JSON object.
fn is_json_object(bytes: &[u8]) -> bool {
    matches!(serde_json::from_slice::<Value>(bytes), Ok(Value::Object(_)))
}

/// The error for the default's settings file `src` that isn't a JSON
/// object, so is never copied.
pub fn not_an_object(src: &Path) -> CliError {
    CliError::input(format!(
        "{} is not a JSON object (or not valid JSON), so it is not copied: the keys tied to one account in it can't be told apart",
        src.display()
    ))
    .hint("fix the default's file (a trailing comma, say), then run `mcc sync` again")
}

/// The hash `settings.local.json` is compared and recorded by: of its keys
/// without the account-bound ones, which are each profile's own and never
/// synced, so a profile setting its own is no edit. The bytes' hash when it
/// isn't a JSON object.
fn local_settings_hash(bytes: &[u8], rw: &Rewriter) -> String {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(m)) => manifest::hash_json(&Value::Object(
            rw.classifier.shared(settings_sync::flatten(&m)).into_map(),
        )),
        _ => manifest::hash_file(bytes),
    }
}

/// The profile's `settings.local.json` at `dst`, hashed as
/// [`local_settings_hash`]; the record's own hash when the file is byte for
/// byte what an older mcc recorded (its whole file's hash), so it still
/// counts as untouched.
fn local_settings_current(dst: &Path, base: &Base, rw: &Rewriter) -> Result<Option<String>> {
    if kind(dst) != Kind::File {
        return current_hash(dst);
    }
    let bytes = std::fs::read(dst).with_context(|| format!("reading {}", dst.display()))?;
    let raw = manifest::hash_file(&bytes);
    let last = base.manifest.and_then(|m| m.files.get(LOCAL_SETTINGS_FILE));
    Ok(Some(if last == Some(&raw) {
        raw
    } else {
        local_settings_hash(&bytes, rw)
    }))
}

/// Whether `a` and `b` are the same file (one a symlink to the other, or
/// both to one file). False when either can't be resolved.
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The hash of the file or symlink at `p` in the profile, as [`desired_hash`].
fn current_hash(p: &Path) -> Result<Option<String>> {
    Ok(match kind(p) {
        Kind::Link(target) => Some(manifest::hash_link(&target)),
        Kind::File => Some(manifest::hash_file(
            &std::fs::read(p).with_context(|| format!("reading {}", p.display()))?,
        )),
        Kind::Dir | Kind::Missing => None,
    })
}

/// Three-way classification of a default file or symlink (`want`) that the
/// profile has differently (`have`, `None` when missing): what a two-way
/// copy would do (`two_way`: `Add` or `Update`) without a manifest, when the
/// profile lacks a path mcc never wrote, or when only the default changed
/// since mcc wrote it; otherwise a local edit (only the profile changed) or a
/// conflict (both did, including both adding a path mcc never wrote). The `bool` marks a
/// conflict `--force` overwrites.
fn three_way(
    base: &Base,
    rel: &Path,
    want: &str,
    have: Option<&str>,
    two_way: Action,
) -> (Action, bool) {
    let Some(m) = base.manifest else {
        return (two_way, false);
    };
    let Some(last) = m.files.get(&manifest::key(rel)) else {
        // mcc never wrote it: missing in the profile, it is simply new; there,
        // the profile created its own (both sides added it).
        return match have {
            None => (two_way, false),
            Some(_) if base.force => (two_way, true),
            Some(_) => (Action::Conflict, false),
        };
    };
    if have == Some(last.as_str()) {
        (two_way, false)
    } else if want == last {
        (Action::LocalEdit, false)
    } else if base.force {
        (two_way, true)
    } else {
        (Action::Conflict, false)
    }
}

fn rewritten(bytes: &[u8], rw: &Rewriter) -> Vec<u8> {
    match std::str::from_utf8(bytes) {
        Ok(s) => rw.apply(s).into_bytes(),
        Err(_) => bytes.to_vec(),
    }
}

/// A real (non-symlink) directory with at least one entry.
fn is_nonempty_dir(p: &Path) -> bool {
    kind(p) == Kind::Dir
        && std::fs::read_dir(p)
            .map(|mut d| d.next().is_some())
            .unwrap_or(true)
}

/// The source has a file or symlink where the profile has its own non-empty
/// directory. Replacing it would delete profile-only content, so that only
/// happens with `--prune` (counted as a removal, which needs confirmation);
/// otherwise the directory is kept and reported as profile-only.
fn replace_dir(push: &mut impl FnMut(Action, PathBuf, bool), rel: PathBuf, prune: bool) {
    if prune {
        push(Action::Remove, rel.clone(), false);
        push(Action::Add, rel, false);
    } else {
        push(Action::Extra, rel, false);
    }
}

/// The first directory strictly between `dst_dir` and `dst_dir/rel` that is a
/// symlink (dangling or not), as a path relative to `dst_dir`. Nothing may be
/// read, written or pruned through it: it can point into the default profile
/// (`plugins -> ~/.claude/plugins`), which must only ever be a source.
fn linked_ancestor(dst_dir: &Path, rel: &Path) -> Option<PathBuf> {
    let mut comps = rel.components().peekable();
    let mut acc = PathBuf::new();
    while let Some(c) = comps.next() {
        if comps.peek().is_none() {
            break;
        }
        acc.push(c);
        if std::fs::symlink_metadata(dst_dir.join(&acc)).is_ok_and(|m| m.file_type().is_symlink()) {
            return Some(acc);
        }
    }
    None
}

/// Compute what a copy from `src` to `dst` would change (two-way: every
/// difference is taken from the source, shared secrets included: what
/// `mcc link` copies back; a clone holds them, see [`Secrets`]).
pub fn plan(
    src_dir: &Path,
    src_json: &Path,
    dst_dir: &Path,
    spec: &Spec,
    rw: &Rewriter,
    prune: bool,
) -> Result<Plan> {
    plan_with(
        src_dir,
        src_json,
        dst_dir,
        spec,
        rw,
        prune,
        &Base {
            secrets: Secrets::Copied,
            ..Base::default()
        },
    )
}

/// [`plan`], three-way against `base.manifest` (what mcc last wrote into the
/// profile): a file, symlink or MCP server the profile has differently is
/// taken from the source only when the profile still has what mcc wrote, or
/// mcc never wrote it. Otherwise it is a [`Action::LocalEdit`] when the
/// source still has what mcc wrote, else a [`Action::Conflict`] (taken anyway
/// with `base.force`). Deleting such a path in the profile counts as an edit.
pub fn plan_with(
    src_dir: &Path,
    src_json: &Path,
    dst_dir: &Path,
    spec: &Spec,
    rw: &Rewriter,
    prune: bool,
    base: &Base,
) -> Result<Plan> {
    let mut plan = Plan::default();
    let extra_action = if prune { Action::Remove } else { Action::Extra };
    // Symlinked parent dirs in the profile already planned for replacement.
    let mut relinked: BTreeSet<PathBuf> = BTreeSet::new();
    // Only items the manifest records are compared three-way.
    let tracked = |key: &str| Base {
        manifest: base.manifest.filter(|m| m.items.contains(key)),
        ..*base
    };
    for item in &spec.items {
        let src = src_dir.join(&item.rel);
        let dst = dst_dir.join(&item.rel);
        let item_key = manifest::key(&item.rel);
        let base = &tracked(&item_key);
        plan.items.push(item_key);
        let hashes = &mut plan.hashes;
        let changes = &mut plan.changes;
        let mut push = |action, rel: PathBuf, forced: bool| {
            changes.push(Change {
                action,
                rel,
                group: item.group.clone(),
                rewrite: item.rewrite,
                dir: false,
                forced,
            })
        };
        // A nested item (`plugins/cache`) under a symlinked profile dir: like
        // a symlink in place of a top-level dir, the link is removed first
        // (only the link, never its target) and the item is copied fresh into
        // a real directory. Whatever lies behind the link is not the
        // profile's, so it is never compared, updated or pruned.
        let detached = match linked_ancestor(dst_dir, &item.rel) {
            Some(link) => {
                if kind(&src) != Kind::Missing && relinked.insert(link.clone()) {
                    push(Action::Remove, link, false);
                }
                true
            }
            None => false,
        };
        match kind(&src) {
            Kind::Missing => {
                if !detached && kind(&dst) != Kind::Missing {
                    push(extra_action, item.rel.clone(), false);
                }
            }
            // The default's settings file isn't a JSON object: its
            // account-bound keys can't be told apart, so it is never
            // copied, and the profile's file and record stay as they are.
            // (With an overlay, settings.json fails to merge instead.)
            Kind::File | Kind::Link(_)
                if rw.settings_like(&src)
                    && !rw.overlays(&src)
                    && !is_json_object(&rewritten_src(&src, item.rewrite, rw)?) =>
            {
                plan.items.pop();
                plan.unreadable.push(item.rel.clone());
            }
            // A settings.json mcc wrote and the profile deleted stays
            // deleted: one local edit, its record kept as it is (never a
            // `{}` whose keys would all read as removed). `--force` writes
            // it afresh, two-way, so no old base survives.
            Kind::File | Kind::Link(_)
                if item.rel == Path::new(SETTINGS_FILE)
                    && !detached
                    && src.is_file()
                    && deleted_settings(&dst, base)
                    && !base.force =>
            {
                push(Action::LocalEdit, item.rel.clone(), false);
            }
            Kind::File | Kind::Link(_)
                if item.rel == Path::new(SETTINGS_FILE)
                    && !detached
                    && src.is_file()
                    && kind(&dst) != Kind::Dir
                    && let Some(view) = settings_view(
                        &src,
                        &dst,
                        item.rewrite,
                        rw,
                        if deleted_settings(&dst, base) {
                            &TWO_WAY
                        } else {
                            base
                        },
                    )? =>
            {
                let s = plan_settings(view, &src, &dst, item.rewrite, rw, base)?;
                hashes.insert(item.rel.clone(), s.file_hash.clone());
                if s.merged.is_some() {
                    let action = if kind(&dst) == Kind::Missing {
                        Action::Add
                    } else {
                        Action::Update
                    };
                    push(action, item.rel.clone(), false);
                } else {
                    plan.unchanged += 1;
                }
                plan.settings = Some(s);
                plan.items.push(manifest::SETTINGS_ITEM.into());
            }
            Kind::File | Kind::Link(_) => {
                let local = rw.local_settings_file(&src) && rw.settings_like(&src);
                let want = if local {
                    local_settings_hash(&desired_bytes(&src, item.rewrite, rw)?, rw)
                } else {
                    desired_hash(&src, item.rewrite, rw)?.expect("file or symlink")
                };
                hashes.insert(item.rel.clone(), want.clone());
                // An older mcc's record of settings.local.json is the hash
                // of the whole file it wrote: while the default still gives
                // that, the default is unchanged, so compare with it.
                let want = match base.manifest.and_then(|m| m.files.get(LOCAL_SETTINGS_FILE)) {
                    Some(last)
                        if local
                            && *last != want
                            && legacy_desired_hash(&src, item.rewrite, rw)?.as_ref()
                                == Some(last) =>
                    {
                        last.clone()
                    }
                    _ => want,
                };
                let mut have = None;
                if detached {
                    push(Action::Add, item.rel.clone(), false);
                } else if kind(&dst) == Kind::Missing {
                    let (a, f) = three_way(base, &item.rel, &want, None, Action::Add);
                    push(a, item.rel.clone(), f);
                } else if is_nonempty_dir(&dst) {
                    replace_dir(&mut push, item.rel.clone(), prune);
                } else if rw.settings_like(&src) && same_file(&dst, &src) {
                    // A link to the default's own settings (as an older mcc
                    // left it) is not the profile's: always replaced by a
                    // file without the default's account-bound keys.
                    push(Action::Update, item.rel.clone(), false);
                } else {
                    have = if local {
                        local_settings_current(&dst, base, rw)?
                    } else {
                        current_hash(&dst)?
                    };
                    if have.as_deref() == Some(want.as_str()) {
                        plan.unchanged += 1;
                    } else {
                        let (a, f) =
                            three_way(base, &item.rel, &want, have.as_deref(), Action::Update);
                        push(a, item.rel.clone(), f);
                    }
                }
                // A settings file the sync writes whole (settings.local.json,
                // or settings.json when the profile's isn't a JSON object):
                // the shared secrets the default's adds or changes are held
                // out of it. Where
                // the profile's is kept (a local edit or conflict) or
                // already as the default gives it, there is nothing to hold.
                let writes = changes
                    .last()
                    .is_some_and(|c| c.rel == item.rel && !c.action.kept() && !c.dir);
                if rw.settings_like(&src) && writes {
                    let (bytes, held) = held_desired(&src, &dst, item.rewrite, rw, &base.secrets)?;
                    if !held.is_empty() {
                        let want = if local {
                            local_settings_hash(&bytes, rw)
                        } else {
                            manifest::hash_file(&bytes)
                        };
                        hashes.insert(item.rel.clone(), want.clone());
                        if have.as_deref() == Some(want.as_str()) {
                            changes.pop();
                            plan.unchanged += 1;
                        } else {
                            plan.prepared.insert(item.rel.clone(), bytes);
                        }
                        plan.file_held.extend(held);
                    }
                }
            }
            Kind::Dir => {
                let dst_kind = if detached { Kind::Missing } else { kind(&dst) };
                // A file or symlink where the directory belongs is removed
                // *before* anything is written, so nothing lands through a
                // symlink; the whole subtree is then copied fresh.
                let fresh = !matches!(dst_kind, Kind::Dir | Kind::Missing);
                if fresh {
                    push(Action::Remove, item.rel.clone(), false);
                }
                if fresh || dst_kind == Kind::Missing {
                    push(Action::Add, item.rel.clone(), false);
                }
                // Nested dirs replaced the same way; their contents are fresh.
                let mut replaced: Vec<PathBuf> = Vec::new();
                // Profile dirs where the source has a file or symlink; their
                // contents are covered by replace_dir and must not be walked.
                let mut dir_conflicts = BTreeSet::new();
                let mut seen = BTreeSet::new();
                let walker = WalkDir::new(&src)
                    .min_depth(1)
                    .follow_links(false)
                    .sort_by_file_name();
                for entry in walker
                    .into_iter()
                    .filter_entry(|e| !is_noise(&e.file_name().to_string_lossy()))
                {
                    let entry = entry.with_context(|| format!("walking {}", src.display()))?;
                    let rel_in = entry
                        .path()
                        .strip_prefix(&src)
                        .expect("walk prefix")
                        .to_path_buf();
                    seen.insert(rel_in.clone());
                    let rel = item.rel.join(&rel_in);
                    let want = desired_hash(entry.path(), false, rw)?;
                    if let Some(h) = &want {
                        hashes.insert(rel.clone(), h.clone());
                    }
                    if fresh || detached || replaced.iter().any(|r| rel_in.starts_with(r)) {
                        push(Action::Add, rel, false);
                        continue;
                    }
                    let d = dst_dir.join(&rel);
                    let Some(want) = want else {
                        // A directory.
                        match kind(&d) {
                            Kind::Dir => {}
                            Kind::Missing => push(Action::Add, rel, false),
                            _ => {
                                replaced.push(rel_in);
                                push(Action::Update, rel, false);
                            }
                        }
                        continue;
                    };
                    if matches!(kind(&d), Kind::Missing) {
                        let (a, f) = three_way(base, &rel, &want, None, Action::Add);
                        push(a, rel, f);
                    } else if is_nonempty_dir(&d) {
                        dir_conflicts.insert(rel_in);
                        replace_dir(&mut push, rel, prune);
                    } else {
                        let have = current_hash(&d)?;
                        if have.as_deref() == Some(want.as_str()) {
                            plan.unchanged += 1;
                        } else {
                            let (a, f) =
                                three_way(base, &rel, &want, have.as_deref(), Action::Update);
                            push(a, rel, f);
                        }
                    }
                }
                if dst_kind == Kind::Dir {
                    let mut walker = WalkDir::new(&dst)
                        .min_depth(1)
                        .follow_links(false)
                        .sort_by_file_name()
                        .into_iter();
                    while let Some(entry) = walker.next() {
                        let entry = entry.with_context(|| format!("walking {}", dst.display()))?;
                        let rel_in = entry
                            .path()
                            .strip_prefix(&dst)
                            .expect("walk prefix")
                            .to_path_buf();
                        if seen.contains(&rel_in) {
                            if dir_conflicts.contains(&rel_in) {
                                walker.skip_current_dir();
                            }
                            continue;
                        }
                        if entry.file_type().is_dir() {
                            walker.skip_current_dir();
                        }
                        push(extra_action, item.rel.join(rel_in), false);
                    }
                }
            }
        }
    }
    for c in &mut plan.changes {
        let side = if matches!(c.action, Action::Remove | Action::Extra) {
            dst_dir
        } else {
            src_dir
        };
        c.dir = kind(&side.join(&c.rel)) == Kind::Dir;
    }
    drop_unneeded_dir_adds(&mut plan);
    if spec.mcp {
        plan.items.push(manifest::MCP_ITEM.into());
        let base = &tracked(manifest::MCP_ITEM);
        plan.mcp = plan_mcp(src_json, &dst_dir.join(".claude.json"), rw, prune, base)?;
    }
    Ok(plan)
}

/// A directory the profile lacks is only added when something is written
/// inside it, or when the default's copy has no files at all. A directory
/// whose files are all kept (deleted in the profile) stays deleted.
fn drop_unneeded_dir_adds(plan: &mut Plan) {
    let written: Vec<PathBuf> = plan
        .changes
        .iter()
        .filter(|c| matches!(c.action, Action::Add | Action::Update) && !c.dir)
        .map(|c| c.rel.clone())
        .collect();
    let hashes = &plan.hashes;
    plan.changes.retain(|c| {
        !(c.action == Action::Add && c.dir)
            || written.iter().any(|w| w.starts_with(&c.rel))
            || !hashes.keys().any(|h| h.starts_with(&c.rel))
    });
}

/// No record: compared two-way.
const TWO_WAY: Base<'static> = Base {
    manifest: None,
    force: false,
    secrets: Secrets::Held,
};

/// Whether the profile's settings.json `dst` is missing although its
/// record says mcc wrote one: the profile deleted it.
fn deleted_settings(dst: &Path, base: &Base) -> bool {
    kind(dst) == Kind::Missing
        && base.manifest.is_some_and(|m| {
            m.files.contains_key(SETTINGS_FILE) || m.items.contains(manifest::SETTINGS_ITEM)
        })
}

/// The default's `settings.json` (`src`) next to the profile's (`dst`),
/// key by key ([`SettingsView`]), three-way against `base` (filtered to
/// whether its record covers settings). `None` when either is not a JSON
/// object (or `dst` can't be read): it is then synced as a whole file.
/// When `dst` is the default's own file (a symlink to it, as an older mcc
/// left it), the default's account-bound keys read through it are not
/// taken for the profile's ([`SettingsView::linked`]).
pub fn settings_view(
    src: &Path,
    dst: &Path,
    rewrite: bool,
    rw: &Rewriter,
    base: &Base,
) -> Result<Option<SettingsView>> {
    let non_object_env = |m: &Map<String, Value>| m.get("env").is_some_and(|v| !v.is_object());
    let text = rewritten_src(src, rewrite, rw)?;
    let Ok(Value::Object(default)) = serde_json::from_slice::<Value>(&text) else {
        return Ok(None);
    };
    if non_object_env(&default) {
        return Ok(None);
    }
    let have_obj = match kind(dst) {
        Kind::Missing => None,
        Kind::Dir => return Ok(None),
        _ => match std::fs::read(dst)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        {
            Some(Value::Object(m)) if !non_object_env(&m) => Some(m),
            _ => return Ok(None),
        },
    };
    let linked = same_file(dst, src);
    let have_obj = match have_obj {
        Some(m) if linked => Some(rw.shared_settings(m).0),
        other => other,
    };
    let (mut want_obj, _) = rw.shared_settings(default);
    let mut overlay_keys = BTreeSet::new();
    let mut overlay_env = false;
    if let Some(overlay) = &rw.overlay {
        deep_merge(&mut want_obj, overlay);
        for (k, v) in overlay {
            match (k.as_str(), v) {
                ("env", Value::Object(vars)) => overlay_keys.extend(
                    vars.keys()
                        .map(|n| format!("{}{n}", settings_sync::ENV_PREFIX)),
                ),
                ("env", _) => overlay_env = true,
                _ => {
                    overlay_keys.insert(k.clone());
                }
            }
        }
    }
    let have = have_obj
        .as_ref()
        .map(settings_sync::flatten)
        .unwrap_or_default();
    let key_base = match base.manifest {
        None => KeyBase::TwoWay,
        Some(m) if m.items.contains(manifest::SETTINGS_ITEM) => KeyBase::Keys(m.settings.clone()),
        Some(m) => {
            // A record from before per-key settings: the whole file's hash.
            let last = m.files.get(SETTINGS_FILE);
            if last.is_some() && current_hash(dst)?.as_ref() == last {
                // Untouched since mcc wrote it: every key is as mcc wrote it.
                KeyBase::Keys(
                    have.iter()
                        .map(|(k, v)| (k.clone(), manifest::hash_json(v)))
                        .collect(),
                )
            } else if last.is_none() && have_obj.is_none() {
                KeyBase::Keys(BTreeMap::new())
            } else {
                KeyBase::Guess {
                    default_unchanged: last.is_some()
                        && legacy_desired_hash(src, rewrite, rw)?.as_ref() == last,
                }
            }
        }
    };
    Ok(Some(SettingsView {
        want: settings_sync::flatten(&want_obj),
        have,
        have_obj,
        base: key_base,
        overlay_keys,
        overlay_env,
        linked,
    }))
}

/// Plan the profile's `settings.json` key by key from `view`: a key the
/// profile's overlay sets is taken as the overlay has it; an account-bound
/// key stays as the profile has it (never added, changed or removed); any
/// other key is three-way, as [`three_way`] classifies a path, except that
/// a shared secret the default sets is held as `base.secrets` says. What
/// is written keeps the profile's key order, with new keys after.
fn plan_settings(
    view: SettingsView,
    src: &Path,
    dst: &Path,
    rewrite: bool,
    rw: &Rewriter,
    base: &Base,
) -> Result<SettingsChange> {
    let mut s = SettingsChange::default();
    let mut result = view.have_obj.clone().unwrap_or_default();
    for k in view.keys() {
        let (w, p) = (view.want.get(&k), view.have.get(&k));
        // A shared secret the default sets reaches the profile only once
        // the user agrees; removing one needs no consent.
        let held = w.is_some()
            && rw.classifier.category(&k, w) == Category::SharedSecret
            && base.secrets.holds(&k);
        let category = rw
            .classifier
            .category(&k, w)
            .max(rw.classifier.category(&k, p));
        let take = if view.overlaid(&k) {
            w != p
        } else if rw.classifier.is_account_bound(&k) || rw.source_owns(&k) || w == p {
            false
        } else {
            // The same reading `mcc sync` takes profile changes by.
            match settings_sync::key_state(&view.base, &k, w, p) {
                KeyState::Theirs if held => {
                    s.held.push(k.clone());
                    false
                }
                KeyState::Theirs => true,
                KeyState::Ours { base } | KeyState::Lost { base } => {
                    if let Some(h) = base {
                        s.kept_base.insert(k.clone(), h);
                    }
                    s.local.push(k.clone());
                    false
                }
                KeyState::Untracked => {
                    s.local.push(k.clone());
                    false
                }
                KeyState::Proposed => {
                    s.kept_base
                        .insert(k.clone(), settings_sync::PROPOSED_BASE.into());
                    s.local.push(k.clone());
                    false
                }
                KeyState::Both if base.force && held => {
                    s.held.push(k.clone());
                    s.conflicts.push(k.clone());
                    false
                }
                KeyState::Both if base.force => {
                    s.forced.push(k.clone());
                    true
                }
                KeyState::Both => {
                    s.conflicts.push(k.clone());
                    false
                }
            }
        };
        if (take || s.held.last() == Some(&k)) && !view.overlaid(&k) {
            s.categories.insert(k.clone(), category);
        }
        if take {
            match (p, w) {
                (None, _) => s.added.push(k.clone()),
                (_, None) => s.removed.push(k.clone()),
                _ => s.updated.push(k.clone()),
            }
            settings_sync::set_flat(&mut result, &k, w.cloned());
        }
    }
    s.hashes = settings_sync::flatten(&result)
        .iter()
        .map(|(k, v)| (k.clone(), manifest::hash_json(v)))
        .collect();
    s.want = view.want.clone();
    for (k, v) in &view.have {
        if !view.overlaid(k) && rw.classifier.is_account_bound(k) {
            s.want.insert(k.clone(), v.clone());
        }
    }
    s.have = view.have;
    // A link to the default's own file is always replaced by a file.
    if !view.linked && view.have_obj.as_ref() == Some(&result) {
        s.file_hash = current_hash(dst)?.unwrap_or_default();
    } else {
        // The default's own bytes when the profile gets exactly them, as
        // a whole-file sync wrote them.
        let text = rewritten_src(src, rewrite, rw)?;
        let result = Value::Object(result);
        let bytes = if serde_json::from_slice::<Value>(&text).ok().as_ref() == Some(&result) {
            text
        } else {
            let mut out = serde_json::to_vec_pretty(&result)?;
            out.push(b'\n');
            out
        };
        s.file_hash = manifest::hash_file(&bytes);
        s.merged = Some(bytes);
    }
    Ok(s)
}

pub(crate) fn read_json(path: &Path) -> Result<Option<Value>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| {
            CliError::input(format!("{} is not valid JSON: {e}", path.display()))
                .hint("fix or remove the file, then retry")
                .into()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// The default's MCP servers as the profile receives them (paths
/// rewritten), and the profile's own, from the two `.claude.json` files.
pub fn mcp_servers(
    src_json: &Path,
    dst_json: &Path,
    rw: &Rewriter,
) -> Result<(Map<String, Value>, Map<String, Value>)> {
    let src = read_json(src_json)?;
    let src_servers = match src
        .as_ref()
        .and_then(|v| v.get("mcpServers"))
        .and_then(Value::as_object)
    {
        Some(m) => {
            let text = serde_json::to_string(m)?;
            serde_json::from_str::<Map<String, Value>>(&rw.apply(&text))?
        }
        None => Map::new(),
    };
    let dst = read_json(dst_json)?;
    let dst_servers = dst
        .as_ref()
        .and_then(|v| v.get("mcpServers"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    Ok((src_servers, dst_servers))
}

fn plan_mcp(
    src_json: &Path,
    dst_json: &Path,
    rw: &Rewriter,
    prune: bool,
    base: &Base,
) -> Result<Option<McpChange>> {
    let (src_servers, dst_servers) = mcp_servers(src_json, dst_json, rw)?;
    if src_servers.is_empty() && (dst_servers.is_empty() || !prune) {
        return Ok(None);
    }
    let mut change = McpChange::default();
    let mut merged = if prune {
        Map::new()
    } else {
        dst_servers.clone()
    };
    for (k, v) in &src_servers {
        let want = manifest::hash_json(v);
        change.hashes.insert(k.clone(), want.clone());
        let have = dst_servers.get(k);
        if have == Some(v) {
            merged.insert(k.clone(), v.clone());
            continue;
        }
        let have_hash = have.map(manifest::hash_json);
        let last = base.manifest.and_then(|m| m.mcp.get(k));
        let take = match last {
            None if base.manifest.is_none() || have.is_none() => true,
            // Added on both sides: the profile's own server.
            None if base.force => {
                change.forced.push(k.clone());
                true
            }
            None => {
                change.conflicts.push(k.clone());
                false
            }
            Some(l) if have_hash.as_ref() == Some(l) => true,
            Some(l) if *l == want => {
                change.local.push(k.clone());
                false
            }
            Some(_) if base.force => {
                change.forced.push(k.clone());
                true
            }
            Some(_) => {
                change.conflicts.push(k.clone());
                false
            }
        };
        if take {
            if have.is_none() {
                change.added.push(k.clone());
            } else {
                change.updated.push(k.clone());
            }
            merged.insert(k.clone(), v.clone());
        } else if let Some(old) = have {
            merged.insert(k.clone(), old.clone());
        }
    }
    if prune {
        change.removed = dst_servers
            .keys()
            .filter(|k| !src_servers.contains_key(*k))
            .cloned()
            .collect();
    }
    change.merged = Some(Value::Object(merged));
    Ok(Some(change))
}

/// Apply a plan. Shows a progress bar when `progress` is true.
pub fn apply(
    plan: &Plan,
    src_dir: &Path,
    dst_dir: &Path,
    rw: &Rewriter,
    progress: bool,
) -> Result<()> {
    let todo: Vec<&Change> = plan.changes.iter().filter(|c| !c.action.kept()).collect();
    let bar = if progress && !todo.is_empty() {
        let pb = ProgressBar::new(todo.len() as u64);
        pb.set_style(
            ProgressStyle::with_template(
                "        {bar:30.cyan/blue} {pos}/{len} items {wide_msg:.dim}",
            )
            .expect("template")
            .progress_chars("█▉▊▋▌▍▎▏ "),
        );
        pb
    } else {
        ProgressBar::hidden()
    };
    for c in todo {
        bar.set_message(c.rel.display().to_string());
        let src = src_dir.join(&c.rel);
        let dst = dst_dir.join(&c.rel);
        // Defense in depth: plan() removes symlinked parent dirs before
        // anything is written below them; never write or remove through one
        // (e.g. if the profile changed between plan and apply).
        if let Some(link) = linked_ancestor(dst_dir, &c.rel) {
            return Err(CliError::runtime(format!(
                "refusing to write through symlinked directory {}",
                dst_dir.join(link).display()
            ))
            .hint("re-run the command; mcc replaces the symlink with a real directory")
            .into());
        }
        let merged = plan
            .settings
            .as_ref()
            .and_then(|s| s.merged.as_ref())
            .filter(|_| c.rel == Path::new(SETTINGS_FILE));
        let merged = merged.or_else(|| plan.prepared.get(&c.rel));
        match c.action {
            Action::Add | Action::Update if let Some(bytes) = merged => {
                // Replaces a symlink there; never writes through it.
                fsutil::write_atomic(&dst, bytes)?;
            }
            Action::Remove => fsutil::remove_any(&dst)?,
            Action::Add | Action::Update => copy_one(&src, &dst, c.rewrite, rw)?,
            Action::Extra | Action::LocalEdit | Action::Conflict => {}
        }
        bar.inc(1);
    }
    bar.finish_and_clear();
    if let Some(m) = &plan.mcp
        && let Some(merged) = &m.merged
        && !m.is_empty()
    {
        let dst_json = dst_dir.join(".claude.json");
        let mut doc = read_json(&dst_json)?.unwrap_or_else(|| Value::Object(Map::new()));
        if let Some(obj) = doc.as_object_mut() {
            obj.insert("mcpServers".into(), merged.clone());
        }
        fsutil::write_atomic(&dst_json, serde_json::to_string_pretty(&doc)?.as_bytes())?;
    }
    Ok(())
}

/// A file, or a symlink that does not lead to a dir, where `copy_one` needs a
/// parent dir: `copy_one` deletes it, so `Plan::backup_paths` backs it up.
fn blocks_parent(parent: &Path) -> bool {
    parent.is_file() || parent.is_symlink() && !parent.is_dir()
}

fn copy_one(src: &Path, dst: &Path, rewrite: bool, rw: &Rewriter) -> Result<()> {
    if let Some(parent) = dst.parent() {
        // A file where a parent dir should be: replace it.
        if blocks_parent(parent) {
            fsutil::remove_any(parent)?;
        }
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    // The default's settings files are written as files, even from a symlink.
    let src_kind = if rw.settings_like(src) {
        Kind::File
    } else {
        kind(src)
    };
    match src_kind {
        Kind::Link(target) => {
            fsutil::remove_any(dst)?;
            std::os::unix::fs::symlink(rw.link_target(src, &target), dst)
                .with_context(|| format!("linking {}", dst.display()))?;
        }
        Kind::File => {
            if matches!(kind(dst), Kind::Dir | Kind::Link(_)) {
                fsutil::remove_any(dst)?;
            }
            if rewrite || rw.settings_like(src) {
                fsutil::write_atomic(dst, &desired_bytes(src, rewrite, rw)?)?;
                if let Ok(meta) = std::fs::metadata(src) {
                    let _ = std::fs::set_permissions(dst, meta.permissions());
                }
            } else {
                std::fs::copy(src, dst)
                    .with_context(|| format!("copying {} → {}", src.display(), dst.display()))?;
            }
        }
        Kind::Dir => {
            if !matches!(kind(dst), Kind::Dir | Kind::Missing) {
                fsutil::remove_any(dst)?;
            }
            std::fs::create_dir_all(dst).with_context(|| format!("creating {}", dst.display()))?;
        }
        Kind::Missing => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Paths, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path().to_path_buf());
        let src = &paths.default_dir;
        std::fs::create_dir_all(src.join("skills/one")).unwrap();
        std::fs::create_dir_all(src.join("agents")).unwrap();
        std::fs::create_dir_all(src.join("plugins/cache/temp_git_123")).unwrap();
        std::fs::create_dir_all(src.join("projects/p")).unwrap();
        std::fs::write(src.join("skills/one/SKILL.md"), "skill").unwrap();
        std::fs::write(src.join("agents/a.md"), "agent").unwrap();
        std::fs::write(src.join("plugins/cache/temp_git_123/x"), "junk").unwrap();
        std::fs::write(src.join("projects/p/s.jsonl"), "history").unwrap();
        std::fs::write(src.join(".credentials.json"), "secret").unwrap();
        let home = paths.home.display().to_string();
        std::fs::write(
            src.join("settings.json"),
            format!(r#"{{"hooks":"bash '{home}/.claude/hooks/h.sh'","s":"~/.claude/agents/x","ext":"~/.claude/statusline/run.sh","keep":"~/.claude.json","e":"$HOME/.claude"}}"#),
        )
        .unwrap();
        std::fs::write(
            &paths.default_json,
            r#"{"oauthAccount":{"emailAddress":"me@x"},"userID":"u","mcpServers":{"fs":{"command":"~/.claude/bin/fs"}}}"#,
        )
        .unwrap();
        let dst = paths.profile_dir("work");
        std::fs::create_dir_all(&dst).unwrap();
        (d, paths, dst)
    }

    #[test]
    fn rewriter_boundaries() {
        let paths = Paths::new("/h".into());
        let rw = Rewriter::new(&paths, &paths.profile_dir("w"), &SyncConfig::default());
        assert_eq!(
            rw.apply("/h/.claude/hooks/x.sh"),
            "/h/.mcc/profiles/w/hooks/x.sh"
        );
        assert_eq!(rw.apply("~/.claude/skills"), "~/.mcc/profiles/w/skills");
        assert_eq!(rw.apply("$HOME/.claude"), "$HOME/.mcc/profiles/w");
        assert_eq!(
            rw.apply("${HOME}/.claude/skills/a"),
            "${HOME}/.mcc/profiles/w/skills/a"
        );
        assert_eq!(rw.apply("\"/h/.claude\""), "\"/h/.mcc/profiles/w\"");
        assert_eq!(rw.apply("~/.claude.json"), "~/.claude.json");
        assert_eq!(rw.apply("~/.claude-other/x"), "~/.claude-other/x");
        assert_eq!(rw.apply("/other/.claude/x"), "/other/.claude/x");
        // Not copied into the profile → keep pointing at the default.
        assert_eq!(
            rw.apply("bash ~/.claude/statusline/run.sh"),
            "bash ~/.claude/statusline/run.sh"
        );
        assert_eq!(
            rw.apply("\"/h/.claude/projects\""),
            "\"/h/.claude/projects\""
        );
        assert_eq!(
            rw.apply("~/.claude/plugins/data/x"),
            "~/.claude/plugins/data/x"
        );
        assert_eq!(rw.apply("~/.claude/skillsfoo/x"), "~/.claude/skillsfoo/x");
        // Copied → rewritten, including multi-segment items.
        assert_eq!(
            rw.apply("~/.claude/plugins/cache/m/p"),
            "~/.mcc/profiles/w/plugins/cache/m/p"
        );
        assert_eq!(
            rw.apply("\"~/.claude/statusline.conf\""),
            "\"~/.mcc/profiles/w/statusline.conf\""
        );
        // Excluded groups are not rewritten either.
        let cfg = SyncConfig {
            exclude: vec!["hooks".into()],
            extra: vec![],
            auto: None,
            ..SyncConfig::default()
        };
        let rw = Rewriter::new(&paths, &paths.profile_dir("w"), &cfg);
        assert_eq!(rw.apply("~/.claude/hooks/h.sh"), "~/.claude/hooks/h.sh");
        // A profile sharing the default's plugins has none of its own: its
        // plugin paths keep pointing at the default, the rest is rewritten.
        let rw = Rewriter::new(&paths, &paths.profile_dir("w"), &SyncConfig::default())
            .sharing_plugins();
        assert_eq!(
            rw.apply("~/.claude/plugins/cache/m/p"),
            "~/.claude/plugins/cache/m/p"
        );
        assert_eq!(
            rw.apply("/h/.claude/plugins/installed_plugins.json"),
            "/h/.claude/plugins/installed_plugins.json"
        );
        assert_eq!(rw.apply("~/.claude/skills"), "~/.mcc/profiles/w/skills");
    }

    /// A pair sync's rewriter (#141) maps one profile's paths to the
    /// other's, and back, and leaves the default's paths alone.
    #[test]
    fn rewriter_between_two_profiles() {
        let paths = Paths::new("/h".into());
        let cfg: Config = toml::from_str(
            "[profiles.a]\ndir = \"/h/.mcc/profiles/a\"\nmode = \"clone\"\ncreated_at = \"t\"\n[profiles.a.settings]\nmodel = \"haiku\"\n[profiles.a.settings.env]\nFOO = \"1\"\n[profiles.b]\ndir = \"/h/.mcc/profiles/b\"\nmode = \"clone\"\ncreated_at = \"t\"\n",
        )
        .unwrap();
        let (a, b) = (paths.profile_dir("a"), paths.profile_dir("b"));
        let rw = Rewriter::between(&paths, &cfg, &a, &b).unwrap();
        assert_eq!(
            rw.apply("bash '/h/.mcc/profiles/a/hooks/x.sh'"),
            "bash '/h/.mcc/profiles/b/hooks/x.sh'"
        );
        assert_eq!(
            rw.apply("~/.mcc/profiles/a/skills"),
            "~/.mcc/profiles/b/skills"
        );
        assert_eq!(rw.apply("$HOME/.mcc/profiles/a"), "$HOME/.mcc/profiles/b");
        assert_eq!(rw.apply("\"/h/.mcc/profiles/a\""), "\"/h/.mcc/profiles/b\"");
        // Not synced, another dir, or the default's: left as they are.
        assert_eq!(
            rw.apply("/h/.mcc/profiles/a/projects"),
            "/h/.mcc/profiles/a/projects"
        );
        assert_eq!(
            rw.apply("/h/.mcc/profiles/ab/skills"),
            "/h/.mcc/profiles/ab/skills"
        );
        assert_eq!(rw.apply("~/.claude/skills/x"), "~/.claude/skills/x");
        assert_eq!(
            rw.to_default(&Value::from("~/.mcc/profiles/b/skills/s")),
            Some(Value::from("~/.mcc/profiles/a/skills/s"))
        );
        // a's overlay keys are a's own; b's rewriter for a has none of b's.
        assert!(rw.source_owns("model") && rw.source_owns("env.FOO"));
        assert!(!rw.source_owns("env.BAR") && !rw.source_owns("theme"));
        let back = Rewriter::between(&paths, &cfg, &b, &a).unwrap();
        assert!(!back.source_owns("model"));
        assert!(back.has_overlay());
        assert_eq!(
            back.apply("/h/.mcc/profiles/b/agents"),
            "/h/.mcc/profiles/a/agents"
        );
    }

    #[test]
    fn clone_copies_whitelist_only() {
        let (_d, paths, dst) = setup();
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        let spec = spec(None, &SyncConfig::default()).unwrap();
        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &spec,
            &rw,
            false,
        )
        .unwrap();
        // settings.json, skills/, skills/one/, skills/one/SKILL.md, agents/, agents/a.md, plugins/cache/
        assert_eq!(p.count(Action::Add), 7, "{:?}", p.changes);
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();

        assert!(dst.join("skills/one/SKILL.md").exists());
        assert!(dst.join("agents/a.md").exists());
        assert!(!dst.join(".credentials.json").exists());
        assert!(!dst.join("projects").exists());
        assert!(!dst.join("plugins/cache/temp_git_123").exists());

        let settings = std::fs::read_to_string(dst.join("settings.json")).unwrap();
        assert!(settings.contains(&format!("{}/hooks/h.sh", dst.display())));
        assert!(settings.contains("~/.mcc/profiles/work/agents/x"));
        assert!(
            settings.contains("\"ext\":\"~/.claude/statusline/run.sh\""),
            "{settings}"
        );
        assert!(settings.contains("\"keep\":\"~/.claude.json\""));
        assert!(settings.contains("$HOME/.mcc/profiles/work"));

        let json: Value =
            serde_json::from_str(&std::fs::read_to_string(dst.join(".claude.json")).unwrap())
                .unwrap();
        assert!(json.get("oauthAccount").is_none());
        assert!(json.get("userID").is_none());
        assert_eq!(json["mcpServers"]["fs"]["command"], "~/.claude/bin/fs"); // bin/ is not copied

        // Second plan is a no-op.
        let p2 = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &spec,
            &rw,
            false,
        )
        .unwrap();
        assert_eq!(p2.actionable(), 0, "{:?}", p2.changes);
    }

    #[test]
    fn prune_and_extras() {
        let (_d, paths, dst) = setup();
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        let sp = spec(Some(&["agents".to_string()]), &SyncConfig::default()).unwrap();
        assert!(!sp.mcp);
        std::fs::create_dir_all(dst.join("agents/sub")).unwrap();
        std::fs::write(dst.join("agents/mine.md"), "x").unwrap();
        std::fs::write(dst.join("agents/sub/deep.md"), "x").unwrap();

        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            false,
        )
        .unwrap();
        assert_eq!(p.count(Action::Add), 1);
        assert_eq!(p.count(Action::Extra), 2); // agents/mine.md, agents/sub (collapsed)
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();
        assert!(dst.join("agents/mine.md").exists());

        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            true,
        )
        .unwrap();
        assert_eq!(p.count(Action::Remove), 2);
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();
        assert!(!dst.join("agents/mine.md").exists());
        assert!(!dst.join("agents/sub").exists());
        assert!(dst.join("agents/a.md").exists());
    }

    #[test]
    fn symlinks_are_preserved_and_retargeted() {
        let (_d, paths, dst) = setup();
        let src = &paths.default_dir;
        std::os::unix::fs::symlink(src.join("skills/one"), src.join("skills/abs-link")).unwrap();
        std::os::unix::fs::symlink("/opt/elsewhere", src.join("skills/ext-link")).unwrap();
        // Relative links: one leaving the config dir, one staying inside it.
        std::fs::create_dir_all(paths.home.join(".agents/skills/shared")).unwrap();
        std::os::unix::fs::symlink("../../.agents/skills/shared", src.join("skills/rel-out"))
            .unwrap();
        std::os::unix::fs::symlink("one", src.join("skills/rel-in")).unwrap();
        std::fs::create_dir_all(src.join("skills/.trash/old")).unwrap();
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        let sp = spec(Some(&["skills".to_string()]), &SyncConfig::default()).unwrap();
        let p = plan(src, &paths.default_json, &dst, &sp, &rw, false).unwrap();
        apply(&p, src, &dst, &rw, false).unwrap();
        assert_eq!(
            std::fs::read_link(dst.join("skills/abs-link")).unwrap(),
            dst.join("skills/one")
        );
        assert_eq!(
            std::fs::read_link(dst.join("skills/ext-link")).unwrap(),
            PathBuf::from("/opt/elsewhere")
        );
        let shared = std::fs::canonicalize(paths.home.join(".agents/skills/shared")).unwrap();
        assert_eq!(
            std::fs::canonicalize(dst.join("skills/rel-out")).unwrap(),
            shared
        );
        assert_eq!(
            std::fs::read_link(dst.join("skills/rel-in")).unwrap(),
            dst.join("skills/one")
        );
        assert!(!dst.join("skills/.trash").exists());
        let p2 = plan(src, &paths.default_json, &dst, &sp, &rw, false).unwrap();
        assert_eq!(p2.actionable(), 0);
    }

    fn skills_only(paths: &Paths, dst: &Path) -> Plan {
        let rw = Rewriter::new(paths, dst, &SyncConfig::default());
        let sp = spec(Some(&["skills".to_string()]), &SyncConfig::default()).unwrap();
        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            dst,
            &sp,
            &rw,
            false,
        )
        .unwrap();
        apply(&p, &paths.default_dir, dst, &rw, false).unwrap();
        p
    }

    #[test]
    fn symlink_in_place_of_dir_is_replaced_without_writing_through_it() {
        let (_d, paths, dst) = setup();
        let outside = paths.home.join("outside");
        std::fs::create_dir_all(outside.join("one")).unwrap();
        std::fs::write(outside.join("one/SKILL.md"), "skill").unwrap();
        std::os::unix::fs::symlink(&outside, dst.join("skills")).unwrap();

        let p = skills_only(&paths, &dst);
        assert_eq!(p.changes[0].action, Action::Remove, "{:?}", p.changes);
        let skills = std::fs::symlink_metadata(dst.join("skills")).unwrap();
        assert!(skills.is_dir() && !skills.file_type().is_symlink());
        assert_eq!(
            std::fs::read_to_string(dst.join("skills/one/SKILL.md")).unwrap(),
            "skill"
        );
        // The symlink's target is left exactly as it was.
        assert!(outside.join("one/SKILL.md").exists());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);

        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        let sp = spec(Some(&["skills".to_string()]), &SyncConfig::default()).unwrap();
        let p2 = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            false,
        )
        .unwrap();
        assert_eq!(p2.actionable(), 0, "{:?}", p2.changes);
    }

    #[test]
    fn file_in_place_of_dir_is_replaced() {
        let (_d, paths, dst) = setup();
        std::fs::write(dst.join("skills"), "not a dir").unwrap();
        skills_only(&paths, &dst);
        assert!(dst.join("skills").is_dir());
        assert_eq!(
            std::fs::read_to_string(dst.join("skills/one/SKILL.md")).unwrap(),
            "skill"
        );
    }

    #[test]
    fn nested_symlink_in_place_of_dir_is_replaced() {
        let (_d, paths, dst) = setup();
        let outside = paths.home.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("SKILL.md"), "skill").unwrap();
        std::fs::create_dir_all(dst.join("skills")).unwrap();
        std::os::unix::fs::symlink(&outside, dst.join("skills/one")).unwrap();

        skills_only(&paths, &dst);
        let one = std::fs::symlink_metadata(dst.join("skills/one")).unwrap();
        assert!(one.is_dir() && !one.file_type().is_symlink());
        assert_eq!(
            std::fs::read_to_string(dst.join("skills/one/SKILL.md")).unwrap(),
            "skill"
        );
        assert!(outside.join("SKILL.md").exists());
    }

    fn plan_skills(paths: &Paths, dst: &Path, prune: bool) -> Plan {
        let rw = Rewriter::new(paths, dst, &SyncConfig::default());
        let sp = spec(Some(&["skills".to_string()]), &SyncConfig::default()).unwrap();
        plan(
            &paths.default_dir,
            &paths.default_json,
            dst,
            &sp,
            &rw,
            prune,
        )
        .unwrap()
    }

    fn apply_plan(paths: &Paths, dst: &Path, p: &Plan) {
        let rw = Rewriter::new(paths, dst, &SyncConfig::default());
        apply(p, &paths.default_dir, dst, &rw, false).unwrap();
    }

    #[test]
    fn symlinked_source_dir_never_deletes_profile_dir_without_prune() {
        let (_d, paths, dst) = setup();
        let dotfiles = paths.home.join("dotfiles/skills");
        std::fs::create_dir_all(dotfiles.join("shared")).unwrap();
        std::fs::write(dotfiles.join("shared/SKILL.md"), "shared").unwrap();
        std::fs::remove_dir_all(paths.default_dir.join("skills")).unwrap();
        std::os::unix::fs::symlink(&dotfiles, paths.default_dir.join("skills")).unwrap();
        std::fs::create_dir_all(dst.join("skills/mine")).unwrap();
        std::fs::write(dst.join("skills/mine/SKILL.md"), "mine").unwrap();

        let p = plan_skills(&paths, &dst, false);
        assert_eq!(p.count(Action::Remove), 0, "{:?}", p.changes);
        assert_eq!(p.count(Action::Update), 0, "{:?}", p.changes);
        assert_eq!(p.count(Action::Extra), 1, "{:?}", p.changes);
        apply_plan(&paths, &dst, &p);
        assert_eq!(
            std::fs::read_to_string(dst.join("skills/mine/SKILL.md")).unwrap(),
            "mine"
        );

        let p = plan_skills(&paths, &dst, true);
        assert_eq!(p.count(Action::Remove), 1, "{:?}", p.changes);
        apply_plan(&paths, &dst, &p);
        assert_eq!(std::fs::read_link(dst.join("skills")).unwrap(), dotfiles);
        assert!(dotfiles.join("shared/SKILL.md").exists());
        assert!(!dotfiles.join("mine").exists());
        assert_eq!(plan_skills(&paths, &dst, true).actionable(), 0);
    }

    #[test]
    fn nested_symlinked_source_dir_never_deletes_profile_dir_without_prune() {
        let (_d, paths, dst) = setup();
        let target = paths.home.join("dotfiles/one");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("SKILL.md"), "skill").unwrap();
        std::fs::remove_dir_all(paths.default_dir.join("skills/one")).unwrap();
        std::os::unix::fs::symlink(&target, paths.default_dir.join("skills/one")).unwrap();
        std::fs::create_dir_all(dst.join("skills/one")).unwrap();
        std::fs::write(dst.join("skills/one/mine.md"), "mine").unwrap();

        let p = plan_skills(&paths, &dst, false);
        assert_eq!(p.count(Action::Remove), 0, "{:?}", p.changes);
        assert_eq!(p.count(Action::Extra), 1, "{:?}", p.changes);
        apply_plan(&paths, &dst, &p);
        assert!(dst.join("skills/one/mine.md").exists());

        // With --prune the dir is replaced once; nothing is removed through the new link.
        let p = plan_skills(&paths, &dst, true);
        assert_eq!(p.count(Action::Remove), 1, "{:?}", p.changes);
        apply_plan(&paths, &dst, &p);
        assert_eq!(std::fs::read_link(dst.join("skills/one")).unwrap(), target);
        assert_eq!(
            std::fs::read_to_string(target.join("SKILL.md")).unwrap(),
            "skill"
        );
    }

    #[test]
    fn nested_items_never_written_or_pruned_through_symlinked_parent() {
        let (_d, paths, dst) = setup();
        let src = &paths.default_dir;
        std::fs::create_dir_all(src.join("plugins/cache/m/p")).unwrap();
        std::fs::write(src.join("plugins/cache/m/p/f"), "plugin").unwrap();
        std::fs::write(
            src.join("plugins/installed_plugins.json"),
            r#"{"installPath":"~/.claude/plugins/cache/m/p"}"#,
        )
        .unwrap();
        // The profile's plugins/ points at a dir with content the default lacks.
        let outside = paths.home.join("dotfiles/plugins");
        std::fs::create_dir_all(outside.join("cache/other")).unwrap();
        std::fs::write(outside.join("cache/other/keep.txt"), "keep").unwrap();
        std::fs::write(outside.join("known_marketplaces.json"), "{}").unwrap();
        std::fs::write(outside.join("installed_plugins.json"), "old").unwrap();
        std::os::unix::fs::symlink(&outside, dst.join("plugins")).unwrap();

        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        let sp = spec(Some(&["plugins".to_string()]), &SyncConfig::default()).unwrap();
        let mk = || {
            plan(
                &paths.default_dir,
                &paths.default_json,
                &dst,
                &sp,
                &rw,
                true,
            )
            .unwrap()
        };
        let p = mk();
        assert_eq!(p.changes[0].action, Action::Remove, "{:?}", p.changes);
        assert_eq!(p.changes[0].rel, PathBuf::from("plugins"));
        assert_eq!(p.count(Action::Remove), 1, "{:?}", p.changes);
        // Only the link is backed up, never what lies behind it.
        assert_eq!(p.backup_paths(&dst), [PathBuf::from("plugins")]);
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();

        // The link's target is untouched: nothing written, nothing pruned.
        assert_eq!(
            std::fs::read_to_string(outside.join("installed_plugins.json")).unwrap(),
            "old"
        );
        assert!(outside.join("cache/other/keep.txt").exists());
        assert!(outside.join("known_marketplaces.json").exists());
        // The profile now has a real plugins/ dir with the copied items.
        let meta = std::fs::symlink_metadata(dst.join("plugins")).unwrap();
        assert!(meta.is_dir() && !meta.file_type().is_symlink());
        assert_eq!(
            std::fs::read_to_string(dst.join("plugins/cache/m/p/f")).unwrap(),
            "plugin"
        );
        assert!(
            std::fs::read_to_string(dst.join("plugins/installed_plugins.json"))
                .unwrap()
                .contains("~/.mcc/profiles/work/plugins/cache/m/p")
        );
        assert_eq!(mk().actionable(), 0, "{:?}", mk().changes);
    }

    #[test]
    fn apply_refuses_to_write_through_symlinked_parent() {
        let (_d, paths, dst) = setup();
        let outside = paths.home.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        let sp = spec(Some(&["plugins".to_string()]), &SyncConfig::default()).unwrap();
        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            false,
        )
        .unwrap();
        assert!(p.changes.iter().any(|c| c.rel.starts_with("plugins/cache")));
        // The profile changes between plan and apply.
        std::os::unix::fs::symlink(&outside, dst.join("plugins")).unwrap();
        let err = apply(&p, &paths.default_dir, &dst, &rw, false).unwrap_err();
        assert!(err.to_string().contains("symlinked directory"), "{err}");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    }

    #[test]
    fn backup_paths_lists_what_apply_overwrites_or_removes() {
        let (_d, paths, dst) = setup();
        std::fs::create_dir_all(dst.join("skills/one")).unwrap();
        std::fs::write(dst.join("skills/one/SKILL.md"), "edited").unwrap();
        std::fs::create_dir_all(dst.join("skills/mine/deep")).unwrap();
        std::fs::write(dst.join("skills/mine/deep/x.md"), "mine").unwrap();
        // A file where plugins/cache needs its parent dir.
        std::fs::write(dst.join("plugins"), "not a dir").unwrap();
        std::fs::write(dst.join(".claude.json"), r#"{"mcpServers":{}}"#).unwrap();
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        let groups = ["skills", "agents", "plugins", "mcp"].map(String::from);
        let sp = spec(Some(&groups), &SyncConfig::default()).unwrap();
        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            true,
        )
        .unwrap();
        assert!(p.count(Action::Add) > 0, "{:?}", p.changes);
        let mut got = p.backup_paths(&dst);
        got.sort();
        let want: Vec<PathBuf> = [
            ".claude.json",
            "plugins",
            "skills/mine",
            "skills/one/SKILL.md",
        ]
        .map(PathBuf::from)
        .into();
        assert_eq!(got, want, "{:?}", p.changes);
    }

    fn change(action: Action, rel: &str) -> Change {
        Change {
            action,
            rel: PathBuf::from(rel),
            group: "test".into(),
            rewrite: false,
            dir: false,
            forced: false,
        }
    }

    #[test]
    fn backup_paths_dedupes_and_keeps_outermost() {
        let d = tempfile::tempdir().unwrap();
        let dst = d.path();
        std::fs::create_dir_all(dst.join("skills/mine/deep")).unwrap();
        std::fs::write(dst.join("skills/mine/deep/x.md"), "x").unwrap();
        std::fs::write(dst.join("CLAUDE.md"), "edited").unwrap();
        std::fs::write(dst.join("plugins"), "a file where a dir belongs").unwrap();
        std::fs::write(dst.join(".claude.json"), "{}").unwrap();
        std::fs::create_dir_all(dst.join("agents")).unwrap();
        std::fs::write(dst.join("agents/a.md"), "exists, but only added").unwrap();
        let mut p = Plan {
            changes: vec![
                change(Action::Update, "CLAUDE.md"),
                change(Action::Update, "CLAUDE.md"),
                change(Action::Remove, "skills/mine/deep/x.md"),
                change(Action::Remove, "skills/mine"),
                change(Action::Remove, "skills/gone"),
                change(Action::Add, "agents/a.md"),
                change(Action::Extra, "agents"),
                change(Action::Add, "plugins/installed_plugins.json"),
                change(Action::Add, "plugins/cache"),
            ],
            unchanged: 0,
            hashes: BTreeMap::new(),
            items: Vec::new(),
            mcp: Some(McpChange {
                added: vec!["fs".into()],
                ..McpChange::default()
            }),
            settings: None,
            unreadable: Vec::new(),
            file_held: Vec::new(),
            prepared: BTreeMap::new(),
        };
        let mut got = p.backup_paths(dst);
        got.sort();
        let want: Vec<PathBuf> = [".claude.json", "CLAUDE.md", "plugins", "skills/mine"]
            .map(PathBuf::from)
            .into();
        assert_eq!(got, want);

        // No MCP change: .claude.json is not touched.
        p.mcp = Some(McpChange::default());
        assert!(!p.backup_paths(dst).contains(&PathBuf::from(".claude.json")));
    }

    #[test]
    fn extra_entries_must_stay_out_of_the_backup_dir() {
        let extra = |e: &str| SyncConfig {
            exclude: vec![],
            extra: vec![e.to_string()],
            auto: None,
            ..SyncConfig::default()
        };
        for bad in [
            "",
            ".",
            "./",
            "/abs",
            "../up",
            ".mcc-backup",
            "./.mcc-backup/20260101-000000.000",
            ".MCC-Backup",
            ".mcc-sync.json",
            "./.mcc-sync.json",
        ] {
            let err = spec(None, &extra(bad)).unwrap_err();
            assert_eq!(
                crate::error::classify(&err).0,
                crate::error::EXIT_INPUT,
                "{bad:?}: {err}"
            );
        }
        for ok in ["rules", "./rules", "rules/.mcc-backup"] {
            let sp = spec(None, &extra(ok)).unwrap();
            assert!(sp.items.iter().any(|i| i.group == "extra"), "{ok:?}");
        }
    }

    #[test]
    fn unknown_group_is_usage_error() {
        let err = spec(Some(&["nope".to_string()]), &SyncConfig::default()).unwrap_err();
        assert_eq!(crate::error::classify(&err).0, crate::error::EXIT_USAGE);
    }

    /// Clone, then return the manifest the clone recorded.
    fn cloned(paths: &Paths, dst: &Path) -> Manifest {
        let rw = Rewriter::new(paths, dst, &SyncConfig::default());
        let sp = spec(None, &SyncConfig::default()).unwrap();
        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            dst,
            &sp,
            &rw,
            false,
        )
        .unwrap();
        apply(&p, &paths.default_dir, dst, &rw, false).unwrap();
        p.manifest(None)
    }

    fn plan3(paths: &Paths, dst: &Path, m: &Manifest, force: bool) -> Plan {
        let rw = Rewriter::new(paths, dst, &SyncConfig::default());
        let sp = spec(None, &SyncConfig::default()).unwrap();
        plan_with(
            &paths.default_dir,
            &paths.default_json,
            dst,
            &sp,
            &rw,
            false,
            &Base {
                manifest: Some(m),
                force,
                ..Base::default()
            },
        )
        .unwrap()
    }

    fn action_of(p: &Plan, rel: &str) -> Option<(Action, bool)> {
        p.changes
            .iter()
            .find(|c| c.rel == Path::new(rel))
            .map(|c| (c.action, c.forced))
    }

    #[test]
    fn three_way_classifies_each_path() {
        let (_d, paths, dst) = setup();
        let src = paths.default_dir.clone();
        std::fs::write(src.join("agents/b.md"), "b").unwrap();
        std::fs::write(src.join("agents/c.md"), "c").unwrap();
        std::fs::create_dir_all(src.join("skills/two")).unwrap();
        std::fs::write(src.join("skills/two/SKILL.md"), "two").unwrap();
        let m = cloned(&paths, &dst);
        assert!(m.files.contains_key("agents/a.md"), "{m:?}");
        assert!(m.files.contains_key("settings.json"));
        assert!(m.mcp.contains_key("fs"));
        assert!(m.items.contains("agents") && m.items.contains(manifest::MCP_ITEM));
        assert!(!m.files.keys().any(|k| k.contains("temp_git_")));

        std::fs::write(src.join("agents/a.md"), "agent v2").unwrap(); // upstream
        std::fs::write(dst.join("agents/b.md"), "my b").unwrap(); // local edit
        std::fs::write(src.join("agents/c.md"), "c v2").unwrap(); // both
        std::fs::write(dst.join("agents/c.md"), "my c").unwrap();
        std::fs::remove_dir_all(dst.join("skills/two")).unwrap(); // deleted locally
        std::fs::write(src.join("agents/new.md"), "new").unwrap(); // new upstream

        let p = plan3(&paths, &dst, &m, false);
        assert_eq!(action_of(&p, "agents/a.md"), Some((Action::Update, false)));
        assert_eq!(
            action_of(&p, "agents/b.md"),
            Some((Action::LocalEdit, false))
        );
        assert_eq!(
            action_of(&p, "agents/c.md"),
            Some((Action::Conflict, false))
        );
        assert_eq!(
            action_of(&p, "skills/two/SKILL.md"),
            Some((Action::LocalEdit, false))
        );
        // The deleted dir is not re-created empty.
        assert_eq!(action_of(&p, "skills/two"), None, "{:?}", p.changes);
        assert_eq!(action_of(&p, "agents/new.md"), Some((Action::Add, false)));
        assert_eq!(
            p.status(),
            Status {
                behind: 2,
                local_edits: 2,
                conflicts: 1
            }
        );
        // Only what changed upstream is backed up and written.
        assert_eq!(p.backup_paths(&dst), vec![PathBuf::from("agents/a.md")]);
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();
        assert_eq!(
            std::fs::read_to_string(dst.join("agents/a.md")).unwrap(),
            "agent v2"
        );
        assert_eq!(
            std::fs::read_to_string(dst.join("agents/b.md")).unwrap(),
            "my b"
        );
        assert_eq!(
            std::fs::read_to_string(dst.join("agents/c.md")).unwrap(),
            "my c"
        );
        assert!(!dst.join("skills/two").exists());

        // Kept paths keep their old entry, so they classify the same next time.
        let m2 = p.manifest(Some(&m));
        assert_eq!(m2.files["agents/b.md"], m.files["agents/b.md"]);
        assert_eq!(m2.files["agents/c.md"], m.files["agents/c.md"]);
        assert_ne!(m2.files["agents/a.md"], m.files["agents/a.md"]);
        assert!(m2.files.contains_key("agents/new.md"));
        let p = plan3(&paths, &dst, &m2, false);
        assert_eq!(
            action_of(&p, "agents/b.md"),
            Some((Action::LocalEdit, false))
        );
        assert_eq!(
            action_of(&p, "agents/c.md"),
            Some((Action::Conflict, false))
        );
        assert_eq!(action_of(&p, "agents/a.md"), None);

        // Added on both sides (mcc never wrote it): a conflict.
        std::fs::write(src.join("agents/both.md"), "theirs").unwrap();
        std::fs::write(dst.join("agents/both.md"), "mine").unwrap();
        let p = plan3(&paths, &dst, &m2, false);
        assert_eq!(
            action_of(&p, "agents/both.md"),
            Some((Action::Conflict, false))
        );

        // --force overwrites conflicts, never local edits.
        let p = plan3(&paths, &dst, &m2, true);
        assert_eq!(
            action_of(&p, "agents/both.md"),
            Some((Action::Update, true))
        );
        assert_eq!(action_of(&p, "agents/c.md"), Some((Action::Update, true)));
        assert_eq!(
            action_of(&p, "agents/b.md"),
            Some((Action::LocalEdit, false))
        );
    }

    #[test]
    fn three_way_mcp_servers() {
        let (_d, paths, dst) = setup();
        let m = cloned(&paths, &dst);
        // Local edit: the profile changes "fs"; the default adds "gh".
        std::fs::write(
            dst.join(".claude.json"),
            r#"{"mcpServers":{"fs":{"command":"mine"}}}"#,
        )
        .unwrap();
        std::fs::write(
            &paths.default_json,
            r#"{"mcpServers":{"fs":{"command":"~/.claude/bin/fs"},"gh":{"command":"gh"}}}"#,
        )
        .unwrap();
        let p = plan3(&paths, &dst, &m, false);
        let mcp = p.mcp.as_ref().unwrap();
        assert_eq!(mcp.local, vec!["fs".to_string()]);
        assert_eq!(mcp.added, vec!["gh".to_string()]);
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(dst.join(".claude.json")).unwrap())
                .unwrap();
        assert_eq!(v["mcpServers"]["fs"]["command"], "mine");
        assert_eq!(v["mcpServers"]["gh"]["command"], "gh");

        // Both sides change "fs": a conflict, kept unless forced.
        let m2 = p.manifest(Some(&m));
        std::fs::write(
            &paths.default_json,
            r#"{"mcpServers":{"fs":{"command":"v2"},"gh":{"command":"gh"}}}"#,
        )
        .unwrap();
        let p = plan3(&paths, &dst, &m2, false);
        assert_eq!(p.mcp.as_ref().unwrap().conflicts, vec!["fs".to_string()]);
        assert!(p.mcp.as_ref().unwrap().is_empty());
        let p = plan3(&paths, &dst, &m2, true);
        let mcp = p.mcp.as_ref().unwrap();
        assert_eq!(mcp.updated, vec!["fs".to_string()]);
        assert_eq!(mcp.forced, vec!["fs".to_string()]);
    }

    /// A profile server only re-serialized in another key order is not a
    /// local edit, so the default's change to it is taken, not a conflict.
    #[test]
    fn reordered_mcp_server_is_not_a_local_edit() {
        let (_d, paths, dst) = setup();
        std::fs::write(
            &paths.default_json,
            r#"{"mcpServers":{"fs":{"command":"x","args":["a"],"env":{"A":"1","B":"2"}}}}"#,
        )
        .unwrap();
        let m = cloned(&paths, &dst);
        std::fs::write(
            dst.join(".claude.json"),
            r#"{"mcpServers":{"fs":{"env":{"B":"2","A":"1"},"args":["a"],"command":"x"}}}"#,
        )
        .unwrap();
        let p = plan3(&paths, &dst, &m, false);
        let mcp = p.mcp.as_ref().unwrap();
        assert!(mcp.local.is_empty() && mcp.conflicts.is_empty());
        assert!(mcp.is_empty());
        std::fs::write(
            &paths.default_json,
            r#"{"mcpServers":{"fs":{"command":"y","args":["a"],"env":{"A":"1","B":"2"}}}}"#,
        )
        .unwrap();
        let p = plan3(&paths, &dst, &m, false);
        let mcp = p.mcp.as_ref().unwrap();
        assert!(mcp.local.is_empty() && mcp.conflicts.is_empty());
        assert_eq!(mcp.updated, vec!["fs".to_string()]);
    }

    fn write_settings(p: &Path, v: Value) {
        std::fs::write(p.join(SETTINGS_FILE), v.to_string()).unwrap();
    }

    fn read_settings(p: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(p.join(SETTINGS_FILE)).unwrap()).unwrap()
    }

    /// #129: settings.json is planned key by key; the default's
    /// account-bound keys never reach a profile, the profile's own are kept.
    #[test]
    fn settings_are_planned_key_by_key() {
        let (_d, paths, dst) = setup();
        let src = paths.default_dir.clone();
        write_settings(
            &src,
            serde_json::json!({"model": "opus", "theme": "dark", "env": {
                "ANTHROPIC_API_KEY": "default-key", "ANTHROPIC_BASE_URL": "https://default", "TAVILY_API_KEY": "t"
            }}),
        );
        let m = cloned(&paths, &dst);
        let s = read_settings(&dst);
        assert!(s["env"].get("ANTHROPIC_API_KEY").is_none(), "{s}");
        assert!(s["env"].get("ANTHROPIC_BASE_URL").is_none(), "{s}");
        assert_eq!(s["env"]["TAVILY_API_KEY"], "t");
        assert!(m.items.contains(manifest::SETTINGS_ITEM));
        assert!(m.settings.contains_key("env.TAVILY_API_KEY"), "{m:?}");

        // The profile sets its own provider and model; the default adds a key.
        let mut s = read_settings(&dst);
        s["env"]["ANTHROPIC_BASE_URL"] = "https://mine".into();
        s["model"] = "sonnet".into();
        write_settings(&dst, s);
        let mut d = read_settings(&src);
        d["newKey"] = true.into();
        write_settings(&src, d);
        let p = plan3(&paths, &dst, &m, false);
        let st = p.settings.as_ref().unwrap();
        assert_eq!(st.added, vec!["newKey".to_string()]);
        assert_eq!(st.local, vec!["model".to_string()]);
        assert!(st.conflicts.is_empty() && st.updated.is_empty() && st.removed.is_empty());
        assert_eq!(
            p.status(),
            Status {
                behind: 1,
                local_edits: 1,
                conflicts: 0
            }
        );
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();
        let s = read_settings(&dst);
        assert_eq!(s["newKey"], true, "{s}");
        assert_eq!(s["model"], "sonnet", "{s}");
        assert_eq!(s["env"]["ANTHROPIC_BASE_URL"], "https://mine", "{s}");
        assert!(s["env"].get("ANTHROPIC_API_KEY").is_none(), "{s}");

        // Both sides change one key: a conflict, kept unless forced; a key
        // the default drops is removed (an update, not a deletion).
        let m2 = p.manifest(Some(&m));
        let mut d = read_settings(&src);
        d["model"] = "haiku".into();
        d.as_object_mut().unwrap().shift_remove("theme");
        write_settings(&src, d);
        let p = plan3(&paths, &dst, &m2, false);
        let st = p.settings.as_ref().unwrap();
        assert_eq!(st.conflicts, vec!["model".to_string()]);
        assert_eq!(st.removed, vec!["theme".to_string()]);
        assert_eq!(p.deletes(&dst), 0);
        let p = plan3(&paths, &dst, &m2, true);
        let st = p.settings.as_ref().unwrap();
        assert_eq!(st.forced, vec!["model".to_string()]);
        assert_eq!(st.updated, vec!["model".to_string()]);
        // Nothing to do once synced.
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();
        let m3 = p.manifest(Some(&m2));
        let p = plan3(&paths, &dst, &m3, false);
        assert_eq!(p.actionable(), 0, "{:?}", p.settings);
        assert_eq!(p.status(), Status::default());
    }

    /// A record from before per-key settings holds only the whole file's
    /// hash: an untouched profile takes every default change; an edited
    /// one gets new keys, keys both have otherwise conflict, and a key only
    /// the profile has is kept as a pending proposal (it may be new there,
    /// or one the default dropped; `mcc sync` asks before taking it).
    #[test]
    fn settings_with_a_whole_file_record_are_planned_per_key() {
        let (_d, paths, dst) = setup();
        let src = paths.default_dir.clone();
        write_settings(
            &src,
            serde_json::json!({"model": "opus", "env": {"TAVILY_API_KEY": "t0"}}),
        );
        let mut m = cloned(&paths, &dst);
        m.items.remove(manifest::SETTINGS_ITEM);
        m.settings.clear();
        assert!(m.files.contains_key(SETTINGS_FILE));
        write_settings(
            &src,
            serde_json::json!({"model": "haiku", "env": {"TAVILY_API_KEY": "t0"}}),
        );
        let p = plan3(&paths, &dst, &m, false);
        assert_eq!(
            p.settings.as_ref().unwrap().updated,
            vec!["model".to_string()]
        );

        // Edited in the profile too: the default's new key is still taken.
        write_settings(
            &dst,
            serde_json::json!({"model": "opus", "env": {"TAVILY_API_KEY": "t1", "CODE": "1"}}),
        );
        let mut d = read_settings(&src);
        d["newKey"] = true.into();
        write_settings(&src, d);
        let p = plan3(&paths, &dst, &m, false);
        let st = p.settings.as_ref().unwrap();
        assert_eq!(st.added, vec!["newKey".to_string()]);
        assert_eq!(st.local, vec!["env.CODE".to_string()]);
        assert_eq!(
            st.conflicts,
            vec!["model".to_string(), "env.TAVILY_API_KEY".to_string()]
        );
        // --force gives the profile the default's side of a conflict, but
        // leaves a proposal alone, and holds a shared secret until the
        // user agrees to it (AC3 of #129).
        let forced = plan3(&paths, &dst, &m, true);
        let st = forced.settings.as_ref().unwrap();
        assert_eq!(st.local, vec!["env.CODE".to_string()]);
        assert_eq!(st.forced, vec!["model".to_string()]);
        assert_eq!(st.held, vec!["env.TAVILY_API_KEY".to_string()]);
        assert!(st.conflicts.contains(&"env.TAVILY_API_KEY".to_string()));
        let agreed = BTreeSet::from(["env.TAVILY_API_KEY".to_string()]);
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        let sp = spec(None, &SyncConfig::default()).unwrap();
        let forced = plan_with(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            false,
            &Base {
                manifest: Some(&m),
                force: true,
                secrets: Secrets::HeldExcept(&agreed),
            },
        )
        .unwrap();
        assert_eq!(forced.settings.as_ref().unwrap().forced.len(), 2);
        // Once synced, the record is per key: the conflicts, with no base,
        // stay conflicts; the proposal stays one.
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();
        let m2 = p.manifest(Some(&m));
        assert!(m2.items.contains(manifest::SETTINGS_ITEM));
        assert!(!m2.settings.contains_key("model"));
        assert_eq!(m2.settings["env.CODE"], settings_sync::PROPOSED_BASE);
        let p = plan3(&paths, &dst, &m2, false);
        let st = p.settings.as_ref().unwrap();
        assert!(st.is_empty(), "{st:?}");
        assert_eq!(st.conflicts.len(), 2);
        assert_eq!(st.local, vec!["env.CODE".to_string()]);
        // Once the default has it too, the record holds its real hash.
        let mut d = read_settings(&src);
        d["env"]["CODE"] = "1".into();
        write_settings(&src, d);
        let p = plan3(&paths, &dst, &m2, false);
        let m3 = p.manifest(Some(&m2));
        assert_eq!(
            m3.settings["env.CODE"],
            manifest::hash_json(&serde_json::json!("1"))
        );
        assert_eq!(read_settings(&dst)["env"]["TAVILY_API_KEY"], "t1");
        assert_eq!(read_settings(&dst)["env"]["CODE"], "1");
    }

    /// settings.local.json after upgrading: an older mcc recorded the hash
    /// of the whole file it wrote (the default's, account-bound keys and
    /// all). An edit in the profile alone stays a local edit, a change in
    /// the default alone is an update, both are a conflict.
    #[test]
    fn local_settings_with_a_whole_file_record_are_three_way() {
        let local_action = |p: &Plan| {
            p.changes
                .iter()
                .find(|c| c.rel == Path::new(LOCAL_SETTINGS_FILE))
                .map(|c| c.action)
        };
        let old = r#"{"env":{"ANTHROPIC_API_KEY":"k","A":"1"}}"#;
        let edited = r#"{"env":{"ANTHROPIC_API_KEY":"k","A":"1","B":"2"}}"#;
        let changed = r#"{"env":{"ANTHROPIC_API_KEY":"k","A":"9"}}"#;
        for (profile, default, want) in [
            (old, old, None),
            (edited, old, Some(Action::LocalEdit)),
            (old, changed, Some(Action::Update)),
            (edited, changed, Some(Action::Conflict)),
        ] {
            let (_d, paths, dst) = setup();
            let src = paths.default_dir.join(LOCAL_SETTINGS_FILE);
            std::fs::write(&src, old).unwrap();
            let mut m = cloned(&paths, &dst);
            // As the older mcc copied and recorded it.
            std::fs::write(dst.join(LOCAL_SETTINGS_FILE), profile).unwrap();
            m.files.insert(
                LOCAL_SETTINGS_FILE.into(),
                manifest::hash_file(old.as_bytes()),
            );
            std::fs::write(&src, default).unwrap();
            let p = plan3(&paths, &dst, &m, false);
            assert_eq!(local_action(&p), want, "{profile} / {default}");
            // Kept as it is, it stays what it was on the next plan.
            if want == Some(Action::LocalEdit) {
                let m2 = p.manifest(Some(&m));
                let p = plan3(&paths, &dst, &m2, false);
                assert_eq!(local_action(&p), want);
            }
        }
    }

    #[test]
    fn profile_paths_map_back_to_the_default() {
        let paths = Paths::new("/h".into());
        let rw = Rewriter::new(&paths, &paths.profile_dir("w"), &SyncConfig::default());
        let v = serde_json::json!({"command": "bash /h/.mcc/profiles/w/hooks/x.sh ~/.mcc/profiles/w/skills"});
        assert_eq!(
            rw.to_default(&v).unwrap(),
            serde_json::json!({"command": "bash /h/.claude/hooks/x.sh ~/.claude/skills"})
        );
        // A path the profile doesn't receive from the default stays as is.
        let own = serde_json::json!("~/.mcc/profiles/w/statusline/run.sh");
        assert_eq!(rw.to_default(&own).unwrap(), own);
        // Not another profile's paths, nor a longer name.
        let other = serde_json::json!("/h/.mcc/profiles/w2/hooks/x.sh");
        assert_eq!(rw.to_default(&other).unwrap(), other);
        // Quotes, backslashes and non-ASCII text come back exactly.
        let odd =
            serde_json::json!({"command": "say \"héllo\" \\ é /h/.mcc/profiles/w/hooks/x.sh"});
        assert_eq!(
            rw.to_default(&odd).unwrap(),
            serde_json::json!({"command": "say \"héllo\" \\ é /h/.claude/hooks/x.sh"})
        );
        // A default path the profile would rewrite can't come back exactly.
        let mixed = serde_json::json!("/h/.claude/hooks/a.sh /h/.mcc/profiles/w/hooks/b.sh");
        assert_eq!(rw.to_default(&mixed), None);
    }

    #[test]
    fn deep_merge_semantics() {
        let mut base = serde_json::json!({
            "model": "opus",
            "env": {"A": "1", "B": "2"},
            "permissions": {"allow": ["Read", "Edit"], "deny": ["Bash(rm)"]},
            "statusLine": {"command": "x"}
        })
        .as_object()
        .unwrap()
        .clone();
        let overlay = serde_json::json!({
            "model": "sonnet",
            "env": {"B": null, "C": "3"},
            "permissions": {"allow": ["Bash(ls)"]},
            "statusLine": null,
            "missing": null,
            "new": {"x": 1, "y": null}
        });
        deep_merge(&mut base, overlay.as_object().unwrap());
        assert_eq!(
            Value::Object(base),
            serde_json::json!({
                "model": "sonnet",
                "env": {"A": "1", "C": "3"},
                // Arrays are replaced whole, not concatenated.
                "permissions": {"allow": ["Bash(ls)"], "deny": ["Bash(rm)"]},
                "new": {"x": 1}
            })
        );
    }

    #[test]
    fn overlay_file_wins_over_config_table_and_keeps_nulls() {
        let d = tempfile::tempdir().unwrap();
        assert!(settings_overlay(None, d.path()).unwrap().is_none());
        let table: toml::Table = toml::from_str(
            "model = \"sonnet\"\nwhen = 1979-05-27T07:32:00Z\n[env]\nA = \"1\"\nB = \"2\"\n",
        )
        .unwrap();
        // An empty table is no overlay: settings.json is copied as is.
        assert!(
            settings_overlay(Some(&toml::Table::new()), d.path())
                .unwrap()
                .is_none()
        );
        std::fs::write(
            d.path().join(OVERLAY_FILE),
            r#"{"env": {"B": null, "C": "3"}, "model": "haiku"}"#,
        )
        .unwrap();
        let o = settings_overlay(Some(&table), d.path()).unwrap().unwrap();
        assert_eq!(
            Value::Object(o),
            serde_json::json!({
                "model": "haiku",
                "when": "1979-05-27T07:32:00Z",
                "env": {"A": "1", "B": null, "C": "3"}
            })
        );
        std::fs::write(d.path().join(OVERLAY_FILE), "\"model\"").unwrap();
        assert!(settings_overlay(None, d.path()).is_err());
    }

    #[test]
    fn overlay_applies_to_settings_json_only_after_rewriting() {
        let (_d, paths, dst) = setup();
        std::fs::write(paths.default_dir.join("settings.local.json"), r#"{"a":1}"#).unwrap();
        std::fs::write(
            dst.join(OVERLAY_FILE),
            r#"{"hooks": null, "s": "~/.claude/agents/mine", "a": 2}"#,
        )
        .unwrap();
        let mut cfg = Config::default();
        cfg.profiles.insert(
            "work".into(),
            crate::config::Profile {
                dir: dst.clone(),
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
                settings: Some(toml::from_str("model = \"sonnet\"").unwrap()),
                link: Vec::new(),
                auto_sync: None,
                auth: None,
                api_budget_usd: None,
            },
        );
        let rw = Rewriter::for_profile(&paths, &cfg, &dst).unwrap();
        assert!(rw.has_overlay());
        let sp = spec(Some(&["settings".to_string()]), &cfg.sync).unwrap();
        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            false,
        )
        .unwrap();
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();
        let s: Value =
            serde_json::from_str(&std::fs::read_to_string(dst.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(s["model"], "sonnet");
        assert!(s.get("hooks").is_none(), "{s}");
        // The default's paths are rewritten; the overlay's are taken as is.
        assert_eq!(s["s"], "~/.claude/agents/mine");
        assert_eq!(s["e"], "$HOME/.mcc/profiles/work");
        // settings.local.json is copied as it is.
        assert_eq!(
            std::fs::read_to_string(dst.join("settings.local.json")).unwrap(),
            r#"{"a":1}"#
        );
        // The manifest records the merged result, so the next plan is a no-op.
        let m = p.manifest(None);
        let p2 = plan_with(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            false,
            &Base {
                manifest: Some(&m),
                ..Base::default()
            },
        )
        .unwrap();
        assert_eq!(p2.actionable(), 0, "{:?}", p2.changes);
        assert_eq!(p2.status(), Status::default());
        // Without the overlay, the profile's copy is simply behind.
        let plain = Rewriter::new(&paths, &dst, &cfg.sync);
        let p3 = plan_with(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &plain,
            false,
            &Base {
                manifest: Some(&m),
                ..Base::default()
            },
        )
        .unwrap();
        assert_eq!(p3.count(Action::Update), 1, "{:?}", p3.changes);
    }

    #[test]
    fn extra_cannot_name_the_overlay_file() {
        let cfg = SyncConfig {
            exclude: vec![],
            extra: vec!["settings.mcc.json".into()],
            auto: None,
            ..SyncConfig::default()
        };
        assert!(spec(None, &cfg).is_err());
    }

    #[test]
    fn invalid_default_settings_fail_only_with_an_overlay() {
        let (_d, paths, dst) = setup();
        std::fs::write(paths.default_dir.join("settings.json"), "{oops").unwrap();
        let sp = spec(Some(&["settings".to_string()]), &SyncConfig::default()).unwrap();
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        assert!(
            plan(
                &paths.default_dir,
                &paths.default_json,
                &dst,
                &sp,
                &rw,
                false
            )
            .is_ok()
        );
        std::fs::write(dst.join(OVERLAY_FILE), r#"{"model": "x"}"#).unwrap();
        let rw = Rewriter::for_profile(&paths, &Config::default(), &dst).unwrap();
        let err = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("overlay can't be merged"), "{err}");
    }

    #[test]
    fn overlaid_symlinked_settings_are_written_as_a_file() {
        let (d, paths, dst) = setup();
        let real = d.path().join("dotfiles-settings.json");
        std::fs::rename(paths.default_dir.join("settings.json"), &real).unwrap();
        std::os::unix::fs::symlink(&real, paths.default_dir.join("settings.json")).unwrap();
        let sp = spec(Some(&["settings".to_string()]), &SyncConfig::default()).unwrap();
        // Without an overlay, settings are synced key by key too (#129): a
        // file, so the default's account-bound keys never reach the profile
        // through a link.
        let rw = Rewriter::new(&paths, &dst, &SyncConfig::default());
        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            false,
        )
        .unwrap();
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();
        assert!(!dst.join("settings.json").is_symlink());
        // A link there (as an older mcc copied it) is replaced by the merged
        // result, never written through.
        std::fs::remove_file(dst.join("settings.json")).unwrap();
        std::os::unix::fs::symlink(&real, dst.join("settings.json")).unwrap();
        // With an overlay, the merged result replaces the link (never its target).
        std::fs::write(dst.join(OVERLAY_FILE), r#"{"model": "x"}"#).unwrap();
        let rw = Rewriter::for_profile(&paths, &Config::default(), &dst).unwrap();
        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            false,
        )
        .unwrap();
        assert_eq!(p.count(Action::Update), 1, "{:?}", p.changes);
        apply(&p, &paths.default_dir, &dst, &rw, false).unwrap();
        assert!(!dst.join("settings.json").is_symlink());
        let s: Value =
            serde_json::from_str(&std::fs::read_to_string(dst.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(s["model"], "x");
        assert!(!std::fs::read_to_string(&real).unwrap().contains("model"));
        let p = plan(
            &paths.default_dir,
            &paths.default_json,
            &dst,
            &sp,
            &rw,
            false,
        )
        .unwrap();
        assert_eq!(p.actionable(), 0, "{:?}", p.changes);
    }
}
