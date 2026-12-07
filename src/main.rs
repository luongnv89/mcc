mod api_key;
mod claude;
mod cli;
mod commands;
mod config;
mod copy;
mod cost;
mod devin;
mod env_detect;
mod error;
mod fsutil;
mod log;
mod machines;
mod manifest;
mod metrics;
mod paths;
mod pick;
mod plugins;
mod refresh;
mod remote_tool;
mod settings_sync;
mod shell;
mod txn;
mod ui;
mod usage;
mod usage_export;
mod validate;

use std::process::ExitCode;
use std::sync::atomic::Ordering;

use clap::{ColorChoice, CommandFactory, FromArgMatches};

use crate::cli::{Cli, Command};

fn main() -> ExitCode {
    let cli = parse_args();
    ui::init(cli.global.verbose, cli.global.quiet, cli.global.no_color);
    install_ctrlc_handler();

    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let (code, hint) = error::classify(&err);
            if code == error::EXIT_INTERRUPTED {
                ui::error("interrupted", None);
            } else {
                let mut msg = err.to_string();
                for cause in err.chain().skip(1) {
                    msg.push_str(&format!(": {cause}"));
                }
                let hint = hint.unwrap_or_else(fallback_hint);
                ui::error(&msg, Some(&hint));
            }
            ExitCode::from(code as u8)
        }
    }
}

/// Parse argv, turning off clap's own colors (help, usage errors) when
/// `--no-color` or `NO_COLOR` is set. The flag has to be spotted before
/// parsing because clap renders its output while it parses.
///
/// Without a command (bare `mcc`, or only global flags), mcc shows the
/// status view once it is set up. Before that, clap behaves as it always
/// did: bare `mcc` prints the help on stderr and exits 2, and global flags
/// alone are a usage error.
fn parse_args() -> Cli {
    let no_color = std::env::args_os().skip(1).any(|a| a == "--no-color")
        || std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
    let mut cmd = Cli::command();
    if no_color {
        cmd = cmd.color(ColorChoice::Never);
    }
    // Only argv without a word in it can lack a command; checking the
    // config just then keeps every other command (the statusline shim runs
    // on each refresh) from reading it here.
    let flags_only = std::env::args_os()
        .skip(1)
        .all(|a| a.to_string_lossy().starts_with('-'));
    if flags_only && set_up() {
        cmd = cmd.arg_required_else_help(false);
    } else {
        cmd = cmd.subcommand_required(true);
    }
    let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let matches = cmd
        .try_get_matches_from_mut(&argv)
        .unwrap_or_else(|e| exit_with(e, &argv));
    Cli::from_arg_matches(&matches).unwrap_or_else(|e| exit_with(e.format(&mut cmd), &argv))
}

/// Exit on a clap error (or `--help`, `--version`) exactly as clap does,
/// except that when an argument holds something shaped like an API key
/// (`sk-ant-`, #132), clap's message, which may quote it, is printed with
/// every such value replaced by `[redacted]`, plain, then mcc exits 2.
fn exit_with(e: clap::Error, argv: &[std::ffi::OsString]) -> ! {
    let keys: Vec<String> = argv
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .filter(|a| api_key::looks_like_key(a))
        .collect();
    if keys.is_empty() {
        e.exit()
    }
    eprint!("{}", redact_keys(&e.render().to_string(), &keys));
    std::process::exit(2)
}

/// `text` with each argument in `keys` (whole, and the value of a
/// `--flag=value`) and anything else starting `sk-ant-` replaced by
/// `[redacted]`.
fn redact_keys(text: &str, keys: &[String]) -> String {
    let mut out = text.to_string();
    for k in keys {
        out = out.replace(k.as_str(), "[redacted]");
        if let Some((_, value)) = k.split_once('=')
            && api_key::looks_like_key(value)
        {
            out = out.replace(value, "[redacted]");
        }
    }
    let shaped = regex::Regex::new(r"sk-ant-[^\s'\x22`]*").expect("a valid pattern");
    shaped.replace_all(&out, "[redacted]").into_owned()
}

/// Whether mcc is set up: `~/.mcc/config.toml` loads and has its `[env]`
/// (written by `mcc init`, or the first-run setup of any other command).
/// Read-only; any error counts as not set up.
fn set_up() -> bool {
    paths::Paths::from_env()
        .and_then(|p| config::Config::load(&p.config_file))
        .is_ok_and(|c| c.env.is_some())
}

/// Warn about each key of config.toml mcc doesn't know (a misspelled
/// section is otherwise ignored without a word). On stderr, so `--json`
/// output stays clean.
fn warn_unknown_keys(paths: &paths::Paths, cfg: &config::Config) {
    for warning in cfg.unknown_key_warnings(&paths.display(&paths.config_file)) {
        ui::warn(&warning);
    }
}

/// Hint for failures that carry no specific one (I/O errors, failed spawns).
fn fallback_hint() -> String {
    let log = paths::Paths::from_env()
        .map(|p| p.display(&p.log_file))
        .unwrap_or_else(|_| "~/.mcc/logs/mcc.log".into());
    format!("re-run with --verbose for more detail; the full log is in {log}")
}

fn run(cli: Cli) -> anyhow::Result<()> {
    let Some(command) = cli.command else {
        // Bare `mcc` once set up (`parse_args` lets nothing else through):
        // read-only, like `mcc doctor` but without even a log line — no
        // lock, no first-run setup, no live usage lookup, nothing written.
        let paths = paths::Paths::from_env()?;
        let cfg = config::Config::load(&paths.config_file)?;
        warn_unknown_keys(&paths, &cfg);
        return commands::status::run(&paths, &cfg);
    };
    if let Command::Here = &command {
        // Read-only, even before setup, like bare `mcc`: no log line, no
        // lock, no first-run setup, no live usage disclosure, no retiring
        // an older mcc's pointer — nothing written.
        let paths = paths::Paths::from_env()?;
        let cfg = config::Config::load(&paths.config_file)?;
        warn_unknown_keys(&paths, &cfg);
        return commands::here::run(&paths, &cfg);
    }
    if let Command::Completions(args) = &command {
        // Log only into an existing ~/.mcc/logs: completions never create
        // state, and any logging failure stays silent.
        if let Ok(paths) = paths::Paths::from_env() {
            log::init_if_present(paths.log_file);
            log_invocation();
        }
        return commands::completions::run(args);
    }
    if let Command::Statusline(args) = &command
        && args.action.is_none()
    {
        // The shim runs on every status-line refresh: no logging, no config
        // lock, no first-run setup, and it never writes config.toml.
        return commands::statusline::render(&paths::Paths::from_env()?, args.prefix);
    }
    if let Command::LaunchBanner(args) = &command {
        // Run by a launcher on every start: no logging, no lock, no
        // first-run setup, nothing written, and never an error.
        commands::banner::run(&args.alias);
        return Ok(());
    }
    if let Command::LaunchSync(args) = &command {
        // Run by a launcher on every start: no first-run setup, no waiting
        // for the lock (only tried, per profile), logging only into an
        // existing ~/.mcc/logs, nothing on stdout but the TTY summary, and
        // never an error.
        commands::launch_sync::run(&args.alias);
        return Ok(());
    }
    if let Command::RemoteTool(args) = &command {
        // Started by Claude Code for `mcc remote`: no config, no lock, no
        // first-run setup, and logging (only its flags) only into an
        // existing ~/.mcc/logs. Its stdout is the MCP channel.
        if let Ok(paths) = paths::Paths::from_env() {
            log::init_if_present(paths.log_file);
            log_invocation();
        }
        return remote_tool::run(args);
    }
    let paths = paths::Paths::from_env()?;
    if let Command::Doctor(args) = &command {
        // Read-only, even on first use: no lock, no first-run setup, and
        // logging only into an existing ~/.mcc/logs. Only an answer to the
        // one-time statusline offer at a terminal takes the lock (#154).
        log::init_if_present(paths.log_file.clone());
        log_invocation();
        let cfg = config::Config::load(&paths.config_file)?;
        warn_unknown_keys(&paths, &cfg);
        return commands::doctor::run(&paths, &cfg, args);
    }
    log::init(paths.log_file.clone());
    log_invocation();

    if let Command::Config(args) = &command {
        // No first-run setup, and the config isn't loaded here: `mcc config
        // edit` must be able to fix a file that doesn't parse, and `get` and
        // `path` only read. `set` holds the lock for its whole run; `edit`
        // takes it only to save (see commands/config.rs).
        let _lock = if writes_config(&command) {
            Some(config::lock(&paths)?)
        } else {
            None
        };
        return commands::config::run(&paths, args);
    }

    let explicit_init = matches!(command, Command::Init(_));
    // `<alias> --mcc-share`, `mcc run` and `mcc env` (direnv) run on every
    // launch, and `mcc exec` and `mcc remote` must not hold the lock their
    // commands may need: keep them free of setup.
    let launch = matches!(&command, Command::Share(a) if a.from_launch)
        || matches!(
            command,
            Command::Run(_)
                | Command::Env(_)
                | Command::Exec(_)
                | Command::Devin(_)
                | Command::Remote(_)
        );
    // Held from before the config is loaded until mcc exits, so concurrent
    // runs never lose each other's changes.
    let mut lock = if writes_config(&command) {
        Some(config::lock(&paths)?)
    } else {
        None
    };
    let mut cfg = config::Config::load(&paths.config_file)?;
    // Not for the launch commands, which run on every start.
    if !launch {
        warn_unknown_keys(&paths, &cfg);
    }
    if cfg.env.is_none() && !explicit_init && !launch {
        if lock.is_none() {
            lock = Some(config::lock(&paths)?);
            // Another command may have finished the first run meanwhile.
            cfg = config::Config::load(&paths.config_file)?;
        }
        if cfg.env.is_none() {
            ui::info(
                "First run — detecting your environment (re-run anytime with `mcc init --force`)",
            );
            commands::init::detect_and_save(&paths, &mut cfg, None)?;
        }
    }
    if needs_live_disclosure(&command, &cfg)
        || needs_devin_disclosure(&command, &cfg, &paths)
        || needs_machines_disclosure(&command, &cfg)
    {
        // Recording the acknowledgement writes config.toml, so it takes the
        // lock like any other write (only for this, when the command doesn't
        // hold it already) and re-reads the config under it.
        let _ack_lock = match lock {
            Some(_) => None,
            None => {
                let l = config::lock(&paths)?;
                cfg = config::Config::load(&paths.config_file)?;
                Some(l)
            }
        };
        let now = || chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut shown = false;
        if needs_live_disclosure(&command, &cfg) {
            eprintln!("{}", usage::LIVE_DISCLOSURE);
            cfg.usage.live_disclosed_at = Some(now());
            log::write("INFO", "live usage lookup disclosure shown");
            shown = true;
        }
        if needs_devin_disclosure(&command, &cfg, &paths) {
            eprintln!("{}", usage::DEVIN_LIVE_DISCLOSURE);
            cfg.usage.devin_disclosed_at = Some(now());
            log::write("INFO", "Devin live usage lookup disclosure shown");
            shown = true;
        }
        if needs_machines_disclosure(&command, &cfg) {
            eprintln!("{}", commands::usage::MACHINES_DISCLOSURE);
            cfg.usage.machines_disclosed_at = Some(now());
            log::write("INFO", "other machines disclosure shown");
            shown = true;
        }
        if shown {
            cfg.save(&paths.config_file)?;
        }
    }
    if cfg.default_profile.is_some() && !matches!(command, Command::Default(_)) {
        // An older mcc's `mcc default PROFILE` pointer: retired once, under
        // the lock (taken for this alone when the command doesn't hold it),
        // so plain `claude` and `mcc run` never disagree. `mcc default`
        // retires it itself; a failure here only warns.
        let _retire_lock = match lock {
            Some(_) => None,
            None => {
                let l = config::lock(&paths)?;
                cfg = config::Config::load(&paths.config_file)?;
                Some(l)
            }
        };
        if let Err(e) = commands::default::retire_pointer(&paths, &mut cfg) {
            ui::warn(&format!(
                "could not remove the default-profile pointer of an older mcc: {e:#} — run `mcc default` to retry"
            ));
        }
    }
    let _lock = lock;
    // Exports no profile should have (#152): a profile deleted while one
    // of its sessions still wrote, or an API-key one. Never in the shim
    // (hot path), and only with a config that is set up.
    if cfg.env.is_some() && !matches!(command, Command::Statusline(_)) {
        usage_export::prune(&paths, &cfg);
    }

    match command {
        Command::Init(args) => commands::init::run(&paths, &mut cfg, &args),
        Command::Add(args) => commands::add::run(&paths, &mut cfg, &args),
        Command::List(args) => commands::list::run(&paths, &cfg, &args),
        Command::Usage(args) => match args.watch {
            Some(secs) => commands::usage::watch(&paths, &cfg, &args, secs),
            None => commands::usage::run(&paths, &cfg, &args),
        },
        Command::Login(args) => commands::login::run(&paths, &cfg, &args),
        Command::Delete(args) => commands::delete::run(&paths, &mut cfg, &args),
        Command::Sync(args) => commands::sync::run(&paths, &mut cfg, &args),
        Command::Diff(args) => commands::diff::run(&paths, &cfg, &args),
        Command::Rename(args) => commands::rename::run(&paths, &mut cfg, &args),
        Command::Default(args) => commands::default::run(&paths, &mut cfg, &args),
        Command::Share(args) => commands::share::run(&paths, &mut cfg, &args),
        Command::Link(args) => commands::link::run(&paths, &mut cfg, &args),
        Command::Project(args) => commands::project::run(&paths, &mut cfg, &args),
        Command::Run(args) => commands::run::run(&paths, &cfg, &args),
        Command::Env(args) => commands::env::run(&paths, &cfg, &args),
        Command::Exec(args) => commands::exec::run(&paths, &cfg, &args),
        Command::Key(args) => commands::key::run(&paths, &cfg, &args),
        Command::Remote(args) => commands::remote::run(&paths, &cfg, &args),
        Command::Devin(args) => commands::devin::run(&paths, &args),
        Command::RefreshLaunchers(args) => commands::refresh_launchers::run(&paths, &cfg, &args),
        Command::Statusline(args) => commands::statusline::run(&paths, &mut cfg, &args),
        Command::Completions(_)
        | Command::Config(_)
        | Command::Doctor(_)
        | Command::Here
        | Command::LaunchBanner(_)
        | Command::LaunchSync(_)
        | Command::RemoteTool(_) => {
            unreachable!("handled above")
        }
    }
}

/// Whether this command is about to look usage up live for the first time:
/// `[usage] live = true` without `live_disclosed_at`, and the command reads
/// usage (`mcc list` without `--no-usage`, `mcc usage`, `mcc run` without
/// `--profile`) with `MCC_NO_USAGE` unset.
fn needs_live_disclosure(command: &Command, cfg: &config::Config) -> bool {
    let reads_usage = match command {
        Command::List(args) => !args.no_usage,
        // Another machine reading this one: the cache, unless it asked for
        // --all, which has its note (printed there, not here).
        Command::Usage(args) if args.machine_protocol => false,
        // `mcc usage devin` looks up Devin alone (its own note).
        Command::Usage(args) => {
            args.profile.as_deref() != Some(devin::NAME) || cfg.profiles.contains_key(devin::NAME)
        }
        Command::Run(args) => args.profile.is_none(),
        // Reads the login's timestamps, never usage.
        Command::Login(_) => false,
        _ => false,
    };
    reads_usage
        && cfg.usage.live
        && cfg.usage.live_disclosed_at.is_none()
        && !usage::disabled_by_env()
}

/// Whether this command is about to look Devin's usage up live for the first
/// time (#124): `[usage] live = true` without `devin_disclosed_at`, Devin set
/// up here (its CLI's login file exists), and the command shows Devin's
/// usage (`mcc list` without `--no-usage`, `mcc usage` for every profile or
/// for `devin`) with `MCC_NO_USAGE` unset.
fn needs_devin_disclosure(command: &Command, cfg: &config::Config, paths: &paths::Paths) -> bool {
    let reads_devin = match command {
        Command::List(args) => !args.no_usage,
        Command::Usage(args) if args.machine_protocol => false,
        Command::Usage(args) => match args.profile.as_deref() {
            None => true,
            Some(name) => name == devin::NAME && !cfg.profiles.contains_key(name),
        },
        _ => false,
    };
    reads_devin
        && cfg.usage.live
        && cfg.usage.devin_disclosed_at.is_none()
        && !usage::disabled_by_env()
        && devin::detected(paths)
}

/// Whether this command is about to read the other machines set up under
/// `[machines]` for the first time (#130): `mcc usage` as it reads them,
/// without `machines_disclosed_at`.
fn needs_machines_disclosure(command: &Command, cfg: &config::Config) -> bool {
    matches!(command, Command::Usage(args) if commands::usage::fans_out(cfg, args))
        && cfg.usage.machines_disclosed_at.is_none()
}

/// Commands that may write ~/.mcc/config.toml, and so take its lock.
fn writes_config(command: &Command) -> bool {
    match command {
        Command::Init(_)
        | Command::Add(_)
        | Command::Delete(_)
        | Command::Sync(_)
        | Command::Rename(_)
        | Command::Share(_)
        | Command::Link(_) => true,
        // Writes only the profile's key file, never config.toml, but under
        // the lock so it never races `mcc add`, `delete` or `rename` of
        // the same profile.
        Command::Key(_) => true,
        Command::Project(args) => !matches!(args.action, cli::ProjectAction::List { .. }),
        // Switching signs profiles in and records them; even showing may
        // retire an older mcc's pointer.
        Command::Default(_) => true,
        // install/uninstall edit settings.json files and mcc's state, one
        // run at a time; the bare shim is routed before the lock is taken.
        Command::Statusline(args) => args.action.is_some(),
        // `set` writes under the lock; `get` and `path` only read. `edit`
        // takes the lock itself, only to save: holding it while the editor
        // is open would block every other mcc command until it closes.
        Command::Config(args) => matches!(args.action, cli::ConfigAction::Set { .. }),
        // These read the config; the one time one of them records the live
        // usage disclosure, it takes the lock for that write alone.
        Command::List(_)
        | Command::Diff(_)
        | Command::Usage(_)
        | Command::Run(_)
        | Command::RefreshLaunchers(_)
        | Command::Completions(_) => false,
        // Read-only, and never locked: it reports, it doesn't fix.
        Command::Doctor(_) => false,
        // Read-only, routed before the lock is taken.
        Command::Here => false,
        // Claude Code writes the new login; mcc writes nothing, and holding
        // the lock while the browser sign-in is open would block every
        // other mcc command.
        Command::Login(_) => false,
        // Runs on every launch: reads the config, never writes it.
        Command::LaunchBanner(_) => false,
        // Runs on every launch, and never waits: it only tries the lock,
        // per profile, and skips a profile while another command holds it.
        Command::LaunchSync(_) => false,
        // Never locked: `mcc exec` runs commands that may run mcc commands
        // which take the lock themselves.
        Command::Env(_) | Command::Exec(_) => false,
        // Starts the Devin CLI; never writes the config.
        Command::Devin(_) => false,
        // Never locked: Claude Code runs for as long as the task takes, and
        // its tool is routed before the lock is taken. Neither writes the
        // config.
        Command::Remote(_) | Command::RemoteTool(_) => false,
    }
}

fn log_invocation() {
    log::write(
        "INFO",
        &format!(
            "mcc {} — {:?}",
            env!("CARGO_PKG_VERSION"),
            redact_args(std::env::args().skip(1))
        ),
    );
}

/// The command line as logged: the value of `--email` (`--email ADDRESS` or
/// `--email=ADDRESS`) becomes `<redacted>`, so the address given to
/// `mcc add --email` never reaches mcc.log (#88); so does the value of
/// `--api-key-helper` (a command that may name where a key is kept), and any
/// argument holding something shaped like an API key (`sk-ant-`, #132),
/// whatever flag it follows. clap accepts only the exact long option (no
/// prefixes, no short form). Arguments after `--` are redacted the same
/// way, which only hides more. The task of `mcc remote` (#142), every
/// word after its PROFILE and MACHINE, becomes `<task redacted>`.
fn redact_args(args: impl IntoIterator<Item = String>) -> Vec<String> {
    const VALUE_FLAGS: [&str; 2] = ["--email", "--api-key-helper"];
    let args: Vec<String> = args.into_iter().collect();
    let task = remote_task_words(&args);
    let mut redact_next = false;
    args.into_iter()
        .zip(task)
        .map(|(arg, task)| {
            if task {
                "<task redacted>".to_string()
            } else if std::mem::take(&mut redact_next) || api_key::looks_like_key(&arg) {
                if let Some(flag) = VALUE_FLAGS
                    .iter()
                    .find(|f| arg.starts_with(&format!("{f}=")))
                {
                    return format!("{flag}=<redacted>");
                }
                "<redacted>".to_string()
            } else if VALUE_FLAGS.contains(&arg.as_str()) {
                redact_next = true;
                arg
            } else if let Some(flag) = VALUE_FLAGS
                .iter()
                .find(|f| arg.starts_with(&format!("{f}=")))
            {
                format!("{flag}=<redacted>")
            } else {
                arg
            }
        })
        .collect()
}

/// Which of `args` are the task of `mcc remote`: every positional word
/// after PROFILE and MACHINE (all words after `--` are positional), but
/// not the values of its flags. None for any other command.
fn remote_task_words(args: &[String]) -> Vec<bool> {
    const VALUE_FLAGS: [&str; 3] = ["--task-file", "--max-turns", "--timeout"];
    let mut task = vec![false; args.len()];
    let Some(at) = args.iter().position(|a| !a.starts_with('-')) else {
        return task;
    };
    if args[at] != "remote" {
        return task;
    }
    let (mut positionals, mut skip_value, mut only_positionals) = (0, false, false);
    for (i, arg) in args.iter().enumerate().skip(at + 1) {
        if std::mem::take(&mut skip_value) {
            continue;
        }
        let positional = only_positionals || arg == "-" || !arg.starts_with('-');
        if positional {
            positionals += 1;
            task[i] = positionals > 2;
        } else if arg == "--" {
            only_positionals = true;
        } else {
            skip_value = VALUE_FLAGS.contains(&arg.as_str());
        }
    }
    task
}

/// What Ctrl+C does.
#[derive(Debug, PartialEq, Eq)]
enum CtrlC {
    /// Left to the child that owns the terminal; only recorded.
    Child,
    /// Ends `mcc usage --watch`, its way to stop: exit 0.
    StopWatch,
    /// Exit 130.
    Interrupt,
}

/// Ctrl+C exits with 130, except while `claude auth login` owns the terminal
/// (the child handles it, and mcc then rolls back what it created), and in
/// `mcc usage --watch` (#168), which it ends with 0.
fn ctrlc_action(child_running: bool, watching: bool) -> CtrlC {
    if child_running {
        CtrlC::Child
    } else if watching {
        CtrlC::StopWatch
    } else {
        CtrlC::Interrupt
    }
}

fn install_ctrlc_handler() {
    let _ = ctrlc::set_handler(|| {
        let action = ctrlc_action(
            claude::CHILD_RUNNING.load(Ordering::SeqCst),
            commands::usage::WATCHING.load(Ordering::SeqCst),
        );
        if action == CtrlC::Child {
            claude::INTERRUPTED.store(true, Ordering::SeqCst);
            return;
        }
        let term = console::Term::stderr();
        let _ = term.show_cursor();
        if action == CtrlC::StopWatch {
            log::write("INFO", "mcc usage --watch stopped by Ctrl+C");
            eprintln!();
            std::process::exit(0);
        }
        log::write("WARN", "interrupted by Ctrl+C");
        eprintln!("\n✗ interrupted");
        std::process::exit(error::EXIT_INTERRUPTED);
    });
}

#[cfg(test)]
mod tests {
    use super::{CtrlC, ctrlc_action, redact_args};

    /// #168: Ctrl+C ends `mcc usage --watch` with exit 0, unless a child
    /// owns the terminal (a `claude -p` refresh), which it is left to;
    /// anywhere else it is an interruption.
    #[test]
    fn ctrl_c_stops_a_watch_cleanly_and_leaves_a_child_its_own() {
        assert_eq!(ctrlc_action(false, true), CtrlC::StopWatch);
        assert_eq!(ctrlc_action(true, true), CtrlC::Child);
        assert_eq!(ctrlc_action(true, false), CtrlC::Child);
        assert_eq!(ctrlc_action(false, false), CtrlC::Interrupt);
    }

    fn redact(args: &[&str]) -> Vec<String> {
        redact_args(args.iter().map(|a| a.to_string()))
    }

    #[test]
    fn redacts_the_email_value_in_both_forms() {
        assert_eq!(
            redact(&["add", "work", "--email", "a@b.c", "--sso"]),
            ["add", "work", "--email", "<redacted>", "--sso"]
        );
        assert_eq!(
            redact(&["add", "--email=a@b.c", "--yes"]),
            ["add", "--email=<redacted>", "--yes"]
        );
        assert_eq!(redact(&["add", "--email="]), ["add", "--email=<redacted>"]);
    }

    #[test]
    fn a_trailing_email_flag_has_nothing_to_redact() {
        assert_eq!(
            redact(&["add", "work", "--email"]),
            ["add", "work", "--email"]
        );
    }

    /// B3/B18 of #132: the helper command in both forms, and anything
    /// shaped like a key wherever it appears, never reach mcc.log.
    #[test]
    fn redacts_helpers_and_key_shaped_arguments() {
        assert_eq!(
            redact(&["add", "api", "--api-key-helper", "op read x", "--yes"]),
            ["add", "api", "--api-key-helper", "<redacted>", "--yes"]
        );
        assert_eq!(
            redact(&["add", "--api-key-helper=op read x"]),
            ["add", "--api-key-helper=<redacted>"]
        );
        assert_eq!(
            redact(&["add", "--api-key-prompt", "sk-ant-test-fixture"]),
            ["add", "--api-key-prompt", "<redacted>"]
        );
        assert_eq!(
            redact(&[
                "add",
                "--api-key-stdin=sk-ant-test-fixture",
                "--email=sk-ant-x"
            ]),
            ["add", "<redacted>", "--email=<redacted>"]
        );
        assert_eq!(redact(&["usage", "xsk-ant-y"]), ["usage", "<redacted>"]);
    }

    #[test]
    fn clap_errors_lose_key_shaped_values() {
        let keys = ["--api-key-stdin=sk-ant-test-fixture".to_string()];
        let text = "error: unexpected value 'sk-ant-test-fixture' for '--api-key-stdin' found; no more were expected\n  tip: sk-ant-other";
        let out = super::redact_keys(text, &keys);
        assert!(!out.contains("sk-ant-"), "{out}");
        assert!(out.contains("unexpected value '[redacted]'"), "{out}");
        // A key with `=` in it: the empty value after it is left alone.
        let keys = ["sk-ant-x=".to_string()];
        assert_eq!(
            super::redact_keys("unexpected argument 'sk-ant-x=' found", &keys),
            "unexpected argument '[redacted]' found"
        );
    }

    /// #142: the task never reaches mcc.log, whatever its form; the
    /// profile, the machine and the flags' values stay.
    #[test]
    fn redacts_the_task_of_mcc_remote() {
        assert_eq!(
            redact(&["remote", "work", "box", "rm -rf /tmp/x"]),
            ["remote", "work", "box", "<task redacted>"]
        );
        assert_eq!(
            redact(&[
                "-v",
                "remote",
                "--max-turns",
                "5",
                "work",
                "--timeout=60",
                "box",
                "do it",
                "--json"
            ]),
            [
                "-v",
                "remote",
                "--max-turns",
                "5",
                "work",
                "--timeout=60",
                "box",
                "<task redacted>",
                "--json"
            ]
        );
        assert_eq!(
            redact(&["remote", "work", "box", "--task-file", "secret plan.md"]),
            ["remote", "work", "box", "--task-file", "secret plan.md"]
        );
        assert_eq!(
            redact(&["remote", "work", "box", "--", "--max-turns", "two words"]),
            [
                "remote",
                "work",
                "box",
                "--",
                "<task redacted>",
                "<task redacted>"
            ]
        );
        assert_eq!(
            redact(&["remote", "work", "box", "-"]),
            ["remote", "work", "box", "<task redacted>"]
        );
        // Another command's third word is not a task.
        assert_eq!(
            redact(&["exec", "work", "--", "echo", "hi"]),
            ["exec", "work", "--", "echo", "hi"]
        );
        assert_eq!(redact(&["remote", "work"]), ["remote", "work"]);
    }

    #[test]
    fn leaves_other_arguments_alone() {
        let args = ["usage", "--show-email", "--emailx", "a@b.c", "--", "x"];
        assert_eq!(redact(&args), args);
        assert!(redact(&[]).is_empty());
    }
}
