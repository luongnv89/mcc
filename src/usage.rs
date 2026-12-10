//! 5-hour and weekly usage for `mcc list`, `mcc usage` and `mcc run`.
//!
//! By default usage comes from the rate limits `mcc statusline` caches in
//! `~/.mcc/state/<profile>/usage.json` ([`read_all`]): no token is read and
//! nothing touches the network. A window whose `resets_at` has passed is
//! obsolete and dropped; a profile with nothing left shows [`Reason::NoData`].
//!
//! The live lookup ([`fetch_all`]) runs only with `[usage] live = true`, after
//! a one-time [`LIVE_DISCLOSURE`], or for one `mcc usage --all`, which prints
//! its own risk notice each time and saves what it finds to the statusline
//! cache ([`save_to_cache`]). It sends each profile's own OAuth access
//! token — from `<config dir>/.credentials.json`, or the macOS login Keychain —
//! to Anthropic's OAuth usage endpoint, the one Claude Code's `/usage` screen
//! reads. That endpoint is undocumented, so every response field is optional
//! and any failure degrades to an "unavailable" status with a [`Reason`]; it
//! never fails the command.
//!
//! Token hygiene: a token lives only in memory. [`AccessToken`] has a redacted
//! `Debug` and no `Display`; it is never logged, written to disk, or put into
//! a user-facing string, and HTTP errors are reduced to [`Reason`] codes so no
//! raw error text (which could echo headers) is ever surfaced. mcc never
//! refreshes a token itself (it never sends a refresh token, nor calls the
//! OAuth token endpoint): an expired one is reported, not sent. Only `mcc
//! usage --all` then asks Claude Code to refresh it, with one tiny `claude
//! -p` request run as that profile in a project mapped to it, else in a new
//! empty folder, and looks it up again (#106,
//! [`crate::refresh::refresh_expired`]).
//!
//! Login expiry ([`login_times`], #100) is the one narrow exception to "the
//! default reads no token" (#34): plain `mcc usage` reads each profile's
//! `.credentials.json` for one timestamp only, `claudeAiOauth.
//! refreshTokenExpiresAt` (when the login needs a new sign-in). It is parsed
//! into a struct that has no other field, so no token (nor the access token's
//! `expiresAt`) is ever bound, and nothing is sent anywhere. `mcc login
//! --refresh-only`, and `mcc usage --all` for an account whose token it
//! finds expired, additionally read `expiresAt`, the access token's own
//! expiry. The macOS Keychain is consulted for them only where the token
//! lookup may already read it (`[usage] live = true`, `mcc usage --all`) or
//! when the user asks for it (`mcc login`); `MCC_NO_USAGE` turns the read
//! off. What such a read found is saved for plain `mcc usage`, which never
//! runs `security` (#148, [`save_keychain_read`]). mcc still never sends or refreshes a token itself: `mcc login
//! --refresh-only` and `mcc usage --all` ask Claude Code to do it.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::commands::statusline::USAGE_FILE;
use crate::paths::Paths;

pub const DEFAULT_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const BETA: &str = "oauth-2025-04-20";
/// Keychain service of the default profile; other config dirs get a hash suffix.
const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";

/// Printed on stderr the first time `[usage] live = true` makes a command look
/// usage up live; `[usage] live_disclosed_at` records that it was. Not tied to
/// `mcc usage --all`, which prints its own risk notice each time it runs.
pub const LIVE_DISCLOSURE: &str = "⚠ Live usage lookup is on ([usage] live = true in ~/.mcc/config.toml): mcc reads each profile's Claude Code login (its OAuth access token, from .credentials.json or the macOS Keychain) and sends it to Anthropic's undocumented, rate-limited usage endpoint (https://api.anthropic.com/api/oauth/usage). Anthropic says third-party tools may not collect or intermediate Claude.ai credentials (https://code.claude.com/docs/en/legal-and-compliance), so use this at your own discretion. Set live = false to read usage only from the `mcc statusline` cache (`mcc usage --all` still looks it up live, with its own notice). This note is shown once.";

/// Where a [`Usage`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The rate limits `mcc statusline` (or the last `mcc usage --all`) cached.
    Cache,
    /// The OAuth usage endpoint (`[usage] live = true`, or `mcc usage --all`).
    Live,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    Unavailable,
}

/// Printed on stderr the first time `[usage] live = true` makes a command look
/// Devin's usage up live (Devin detected: its CLI login file exists);
/// `[usage] devin_disclosed_at` records that it was. `mcc usage --all` says
/// the same in its own notice each time.
pub const DEVIN_LIVE_DISCLOSURE: &str = "⚠ Live usage lookup is on for Devin too ([usage] live = true in ~/.mcc/config.toml): mcc reads the Devin CLI's login (its session token, from Devin's credentials.toml, which mcc never changes) and sends it to Devin's quota API (https://app.devin.ai/api) to show Devin's daily and weekly usage. The token is never stored or logged by mcc. Set live = false to show only the Devin usage last looked up (`mcc usage --all` still looks it up live, with its own notice). This note is shown once.";

/// Why usage is unavailable. Serialized as snake_case in the `--json` output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// No OAuth access token for the profile (logged out, or an API-key login).
    NotLoggedIn,
    /// The stored token is past its `expiresAt`, or the API rejected it (401).
    TokenExpired,
    /// The API refused the token (403), e.g. one without the profile scope.
    Unauthorized,
    /// HTTP 429.
    RateLimited,
    /// Connection failure or timeout.
    Network,
    /// Any other HTTP status.
    HttpError,
    /// The response was not the expected JSON.
    ParseError,
    /// Not fetched (`--no-usage` / `MCC_NO_USAGE`).
    Disabled,
    /// Nothing current in the statusline cache: never cached (Team or
    /// Enterprise seats, idle profiles, no `mcc statusline`), or every cached
    /// window has reset since.
    NoData,
    /// Devin: nothing current from an earlier lookup, and none made now
    /// (`[usage] live` off; `mcc usage --all` looks it up).
    NotLookedUp,
    /// Devin: the login has no organization (an empty `/organizations`, or
    /// the API's "No organizations found" answer).
    NoOrganizations,
    /// Devin: its credentials file holds no session token.
    MissingToken,
    /// Devin: its credentials file can't be read (permission denied).
    PermissionDenied,
    /// Devin: its credentials file is not UTF-8 text.
    DecodeFailed,
    /// Devin: the quota response had neither a daily nor a weekly window.
    MissingQuota,
}

impl Reason {
    /// Stable code, as in the JSON output.
    pub fn code(self) -> &'static str {
        match self {
            Reason::NotLoggedIn => "not_logged_in",
            Reason::TokenExpired => "token_expired",
            Reason::Unauthorized => "unauthorized",
            Reason::RateLimited => "rate_limited",
            Reason::Network => "network",
            Reason::HttpError => "http_error",
            Reason::ParseError => "parse_error",
            Reason::Disabled => "disabled",
            Reason::NoData => "no_data",
            Reason::NotLookedUp => "not_looked_up",
            Reason::NoOrganizations => "no_organizations",
            Reason::MissingToken => "missing_token",
            Reason::PermissionDenied => "permission_denied",
            Reason::DecodeFailed => "decode_failed",
            Reason::MissingQuota => "missing_quota",
        }
    }

    /// A login that doesn't work (#148): what `mcc login` fixes, not the
    /// network or the usage API.
    pub fn is_login(self) -> bool {
        matches!(
            self,
            Reason::NotLoggedIn | Reason::TokenExpired | Reason::Unauthorized
        )
    }

    /// Human-readable explanation for `mcc list --long` and `mcc usage`.
    pub fn describe(self) -> &'static str {
        match self {
            Reason::NotLoggedIn => "not logged in",
            Reason::TokenExpired => "token expired; start the profile in Claude Code to refresh it",
            Reason::Unauthorized => "this login can't read usage",
            Reason::RateLimited => "rate limited; try again in a minute",
            Reason::Network => "offline or the usage API timed out",
            Reason::HttpError => "unexpected response from the usage API",
            Reason::ParseError => "unrecognized response from the usage API",
            Reason::Disabled => "not fetched: --no-usage or MCC_NO_USAGE",
            Reason::NoData => "no recent usage cached; run /usage in Claude Code",
            Reason::NotLookedUp => "not looked up; `mcc usage --all` looks it up",
            Reason::NoOrganizations => "no organization for this login; pick one at app.devin.ai",
            Reason::MissingToken => {
                "no session token in the credentials file; run `devin auth login`"
            }
            Reason::PermissionDenied => "the credentials file can't be read (permission denied)",
            Reason::DecodeFailed => "the credentials file is not text",
            Reason::MissingQuota => "no daily or weekly quota reported",
        }
    }
}

/// One rate-limit window: percent used and when it resets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub percent: f64,
    #[serde(serialize_with = "ser_time", deserialize_with = "de_time", default)]
    pub resets_at: Option<DateTime<Utc>>,
}

/// How long the weekly window lasts: [`weekly_pace`] reads where in it a
/// sample falls from its reset time.
pub const WEEK: chrono::Duration = chrono::Duration::days(7);

/// How much of the weekly window must have passed before [`weekly_pace`]
/// projects it: over the first hours, a little use (or none) would read as
/// a pace far off what the week will bring.
pub const PACE_MIN_ELAPSED: chrono::Duration = chrono::Duration::hours(6);

/// Whether an account's weekly usage, at the rate it has gone so far this
/// window, reaches the whole allowance by the reset (#180), and about how
/// much of it would go unused if not. Its own numbers alone: never compared
/// with another account's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pace {
    /// At this rate, the weekly allowance is all used by the reset.
    pub on_pace: bool,
    /// Of the weekly allowance, the percent left unused at the reset at
    /// this rate (rounded; 0 when on pace).
    pub unused_percent: u8,
}

/// `w`'s pace as of `as_of` (when its percent was measured): the rate of
/// use since the window started (its reset less [`WEEK`]) carried on to
/// the reset. `None` when it can't be told: no reset time, a reset not
/// within a week after `as_of`, less than [`PACE_MIN_ELAPSED`] of the
/// window gone, or a percent that is no number.
pub fn weekly_pace(w: &Window, as_of: DateTime<Utc>) -> Option<Pace> {
    let remaining = w.resets_at? - as_of;
    if remaining <= chrono::Duration::zero() || remaining > WEEK || !w.percent.is_finite() {
        return None;
    }
    let elapsed = WEEK - remaining;
    if elapsed < PACE_MIN_ELAPSED {
        return None;
    }
    let projected = w.percent * WEEK.num_seconds() as f64 / elapsed.num_seconds() as f64;
    let unused = (100.0 - projected).clamp(0.0, 100.0).round() as u8;
    Some(Pace {
        on_pace: unused == 0,
        unused_percent: unused,
    })
}

/// A weekly limit on one model (Fable, say), beside the weekly window that
/// covers every model: a `limits[]` row of kind `weekly_scoped` in the
/// usage API's answer, named by its `scope.model`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelWindow {
    /// The model's display name, as the API gives it ("Fable").
    pub model: String,
    pub percent: f64,
    #[serde(serialize_with = "ser_time", deserialize_with = "de_time", default)]
    pub resets_at: Option<DateTime<Utc>>,
}

/// `text` without its control characters, so a model name or currency
/// code from the usage API (or a cache or another machine) can't drive
/// the terminal.
pub fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// An amount of money exactly as the usage API gives it: `amount_minor`
/// units of `currency`, with `exponent` decimal places (USD 1234 / 2 is
/// $12.34).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Money {
    pub amount_minor: i64,
    pub currency: String,
    pub exponent: u32,
}

impl Money {
    pub fn amount(&self) -> f64 {
        self.amount_minor as f64 / 10f64.powi(self.exponent as i32)
    }

    /// "$12.34" for US dollars, "12.34 EUR" for any other currency.
    pub fn text(&self) -> String {
        let places = self.exponent as usize;
        let n = format!("{:.places$}", self.amount());
        match printable(&self.currency).as_str() {
            "USD" => format!("${n}"),
            c => format!("{n} {c}"),
        }
    }
}

/// The account's usage credits (extra usage past the plan's limits), from
/// the usage API's `spend` object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Credits {
    /// Whether usage credits are turned on for the account.
    pub enabled: bool,
    /// Spent this period.
    #[serde(default)]
    pub used: Option<Money>,
    /// The spend limit, when one is set.
    #[serde(default)]
    pub limit: Option<Money>,
    /// Prepaid credits left, when the account has a balance.
    #[serde(default)]
    pub balance: Option<Money>,
}

impl Credits {
    /// Whether there is anything worth showing: credits are on, or some
    /// were spent, or some are left.
    pub fn worth_showing(&self) -> bool {
        let positive = |m: &Option<Money>| m.as_ref().is_some_and(|m| m.amount_minor > 0);
        self.enabled || positive(&self.used) || positive(&self.balance)
    }

    /// "$12.00 left", "$3.20 of $50.00 used", "$3.20 used", "on"; " (off)"
    /// follows when credits are turned off.
    pub fn text(&self) -> String {
        let used = self.used.as_ref().filter(|m| m.amount_minor > 0);
        let mut parts = Vec::new();
        if let Some(b) = &self.balance {
            parts.push(format!("{} left", b.text()));
        }
        match (used, &self.limit) {
            (Some(u), Some(l)) => parts.push(format!("{} of {} used", u.text(), l.text())),
            (Some(u), None) => parts.push(format!("{} used", u.text())),
            (None, Some(l)) => parts.push(format!("{} limit", l.text())),
            (None, None) => {}
        }
        let mut text = if parts.is_empty() {
            "on".to_string()
        } else {
            parts.join(", ")
        };
        if !self.enabled {
            text = if parts.is_empty() {
                "off".into()
            } else {
                format!("{text} (off)")
            };
        }
        text
    }
}

/// What the usage API tells beside the 5-hour and weekly windows: weekly
/// limits on single models, and usage credits. Only a live lookup sees it
/// (Claude Code's status line gives the two windows alone); `mcc usage
/// --all` saves it to [`EXTRAS_FILE`] for the cached reads.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Extras {
    /// When it was looked up; null for this run's own live lookup.
    #[serde(serialize_with = "ser_time", deserialize_with = "de_time", default)]
    pub updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub models: Vec<ModelWindow>,
    #[serde(default)]
    pub credits: Option<Credits>,
}

impl Extras {
    fn is_empty(&self) -> bool {
        self.models.is_empty() && self.credits.is_none()
    }
}

/// Where `mcc usage --all` saves [`Extras`] in a profile's state dir:
/// apart from the status line's `usage.json`, which the status line
/// rewrites on every refresh.
pub const EXTRAS_FILE: &str = "usage-extras.json";

/// A profile's 5-hour and weekly usage. Read back only from another
/// machine's `mcc usage` (#130).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub status: Status,
    pub reason: Option<Reason>,
    pub five_hour: Option<Window>,
    pub weekly: Option<Window>,
    /// `None` when nothing was looked up (`disabled`).
    pub source: Option<Source>,
    /// When these numbers were cached (`None` for live lookups, except
    /// where machines compare them, #130: see [`stamp_live`]).
    #[serde(serialize_with = "ser_time", deserialize_with = "de_time", default)]
    pub updated_at: Option<DateTime<Utc>>,
    /// Devin's daily window. Never set for Claude Code profiles, and left
    /// out of their JSON; never put in `five_hour`, which means 5 hours.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daily: Option<Window>,
    /// Devin's prepaid overage balance in US dollars, as reported. Never set
    /// for Claude Code profiles, and left out of their JSON.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overage_usd: Option<f64>,
    /// An API-key profile's estimated spend this UTC month, in US dollars,
    /// from the cost Claude Code reported to `mcc statusline` on this
    /// machine ([`crate::cost`], #132). Left out of the JSON for every other
    /// row, and when nothing is recorded yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub est_cost_usd: Option<f64>,
    /// An API-key profile's monthly budget in US dollars, as the user set it
    /// (`api_budget_usd`, #132). Left out of the JSON otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_usd: Option<f64>,
    /// Set only when these numbers came from another machine (#130):
    /// when the machine holding them last updated them itself (`None`
    /// when it never had), so its own last update is never taken for
    /// another machine's. Never part of this JSON.
    #[serde(skip)]
    pub own_updated_at: Option<Option<DateTime<Utc>>>,
    /// The account that measured these numbers, as their cache record
    /// names it (#152), so that they are exported only under that account
    /// wherever the `--remote` merge saves them. `None` when not known (a
    /// cache an older mcc wrote). Never part of this JSON: another machine
    /// gets it beside the row, in a `--machine-protocol` answer.
    #[serde(skip)]
    pub measured_by: Option<crate::usage_export::MeasuredBy>,
    /// Weekly limits on single models (Fable) and usage credits, when a
    /// live lookup found them ([`Extras`]). Left out of the JSON otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extras: Option<Extras>,
}

impl Usage {
    pub fn unavailable(reason: Reason) -> Self {
        Self {
            status: Status::Unavailable,
            reason: Some(reason),
            five_hour: None,
            weekly: None,
            source: None,
            updated_at: None,
            daily: None,
            overage_usd: None,
            est_cost_usd: None,
            budget_usd: None,
            own_updated_at: None,
            measured_by: None,
            extras: None,
        }
    }

    pub(crate) fn ok(five_hour: Option<Window>, weekly: Option<Window>) -> Self {
        Self {
            status: Status::Ok,
            reason: None,
            five_hour,
            weekly,
            source: None,
            updated_at: None,
            daily: None,
            overage_usd: None,
            est_cost_usd: None,
            budget_usd: None,
            own_updated_at: None,
            measured_by: None,
            extras: None,
        }
    }

    pub fn with_source(mut self, source: Source) -> Self {
        self.source = Some(source);
        self
    }

    /// "12m ago" for cached usage, `None` otherwise.
    pub fn age(&self, now: DateTime<Utc>) -> Option<String> {
        self.updated_at.map(|t| age(t, now))
    }
}

/// Not fetched until a command asks for it.
impl Default for Usage {
    fn default() -> Self {
        Self::unavailable(Reason::Disabled)
    }
}

/// How `mcc usage` orders its rows (#126), for `--sort` and `[usage]
/// sort`: the kebab-case values below in both places.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum SortOrder {
    /// Alphabetically by profile name.
    Name,
    /// The 5-hour window's percent used, least to most.
    FiveHour,
    /// The 5-hour window's reset time, soonest first.
    FiveHourReset,
    /// The weekly window's percent used, least to most.
    Weekly,
    /// The weekly window's reset time, soonest first.
    WeeklyReset,
}

impl SortOrder {
    /// The order `mcc usage` uses with no `--sort` and no `[usage] sort`:
    /// weekly usage, least to most.
    pub const DEFAULT: SortOrder = SortOrder::Weekly;

    /// This order's value (`name`, `five-hour`, `five-hour-reset`,
    /// `weekly` or `weekly-reset`), as `--sort` and `[usage] sort` take
    /// it and `mcc config get usage.sort` prints it.
    pub fn name(self) -> &'static str {
        match self {
            SortOrder::Name => "name",
            SortOrder::FiveHour => "five-hour",
            SortOrder::FiveHourReset => "five-hour-reset",
            SortOrder::Weekly => "weekly",
            SortOrder::WeeklyReset => "weekly-reset",
        }
    }

    /// The order `name` is the value of, case-insensitively; `None` when
    /// it isn't one.
    pub fn named(name: &str) -> Option<SortOrder> {
        <SortOrder as clap::ValueEnum>::from_str(name.trim(), true).ok()
    }
}

/// The values `--sort` and `[usage] sort` take, as an error message
/// lists them.
pub const SORT_ORDERS: &str = "name, five-hour, five-hour-reset, weekly or weekly-reset";

/// A sort order as mcc stores it (trimmed, the canonical value), or why
/// it isn't one — like `ui::check_color` for a profile color.
pub fn check_sort_order(order: &str) -> std::result::Result<String, String> {
    match SortOrder::named(order) {
        Some(o) => Ok(o.name().to_string()),
        None => Err(format!(
            "unknown sort order \"{}\": use one of {}",
            order.trim(),
            SORT_ORDERS
        )),
    }
}

fn ser_time<S: Serializer>(t: &Option<DateTime<Utc>>, s: S) -> Result<S::Ok, S::Error> {
    match t {
        Some(t) => s.serialize_str(&t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        None => s.serialize_none(),
    }
}

/// The other way round from [`ser_time`]: an RFC 3339 string or null.
pub(crate) fn de_time<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<DateTime<Utc>>, D::Error> {
    match Option::<String>::deserialize(d)? {
        None => Ok(None),
        Some(s) => DateTime::parse_from_rfc3339(&s)
            .map(|t| Some(t.with_timezone(&Utc)))
            .map_err(serde::de::Error::custom),
    }
}

/// An account as machines compare it (#130): the hex SHA-256 of its
/// email (trimmed and lowercased) and, when known, its organization's
/// UUID, so the same login matches across machines without its email
/// leaving any of them. The organization keeps a personal plan and a work
/// seat on one email apart, as [`crate::config::Account::same_seat`]
/// does: they have limits of their own.
pub fn account_id(email: &str, organization_uuid: Option<&str>) -> String {
    let mut key = email.trim().to_lowercase();
    if let Some(org) = organization_uuid.map(str::trim).filter(|o| !o.is_empty()) {
        key.push('\n');
        key.push_str(org);
    }
    Sha256::digest(key.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// An OAuth access token. Deliberately has no `Display`; `Debug` is redacted.
pub struct AccessToken(String);

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(<redacted>)")
    }
}

#[derive(Debug)]
enum Credential {
    Valid(AccessToken),
    Expired,
    Missing,
}

/// Parse a Claude Code credentials blob (the file, or the keychain secret):
/// `{"claudeAiOauth": {"accessToken": …, "expiresAt": <epoch ms>, …}}`.
fn parse_credential(bytes: &[u8], now: DateTime<Utc>) -> Credential {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return Credential::Missing;
    };
    let oauth = v.get("claudeAiOauth");
    let Some(token) = oauth
        .and_then(|o| o.get("accessToken"))
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    else {
        return Credential::Missing;
    };
    let expires_ms = oauth
        .and_then(|o| o.get("expiresAt"))
        .and_then(Value::as_f64);
    match expires_ms {
        Some(ms) if ms <= now.timestamp_millis() as f64 => Credential::Expired,
        _ => Credential::Valid(AccessToken(token.to_string())),
    }
}

/// Keychain service name Claude Code uses for a config dir: unsuffixed for the
/// default (`CLAUDE_CONFIG_DIR` unset), otherwise suffixed with the first 8 hex
/// chars of SHA-256 of the `CLAUDE_CONFIG_DIR` string exactly as passed.
pub fn keychain_service(config_dir: &Path, is_default: bool) -> String {
    if is_default {
        return KEYCHAIN_SERVICE.to_string();
    }
    let digest = Sha256::digest(config_dir.to_string_lossy().as_bytes());
    let hex: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
    format!("{KEYCHAIN_SERVICE}-{hex}")
}

/// What a Keychain lookup found.
enum KeychainItem {
    Found(Vec<u8>),
    /// `security` says there is no such item.
    NotFound,
    /// No `security` here, no account name, or `security` failed (a
    /// locked Keychain, say): nothing is known of the item.
    Failed,
}

/// `security`'s exit code for an item that is not in the Keychain.
const SECURITY_NOT_FOUND: i32 = 44;

/// The keychain item for `service`, via `MCC_SECURITY_BIN` or (macOS only)
/// `/usr/bin/security`. Output is captured, never inherited.
fn keychain_item(service: &str) -> KeychainItem {
    let bin = match std::env::var_os("MCC_SECURITY_BIN").filter(|v| !v.is_empty()) {
        Some(b) => PathBuf::from(b),
        None if cfg!(target_os = "macos") => PathBuf::from("/usr/bin/security"),
        None => return KeychainItem::Failed,
    };
    let Some(account) = account_name(std::env::var("USER").ok()) else {
        return KeychainItem::Failed;
    };
    let Ok(out) = Command::new(bin)
        .args(["find-generic-password", "-s", service, "-a", &account, "-w"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
    else {
        return KeychainItem::Failed;
    };
    match out.status.code() {
        Some(0) => KeychainItem::Found(out.stdout),
        Some(SECURITY_NOT_FOUND) => KeychainItem::NotFound,
        _ => KeychainItem::Failed,
    }
}

/// The keychain secret for `service` ([`keychain_item`]), when found.
fn keychain_secret(service: &str) -> Option<Vec<u8>> {
    match keychain_item(service) {
        KeychainItem::Found(bytes) => Some(bytes),
        KeychainItem::NotFound | KeychainItem::Failed => None,
    }
}

/// The Keychain account Claude Code stores its login under: the login name.
/// `$USER` when set (`user`), else the password database entry for this uid
/// (`getpwuid_r`), else `id -un` — launchd jobs, cron and some IDE tasks run
/// without `USER`.
fn account_name(user: Option<String>) -> Option<String> {
    user.filter(|u| !u.is_empty())
        .or_else(passwd_name)
        .or_else(id_un)
}

/// The current uid's login name from the password database.
fn passwd_name() -> Option<String> {
    let size = match unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) } {
        n if n > 0 => n as usize,
        _ => 16 * 1024,
    };
    let mut buf: Vec<libc::c_char> = vec![0; size];
    // SAFETY: `passwd` is plain data; getpwuid_r fills it, pointing into `buf`,
    // which outlives every read below.
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut pwd,
            buf.as_mut_ptr(),
            buf.len(),
            &mut found,
        )
    };
    if rc != 0 || found.is_null() || pwd.pw_name.is_null() {
        return None;
    }
    // SAFETY: on success pw_name is a NUL-terminated string inside `buf`.
    let name = unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) };
    name.to_str()
        .ok()
        .filter(|n| !n.is_empty())
        .map(str::to_string)
}

/// `id -un`, the last resort.
fn id_un() -> Option<String> {
    let out = Command::new("id")
        .arg("-un")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !name.is_empty()).then_some(name)
}

/// The profile's token: the credentials file first, then the keychain (looked
/// up through `keychain`, so tests never reach the real one). A valid token
/// from either wins over an expired one from the other.
fn find_token(
    config_dir: &Path,
    is_default: bool,
    now: DateTime<Utc>,
    keychain: impl Fn(&str) -> Option<Vec<u8>>,
) -> Credential {
    let from_file = std::fs::read(config_dir.join(".credentials.json"))
        .map(|b| parse_credential(&b, now))
        .unwrap_or(Credential::Missing);
    if matches!(from_file, Credential::Valid(_)) {
        return from_file;
    }
    let from_keychain = keychain(&keychain_service(config_dir, is_default))
        .map(|b| parse_credential(&b, now))
        .unwrap_or(Credential::Missing);
    match (from_file, from_keychain) {
        (_, valid @ Credential::Valid(_)) => valid,
        (Credential::Expired, _) | (_, Credential::Expired) => Credential::Expired,
        _ => Credential::Missing,
    }
}

/// Whether a profile has a usable OAuth access token, without the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenState {
    Valid,
    /// Past its `expiresAt`.
    Expired,
    /// No OAuth token (logged out, or an API-key login).
    Missing,
}

/// The profile's [`TokenState`] (for `mcc doctor`): read like the live
/// lookup reads it (credentials file, then the keychain), so callers must
/// only call it with `[usage] live = true` and `MCC_NO_USAGE` unset. The
/// token itself is dropped here, never returned.
pub fn token_state(config_dir: &Path, is_default: bool) -> TokenState {
    match find_token(config_dir, is_default, Utc::now(), keychain_secret) {
        Credential::Valid(_) => TokenState::Valid,
        Credential::Expired => TokenState::Expired,
        Credential::Missing => TokenState::Missing,
    }
}

/// How long before `expiresAt` Claude Code treats its access token as expired
/// and refreshes it (5 minutes).
pub const ACCESS_REFRESH_MARGIN_MS: i64 = 300_000;

/// Where a login deadline was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeadlineSource {
    /// `<config dir>/.credentials.json`.
    CredentialsFile,
    /// The macOS login Keychain item of the config dir.
    Keychain,
}

/// Why a profile's login deadline is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownDeadline {
    /// No credentials where mcc looked (logged out, an API-key login, or a
    /// Keychain-only login while the Keychain was not consulted and no
    /// deadline of it was saved).
    NoCredentials,
    /// Credentials without a `refreshTokenExpiresAt` (older Claude Code).
    NotRecorded,
    /// Credentials mcc could not read as JSON, or a deadline out of range.
    Malformed,
    /// Not read: `MCC_NO_USAGE`.
    Disabled,
}

/// When a profile's login stops working without a new sign-in: Claude Code's
/// `claudeAiOauth.refreshTokenExpiresAt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginDeadline {
    Known {
        at: DateTime<Utc>,
        source: DeadlineSource,
    },
    Unknown(UnknownDeadline),
}

impl LoginDeadline {
    pub fn at(&self) -> Option<DateTime<Utc>> {
        match self {
            LoginDeadline::Known { at, .. } => Some(*at),
            LoginDeadline::Unknown(_) => None,
        }
    }

    pub fn source(&self) -> Option<DeadlineSource> {
        match self {
            LoginDeadline::Known { source, .. } => Some(*source),
            LoginDeadline::Unknown(_) => None,
        }
    }
}

/// A profile's login timestamps (never its tokens).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginTimes {
    pub deadline: LoginDeadline,
    /// The access token's `expiresAt`, the latest of the sources read; only
    /// read with [`AccessExpiry::Read`], `None` otherwise.
    pub access_expires_at: Option<DateTime<Utc>>,
    /// What the Keychain item alone said, for [`save_keychain_read`].
    pub keychain: KeychainRead,
}

/// What a read of a profile's Keychain item said of its login deadline
/// (#148), whatever the credentials file says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeychainRead {
    /// Not read, or `security` failed: nothing is known.
    Unknown,
    /// The item's deadline.
    Deadline(DateTime<Utc>),
    /// No item, or one without a deadline mcc can read.
    Absent,
}

/// Whether a read also binds the access token's `expiresAt`. `mcc usage`
/// reads the login deadline alone ([`AccessExpiry::Skip`]); only a refresh
/// (`mcc login --refresh-only`, or `mcc usage --all` for an expired token,
/// #106) needs the access token's expiry too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessExpiry {
    Skip,
    Read,
}

/// The timestamps of a credentials blob, and nothing else: serde skips every
/// other field (the tokens included) without binding it.
#[derive(Deserialize)]
struct CredentialTimes<T> {
    #[serde(rename = "claudeAiOauth")]
    oauth: Option<T>,
}

/// The login deadline alone: what `mcc usage` reads.
#[derive(Deserialize)]
struct OauthDeadline {
    #[serde(rename = "refreshTokenExpiresAt")]
    refresh_token_expires_at: Option<f64>,
}

/// The login deadline and the access token's expiry: a refresh only (`mcc
/// login --refresh-only`, `mcc usage --all` for an expired token).
#[derive(Deserialize)]
struct OauthTimes {
    #[serde(rename = "refreshTokenExpiresAt")]
    refresh_token_expires_at: Option<f64>,
    #[serde(rename = "expiresAt")]
    expires_at: Option<f64>,
}

/// One source's timestamps: `Err` when the deadline is unknown, with why.
type SourceTimes = (
    Result<DateTime<Utc>, UnknownDeadline>,
    Option<DateTime<Utc>>,
);

/// Epoch milliseconds as a time; `None` when not a finite, in-range number.
fn from_epoch_ms(ms: f64) -> Option<DateTime<Utc>> {
    (ms.is_finite() && ms > 0.0 && ms < i64::MAX as f64)
        .then(|| DateTime::from_timestamp_millis(ms as i64))
        .flatten()
}

/// A credentials blob's `claudeAiOauth`, as `T`: `Err` when unknown, with why.
fn parse_oauth<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, UnknownDeadline> {
    serde_json::from_slice::<CredentialTimes<T>>(bytes)
        .map_err(|_| UnknownDeadline::Malformed)?
        .oauth
        .ok_or(UnknownDeadline::NoCredentials)
}

/// A `refreshTokenExpiresAt` as a deadline: `Err` when unknown, with why.
fn deadline_of(ms: Option<f64>) -> Result<DateTime<Utc>, UnknownDeadline> {
    match ms {
        None => Err(UnknownDeadline::NotRecorded),
        Some(ms) => from_epoch_ms(ms).ok_or(UnknownDeadline::Malformed),
    }
}

/// The timestamps in a credentials blob (the file, or the Keychain secret):
/// the login deadline, and the access token's expiry only with
/// [`AccessExpiry::Read`]. The bytes are dropped by the caller right after.
fn parse_times(bytes: &[u8], access: AccessExpiry) -> SourceTimes {
    match access {
        AccessExpiry::Skip => match parse_oauth::<OauthDeadline>(bytes) {
            Ok(o) => (deadline_of(o.refresh_token_expires_at), None),
            Err(why) => (Err(why), None),
        },
        AccessExpiry::Read => match parse_oauth::<OauthTimes>(bytes) {
            Ok(o) => (
                deadline_of(o.refresh_token_expires_at),
                o.expires_at.and_then(from_epoch_ms),
            ),
            Err(why) => (Err(why), None),
        },
    }
}

/// A profile's login timestamps from its credentials file and, with
/// `allow_keychain`, its Keychain item (looked up through `keychain`, so
/// tests never reach the real one); without it, the Keychain deadline an
/// earlier read saved (`saved`, #148). The newest known deadline wins.
fn find_times(
    config_dir: &Path,
    is_default: bool,
    allow_keychain: bool,
    saved: Option<DateTime<Utc>>,
    access: AccessExpiry,
    keychain: impl Fn(&str) -> KeychainItem,
) -> LoginTimes {
    let mut sources: Vec<(DeadlineSource, SourceTimes)> = Vec::new();
    if let Ok(bytes) = std::fs::read(config_dir.join(".credentials.json")) {
        sources.push((DeadlineSource::CredentialsFile, parse_times(&bytes, access)));
    }
    let mut read = KeychainRead::Unknown;
    if allow_keychain {
        match keychain(&keychain_service(config_dir, is_default)) {
            KeychainItem::Found(bytes) => {
                let times = parse_times(&bytes, access);
                read = times.0.map_or(KeychainRead::Absent, KeychainRead::Deadline);
                sources.push((DeadlineSource::Keychain, times));
            }
            KeychainItem::NotFound => read = KeychainRead::Absent,
            KeychainItem::Failed => {}
        }
    } else if let Some(at) = saved {
        sources.push((DeadlineSource::Keychain, (Ok(at), None)));
    }
    let known = sources
        .iter()
        .filter_map(|(source, (d, _))| d.ok().map(|at| (at, *source)))
        .max_by_key(|(at, _)| *at);
    let deadline = match known {
        Some((at, source)) => LoginDeadline::Known { at, source },
        None => {
            // The most telling reason: a malformed source over one without a
            // deadline over none at all.
            let reasons = sources.iter().filter_map(|(_, (d, _))| d.err());
            LoginDeadline::Unknown(
                reasons
                    .max_by_key(|r| match r {
                        UnknownDeadline::Malformed => 2,
                        UnknownDeadline::NotRecorded => 1,
                        _ => 0,
                    })
                    .unwrap_or(UnknownDeadline::NoCredentials),
            )
        }
    };
    LoginTimes {
        deadline,
        access_expires_at: sources.iter().filter_map(|(_, (_, a))| *a).max(),
        keychain: read,
    }
}

/// Profile `name`'s login deadline (see [`find_times`]), with the real
/// Keychain when `allow_keychain`, else the Keychain deadline a live read
/// saved ([`save_keychain_read`]), so the cached read never runs
/// `security`: what `mcc usage` reads, so never the access token's
/// expiry. `MCC_NO_USAGE` reads nothing: the deadline is
/// [`UnknownDeadline::Disabled`].
pub fn login_times(
    paths: &Paths,
    name: &str,
    config_dir: &Path,
    is_default: bool,
    allow_keychain: bool,
) -> LoginTimes {
    if disabled_by_env() {
        return LoginTimes {
            deadline: LoginDeadline::Unknown(UnknownDeadline::Disabled),
            access_expires_at: None,
            keychain: KeychainRead::Unknown,
        };
    }
    let saved = if allow_keychain {
        None
    } else {
        saved_deadline(&read_saved(paths, name), config_dir, is_default)
    };
    find_times(
        config_dir,
        is_default,
        allow_keychain,
        saved,
        AccessExpiry::Skip,
        keychain_item,
    )
}

/// [`login_times`] for an explicit request (`mcc login`, or the refresh `mcc
/// usage --all` makes): the credentials file and the Keychain, whatever
/// `MCC_NO_USAGE` says; the access token's expiry too only with
/// [`AccessExpiry::Read`].
pub fn read_login_times(config_dir: &Path, is_default: bool, access: AccessExpiry) -> LoginTimes {
    find_times(config_dir, is_default, true, None, access, keychain_item)
}

/// A profile's login as this machine last saw it (#148), in
/// `~/.mcc/state/<name>/login.json`: apart from `usage.json`, which the
/// status line rewrites whole.
pub const LOGIN_FILE: &str = "login.json";

#[derive(Debug, Default, Serialize, Deserialize)]
struct SavedLogin {
    /// The Keychain item's deadline, as the last read of it found it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keychain: Option<SavedDeadline>,
    /// This machine's last live lookup failed for want of a login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_failure: Option<LocalFailure>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SavedDeadline {
    /// The Keychain service it was read from: a profile whose config dir
    /// changed has another item, and ignores this one.
    service: String,
    #[serde(serialize_with = "ser_time", deserialize_with = "de_time", default)]
    at: Option<DateTime<Utc>>,
    /// When it was read.
    #[serde(serialize_with = "ser_time", deserialize_with = "de_time", default)]
    read_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct LocalFailure {
    reason: Reason,
    #[serde(serialize_with = "ser_time", deserialize_with = "de_time", default)]
    at: Option<DateTime<Utc>>,
}

/// `name`'s [`LOGIN_FILE`]: empty when there is none, or it can't be read.
fn read_saved(paths: &Paths, name: &str) -> SavedLogin {
    std::fs::read(paths.profile_state_dir(name).join(LOGIN_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Write `name`'s [`LOGIN_FILE`], or remove it when nothing is left in
/// it. Best effort: a failure is logged.
fn write_saved(paths: &Paths, name: &str, saved: &SavedLogin) {
    let path = paths.profile_state_dir(name).join(LOGIN_FILE);
    let written = if saved.keychain.is_none() && saved.local_failure.is_none() {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    } else {
        serde_json::to_value(saved)
            .map_err(anyhow::Error::from)
            .and_then(|v| crate::commands::statusline::write_json(&path, &v))
    };
    if let Err(e) = written {
        crate::log::write(
            "WARN",
            &format!("login {name}: {LOGIN_FILE} not saved: {e:#}"),
        );
    }
}

/// The saved Keychain deadline, when it was read from this config dir's
/// item.
fn saved_deadline(
    saved: &SavedLogin,
    config_dir: &Path,
    is_default: bool,
) -> Option<DateTime<Utc>> {
    let k = saved.keychain.as_ref()?;
    (k.service == keychain_service(config_dir, is_default))
        .then_some(k.at)
        .flatten()
}

/// Save what a read of `name`'s Keychain item found (#148), for plain
/// `mcc usage`, which never reads the Keychain: the item's own deadline
/// replaces the saved one, even an earlier one (the item is what Claude
/// Code uses); an item gone, or without a deadline, removes it; a read
/// that failed leaves it.
pub fn save_keychain_read(
    paths: &Paths,
    name: &str,
    config_dir: &Path,
    is_default: bool,
    read: KeychainRead,
    now: DateTime<Utc>,
) {
    let mut saved = read_saved(paths, name);
    saved.keychain = match read {
        KeychainRead::Unknown => return,
        KeychainRead::Absent if saved.keychain.is_none() => return,
        KeychainRead::Absent => None,
        KeychainRead::Deadline(at) => Some(SavedDeadline {
            service: keychain_service(config_dir, is_default),
            at: Some(at),
            read_at: Some(now),
        }),
    };
    write_saved(paths, name, &saved);
}

/// Keep how this machine's `mcc usage --all` lookup of each target went,
/// after any token refresh (#148): a login reason ([`Reason::is_login`])
/// is saved as its local failure, at `at`, and numbers clear it; any other
/// outcome (the network, a rate limit) leaves it. API-key profiles have no
/// login to fail.
pub fn record_live_outcomes(paths: &Paths, targets: &[Target], all: &[Usage], at: DateTime<Utc>) {
    for (t, u) in targets.iter().zip(all) {
        if t.api_key {
            continue;
        }
        let failure = match (u.status, u.reason) {
            (Status::Unavailable, Some(reason)) if reason.is_login() => Some(LocalFailure {
                reason,
                at: Some(at),
            }),
            (Status::Ok, _) => None,
            _ => continue,
        };
        let mut saved = read_saved(paths, &t.name);
        if failure.is_none() && saved.local_failure.is_none() {
            continue;
        }
        saved.local_failure = failure;
        write_saved(paths, &t.name, &saved);
    }
}

/// Clear `name`'s local failure: it was signed in again (`mcc login`).
pub fn clear_local_failure(paths: &Paths, name: &str) {
    let mut saved = read_saved(paths, name);
    if saved.local_failure.take().is_some() {
        write_saved(paths, name, &saved);
    }
}

/// The login reason this machine's last live lookup of `name` failed
/// with (#148), so a row showing numbers from elsewhere still says so.
/// None once the status line has cached numbers here since (a record
/// without another machine's time beside it): Claude Code ran with this
/// login here, so it works again.
pub fn local_failure(paths: &Paths, name: &str) -> Option<Reason> {
    let failure = read_saved(paths, name).local_failure?;
    let at = failure.at?;
    let since = std::fs::read(paths.profile_state_dir(name).join(USAGE_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|v| {
            v.get(OWN_UPDATED_AT).is_none()
                && v.get("updated_at")
                    .and_then(timestamp)
                    .is_some_and(|t| t > at)
        });
    (!since).then_some(failure.reason)
}

/// Whether mcc can read a Keychain here (macOS, or `MCC_SECURITY_BIN`).
pub fn keychain_available() -> bool {
    std::env::var_os("MCC_SECURITY_BIN").is_some_and(|v| !v.is_empty()) || cfg!(target_os = "macos")
}

/// The days before a login deadline when mcc starts warning, when
/// `[usage] login_warn_days` is unset.
pub const LOGIN_WARN_DAYS: u32 = 2;
/// The range `[usage] login_warn_days` is held to: a fresh sign-in lasts
/// about 30 days, so a window close to that would warn right after one.
pub const LOGIN_WARN_DAYS_MAX: u32 = 14;

/// The time left before `deadline` when it falls within `window_days` of
/// `now` (negative once it has passed); `None` outside the window.
pub fn login_warning(
    deadline: DateTime<Utc>,
    now: DateTime<Utc>,
    window_days: u32,
) -> Option<chrono::Duration> {
    let window = chrono::Duration::try_days(i64::from(window_days))?;
    let left = deadline.signed_duration_since(now);
    (left <= window).then_some(left)
}

/// Whether Claude Code would refresh an access token expiring at `t` now
/// (it does so 5 minutes early).
pub fn access_token_due(t: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    t.timestamp_millis()
        .checked_sub(ACCESS_REFRESH_MARGIN_MS)
        .is_none_or(|due| due <= now.timestamp_millis())
}

/// `MCC_USAGE_URL` (a test/debug override) or the real endpoint. The override
/// receives bearer tokens, so plain `http://` is only honored for loopback; a
/// refused override sends nothing anywhere (`None`) rather than falling back.
fn endpoint() -> Option<String> {
    match std::env::var("MCC_USAGE_URL") {
        Ok(url) if !url.is_empty() => {
            if url_allowed(&url) {
                Some(url)
            } else {
                crate::log::write(
                    "WARN",
                    "MCC_USAGE_URL refused (only https:// or loopback http:// URLs are allowed); usage not fetched",
                );
                None
            }
        }
        _ => Some(DEFAULT_URL.to_string()),
    }
}

pub(crate) fn url_allowed(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// `MCC_NO_USAGE` set to anything but "" / "0": usage is not fetched.
pub fn disabled_by_env() -> bool {
    std::env::var_os("MCC_NO_USAGE").is_some_and(|v| !v.is_empty() && v != "0")
}

/// One profile to fetch usage for.
pub struct Target {
    /// Profile name: its `~/.mcc/state/` directory, and for the log.
    pub name: String,
    pub config_dir: PathBuf,
    pub is_default: bool,
    /// An API-key profile (#132): no OAuth login, so no usage windows to
    /// look up; its estimated spend instead ([`api_key_usage`]).
    pub api_key: bool,
    /// An API-key profile's monthly budget (`api_budget_usd`).
    pub budget_usd: Option<f64>,
}

/// Every target's usage, in target order: looked up live with `live`
/// (`[usage] live = true`, or `mcc usage --all`), else read from the
/// statusline cache. API-key profiles are never looked up live: they get
/// [`api_key_usage`].
pub fn lookup(paths: &Paths, targets: &[Target], live: bool) -> Vec<Usage> {
    if live {
        let mut all = fetch_all(targets);
        for (t, u) in targets.iter().zip(all.iter_mut()) {
            if t.api_key {
                *u = api_key_usage(paths, t, true);
            }
        }
        all
    } else {
        read_all(paths, targets)
    }
}

/// An API-key profile's row (#132): no 5-hour or weekly window, with the
/// status and reason a subscription profile without a login has (`no_data`
/// from the cache, `not_logged_in` live), so another machine's older mcc
/// reads it as before; and its estimated spend this month and budget.
pub fn api_key_usage(paths: &Paths, t: &Target, live: bool) -> Usage {
    let mut u = if live {
        Usage::unavailable(Reason::NotLoggedIn).with_source(Source::Live)
    } else {
        Usage::unavailable(Reason::NoData).with_source(Source::Cache)
    };
    u.est_cost_usd = crate::cost::month_to_date(paths, &t.name, Utc::now());
    u.budget_usd = t.budget_usd;
    u
}

/// Every target's usage from the statusline cache
/// (`~/.mcc/state/<name>/usage.json`); no token, no network.
pub fn read_all(paths: &Paths, targets: &[Target]) -> Vec<Usage> {
    let now = Utc::now();
    let all: Vec<Usage> = targets
        .iter()
        .map(|t| {
            if t.api_key {
                return api_key_usage(paths, t, false);
            }
            let dir = paths.profile_state_dir(&t.name);
            let mut u = read_cached(&dir.join(USAGE_FILE), now);
            // Saved before the profile's account last switched (`mcc
            // default`, `mcc login`, `/login`): perhaps the old account's.
            u.extras =
                read_extras(&dir.join(EXTRAS_FILE), u.measured_by.as_ref(), now).filter(|x| {
                    x.updated_at
                        .is_some_and(|at| !crate::usage_export::switched_since(paths, &t.name, at))
                });
            u
        })
        .collect();
    log_outcomes("cached", targets, &all);
    all
}

/// One profile's cached usage. Windows that have reset since are obsolete
/// and dropped; nothing left (or no readable cache) is [`Reason::NoData`].
fn read_cached(path: &Path, now: DateTime<Utc>) -> Usage {
    let no_data = || Usage::unavailable(Reason::NoData).with_source(Source::Cache);
    let Some(v) = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return no_data();
    };
    let updated_at = v.get("updated_at").and_then(timestamp);
    // A window without a reset time is obsolete once a whole window has
    // passed since it was cached.
    let current = |key: &str, length: chrono::Duration| {
        let w = v.get(key)?;
        let window = Window {
            percent: w.get("used_percentage")?.as_f64()?,
            resets_at: w.get("resets_at").and_then(timestamp),
        };
        let ends = window.resets_at.or(updated_at.map(|t| t + length));
        match ends {
            Some(t) if t <= now => None,
            _ => Some(window),
        }
    };
    let (five_hour, weekly) = (
        current("five_hour", chrono::Duration::hours(5)),
        current("seven_day", chrono::Duration::days(7)),
    );
    if five_hour.is_none() && weekly.is_none() {
        return no_data();
    }
    let mut u = Usage::ok(five_hour, weekly).with_source(Source::Cache);
    u.updated_at = updated_at;
    // Numbers another machine had (#130): this machine's own time is kept
    // beside them.
    if let Some(own) = v.get(OWN_UPDATED_AT) {
        u.own_updated_at = Some(timestamp(own));
    }
    u.measured_by = crate::usage_export::MeasuredBy::of_record(&v);
    u
}

/// Give each live result with usage the time it was looked up (`at`), so
/// it can be compared with numbers cached elsewhere (#130). Only where
/// machines compare points: the default output keeps `updated_at` null
/// for live lookups.
pub fn stamp_live(all: &mut [Usage], at: DateTime<Utc>) {
    for u in all {
        if u.status == Status::Ok && u.source == Some(Source::Live) && u.updated_at.is_none() {
            u.updated_at = Some(at);
            if let Some(x) = u.extras.as_mut().filter(|x| x.updated_at.is_none()) {
                x.updated_at = Some(at);
            }
        }
    }
}

/// The cache key (#130) beside numbers from another machine: when this
/// machine last updated the profile itself. The status line's own write
/// replaces the whole record, and drops it.
const OWN_UPDATED_AT: &str = "own_updated_at";

/// Save `u`, the newest numbers of `name`'s account (looked up on another
/// machine or for another profile, #130), to `name`'s statusline cache
/// with their own time, so `mcc list`, `mcc run` and the status line show
/// them too. Only when they are newer than what is cached there: an older
/// point is never written over a newer one, nor given a newer time.
/// Numbers from another machine keep this machine's own time beside them
/// ([`Usage::own_updated_at`]), and the account that measured them
/// ([`Usage::measured_by`]). The export is written only when `name`'s
/// account is still the one `lookup` (taken before the numbers were read
/// or received) recorded, and is the one that measured them
/// ([`crate::usage_export::Guard::Borrowed`]). `true` when saved; a failed
/// write is logged.
pub fn save_point(
    paths: &Paths,
    cfg: &crate::config::Config,
    lookup: &crate::usage_export::Lookup,
    name: &str,
    u: &Usage,
) -> bool {
    let Some(at) = u.updated_at.filter(|_| u.status == Status::Ok) else {
        return false;
    };
    let path = paths.profile_state_dir(name).join(USAGE_FILE);
    let cached = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("updated_at").and_then(timestamp));
    if cached.is_some_and(|c| c >= at) {
        return false;
    }
    let Some(mut record) = cache_record(name, u, at) else {
        return false;
    };
    if let (Some(own), Some(map)) = (u.own_updated_at, record.as_object_mut()) {
        let own = own.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        map.insert(OWN_UPDATED_AT.into(), serde_json::json!(own));
    }
    // Whose numbers they are goes with them (#152).
    if let Some(m) = &u.measured_by {
        m.stamp(&mut record);
    }
    // Through the cache merge (#153), but a point from elsewhere names no
    // organization type, so it replaces the cache's windows, as before; its
    // export (`Guard::Borrowed`) replaces the export's too.
    match crate::usage_export::save_cache(&path, record, Utc::now()) {
        Ok(record) => {
            crate::log::write(
                "INFO",
                &format!("usage {name}: newer numbers of its account saved to the cache"),
            );
            let guard = crate::usage_export::Guard::Borrowed(lookup);
            export(paths, cfg, guard, name, &record, export_source(u));
            true
        }
        Err(e) => {
            crate::log::write(
                "WARN",
                &format!("usage {name}: not saved to the cache: {e:#}"),
            );
            false
        }
    }
}

/// Save each live result that has usage to the statusline cache
/// (`~/.mcc/state/<name>/usage.json`), as the record `mcc statusline` writes,
/// so a later `mcc usage` without `--all` shows it with its age. It
/// replaces what is cached there. An unavailable result leaves that
/// profile's cache as it was. When the
/// profile's account is still the one `lookup` (taken before the lookups)
/// recorded, the record and the result name it ([`Usage::measured_by`])
/// and its usage export is written. Best effort: a failed write is logged,
/// never an error.
pub fn save_to_cache(
    paths: &Paths,
    cfg: &crate::config::Config,
    lookup: &crate::usage_export::Lookup,
    targets: &[Target],
    all: &mut [Usage],
) {
    let now = Utc::now();
    for (t, u) in targets.iter().zip(all) {
        let Some(mut record) = cache_record(&t.name, u, now) else {
            continue;
        };
        if !t.api_key {
            let identity = lookup.measured_identity(paths, cfg, &t.name);
            u.measured_by = identity
                .as_ref()
                .and_then(crate::usage_export::MeasuredBy::of);
            if let Some(identity) = &identity {
                crate::usage_export::stamp(&mut record, identity);
            }
            save_extras(paths, &t.name, u, now);
        }
        let path = paths.profile_state_dir(&t.name).join(USAGE_FILE);
        // As it is, never merged with what the status line cached (#153):
        // the server's answer now replaces it, also when it is lower
        // inside the same window (limits reset early).
        match crate::commands::statusline::write_json(&path, &record) {
            Ok(()) => {
                crate::log::write("INFO", &format!("usage {}: saved to the cache", t.name));
                if !t.api_key {
                    export(
                        paths,
                        cfg,
                        crate::usage_export::Guard::Own(lookup),
                        &t.name,
                        &record,
                        crate::usage_export::Source::Live,
                    );
                }
            }
            Err(e) => crate::log::write(
                "WARN",
                &format!("usage {}: not saved to the cache: {e:#}", t.name),
            ),
        }
    }
}

/// Save what a live lookup found beside the two windows ([`Extras`]) to
/// `name`'s [`EXTRAS_FILE`], stamped with the time and the account (when
/// known), so the cached reads can show it; remove the file when the
/// lookup found none. Best effort: a failure is logged, never an error.
fn save_extras(paths: &Paths, name: &str, u: &Usage, now: DateTime<Utc>) {
    let path = paths.profile_state_dir(name).join(EXTRAS_FILE);
    let Some(extras) = &u.extras else {
        if let Err(e) = std::fs::remove_file(&path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            crate::log::write(
                "WARN",
                &format!("usage {name}: old extras not removed: {e}"),
            );
        }
        return;
    };
    let mut record = match serde_json::to_value(Extras {
        updated_at: Some(now),
        ..extras.clone()
    }) {
        Ok(v) => v,
        Err(_) => return,
    };
    if let Some(m) = &u.measured_by {
        m.stamp(&mut record);
    }
    if let Err(e) = crate::commands::statusline::write_json(&path, &record) {
        crate::log::write("WARN", &format!("usage {name}: extras not saved: {e:#}"));
    }
}

/// `name`'s saved [`Extras`], as of `now`: none when another account
/// than `account` (the one the cached windows name) saved them, and
/// without the model limits that have reset since. `None` when nothing
/// is left.
fn read_extras(
    path: &Path,
    account: Option<&crate::usage_export::MeasuredBy>,
    now: DateTime<Utc>,
) -> Option<Extras> {
    let v: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let saved_by = crate::usage_export::MeasuredBy::of_record(&v);
    if let (Some(a), Some(b)) = (account, &saved_by)
        && a.account_uuid != b.account_uuid
    {
        return None;
    }
    let mut extras: Extras = serde_json::from_value(v).ok()?;
    let week = chrono::Duration::days(7);
    let updated_at = extras.updated_at;
    extras
        .models
        .retain(|m| match m.resets_at.or(updated_at.map(|t| t + week)) {
            Some(t) => t > now,
            None => false,
        });
    (!extras.is_empty()).then_some(extras)
}

/// When the last `mcc usage --all` of every account finished on this
/// machine (#169), from [`Paths::usage_refreshed_file`]; `None` when there
/// has been none, or the file can't be read.
pub fn read_refreshed_at(paths: &Paths) -> Option<DateTime<Utc>> {
    let bytes = std::fs::read(&paths.usage_refreshed_file).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    let at = v.get("refreshed_at")?.as_str()?;
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Record `at` as when the last `mcc usage --all` of every account
/// finished (#169). Best effort, as [`save_to_cache`]: a failed write is
/// logged, never an error.
pub fn save_refreshed_at(paths: &Paths, at: DateTime<Utc>) {
    let record = serde_json::json!({
        "refreshed_at": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    });
    if let Err(e) = crate::commands::statusline::write_json(&paths.usage_refreshed_file, &record) {
        crate::log::write(
            "WARN",
            &format!("usage --all: when it finished was not saved: {e:#}"),
        );
    }
}

/// Where a point [`save_point`] saves came from, for its usage export
/// (#152): another machine's numbers keep its time beside this machine's
/// own ([`Usage::own_updated_at`]), so they are `remote`; this machine's
/// own live lookup is `live` (the `--remote` merge saves it again when its
/// time is a fraction of a second later than the cache's); anything else
/// was cached here by the status line.
fn export_source(u: &Usage) -> crate::usage_export::Source {
    use crate::usage_export::Source as S;
    match (u.own_updated_at, u.source) {
        (Some(_), _) => S::Remote,
        (None, Some(Source::Live)) => S::Live,
        (None, _) => S::Statusline,
    }
}

/// Write `name`'s usage export (#152) from the cache `record` just saved,
/// as `guard` allows; a failure is logged, never an error.
fn export(
    paths: &Paths,
    cfg: &crate::config::Config,
    guard: crate::usage_export::Guard<'_>,
    name: &str,
    record: &Value,
    source: crate::usage_export::Source,
) {
    let now = Utc::now();
    if let Err(e) = crate::usage_export::write(paths, cfg, name, record, source, now, guard) {
        crate::log::write(
            "WARN",
            &format!("usage {name}: usage export not written: {e:#}"),
        );
    }
}

/// The cache record for `u`, built the way the statusline shim builds it from
/// Claude Code's `rate_limits`; `None` unless `u` has a window to save.
fn cache_record(name: &str, u: &Usage, now: DateTime<Utc>) -> Option<Value> {
    if u.status != Status::Ok {
        return None;
    }
    let limit = |w: &Option<Window>| {
        w.as_ref().map(|w| {
            serde_json::json!({
                "used_percentage": w.percent,
                "resets_at": w.resets_at.map(|t| t.timestamp()),
            })
        })
    };
    let status = serde_json::json!({
        "rate_limits": {"five_hour": limit(&u.five_hour), "seven_day": limit(&u.weekly)},
    });
    crate::commands::statusline::usage_record(name, &status, now)
}

/// A time as Claude Code's status line gives it (epoch seconds) or as an
/// RFC 3339 string.
pub(crate) fn timestamp(v: &Value) -> Option<DateTime<Utc>> {
    match v {
        Value::Number(n) => DateTime::from_timestamp(n.as_f64()? as i64, 0),
        Value::String(s) => DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|t| t.with_timezone(&Utc)),
        _ => None,
    }
}

/// Fetch usage for every target in parallel; results are in target order.
/// Each outcome is logged (reason codes only, never token material).
pub fn fetch_all(targets: &[Target]) -> Vec<Usage> {
    crate::log::write(
        "INFO",
        &format!("fetching 5h/weekly usage for {} profiles", targets.len()),
    );
    let all: Vec<Usage> = fetch_parallel(targets)
        .into_iter()
        .map(|u| u.with_source(Source::Live))
        .collect();
    log_outcomes("live", targets, &all);
    all
}

fn log_outcomes(kind: &str, targets: &[Target], all: &[Usage]) {
    for (t, u) in targets.iter().zip(all) {
        let outcome = match u.reason {
            Some(r) => format!("unavailable ({})", r.code()),
            None => "ok".into(),
        };
        crate::log::write("INFO", &format!("usage {} ({kind}): {outcome}", t.name));
    }
}

/// The HTTP client for the usage request, which carries the profile's OAuth
/// bearer token: 2 s to connect, 4 s for the whole request, no redirects (the
/// token is never sent anywhere else), no proxy taken from the environment
/// (ureq 3 reads `HTTPS_PROXY` & co. by default; ureq 2 as mcc used it did
/// not), and an honest `mcc/<version>` User-Agent.
fn usage_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(2)))
        .timeout_global(Some(Duration::from_secs(4)))
        .max_redirects(0)
        .proxy(None)
        .user_agent(concat!("mcc/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn fetch_parallel(targets: &[Target]) -> Vec<Usage> {
    let agent = usage_agent();
    let url = endpoint();
    let now = Utc::now();
    std::thread::scope(|s| {
        let handles: Vec<_> = targets
            .iter()
            .map(|t| {
                let (agent, url) = (&agent, url.as_deref());
                s.spawn(move || fetch_one(agent, url, t, now))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Usage::unavailable(Reason::Network))
            })
            .collect()
    })
}

fn fetch_one(agent: &ureq::Agent, url: Option<&str>, t: &Target, now: DateTime<Utc>) -> Usage {
    // An API-key profile has no OAuth token to read or send (#132).
    if t.api_key {
        return Usage::unavailable(Reason::NotLoggedIn);
    }
    let token = match find_token(&t.config_dir, t.is_default, now, keychain_secret) {
        Credential::Valid(token) => token,
        Credential::Expired => return Usage::unavailable(Reason::TokenExpired),
        Credential::Missing => return Usage::unavailable(Reason::NotLoggedIn),
    };
    let Some(url) = url else {
        return Usage::unavailable(Reason::Network);
    };
    request_usage(agent, url, &token.0)
}

/// GET the usage endpoint with `token` and map the outcome. HTTP 4xx/5xx
/// arrive as `Error::StatusCode` (ureq's default); a 3xx is returned as is,
/// since redirects are off, and counts as an HTTP error.
fn request_usage(agent: &ureq::Agent, url: &str, token: &str) -> Usage {
    let res = agent
        .get(url)
        .header("Authorization", &format!("Bearer {token}"))
        .header("anthropic-beta", BETA)
        .header("Accept", "application/json")
        .call();
    match res {
        Ok(mut resp) if resp.status() == 200 => match resp.body_mut().read_to_string() {
            Ok(body) => parse_response(&body).unwrap_or(Usage::unavailable(Reason::ParseError)),
            Err(_) => Usage::unavailable(Reason::Network),
        },
        Ok(_) => Usage::unavailable(Reason::HttpError),
        Err(ureq::Error::StatusCode(code)) => Usage::unavailable(status_reason(code)),
        // Connection failures, timeouts, TLS and protocol errors.
        Err(_) => Usage::unavailable(Reason::Network),
    }
}

fn status_reason(code: u16) -> Reason {
    match code {
        401 => Reason::TokenExpired,
        403 => Reason::Unauthorized,
        429 => Reason::RateLimited,
        _ => Reason::HttpError,
    }
}

/// Parse the usage response: the flat `five_hour` / `seven_day` objects
/// (`utilization`, `resets_at`), falling back to `limits[]` entries of kind
/// `session` / `weekly_all` (`percent`, `resets_at`). `None` = not usage JSON.
fn parse_response(body: &str) -> Option<Usage> {
    let v: Value = serde_json::from_str(body).ok()?;
    let obj = v.as_object()?;
    let limit = |kind: &str| {
        v.get("limits")
            .and_then(Value::as_array)?
            .iter()
            .find(|l| l.get("kind").and_then(Value::as_str) == Some(kind))
            .and_then(|l| window(l, "percent"))
    };
    let five_hour = v
        .get("five_hour")
        .and_then(|w| window(w, "utilization"))
        .or_else(|| limit("session"));
    let weekly = v
        .get("seven_day")
        .and_then(|w| window(w, "utilization"))
        .or_else(|| limit("weekly_all"));
    let known = ["five_hour", "seven_day", "limits"]
        .iter()
        .any(|k| obj.contains_key(*k));
    if !(known || five_hour.is_some() || weekly.is_some()) {
        return None;
    }
    let mut u = Usage::ok(five_hour, weekly);
    let extras = Extras {
        updated_at: None,
        models: model_windows(&v),
        credits: v.get("spend").and_then(credits),
    };
    u.extras = (!extras.is_empty()).then_some(extras);
    Some(u)
}

/// The `limits[]` rows of kind `weekly_scoped` that name a model. Rows
/// are told apart by `kind`, never by their label.
fn model_windows(v: &Value) -> Vec<ModelWindow> {
    let Some(rows) = v.get("limits").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter(|l| l.get("kind").and_then(Value::as_str) == Some("weekly_scoped"))
        .filter_map(|l| {
            let model = l.get("scope")?.get("model")?;
            let name = ["display_name", "id"].iter().find_map(|k| {
                let s = printable(model.get(*k)?.as_str()?);
                (!s.is_empty()).then_some(s)
            })?;
            let w = window(l, "percent")?;
            Some(ModelWindow {
                model: name,
                percent: w.percent,
                resets_at: w.resets_at,
            })
        })
        .collect()
}

/// The usage API's `spend` object; `None` when it says nothing usable.
fn credits(spend: &Value) -> Option<Credits> {
    let enabled = spend.get("enabled")?.as_bool()?;
    let money = |key: &str| spend.get(key).and_then(money);
    Some(Credits {
        enabled,
        used: money("used"),
        limit: money("limit"),
        balance: money("balance"),
    })
}

/// `{"amount_minor": 1234, "currency": "USD", "exponent": 2}`; an
/// exponent past 9 is not money, nor is a currency of control characters
/// alone (they are removed).
fn money(v: &Value) -> Option<Money> {
    let currency = printable(v.get("currency")?.as_str()?);
    Some(Money {
        amount_minor: v.get("amount_minor")?.as_i64()?,
        currency: (!currency.is_empty()).then_some(currency)?,
        exponent: u32::try_from(v.get("exponent")?.as_u64()?)
            .ok()
            .filter(|e| *e <= 9)?,
    })
}

fn window(v: &Value, key: &str) -> Option<Window> {
    let percent = v.get(key)?.as_f64()?;
    let resets_at = v
        .get("resets_at")
        .and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc));
    Some(Window { percent, resets_at })
}

/// "42%" (rounded).
pub fn percent(p: f64) -> String {
    format!("{}%", p.round() as i64)
}

/// Time left until `t`: "35m", "2h 14m", "3d 4h"; "now" once past.
pub fn until(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (t - now).num_seconds();
    if secs <= 0 {
        return "now".into();
    }
    let mins = (secs + 59) / 60;
    let (d, h, m) = (mins / 1440, mins % 1440 / 60, mins % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

/// `t` in local time, e.g. "Sat Oct 10 16:00".
pub fn local_time(t: DateTime<Utc>) -> String {
    t.with_timezone(&chrono::Local)
        .format("%a %b %-d %H:%M")
        .to_string()
}

/// The hint under a table where some profiles have no cached usage
/// ([`Reason::NoData`]), naming them; `None` when every profile has some.
pub fn no_data_hint(names: &[&str], usages: &[&Usage]) -> Option<String> {
    let missing: Vec<String> = names
        .iter()
        .zip(usages)
        .filter(|(_, u)| u.reason == Some(Reason::NoData))
        .map(|(n, _)| format!("`{n}`"))
        .collect();
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "no recent usage cached for {}: run /usage in Claude Code to see it; `mcc statusline install` caches it as you work (Team and Enterprise seats may report none)",
        missing.join(", ")
    ))
}

/// The hint under the API-key block where some API-key profiles have no
/// spend recorded yet, naming them; `None` when every one has some.
pub fn no_cost_hint(names: &[&str], usages: &[&Usage]) -> Option<String> {
    let missing: Vec<String> = names
        .iter()
        .zip(usages)
        .filter(|(_, u)| u.est_cost_usd.is_none())
        .map(|(n, _)| format!("`{n}`"))
        .collect();
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "no cost recorded yet for {} — start a Claude Code session in this profile (mcc estimates API spend from what Claude Code reports to its statusline, on this machine only)",
        missing.join(", ")
    ))
}

/// An API-key profile's spend, as `mcc list` and `mcc usage` show it:
/// "est. $1.23 this month", "… of $50.00 budget (2%)" with a budget, or
/// "—" and why when there is no estimate.
pub fn spend_text(u: &Usage) -> String {
    if u.reason == Some(Reason::Disabled) {
        return format!("— ({})", Reason::Disabled.describe());
    }
    let budget = u.budget_usd.map(|b| format!("${b:.2} budget"));
    match (u.est_cost_usd, budget) {
        (None, None) => "— (no cost recorded yet)".into(),
        (None, Some(b)) => format!("— (no cost recorded yet; {b})"),
        (Some(c), None) => format!("est. ${c:.2} this month"),
        (Some(c), Some(b)) => match u.budget_usd.filter(|b| *b > 0.0) {
            Some(total) => format!(
                "est. ${c:.2} this month of {b} ({})",
                crate::ui::percent_text(c / total * 100.0)
            ),
            None => format!("est. ${c:.2} this month of {b}"),
        },
    }
}

/// How long ago `t` was: "just now", "12m ago", "3h ago", "2d ago".
pub fn age(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    match (now - t).num_seconds().max(0) {
        0..60 => "just now".into(),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86400),
    }
}

/// The largest unit of [`until`]: "35m", "2h", "3d", "now".
pub fn until_short(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    until(t, now)
        .split(' ')
        .next()
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn parses_full_response() {
        let body = r#"{
            "five_hour": {"utilization": 42, "resets_at": "2026-10-10T16:00:00.123+00:00"},
            "seven_day": {"utilization": 18.5, "resets_at": "2026-10-14T00:00:00Z"},
            "seven_day_opus": null,
            "limits": [{"kind": "session", "percent": 99, "resets_at": null}]
        }"#;
        let u = parse_response(body).unwrap();
        assert_eq!(u.status, Status::Ok);
        assert_eq!(u.reason, None);
        let five = u.five_hour.unwrap();
        assert_eq!(five.percent, 42.0);
        assert_eq!(five.resets_at, Some(at("2026-10-10T16:00:00.123Z")));
        let week = u.weekly.unwrap();
        assert_eq!(week.percent, 18.5);
        assert_eq!(week.resets_at, Some(at("2026-10-14T00:00:00Z")));
    }

    #[test]
    fn null_window_is_ok_without_data() {
        let u = parse_response(
            r#"{"five_hour": null, "seven_day": {"utilization": 3, "resets_at": null}}"#,
        )
        .unwrap();
        assert_eq!(u.status, Status::Ok);
        assert_eq!(u.five_hour, None);
        assert_eq!(
            u.weekly,
            Some(Window {
                percent: 3.0,
                resets_at: None
            })
        );
    }

    #[test]
    fn falls_back_to_limits() {
        let u = parse_response(
            r#"{"limits": [
                {"kind": "weekly_scoped", "percent": 70, "resets_at": "2026-10-12T00:00:00Z"},
                {"kind": "weekly_all", "percent": 25.25, "resets_at": "2026-10-13T00:00:00Z"},
                {"kind": "session", "percent": 7, "resets_at": "2026-10-10T05:00:00Z"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(u.five_hour.unwrap().percent, 7.0);
        let w = u.weekly.unwrap();
        assert_eq!(w.percent, 25.25);
        assert_eq!(w.resets_at, Some(at("2026-10-13T00:00:00Z")));
        // A scoped row that names no model is no model limit.
        assert_eq!(u.extras, None);
    }

    /// The usage API's answer as it came for a Team seat in December 2026
    /// (most of its null fields left out): a Fable limit, credits off.
    const DEC_2026: &str = r#"{
        "five_hour": {"utilization": 0.0, "resets_at": null, "used_dollars": null},
        "seven_day": {"utilization": 12.0, "resets_at": "2026-12-15T13:00:00.337891+00:00"},
        "seven_day_opus": null,
        "extra_usage": {"is_enabled": false, "monthly_limit": null, "used_credits": null, "currency": null},
        "limits": [
            {"kind": "session", "group": "session", "percent": 0, "resets_at": null, "scope": null},
            {"kind": "weekly_all", "group": "weekly", "percent": 12, "resets_at": "2026-12-15T13:00:00.337891+00:00", "scope": null},
            {"kind": "weekly_scoped", "group": "weekly", "percent": 31, "resets_at": "2026-12-15T13:00:00+00:00",
             "scope": {"model": {"id": null, "display_name": "Fable"}, "surface": null}}
        ],
        "spend": {
            "used": {"amount_minor": 0, "currency": "USD", "exponent": 2},
            "limit": null, "percent": 0, "enabled": false, "cap": null, "balance": null
        },
        "weekly_scoped_shares": [{"limit_index": 2, "used_percent_of_weekly": 0, "allowance_percent_of_weekly": 50}]
    }"#;

    #[test]
    fn reads_model_limits_and_credits() {
        let u = parse_response(DEC_2026).unwrap();
        // The two windows read as before.
        assert_eq!(u.five_hour.as_ref().unwrap().percent, 0.0);
        assert_eq!(u.weekly.as_ref().unwrap().percent, 12.0);
        let x = u.extras.unwrap();
        assert_eq!(
            x.models,
            vec![ModelWindow {
                model: "Fable".into(),
                percent: 31.0,
                resets_at: Some(at("2026-12-15T13:00:00Z")),
            }]
        );
        let c = x.credits.unwrap();
        assert!(!c.enabled);
        assert_eq!(
            c.used,
            Some(Money {
                amount_minor: 0,
                currency: "USD".into(),
                exponent: 2
            })
        );
        assert_eq!((c.limit, c.balance), (None, None));
        assert!(
            !Credits {
                enabled: false,
                used: c.used.clone(),
                limit: None,
                balance: None
            }
            .worth_showing()
        );
        assert_eq!(x.updated_at, None);
    }

    #[test]
    fn strips_control_characters_from_model_and_currency() {
        let body = r#"{
            "limits": [
                {"kind": "weekly_scoped", "percent": 31, "resets_at": null,
                 "scope": {"model": {"id": null, "display_name": "Fa\u001b[2Jble\u0007"}}},
                {"kind": "weekly_scoped", "percent": 5, "resets_at": null,
                 "scope": {"model": {"id": "opus", "display_name": "\u001b\n"}}}
            ],
            "spend": {
                "enabled": true,
                "used": {"amount_minor": 320, "currency": "U\u001b]0;xSD\u0007", "exponent": 2},
                "balance": {"amount_minor": 100, "currency": "\u001b", "exponent": 2}
            }
        }"#;
        let x = parse_response(body).unwrap().extras.unwrap();
        let names: Vec<&str> = x.models.iter().map(|m| m.model.as_str()).collect();
        // A name of control characters alone falls back to the id.
        assert_eq!(names, ["Fa[2Jble", "opus"]);
        let c = x.credits.as_ref().unwrap();
        assert_eq!(c.used.as_ref().unwrap().currency, "U]0;xSD");
        // A currency of control characters alone is no money.
        assert_eq!(c.balance, None);
        let json = serde_json::to_string(&x).unwrap();
        assert!(!json.contains("001b") && !json.contains('\u{1b}'), "{json}");
        assert!(!c.text().chars().any(char::is_control), "{}", c.text());
        // What a cache or another machine hands back is printed clean too.
        let saved = Money {
            amount_minor: 1234,
            currency: "E\u{1b}[31mUR".into(),
            exponent: 2,
        };
        assert_eq!(saved.text(), "12.34 E[31mUR");
        assert_eq!(printable("Fa\u{1b}ble\t\n"), "Fable");
    }

    #[test]
    fn credits_text() {
        let usd = |minor| {
            Some(Money {
                amount_minor: minor,
                currency: "USD".into(),
                exponent: 2,
            })
        };
        let c = |enabled, used, limit, balance| Credits {
            enabled,
            used,
            limit,
            balance,
        };
        assert_eq!(
            c(true, usd(320), usd(5000), None).text(),
            "$3.20 of $50.00 used"
        );
        assert_eq!(c(true, usd(320), None, None).text(), "$3.20 used");
        assert_eq!(c(true, usd(0), usd(5000), None).text(), "$50.00 limit");
        assert_eq!(c(true, usd(0), None, usd(1200)).text(), "$12.00 left");
        assert_eq!(c(true, usd(0), None, None).text(), "on");
        assert_eq!(c(false, None, None, usd(1200)).text(), "$12.00 left (off)");
        assert!(c(false, None, None, usd(1200)).worth_showing());
        assert!(c(false, usd(1), None, None).worth_showing());
        assert!(!c(false, usd(0), None, usd(0)).worth_showing());
        let eur = Money {
            amount_minor: 1234,
            currency: "EUR".into(),
            exponent: 2,
        };
        assert_eq!(eur.text(), "12.34 EUR");
        // Money that is not money is left out, not guessed at.
        assert_eq!(
            money(&serde_json::json!({"amount_minor": 1, "currency": "USD"})),
            None
        );
        assert_eq!(
            money(&serde_json::json!({"amount_minor": 1, "currency": "USD", "exponent": 40})),
            None
        );
    }

    #[test]
    fn extras_saved_by_a_live_lookup_read_back() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path().to_path_buf());
        let now = at("2026-12-08T12:00:00Z");
        let mut live = parse_response(DEC_2026).unwrap().with_source(Source::Live);
        live.extras.as_mut().unwrap().credits = Some(Credits {
            enabled: true,
            used: None,
            limit: None,
            balance: Some(Money {
                amount_minor: 1200,
                currency: "USD".into(),
                exponent: 2,
            }),
        });
        live.measured_by = Some(crate::usage_export::MeasuredBy {
            account_uuid: "acct-1".into(),
            org_uuid: None,
        });
        save_extras(&paths, "work", &live, now);
        let path = paths.profile_state_dir("work").join(EXTRAS_FILE);

        let later = at("2026-12-08T12:10:00Z");
        let x = read_extras(&path, live.measured_by.as_ref(), later).unwrap();
        assert_eq!(x.updated_at, Some(now));
        assert_eq!(x.models, live.extras.as_ref().unwrap().models);
        assert_eq!(x.credits, live.extras.as_ref().unwrap().credits);
        // Unknown account on the cached windows: still shown.
        assert!(read_extras(&path, None, later).is_some());
        // Another account's: never shown.
        let other = crate::usage_export::MeasuredBy {
            account_uuid: "acct-2".into(),
            org_uuid: None,
        };
        assert_eq!(read_extras(&path, Some(&other), later), None);
        // Once the Fable limit has reset only the credits are left.
        let after_reset = read_extras(&path, None, at("2026-12-15T13:00:01Z")).unwrap();
        assert!(after_reset.models.is_empty());
        assert!(after_reset.credits.is_some());

        // Through read_all: shown, until the account switches after they
        // were saved.
        let target = Target {
            name: "work".into(),
            config_dir: d.path().join("work"),
            is_default: false,
            api_key: false,
            budget_usd: None,
        };
        let read = || {
            read_all(&paths, std::slice::from_ref(&target))
                .remove(0)
                .extras
        };
        assert!(read().is_some());
        let marker = paths
            .profile_state_dir("work")
            .join(crate::usage_export::SWITCHED_FILE);
        std::fs::write(&marker, "2026-12-08T11:00:00Z").unwrap();
        assert!(read().is_some(), "a switch before they were saved");
        std::fs::write(&marker, "2026-12-08T12:00:00Z").unwrap();
        assert_eq!(read(), None, "a switch in the same second");
        std::fs::write(&marker, "garbage").unwrap();
        assert_eq!(read(), None, "in doubt");
        std::fs::remove_file(&marker).unwrap();

        // A lookup that found none removes what an earlier one saved.
        save_extras(&paths, "work", &Usage::ok(None, None), now);
        assert!(!path.exists());
    }

    #[test]
    fn usage_without_extras_reads_as_before() {
        // An older mcc's row (no `extras`) reads, and one without extras
        // writes no `extras` key.
        let u: Usage = serde_json::from_value(serde_json::json!({
            "status": "ok", "reason": null, "five_hour": null,
            "weekly": {"percent": 3.0, "resets_at": null}, "source": "cache", "updated_at": null
        }))
        .unwrap();
        assert_eq!(u.extras, None);
        assert!(serde_json::to_value(&u).unwrap().get("extras").is_none());
    }

    #[test]
    fn rejects_malformed_or_unknown_json() {
        assert_eq!(parse_response("not json"), None);
        assert_eq!(parse_response("[1, 2]"), None);
        assert_eq!(parse_response(r#"{"error": "nope"}"#), None);
        assert_eq!(
            parse_response(r#"{"five_hour": {"utilization": "x"}}"#)
                .unwrap()
                .five_hour,
            None
        );
    }

    #[test]
    fn json_shape() {
        let u = Usage::ok(
            Some(Window {
                percent: 42.0,
                resets_at: Some(at("2026-10-10T16:00:00Z")),
            }),
            None,
        );
        assert_eq!(
            serde_json::to_value(&u).unwrap(),
            serde_json::json!({
                "status": "ok",
                "reason": null,
                "five_hour": {"percent": 42.0, "resets_at": "2026-10-10T16:00:00Z"},
                "weekly": null,
                "source": null,
                "updated_at": null
            })
        );
        assert_eq!(
            serde_json::to_value(
                Usage::unavailable(Reason::TokenExpired).with_source(Source::Live)
            )
            .unwrap(),
            serde_json::json!({"status": "unavailable", "reason": "token_expired", "five_hour": null, "weekly": null, "source": "live", "updated_at": null})
        );
        let mut cached = Usage::unavailable(Reason::NoData).with_source(Source::Cache);
        cached.updated_at = Some(at("2026-10-10T12:00:00Z"));
        assert_eq!(
            serde_json::to_value(&cached).unwrap()["updated_at"],
            "2026-10-10T12:00:00Z"
        );
        assert_eq!(serde_json::to_value(Source::Cache).unwrap(), "cache");
        for r in [
            Reason::NotLoggedIn,
            Reason::TokenExpired,
            Reason::Unauthorized,
            Reason::RateLimited,
            Reason::Network,
            Reason::HttpError,
            Reason::ParseError,
            Reason::Disabled,
            Reason::NoData,
            Reason::NotLookedUp,
            Reason::NoOrganizations,
            Reason::MissingToken,
            Reason::PermissionDenied,
            Reason::DecodeFailed,
            Reason::MissingQuota,
        ] {
            assert_eq!(serde_json::to_value(r).unwrap(), r.code());
        }
        assert_eq!(Usage::default().reason, Some(Reason::Disabled));
    }

    #[test]
    fn sort_order_names_and_parses() {
        for (s, order) in [
            ("name", SortOrder::Name),
            ("five-hour", SortOrder::FiveHour),
            ("five-hour-reset", SortOrder::FiveHourReset),
            ("weekly", SortOrder::Weekly),
            ("weekly-reset", SortOrder::WeeklyReset),
        ] {
            assert_eq!(SortOrder::named(s), Some(order), "{s}");
            assert_eq!(order.name(), s);
            assert_eq!(serde_json::to_value(order).unwrap(), s);
        }
        // Trimmed, case-insensitive (a hand-edited value counts).
        assert_eq!(SortOrder::named(" Weekly "), Some(SortOrder::Weekly));
        for bad in ["", "week", "five_hour", "nope"] {
            assert_eq!(SortOrder::named(bad), None, "{bad}");
        }
        // With no --sort and no [usage] sort: weekly usage, least to most.
        assert_eq!(SortOrder::DEFAULT, SortOrder::Weekly);
        for s in [
            "name",
            "five-hour",
            "five-hour-reset",
            "weekly",
            "weekly-reset",
        ] {
            assert!(SORT_ORDERS.contains(s), "{s}");
        }
        assert_eq!(check_sort_order(" five-hour ").unwrap(), "five-hour");
        let err = check_sort_order("bogus").unwrap_err();
        assert!(
            err.contains("\"bogus\"") && err.contains("weekly-reset"),
            "{err}"
        );
    }

    #[test]
    fn account_ids_match_the_same_seat_only() {
        let id = account_id("Ann@Example.com ", Some("org-1"));
        assert_eq!(id.len(), 64);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert_eq!(id, account_id("ann@example.com", Some(" org-1")));
        assert_ne!(id, account_id("ann@example.com", Some("org-2")));
        assert_ne!(id, account_id("ann@example.com", None));
        assert_ne!(id, account_id("bob@example.com", Some("org-1")));
        assert_eq!(
            account_id("ann@example.com", None),
            account_id("ANN@example.com", Some(""))
        );
    }

    #[test]
    fn keychain_service_names() {
        assert_eq!(
            keychain_service(Path::new("/Users/me/.claude"), true),
            "Claude Code-credentials"
        );
        // printf '%s' '/Users/me/.mcc/profiles/work' | shasum -a 256 → 8fa2c68f…
        assert_eq!(
            keychain_service(Path::new("/Users/me/.mcc/profiles/work"), false),
            "Claude Code-credentials-8fa2c68f"
        );
    }

    #[test]
    fn credential_expiry() {
        let now = at("2026-10-10T12:00:00Z");
        let blob = |exp: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"tok-x","refreshToken":"r","expiresAt":{exp}}}}}"#
            )
        };
        let ms = now.timestamp_millis();
        assert!(matches!(
            parse_credential(blob(ms + 60_000).as_bytes(), now),
            Credential::Valid(AccessToken(ref t)) if t == "tok-x"
        ));
        assert!(matches!(
            parse_credential(blob(ms - 1).as_bytes(), now),
            Credential::Expired
        ));
        assert!(matches!(
            parse_credential(br#"{"claudeAiOauth":{"accessToken":"tok-x"}}"#, now),
            Credential::Valid(_)
        ));
        for missing in [
            &br#"{"secret":"x"}"#[..],
            br#"{"claudeAiOauth":{"accessToken":""}}"#,
            b"garbage",
        ] {
            assert!(matches!(
                parse_credential(missing, now),
                Credential::Missing
            ));
        }
    }

    #[test]
    fn find_token_sources_and_precedence() {
        let d = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let blob = |tok: &str, exp: i64| {
            format!(r#"{{"claudeAiOauth":{{"accessToken":"{tok}","expiresAt":{exp}}}}}"#)
        };
        let past = now.timestamp_millis() - 1000;
        let future = now.timestamp_millis() + 3_600_000;
        let none = |_: &str| None;
        let asked = std::cell::RefCell::new(Vec::new());
        let keychain = |service: &str| {
            asked.borrow_mut().push(service.to_string());
            Some(blob("from-keychain", future).into_bytes())
        };
        let token = |c: Credential| match c {
            Credential::Valid(AccessToken(t)) => t,
            other => format!("{other:?}"),
        };

        assert_eq!(token(find_token(d.path(), false, now, none)), "Missing");
        // Nothing in the file: the keychain item for this dir is used.
        assert_eq!(
            token(find_token(d.path(), false, now, keychain)),
            "from-keychain"
        );
        assert_eq!(
            asked.borrow().as_slice(),
            [keychain_service(d.path(), false)]
        );
        // An expired file token loses to a valid keychain one…
        std::fs::write(d.path().join(".credentials.json"), blob("old", past)).unwrap();
        assert_eq!(token(find_token(d.path(), false, now, none)), "Expired");
        assert_eq!(
            token(find_token(d.path(), true, now, keychain)),
            "from-keychain"
        );
        assert_eq!(asked.borrow().last().unwrap(), "Claude Code-credentials");
        // …and a valid file token is used without asking the keychain.
        std::fs::write(
            d.path().join(".credentials.json"),
            blob("from-file", future),
        )
        .unwrap();
        let before = asked.borrow().len();
        assert_eq!(
            token(find_token(d.path(), false, now, keychain)),
            "from-file"
        );
        assert_eq!(asked.borrow().len(), before);
    }

    fn times_blob(deadline: Option<i64>, access: Option<i64>) -> String {
        let field =
            |k: &str, v: Option<i64>| v.map(|v| format!(r#","{k}":{v}"#)).unwrap_or_default();
        format!(
            r#"{{"claudeAiOauth":{{"accessToken":"tok-secret","refreshToken":"ref-secret"{}{}}}}}"#,
            field("refreshTokenExpiresAt", deadline),
            field("expiresAt", access)
        )
    }

    #[test]
    fn login_times_read_only_the_two_timestamps() {
        let ms = at("2026-10-10T12:00:00Z").timestamp_millis();
        let (deadline, access) = parse_times(
            times_blob(Some(ms), Some(ms + 1000)).as_bytes(),
            AccessExpiry::Read,
        );
        assert_eq!(deadline, Ok(at("2026-10-10T12:00:00Z")));
        assert_eq!(access, Some(at("2026-10-10T12:00:01Z")));
        // A float, as JavaScript may write it, is read too.
        let (deadline, _) = parse_times(
            br#"{"claudeAiOauth":{"refreshTokenExpiresAt":1791000000000.0}}"#,
            AccessExpiry::Skip,
        );
        assert_eq!(
            deadline,
            Ok(DateTime::from_timestamp_millis(1_791_000_000_000).unwrap())
        );
        // Absent, malformed or out of range: unknown, and why.
        for access in [AccessExpiry::Skip, AccessExpiry::Read] {
            assert_eq!(
                parse_times(times_blob(None, Some(ms)).as_bytes(), access).0,
                Err(UnknownDeadline::NotRecorded)
            );
        }
        for bad in [
            &b"garbage"[..],
            br#"{"claudeAiOauth":{"refreshTokenExpiresAt":"soon"}}"#,
            br#"{"claudeAiOauth":{"refreshTokenExpiresAt":-5}}"#,
            br#"{"claudeAiOauth":{"refreshTokenExpiresAt":1e300}}"#,
        ] {
            assert_eq!(
                parse_times(bad, AccessExpiry::Skip).0,
                Err(UnknownDeadline::Malformed),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        assert_eq!(
            parse_times(br#"{"token":"fake"}"#, AccessExpiry::Skip).0,
            Err(UnknownDeadline::NoCredentials)
        );
    }

    #[test]
    fn the_usage_read_binds_the_login_deadline_alone() {
        let ms = at("2026-10-10T12:00:00Z").timestamp_millis();
        // `mcc usage` never binds the access token's expiry...
        let (deadline, access) = parse_times(
            times_blob(Some(ms), Some(ms + 1000)).as_bytes(),
            AccessExpiry::Skip,
        );
        assert_eq!(deadline, Ok(at("2026-10-10T12:00:00Z")));
        assert_eq!(access, None);
        // ...so even an `expiresAt` it could not parse leaves the deadline.
        let odd =
            br#"{"claudeAiOauth":{"expiresAt":"soon","refreshTokenExpiresAt":1791000000000}}"#;
        assert_eq!(
            parse_times(odd, AccessExpiry::Skip).0,
            Ok(DateTime::from_timestamp_millis(1_791_000_000_000).unwrap())
        );
        assert_eq!(
            parse_times(odd, AccessExpiry::Read).0,
            Err(UnknownDeadline::Malformed)
        );
        // And neither does `login_times`, the path `mcc usage` takes.
        if disabled_by_env() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join(".credentials.json"),
            times_blob(Some(ms), Some(ms + 1000)),
        )
        .unwrap();
        let t = login_times(
            &Paths::new(d.path().to_path_buf()),
            "p",
            d.path(),
            false,
            false,
        );
        assert_eq!(t.deadline.at(), Some(at("2026-10-10T12:00:00Z")));
        assert_eq!(t.access_expires_at, None);
    }

    #[test]
    fn login_times_take_the_newest_deadline_and_skip_the_keychain_unless_allowed() {
        let d = tempfile::tempdir().unwrap();
        let older = at("2026-10-11T00:00:00Z");
        let newer = at("2026-11-05T00:00:00Z");
        let asked = std::cell::RefCell::new(Vec::new());
        let keychain = |service: &str| {
            asked.borrow_mut().push(service.to_string());
            KeychainItem::Found(times_blob(Some(newer.timestamp_millis()), None).into_bytes())
        };
        // Nothing anywhere.
        let t = find_times(d.path(), false, false, None, AccessExpiry::Read, keychain);
        assert_eq!(
            t.deadline,
            LoginDeadline::Unknown(UnknownDeadline::NoCredentials)
        );
        assert!(asked.borrow().is_empty(), "the keychain was asked");
        std::fs::write(
            d.path().join(".credentials.json"),
            times_blob(
                Some(older.timestamp_millis()),
                Some(older.timestamp_millis()),
            ),
        )
        .unwrap();
        // The file alone, without the keychain.
        let t = find_times(d.path(), false, false, None, AccessExpiry::Read, keychain);
        assert_eq!(
            t.deadline,
            LoginDeadline::Known {
                at: older,
                source: DeadlineSource::CredentialsFile
            }
        );
        assert_eq!(t.access_expires_at, Some(older));
        assert!(asked.borrow().is_empty(), "the keychain was asked");
        // Both: the newer deadline wins, wherever it is.
        let t = find_times(d.path(), true, true, None, AccessExpiry::Read, keychain);
        assert_eq!(
            t.deadline,
            LoginDeadline::Known {
                at: newer,
                source: DeadlineSource::Keychain
            }
        );
        assert_eq!(asked.borrow().as_slice(), ["Claude Code-credentials"]);
        let none = |_: &str| KeychainItem::NotFound;
        assert_eq!(
            find_times(d.path(), true, true, None, AccessExpiry::Skip, none)
                .deadline
                .at(),
            Some(older)
        );
        // A malformed file is unknown for that reason.
        std::fs::write(d.path().join(".credentials.json"), "{oops").unwrap();
        assert_eq!(
            find_times(d.path(), false, true, None, AccessExpiry::Skip, none).deadline,
            LoginDeadline::Unknown(UnknownDeadline::Malformed)
        );
    }

    /// #148: what the cached read of profile `p` finds, with `dir` its
    /// config dir: the file and the saved Keychain deadline, the Keychain
    /// itself never asked.
    fn cached_deadline(paths: &Paths, dir: &Path, is_default: bool) -> LoginDeadline {
        let saved = saved_deadline(&read_saved(paths, "p"), dir, is_default);
        let never = |_: &str| -> KeychainItem { panic!("the keychain was asked") };
        find_times(dir, is_default, false, saved, AccessExpiry::Skip, never).deadline
    }

    fn write_file_deadline(dir: &Path, deadline: DateTime<Utc>) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join(".credentials.json"),
            times_blob(Some(deadline.timestamp_millis()), None),
        )
        .unwrap();
    }

    fn login_test_paths() -> (tempfile::TempDir, Paths, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path().to_path_buf());
        let dir = d.path().join("profiles/p");
        std::fs::create_dir_all(&dir).unwrap();
        (d, paths, dir)
    }

    #[test]
    fn saved_login_deadline_newer_than_file_wins() {
        let now = at("2026-12-02T07:00:00Z");
        for (file, keychain) in [
            // A stale file, its login over or nearly...
            (at("2026-11-28T00:00:00Z"), at("2026-12-07T00:00:00Z")),
            (at("2026-12-03T00:00:00Z"), at("2026-12-31T00:00:00Z")),
            // ...or only a second older.
            (at("2026-12-20T00:00:00Z"), at("2026-12-20T00:00:01Z")),
        ] {
            let (_d, paths, dir) = login_test_paths();
            write_file_deadline(&dir, file);
            save_keychain_read(
                &paths,
                "p",
                &dir,
                false,
                KeychainRead::Deadline(keychain),
                now,
            );
            assert_eq!(
                cached_deadline(&paths, &dir, false),
                LoginDeadline::Known {
                    at: keychain,
                    source: DeadlineSource::Keychain
                }
            );
        }
        // A Keychain-only login: no file at all.
        let (_d, paths, dir) = login_test_paths();
        let keychain = at("2026-12-02T00:42:00Z");
        save_keychain_read(
            &paths,
            "p",
            &dir,
            false,
            KeychainRead::Deadline(keychain),
            now,
        );
        assert_eq!(cached_deadline(&paths, &dir, false).at(), Some(keychain));
    }

    #[test]
    fn saved_login_deadline_older_than_file_loses() {
        let (_d, paths, dir) = login_test_paths();
        let now = at("2026-12-02T07:00:00Z");
        let file = at("2026-12-30T00:00:00Z");
        write_file_deadline(&dir, file);
        save_keychain_read(
            &paths,
            "p",
            &dir,
            false,
            KeychainRead::Deadline(at("2026-12-07T00:00:00Z")),
            now,
        );
        assert_eq!(
            cached_deadline(&paths, &dir, false),
            LoginDeadline::Known {
                at: file,
                source: DeadlineSource::CredentialsFile
            }
        );
    }

    #[test]
    fn saved_login_deadline_ignored_for_another_service() {
        let (d, paths, dir) = login_test_paths();
        let now = at("2026-12-02T07:00:00Z");
        save_keychain_read(
            &paths,
            "p",
            &dir,
            false,
            KeychainRead::Deadline(at("2026-12-07T00:00:00Z")),
            now,
        );
        // Another config dir (the profile's moved), or the default's item:
        // another Keychain item, so the saved deadline isn't theirs.
        let moved = d.path().join("profiles/q");
        assert_eq!(
            cached_deadline(&paths, &moved, false),
            LoginDeadline::Unknown(UnknownDeadline::NoCredentials)
        );
        assert_eq!(
            cached_deadline(&paths, &dir, true),
            LoginDeadline::Unknown(UnknownDeadline::NoCredentials)
        );
        let file = at("2026-11-28T00:00:00Z");
        write_file_deadline(&moved, file);
        assert_eq!(cached_deadline(&paths, &moved, false).at(), Some(file));
    }

    #[test]
    fn keychain_read_replaces_saved_deadline_even_when_earlier() {
        let (_d, paths, dir) = login_test_paths();
        let file = at("2026-12-01T00:00:00Z");
        write_file_deadline(&dir, file);
        let item = std::cell::Cell::new(at("2026-12-30T00:00:00Z"));
        let keychain = |_: &str| {
            KeychainItem::Found(times_blob(Some(item.get().timestamp_millis()), None).into_bytes())
        };
        for deadline in [at("2026-12-30T00:00:00Z"), at("2026-12-10T00:00:00Z")] {
            item.set(deadline);
            let read = find_times(&dir, false, true, None, AccessExpiry::Skip, keychain).keychain;
            assert_eq!(read, KeychainRead::Deadline(deadline));
            save_keychain_read(&paths, "p", &dir, false, read, at("2026-12-02T07:00:00Z"));
            assert_eq!(
                cached_deadline(&paths, &dir, false),
                LoginDeadline::Known {
                    at: deadline,
                    source: DeadlineSource::Keychain
                }
            );
        }
        // What the Keychain said, even when the file's deadline is newer.
        item.set(at("2026-11-20T00:00:00Z"));
        let t = find_times(&dir, false, true, None, AccessExpiry::Skip, keychain);
        assert_eq!(t.deadline.at(), Some(file));
        assert_eq!(
            t.keychain,
            KeychainRead::Deadline(at("2026-11-20T00:00:00Z"))
        );
    }

    #[test]
    fn keychain_not_found_removes_saved_deadline() {
        let no_deadline = |_: &str| KeychainItem::Found(times_blob(None, None).into_bytes());
        let not_found = |_: &str| KeychainItem::NotFound;
        let (_d, paths, dir) = login_test_paths();
        let saved = paths.profile_state_dir("p").join(LOGIN_FILE);
        for read in [
            find_times(&dir, false, true, None, AccessExpiry::Skip, not_found).keychain,
            find_times(&dir, false, true, None, AccessExpiry::Skip, no_deadline).keychain,
        ] {
            assert_eq!(read, KeychainRead::Absent);
            save_keychain_read(
                &paths,
                "p",
                &dir,
                false,
                KeychainRead::Deadline(at("2026-12-07T00:00:00Z")),
                at("2026-12-02T07:00:00Z"),
            );
            assert!(saved.exists());
            save_keychain_read(&paths, "p", &dir, false, read, at("2026-12-02T08:00:00Z"));
            assert_eq!(
                cached_deadline(&paths, &dir, false),
                LoginDeadline::Unknown(UnknownDeadline::NoCredentials)
            );
            // Nothing else was in it: the file is gone.
            assert!(!saved.exists());
        }
    }

    #[test]
    fn keychain_failure_keeps_saved_deadline() {
        let (_d, paths, dir) = login_test_paths();
        let kept = at("2026-12-07T00:00:00Z");
        save_keychain_read(
            &paths,
            "p",
            &dir,
            false,
            KeychainRead::Deadline(kept),
            at("2026-12-02T07:00:00Z"),
        );
        let failed = |_: &str| KeychainItem::Failed;
        let read = find_times(&dir, false, true, None, AccessExpiry::Skip, failed).keychain;
        assert_eq!(read, KeychainRead::Unknown);
        save_keychain_read(&paths, "p", &dir, false, read, at("2026-12-02T08:00:00Z"));
        assert_eq!(cached_deadline(&paths, &dir, false).at(), Some(kept));
    }

    #[test]
    fn a_local_login_failure_is_kept_until_the_login_works_here() {
        let (_d, paths, dir) = login_test_paths();
        let target = |api_key: bool| Target {
            name: "p".into(),
            config_dir: dir.clone(),
            is_default: false,
            api_key,
            budget_usd: None,
        };
        let failed_at = at("2026-12-02T04:49:00Z");
        let record = |u: Usage, t: Target, when: DateTime<Utc>| {
            record_live_outcomes(&paths, &[t], &[u], when);
        };
        let cache = |extra: &str, updated: &str| {
            std::fs::write(
                paths.profile_state_dir("p").join(USAGE_FILE),
                format!(r#"{{"updated_at":"{updated}"{extra}}}"#),
            )
            .unwrap();
        };
        // Each login reason is kept; an API-key profile's never is.
        for reason in [
            Reason::NotLoggedIn,
            Reason::TokenExpired,
            Reason::Unauthorized,
        ] {
            record(Usage::unavailable(reason), target(false), failed_at);
            assert_eq!(local_failure(&paths, "p"), Some(reason));
        }
        record(
            Usage::unavailable(Reason::NotLoggedIn),
            target(true),
            failed_at,
        );
        assert_eq!(local_failure(&paths, "p"), Some(Reason::Unauthorized));
        record(
            Usage::unavailable(Reason::NotLoggedIn),
            target(false),
            failed_at,
        );
        // Not a login reason: what was kept stays.
        for other in [Reason::Network, Reason::RateLimited] {
            record(Usage::unavailable(other), target(false), failed_at);
            assert_eq!(local_failure(&paths, "p"), Some(Reason::NotLoggedIn));
        }
        // Numbers another machine had, saved here since: still signed out here.
        cache(r#","own_updated_at":null"#, "2026-12-02T07:11:00Z");
        assert_eq!(local_failure(&paths, "p"), Some(Reason::NotLoggedIn));
        // The status line's numbers, from before the failure or the same second.
        for updated in ["2026-12-02T00:09:00Z", "2026-12-02T04:49:00Z"] {
            cache("", updated);
            assert_eq!(local_failure(&paths, "p"), Some(Reason::NotLoggedIn));
        }
        // ...and from after it: Claude Code ran here with a login that works.
        cache("", "2026-12-02T04:49:01Z");
        assert_eq!(local_failure(&paths, "p"), None);
        // Numbers from a live lookup here clear it; so does `mcc login`.
        std::fs::remove_file(paths.profile_state_dir("p").join(USAGE_FILE)).unwrap();
        assert_eq!(local_failure(&paths, "p"), Some(Reason::NotLoggedIn));
        record(Usage::ok(None, None), target(false), failed_at);
        assert_eq!(local_failure(&paths, "p"), None);
        record(
            Usage::unavailable(Reason::TokenExpired),
            target(false),
            failed_at,
        );
        clear_local_failure(&paths, "p");
        assert_eq!(local_failure(&paths, "p"), None);
        assert!(!paths.profile_state_dir("p").join(LOGIN_FILE).exists());
    }

    #[test]
    fn login_warning_window() {
        let now = at("2026-10-10T12:00:00Z");
        let day = chrono::Duration::days(1);
        let s = chrono::Duration::seconds(1);
        // Inside, just inside, exactly on the boundary: warned.
        assert_eq!(login_warning(now + day, now, 2), Some(day));
        assert_eq!(login_warning(now + day * 2 - s, now, 2), Some(day * 2 - s));
        assert_eq!(login_warning(now + day * 2, now, 2), Some(day * 2));
        // Just outside: not.
        assert_eq!(login_warning(now + day * 2 + s, now, 2), None);
        assert_eq!(
            login_warning(now + day * 29, now, LOGIN_WARN_DAYS_MAX),
            None
        );
        // Already past: warned, with the time since as a negative.
        assert_eq!(login_warning(now - day, now, 2), Some(-day));
        // No overflow at the extremes.
        assert_eq!(login_warning(DateTime::<Utc>::MAX_UTC, now, 2), None);
        assert!(login_warning(DateTime::<Utc>::MAX_UTC, now, u32::MAX).is_some());
        assert!(login_warning(DateTime::<Utc>::MIN_UTC, now, 2).is_some());
    }

    #[test]
    fn access_token_is_due_five_minutes_early() {
        let now = at("2026-10-10T12:00:00Z");
        let m = chrono::Duration::minutes(1);
        assert!(!access_token_due(now + m * 6, now));
        assert!(access_token_due(now + m * 5, now));
        assert!(access_token_due(now + m * 4, now));
        assert!(access_token_due(now - m, now));
    }

    #[test]
    fn override_url_must_be_https_or_loopback() {
        for ok in [
            "https://example.com/u",
            "http://127.0.0.1:9/",
            "http://localhost:8080/api/oauth/usage",
            "http://[::1]:7/",
        ] {
            assert!(url_allowed(ok), "{ok}");
        }
        for bad in [
            "http://example.com/",
            "http://127.0.0.1.evil.com/",
            "http://localhost@evil.com/",
            "ftp://127.0.0.1/",
            "127.0.0.1:9",
        ] {
            assert!(!url_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn http_status_mapping() {
        assert_eq!(status_reason(401), Reason::TokenExpired);
        assert_eq!(status_reason(403), Reason::Unauthorized);
        assert_eq!(status_reason(429), Reason::RateLimited);
        assert_eq!(status_reason(500), Reason::HttpError);
    }

    /// A loopback server that answers every connection with `response` (or,
    /// for `None`, reads the request and never answers). Returns its URL and
    /// the raw requests received so far.
    fn serve(response: Option<String>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/oauth/usage", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req = String::new();
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if line == "\r\n" => break,
                        Ok(_) => req.push_str(&line),
                    }
                }
                log.lock().unwrap().push(req);
                match &response {
                    Some(r) => {
                        let _ = stream.write_all(r.as_bytes());
                        let _ = stream.flush();
                    }
                    // Hold the connection open, silent, well past the timeout.
                    None => std::thread::sleep(Duration::from_secs(10)),
                }
            }
        });
        (url, seen)
    }

    fn reply(status: &str, extra: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn header<'a>(req: &'a str, name: &str) -> Option<&'a str> {
        req.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }

    #[test]
    fn usage_agent_keeps_the_request_guarantees() {
        let agent = usage_agent();
        let config = agent.config();
        let timeouts = config.timeouts();
        assert_eq!(timeouts.connect, Some(Duration::from_secs(2)));
        assert_eq!(timeouts.global, Some(Duration::from_secs(4)));
        assert_eq!(config.max_redirects(), 0);
        assert!(config.proxy().is_none(), "no proxy from the environment");
        assert!(config.http_status_as_error());
        let ua = format!("mcc/{}", env!("CARGO_PKG_VERSION"));
        assert!(
            matches!(config.user_agent(), ureq::config::AutoHeaderValue::Provided(v) if **v == ua),
            "{:?}",
            config.user_agent()
        );
    }

    #[test]
    fn usage_request_sends_the_token_and_user_agent() {
        let body = r#"{"five_hour":{"utilization":42,"resets_at":null}}"#;
        let (url, seen) = serve(Some(reply("200 OK", "", body)));
        let u = request_usage(&usage_agent(), &url, "tok-123");
        assert_eq!(u.reason, None);
        assert_eq!(u.five_hour.unwrap().percent, 42.0);
        let reqs = seen.lock().unwrap().clone();
        assert_eq!(reqs.len(), 1);
        let req = &reqs[0];
        assert!(
            req.starts_with("GET /api/oauth/usage HTTP/1.1\r\n"),
            "{req}"
        );
        assert_eq!(header(req, "authorization"), Some("Bearer tok-123"));
        assert_eq!(header(req, "anthropic-beta"), Some(BETA));
        assert_eq!(header(req, "accept"), Some("application/json"));
        let ua = format!("mcc/{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(header(req, "user-agent"), Some(ua.as_str()));
    }

    #[test]
    fn usage_request_maps_http_statuses() {
        for (status, reason) in [
            ("401 Unauthorized", Reason::TokenExpired),
            ("403 Forbidden", Reason::Unauthorized),
            ("429 Too Many Requests", Reason::RateLimited),
            ("404 Not Found", Reason::HttpError),
            ("500 Internal Server Error", Reason::HttpError),
            ("204 No Content", Reason::HttpError),
        ] {
            let (url, _) = serve(Some(reply(status, "", r#"{"error":"x"}"#)));
            let u = request_usage(&usage_agent(), &url, "tok");
            assert_eq!(u.reason, Some(reason), "{status}");
        }
        let (url, _) = serve(Some(reply("200 OK", "", "not json")));
        let u = request_usage(&usage_agent(), &url, "tok");
        assert_eq!(u.reason, Some(Reason::ParseError));
    }

    #[test]
    fn usage_request_never_follows_a_redirect() {
        // The redirect target records any request that reaches it.
        let (elsewhere, elsewhere_seen) = serve(Some(reply("200 OK", "", "{}")));
        for status in [
            "301 Moved Permanently",
            "302 Found",
            "307 Temporary Redirect",
        ] {
            let location = format!("Location: {elsewhere}\r\n");
            let (url, seen) = serve(Some(reply(status, &location, "")));
            let u = request_usage(&usage_agent(), &url, "secret-token");
            assert_eq!(u.reason, Some(Reason::HttpError), "{status}");
            assert_eq!(seen.lock().unwrap().len(), 1, "{status}");
        }
        // Give a (wrongly) followed redirect time to land before checking.
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            elsewhere_seen.lock().unwrap().is_empty(),
            "a redirect was followed: {:?}",
            elsewhere_seen.lock().unwrap()
        );
    }

    #[test]
    fn usage_request_times_out_after_four_seconds() {
        let (url, seen) = serve(None);
        let start = std::time::Instant::now();
        let u = request_usage(&usage_agent(), &url, "tok");
        let took = start.elapsed();
        assert_eq!(u.reason, Some(Reason::Network));
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert!(
            took >= Duration::from_millis(3500) && took < Duration::from_secs(8),
            "{took:?}"
        );
    }

    #[test]
    fn usage_request_connection_refused_is_network() {
        // Bind then drop: nothing listens on the port any more.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}/api/oauth/usage");
        let u = request_usage(&usage_agent(), &url, "tok");
        assert_eq!(u.reason, Some(Reason::Network));
    }

    #[test]
    fn formats_time_left_and_percent() {
        let now = at("2026-10-10T12:00:00Z");
        let plus = |s: i64| now + chrono::Duration::seconds(s);
        assert_eq!(until(plus(-5), now), "now");
        assert_eq!(until(plus(30), now), "1m");
        assert_eq!(until(plus(35 * 60), now), "35m");
        assert_eq!(until(plus(2 * 3600 + 14 * 60), now), "2h 14m");
        assert_eq!(until(plus(3 * 86400 + 4 * 3600), now), "3d 4h");
        assert_eq!(until_short(plus(3 * 86400 + 4 * 3600), now), "3d");
        assert_eq!(until_short(plus(2 * 3600 + 14 * 60), now), "2h");
        assert_eq!(percent(41.6), "42%");
        assert!(
            regex::Regex::new(r"^[A-Z][a-z]{2} [A-Z][a-z]{2} \d{1,2} \d{2}:\d{2}$")
                .unwrap()
                .is_match(&local_time(now)),
            "{}",
            local_time(now)
        );
        assert_eq!(percent(0.0), "0%");
    }

    #[test]
    fn reads_the_statusline_cache() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("usage.json");
        let now = at("2026-10-10T12:00:00Z");
        let epoch = |t: &str| at(t).timestamp();
        std::fs::write(
            &path,
            format!(
                r#"{{"profile":"work","updated_at":"2026-10-10T11:48:00Z","five_hour":{{"used_percentage":42.4,"resets_at":{}}},"seven_day":{{"used_percentage":18,"resets_at":{}}}}}"#,
                epoch("2026-10-10T14:00:00Z"),
                epoch("2026-10-14T00:00:00Z")
            ),
        )
        .unwrap();
        let u = read_cached(&path, now);
        assert_eq!(u.status, Status::Ok);
        assert_eq!(u.source, Some(Source::Cache));
        assert_eq!(
            u.five_hour,
            Some(Window {
                percent: 42.4,
                resets_at: Some(at("2026-10-10T14:00:00Z"))
            })
        );
        assert_eq!(u.weekly.as_ref().unwrap().percent, 18.0);
        assert_eq!(u.age(now).as_deref(), Some("12m ago"));
        // The status line's own record: this machine's own numbers.
        assert_eq!(u.own_updated_at, None);
    }

    #[test]
    fn numbers_from_another_machine_keep_this_ones_own_time() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("usage.json");
        let now = at("2026-10-10T12:00:00Z");
        let window = r#"{"used_percentage":18,"resets_at":null}"#;
        for (own, expected) in [
            (
                r#""2026-10-10T10:00:00Z""#,
                Some(at("2026-10-10T10:00:00Z")),
            ),
            ("null", None),
        ] {
            std::fs::write(
                &path,
                format!(
                    r#"{{"profile":"work","updated_at":"2026-10-10T11:48:00Z","five_hour":null,"seven_day":{window},"own_updated_at":{own}}}"#
                ),
            )
            .unwrap();
            let u = read_cached(&path, now);
            assert_eq!(u.updated_at, Some(at("2026-10-10T11:48:00Z")));
            assert_eq!(u.own_updated_at, Some(expected));
        }
    }

    #[test]
    fn cached_windows_that_have_reset_are_obsolete() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("usage.json");
        let now = at("2026-10-10T12:00:00Z");
        // The 5-hour window reset an hour ago; the weekly one is current
        // (RFC 3339 times are read too).
        std::fs::write(
            &path,
            r#"{"updated_at":"2026-10-10T06:00:00Z","five_hour":{"used_percentage":99,"resets_at":"2026-10-10T11:00:00Z"},"seven_day":{"used_percentage":30,"resets_at":"2026-10-12T00:00:00Z"}}"#,
        )
        .unwrap();
        let u = read_cached(&path, now);
        assert_eq!(u.status, Status::Ok);
        assert_eq!(u.five_hour, None);
        assert_eq!(u.weekly.unwrap().percent, 30.0);
        // Both reset: nothing current is left.
        std::fs::write(
            &path,
            r#"{"updated_at":"2026-10-01T06:00:00Z","five_hour":{"used_percentage":99,"resets_at":"2026-10-01T11:00:00Z"},"seven_day":{"used_percentage":30,"resets_at":"2026-10-08T00:00:00Z"}}"#,
        )
        .unwrap();
        let u = read_cached(&path, now);
        assert_eq!(u.status, Status::Unavailable);
        assert_eq!(u.reason, Some(Reason::NoData));
        assert_eq!(u.source, Some(Source::Cache)); // No reset time: obsolete a full window after it was cached.
        std::fs::write(
            &path,
            r#"{"updated_at":"2026-10-10T06:00:00Z","five_hour":{"used_percentage":100,"resets_at":null},"seven_day":{"used_percentage":30,"resets_at":null}}"#,
        )
        .unwrap();
        let u = read_cached(&path, now);
        assert_eq!(u.five_hour, None);
        assert_eq!(u.weekly.unwrap().resets_at, None);
    }

    #[test]
    fn missing_or_broken_cache_is_no_data() {
        let d = tempfile::tempdir().unwrap();
        let now = at("2026-10-10T12:00:00Z");
        let path = d.path().join("usage.json");
        assert_eq!(read_cached(&path, now).reason, Some(Reason::NoData));
        for body in ["not json", "{}", r#"{"five_hour":{"resets_at":1}}"#] {
            std::fs::write(&path, body).unwrap();
            assert_eq!(
                read_cached(&path, now).reason,
                Some(Reason::NoData),
                "{body}"
            );
        }
    }

    #[test]
    fn live_usage_saved_to_the_cache_reads_back() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("usage.json");
        let now = at("2026-10-10T12:00:00Z");
        let live = Usage::ok(
            Some(Window {
                percent: 42.4,
                resets_at: Some(at("2026-10-10T14:14:00Z")),
            }),
            None,
        )
        .with_source(Source::Live);
        let record = cache_record("work", &live, now).unwrap();
        assert_eq!(record["profile"], "work");
        assert_eq!(record["updated_at"], "2026-10-10T12:00:00Z");
        assert_eq!(record["seven_day"], Value::Null);
        crate::commands::statusline::write_json(&path, &record).unwrap();

        let later = at("2026-10-10T12:10:00Z");
        let u = read_cached(&path, later);
        assert_eq!(u.status, Status::Ok);
        assert_eq!(u.source, Some(Source::Cache));
        assert_eq!(u.five_hour, live.five_hour);
        assert_eq!(u.weekly, None);
        assert_eq!(u.age(later).as_deref(), Some("10m ago"));

        // Nothing to save: unavailable, or OK without a window.
        let failed = Usage::unavailable(Reason::RateLimited).with_source(Source::Live);
        assert_eq!(cache_record("work", &failed, now), None);
        assert_eq!(cache_record("work", &Usage::ok(None, None), now), None);
    }

    #[test]
    fn weekly_pace_projects_the_rate_so_far_to_the_reset() {
        let now = at("2026-10-10T12:00:00Z");
        let pace = |percent: f64, secs_left: i64| {
            let w = Window {
                percent,
                resets_at: Some(now + chrono::Duration::seconds(secs_left)),
            };
            weekly_pace(&w, now)
        };
        let off = |unused| {
            Some(Pace {
                on_pace: false,
                unused_percent: unused,
            })
        };
        let on = Some(Pace {
            on_pace: true,
            unused_percent: 0,
        });
        // 2 days left, 5 gone: 38% in 5 days is 53.2% in 7, 46.8% unused.
        assert_eq!(pace(38.0, 2 * 86400), off(47));
        assert_eq!(pace(0.0, 2 * 86400), off(100));
        assert_eq!(pace(75.0, 2 * 86400), on);
        assert_eq!(pace(100.0, 2 * 86400), on);
        // Half the week gone: the allowance is reached at 50% used, not 49%.
        let half = 84 * 3600;
        assert_eq!(pace(50.0, half), on);
        assert_eq!(pace(49.0, half), off(2));
        // 49.8% would leave 0.4% unused: on pace, never "~0% unused".
        assert_eq!(pace(49.8, half), on);
        // 6 hours of the week gone is enough to tell; a second less is not.
        let week = 7 * 86400;
        assert_eq!(pace(1.0, week - 6 * 3600), off(72));
        assert_eq!(pace(1.0, week - 6 * 3600 + 1), None);
        // A reset no week ahead, or past.
        assert_eq!(pace(10.0, week + 1), None);
        assert_eq!(pace(10.0, 0), None);
        assert_eq!(pace(10.0, -60), None);
        assert_eq!(pace(f64::NAN, 2 * 86400), None);
        let no_reset = Window {
            percent: 38.0,
            resets_at: None,
        };
        assert_eq!(weekly_pace(&no_reset, now), None);
    }

    #[test]
    fn ages() {
        let now = at("2026-10-10T12:00:00Z");
        let ago = |s: i64| age(now - chrono::Duration::seconds(s), now);
        assert_eq!(ago(-30), "just now");
        assert_eq!(ago(59), "just now");
        assert_eq!(ago(12 * 60), "12m ago");
        assert_eq!(ago(3 * 3600 + 5), "3h ago");
        assert_eq!(ago(2 * 86400), "2d ago");
    }

    #[test]
    fn no_data_hint_names_the_profiles_without_cached_usage() {
        let none = Usage::unavailable(Reason::NoData);
        let off = Usage::unavailable(Reason::Disabled);
        assert_eq!(no_data_hint(&["a"], &[&off]), None);
        let hint = no_data_hint(&["a", "b", "c"], &[&none, &off, &none]).unwrap();
        assert!(
            hint.starts_with("no recent usage cached for `a`, `c`:"),
            "{hint}"
        );
        assert!(hint.contains("/usage"), "{hint}");
    }

    #[test]
    fn account_name_falls_back_when_user_is_unset() {
        assert_eq!(
            account_name(Some("someone".into())).as_deref(),
            Some("someone")
        );
        // A uid without a passwd entry (some containers) has no name to find.
        let Some(expected) = id_un() else { return };
        // Unset or empty USER: the password database (or `id -un`) names
        // the same login.
        assert_eq!(account_name(None).as_deref(), Some(expected.as_str()));
        assert_eq!(
            account_name(Some(String::new())).as_deref(),
            Some(expected.as_str())
        );
        assert_eq!(passwd_name().as_deref(), Some(expected.as_str()));
    }

    #[test]
    fn token_debug_is_redacted() {
        let t = AccessToken("sekrit-value".into());
        let shown = format!(
            "{t:?} {:?}",
            Credential::Valid(AccessToken("sekrit-value".into()))
        );
        assert!(!shown.contains("sekrit"), "{shown}");
        assert!(shown.contains("<redacted>"));
    }
}
