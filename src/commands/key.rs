//! `mcc key rotate` — replace the API key of an API-key profile (#164).
//!
//! Only managed keys rotate: the file under `~/.mcc/keys` that mcc wrote
//! when the profile was added (`--api-key-stdin`, `--api-key-prompt`) and
//! that the profile's `apiKeyHelper` cats. The new key is read like
//! `mcc add` reads one and written over that file in one step
//! ([`api_key::write_key_file`]); nothing else is touched: not
//! `config.toml`, `settings.json` (its `apiKeyHelper` already names the
//! file), the budget or the spend ledgers. Every check runs before the key
//! is read, so a refused rotation never asks for one.

use anyhow::Result;

use crate::cli::{KeyAction, KeyArgs};
use crate::config::Config;
use crate::error::CliError;
use crate::paths::Paths;
use crate::{api_key, ui};

pub fn run(paths: &Paths, cfg: &Config, args: &KeyArgs) -> Result<()> {
    match &args.action {
        KeyAction::Rotate {
            alias,
            api_key_prompt,
            api_key_stdin,
        } => rotate(paths, cfg, alias, *api_key_prompt, *api_key_stdin),
    }
}

fn rotate(
    paths: &Paths,
    cfg: &Config,
    alias: &str,
    api_key_prompt: bool,
    api_key_stdin: bool,
) -> Result<()> {
    // Before anything checks, prints or logs the name (as `mcc add` does).
    if api_key::looks_like_key(alias) {
        return Err(CliError::usage(api_key::KEY_ON_COMMAND_LINE)
            .hint("example: mcc key rotate api --api-key-stdin < key.txt")
            .into());
    }
    let example = format!("mcc key rotate {alias} --api-key-stdin < key.txt");
    if matches!(alias, "default" | "claude") {
        return Err(CliError::usage(
            "the default profile (~/.claude) is never an API-key profile: mcc stores no key for it to rotate",
        )
        .hint("`mcc key rotate` replaces the key of an API-key profile added with --api-key-stdin or --api-key-prompt; see `mcc list`")
        .into());
    }
    let Some(profile) = cfg.profiles.get(alias) else {
        return Err(super::unknown_profile(alias));
    };
    if !profile.is_api_key() {
        return Err(CliError::usage(format!(
            "`{alias}` signs in with a Claude login, not an API key: it has no key to rotate"
        ))
        .hint(format!("`mcc login {alias}` renews its sign-in"))
        .into());
    }
    let Some(path) = api_key::managed_key_of(paths, &profile.dir) else {
        return Err(CliError::usage(format!(
            "`{alias}` gets its key from an apiKeyHelper mcc didn't write: mcc stores no key for it to rotate"
        ))
        .hint("change the key where that apiKeyHelper (in the profile's settings.json) reads it")
        .into());
    };

    let key = if api_key_stdin {
        api_key::read_stdin(&example)?
    } else if api_key_prompt {
        api_key::read_prompt(&example)?
    } else {
        unreachable!("clap requires --api-key-stdin or --api-key-prompt")
    };
    let written = api_key::write_key_file(&path, &key)?;
    crate::log::write("INFO", &format!("key rotate {alias}: key file replaced"));
    // The new key is in place: a backup left behind only warns.
    if let Err(e) = api_key::keep_write(&written) {
        ui::warn(&format!(
            "could not remove the backup of the old key next to {}: {e:#} — remove it yourself",
            paths.display(&path)
        ));
    }
    ui::success(&format!(
        "API key of `{alias}` rotated — {} (only you can read it)",
        paths.display(&path)
    ));
    ui::info(&format!(
        "new sessions of `{alias}` use the new key; a running session switches once Claude Code's apiKeyHelper cache expires (5 minutes by default) or when it restarts, so revoke the old key after that"
    ));
    Ok(())
}
