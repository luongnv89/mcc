//! `mcc add` — create the default profile, or a new aliased profile.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::{Map, Value};

use crate::claude::{self, Claude};
use crate::cli::AddArgs;
use crate::config::{Account, AuthKind, Config, Profile};
use crate::copy::{self, Rewriter};
use crate::env_detect::{EnvInfo, dir_on_path};
use crate::error::CliError;
use crate::paths::Paths;
use crate::txn::{self, Transaction};
use crate::{api_key, fsutil, metrics, plugins, shell, ui, validate};

/// Something created during `add`, undone in reverse order on failure.
enum Undo {
    Dir(PathBuf),
    Wrapper(PathBuf),
    RcBlock(PathBuf, String),
    Registry(String),
    /// The API key file written for the profile (with the one it replaced,
    /// put back).
    KeyFile(api_key::Written),
}

fn rollback(paths: &Paths, cfg: &mut Config, undo: &mut Transaction<Undo>) {
    undo.rollback(&txn::REMOVE, |u| match u {
        Undo::Dir(p) => (paths.display(&p), fsutil::remove_any(&p)),
        Undo::KeyFile(w) => (paths.display(&w.path), api_key::undo_write(&w)),
        Undo::Wrapper(p) => (paths.display(&p), fsutil::remove_any(&p)),
        Undo::RcBlock(rc, id) => (
            format!("alias block in {}", paths.display(&rc)),
            shell::remove_block(paths, &rc, &id).map(|_| ()),
        ),
        Undo::Registry(alias) => {
            cfg.profiles.remove(&alias);
            (
                format!("registry entry \"{alias}\""),
                cfg.save(&paths.config_file),
            )
        }
    });
}

pub fn run(paths: &Paths, cfg: &mut Config, args: &AddArgs) -> Result<()> {
    // B18 of #132: before anything checks, prints or logs the name, on the
    // way to the default profile too.
    if args.alias.as_deref().is_some_and(api_key::looks_like_key) {
        return Err(CliError::usage(api_key::KEY_ON_COMMAND_LINE)
            .hint("example: mcc add api --api-key-stdin < key.txt")
            .into());
    }
    let env = cfg.env.clone().expect("init runs before commands");
    if let Some(label) = &args.label {
        check_label(label).map_err(|m| {
            CliError::usage(m).hint("example: mcc add work --label \"Acme (work)\"")
        })?;
    }
    if let Some(color) = &args.color {
        ui::check_color(color)
            .map_err(|m| CliError::usage(m).hint("example: mcc add work --color blue"))?;
    }
    if let Some(email) = &args.email {
        check_email(email)
            .map_err(|m| CliError::usage(m).hint("example: mcc add work --email me@example.com"))?;
    }
    if let Some(cmd) = &args.api_key_helper {
        api_key::check_helper(cmd).map_err(|m| {
            CliError::usage(m).hint(
                "example: mcc add api --api-key-helper \"op read op://Private/anthropic/key\"",
            )
        })?;
    }
    let api_key = api_key_flag(args);
    if args.budget.is_some() && api_key.is_none() {
        return Err(CliError::usage("--budget is for API-key profiles")
            .hint("add it with --api-key-stdin, --api-key-prompt or --api-key-helper, e.g. `mcc add api --api-key-stdin --budget 50 < key.txt`")
            .into());
    }
    if !paths.default_dir.exists() {
        // B2 of #132: the default profile is never an API-key profile.
        if let Some(flag) = api_key.or(args.budget.map(|_| "--budget")) {
            return Err(CliError::usage(format!(
                "{flag} can't be used to create the default profile ({} does not exist yet)",
                paths.display(&paths.default_dir)
            ))
            .hint("create the default profile first (`mcc add` with no API-key flag), then add the API-key profile")
            .into());
        }
        return add_default(paths, cfg, &env, args);
    }
    add_profile(paths, cfg, &env, args)
}

/// The API-key flag given, if any (clap lets one through at most).
fn api_key_flag(args: &AddArgs) -> Option<&'static str> {
    if args.api_key_stdin {
        Some("--api-key-stdin")
    } else if args.api_key_prompt {
        Some("--api-key-prompt")
    } else if args.api_key_helper.is_some() {
        Some("--api-key-helper")
    } else {
        None
    }
}

/// How an API-key profile gets its key (#132).
enum KeySource {
    /// `--api-key-helper`: the user's command, set as `apiKeyHelper`.
    Helper(String),
    /// `--api-key-stdin` / `--api-key-prompt`: a key mcc stores.
    Managed(api_key::ApiKey),
}

/// The managed-key example the key prompts' hints show.
const ADD_EXAMPLE: &str = "mcc add api --api-key-stdin < key.txt";

/// The key source of an API-key `mcc add` (`None` for a Claude login),
/// with a managed key read now, before anything is created.
fn key_source(args: &AddArgs) -> Result<Option<KeySource>> {
    Ok(if let Some(cmd) = &args.api_key_helper {
        Some(KeySource::Helper(cmd.clone()))
    } else if args.api_key_stdin {
        Some(KeySource::Managed(api_key::read_stdin(ADD_EXAMPLE)?))
    } else if args.api_key_prompt {
        Some(KeySource::Managed(api_key::read_prompt(ADD_EXAMPLE)?))
    } else {
        None
    })
}

/// No `~/.claude` yet: create the default profile (`claude`), keeping the
/// login Claude Code already has there, else signing in.
fn add_default(paths: &Paths, cfg: &Config, env: &EnvInfo, args: &AddArgs) -> Result<()> {
    ui::header("Add the default Claude Code profile");
    ui::info(&format!(
        "{} does not exist yet, so mcc creates it and it becomes the default profile, started with `claude`.",
        paths.display(&paths.default_dir)
    ));
    if let Some(alias) = &args.alias {
        ui::warn(&format!(
            "alias \"{alias}\" is not used for the default profile — run `mcc add {alias}` afterwards to add a second account"
        ));
    }
    if args.label.is_some() {
        ui::warn("--label is not used for the default profile; it applies to profiles mcc adds");
    }
    if args.color.is_some() {
        ui::warn("--color is not used for the default profile; it applies to profiles mcc adds");
    }
    if ui::is_interactive()
        && !args.yes
        && !ui::confirm("Create the default profile now?", true, "")?
    {
        return Err(CliError::runtime("cancelled")
            .hint("nothing was created; run `mcc add` again when ready")
            .into());
    }

    let mut steps = ui::Steps::new(3);
    let step = steps.start(&format!("Create {}", paths.display(&paths.default_dir)));
    std::fs::create_dir_all(&paths.default_dir)?;
    fsutil::set_private_dir(&paths.default_dir)?;
    step.ok("");

    if args.no_login {
        steps.start("Log in").skip("--no-login");
        steps.start("Verify login").skip("--no-login");
        ui::result(true, "default profile created — run `claude` to log in");
        return Ok(());
    }

    let bin = claude::require_binary(env.claude_bin.as_deref())?;
    let c = Claude {
        bin: &bin,
        paths,
        config_dir: None,
    };
    // On macOS the login lives in the Keychain and ~/.claude.json outside
    // ~/.claude, so a missing ~/.claude does not mean signed out: never sign
    // in over a login that is there, or one mcc can't see.
    match c.stored_status()? {
        Some(status) if status.logged_in => {
            reuse_default_login(&mut steps, paths, cfg, args, &status);
            return Ok(());
        }
        Some(_) => {}
        None => {
            steps
                .start("Log in")
                .skip("could not tell whether Claude Code is signed in");
            steps.start("Verify login").warn("login state unknown");
            ui::warn(
                "mcc could not tell whether Claude Code is already signed in here (`claude auth status` printed no status), so it did not sign in: that could replace a login mcc can't see",
            );
            ui::hint("if it is not signed in, run `claude` to log in, or `mcc login default`");
            ui::result(true, "default profile created — run `claude` to log in");
            return Ok(());
        }
    }
    if let Some(account) = login_steps(
        &mut steps,
        &c,
        &login_options(args),
        "claude",
        &paths.default_json,
        None,
    )? {
        warn_if_duplicate(paths, cfg, None, &account, false);
    }
    ui::result(true, "default profile ready — start it with `claude`");
    Ok(())
}

/// Claude Code is already signed in at the default location (the Keychain
/// on macOS): that login becomes the default profile's as it is. Nothing
/// signs in or out, and the state file's account is left alone.
fn reuse_default_login(
    steps: &mut ui::Steps,
    paths: &Paths,
    cfg: &Config,
    args: &AddArgs,
    status: &claude::AuthStatus,
) {
    steps
        .start("Log in")
        .skip("already signed in — reusing the existing login");
    let step = steps.start("Verify login");
    let account = logged_in_account(status, &paths.default_json);
    let who = describe_login(&account, status);
    step.ok(&who);
    if status.is_console() {
        warn_console("claude");
    }
    if !onboarded(&paths.default_json)
        && let Err(e) = mark_onboarded(&paths.default_json, None)
    {
        ui::warn(&format!(
            "could not update {}: {e:#} — Claude Code may show its first-run setup once",
            paths.default_json.display()
        ));
    }
    warn_if_duplicate(paths, cfg, None, &account, false);
    let unused = match (args.email.is_some(), args.sso) {
        (true, true) => Some("--email and --sso were"),
        (true, false) => Some("--email was"),
        (false, true) => Some("--sso was"),
        (false, false) => None,
    };
    if let Some(unused) = unused {
        ui::warn(&format!(
            "{unused} not used: Claude Code is already signed in here as {who}"
        ));
        ui::hint(
            "to switch the default profile to another account on purpose, run `mcc default --new` (it takes --email and --sso)",
        );
    }
    ui::info(&format!(
        "reusing the login Claude Code already has ({who}) — no new sign-in needed"
    ));
    ui::result(true, "default profile ready — start it with `claude`");
}

/// Whether `state_json` already says Claude Code finished its first-run
/// setup, so it need not be rewritten.
fn onboarded(state_json: &Path) -> bool {
    copy::read_json(state_json)
        .ok()
        .flatten()
        .is_some_and(|v| v.get("hasCompletedOnboarding") == Some(&Value::Bool(true)))
}

/// How a verified login is shown: its email (and organization), else the
/// sign-in method.
fn describe_login(account: &Account, status: &claude::AuthStatus) -> String {
    match (&account.email, &account.organization) {
        (Some(e), Some(o)) => format!("{e} ({o})"),
        (Some(e), None) => e.clone(),
        _ => status.method.clone().unwrap_or_else(|| "logged in".into()),
    }
}

/// `--email` and `--sso`, for `claude auth login`. `--email` was checked in
/// `run`.
fn login_options(args: &AddArgs) -> claude::LoginOptions<'_> {
    claude::LoginOptions {
        email: args.email.as_deref().map(str::trim),
        sso: args.sso,
    }
}

/// An `--email` value: one address, nothing that could read as an option.
/// The value is not repeated in the message: emails are hidden by default
/// (see `mcc list`), and the user can see what they typed.
pub(crate) fn check_email(email: &str) -> std::result::Result<(), String> {
    let t = email.trim();
    if t.is_empty() {
        return Err("--email is empty".into());
    }
    if t.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("--email contains spaces or control characters".into());
    }
    match t.split_once('@') {
        Some((user, domain))
            if !user.is_empty()
                && !user.starts_with('-')
                && !domain.is_empty()
                && !domain.contains('@') =>
        {
            Ok(())
        }
        _ => Err("--email is not an email address".into()),
    }
}

/// Run login + verification steps. Returns the account logged in to, or
/// `None` when the login did not complete. `command` starts the profile (its
/// alias, or `claude`); `state_json` is the profile's `.claude.json`;
/// `theme_src` is a state file to take the UI theme from (the default
/// profile's, when cloning).
fn login_steps(
    steps: &mut ui::Steps,
    c: &Claude,
    opts: &claude::LoginOptions,
    command: &str,
    state_json: &Path,
    theme_src: Option<&Path>,
) -> Result<Option<Account>> {
    let step = steps.start("Log in (complete the sign-in in your browser)");
    let ok = c.login(opts)?;
    if ok {
        step.ok("");
    } else {
        step.fail("`claude auth login` did not finish");
        if opts.email.is_some() || opts.sso {
            ui::hint(
                "--email and --sso need a Claude Code version whose `claude auth login` accepts them — update Claude Code, or retry without them",
            );
        }
    }
    let step = steps.start("Verify login");
    let status = c.status().unwrap_or_default();
    if status.logged_in {
        let console = status.is_console();
        let account = logged_in_account(&status, state_json);
        step.ok(&describe_login(&account, &status));
        if console {
            warn_console(command);
        }
        if let Err(e) = mark_onboarded(state_json, theme_src) {
            ui::warn(&format!(
                "could not update {}: {e:#} — Claude Code may show its first-run setup once",
                state_json.display()
            ));
        }
        Ok(Some(account))
    } else {
        step.warn("not logged in");
        Ok(None)
    }
}

/// A Console sign-in (API usage billing) is allowed, but Claude Code keeps
/// it outside `CLAUDE_CONFIG_DIR`, so it isn't isolated per profile like a
/// Claude subscription login. Never fails.
pub(crate) fn warn_console(command: &str) {
    ui::warn(
        "this profile is signed in with an Anthropic Console account (API usage billing), not a Claude subscription — Claude Code stores a Console sign-in outside the profile's directory, so profiles don't keep it separate",
    );
    ui::hint(&format!(
        "to sign in with a Claude subscription instead, run `{command} auth login --claudeai`"
    ));
}

/// The account `claude auth status` reports, completed from the profile's
/// state file (`oauthAccount`: account and organization UUIDs) when that
/// describes the same login.
pub(crate) fn logged_in_account(status: &claude::AuthStatus, state_json: &Path) -> Account {
    let reported = Account {
        email: status.email.clone(),
        uuid: None,
        organization: status.org_name.clone(),
        organization_uuid: status.org_id.clone(),
        organization_type: None,
        recorded_at: None,
    };
    let state = metrics::account_info(state_json)
        .filter(|s| reported.email.is_none() || s.email.is_none() || reported.same_login(s))
        .unwrap_or_default();
    Account {
        recorded_at: Some(now()),
        ..reported.or(state)
    }
}

/// The other profiles' accounts: what each state file says now, else what
/// `mcc add` recorded. `alias` is the profile being added (`None` for the
/// default profile), which is left out.
pub(crate) fn other_accounts(
    paths: &Paths,
    cfg: &Config,
    alias: Option<&str>,
) -> Vec<(String, Account)> {
    let mut out = Vec::new();
    if alias.is_some()
        && let Some(a) = metrics::account_info(&paths.default_json)
    {
        out.push(("default".to_string(), a));
    }
    for (name, p) in &cfg.profiles {
        if Some(name.as_str()) == alias {
            continue;
        }
        let a = metrics::profile_account(p);
        if !a.is_anonymous() {
            out.push((name.clone(), a));
        }
    }
    out
}

/// Warn when another profile is already logged in to `account` in the same
/// organization: two such profiles share its usage limits, so it is usually
/// a mistake. The same login in another organization (a personal plan and a
/// work seat) has limits of its own: that only gets a note. Never fails.
/// `from_default`: the account is moving here from the default profile
/// (`mcc default --new --keep-as`), which is about to sign out of it, so
/// the default is left out.
fn warn_if_duplicate(
    paths: &Paths,
    cfg: &Config,
    alias: Option<&str>,
    account: &Account,
    from_default: bool,
) {
    let mut others = other_accounts(paths, cfg, alias);
    if from_default {
        others.retain(|(name, _)| name != "default");
    }
    let who = account.email.as_deref().unwrap_or("this account");
    let quote = |names: &[String]| -> String {
        names
            .iter()
            .map(|n| format!("\"{n}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let plural = |names: &[String]| if names.len() == 1 { "" } else { "s" };
    let elsewhere = other_org_profiles(&others, account);
    if !elsewhere.is_empty() {
        ui::info(&format!(
            "{who} is also logged in to profile{} {} under another organization — each organization has its own usage limits",
            plural(&elsewhere),
            quote(&elsewhere)
        ));
    }
    let names = duplicate_profiles(&others, account);
    if names.is_empty() {
        return;
    }
    ui::warn(&format!(
        "{who} is already logged in to profile{} {} — profiles on the same account share its usage limits",
        plural(&names),
        quote(&names)
    ));
    match alias {
        Some(alias) => ui::hint(&format!(
            "if this was a mistake, remove it with `mcc delete {alias}` and add it again with another account"
        )),
        None => ui::hint(
            "run `mcc default --new` to switch the default profile to another account, or `mcc default <profile>` to trade accounts with a profile",
        ),
    }
}

/// The names of the profiles in `others` logged in to `account` in the same
/// organization (or where that can't be told apart).
fn duplicate_profiles(others: &[(String, Account)], account: &Account) -> Vec<String> {
    others
        .iter()
        .filter(|(_, a)| a.same_seat(account))
        .map(|(n, _)| n.clone())
        .collect()
}

/// The names of the profiles in `others` logged in to `account` in another
/// organization.
fn other_org_profiles(others: &[(String, Account)], account: &Account) -> Vec<String> {
    others
        .iter()
        .filter(|(_, a)| a.same_login(account) && !a.same_seat(account))
        .map(|(n, _)| n.clone())
        .collect()
}

/// Longest label accepted, in characters.
const LABEL_MAX: usize = 64;

/// A label is 1–64 characters of printable text.
pub(crate) fn check_label(label: &str) -> std::result::Result<(), String> {
    let t = label.trim();
    if t.is_empty() {
        return Err("the label is empty".into());
    }
    if t.chars().count() > LABEL_MAX {
        return Err(format!("the label is longer than {LABEL_MAX} characters"));
    }
    if super::has_control(t) {
        return Err("the label contains control characters".into());
    }
    Ok(())
}

/// The profile's label: `--label`, else asked (interactive, without `-y`):
/// none, "personal", the account's organization, or one typed in.
fn resolve_label(args: &AddArgs, account: Option<&Account>) -> Result<Option<String>> {
    pick_label(args.label.as_deref(), args.yes, account)
}

/// A profile's label: `given` (`--label`), else asked (interactive, without
/// `-y`): none, "personal", the account's organization, or one typed in.
pub(crate) fn pick_label(
    given: Option<&str>,
    yes: bool,
    account: Option<&Account>,
) -> Result<Option<String>> {
    if let Some(l) = given {
        return Ok(Some(l.trim().to_string()));
    }
    if yes || !ui::is_interactive() {
        return Ok(None);
    }
    let org = account.and_then(|a| a.organization.as_deref());
    let mut items = vec!["No label".to_string(), "personal".to_string()];
    if let Some(o) = org {
        items.push(format!("{o} (the account's organization)"));
    }
    items.push("Something else…".to_string());
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    let choice = ui::select(
        "Label this account (shown in `mcc list`)?",
        &refs,
        0,
        "pass --label",
    )?;
    Ok(match (choice, org) {
        (0, _) => None,
        (1, _) => Some("personal".into()),
        (2, Some(o)) => Some(o.to_string()),
        _ => loop {
            let l = ui::input("Label", "pass --label")?;
            match check_label(&l) {
                Ok(()) => break Some(l),
                Err(m) => ui::warn(&m),
            }
        },
    })
}

/// `claude auth login` stores credentials but not `hasCompletedOnboarding`, so
/// without this the first interactive start shows the theme picker and the
/// login screen again even though the account is already logged in.
pub(crate) fn mark_onboarded(state_json: &Path, theme_src: Option<&Path>) -> Result<()> {
    let mut doc = copy::read_json(state_json)?.unwrap_or_else(|| Value::Object(Map::new()));
    let Some(obj) = doc.as_object_mut() else {
        return Ok(());
    };
    obj.insert("hasCompletedOnboarding".into(), Value::Bool(true));
    if !obj.contains_key("theme")
        && let Some(theme) = theme_src
            .and_then(|p| copy::read_json(p).ok().flatten())
            .and_then(|v| v.get("theme").cloned())
    {
        obj.insert("theme".into(), theme);
    }
    fsutil::write_atomic(state_json, serde_json::to_string_pretty(&doc)?.as_bytes())
}

fn add_profile(paths: &Paths, cfg: &mut Config, env: &EnvInfo, args: &AddArgs) -> Result<()> {
    let shell_path = (!env.shell_path.is_empty()).then_some(env.shell_path.as_str());
    let alias = resolve_alias(paths, cfg, args, shell_path)?;
    let clone = resolve_mode(args)?;
    // Checked before anything is created: each item can be linked and the
    // default has it.
    let mut link = match (clone, args.link.is_empty()) {
        (_, true) => Vec::new(),
        (true, false) => super::link::check_new_links(paths, &args.link)?,
        (false, false) => {
            return Err(CliError::usage(
                "--link needs --clone: a fresh profile copies nothing to link",
            )
            .hint(format!("example: mcc add {alias} --clone --link skills"))
            .into());
        }
    };
    // A clone shares the default's plugins unless asked for a copy (or
    // plugins are excluded from sync altogether).
    if args.copy_plugins && plugins::in_link(&link) {
        return Err(
            CliError::usage("--copy-plugins and --link plugins contradict each other")
                .hint(format!("example: mcc add {alias} --clone --copy-plugins"))
                .into(),
        );
    }
    if clone
        && !args.copy_plugins
        && !plugins::in_link(&link)
        && !cfg.sync.exclude.iter().any(|g| g == plugins::ITEM)
    {
        link.push(plugins::ITEM.into());
    }
    let key = key_source(args)?;
    let bin = if args.no_login || key.is_some() {
        claude::find_binary(env.claude_bin.as_deref())
    } else {
        Some(claude::require_binary(env.claude_bin.as_deref())?)
    };

    ui::header(&format!("Add Claude Code profile \"{alias}\""));
    let profile_dir = paths.profile_dir(&alias);
    let mut steps = ui::Steps::new(if key.is_some() { 9 } else { 8 });
    let mut undo: Transaction<Undo> = Transaction::new();
    let mut key_written: Option<api_key::Written> = None;

    let result = (|| -> Result<()> {
        let step = steps.start("Validate alias");
        let conflicts = validate::conflicts(&alias, paths, cfg, shell_path);
        if !conflicts.is_empty() {
            step.fail("name is taken");
            return Err(conflict_error(&alias, &conflicts));
        }
        step.ok(&format!("\"{alias}\" is available"));

        let step = steps.start(&format!("Create {}", paths.display(&profile_dir)));
        std::fs::create_dir_all(&profile_dir)?;
        undo.record(Undo::Dir(profile_dir.clone()));
        fsutil::set_private_dir(&profile_dir)?;
        step.ok("");

        let step = steps.start(if clone {
            "Copy setup from the default profile"
        } else {
            "Set up an empty profile"
        });
        if clone {
            // --yes never agrees to copy a shared secret: it is left out.
            let ask: &mut dyn super::sync::Ask = if args.yes {
                &mut super::sync::Unattended
            } else {
                &mut super::sync::Terminal
            };
            step.ok(&clone_setup(paths, cfg, &alias, &profile_dir, &link, ask)?);
            let symlinked: Vec<String> = link
                .iter()
                .filter(|l| *l != plugins::ITEM)
                .cloned()
                .collect();
            if !symlinked.is_empty() {
                ui::warn(&super::link::write_through_note(&alias, &symlinked));
            }
            if plugins::in_link(&link) {
                ui::warn(&plugins::shared_note(&alias));
            }
        } else {
            step.skip("fresh profile");
        }

        let step = steps.start(&format!(
            "Install launcher {}",
            paths.display(&paths.wrapper(&alias))
        ));
        let wrapper = shell::write_wrapper(
            paths,
            &alias,
            &profile_dir,
            claude::find_binary(env.claude_bin.as_deref()).as_deref(),
            plugins::in_link(&link)
                .then(|| plugins::shared_root(paths))
                .as_deref(),
            shell::Blocks {
                api_key: key.is_some(),
                ..shell::Blocks::for_profile(cfg, None)
            },
        )?;
        undo.record(Undo::Wrapper(wrapper.clone()));
        if dir_on_path(&paths.local_bin) {
            step.ok("");
        } else {
            step.warn(&format!(
                "{} is not on PATH — run `mcc init` to fix",
                paths.display(&paths.local_bin)
            ));
        }

        let step = steps.start("Add shell alias");
        let rc_file = match (env.shell, &env.rc_file) {
            (Some(sh), Some(rc)) => {
                shell::upsert_block(
                    paths,
                    rc,
                    &alias,
                    &shell::alias_block(paths, sh, &alias, &profile_dir, Some(&wrapper)),
                )?;
                undo.record(Undo::RcBlock(rc.clone(), alias.clone()));
                step.ok(&paths.display(rc));
                Some(rc.clone())
            }
            _ => {
                step.skip("unsupported shell — the launcher command still works");
                None
            }
        };

        if let Some(key) = &key {
            key_written = api_key_steps(&mut steps, &mut undo, paths, &alias, &profile_dir, key)?;
        }

        let step = steps.start("Register profile");
        cfg.profiles.insert(
            alias.clone(),
            Profile {
                dir: profile_dir.clone(),
                mode: if clone {
                    "clone".into()
                } else {
                    "fresh".into()
                },
                created_at: now(),
                wrapper: Some(wrapper),
                rc_file,
                last_sync: clone.then(now),
                share_sessions: false,
                share_note_acknowledged_at: None,
                share_group: None,
                share_cross_org_allowed_at: None,
                label: None,
                // Checked in `run`.
                color: args.color.as_deref().and_then(|c| ui::check_color(c).ok()),
                account: None,
                settings: None,
                link: link.clone(),
                auto_sync: None,
                auth: key.is_some().then_some(AuthKind::ApiKey),
                api_budget_usd: args.budget,
            },
        );
        undo.record(Undo::Registry(alias.clone()));
        cfg.save(&paths.config_file)?;
        step.ok(&paths.display(&paths.config_file));
        Ok(())
    })();

    if let Err(e) = result {
        rollback(paths, cfg, &mut undo);
        return Err(e);
    }

    let account = match (&bin, args.no_login) {
        // An API key needs no sign-in; Claude Code's first-run setup is
        // marked done, so the first start goes straight to the prompt.
        _ if key.is_some() => {
            if let Err(e) = mark_onboarded(
                &profile_dir.join(".claude.json"),
                clone.then_some(paths.default_json.as_path()),
            ) {
                ui::warn(&format!(
                    "could not update {}: {e:#} — Claude Code may show its first-run setup once",
                    paths.display(&profile_dir.join(".claude.json"))
                ));
            }
            None
        }
        (Some(bin), false) => {
            let c = Claude {
                bin,
                paths,
                config_dir: Some(&profile_dir),
            };
            let account = match login_steps(
                &mut steps,
                &c,
                &login_options(args),
                &alias,
                &profile_dir.join(".claude.json"),
                clone.then_some(paths.default_json.as_path()),
            ) {
                Ok(ok) => ok,
                Err(e) => {
                    rollback(paths, cfg, &mut undo);
                    return Err(CliError::runtime(format!(
                        "{e:#} — profile \"{alias}\" was removed"
                    ))
                    .hint(format!(
                        "check that {} is a working Claude Code binary (or set MCC_CLAUDE_BIN), then retry `mcc add {alias}`",
                        bin.display()
                    ))
                    .into());
                }
            };
            if account.is_none() {
                let keep = !ui::is_interactive()
                    || ui::confirm(
                        &format!(
                            "Login did not complete. Keep \"{alias}\" so you can log in later by running it?"
                        ),
                        true,
                        "",
                    )?;
                if !keep {
                    rollback(paths, cfg, &mut undo);
                    return Err(CliError::runtime(format!(
                        "login failed; profile \"{alias}\" was removed"
                    ))
                    .hint(format!("retry with `mcc add {alias}`"))
                    .into());
                }
            }
            account
        }
        _ => {
            steps.start("Log in").skip("--no-login");
            steps.start("Verify login").skip("--no-login");
            None
        }
    };
    // The profile is kept from here on: nothing below rolls it back.
    undo.commit();
    if let Some(w) = &key_written
        && let Err(e) = api_key::keep_write(w)
    {
        ui::warn(&format!("could not remove the replaced key file: {e:#}"));
    }
    let logged_in = account.is_some() || key.is_some();
    if let Some(a) = &account {
        warn_if_duplicate(paths, cfg, Some(&alias), a, args.from_default);
    }

    // The profile exists by now: a failed prompt or save only loses the label.
    let label = resolve_label(args, account.as_ref()).unwrap_or_else(|e| {
        ui::warn(&format!("no label set: {e:#}"));
        None
    });
    if (account.is_some() || label.is_some())
        && let Some(p) = cfg.profiles.get_mut(&alias)
    {
        p.account = account.or(p.account.take());
        p.label = label.or(p.label.take());
        if let Err(e) = cfg.save(&paths.config_file) {
            ui::warn(&format!(
                "could not record the account and label in {}: {e:#}",
                paths.display(&paths.config_file)
            ));
        }
    }

    summary(paths, cfg, &alias, clone, logged_in);
    // The profile exists by now: the statusline offer (#154) only warns.
    if let Err(e) = super::statusline::offer_after_add(paths, cfg, &alias, args.yes) {
        ui::warn(&format!(
            "mcc statusline: {e:#} — run `mcc statusline install --all-profiles` to retry"
        ));
    }
    Ok(())
}

/// The steps that give an API-key profile its key (#132), between the shell
/// alias and the registry: store a managed key ([`api_key::write_key_file`],
/// as late as possible), install the mcc statusline through the profile's
/// settings overlay so its spend is recorded (before `apiKeyHelper` is
/// written, so no settings backup holds it), then set `apiKeyHelper`.
/// Returns the key file written, if any.
fn api_key_steps(
    steps: &mut ui::Steps,
    undo: &mut Transaction<Undo>,
    paths: &Paths,
    alias: &str,
    profile_dir: &Path,
    key: &KeySource,
) -> Result<Option<api_key::Written>> {
    let step = steps.start("Store the API key");
    let (helper, written) = match key {
        KeySource::Helper(cmd) => {
            step.skip("--api-key-helper: Claude Code runs your command, mcc stores no key");
            (cmd.clone(), None)
        }
        KeySource::Managed(k) => {
            let path = api_key::managed_key_path(paths, profile_dir);
            let w = api_key::write_key_file(&path, k)?;
            undo.record(Undo::KeyFile(w.clone()));
            step.ok(&format!("{} (only you can read it)", paths.display(&path)));
            (api_key::managed_helper(&path), Some(w))
        }
    };

    let step = steps.start("Install the mcc statusline (records the estimated spend)");
    let state = paths.profile_state_dir(alias);
    if !state.exists() {
        undo.record(Undo::Dir(state));
    }
    super::statusline::install_in_overlay(paths, alias, profile_dir)?;
    step.ok(&format!(
        "in {} and its settings overlay {}",
        copy::SETTINGS_FILE,
        copy::OVERLAY_FILE
    ));

    let step = steps.start("Set apiKeyHelper");
    api_key::set_helper(profile_dir, &helper)?;
    step.ok("apiKeyHelper set");
    Ok(written)
}

fn now() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

/// Copy the default's setup into the new profile, linking the items in
/// `link` to the default's copy instead (see `mcc link`). A shared secret
/// in the default's settings is copied only once the user agrees at a
/// terminal, asked through `ask` (#129); without one, or with `--yes`, it
/// is left out, so `mcc sync ALIAS` offers it later.
fn clone_setup(
    paths: &Paths,
    cfg: &Config,
    alias: &str,
    profile_dir: &Path,
    link: &[String],
    ask: &mut dyn super::sync::Ask,
) -> Result<String> {
    let spec = copy::spec(None, &cfg.sync)?.without(link);
    // The same rewriter sync uses, so a clone and a sync write the same.
    let mut rw = Rewriter::for_profile(paths, cfg, profile_dir)?;
    if plugins::in_link(link) {
        rw = rw.sharing_plugins();
    }
    let (plan, consent) = super::sync::plan_asking(
        "the default",
        alias,
        &BTreeSet::new(),
        None,
        false,
        ask,
        &mut |approved| {
            copy::plan_with(
                &paths.default_dir,
                &paths.default_json,
                profile_dir,
                &spec,
                &rw,
                false,
                &copy::Base {
                    secrets: copy::Secrets::HeldExcept(approved),
                    ..copy::Base::default()
                },
            )
        },
    )?;
    super::sync::report_secrets(&consent, &format!("mcc sync {alias}"));
    for rel in &plan.unreadable {
        ui::warn(&format!(
            "{} is not a JSON object (or not valid JSON), so it is not copied: the keys tied to one account in it can't be told apart; fix it, then run `mcc sync`",
            paths.display(&paths.default_dir.join(rel))
        ));
    }
    copy::apply(
        &plan,
        &paths.default_dir,
        profile_dir,
        &rw,
        ui::is_interactive() && !ui::settings().quiet,
    )?;
    // What was copied, so `mcc sync` can later tell the default's changes
    // from edits made in the profile.
    let mut record = plan.manifest(None);
    record.declined_secrets.extend(consent.declined);
    crate::manifest::keep_pairs(&mut record, profile_dir);
    record.save(profile_dir)?;
    super::link::link_new_profile(paths, profile_dir, link)?;
    let groups: Vec<String> = plan
        .by_group()
        .iter()
        .map(|(g, a, ..)| format!("{g} {a}"))
        .collect();
    let mcp = plan.mcp.as_ref().map_or(0, |m| m.added.len());
    let symlinked: Vec<&str> = link
        .iter()
        .map(String::as_str)
        .filter(|l| *l != plugins::ITEM)
        .collect();
    let mut linked = String::new();
    if !symlinked.is_empty() {
        linked.push_str(&format!("; linked: {}", symlinked.join(", ")));
    }
    if plugins::in_link(link) {
        linked.push_str("; plugins shared with the default");
    }
    Ok(format!(
        "{} items ({}), {mcp} MCP servers{linked}; no credentials copied",
        plan.count(copy::Action::Add),
        if groups.is_empty() {
            "nothing to copy".into()
        } else {
            groups.join(", ")
        }
    ))
}

fn resolve_alias(
    paths: &Paths,
    cfg: &Config,
    args: &AddArgs,
    shell_path: Option<&str>,
) -> Result<String> {
    if let Some(a) = &args.alias {
        validate::check_syntax(a).map_err(|m| CliError::usage(m).hint("example: mcc add work"))?;
        return Ok(a.clone());
    }
    ui::require_interactive("an alias", "pass it as an argument: mcc add <alias>")?;
    ui::info(&format!(
        "{} exists, so this will be an additional profile with its own command.",
        paths.display(&paths.default_dir)
    ));
    loop {
        let a = ui::input("Alias for the new profile (this becomes its command)", "")?;
        if api_key::looks_like_key(&a) {
            ui::warn(&format!(
                "{}: the alias is the profile's command name",
                api_key::KEY_ON_COMMAND_LINE
            ));
            continue;
        }
        if let Err(m) = validate::check_syntax(&a) {
            ui::warn(&m);
            continue;
        }
        let conflicts = validate::conflicts(&a, paths, cfg, shell_path);
        if conflicts.is_empty() {
            return Ok(a);
        }
        for c in conflicts {
            ui::warn(&c.reason);
        }
    }
}

fn resolve_mode(args: &AddArgs) -> Result<bool> {
    if args.clone || args.fresh {
        return Ok(args.clone);
    }
    if args.yes {
        return Ok(true);
    }
    let choice = ui::select(
        "How should the new profile start?",
        &[
            "Clone the default's setup — settings, CLAUDE.md, skills, agents, commands, hooks, plugins, MCP servers (never credentials)",
            "Fresh — an empty profile",
        ],
        0,
        "pass --clone or --fresh",
    )?;
    Ok(choice == 0)
}

fn conflict_error(alias: &str, conflicts: &[validate::Conflict]) -> anyhow::Error {
    let reasons: Vec<&str> = conflicts.iter().map(|c| c.reason.as_str()).collect();
    CliError::usage(format!(
        "alias \"{alias}\" can't be used: {}",
        reasons.join("; ")
    ))
    .hint("choose another alias, e.g. `mcc add work2`")
    .into()
}

fn summary(paths: &Paths, cfg: &Config, alias: &str, clone: bool, logged_in: bool) {
    let p = &cfg.profiles[alias];
    let api = p.auth == Some(AuthKind::ApiKey);
    ui::result(
        true,
        &if api {
            format!("API-key profile \"{alias}\" is ready — start it with `{alias}`")
        } else if logged_in {
            format!("profile \"{alias}\" is ready — start it with `{alias}`")
        } else {
            format!("profile \"{alias}\" created — run `{alias}` to log in and start")
        },
    );
    ui::kv("Command", alias);
    if let Some(a) = &p.account {
        match (&a.email, &a.organization) {
            (Some(e), Some(o)) => ui::kv("Account", &format!("{e} ({o})")),
            (Some(e), None) => ui::kv("Account", e),
            _ => {}
        }
    }
    if api {
        ui::kv(
            "Auth",
            &match api_key::managed_key_of(paths, &p.dir) {
                Some(key) => format!("API key, in {}", paths.display(&key)),
                None => "API key, from your apiKeyHelper command".into(),
            },
        );
        if let Some(b) = p.api_budget_usd {
            ui::kv("Budget", &format!("${b:.2} a month"));
        }
    }
    if let Some(l) = &p.label {
        ui::kv("Label", l);
    }
    if let Some(c) = &p.color {
        ui::kv("Color", &ui::paint_stderr(c, Some(c)));
    }
    ui::kv("Directory", &paths.display(&p.dir));
    ui::kv(
        "Setup",
        if clone {
            "cloned from default (sync later with `mcc sync`)"
        } else {
            "fresh"
        },
    );
    if let Some(w) = &p.wrapper {
        ui::kv("Launcher", &paths.display(w));
    }
    if let Some(rc) = &p.rc_file {
        ui::kv("Shell alias", &paths.display(rc));
        if !dir_on_path(&paths.local_bin) {
            ui::hint(&format!(
                "open a new terminal or run `source {}` to use `{alias}`",
                paths.display(rc)
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`super::super::sync::Ask`] with scripted answers, recording every
    /// prompt; asking past the script fails the test.
    struct Scripted(Vec<bool>, Vec<String>);

    impl super::super::sync::Ask for Scripted {
        fn interactive(&self) -> bool {
            true
        }

        fn confirm(&mut self, prompt: &str) -> Result<bool> {
            self.1.push(prompt.to_string());
            assert!(!self.0.is_empty(), "asked once too often: {prompt}");
            Ok(self.0.remove(0))
        }
    }

    /// AC3 of #129: a clone copies a shared secret of the default only
    /// once agreed to (asked without its value); a declined one is left
    /// out and recorded, so `mcc sync` doesn't ask again; with `--yes`
    /// nothing is asked and nothing is copied. Basic keys always are.
    #[test]
    fn a_clone_copies_shared_secrets_only_once_agreed_to() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path().to_path_buf());
        std::fs::create_dir_all(&paths.default_dir).unwrap();
        std::fs::write(
            paths.default_dir.join(copy::SETTINGS_FILE),
            serde_json::json!({"model": "opus", "env": {"TAVILY_API_KEY": "tvly-x", "SERP_TOKEN": "tok-y"}})
                .to_string(),
        )
        .unwrap();
        let cfg = Config::default();
        let settings = |dir: &Path| -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(dir.join(copy::SETTINGS_FILE)).unwrap()).unwrap()
        };
        // Keys in the default's order: env.TAVILY_API_KEY, then env.SERP_TOKEN.
        let dir = paths.profile_dir("work");
        std::fs::create_dir_all(&dir).unwrap();
        let mut ask = Scripted(vec![true, false], Vec::new());
        clone_setup(&paths, &cfg, "work", &dir, &[], &mut ask).unwrap();
        assert_eq!(ask.1.len(), 2, "{:?}", ask.1);
        assert!(
            ask.1[0].starts_with("Sync env.TAVILY_API_KEY "),
            "{:?}",
            ask.1
        );
        for p in &ask.1 {
            assert!(
                p.contains("(shared secret) from the default to \"work\""),
                "{p}"
            );
            assert!(!p.contains("tvly-x") && !p.contains("tok-y"), "{p}");
        }
        let s = settings(&dir);
        assert_eq!(s["model"], "opus");
        assert_eq!(s["env"]["TAVILY_API_KEY"], "tvly-x");
        assert!(s["env"].get("SERP_TOKEN").is_none(), "{s}");
        let m = crate::manifest::load(&dir).manifest().cloned().unwrap();
        assert_eq!(
            m.declined_secrets["env.SERP_TOKEN"],
            crate::settings_sync::declined_from_default(Some(&serde_json::json!("tok-y")))
        );
        // --yes: never asked, nothing copied.
        let dir = paths.profile_dir("lab");
        std::fs::create_dir_all(&dir).unwrap();
        clone_setup(
            &paths,
            &cfg,
            "lab",
            &dir,
            &[],
            &mut super::super::sync::Unattended,
        )
        .unwrap();
        let s = settings(&dir);
        assert_eq!(s["model"], "opus");
        assert!(s["env"].get("TAVILY_API_KEY").is_none(), "{s}");
        assert!(s["env"].get("SERP_TOKEN").is_none(), "{s}");
    }

    #[test]
    fn email_check() {
        for ok in ["a@b.c", " a@b.c ", "first.last+tag@corp.example"] {
            assert!(check_email(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", "  ", "ab.c", "a b@c.d", "a@b\nc", "-a@b.c", "@b.c", "a@", "a@b@c",
        ] {
            assert!(check_email(bad).is_err(), "{bad:?}");
        }
        // The message never repeats the address.
        assert!(!check_email("secret@").unwrap_err().contains("secret"));
    }
}
