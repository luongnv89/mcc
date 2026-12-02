//! `~/.mcc/config.toml`: detected environment, profile registry, sync settings,
//! and the profile each project starts with (`mcc project`, `mcc run`).
//!
//! The file is safe to edit by hand: saving merges the new settings into the
//! file as it is on disk, so comments and formatting survive, and a save that
//! changes nothing leaves the file alone. Commands that write it hold
//! [`lock`] from before they load it until they exit.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::env_detect::EnvInfo;
use crate::error::CliError;
use crate::paths::Paths;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// Legacy: the profile an older `mcc default <alias>` (0.7.0–0.9.x)
    /// pointed plain `claude` and `mcc run` at, through a `claude` function
    /// in the shell's rc file. Still read so mcc can retire it
    /// ([`crate::commands::default::retire_pointer`]): ~/.claude is always
    /// the default profile now, and `mcc default` switches its account.
    /// Left out of the file while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_profile: Option<String>,
    #[serde(default)]
    pub env: Option<EnvInfo>,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default)]
    pub usage: UsageConfig,
    /// `[privacy]`: what `mcc list` and `mcc usage` may show on screen.
    /// Left out of the file while it has its defaults.
    #[serde(default, skip_serializing_if = "PrivacyConfig::is_default")]
    pub privacy: PrivacyConfig,
    /// `[launch]`: what happens when a profile starts. Left out of the file
    /// while it has its defaults.
    #[serde(default, skip_serializing_if = "LaunchConfig::is_default")]
    pub launch: LaunchConfig,
    /// `[statusline]`: the answer to the offer to install the `mcc
    /// statusline` shim in every profile (#154). Left out of the file until
    /// it is answered.
    #[serde(default, skip_serializing_if = "StatuslineConfig::is_default")]
    pub statusline: StatuslineConfig,
    #[serde(default)]
    pub profiles: BTreeMap<String, Profile>,
    /// Project directory (absolute, symlinks resolved) → the profile `mcc run`
    /// starts there first. Left out of the file while empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, Project>,
    /// `[machines.NAME]`: other machines whose usage `mcc usage` shows
    /// next to this one's, read over SSH (#130). Opt-in, and left out of
    /// the file while empty. Checked by `mcc config edit` and before each
    /// use ([`Machine::check`]), never on load: a bad entry must not stop
    /// every command.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub machines: BTreeMap<String, Machine>,
    /// Keys the file sets that mcc doesn't know (a misspelled `[machine]`
    /// for `[machines]`, say), by dotted path, sorted. Serde skips
    /// them, so without this they would be dropped without a word; see
    /// [`Config::unknown_key_warnings`]. Never written.
    #[serde(skip)]
    pub unknown_keys: Vec<String>,
}

/// The top-level keys of config.toml, for the "did you mean" hint of an
/// unknown one ([`Config::unknown_key_warnings`]).
const TOP_LEVEL_KEYS: &[&str] = &[
    "default_profile",
    "env",
    "sync",
    "usage",
    "privacy",
    "launch",
    "statusline",
    "profiles",
    "projects",
    "machines",
];

/// Another machine `mcc usage` reads (`[machines.NAME]`, #130).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    /// What `ssh` connects to: a host name, `user@host`, or a `Host`
    /// alias of your own SSH config (ssh reads it; mcc never does).
    pub host: String,
    /// The `mcc` command there: a full path, since a non-interactive SSH
    /// session may not load the PATH a login shell sets. Unset means `mcc`
    /// on that PATH. Left out of the file while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcc: Option<String>,
}

/// The name `mcc usage` gives this machine next to the configured ones,
/// so no `[machines.NAME]` may take it.
pub const LOCAL_MACHINE: &str = "local";

impl Machine {
    /// Why `[machines.<name>]` can't be used, if it can't: the name
    /// follows the profile-name rules (and isn't [`LOCAL_MACHINE`]); the
    /// host is one word ssh can't read as an option; the mcc path is
    /// absolute or a bare command, never `~/…`, which a quoted word never
    /// expands.
    pub fn check(&self, name: &str) -> std::result::Result<(), String> {
        if crate::validate::check_syntax(name).is_err() || name == LOCAL_MACHINE {
            return Err(format!(
                "\"{name}\" is not a valid machine name: use 1–32 characters, lowercase letters, digits, '-' or '_', starting with a letter (not \"{LOCAL_MACHINE}\", this machine's name)"
            ));
        }
        let host = self.host.as_str();
        if host.is_empty() {
            return Err(
                "host is empty: set it to what `ssh` connects to, e.g. host = \"me@build-box\""
                    .into(),
            );
        }
        if host.starts_with('-') {
            return Err(format!(
                "host \"{host}\" starts with '-', which ssh would read as an option"
            ));
        }
        if host.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!(
                "host {host:?} contains a space or a control character: use a host name, user@host or a Host alias from your SSH config"
            ));
        }
        if let Some(mcc) = &self.mcc {
            if mcc.trim().is_empty() {
                return Err("mcc is empty: leave it out to run `mcc` from the PATH there, or set the full path".into());
            }
            if mcc.starts_with('-') || mcc.chars().any(char::is_control) {
                return Err(format!(
                    "mcc {mcc:?} is not a command: set the full path to mcc on that machine"
                ));
            }
            if mcc.starts_with('~') {
                return Err(format!(
                    "mcc \"{mcc}\" starts with '~', which is not expanded there: set the full path, e.g. \"/home/me/.cargo/bin/mcc\""
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncConfig {
    /// Built-in sync groups to skip (e.g. `["plugins"]`).
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Extra paths (relative to the config dir) to copy verbatim.
    #[serde(default)]
    pub extra: Vec<String>,
    /// Catch profiles up with the default on launch (`[sync] auto`): the
    /// safe part of `mcc sync` only, run by profiles' launchers and
    /// `mcc run`. Unset means on; read it with [`Config::auto_sync`]. Left
    /// out of the file while unset, so existing files stay as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    /// More `settings.json` keys tied to one account (`apiKeyHelper`, or
    /// `env.NAME` for a variable), on top of the built-in ones: sync never
    /// copies them to another profile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub account_keys: Vec<String>,
    /// More `settings.json` keys holding a secret not tied to an account,
    /// on top of the names and values sync recognizes: `mcc sync` asks
    /// before copying them, never showing the value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_keys: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PrivacyConfig {
    /// Show account emails in `mcc list` and `mcc usage` (hidden by default;
    /// `--show-email` / `--hide-email` override it for one run). Unset
    /// means hidden; read it with [`Config::show_email`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_email: Option<bool>,
}

impl PrivacyConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LaunchConfig {
    /// Print a one-line banner on stderr when a profile starts from its
    /// launcher or `mcc run`: its name in its color, its label and its
    /// cached usage, e.g. `▶ work · Acme · 5h 42%`. Off by default; only
    /// when stderr is a terminal, and never from the network.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub banner: bool,
}

impl LaunchConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StatuslineConfig {
    /// The answer to "install the mcc statusline in every profile?", asked
    /// once by `mcc doctor` or `mcc add` at a terminal: `true` (also set by
    /// `mcc statusline install --all-profiles`) or `false` (also set by
    /// `mcc statusline uninstall`). Answered, it is never asked again.
    /// Unset until then: a run with no one to ask records nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_profiles: Option<bool>,
    /// When `all_profiles` was answered (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_profiles_answered_at: Option<String>,
}

impl StatuslineConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageConfig {
    /// The setting's old home, `[usage] show_email`, still read: [`Config::load`]
    /// moves `true` to `[privacy]`, and a `false` loads the same as unset.
    /// Never written.
    #[serde(default, skip_serializing)]
    pub show_email: Option<bool>,
    /// Look usage up live: read each profile's OAuth token and ask
    /// Anthropic's usage endpoint. Off by default, which reads only the
    /// rate limits `mcc statusline` caches. Left out of the file while off,
    /// so existing files stay as they are.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live: bool,
    /// When the live-lookup disclosure was shown (RFC 3339); it is shown
    /// once. Left out of the file until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_disclosed_at: Option<String>,
    /// When the Devin live-lookup disclosure was shown (RFC 3339): the
    /// first time `live = true` looked Devin's usage up. Left out of the
    /// file until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devin_disclosed_at: Option<String>,
    /// How many days before a profile's login runs out `mcc usage` warns
    /// about it. Unset means [`crate::usage::LOGIN_WARN_DAYS`]; read it with
    /// [`UsageConfig::login_warn_days`]. Left out of the file while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_warn_days: Option<u32>,
    /// The order `mcc usage` sorts its rows in when `--sort` isn't given:
    /// `name`, `five-hour`, `five-hour-reset`, `weekly` or
    /// `weekly-reset`. Unset means [`crate::usage::SortOrder::DEFAULT`]
    /// (weekly usage, least to most); read it with [`UsageConfig::sort`].
    /// A string, not the enum, so a hand-edited value that isn't one
    /// still loads — `mcc config edit`'s check reports it, and
    /// [`UsageConfig::sort`] falls back to the default. Left out of the
    /// file while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    /// When the note about reading other machines over SSH (#130) was
    /// shown (RFC 3339): the first `mcc usage` that read `[machines]`.
    /// Left out of the file until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machines_disclosed_at: Option<String>,
}

impl UsageConfig {
    /// The login-expiry warning window in days: as set, held to
    /// 1..=[`crate::usage::LOGIN_WARN_DAYS_MAX`], else the default.
    pub fn login_warn_days(&self) -> u32 {
        self.login_warn_days
            .unwrap_or(crate::usage::LOGIN_WARN_DAYS)
            .clamp(1, crate::usage::LOGIN_WARN_DAYS_MAX)
    }

    /// The order `mcc usage` sorts rows in with no `--sort`: the
    /// configured `[usage] sort` when it names one, else
    /// [`crate::usage::SortOrder::DEFAULT`].
    pub fn sort(&self) -> crate::usage::SortOrder {
        self.sort
            .as_deref()
            .and_then(crate::usage::SortOrder::named)
            .unwrap_or(crate::usage::SortOrder::DEFAULT)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub dir: PathBuf,
    /// "clone" or "fresh".
    pub mode: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapper: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rc_file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync: Option<String>,
    /// Share this profile's sessions (`projects/`) with the other sharing
    /// profiles. Off by default and left out of the file while off. Set it
    /// with `mcc share <alias>` (which also links the directory and prints
    /// the terms-of-service note); editing the key by hand does nothing alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub share_sessions: bool,
    /// When the full session-sharing note was first shown for this profile
    /// (RFC 3339). Later `mcc share` / `--mcc-share` runs print a one-line
    /// reminder instead. Left out of the file until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_note_acknowledged_at: Option<String>,
    /// The sharing group whose store this profile's `projects/` links to
    /// (`mcc share <alias> --group <name>`). Unset means the default group,
    /// whose store is the one every sharing profile used before groups
    /// existed (`~/.mcc/shared/projects`). Left out of the file while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_group: Option<String>,
    /// When sharing across organizations was confirmed for this profile
    /// (`mcc share <alias> --allow-cross-org`, RFC 3339). Cleared when the
    /// profile stops sharing. Left out of the file while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_cross_org_allowed_at: Option<String>,
    /// A short label for the account, such as "personal" or the work
    /// organization, asked by `mcc add` (or `--label`). Left out of the file
    /// while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The profile's color, one of `ui::PROFILE_COLORS` (`mcc add --color`,
    /// `mcc config set profiles.ALIAS.color`): `mcc list`, `mcc run` and the
    /// `mcc statusline --prefix` segment show the profile's name in it. Left
    /// out of the file while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// The account `mcc add` saw after logging in, as `[profiles.ALIAS.account]`.
    /// Left out of the file until then (`--no-login`, or a profile added
    /// before mcc recorded it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    /// A settings overlay, `[profiles.ALIAS.settings]`: deep-merged onto the
    /// default's `settings.json` whenever clone or sync writes this
    /// profile's copy (see `copy::settings_overlay`). Left out of the file
    /// while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<toml::Table>,
    /// Sync items in link mode (`mcc link <alias> <item>`): the profile has
    /// a symlink to the default's copy instead of a copy of its own, and
    /// `mcc sync` leaves it alone. Off for every item by default, and left
    /// out of the file while empty. Editing the key by hand does nothing
    /// alone: `mcc link` creates (or removes) the symlink. `"plugins"` is
    /// the exception: no symlink, the profile's launcher sets
    /// `CLAUDE_CODE_PLUGIN_CACHE_DIR` instead (see `crate::plugins`); a clone
    /// gets it unless `mcc add --copy-plugins`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub link: Vec<String>,
    /// Catch this profile up with the default on launch (`[sync] auto`
    /// applies to it). Unset means on; `false` turns it off for this
    /// profile alone. Read it with [`Config::auto_sync`]. Left out of the
    /// file while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_sync: Option<bool>,
    /// How the profile authenticates when not with a Claude subscription
    /// login: `"api_key"` for a profile `mcc add --api-key-…` created, whose
    /// `settings.json` has an `apiKeyHelper` (#132). Left out of the file
    /// for subscription profiles. Read it with [`Profile::is_api_key`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<AuthKind>,
    /// An API-key profile's monthly budget in US dollars, entered by the
    /// user (`mcc add --budget`, `mcc config set
    /// profiles.ALIAS.api_budget_usd`): shown against its estimated spend.
    /// mcc can't read a Console spend limit (see docs/api-key-profiles.md).
    /// Left out of the file while unset.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_budget"
    )]
    pub api_budget_usd: Option<f64>,
}

/// How a profile authenticates, beside a Claude subscription login.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    /// An Anthropic API key, delivered by `apiKeyHelper` (#132).
    ApiKey,
}

impl Profile {
    /// Whether the profile authenticates with an API key: registered so
    /// (`auth = "api_key"`), or its `settings.json` gives Claude Code a key
    /// ([`settings_use_api_key`]), which still tells after an older mcc
    /// dropped `auth` on save.
    pub fn is_api_key(&self) -> bool {
        self.auth == Some(AuthKind::ApiKey) || settings_use_api_key(&self.dir)
    }
}

/// Whether the `settings.json` in config dir `dir` gives Claude Code an API
/// key, which it uses before a subscription login: an `apiKeyHelper`, or
/// `env.ANTHROPIC_API_KEY`. `false` when the file is missing or unreadable.
pub fn settings_use_api_key(dir: &Path) -> bool {
    let Some(settings) = std::fs::read(dir.join("settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
    else {
        return false;
    };
    let set =
        |v: Option<&serde_json::Value>| v.and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty());
    set(settings.get("apiKeyHelper")) || set(settings.pointer("/env/ANTHROPIC_API_KEY"))
}

/// An API budget in US dollars: a finite number, 0 or more. The message
/// names what is wrong, never repeats the value.
pub fn check_budget(usd: f64) -> std::result::Result<f64, String> {
    if usd.is_finite() && usd >= 0.0 {
        Ok(usd)
    } else {
        Err("the budget must be a number of US dollars, 0 or more".into())
    }
}

/// `--budget`, as clap reads it: [`check_budget`] on a number.
pub fn parse_budget(text: &str) -> std::result::Result<f64, String> {
    let usd: f64 = text
        .trim()
        .parse()
        .map_err(|_| "the budget must be a number of US dollars, 0 or more".to_string())?;
    check_budget(usd)
}

/// `api_budget_usd` as the config file has it: an integer or a float that
/// passes [`check_budget`], so a hand-edited `nan`, `inf` or negative
/// budget makes the file invalid instead of reaching the output.
fn de_budget<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<f64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Number {
        Int(i64),
        Float(f64),
    }
    let usd = match Option::<Number>::deserialize(d)? {
        None => return Ok(None),
        Some(Number::Int(i)) => i as f64,
        Some(Number::Float(f)) => f,
    };
    check_budget(usd)
        .map(Some)
        .map_err(|m| serde::de::Error::custom(format!("api_budget_usd: {m}")))
}

/// A Claude Code account, as its state file (`oauthAccount` in
/// `.claude.json`) or `claude auth status` describes it. Every field is
/// optional: older Claude Code versions report less, and a field that is
/// unknown is left out of the file.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Account {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Claude Code's `accountUuid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_uuid: Option<String>,
    /// Claude Code's `organizationType`, such as `claude_max` (a personal
    /// plan) or `claude_team`. Personal plans have an organization too, so
    /// this is what tells them from a work organization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_type: Option<String>,
    /// When mcc recorded it (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
}

impl Account {
    /// True when neither an email nor an account UUID is known, so the
    /// account can't be told apart from any other.
    pub fn is_anonymous(&self) -> bool {
        self.email.is_none() && self.uuid.is_none()
    }

    /// True when an organization (name or UUID) is known.
    pub fn has_org(&self) -> bool {
        self.organization.is_some() || self.organization_uuid.is_some()
    }

    /// What kind of account this is, for the session-sharing guard.
    pub fn kind(&self) -> AccountKind {
        if self.is_anonymous() && !self.has_org() {
            return AccountKind::Unknown;
        }
        if !self.has_org() {
            return AccountKind::Personal;
        }
        match self
            .organization_type
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("claude_free" | "claude_pro" | "claude_max" | "free" | "pro" | "max") => {
                AccountKind::Personal
            }
            Some("claude_team" | "claude_enterprise" | "team" | "enterprise") => {
                AccountKind::Organization
            }
            _ => AccountKind::Unclassified,
        }
    }

    /// How this account's organization compares with `other`'s: equal
    /// organization UUIDs when both are known, else equal names (ignoring
    /// case). Two accounts without any organization are both personal, so
    /// the same; one with and one without are different. Anything that
    /// can't be compared (a UUID on one side, only a name on the other) is
    /// [`OrgMatch::Unknown`].
    pub fn org_match(&self, other: &Account) -> OrgMatch {
        if let (Some(a), Some(b)) = (&self.organization_uuid, &other.organization_uuid) {
            return if a == b {
                OrgMatch::Same
            } else {
                OrgMatch::Different
            };
        }
        if let (Some(a), Some(b)) = (&self.organization, &other.organization) {
            return if a.eq_ignore_ascii_case(b) {
                OrgMatch::Same
            } else {
                OrgMatch::Different
            };
        }
        match (self.has_org(), other.has_org()) {
            (false, false) => OrgMatch::Same,
            (true, false) | (false, true) => OrgMatch::Different,
            (true, true) => OrgMatch::Unknown,
        }
    }

    /// The same login in the same organization: what makes two profiles
    /// share one set of usage limits. The same login in another
    /// organization (a personal plan and a work seat) is not a duplicate.
    pub fn same_seat(&self, other: &Account) -> bool {
        self.same_login(other) && self.org_match(other) != OrgMatch::Different
    }

    /// The same login: equal account UUIDs when both are known, else equal
    /// emails (ignoring case). Unknown never matches. The organization is
    /// not compared; see [`Account::same_seat`].
    pub fn same_login(&self, other: &Account) -> bool {
        match (&self.uuid, &other.uuid) {
            (Some(a), Some(b)) => a == b,
            _ => match (&self.email, &other.email) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            },
        }
    }

    /// Fill the fields this one lacks from `recorded` when it describes the
    /// same login, or when this one can't be told apart (no email, no UUID).
    pub fn or_recorded(self, recorded: Option<Account>) -> Account {
        match recorded {
            Some(r) if self.is_anonymous() || self.same_login(&r) => self.or(r),
            _ => self,
        }
    }

    /// Fill the fields this one lacks from `other`. The organization fields
    /// are taken from `other` only when this one knows no organization at
    /// all, or the same one ([`OrgMatch::Same`]): mixing two organizations'
    /// fields (one's UUID with the other's type) could make a work seat look
    /// like a personal plan, defeating the session-sharing guard.
    pub fn or(self, other: Account) -> Account {
        let inherit_org = !self.has_org() || self.org_match(&other) == OrgMatch::Same;
        let (organization, organization_uuid, organization_type) = if inherit_org {
            (
                self.organization.or(other.organization),
                self.organization_uuid.or(other.organization_uuid),
                self.organization_type.or(other.organization_type),
            )
        } else {
            (
                self.organization,
                self.organization_uuid,
                self.organization_type,
            )
        };
        Account {
            email: self.email.or(other.email),
            uuid: self.uuid.or(other.uuid),
            organization,
            organization_uuid,
            organization_type,
            recorded_at: self.recorded_at.or(other.recorded_at),
        }
    }
}

/// Whether launches catch a profile up with the default ([`Config::auto_sync`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoSync {
    On,
    /// `[sync] auto = false`.
    OffForAll,
    /// `profiles.<alias>.auto_sync = false`.
    OffForProfile,
}

impl AutoSync {
    pub fn is_on(self) -> bool {
        self == AutoSync::On
    }
}

/// What kind of account a profile is logged in to ([`Account::kind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountKind {
    /// A work organization: Team or Enterprise.
    Organization,
    /// A personal plan (Free, Pro, Max), or an account without any
    /// organization.
    Personal,
    /// In an organization whose type is unknown (not recorded, or a type
    /// mcc doesn't know): it may be a work organization.
    Unclassified,
    /// No account known: never logged in, or `--no-login`.
    Unknown,
}

/// How two accounts' organizations compare ([`Account::org_match`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrgMatch {
    Same,
    Different,
    /// Not enough is known to tell.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Project {
    /// An mcc profile's name, or `default` for ~/.claude.
    pub profile: String,
    /// The other profiles `mcc run` may offer when `profile` is at its limit
    /// (`mcc project set --allow`), by name. Left out of the file while empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
}

impl Project {
    /// A project that starts `profile` and also allows `allow`: each name
    /// once, in order, and never `profile` itself.
    pub fn new(profile: &str, allow: impl IntoIterator<Item = String>) -> Self {
        let mut list: Vec<String> = Vec::new();
        for name in allow {
            if name != profile && !list.contains(&name) {
                list.push(name);
            }
        }
        Self {
            profile: profile.to_string(),
            allow: list,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut cfg = Self::parse(&text).map_err(|e| -> anyhow::Error {
            CliError::input(format!(
                "{} is not valid mcc config: {}",
                path.display(),
                e.message()
            ))
            .hint("fix the file by hand, or move it away and run `mcc init --force`".to_string())
            .into()
        })?;
        // `[usage] show_email = true` from before `[privacy]`: honored, and
        // moved to `[privacy]` by the next save. `[privacy]` wins when set.
        if cfg.usage.show_email.take() == Some(true) && cfg.privacy.show_email.is_none() {
            cfg.privacy.show_email = Some(true);
        }
        Ok(cfg)
    }

    /// Config text as `toml::from_str` reads it, plus the keys it skipped
    /// ([`Config::unknown_keys`]).
    pub fn parse(text: &str) -> std::result::Result<Self, toml::de::Error> {
        let mut unknown = Vec::new();
        let de = toml::Deserializer::parse(text)?;
        let mut cfg: Self = serde_ignored::deserialize(de, |path| unknown.push(path.to_string()))?;
        cfg.unknown_keys = unknown;
        Ok(cfg)
    }

    /// One warning per key mcc doesn't know, naming the top-level key it
    /// probably meant when one is close: `[machine.lab]` gets "did you mean
    /// `machines`?". Empty when every key is known.
    pub fn unknown_key_warnings(&self, file: &str) -> Vec<String> {
        self.unknown_keys
            .iter()
            .map(|key| {
                let hint = (!key.contains('.'))
                    .then(|| {
                        TOP_LEVEL_KEYS
                            .iter()
                            .map(|k| (strsim::damerau_levenshtein(key, k), k))
                            .filter(|(d, _)| *d <= 2)
                            .min()
                            .map(|(_, k)| format!(" — did you mean `{k}`?"))
                    })
                    .flatten()
                    .unwrap_or_default();
                format!(
                    "{file}: mcc doesn't know the setting `{key}`, so it ignores it and drops it the next time it saves the file{hint}"
                )
            })
            .collect()
    }

    /// Whether launches catch the profile `alias` up with the default
    /// (`[sync] auto` and `profiles.<alias>.auto_sync`, both on unless set
    /// to false), and which setting turned it off. For a name that is not
    /// an mcc profile (the default), only `[sync] auto` counts.
    pub fn auto_sync(&self, alias: &str) -> AutoSync {
        self.auto_sync_of(self.profiles.get(alias))
    }

    /// [`Config::auto_sync`] for `profile` (`None`: the default, or a
    /// profile not registered yet).
    pub fn auto_sync_of(&self, profile: Option<&Profile>) -> AutoSync {
        if self.sync.auto == Some(false) {
            AutoSync::OffForAll
        } else if profile.and_then(|p| p.auto_sync) == Some(false) {
            AutoSync::OffForProfile
        } else {
            AutoSync::On
        }
    }

    /// Whether account emails are shown (`[privacy] show_email`; hidden by
    /// default).
    pub fn show_email(&self) -> bool {
        self.privacy.show_email.unwrap_or(false)
    }

    /// Write the config to `path`, merged into the file already there so
    /// its comments and formatting are kept. Nothing is written when the
    /// result is the file as it is.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let body = toml::to_string_pretty(self).context("serializing config")?;
        let current = match std::fs::read_to_string(path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        // A file that doesn't parse (or is empty) is written afresh.
        let merged = current
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .and_then(|t| t.parse::<toml_edit::DocumentMut>().ok())
            .map(|mut doc| -> Result<String> {
                let new: toml_edit::DocumentMut =
                    body.parse().context("re-reading the serialized config")?;
                merge_table(doc.as_table_mut(), new.as_table());
                Ok(doc.to_string())
            })
            .transpose()?;
        let text = merged.unwrap_or_else(|| {
            format!("# mcc configuration — managed by `mcc`; safe to edit by hand.\n\n{body}")
        });
        if current.as_deref() == Some(text.as_str()) {
            return Ok(());
        }
        crate::fsutil::write_atomic(path, text.as_bytes())
    }

    /// Exchange `a` and `b` in the project defaults and allow lists (`mcc
    /// default`, when the projects follow the accounts that trade places).
    /// Returns how many projects changed.
    pub fn swap_project_profiles(&mut self, a: &str, b: &str) -> usize {
        let swap = |name: &mut String| {
            if name == a {
                *name = b.to_string();
            } else if name == b {
                *name = a.to_string();
            }
        };
        let mut n = 0;
        for p in self.projects.values_mut() {
            let before = (p.profile.clone(), p.allow.clone());
            swap(&mut p.profile);
            p.allow.iter_mut().for_each(swap);
            if (&p.profile, &p.allow) != (&before.0, &before.1) {
                n += 1;
            }
        }
        n
    }

    /// Point the project defaults naming `old` at `new` (`mcc rename`).
    /// Returns how many changed.
    pub fn rename_project_defaults(&mut self, old: &str, new: &str) -> usize {
        let mut n = 0;
        for p in self.projects.values_mut().filter(|p| p.profile == old) {
            p.profile = new.to_string();
            n += 1;
        }
        n
    }

    /// Rename `old` to `new` in the projects' allow lists (`mcc rename`).
    /// Returns how many changed.
    pub fn rename_in_allow_lists(&mut self, old: &str, new: &str) -> usize {
        let mut n = 0;
        for p in self.projects.values_mut() {
            if p.allow.iter().any(|a| a == old) {
                let allow = std::mem::take(&mut p.allow)
                    .into_iter()
                    .map(|a| if a == old { new.to_string() } else { a });
                *p = Project::new(&p.profile, allow);
                n += 1;
            }
        }
        n
    }

    /// Remove `alias` from the projects' allow lists (`mcc delete`); the
    /// projects stay. Returns the directories of those that changed.
    pub fn remove_from_allow_lists(&mut self, alias: &str) -> Vec<String> {
        let mut changed = Vec::new();
        for (dir, p) in &mut self.projects {
            if p.allow.iter().any(|a| a == alias) {
                p.allow.retain(|a| a != alias);
                changed.push(dir.clone());
            }
        }
        changed
    }

    /// Remove the project defaults naming `alias` (`mcc delete`). Returns
    /// their project directories.
    pub fn remove_project_defaults(&mut self, alias: &str) -> Vec<String> {
        let gone: Vec<String> = self
            .projects
            .iter()
            .filter(|(_, p)| p.profile == alias)
            .map(|(dir, _)| dir.clone())
            .collect();
        for dir in &gone {
            self.projects.remove(dir);
        }
        gone
    }
}

/// Make `old` hold what `new` holds, changing only what differs: kept keys
/// keep their comments, formatting and order, removed keys go, new keys are
/// appended. A hand-written `key = false` that serde leaves out (a
/// `skip_serializing_if = "Not::not"` bool) is kept: it loads the same as
/// the key being absent, and the user may have written it on purpose.
fn merge_table(old: &mut toml_edit::Table, new: &toml_edit::Table) {
    use toml_edit::Item;
    old.retain(|k, v| {
        new.contains_key(k) || v.as_value().and_then(toml_edit::Value::as_bool) == Some(false)
    });
    for (key, new_item) in new.iter() {
        match (old.get_mut(key), new_item) {
            (Some(Item::Table(o)), Item::Table(n)) => merge_table(o, n),
            (Some(Item::Value(o)), Item::Value(n)) => merge_value(o, n.clone()),
            // A table written inline by hand stays inline.
            (Some(Item::Value(o @ toml_edit::Value::InlineTable(_))), Item::Table(n)) => {
                merge_value(
                    o,
                    toml_edit::Value::InlineTable(n.clone().into_inline_table()),
                )
            }
            (Some(slot), _) => *slot = unpositioned(new_item.clone()),
            (None, _) => {
                old.insert(key, unpositioned(new_item.clone()));
            }
        }
    }
}

/// Replace `old` with `new` unless they are equal, keeping `old`'s
/// surrounding whitespace and trailing comment.
fn merge_value(old: &mut toml_edit::Value, mut new: toml_edit::Value) {
    if same_value(old, &new) {
        return;
    }
    *new.decor_mut() = old.decor().clone();
    *old = new;
}

/// Equal as data, whatever the formatting.
fn same_value(a: &toml_edit::Value, b: &toml_edit::Value) -> bool {
    use toml_edit::Value as V;
    match (a, b) {
        (V::String(x), V::String(y)) => x.value() == y.value(),
        (V::Integer(x), V::Integer(y)) => x.value() == y.value(),
        (V::Float(x), V::Float(y)) => x.value().to_bits() == y.value().to_bits(),
        (V::Boolean(x), V::Boolean(y)) => x.value() == y.value(),
        (V::Datetime(x), V::Datetime(y)) => x.value() == y.value(),
        (V::Array(x), V::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(a, b)| same_value(a, b))
        }
        (V::InlineTable(x), V::InlineTable(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| same_value(v, w)))
        }
        _ => false,
    }
}

/// `item` with its tables' positions cleared, so they print after the
/// tables they are appended to rather than where they were in the
/// serialized config.
fn unpositioned(mut item: toml_edit::Item) -> toml_edit::Item {
    fn clear(t: &mut toml_edit::Table) {
        t.set_position(None);
        for (_, item) in t.iter_mut() {
            if let toml_edit::Item::Table(t) = item {
                clear(t);
            }
        }
    }
    if let toml_edit::Item::Table(t) = &mut item {
        clear(t);
    }
    item
}

/// An exclusive advisory lock on `~/.mcc/.lock`, held until dropped (or the
/// process exits). Every command that writes the config takes it before
/// loading the config, so concurrent runs never lose each other's changes.
#[derive(Debug)]
pub struct ConfigLock {
    _file: File,
}

/// Take the config lock, waiting (and saying so) while another mcc command
/// holds it.
pub fn lock(paths: &Paths) -> Result<ConfigLock> {
    let path = &paths.lock_file;
    let file = open_lock_file(path)?;
    if let Err(e) = flock(&file, libc::LOCK_EX | libc::LOCK_NB) {
        if e.kind() != std::io::ErrorKind::WouldBlock {
            return Err(e).with_context(|| format!("locking {}", path.display()));
        }
        crate::ui::info(&format!(
            "waiting for another mcc command to finish (it holds {})",
            paths.display(path)
        ));
        flock(&file, libc::LOCK_EX).with_context(|| format!("locking {}", path.display()))?;
    }
    Ok(ConfigLock { _file: file })
}

/// Take the config lock only if it is free: `None` (at once, silently)
/// while another mcc command holds it. For work that is skipped rather than
/// waited for, such as the catch-up a launch runs.
pub fn try_lock(paths: &Paths) -> Result<Option<ConfigLock>> {
    let path = &paths.lock_file;
    let file = open_lock_file(path)?;
    match flock(&file, libc::LOCK_EX | libc::LOCK_NB) {
        Ok(()) => Ok(Some(ConfigLock { _file: file })),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
        Err(e) => Err(e).with_context(|| format!("locking {}", path.display())),
    }
}

/// An exclusive advisory lock on a file other than the config lock (such
/// as a profile's `refresh.lock`, #106), held until dropped (or the process
/// exits).
#[derive(Debug)]
pub(crate) struct FileLock {
    _file: File,
}

/// Lock `path` (created when missing, with its directory) only if it is
/// free: `None` at once while another process holds it. Never waits.
pub(crate) fn try_lock_file(path: &Path) -> Result<Option<FileLock>> {
    let file = open_lock_file(path)?;
    match flock(&file, libc::LOCK_EX | libc::LOCK_NB) {
        Ok(()) => Ok(Some(FileLock { _file: file })),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
        Err(e) => Err(e).with_context(|| format!("locking {}", path.display())),
    }
}

fn open_lock_file(path: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))
}

/// `flock(2)` on `file`, retried when a signal interrupts it.
fn flock(file: &File, op: libc::c_int) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    loop {
        // SAFETY: flock only reads the descriptor, which `file` keeps open.
        if unsafe { libc::flock(file.as_raw_fd(), op) } == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.sync.exclude = vec!["plugins".into()];
        cfg.sync.account_keys = vec!["env.MY_ORG_KEY".into()];
        cfg.privacy.show_email = Some(true);
        cfg.profiles.insert(
            "work".into(),
            Profile {
                dir: "/h/.mcc/profiles/work".into(),
                mode: "clone".into(),
                created_at: "2026-10-10T00:00:00+02:00".into(),
                wrapper: Some("/h/.local/bin/work".into()),
                rc_file: Some("/h/.zshrc".into()),
                last_sync: None,
                share_sessions: true,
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
        cfg.save(&path).unwrap();
        let back = Config::load(&path).unwrap();
        assert_eq!(back.profiles, cfg.profiles);
        assert_eq!(back.sync.exclude, vec!["plugins".to_string()]);
        assert_eq!(back.sync.account_keys, vec!["env.MY_ORG_KEY".to_string()]);
        assert!(back.sync.secret_keys.is_empty());
        // Unset lists stay out of the file.
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("secret_keys")
        );
        assert!(back.show_email());
    }

    /// Keys mcc doesn't know are listed by path, the rest of the file
    /// still loads, and a near-miss top-level key gets a "did you mean".
    #[test]
    fn unknown_keys_are_listed_with_a_hint() {
        let cfg = Config::parse(
            "[usage]\nlive = true\nlivee = true\n\n\
             [machine.lab]\nhost = \"lab\"\n\n\
             [machines.box]\nhost = \"box\"\nhots = \"x\"\n\n\
             [nothing_like_it]\n",
        )
        .unwrap();
        assert!(cfg.usage.live);
        assert_eq!(cfg.machines["box"].host, "box");
        assert_eq!(
            cfg.unknown_keys,
            [
                "machine",
                "machines.box.hots",
                "nothing_like_it",
                "usage.livee"
            ]
        );
        let warnings = cfg.unknown_key_warnings("~/.mcc/config.toml");
        assert_eq!(warnings.len(), 4);
        assert!(warnings[0].contains("`machine`"), "{}", warnings[0]);
        assert!(
            warnings[0].ends_with("did you mean `machines`?"),
            "{}",
            warnings[0]
        );
        // No guess for a nested key or a name close to nothing.
        for w in &warnings[1..] {
            assert!(!w.contains("did you mean"), "{w}");
        }
    }

    /// A file mcc wrote itself has no unknown keys, so no warning.
    #[test]
    fn a_saved_config_has_no_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.machines.insert(
            "lab".into(),
            Machine {
                host: "lab".into(),
                mcc: Some("/opt/mcc".into()),
            },
        );
        cfg.privacy.show_email = Some(true);
        cfg.statusline.all_profiles = Some(false);
        cfg.statusline.all_profiles_answered_at = Some("2026-12-02T10:00:00+01:00".into());
        cfg.save(&path).unwrap();
        let back = Config::load(&path).unwrap();
        assert!(back.unknown_keys.is_empty(), "{:?}", back.unknown_keys);
        assert_eq!(back.statusline, cfg.statusline);
        for key in toml::from_str::<toml::Table>(&std::fs::read_to_string(&path).unwrap())
            .unwrap()
            .keys()
        {
            assert!(TOP_LEVEL_KEYS.contains(&key.as_str()), "{key}");
        }
    }

    /// A config written before session sharing existed: loads with sharing
    /// off, and saving it again writes the same bytes (no new key).
    #[test]
    fn sharing_off_by_default_and_legacy_file_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let legacy = "# mcc configuration — managed by `mcc`; safe to edit by hand.\n\n\
            [sync]\nexclude = []\nextra = []\n\n\
            [usage]\nshow_email = false\n\n\
            [profiles.work]\ndir = \"/h/.mcc/profiles/work\"\nmode = \"clone\"\n\
            created_at = \"2026-10-10T00:00:00+02:00\"\nwrapper = \"/h/.local/bin/work\"\n\
            rc_file = \"/h/.zshrc\"\n";
        std::fs::write(&path, legacy).unwrap();
        let cfg = Config::load(&path).unwrap();
        assert!(!cfg.profiles["work"].share_sessions);
        cfg.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), legacy);

        let mut cfg = cfg;
        cfg.profiles.get_mut("work").unwrap().share_sessions = true;
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("share_sessions = true"), "{text}");
        assert!(Config::load(&path).unwrap().profiles["work"].share_sessions);
    }

    /// The global default: written before the tables of a file that has
    /// them, read back, and gone again (byte for byte) once cleared.
    #[test]
    fn legacy_default_pointer_is_read_and_removed_on_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let legacy = "# mcc configuration — managed by `mcc`; safe to edit by hand.\n\n\
            [sync]\nexclude = []\nextra = []\n\n\
            [usage]\n\n\
            [profiles.work]\ndir = \"/h/.mcc/profiles/work\"\nmode = \"clone\"\n\
            created_at = \"2026-10-10T00:00:00+02:00\"\n";
        std::fs::write(&path, format!("default_profile = \"work\"\n{legacy}")).unwrap();
        let mut cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.default_profile.as_deref(), Some("work"));
        // Retiring the pointer leaves the file as it was without it.
        cfg.default_profile = None;
        cfg.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), legacy);

        // A fresh file: no key at all while unset.
        let fresh = dir.path().join("fresh.toml");
        Config::default().save(&fresh).unwrap();
        assert!(
            !std::fs::read_to_string(&fresh)
                .unwrap()
                .contains("default_profile")
        );
    }

    #[test]
    fn project_defaults_round_trip_and_follow_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        for (dir, profile) in [
            ("/src/a", "work"),
            ("/src/b", "default"),
            ("/src/c", "work"),
        ] {
            cfg.projects
                .insert(dir.into(), Project::new(profile, Vec::new()));
        }
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("[projects.\"/src/a\"]\nprofile = \"work\"\n"),
            "{text}"
        );
        let mut back = Config::load(&path).unwrap();
        assert_eq!(back.projects, cfg.projects);

        assert_eq!(back.rename_project_defaults("work", "job"), 2);
        assert_eq!(back.projects["/src/a"].profile, "job");
        assert_eq!(back.projects["/src/b"].profile, "default");
        assert_eq!(back.remove_project_defaults("job"), ["/src/a", "/src/c"]);
        assert_eq!(back.projects.keys().collect::<Vec<_>>(), ["/src/b"]);
        assert!(back.remove_project_defaults("nope").is_empty());
    }

    #[test]
    fn swapping_project_profiles_exchanges_defaults_and_allow_lists() {
        let mut cfg = Config::default();
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        cfg.projects
            .insert("/a".into(), Project::new("work", names(&["lab"])));
        cfg.projects
            .insert("/b".into(), Project::new("default", names(&["work"])));
        cfg.projects
            .insert("/c".into(), Project::new("lab", names(&["side"])));
        assert_eq!(cfg.swap_project_profiles("default", "work"), 2);
        assert_eq!(cfg.projects["/a"].profile, "default");
        assert_eq!(cfg.projects["/a"].allow, ["lab"]);
        assert_eq!(cfg.projects["/b"].profile, "work");
        assert_eq!(cfg.projects["/b"].allow, ["default"]);
        assert_eq!(cfg.projects["/c"].profile, "lab");
        // Swapping back restores every entry.
        assert_eq!(cfg.swap_project_profiles("work", "default"), 2);
        assert_eq!(cfg.projects["/a"].profile, "work");
        assert_eq!(cfg.projects["/b"].allow, ["work"]);
    }

    /// A config with project defaults written before allow lists existed:
    /// saving it again writes the same bytes (no `allow` key).
    #[test]
    fn legacy_project_defaults_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let legacy = "# mcc configuration — managed by `mcc`; safe to edit by hand.\n\n\
            [sync]\nexclude = []\nextra = []\n\n\
            [usage]\nshow_email = false\n\n\
            [profiles]\n\n\
            [projects.\"/src/a\"]\nprofile = \"work\"\n";
        std::fs::write(&path, legacy).unwrap();
        let cfg = Config::load(&path).unwrap();
        assert!(cfg.projects["/src/a"].allow.is_empty());
        cfg.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), legacy);
    }

    #[test]
    fn allow_lists_round_trip_and_follow_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Each name once, never the project's own profile.
        let a = Project::new("work", names(&["lab", "work", "lab"]));
        assert_eq!(a.allow, ["lab"]);
        cfg.projects.insert("/src/a".into(), a);
        cfg.projects.insert(
            "/src/b".into(),
            Project::new("default", names(&["lab", "side"])),
        );
        cfg.projects
            .insert("/src/c".into(), Project::new("lab", Vec::new()));
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("[projects.\"/src/a\"]\nprofile = \"work\"\nallow = [\"lab\"]\n"),
            "{text}"
        );
        let mut back = Config::load(&path).unwrap();
        assert_eq!(back.projects, cfg.projects);

        // Renamed in every allow list; a project's own profile drops out.
        assert_eq!(back.rename_in_allow_lists("lab", "work"), 2);
        assert!(back.projects["/src/a"].allow.is_empty());
        assert_eq!(back.projects["/src/b"].allow, ["work", "side"]);
        assert_eq!(back.projects["/src/c"].profile, "lab");
        assert_eq!(back.rename_in_allow_lists("nope", "x"), 0);

        // Removed from the allow lists; the projects stay.
        assert_eq!(back.remove_from_allow_lists("work"), ["/src/b"]);
        assert_eq!(back.projects["/src/b"].allow, ["side"]);
        assert_eq!(back.projects.len(), 3);
        assert!(back.remove_from_allow_lists("nope").is_empty());
    }

    fn work_profile() -> Profile {
        Profile {
            dir: "/h/.mcc/profiles/work".into(),
            mode: "clone".into(),
            created_at: "2026-10-10T00:00:00+02:00".into(),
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
            link: Vec::new(),
            settings: None,
            auto_sync: None,
            auth: None,
            api_budget_usd: None,
        }
    }

    /// Issue #35: a save changes only what differs and keeps the comments
    /// and formatting around it.
    #[test]
    fn save_keeps_comments_and_formatting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.profiles.insert("work".into(), work_profile());
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("[sync]\n", "# sync settings\n[sync]\n")
            .replace("exclude = []", "exclude = [ ]   # nothing skipped")
            .replace("mode = \"clone\"", "mode = \"clone\"  # copied the default");
        std::fs::write(&path, &text).unwrap();

        let mut cfg = Config::load(&path).unwrap();
        cfg.profiles.get_mut("work").unwrap().mode = "fresh".into();
        let mut lab = work_profile();
        lab.dir = "/h/.mcc/profiles/lab".into();
        cfg.profiles.insert("lab".into(), lab);
        cfg.save(&path).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("# sync settings\n[sync]\n"), "{after}");
        assert!(
            after.contains("exclude = [ ]   # nothing skipped"),
            "{after}"
        );
        assert!(
            after.contains("mode = \"fresh\"  # copied the default"),
            "{after}"
        );
        // The new profile is appended after the existing one.
        assert!(after.find("[profiles.work]") < after.find("[profiles.lab]"));
        let back = Config::load(&path).unwrap();
        assert_eq!(back.profiles, cfg.profiles);

        // Removing a profile removes only its table.
        cfg.profiles.remove("lab");
        cfg.save(&path).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(!after.contains("lab"), "{after}");
        assert!(after.contains("# sync settings\n"), "{after}");
    }

    /// A table written inline by hand stays inline.
    #[test]
    fn save_keeps_inline_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "privacy = { show_email = false }\n").unwrap();
        let mut cfg = Config::load(&path).unwrap();
        cfg.privacy.show_email = Some(true);
        cfg.save(&path).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            after.starts_with("privacy = { show_email = true }\n"),
            "{after}"
        );
        assert!(Config::load(&path).unwrap().show_email());
    }

    /// Issue #34: a hand-written `live = false` and its comment survive a
    /// save, while a `live = true` turned off is removed.
    #[test]
    fn save_keeps_hand_written_false() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[privacy]\nshow_email = false\n\n[usage]\n# off for privacy\nlive = false\n",
        )
        .unwrap();
        let mut cfg = Config::load(&path).unwrap();
        cfg.privacy.show_email = Some(true);
        cfg.save(&path).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("show_email = true\n"), "{after}");
        assert!(
            after.contains("# off for privacy\nlive = false\n"),
            "{after}"
        );
        assert!(!Config::load(&path).unwrap().usage.live);

        std::fs::write(&path, "[usage]\nshow_email = false\nlive = true\n").unwrap();
        let mut cfg = Config::load(&path).unwrap();
        assert!(cfg.usage.live);
        cfg.usage.live = false;
        cfg.save(&path).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(!after.contains("live"), "{after}");
    }

    /// Issue #35: a save that changes nothing does not rewrite the file.
    #[test]
    fn save_without_changes_writes_nothing() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.profiles.insert("work".into(), work_profile());
        cfg.save(&path).unwrap();
        let ino = std::fs::metadata(&path).unwrap().ino();
        Config::load(&path).unwrap().save(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), ino);
    }

    /// Issue #39: the label and recorded account round-trip as
    /// `label = …` and a `[profiles.ALIAS.account]` table.
    #[test]
    fn label_and_account_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        let mut work = work_profile();
        work.label = Some("Acme (work)".into());
        work.account = Some(Account {
            email: Some("dev@acme.test".into()),
            uuid: None,
            organization: Some("Acme".into()),
            organization_uuid: Some("org-1".into()),
            organization_type: Some("claude_team".into()),
            recorded_at: Some("2026-10-20T00:00:00+02:00".into()),
        });
        cfg.profiles.insert("work".into(), work);
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("label = \"Acme (work)\"\n"), "{text}");
        assert!(
            text.contains("[profiles.work.account]\nemail = \"dev@acme.test\"\n"),
            "{text}"
        );
        assert!(!text.contains("uuid = \"\""), "{text}");
        assert_eq!(Config::load(&path).unwrap().profiles, cfg.profiles);
    }

    #[test]
    fn same_login_prefers_uuids_then_emails() {
        let a = |email: Option<&str>, uuid: Option<&str>| Account {
            email: email.map(Into::into),
            uuid: uuid.map(Into::into),
            ..Account::default()
        };
        assert!(a(Some("A@x.com"), None).same_login(&a(Some("a@X.com"), None)));
        assert!(!a(Some("a@x.com"), None).same_login(&a(Some("b@x.com"), None)));
        // UUIDs decide when both are known, whatever the emails say.
        assert!(a(Some("a@x.com"), Some("u1")).same_login(&a(Some("b@x.com"), Some("u1"))));
        assert!(!a(Some("a@x.com"), Some("u1")).same_login(&a(Some("a@x.com"), Some("u2"))));
        assert!(a(Some("a@x.com"), Some("u1")).same_login(&a(Some("a@x.com"), None)));
        // Unknown never matches.
        assert!(!a(None, None).same_login(&a(None, None)));
        assert!(a(None, None).is_anonymous());
        assert!(!a(Some("a@x.com"), None).is_anonymous());

        let merged = Account {
            organization: Some("Acme".into()),
            ..a(Some("a@x.com"), None)
        }
        .or(Account {
            organization: Some("Other".into()),
            organization_uuid: Some("org-1".into()),
            ..a(Some("b@x.com"), Some("u1"))
        });
        assert_eq!(merged.email.as_deref(), Some("a@x.com"));
        assert_eq!(merged.uuid.as_deref(), Some("u1"));
        assert_eq!(merged.organization.as_deref(), Some("Acme"));
        // Another organization's fields are never mixed in.
        assert_eq!(merged.organization_uuid, None);
    }

    #[test]
    fn or_recorded_keeps_another_organizations_type_out() {
        // Recorded at `mcc add` as a personal Max plan...
        let recorded = Account {
            email: Some("me@x.com".into()),
            uuid: Some("u1".into()),
            organization: Some("Me".into()),
            organization_uuid: Some("org-x".into()),
            organization_type: Some("claude_max".into()),
            recorded_at: Some("2026-01-01T00:00:00+00:00".into()),
        };
        // ...now on a Team seat whose type `.claude.json` doesn't give.
        let live = Account {
            email: Some("me@x.com".into()),
            uuid: Some("u1".into()),
            organization_uuid: Some("org-y".into()),
            ..Account::default()
        };
        let merged = live.or_recorded(Some(recorded.clone()));
        assert_eq!(merged.organization_uuid.as_deref(), Some("org-y"));
        assert_eq!(merged.organization, None);
        assert_eq!(merged.organization_type, None);
        assert_eq!(merged.kind(), AccountKind::Unclassified);
        // Login fields are still filled.
        assert_eq!(merged.recorded_at, recorded.recorded_at);

        // The same organization: its name and type are filled.
        let same = Account {
            email: Some("me@x.com".into()),
            organization_uuid: Some("org-x".into()),
            ..Account::default()
        }
        .or_recorded(Some(recorded.clone()));
        assert_eq!(same.organization.as_deref(), Some("Me"));
        assert_eq!(same.organization_type.as_deref(), Some("claude_max"));
        assert_eq!(same.uuid.as_deref(), Some("u1"));
        assert_eq!(same.kind(), AccountKind::Personal);

        // No organization known live: the recorded one is taken whole.
        let none = Account {
            email: Some("me@x.com".into()),
            ..Account::default()
        }
        .or_recorded(Some(recorded.clone()));
        assert_eq!(none.organization_uuid.as_deref(), Some("org-x"));
        assert_eq!(none.organization_type.as_deref(), Some("claude_max"));

        // Names decide when UUIDs are missing on one side.
        let by_name = Account {
            email: Some("me@x.com".into()),
            organization: Some("Work".into()),
            ..Account::default()
        }
        .or_recorded(Some(recorded));
        assert_eq!(by_name.organization_uuid, None);
        assert_eq!(by_name.organization_type, None);
        assert_eq!(by_name.kind(), AccountKind::Unclassified);
    }

    #[test]
    fn org_match_prefers_uuids_then_names() {
        let a = |name: Option<&str>, id: Option<&str>| Account {
            email: Some("me@x.com".into()),
            organization: name.map(Into::into),
            organization_uuid: id.map(Into::into),
            ..Account::default()
        };
        use OrgMatch::*;
        assert_eq!(a(None, None).org_match(&a(None, None)), Same);
        assert_eq!(a(Some("Acme"), None).org_match(&a(None, None)), Different);
        assert_eq!(a(None, None).org_match(&a(None, Some("o1"))), Different);
        assert_eq!(
            a(Some("Acme"), None).org_match(&a(Some("ACME"), None)),
            Same
        );
        assert_eq!(
            a(Some("Acme"), None).org_match(&a(Some("Beta"), None)),
            Different
        );
        // UUIDs win over names.
        assert_eq!(
            a(Some("Acme"), Some("o1")).org_match(&a(Some("Acme"), Some("o2"))),
            Different
        );
        assert_eq!(
            a(Some("Old"), Some("o1")).org_match(&a(Some("New"), Some("o1"))),
            Same
        );
        // A UUID on one side and only a name on the other can't be compared.
        assert_eq!(
            a(None, Some("o1")).org_match(&a(Some("Acme"), None)),
            Unknown
        );
    }

    #[test]
    fn kind_tells_personal_plans_from_work_organizations() {
        let a = |org: Option<&str>, ty: Option<&str>| Account {
            email: Some("me@x.com".into()),
            organization_uuid: org.map(Into::into),
            organization_type: ty.map(Into::into),
            ..Account::default()
        };
        use AccountKind::*;
        assert_eq!(Account::default().kind(), Unknown);
        assert_eq!(a(None, None).kind(), Personal);
        // Personal plans have an organization of their own.
        assert_eq!(a(Some("o1"), Some("claude_max")).kind(), Personal);
        assert_eq!(a(Some("o1"), Some("claude_pro")).kind(), Personal);
        assert_eq!(a(Some("o1"), Some("claude_team")).kind(), Organization);
        assert_eq!(
            a(Some("o1"), Some("claude_enterprise")).kind(),
            Organization
        );
        // An organization of unknown type may be a work one.
        assert_eq!(a(Some("o1"), None).kind(), Unclassified);
        assert_eq!(a(Some("o1"), Some("something_new")).kind(), Unclassified);
    }

    #[test]
    fn same_seat_needs_the_same_login_and_organization() {
        let a = |email: &str, org: Option<&str>| Account {
            email: Some(email.into()),
            organization_uuid: org.map(Into::into),
            ..Account::default()
        };
        assert!(a("me@x.com", Some("o1")).same_seat(&a("ME@x.com", Some("o1"))));
        assert!(a("me@x.com", None).same_seat(&a("me@x.com", None)));
        // Personal plan and work seat on one login: not the same seat.
        assert!(!a("me@x.com", None).same_seat(&a("me@x.com", Some("o1"))));
        assert!(!a("me@x.com", Some("o1")).same_seat(&a("me@x.com", Some("o2"))));
        assert!(!a("me@x.com", Some("o1")).same_seat(&a("you@x.com", Some("o1"))));
    }

    #[test]
    fn email_hidden_unless_configured() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[sync]\nexclude = []\n").unwrap();
        assert!(!Config::load(&path).unwrap().show_email());
        std::fs::write(&path, "[privacy]\nshow_email = true\n").unwrap();
        assert!(Config::load(&path).unwrap().show_email());
    }

    /// Issue #57: `[usage] show_email`, the setting's old home, still works,
    /// and a save moves `true` to `[privacy]`; `[privacy]` wins when both
    /// are set.
    #[test]
    fn legacy_usage_show_email_moves_to_privacy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[usage]\nshow_email = true\n").unwrap();
        let cfg = Config::load(&path).unwrap();
        assert!(cfg.show_email());
        cfg.save(&path).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("[privacy]\nshow_email = true\n"), "{after}");
        assert!(!after.contains("[usage]\nshow_email"), "{after}");
        assert!(Config::load(&path).unwrap().show_email());

        // A legacy `false` is the default: it is kept, and no `[privacy]`
        // table is added.
        std::fs::write(&path, "[usage]\nshow_email = false\n").unwrap();
        let cfg = Config::load(&path).unwrap();
        assert!(!cfg.show_email());
        cfg.save(&path).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            after.starts_with("[usage]\nshow_email = false\n"),
            "{after}"
        );
        assert!(!after.contains("privacy"), "{after}");

        std::fs::write(
            &path,
            "[usage]\nshow_email = true\n\n[privacy]\nshow_email = false\n",
        )
        .unwrap();
        assert!(!Config::load(&path).unwrap().show_email());
    }

    /// #124: `[usage] devin_disclosed_at` is left out until it is set, so an
    /// existing file saves byte for byte, and it round-trips once set.
    #[test]
    fn devin_disclosure_round_trips_and_leaves_old_files_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let legacy = "[sync]\nexclude = []\nextra = []\n\n\
            [usage]\nlive = true\nlive_disclosed_at = \"2026-10-01T00:00:00Z\"\n\n\
            [profiles.work]\ndir = \"/h/.mcc/profiles/work\"\nmode = \"clone\"\n\
            created_at = \"2026-10-10T00:00:00+02:00\"\n";
        std::fs::write(&path, legacy).unwrap();
        let mut cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.usage.devin_disclosed_at, None);
        cfg.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), legacy);

        cfg.usage.devin_disclosed_at = Some("2026-11-19T00:00:00Z".into());
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("devin_disclosed_at = \"2026-11-19T00:00:00Z\""),
            "{text}"
        );
        let back = Config::load(&path).unwrap();
        assert_eq!(
            back.usage.devin_disclosed_at.as_deref(),
            Some("2026-11-19T00:00:00Z")
        );
        assert_eq!(
            back.usage.live_disclosed_at.as_deref(),
            Some("2026-10-01T00:00:00Z")
        );
    }

    /// #130: `[machines.NAME]` round-trips, `mcc` only when set, and a
    /// file without machines saves byte for byte (no `[machines]` table).
    #[test]
    fn machines_round_trip_and_stay_out_of_files_without_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let legacy = "# mine\n[sync]\nexclude = []\nextra = []\n\n[usage]\n\n[profiles]\n";
        std::fs::write(&path, legacy).unwrap();
        let mut cfg = Config::load(&path).unwrap();
        assert!(cfg.machines.is_empty());
        cfg.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), legacy);

        cfg.machines.insert(
            "lab".into(),
            Machine {
                host: "me@lab-box".into(),
                mcc: None,
            },
        );
        cfg.machines.insert(
            "build".into(),
            Machine {
                host: "build".into(),
                mcc: Some("/opt/my tools/mcc".into()),
            },
        );
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");
        assert!(
            text.contains("[machines.lab]\nhost = \"me@lab-box\"\n"),
            "{text}"
        );
        assert!(
            text.contains("[machines.build]\nhost = \"build\"\nmcc = \"/opt/my tools/mcc\"\n"),
            "{text}"
        );
        assert_eq!(Config::load(&path).unwrap().machines, cfg.machines);
    }

    #[test]
    fn machine_check_refuses_what_ssh_could_misread() {
        let m = |host: &str, mcc: Option<&str>| Machine {
            host: host.into(),
            mcc: mcc.map(str::to_string),
        };
        assert_eq!(m("me@lab-box", None).check("lab"), Ok(()));
        assert_eq!(m("lab", Some("/opt/my tools/mcc")).check("lab-2"), Ok(()));
        assert_eq!(m("lab", Some("mcc")).check("lab"), Ok(()));
        for host in [
            "",
            "-oProxyCommand=touch /tmp/x",
            "-p22",
            "lab box",
            "lab\tbox",
            "lab\nbox",
            "lab\u{1b}[2J",
            " lab",
        ] {
            assert!(m(host, None).check("lab").is_err(), "{host:?}");
        }
        for mcc in ["", "  ", "~/bin/mcc", "-v", "/bin/mcc\n"] {
            assert!(m("lab", Some(mcc)).check("lab").is_err(), "{mcc:?}");
        }
        for name in ["local", "Lab", "1lab", "lab;x", ""] {
            assert!(m("lab", None).check(name).is_err(), "{name:?}");
        }
    }

    /// #132: `auth` and `api_budget_usd` round-trip, stay out of the file
    /// while unset, and a hand-written budget must be dollars.
    #[test]
    fn api_key_profiles_round_trip_and_others_stay_as_they_were() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.profiles.insert("work".into(), work_profile());
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("auth") && !text.contains("api_budget"),
            "{text}"
        );
        let mut api = work_profile();
        api.auth = Some(AuthKind::ApiKey);
        api.api_budget_usd = Some(12.5);
        cfg.profiles.insert("api".into(), api);
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("auth = \"api_key\"\napi_budget_usd = 12.5"),
            "{text}"
        );
        let back = Config::load(&path).unwrap();
        assert_eq!(back.profiles, cfg.profiles);
        let budget = |v: &str| {
            Config::parse(&format!(
                "[profiles.api]\ndir = \"/x\"\nmode = \"fresh\"\ncreated_at = \"\"\napi_budget_usd = {v}\n"
            ))
            .map(|c| c.profiles["api"].api_budget_usd)
        };
        assert_eq!(budget("40").unwrap(), Some(40.0));
        assert_eq!(budget("0.0").unwrap(), Some(0.0));
        for bad in ["nan", "inf", "-1", "-0.5", "\"10\""] {
            assert!(budget(bad).is_err(), "{bad}");
        }
    }

    /// #132: a profile is an API-key one when registered so, or when its
    /// settings give Claude Code a key (an older mcc may have dropped
    /// `auth`).
    #[test]
    fn api_key_profiles_are_told_by_registry_or_settings() {
        let d = tempfile::tempdir().unwrap();
        let mut p = work_profile();
        p.dir = d.path().to_path_buf();
        assert!(!p.is_api_key());
        std::fs::write(
            d.path().join("settings.json"),
            r#"{"model":"opus","apiKeyHelper":""}"#,
        )
        .unwrap();
        assert!(!p.is_api_key());
        p.auth = Some(AuthKind::ApiKey);
        assert!(p.is_api_key());
        p.auth = None;
        for s in [
            r#"{"apiKeyHelper":"cat /k"}"#,
            r#"{"env":{"ANTHROPIC_API_KEY":"x"}}"#,
        ] {
            std::fs::write(d.path().join("settings.json"), s).unwrap();
            assert!(p.is_api_key(), "{s}");
        }
        assert_eq!(parse_budget(" 50 "), Ok(50.0));
        assert!(parse_budget("-1").is_err() && parse_budget("NaN").is_err());
    }

    #[test]
    fn missing_file_is_default() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::load(&dir.path().join("nope.toml")).unwrap();
        assert!(cfg.profiles.is_empty());
        assert!(cfg.env.is_none());
    }

    #[test]
    fn invalid_file_is_input_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "profiles = 3 = 4").unwrap();
        let err = Config::load(&path).unwrap_err();
        assert_eq!(crate::error::classify(&err).0, crate::error::EXIT_INPUT);
    }
}
