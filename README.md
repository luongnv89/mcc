[![CI](https://github.com/luongnv89/mcc/actions/workflows/ci.yml/badge.svg)](https://github.com/luongnv89/mcc/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/luongnv89/mcc)](https://github.com/luongnv89/mcc/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Platform: macOS | Linux](https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey)](#install)

# One command per Claude Code account, same setup in each

**mcc** — multiple Claude Code profiles. Run several Claude Code accounts side by side, each with its own login, its own command, and the same setup as your main one.

[**Get started →**](#quick-start) · [Docs site](https://luongnv89.github.io/mcc/docs.html) · [Changelog](CHANGELOG.md)

Output captured from a sandbox run (small demo setup; `claude` login shown with a test account):

```console
$ mcc add work --clone
◆ Add Claude Code profile "work"
  [1/8] Validate alias
        ✓ done — "work" is available (1ms)
  [2/8] Create ~/.mcc/profiles/work
        ✓ done (0ms)
  [3/8] Copy setup from the default profile
        ✓ done — 7 items (settings 1, claude-md 1, agents 2, skills 3), 1 MCP servers; no credentials copied (4ms)
  [4/8] Install launcher ~/.local/bin/work
        ✓ done (0ms)
  [5/8] Add shell alias
        ✓ done — ~/.zshrc (0ms)
  [6/8] Register profile
        ✓ done — ~/.mcc/config.toml (0ms)
  [7/8] Log in (complete the sign-in in your browser)
Login successful.
        ✓ done (12ms)
  [8/8] Verify login
        ✓ done — fake@example.com (23ms)

  Result: profile "work" is ready — start it with `work`
    Command:           work
    Directory:         ~/.mcc/profiles/work
    Setup:             cloned from default (sync later with `mcc sync`)
    Launcher:          ~/.local/bin/work
    Shell alias:       ~/.zshrc

$ work          # Claude Code with the "work" account
$ claude        # Claude Code with your default account, unchanged
```

## The problem

Claude Code keeps one login and one setup in `~/.claude`. A second account, such as a work seat next to a personal plan, means doing this by hand:

| By hand | With mcc |
|---|---|
| `CLAUDE_CONFIG_DIR=~/.claude-work claude` on every start | `work` |
| Copy skills, agents, settings and MCP servers into each directory | `mcc add work --clone` copies them, never the credentials |
| Fix every `~/.claude/...` path in hooks and settings | Paths to copied items are rewritten per profile |
| Copies drift, with no record of what changed where | Each profile catches up when it starts, keeping local edits; `mcc list` shows what's left |
| Open `/usage` in each account to see its limits | `mcc usage`: every account's 5-hour and weekly limits in one table |
| Remember which repository belongs to which account | `mcc project set work` once, then `mcc run` |

## How it works

Claude Code reads its config from `CLAUDE_CONFIG_DIR`, which defaults to `~/.claude`. mcc gives each extra account its own directory and a command that sets the variable for you. It also keeps these profiles in sync with your default setup.

```mermaid
graph LR
    C["claude"] --> D["~/.claude<br/>default account"]
    W["work"] --> L["launcher<br/>~/.local/bin/work"]
    L -->|"CLAUDE_CONFIG_DIR"| P["~/.mcc/profiles/work<br/>work account"]
    R["mcc run<br/>in a project"] -->|"project's profile"| P
```

Setup flows one way, from the default profile into each profile. Credentials, history and sessions are never copied.

```mermaid
graph LR
    D["~/.claude<br/>skills, agents, commands,<br/>settings, hooks, MCP servers"] -->|"mcc add --clone<br/>mcc sync"| W["work"]
    D -->|"mcc add --clone<br/>mcc sync"| L["lab"]
    W -.->|"mcc diff / mcc list"| S["behind · local edits · conflicts"]
```

`mcc run` starts the project's profile and never switches accounts on its own:

```mermaid
graph TD
    R["mcc run"] --> Q{"Project's profile<br/>at its limit?"}
    Q -->|"no, or unknown"| S["Start the project's profile"]
    Q -->|"yes"| A["Ask: wait (default),<br/>start it anyway,<br/>or a profile the project allows"]
```

Where each file lives, and what clone and sync copy: [How it works in detail](#how-it-works-in-detail).

## Features

| Feature | What you get |
|---|---|
| One command per account | `work`, `lab` and so on start Claude Code with their own login |
| Clone without credentials | Skills, agents, settings and MCP servers copied; logins never |
| Three-way sync | Keeps profile edits, reports conflicts, backs up everything it replaces |
| Auto sync | Profiles catch up with the default as they start; off for all or one profile |
| Drift at a glance | `mcc list` and `mcc diff` show what is behind, edited or conflicting |
| Usage in one table | 5-hour and weekly limits per account, with each account's weekly pace, read from the opt-in statusline cache |
| Per-project profiles | `mcc run` starts the project's (or its workspace folder's) account; `mcc here` says which applies; `mcc env` covers IDEs and direnv |
| Tasks on other machines | `mcc remote` has a profile do a task over SSH on a server with no Claude Code; no login or token goes there |
| Shared plugins | Clones reuse the default's plugins (about 88 MB per profile, one real setup) |
| Settings overlays | A profile keeps its own `model`, permissions or `env` through every sync |
| Opt-in session sharing | `--resume` across your own profiles; mixing organizations refused by default |
| Transcript cleanup | `mcc transcripts` shows the disk space sessions take by account, project or date; `mcc transcripts clean` deletes the ones you choose |
| `mcc doctor` | Checks every profile and prints a fix for each problem |
| Agent skill | [mcc-accounts](skills/mcc-accounts/SKILL.md) lets an AI agent see and use your accounts through mcc, and never switches accounts at a limit |
| Safe changes | Failed `add` rolls back; rc file and sync overwrites are backed up first |

macOS and Linux. Use mcc only with accounts you own. Every feature in full: [All features](#all-features).

## Quick start

You need [Claude Code](https://docs.claude.com/en/docs/claude-code). Install mcc:

```sh
brew install luongnv89/tap/mcc
```

Without Homebrew, the install script fetches a checksummed prebuilt binary:

```sh
curl -fsSL https://raw.githubusercontent.com/luongnv89/mcc/main/install.sh | sh
```

Add a profile with your default setup, then log in to the second account in the browser:

```sh
mcc add work --clone
```

Start Claude Code as that account:

```sh
work
```

See every profile, its account, usage and sync state:

```sh
mcc list
```

Later, new skills, plugins and settings in the default reach `work` the next time a profile starts ([auto sync](#auto-sync)). To pull them now, or for what auto sync leaves to you:

```sh
mcc sync work
```

The main commands in order: [Command tour](#command-tour).

## FAQ

**Does mcc switch to another account when one hits its limit?**
No. `mcc run` asks you to wait (the default), start it anyway, or pick a profile the project allows. Anthropic's seat rules and terms rule out automatic switching; see [Per-project profiles](#per-project-profiles-mcc-project-and-mcc-run).

**Does mcc read my Claude Code logins?**
Not their tokens, by default: usage comes from the opt-in `mcc statusline` cache, and `mcc usage` reads only each login's deadline (one timestamp) to warn before it runs out; see [Login expiry](#login-expiry-and-mcc-login). Live lookup (`[usage] live = true` or `mcc usage --all`) reads tokens and says so; see [Live usage lookup](#live-usage-lookup-opt-in).

**Does mcc store any credential?**
One: the key of an [API-key profile](#api-key-profiles) you add with `--api-key-stdin` or `--api-key-prompt`. mcc writes it to a `0600` file under `~/.mcc/keys` when the profile is added or its key rotated (`mcc key rotate`), and never reads it; Claude Code reads it through the profile's `apiKeyHelper`. With `--api-key-helper` mcc stores nothing. mcc never reads or moves a Claude subscription login. [`mcc remote`](#run-a-task-on-another-machine-mcc-remote) sends no login or token to the other machine either: Claude Code runs on this one.

**Does mcc change my default `~/.claude`?**
`mcc default PROFILE` and `mcc default --new` change the account it is signed in to, after asking (they run `claude auth logout` and `claude auth login`; mcc never copies a credential). Otherwise only `mcc statusline install` and `uninstall` write to it, with a backup, `mcc sync` takes [a setting changed in a profile](#settings-synced-key-by-key) into its `settings.json` (backed up first to `~/.claude/.mcc-backup/<timestamp>/`), `mcc add` creates it if missing, and `mcc transcripts clean` deletes the [sessions you choose](#transcript-disk-space-mcc-transcripts) from it, permanently, with no backup. Linked items and shared plugins write through to it by design.

**I'm already signed in to Claude Code. Do I sign in again?**
No. The login plain `claude` already has becomes the default profile as it is: setting up mcc never signs it out, and `mcc add` signs in only the new profile. If `~/.claude` is missing but Claude Code is still signed in (on macOS the login lives in the Keychain), `mcc add` creates `~/.claude` and keeps that login instead of starting a sign-in. To put the default on another account on purpose, use `mcc default --new`.

**How do I remove everything?**
See [Uninstall](#uninstall).

## Get started

```sh
brew install luongnv89/tap/mcc
```

[**Docs site →**](https://luongnv89.github.io/mcc/docs.html) · [Releases](https://github.com/luongnv89/mcc/releases) · [Changelog](CHANGELOG.md) · Apache-2.0 licensed

## Reference

The full documentation, one collapsed section per topic. `mcc help COMMAND` prints usage and examples in your terminal.

### All features

<details>
<summary>Every feature, in full</summary>

- **First-run detection.** mcc detects your OS, terminal, shell (zsh, bash, fish) and the right rc file, so new commands work in your shell.
- **`add`.** If `~/.claude` doesn't exist yet, `add` creates your default profile. Otherwise it asks for an alias and checks that the name isn't already taken by a command, alias, function, shell builtin, or existing profile. You then either **clone** the default's setup (without credentials) or start **fresh**, and the new profile's login opens. An [API-key profile](#api-key-profiles) (`--api-key-stdin`, `--api-key-prompt` or `--api-key-helper CMD`) uses an Anthropic API key instead of a login, through Claude Code's `apiKeyHelper`.
- **`list`.** One row per profile, in a table that fits 120 columns (★ marks the default profile, `~/.claude`; see [`mcc default`](#choosing-the-default-profile-mcc-default)): account (label or organization; emails are hidden unless you ask for them), 5-hour and weekly usage (with a usage bar), last used, and a `SYNC` column saying how the profile compares with the default (`✓`, `3 behind`, `2 local edits`, `1 conflict`). Profiles that share sessions are marked `(shared)`, and a hint names `mcc refresh-launchers` while a launcher is out of date. A second table lists your projects and the profile (and account) `mcc run` starts in each. `--long` adds the command, skills, agents, commands, plugins, MCP servers, hooks, size and last sync; `--json` has everything.
- **`usage`.** Every profile's 5-hour and weekly limits in one compact table: a usage bar with the percent used, time until reset and the reset time, then each account's weekly pace (`PACE`: `on pace`, or about how much of its weekly allowance would go unused at its current rate) and, after `mcc usage --all`, its weekly model limits (`FABLE`) and usage credits (`CREDITS`). Near-limit accounts stand out with `!` / `!!` markers and colour. Rows are ordered by weekly usage, least to most — `--sort` (or `[usage] sort`) picks another order (`name`, `five-hour`, `five-hour-reset`, `weekly`, `weekly-reset`). With `--remote` it also shows the accounts on your other machines, one table per machine, fetched over SSH once you list them under [`[machines]`](#multiple-machines), and [API-key profiles](#api-key-profiles) show their estimated spend this month in their own block. Account emails are hidden unless you ask for them. `--json` for scripts.
- **`rename`.** Gives a profile a new name, and with it a new command. The new name is checked like an alias in `add`. The profile's directory, login and setup stay as they are.
- **`default`.** `~/.claude` is always the default profile. `mcc default` changes the account it is signed in to: `mcc default work` trades accounts with `work` (after you confirm, `~/.claude` signs in to `work`'s account and `work` to the one `~/.claude` had), and `mcc default --new` signs `~/.claude` in to another account, offering to keep the old one as a new profile. Each sign-in is checked before the next step (see [Choosing the default profile](#choosing-the-default-profile-mcc-default)).
- **`sync`.** A copy of setup from the default profile into a profile, with `--dry-run`, `--prune`, `--only`, and `--all`. It keeps edits made in the profile and reports a path changed on both sides as a conflict (`--force` overwrites it), once the profile has a sync record (a profile cloned by mcc 0.4.0 or later has one; any other profile gets it from its first sync). Everything it replaces is backed up first, and `mcc diff` shows what differs. `settings.json` is synced [key by key](#settings-synced-key-by-key): a setting changed in any profile reaches the others, API keys are synced only when you agree, and an account's own credentials never leave its profile.
- **Two profiles with each other.** `mcc sync work --with lab` syncs two profiles on this machine both ways, without the default: what changed in one of them reaches the other, a path changed in both is a conflict kept in both, and no other profile is touched. See [two profiles with each other](#what-clone-and-sync-copy).
- **Auto sync.** On by default: when a profile starts, mcc does the safe part of `mcc sync` for it and then for the other profiles the default changed for, so they don't fall behind. Edits in a profile and conflicts are kept; anything that needs a decision is left to `mcc sync`. `mcc config set sync.auto false` turns it off, or `profiles.ALIAS.auto_sync false` for one profile.
- **Opt-in session sharing.** Off by default. `mcc share work` (or starting a profile with `work --mcc-share`) lets that profile's `--resume` see the sessions of the other sharing profiles in its group (`--group NAME`, else the `default` group). Joining a group whose profiles are in another organization is refused unless you pass `--allow-cross-org`. Credentials and account files are never shared.
- **Per-project profiles.** `mcc project set work` makes `work` the profile `mcc run` starts in this repository, so a project stays on one account. Set on a workspace folder (`--path`), a default applies in every folder below it that has none of its own, and `mcc here` shows which one applies where. mcc never switches accounts on its own: if that account is at its 5-hour or weekly limit, `mcc run` asks whether to wait (the default) or start it anyway, and offers another profile only when the project allows it (`--allow`). `mcc env` and `mcc exec` let plain `claude`, IDE extensions and scripts use a profile too.
- **Linked items, shared plugins and settings overlays.** `mcc link` replaces a profile's copy of the default's skills, agents, commands, output styles or `CLAUDE.md` with a symlink (opt-in), and a clone shares the default's plugins instead of copying them (`mcc link ALIAS plugins` moves an older profile over). A settings overlay keeps a profile's own `model`, permissions or other settings through every sync.
- **Usage without reading your tokens.** The opt-in `mcc statusline` caches each profile's 5-hour and weekly rate limits as you use Claude Code, for `list`, `usage` and `run`, and `--prefix` puts the active profile's name in the status line. Looking usage up live with each profile's login is opt-in too: always with `[usage] live = true`, or for one run with `mcc usage --all`, which prints a risk notice each time and, for an account whose access token has expired, lets Claude Code refresh it in one tiny session first. `mcc usage --watch SECS` keeps that table on screen and redraws it every SECS seconds until Ctrl+C.
- **Devin beside your Claude Code accounts.** When the [Devin CLI](https://docs.devin.ai) is signed in, `mcc list`, `mcc usage` and bare `mcc` add a `devin` row with Devin's daily and weekly quota and its overage balance, read with the Devin CLI's own login (mcc never signs it in or stores its token). `mcc devin` starts the Devin CLI with its default configuration (see [Devin](#devin-mcc-devin)).
- **Usage in Herdr.** [mcc-herdr-plugin](https://github.com/luongnv89/mcc-herdr-plugin) (`herdr plugin install luongnv89/mcc-herdr-plugin`) shows every account's 5-hour and weekly usage in a collapsible pane under Herdr's agent list, with a button that looks every account up live.
- **Tasks on other machines.** `mcc remote PROFILE MACHINE TASK` has a profile do a task on one of your [`[machines]`](#multiple-machines) over SSH. Claude Code runs here, headless, as the profile, and its one tool runs commands on the machine, which needs only sshd and a shell: no Claude Code, no mcc, no login. Claude's report and a summary of the run come back when it ends, and `--max-turns` and `--timeout` bound it (see [Run a task on another machine](#run-a-task-on-another-machine-mcc-remote)).
- **Agent skill.** The [mcc-accounts skill](skills/mcc-accounts/SKILL.md) lets an AI agent use your profiles through mcc: tell which account a session or repository uses, report usage and login expiry, run a command or a headless `claude -p` task as a profile you name (`mcc exec`) or, after you confirm, a task on another machine (`mcc remote`), and change mcc settings when you ask. It reads no tokens, hides emails, and never picks, ranks or runs an account because another one is at its limit. See its [installation and usage guide](skills/mcc-accounts/docs/README.md).
- **Transcript disk space.** `mcc transcripts` shows what session transcripts take by account, project, day, week, month or session, and `mcc transcripts clean` deletes the ones you choose, or only their subagent transcripts and tool outputs, after a preview (see [Transcript disk space](#transcript-disk-space-mcc-transcripts)).
- **`doctor` and `config`.** `mcc doctor` checks every profile's setup and prints a fix for each problem it finds; `mcc config` reads and changes mcc's settings without hand-editing TOML.
- **Profiles you can tell apart.** A label and a color per profile, `mcc` on its own for a one-screen status of every profile, and an opt-in launch banner that names the profile and its usage as it starts.
- **`delete`.** Logs the profile out (clearing its keychain entry), then removes its directory, launcher, shell alias, and registry entry. It refuses the old name of a renamed profile, so that profile's files are never removed by mistake.
- **Clear progress everywhere.** Steps are numbered with a status and timing. Every run is logged to `~/.mcc/logs/mcc.log`, which is rotated to `mcc.log.1` at about 1 MB.
- **Safe by design.** Changes are rolled back if `add` fails. Your rc file is backed up before mcc edits it, and `sync` backs up every file it overwrites or removes. mcc only removes what it created, except the sessions you choose to delete with `mcc transcripts clean`.

Supports **macOS and Linux**.

</details>

### Install

<details>
<summary>Homebrew, install script, prebuilt archives, building from source</summary>

You need [Claude Code](https://docs.claude.com/en/docs/claude-code).

#### Homebrew (macOS and Linux)

```sh
brew install luongnv89/tap/mcc
```

Homebrew builds mcc from source with its own Rust, so you don't need Rust installed. It also installs bash, zsh and fish completions. Update with `brew upgrade mcc`.

#### Install script (prebuilt binary)

```sh
curl -fsSL https://raw.githubusercontent.com/luongnv89/mcc/main/install.sh | sh
```

The script downloads the prebuilt `mcc` for your platform (macOS or Linux, x86_64 or arm64) from the latest [GitHub release](https://github.com/luongnv89/mcc/releases), checks it against the release's SHA-256 checksum, and installs it into `~/.local/bin` (override with `MCC_INSTALL_DIR`). If `~/.local/bin` is not on your `PATH` (it isn't by default on macOS), the script tells you; add it with `export PATH="$HOME/.local/bin:$PATH"` in your shell profile. You don't need Rust. A checksum mismatch stops the install with nothing installed. `MCC_VERSION=v0.20.0` installs a given release. When the release has no binary for your platform (releases up to v0.3.0 have none), the script builds from source with `cargo` instead (at the `MCC_VERSION` tag when one is set). Older versions of the script installed into `~/.cargo/bin`; if an old `mcc` there still comes first on your `PATH`, the script warns you, and `cargo uninstall mcc` removes it.

Each release lists `mcc-<target>.tar.gz` archives (`x86_64-apple-darwin`, `aarch64-apple-darwin`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`; the Linux builds are static) with a `.sha256` file each and a `SHA256SUMS`, if you'd rather download one by hand:

```sh
curl -fsSLO https://github.com/luongnv89/mcc/releases/latest/download/mcc-aarch64-apple-darwin.tar.gz
curl -fsSLO https://github.com/luongnv89/mcc/releases/latest/download/mcc-aarch64-apple-darwin.tar.gz.sha256
shasum -a 256 -c mcc-aarch64-apple-darwin.tar.gz.sha256 && tar -xzf mcc-aarch64-apple-darwin.tar.gz mcc
```

#### From source

You need Rust (`cargo`, 1.88 or newer).

```sh
# from a clone (installs into ~/.cargo/bin)
git clone https://github.com/luongnv89/mcc && cd mcc && ./install.sh

# or force a source build with the one-liner
curl -fsSL https://raw.githubusercontent.com/luongnv89/mcc/main/install.sh | MCC_FROM_SOURCE=1 sh

# or directly with cargo
cargo install --git https://github.com/luongnv89/mcc --locked
```

</details>

### Command tour

<details>
<summary>The main commands in order</summary>

```sh
mcc init                    # detect your environment (also runs automatically the first time)
mcc                         # status: this directory's profile, every account's usage, warnings
mcc add work --clone        # new profile with your default setup → then log in
work                        # start Claude Code as the "work" account
mcc list                    # see all profiles
mcc usage                   # how much of each account's limits is used
mcc devin                   # start the Devin CLI as is; its quota shows in mcc list and mcc usage
mcc sync work               # later: pull new skills/plugins/settings from the default
mcc rename work job         # rename the profile: its command becomes `job`
mcc default job             # ~/.claude and `job` trade accounts (asks first)
mcc project set job         # in a repository: `mcc run` starts `job` there
mcc run                     # start Claude Code with this project's profile
mcc remote job lab "check disk space"   # have `job` do a task on the machine `lab`, over SSH
mcc delete job              # remove it completely
```

</details>

### Commands

<details>
<summary>Every command and its key options</summary>

| Command | What it does | Key options |
|---|---|---|
| `mcc` | With no command, once mcc is set up: the profile that applies in this directory and why, every profile's account, usage and drift, and warnings; read-only (see [Status at a glance](#status-at-a-glance-mcc)). Before setup it prints the help | |
| `mcc init` | Detect OS, arch, terminal, shell, rc file, the `claude` binary, and whether `~/.local/bin` is on PATH (and offer to add it) | `--force`, `--shell zsh\|bash\|fish` |
| `mcc add [ALIAS]` | Create the default profile, or a new profile with its own command; records the account and its organization, warns when another profile already uses that account, and asks for an optional label. A clone shares the default's plugins instead of copying them. `--api-key-*` makes an [API-key profile](#api-key-profiles), with no sign-in | `--clone`, `--fresh`, `--link ITEMS`, `--copy-plugins`, `--no-login`, `--email ADDRESS`, `--sso`, `--label LABEL`, `--color COLOR`, `--api-key-stdin`, `--api-key-prompt`, `--api-key-helper CMD`, `--budget USD`, `-y` |
| `mcc list` (`ls`) | Show every profile with its account, 5-hour/weekly usage and sync state in a table that fits 120 columns; `--long` adds every metric | `--json`, `--json-v2`, `-l/--long`, `--no-usage`, `--show-email`, `--hide-email` |
| `mcc usage [PROFILE]` | Show each profile's 5-hour and weekly usage in a table (`default` or `claude` for the default profile, `devin` for Devin alone), with when it was last active and when its login ends, and warn before a login runs out; `--all` looks every account up live for one run, with a risk notice, and lets Claude Code refresh an expired token first in a one-turn session (see [Live usage lookup](#live-usage-lookup-opt-in)); with `[machines]` set up, `--remote` adds your other machines' accounts, over SSH (see [Multiple machines](#multiple-machines)); `--watch SECS` keeps the table on screen and redraws it every SECS seconds (at least 5; 60 with a live lookup) until Ctrl+C, which exits 0 | `--all`, `--only PROFILES`, `--remote`, `--watch SECS`, `--json`, `--json-v2`, `--show-email`, `--hide-email`, `--sort ORDER` |
| `mcc login PROFILE` (`renew`) | Renew a profile's Claude Code sign-in in place before its login runs out, and check that it worked (see [Login expiry](#login-expiry-and-mcc-login)) | `--refresh-only` |
| `mcc key rotate ALIAS` | Replace the key of an [API-key profile](#api-key-profiles) in place: its alias, settings, budget and recorded spend stay | `--api-key-stdin`, `--api-key-prompt` |
| `mcc sync [ALIAS]` | Copy the default's setup into a profile, keeping edits made in the profile; settings changed in any profile go into the default first | `--all`, `--dry-run`, `--prune`, `--force`, `--only ITEMS`, `-y` |
| `mcc sync ALIAS --with PEER` | Sync two profiles on this machine with each other, both ways, without the default; conflicts are kept in both | `--dry-run`, `--only ITEMS`, `-y` |
| `mcc diff ALIAS` | Show how a profile differs from the default's setup, path by path, as `sync` classifies it | `--only ITEMS` |
| `mcc rename ALIAS NEW` (`mv`) | Rename a profile and its command; directory and login are kept | |
| `mcc default [PROFILE]` | Show the account of the default profile (`~/.claude`), trade accounts with PROFILE, or sign `~/.claude` in to another account with `--new`; signs out and in again through `claude auth`, never moves a credential (see [Choosing the default profile](#choosing-the-default-profile-mcc-default)) | `--new`, `--email ADDRESS`, `--sso`, `--keep-as ALIAS`, `--label LABEL`, `--keep-projects`, `-y` |
| `mcc share ALIAS` | Share the profile's sessions with the other sharing profiles of its group (off by default; see [Sharing sessions](#sharing-sessions-between-profiles)) | `--off`, `--group NAME`, `--allow-cross-org` |
| `mcc link ALIAS [ITEMS]` | Link read-mostly items (`skills`, `agents`, `commands`, `output-styles`, `claude-md`) to the default's copy instead of copying them; edits write through to the default (off by default; see [Linking read-mostly items](#linking-read-mostly-items-mcc-link)). `plugins` shares the default's plugins (see [Sharing plugins](#sharing-plugins-mcc-link-alias-plugins)) | `--off` |
| `mcc transcripts` | Show the disk space session transcripts take, by account, project, date or session (see [Transcript disk space](#transcript-disk-space-mcc-transcripts)) | `--by VIEW`, `--limit N`, `--json`, filters |
| `mcc transcripts clean` | Delete the transcripts you choose from a list, or that match the filters, after a preview and a confirmation | `--account`, `--project`, `--older-than`, `--since`, `--until`, `--larger-than`, `--session`, `--all`, `--details-only`, `--dry-run`, `-y` |
| `mcc project set PROFILE` | Make PROFILE the one `mcc run` starts in this project (see [Per-project profiles](#per-project-profiles-mcc-project-and-mcc-run)); also `unset` and `list` | `--path DIR`, `--allow PROFILE`, `list --json`, `list --json-v2` |
| `mcc here` | Show which profile (account) `mcc run` starts in the current directory, and why: this folder's default, one inherited from a parent folder, or none (`~/.claude`); read-only, even before setup (see [Which account applies here](#which-account-applies-here-mcc-here)) | |
| `mcc devin [-- DEVIN_ARGS]` | Start the Devin CLI as it is, with its default configuration and its own login (no `--config`, no environment change); `mcc list` and `mcc usage` show Devin's usage (see [Devin](#devin-mcc-devin)) | `--dry-run` |
| `mcc run [-- CLAUDE_ARGS]` | Start Claude Code with the current project's profile; at its limit, ask whether to wait (the default) or start it anyway | `--profile NAME`, `--dry-run` |
| `mcc env [PROFILE]` | Print the shell line that sets `CLAUDE_CONFIG_DIR` for the project's profile (or PROFILE), for `eval` or direnv (see [Using a project's profile everywhere](#using-a-projects-profile-everywhere-mcc-env-and-mcc-exec)) | `--shell zsh\|bash\|fish` |
| `mcc exec PROFILE -- CMD...` | Run a command with a profile's `CLAUDE_CONFIG_DIR` and return its exit status; `--all` runs it once per profile and reports each result | `--all` |
| `mcc remote PROFILE MACHINE [TASK]` | Have PROFILE do a task on a machine under `[machines]` over SSH: Claude Code runs here, headless, and its one tool runs commands there; the machine needs only sshd and a shell (see [Run a task on another machine](#run-a-task-on-another-machine-mcc-remote)) | `--task-file PATH`, `--max-turns N`, `--timeout SECS`, `--json` |
| `mcc config get\|set\|edit\|path` | Read or change `~/.mcc/config.toml` without hand-editing TOML; `set` and `edit` check values and leave the file unchanged when one is invalid (see [Changing settings](#changing-settings-mcc-config)) | `get KEY`, `set KEY VALUE`, `edit`, `path` |
| `mcc statusline install` | Opt-in: show the active profile in Claude Code's status line and cache each profile's rate limits (see [Status line](#status-line-mcc-statusline)); it edits the default profile's `settings.json` (with `--all-profiles`, every subscription profile's too); also `uninstall` | `--prefix`, `-y/--yes`, `--all-profiles` |
| `mcc refresh-launchers [ALIAS...]` | Rewrite launchers and shell aliases from the current templates (all profiles when none are given); needed once so `<alias> --mcc-share` and [auto sync](#auto-sync) work for profiles made by an older mcc, and after turning the [launch banner](#launch-banner-opt-in) or auto sync on or off (launchers call them only while they are on) | |
| `mcc doctor [PROFILE]` | Check every profile's setup (launcher, alias, PATH, login, config directory, sharing, permissions, drift, a global `CLAUDE_CONFIG_DIR`, session transcript disk space, the status-line shim and usage export health) and print a fix for each problem; read-only, exits 1 when it finds one (see [Checking your setup](#checking-your-setup-mcc-doctor)) | `--json`, `--json-v2` |
| `mcc delete ALIAS` (`rm`) | Log out and remove a profile | `-y/--yes`, `--keep-auth` |
| `mcc completions SHELL` | Print a completion script | `bash`, `zsh`, `fish`, `elvish`, `powershell` |
| `mcc help [COMMAND]` | Usage and examples | |

Global flags: `-v/--verbose`, `-q/--quiet`, `--no-color` (mcc also honors `NO_COLOR`), `--version`, `-h/--help`.

</details>

#### Examples

<details>
<summary>Annotated command lines</summary>

```sh
mcc add                               # interactive: asks for the alias and clone/fresh
mcc add lab --fresh --no-login        # empty profile; log in later by running `lab`
mcc add side --clone --label personal # label the account instead of being asked
mcc add work --clone --color blue     # show `work` in blue in list, run and the statusline
mcc list --long                       # one detailed card per profile
mcc list --json --show-email | jq '.[] | {name, account, skills, plugins_installed}'
mcc list --json | jq '.[] | {name, organization, organization_uuid, label}'
mcc list --json | jq '.[] | {name, five_hour: .usage.five_hour.percent, weekly: .usage.weekly.percent}'
mcc list --json | jq '.[] | {name, project_defaults}'   # the projects each profile starts in
mcc list --json-v2 | jq '.profiles[] | .name'   # versioned: {"schema": 2, "profiles": [...]}
mcc list --no-usage                   # offline: skip the usage lookup
mcc usage                             # every profile's limits, the default included
mcc usage work                        # only the `work` profile
mcc usage --all                       # every account looked up live for this run (prints a risk notice);
                                      # also shows weekly limits on single models (Fable) and usage credits
mcc usage --sort weekly-reset         # the account whose weekly limit resets soonest first
mcc usage --watch 30                  # redraw every 30 seconds until Ctrl+C (from the statusline cache)
mcc usage --all --watch 300           # every account looked up live every 5 minutes (one risk notice)
mcc usage --show-email                # with each profile's account email
mcc usage --json | jq '.[] | {name, weekly: .usage.weekly.percent}'
mcc usage --json | jq '.[] | select(.login_warning) | .name'   # logins about to run out
mcc usage --json | jq '.[] | {name, pacing}'   # each account's own weekly pace, where known
mcc login work                        # sign `work` in again before its login runs out
mcc sync work --dry-run               # preview what would change
mcc sync work --only skills,agents    # only some items
mcc sync --all --prune --yes          # make every profile mirror the default (a settings key removed in a profile is kept: that needs a confirmation at a terminal)
mcc sync work --force                 # also overwrite paths edited in both (conflicts)
mcc sync work --with lab --dry-run    # sync two profiles with each other (preview)
mcc diff work                         # what differs from the default, with line diffs
mcc rename lab sandbox                # new command `sandbox`, same directory and login
mcc default                           # the account ~/.claude is signed in to
mcc default work                      # ~/.claude takes `work`'s account, `work` takes the old one
mcc default --new --keep-as personal  # sign ~/.claude in to another account; keep the old one as `personal`
mcc share work                        # share work's sessions with the other sharing profiles
work --mcc-share --resume             # the same from the launcher, then pick any shared session
mcc share work --off                  # stop sharing; work keeps a copy of the sessions
mcc transcripts                       # disk space of session transcripts: accounts, projects, weeks
mcc transcripts --by project --account work
mcc transcripts clean                 # choose what to delete from a list
mcc transcripts clean --older-than 14d --dry-run   # preview a filter; drop --dry-run to delete
mcc transcripts clean --older-than 7d --details-only   # keep the conversations
mcc project set work                  # `mcc run` starts `work` in this git repository
mcc project set work --allow lab      # …and may offer `lab` when `work` is at its limit
mcc project set default --path ~/site # …and the default profile in ~/site
mcc project list                      # every project, its profile and allowed profiles
mcc run -- --resume                   # start this project's profile; arguments after `--` go to claude
mcc run --profile lab                 # start `lab` here this time; the project's default stays
mcc run --dry-run                     # print the profile `mcc run` would start, and why
mcc here                              # which profile (account) `mcc run` starts here, and why
eval "$(mcc env)"                     # point CLAUDE_CONFIG_DIR at this project's profile (also in .envrc)
mcc exec --all -- claude plugin list  # run a command once per profile
mcc devin -- auth status              # run the Devin CLI as is (its own login and default config)
mcc refresh-launchers                 # update launchers made by an older mcc
mcc doctor                            # check every profile's setup; prints a fix for each problem
mcc delete sandbox --yes
```

</details>

#### JSON output and its schema version

<details>
<summary>--json and --json-v2 shapes, compatibility contract</summary>

`mcc list`, `mcc usage`, `mcc project list` and `mcc doctor` print JSON for scripts in two shapes:

| Flag | Shape | Schema | Read it with |
|---|---|---|---|
| `--json` | a bare array, one object per profile (per project for `project list`, per check for `doctor`) | 1, implicit | `jq '.[]'` |
| `--json-v2` | `{"schema": 2, "profiles": [...]}` (`"projects"` for `project list`, `"checks"` for `doctor`), the same objects as `--json` | 2, in the `schema` field | `jq '.profiles[]'`, `jq '.projects[]'`, `jq '.checks[]'` |

Every `mcc list` and `mcc usage` object ends with `provider` (in `mcc usage`, optional keys such as `pacing`, below, may follow it): `"claude"` for a Claude Code profile, `"devin"` for [Devin](#devin-mcc-devin)'s row, which is there only when the Devin CLI is signed in. Devin's row has `null` for the Claude Code counts (skills, plugins, sessions, size, …) and, in `usage`, a `daily` window and `overage_usd` instead of a 5-hour window (`five_hour` is `null`); Claude Code profiles' `usage` objects have neither key.

`mcc usage --json-v2` also has a top-level `refreshed_at`, after `profiles`: when the last `mcc usage --all` of every account finished on this machine (RFC 3339, UTC, such as `"2026-12-07T00:15:16Z"`), or `null` when none has. A profile's `usage.updated_at` is when its own numbers were cached, which the status line does whenever that account is in use; `refreshed_at` moves only with `--all`. A run with `--remote` sets it, and so does one in which some lookups failed (their rows say why). `mcc usage --all --only PROFILES` (it looks up only some accounts), the status-line shim, `MCC_NO_USAGE=1`, another machine's `--remote` read of this one, and an `--all` stopped with Ctrl+C leave it as it was. mcc keeps it in `~/.mcc/usage-refreshed.json`. `--json` (schema 1) has no such key.

A Claude Code profile's `usage` can also have `extras`: what a live lookup found beside the two windows, which the status line never reports. `models[]` lists the weekly limits on single models (such as Fable), each with `model`, `percent` and `resets_at`. `credits` describes the account's usage credits: `enabled`, and `used`, `limit` and `balance`, each `null` or an exact amount `{"amount_minor": 320, "currency": "USD", "exponent": 2}` ($3.20). `updated_at` is when `mcc usage --all` looked them up, or `null` for this run's own live lookup. The table shows them as columns beside the weekly window (a `FABLE` column, and `CREDITS`), or in a block under it when the terminal is too narrow for them (and, for a profile without usage, always). Control characters in model names and currency codes are removed. Extras saved before the profile's account last switched are not shown. The key is left out when there is nothing, in both `--json` and `--json-v2`, and `mcc list`'s JSON has it too.

A `mcc usage` object whose weekly pace is known (see **Weekly pace** under [Usage limits](#usage-limits-mcc-list-and-mcc-usage)) has `pacing`, its last key: `{"on_pace": false, "unused_percent": 47}`. `on_pace` is `true` when, at its rate so far, the account uses its whole weekly allowance by the reset; `unused_percent` is the rounded percent of the allowance that would be left unused at the reset (`0` when on pace). The key is left out where the table shows `—`, in both `--json` and `--json-v2`; `mcc list`'s JSON has no such key.

`mcc transcripts --json` has only the versioned shape, `{"schema": 2, "groups": [...], "by": ..., "total": {...}}` (see [Transcript disk space](#transcript-disk-space-mcc-transcripts)).

The contract: within a schema, fields may be added to the objects but are never renamed, removed or given another type. A change that breaks a shape gets a new schema number and a new flag, and the old flag keeps working. Scripts that should notice such a change can use `--json-v2` and check `schema` first, e.g. `mcc list --json-v2 | jq -e '.schema == 2' >/dev/null`.

**Deprecation path:** `--json` (schema 1) stays as it is in every 0.x release. If a future major release makes `--json` print the versioned object, the CHANGELOG will say so in an upgrade note, and `--json-v2` will keep printing schema 2 unchanged, so scripts written for it need no change.

</details>

#### Shell completions

<details>
<summary>bash, zsh and fish</summary>

Homebrew installs completions for you. Otherwise, write the script for your shell:

```sh
mcc completions zsh  > ~/.zfunc/_mcc        # with fpath+=~/.zfunc in ~/.zshrc
mcc completions bash > ~/.local/share/bash-completion/completions/mcc
mcc completions fish > ~/.config/fish/completions/mcc.fish
```

</details>

### How it works in detail

<details>
<summary>Where profiles, launchers, aliases and state live</summary>

| What | Where |
|---|---|
| Default profile | `~/.claude` + `~/.claude.json` (command: `claude`) |
| mcc profiles | `~/.mcc/profiles/<alias>/` (named after the alias the profile was created with; `mcc rename` keeps the directory), used as `CLAUDE_CONFIG_DIR` |
| Launcher | `~/.local/bin/<alias>` (works in any shell as soon as it's written; sets `CLAUDE_CONFIG_DIR` and starts `claude`, and handles `--mcc-share`) |
| Shell alias | a managed block in your rc file, between `# >>> mcc:<alias> >>>` and `# <<< mcc:<alias> <<<`, that runs the launcher |
| Shared sessions | `~/.mcc/shared/projects` (the `default` group) and `~/.mcc/shared/groups/<name>/projects` (`--group <name>`), only for profiles that opted in with `mcc share` (their `projects/` links there) |
| Project defaults | `[projects."<dir>"]` tables in `~/.mcc/config.toml`, written by `mcc project set` |
| Statusline state | `~/.mcc/state/<profile>/usage.json` (rate limits cached by `mcc statusline`, or saved by `mcc usage --all`), `usage-extras.json` (weekly limits on single models and usage credits, saved by `mcc usage --all`) and `statusline.json` (the `statusLine` it replaced, only after `mcc statusline install`); `export-identity.json` (the account identifiers the shim last read from the profile's state file, with that file's fingerprint) `account-switched-at` (when the profile's account last changed: `mcc default`, `mcc login` onto another account, or an in-session `/login` the shim noticed); and `session-account.json` (the account identifiers the shim last saw in the state file, and, after an in-session `/login`, when it noticed it and the old account's `resets_at` times) |
| Usage export | `~/.mcc/share/usage/<profile>.json`, schema `mcc-usage/1`: each Claude login profile's usage, with its account's identifiers, for other apps to read (see [Usage export for other apps](#usage-export-for-other-apps-mccshareusage)) |
| Devin | the Devin CLI's own login, `$XDG_DATA_HOME/devin/credentials.toml` (else `~/.local/share/devin/credentials.toml`), only ever read; `~/.mcc/providers/devin/quota.json` keeps Devin's last looked-up quota and organization (never its token) |
| Token refresh state | `~/.mcc/state/<profile>/refresh.lock` (held while `mcc usage --all` or `mcc login --refresh-only` has Claude Code refresh the profile's token, and while `mcc default` signs the profile out and in) and `refresh-failed-at` (when `mcc usage --all` last failed to, so it waits 30 minutes before trying again) |
| mcc state | `~/.mcc/config.toml` (environment + registry; safe to edit by hand, mcc keeps your comments and formatting), `~/.mcc/.lock` (held while a command writes the config), `~/.mcc/logs/mcc.log` (rotated to `mcc.log.1` at about 1 MB), `~/.mcc/backups/` (rc file backups, session-merge conflicts, `settings.json` backups from `mcc statusline`) |

</details>

#### What clone and sync copy

<details>
<summary>Copied items, never-copied items, path rewriting, three-way sync</summary>

**Copied** from the default profile:

| Item (`--only` name) | Paths |
|---|---|
| `settings` | `settings.json`, `settings.local.json` |
| `claude-md` | `CLAUDE.md` |
| `keybindings` | `keybindings.json` |
| `statusline` | `statusline.conf` |
| `agents`, `skills`, `commands`, `hooks`, `output-styles` | those directories |
| `plugins` | `plugins/installed_plugins.json`, `plugins/known_marketplaces.json`, `plugins/marketplaces/`, `plugins/cache/` (only for a profile that keeps its own copy: a clone [shares the default's plugins](#sharing-plugins-mcc-link-alias-plugins) instead) |
| `mcp` | the `mcpServers` entry from `~/.claude.json` (merged; the rest of the profile's state is kept) |

**Never copied:** credentials, account identity (`oauthAccount`, `userID`), history, projects/sessions, todos, telemetry, caches, file history. (Sessions can be *shared* instead, opt-in, with `mcc share`; see below.)

**Paths are rewritten** so each profile uses its own copies. In settings, plugin manifests, and MCP server entries, any `~/.claude/…`, `$HOME/.claude/…`, or `/Users/you/.claude/…` path that points at a *copied* item (for example `~/.claude/hooks/notify.sh`) is rewritten to the profile directory. Paths to things that aren't copied, such as `~/.claude/statusline/run.sh`, keep pointing at the default profile, so nothing dangles. Symlinks stay symlinks: a link into the default profile is re-pointed into the copy, and a relative link elsewhere (such as `skills/x -> ../../.agents/skills/x`) is resolved so it still works from the new location.

**`sync` copies default → profile**, because most tools assume the default config path. The one exception is [settings](#settings-synced-key-by-key): a `settings.json` key changed in a profile is taken into the default's `settings.json` first (backed up to `~/.claude/.mcc-backup/<timestamp>/`). Before writing, `sync` copies every file or folder it is about to overwrite or remove (such as `CLAUDE.md`, skills, agents, `settings.json`, and `.claude.json`) to `<profile>/.mcc-backup/<timestamp>/`, at the same paths, so your own edits can be restored from there. `--dry-run` changes nothing in the profile and makes no backup. Files that exist only in the profile are kept unless you pass `--prune`, and pruning asks for confirmation (or needs `--yes`).

**`sync` is three-way.** `add --clone` and every `sync` record what they wrote in `<profile>/.mcc-sync.json` (each path and MCP server with a hash of its content). The next `sync` compares the default, the profile and that record for every path:

- changed only in the default: updated (or added) in the profile;
- edited, or deleted, only in the profile: kept, and reported as a **local edit**;
- changed in both, or added on both sides: a **conflict**, kept and reported; `--force` overwrites it (after backing it up).

`--dry-run` shows the same classification and writes nothing, not even the record. A profile without a record yet (created `--fresh` or by an older mcc), or with one that can't be read, is compared two-way once: every difference is taken from the default, as before, and the record starts with that sync. Because that sync can't tell your edits from the default's changes, it first warns with each path and MCP server it will replace and where they are backed up (`<profile>/.mcc-backup/`); `--dry-run` lists the same paths, and the warning shows even with `--quiet`. A sync that only adds files prints no warning. The record belongs to its profile and is never copied. `mcc diff ALIAS` lists each differing path with its class and a line diff (`---` default, `+++` profile), and `mcc list` sums it up in its `SYNC` column (`--json`: `sync.behind`, `sync.local_edits`, `sync.conflicts`).

**Two profiles with each other (`--with`).** `mcc sync work --with lab` syncs two profiles on this machine with each other, both ways, without going through the default. Each keeps a record of the pair in its `.mcc-sync.json` (under `pairs`, apart from what the default wrote), and every path, MCP server and `settings.json` key is compared three-way against it: changed in one profile only since their last pair sync, it is copied to the other, its paths rewritten to that profile's dir (so a hook or file that differs only in its profile's path is no difference); changed in both, or on their first pair sync different in the two, it is a **conflict**, kept in both until you give it the same content in each. The output has one section per profile (`Sync "lab" → "work"`, then `Sync "work" → "lab"`) listing what it gets, e.g. `+ skills/x/SKILL.md`, `~ CLAUDE.md`, `+ MCP server "fs"`, `settings.json model: basic · from "lab" · synced`, and its conflicts; `--dry-run` shows the same and writes nothing. Only the two profiles are written: not the default, not any other profile, not `~/.mcc/config.toml` (`last_sync` stays as it is), and settings changed in profiles are not taken into the default as `mcc sync ALIAS` does. Account-bound keys and the keys each profile's [overlay](#per-profile-settings-overlays) sets stay its own, a shared secret is copied only once you agree at a terminal, and items either profile links to the default (shared plugins too) are left alone. Nothing only one profile has is removed (there is no `--prune`; a file or symlink standing where the other has a folder is replaced once you confirm, or with `--yes`) and no conflict is overwritten (no `--force`); `--all` is refused too, and so is the default as either profile (`mcc sync ALIAS` syncs a profile from it). Everything overwritten is backed up first to `<profile>/.mcc-backup/<timestamp>/`, and if writing either profile fails, both are rolled back and neither record changes. For now both profiles must be on this machine.

</details>

#### Settings synced key by key

<details>
<summary>A setting changed in any profile reaches the others; secrets by category</summary>

`settings.json` is compared and synced one key at a time: each top-level key, and each variable of `env` on its own (`env.NAME`). The sync record keeps a hash of every key, so a key changed in a profile is told apart from one changed in the default. Every key falls in one category:

| Category | Keys | What sync does |
|---|---|---|
| basic | everything else (`model`, `hooks`, `env.CLAUDE_CODE_EXPERIMENTAL_CODE_MODE`, …) | synced to every profile |
| shared secret | an `env` variable whose name contains `PASSWORD`, `PASSWD`, `PASSPHRASE`, `SECRET`, `CREDENTIAL`, `PRIVATE_KEY` or `WEBHOOK` (`PGPASSWORD`, `SLACK_WEBHOOK_URL`), has `API_KEY`, `APIKEY`, `TOKEN`, `ACCESS_KEY`, `AUTH`, `PASS`, `PWD`, `DSN` or `HEADERS` as a `_`-separated part (`TAVILY_API_KEY`, `DB_PASS`, `SENTRY_DSN`; not `BYPASS_PROXY` or `OLDPWD`) or ends in `_KEY` (`SERPAPI_KEY`), or whose value holds a run of 32+ hex digits; any key whose value looks like a token (`sk-…`, `ghp_…`, `github_pat_…`, `xoxb-…`, `AKIA…`, a URL with a password such as `postgres://user:pass@host` or `redis://:pass@host`, an HTTP credential in a command (`Authorization: Bearer …`, a header such as `X-API-Key:` or `DD-API-KEY:` with an 8+ character value, `curl -u user:pass`, or `Bearer` and 16+ characters; not a `$VARIABLE`), a command that sets a variable named like a secret (`PGPASSWORD=… psql`, `export GITHUB_TOKEN=…`), a webhook URL however short its token (Slack, Discord, Teams, Telegram, Zapier, IFTTT, a Sentry DSN, or `webhook`, `/hooks/`, `/hook/` in it), a URL with a query parameter whose name ends in `token`, `key`, `apikey`, `secret`, `sig`, `signature`, `auth`, `password`, `passwd`, `pass`, `pwd` or `credential(s)` (`api-key`, `client_secret`; not `keyword`), or a run of 32+ mixed-case letters and digits, also in a URL's path such as a webhook's, but not a segment of a file path); and `[sync] secret_keys` | synced only when you agree at a terminal: taken from a profile into the default, or copied from the default into a profile |
| account-bound | `env.ANTHROPIC_API_KEY`, `env.ANTHROPIC_AUTH_TOKEN`, `env.ANTHROPIC_BASE_URL`, `env.CLAUDE_CODE_OAUTH_TOKEN`, `env.CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR`, `env.CLAUDE_CODE_USE_BEDROCK`, `env.CLAUDE_CODE_USE_VERTEX`, `env.CLAUDE_CODE_USE_FOUNDRY`, the cloud providers' credentials and endpoints (`env.AWS_BEARER_TOKEN_BEDROCK`, `env.AWS_ACCESS_KEY_ID`, `env.AWS_SECRET_ACCESS_KEY`, `env.AWS_SESSION_TOKEN`, `env.AWS_PROFILE`, `env.ANTHROPIC_BEDROCK_BASE_URL`, `env.ANTHROPIC_VERTEX_BASE_URL`, `env.ANTHROPIC_VERTEX_PROJECT_ID`, `env.CLOUD_ML_REGION`, `env.GOOGLE_APPLICATION_CREDENTIALS`, `env.ANTHROPIC_FOUNDRY_API_KEY`, `env.ANTHROPIC_FOUNDRY_BASE_URL`, `env.ANTHROPIC_FOUNDRY_RESOURCE`; a plain `env.AWS_REGION` is basic), `apiKeyHelper`, `awsAuthRefresh`, `awsCredentialExport`, `forceLoginMethod`, `forceLoginOrgUUID`, and `[sync] account_keys` | never copied, added or removed: each profile keeps its own, and the default's never reach a profile |

Account-bound wins over shared secret.

Detection is best-effort: it reads names and the shape of values, and can't recognize every secret. Mark anything it misses yourself in `~/.mcc/config.toml`: `[sync] secret_keys` for a shared secret (asked about before it is synced), `account_keys` for one tied to an account (never synced), e.g. `secret_keys = ["env.MY_SERVICE_CRED", "statusLine"]`.

Some keys are tied to a provider without holding a secret, so they are basic: `env.ANTHROPIC_MODEL`, `env.ANTHROPIC_DEFAULT_OPUS_MODEL` / `_SONNET_MODEL` / `_HAIKU_MODEL`, or the top-level `model` that `/model` sets. In a profile that uses another provider through its own `ANTHROPIC_BASE_URL`, such a key would reach every profile. To keep one per profile, set it in that profile's [overlay](#per-profile-settings-overlays) (a key the overlay sets is never taken from the profile, nor overwritten in it), or add it to `[sync] account_keys` (then no profile's value is ever copied).

- **From any profile.** Before copying anything, `mcc sync` (with an alias or `--all`) reads the settings of **every** profile and takes a key changed in one of them since its last sync into the default's `settings.json` (backed up first to `~/.claude/.mcc-backup/<timestamp>/`; written through a symlink, so your dotfiles keep it). The profiles this sync names get it right away; the others on their next sync or [auto sync](#auto-sync) (a shared secret only on their next `mcc sync`, which asks). A key changed differently in two places (two profiles, or a profile and the default) is a **conflict**: nothing is taken, and the report says how to settle it. Between a profile and the default, `--force` gives the profile the default's value (a shared secret only once you agree), or removes the key from the profile when the default dropped it; between profiles, give it the same value in each. A key removed in a profile leaves the default (and from there every profile) only once you confirm it at a terminal (a removal you decline is not asked about again while the default keeps that value): `--yes` never confirms it, and without a terminal it is skipped (`skipped (needs confirmation)`), so a profile that lost a key, or its whole `settings.json`, never empties the default. A profile with no `settings.json`, one that isn't a JSON object, or one that is a symlink to the default's own file is not read for changes at all, and one with no keys of its own (`{}`, or only account-bound and overlay keys) is never read for removals. A `settings.json` mcc wrote that you delete stays deleted, reported as a local edit, by `mcc sync` and auto sync alike; `mcc sync ALIAS --force` restores it from the default. Keys a profile's [overlay](#per-profile-settings-overlays) sets are its own and never taken.
- **Shared secrets.** `mcc sync` asks before taking one from a profile into the default (one you agree to then reaches every profile it syncs without being asked about again), and before copying one new or changed in the default's own `settings.json` or `settings.local.json` into a profile (`Sync env.TAVILY_API_KEY (shared secret) from the default to "work"?`, or `Sync env.NAME in settings.local.json (shared secret) …`, once per profile), showing the key, its category and where it comes from, never the value. A profile that already has the default's value is not asked about. `--yes` never agrees for you. Without a terminal it is skipped (the profile keeps what it has), and the sync goes on. A declined value is remembered (by hash, in the profile's sync record) and not asked about again until it changes. Removing one from the default needs no confirmation. `mcc add --clone` asks the same way for each shared secret of the default; without a terminal (or with `--yes`) it leaves them out of the new profile and says that `mcc sync ALIAS` at a terminal will offer them.
- **The report.** Each key taken from a profile, or given to one by the default, is listed with its category, where it came from and what happened, e.g. `env.CLAUDE_CODE_EXPERIMENTAL_CODE_MODE: basic · from "csdaisy" · synced`, `env.TAVILY_API_KEY: shared secret · from the default · skipped (…)`, or `conflict`, `declined earlier`, `removed`. Values never appear, in the output or in `~/.mcc/logs/mcc.log`, and `mcc diff` shows a secret's value as `<hidden>` (`<hidden, differs>` on the profile's side when it differs).
- **`--dry-run`** reports the same, asks nothing and writes nothing.
- **Auto sync** gets the default's keys into a profile the same way (a profile with its own `ANTHROPIC_BASE_URL` still gets a new setting), but never takes settings from a profile, never asks, never copies a shared secret new or changed in the default, and never writes the default's `settings.json`: that is left to `mcc sync`.
- **A default settings file that isn't valid JSON** (`settings.json` or `settings.local.json`, a trailing comma left mid-edit, say) is never copied, as its account-bound keys can't be told apart: `mcc sync` warns and leaves the profile's file as it is, auto sync too, until you fix it.
- **After upgrading.** A record from an older mcc holds a hash of the whole file only. A profile unchanged since is read key by key at once. For an edited one, when the default is also unchanged since that record, every key the profile changed or added is that profile's change (a shared secret among them is asked about, as above), and a key it lacks is never removed. When the default changed too, which side changed a key can't always be told:
  - a key only the profile has may be new there, or one the default dropped, so `mcc sync` asks once (`Take env.NAME (basic) from "csdaisy" into the default?`, one prompt per key for every profile that has the same value; never its value) and, if you agree, takes it into the default and from there every profile. With `--yes` or without a terminal it is `skipped (needs confirmation)`: run `mcc sync` at a terminal, or add the key to `~/.claude/settings.json` yourself. It waits in the profile until then, and a declined value is not asked about again until it changes. Profiles that have it with different values are a conflict;
  - a key both have with different values is a conflict, so the profile's value never reverts the default.

  The record is per key from then on.
- `settings.local.json` is still synced as a whole file: it is meant to stay local. But the default's account-bound keys never reach a profile through it either, a profile keeps its own (they are not counted as an edit), a shared secret the default's adds or changes is asked about as above (left out of what is written until you agree; auto sync leaves it out too), and `mcc diff` hides its secret values the same way.
- **Symlinks left by an older mcc.** A profile's `settings.json` or `settings.local.json` that is a symlink to the default's own file is replaced by a file, without the default's account-bound keys.

</details>

#### Auto sync

<details>
<summary>Profiles catch up with the default as they start; [sync] auto</summary>

The default profile changes many times a day, and running `mcc sync` after each change is easy to forget. With auto sync, on by default, starting a profile from its command (its launcher, `~/.local/bin/<alias>`) or with `mcc run` first catches it up with the default, then the other profiles the default changed for, as long as a half-second budget lasts (the rest wait for a later start).

It is the safe part of `mcc sync` only:

- adds and updates, three-way against the profile's sync record: **local edits are kept, and conflicts are kept and reported** (`mcc list` shows them; `mcc sync ALIAS --force` overwrites them);
- everything it replaces is backed up to `<profile>/.mcc-backup/<timestamp>-auto/` first, as with `mcc sync`. Only the 10 latest of these auto sync backups are kept per profile; backups made by `mcc sync` or `mcc link` are never removed;
- nothing is written for a profile without a sync record (a `--fresh` profile never synced) or with one that can't be read, nor when catching up would remove something (a file or symlink of yours where the default has a folder, at any depth) or would overwrite a file or MCP server of the profile that its sync record doesn't cover yet (say, after adding a `[sync] extra` path the profile already has its own way). `mcc list` marks such a profile `(held)`; run `mcc sync ALIAS` once;
- never `--prune` or `--force`, and nothing for items linked with `mcc link`.

Starting a profile stays fast and quiet. mcc keeps a fingerprint of what a catch-up depends on (the default's files the profile syncs, by size and modification time, following symlinks such as a `settings.json` from your dotfiles; its MCP servers; the sync settings; and the profile's overlay, links and sync record) and compares nothing while it is unchanged. Items a profile links, such as shared plugins, are left out of its fingerprint, so a marketplace update doesn't make it check again. The half-second budget for the other profiles starts once the starting profile is done, and a profile whose check failed is tried again after an hour, or sooner when what it depends on changes. It never waits: a profile is skipped while another mcc command holds mcc's lock. It never stops Claude Code from starting and never writes to Claude Code's stdout, so `work -p "…" | jq` is unaffected; when stderr is a terminal and something was copied, one line says so (`↻ auto sync: work 3 updated from the default`). Each run is logged to `~/.mcc/logs/mcc.log`.

`mcc list --long` shows, per profile, whether auto sync is on, when it last checked, and when it last copied something and what (`Last auto sync:  5m ago — 3 updated (skills/x/SKILL.md, …)`); `Last sync` is the last time any sync, automatic or not, copied something. `--json` has the same under `auto_sync` (`enabled`, `off_by`, `last_checked`, `last_applied`, `changed`, `held`). Each profile's record is `~/.mcc/state/<alias>/auto-sync.json`.

Turn it off for every profile, or for one:

```sh
mcc config set sync.auto false                # every profile
mcc config set profiles.lab.auto_sync false   # only lab
```

Either takes effect at once (mcc checks the settings each time); `mcc refresh-launchers` then takes the call out of the launchers. Launchers made by an older mcc don't catch up until you run `mcc refresh-launchers` once (`mcc list` and `mcc doctor` say so). Profiles that `mcc env` or `mcc exec` start, or that you start with `CLAUDE_CONFIG_DIR=… claude`, don't catch up on their own; another profile's start, or `mcc sync`, catches them up. `MCC_NO_AUTO_SYNC=1` turns it off for one run.

</details>

#### Changing settings: `mcc config`

<details>
<summary>mcc config get, set, edit and path</summary>

`mcc config` reads and changes `~/.mcc/config.toml` so you don't have to edit TOML by hand:

```sh
mcc config get usage.live                         # false (lists print one item per line)
mcc config set usage.live true
mcc config set sync.exclude plugins,mcp           # comma-separated; "" excludes nothing
mcc config set profiles.work.label "Acme (work)"  # "" removes the label
mcc config set profiles.work.color blue           # "" removes the color
mcc config edit                                   # open the file in $VISUAL or $EDITOR
mcc config path                                   # print the file's path
```

`set` accepts `sync.exclude`, `sync.extra`, `sync.auto`, `privacy.show_email` (also under its old name, `usage.show_email`), `usage.live`, `usage.login_warn_days` (1 to 14, `""` for the default 2), `usage.sort` (`name`, `five-hour`, `five-hour-reset`, `weekly`, `weekly-reset`; `""` for the default `weekly`), `launch.banner`, `profiles.ALIAS.label`, `profiles.ALIAS.color`, `profiles.ALIAS.auto_sync` and `profiles.ALIAS.api_budget_usd` (an [API-key profile](#api-key-profiles)'s monthly budget in US dollars; `""` removes it), and checks each value as the command that uses it would: an unknown sync item, a path outside the config dir, a value that isn't `true` or `false`, an invalid label or an unknown color is refused with exit 2 or 3, and the file is left unchanged. Keys that other commands manage point you to them (`mcc share`, `mcc link`, `mcc project`, `mcc default`, `mcc init --force`), and `machines.*` to `mcc config edit`. `get` reads any key, dotted as in TOML (`projects."/Users/me/app".profile`); a key that isn't set exits 1. Comments and formatting are kept.

`edit` opens a copy of the file and saves it only when it is valid mcc config (it parses, and sync items, `link` items, labels, colors, `share_group` names and [`[machines]`](#multiple-machines) entries pass the same checks); otherwise it offers to edit again, or leaves the file unchanged. mcc holds no lock while the editor is open, so other mcc commands, launches included, keep working; if one of them changes the file meanwhile, nothing is saved and your edited copy is kept next to it. `edit` also works on a file that no longer parses, so it can fix one. `get` and `path` never take the lock; `set` holds it like any other write.

A setting mcc doesn't know (a misspelled `[machine.lab]` for `[machines.lab]`, say) is not ignored silently: most commands warn about it (not the launch ones, `mcc run`, `mcc env`, `mcc exec`, `mcc devin` and the share hook, nor `mcc config get`, `set` and `path` or `mcc completions`) on stderr, with a "did you mean" for a near-miss top-level key, and says that mcc drops it the next time it saves the file. `mcc config edit` warns once it saves. `--json` output is unchanged.

</details>

#### Customizing sync

<details>
<summary>[sync] exclude and extra</summary>

In `~/.mcc/config.toml`:

```toml
[sync]
exclude = ["plugins"]          # built-in items to skip
extra = ["my-tool/config.yml"] # additional paths (relative to the config dir) to copy
auto = false                   # no auto sync when a profile starts (on by default)
account_keys = ["env.MY_ORG_KEY"]   # more account-bound settings keys: never copied
secret_keys = ["env.MY_PASSPHRASE"] # more shared-secret keys: synced only when you agree
```

`account_keys` and `secret_keys` name [settings keys](#settings-synced-key-by-key) as sync flattens them: a top-level key (`apiKeyHelper`), or `env.NAME` for a variable. Provider-tied keys that hold no secret, such as `env.ANTHROPIC_MODEL` or `model`, are basic; list them in `account_keys` (or set them in a profile's overlay) to keep them per profile.

</details>

#### Linking read-mostly items: `mcc link`

<details>
<summary>Symlink skills, agents, commands, output styles or CLAUDE.md</summary>

Clone and sync give every profile its own copy of the default's `skills/`, `agents/`, `commands/`, `output-styles/` and `CLAUDE.md`, so the copies drift apart until the next sync. **Link mode** (opt-in per item, off by default) replaces a profile's copy with a symlink to the default's, so every linking profile sees the same files with nothing duplicated:

```sh
mcc link work skills,agents            # link work's skills/ and agents/ to ~/.claude's
mcc link work                          # show which items work links
mcc link work skills --off             # give work its own copy of skills/ again
mcc add lab --clone --link skills      # clone, linking skills/ instead of copying it
```

> **Write-through:** a linked item *is* the default's. Editing it in the profile, by hand or by Claude Code (installing a skill, say), changes the default's real files, and so every other profile that links it. mcc prints this warning every time link mode is turned on.

- Turning link mode on backs up the profile's own copy first (it may hold local edits) to `<profile>/.mcc-backup/<timestamp>/`, and drops its entries from the sync record (`.mcc-sync.json`).
- `mcc sync` and `mcc diff` leave linked items alone: they are never compared, copied, pruned (not even with `--prune`) or recorded, so they never show up as behind, local edits or conflicts in `mcc list`. A sync warns when a linked item is no longer the link.
- `--off` removes only the symlink, never the default's files it points at, copies the default's item in its place, and records it so the next sync is three-way again.
- Each run is all or nothing: if a step fails, what was already changed is undone. `plugins` (see below) is applied as a separate step after the other items, so a run like `mcc link work skills plugins` that fails while sharing plugins keeps `skills` linked.
- `settings` can't be linked (each profile's `settings.json` is merged with its [overlay](#per-profile-settings-overlays)), and neither can `keybindings`, `statusline`, `hooks` or `mcp`. `plugins` is shared a different way, described next. A hand-written `link` entry that can't be linked (`link = ["settings"]`, say) is ignored: `sync`, `diff` and `list` warn about it, naming the profile and the entry, and keep syncing that item as a copy. Remove the entry with `mcc config edit`.

The setting is kept per profile in `~/.mcc/config.toml`; set it with `mcc link`, which also creates the symlinks (editing the key by hand does nothing on its own):

```toml
[profiles.work]
link = ["skills", "agents"]   # default: none
```

</details>

#### Sharing plugins: `mcc link ALIAS plugins`

<details>
<summary>CLAUDE_CODE_PLUGIN_CACHE_DIR, what is shared, trade-offs</summary>

A full copy of the default's plugin files in every profile adds up (about 88 MB per profile on one real setup). Instead, a profile can use the default's plugins directly. **`mcc add --clone` does this by default** (`--copy-plugins` gives the clone its own copy, as before); profiles made by an older mcc keep their copy until you opt in:

```sh
mcc link work plugins          # share ~/.claude/plugins with work; its own copy goes to a backup
mcc link work plugins --off    # give work its own copy of the plugins again
mcc add lab --clone --copy-plugins   # clone with a full copy of the plugins
```

**How it works.** Claude Code reads every plugin file from one *plugins root*, by default `<CLAUDE_CONFIG_DIR>/plugins`. The documented `CLAUDE_CODE_PLUGIN_CACHE_DIR` variable ([env vars](https://code.claude.com/docs/en/env-vars)) replaces that root; despite its name it is the whole root, not only the cache. mcc sets it to `~/.claude/plugins` for a sharing profile, in its launcher (`~/.local/bin/<alias>`), and in `mcc run`, `mcc exec` and `mcc env`. No symlink is made, and `~/.claude/plugins` is never moved or rewritten by mcc.

**Exactly what is shared** (checked against Claude Code 2.1.286; other versions may treat `CLAUDE_CODE_PLUGIN_CACHE_DIR` differently, see the caveat below): everything in the plugins root, which is `installed_plugins.json` (which plugins are installed, and where), `known_marketplaces.json` and `marketplaces/` (the registered marketplaces), `cache/` (the plugin files), `data/` (each plugin's persistent `${CLAUDE_PLUGIN_DATA}`), `store/`, and `synced/` (plugins synced from claude.ai, kept per account and organization). **What stays per profile:** which plugins are *enabled*, because `enabledPlugins` lives in the profile's `settings.json` (so an [overlay](#per-profile-settings-overlays) can turn a plugin on or off for one profile), plus everything outside the plugins root.

Trade-offs:

- **Verified on one Claude Code version.** The behavior above was verified on Claude Code 2.1.286; other versions may treat `CLAUDE_CODE_PLUGIN_CACHE_DIR` differently. If a sharing profile shows no plugins, `mcc link ALIAS plugins --off` gives it its own copy again (or clone with `--copy-plugins`).
- **Write-through.** Installing, updating or uninstalling a plugin or marketplace in a sharing profile does it for the default and every sharing profile. A plugin installed from one profile is installed (not enabled) everywhere; one uninstalled from one profile is gone for every profile that still has it enabled. Plugin data is shared too.
- **Only when mcc starts it.** The variable reaches Claude Code through the profile's command, its shell alias (which runs the launcher), `mcc run`, `mcc exec` and `eval "$(mcc env)"`. A profile started any other way, such as `CLAUDE_CONFIG_DIR=~/.mcc/profiles/work claude` or an IDE configured with only `CLAUDE_CONFIG_DIR`, uses its own `plugins/`, which is empty: set `CLAUDE_CODE_PLUGIN_CACHE_DIR` there as well. For a profile with its own plugins, `mcc run`, `mcc exec`, `mcc env` and launchers written by this version (`mcc refresh-launchers` updates older ones) clear the variable only when it holds `~/.claude/plugins` (mcc's own value, e.g. left by `eval "$(mcc env work)"`); a value you set yourself is left alone.
- **`sync` and `diff` leave plugins alone** for a sharing profile, like linked items: nothing under `plugins/` is copied, compared, pruned or recorded, and paths to `~/.claude/plugins/…` in its settings are not rewritten. `mcc list` counts the default's installed plugins for it.

**Moving an existing profile over is opt-in and keeps a backup.** `mcc link work plugins` moves the profile's own `plugins/` (it may hold plugins or plugin data the default lacks) to `<profile>/.mcc-backup/<timestamp>/plugins` with a rename, so nothing is copied or deleted, then rewrites the launcher and records `"plugins"` in `link`. The space is freed when you remove that backup folder; mcc prints its path and size. If a step fails, the move and the launcher are undone. Profiles whose shell alias predates launchers need `mcc refresh-launchers <alias>` once (mcc says so). `--off` moves any `plugins/` the profile has to a backup, copies the default's plugins in (paths rewritten, recorded for three-way sync), and removes the variable from the launcher. Restart the profile's running sessions after either.

</details>

#### Per-profile settings overlays

<details>
<summary>Merge rules, order, how sync keeps them</summary>

`settings.json` is copied from the default, so on its own a profile can't keep a `model`, `env`, `permissions` or `statusLine` of its own. An **overlay** fixes that: clone and every `sync` write the default's `settings.json` (paths rewritten first), then deep-merge the profile's overlay onto it. Give a profile an overlay in either or both places:

```toml
# ~/.mcc/config.toml (or `mcc config edit`)
[profiles.work.settings]
model = "sonnet"

[profiles.work.settings.env]
ANTHROPIC_DEFAULT_SONNET_MODEL = "claude-sonnet-5"
```

```json
// ~/.mcc/profiles/work/settings.mcc.json
{ "permissions": { "allow": ["Bash(npm test)"] }, "statusLine": null }
```

- **Merge rules.** Objects merge key by key, recursively. A string, number, boolean or **array** replaces the default's value whole: arrays are never concatenated, so an overlay `permissions.allow` is the profile's whole list (copy the default's entries into it to extend them). A `null` removes the key (JSON only, since TOML has no null). Overlay values are written as they are: their paths are not rewritten.
- **Order.** The default's `settings.json`, then `[profiles.<alias>.settings]`, then `<profile>/settings.mcc.json`, so the file wins where both set a key. Only `settings.json` is overlaid; `settings.local.json` is still copied as it is. The overlay needs the default's `settings.json` to merge onto: while the default has none, nothing is written and `sync` warns. `settings.json` is written as a file, even when the default's is a symlink: byte for byte when the profile gets exactly the default's, else as formatted JSON in the profile's key order.
- **Sync keeps it.** `sync` recomputes the merge every time and records the merged result in `.mcc-sync.json`, so overlay keys never show up as local edits or conflicts in `sync`, `mcc diff` (which labels the source `default/settings.json + <alias> overlay`) or `mcc list`. Changing the overlay is a change the next `sync` applies. An edit made directly in the profile's `settings.json` is a local edit until `mcc sync` takes it into the default ([key by key](#settings-synced-key-by-key)); a key changed in the default too is a conflict, and `--force` replaces it with the default's value. As with every overwrite, the previous `settings.json` is backed up to `.mcc-backup/` first.
- **Excluded settings.** When `[sync] exclude` has `"settings"`, the profile owns its `settings.json` and sync never writes it, so the overlay is not applied (`sync` warns that it is ignored). Edit that profile's `settings.json` directly instead.
- **Status line.** An overlay `statusLine` replaces the default's, the `mcc statusline` shim included, so that profile's rate limits are no longer cached. To keep the shim with a profile-specific command, leave `statusLine` out of the overlay, or exclude `settings` and use `mcc statusline install`, which wraps each profile's own `statusLine`. `mcc sync` warns when an overlay replaces the shim this way.
- `settings.mcc.json` belongs to its profile: it is never copied, pruned or backed up by sync, and a `[sync] extra` entry naming it is rejected. An overlay that isn't a JSON object, or a default `settings.json` that isn't valid JSON while an overlay is set, stops the sync before anything is written.

</details>

#### Showing account emails

<details>
<summary>[privacy] show_email</summary>

`mcc list` and `mcc usage` hide account emails by default, so their output is safe to share on screen. To show them every time, set in `~/.mcc/config.toml` (or `mcc config set privacy.show_email true`):

```toml
[privacy]
show_email = true
```

`--show-email` and `--hide-email` override it for one run. `show_email` under `[usage]`, where mcc 0.3 and earlier read it, still works: `true` there is moved to `[privacy]` the next time mcc saves the config, and `[privacy]` wins when both are set.

</details>

#### Live usage lookup (opt-in)

<details>
<summary>[usage] live = true and mcc usage --all, with the risk notice</summary>

By default `mcc list`, `mcc usage` and `mcc run` read usage only from what `mcc statusline` cached, and never read a token (`mcc usage` reads only each login's deadline timestamp, `refreshTokenExpiresAt`; see [Login expiry](#login-expiry-and-mcc-login)). To have them look usage up live with each profile's login instead, opt in:

```toml
[usage]
live = true   # read each profile's OAuth token and ask Anthropic's usage endpoint
```

The first command that looks usage up live prints a one-time disclosure on stderr and records when as `live_disclosed_at` under `[usage]` (it takes `~/.mcc/.lock` for that one write, like every command that saves the config). See [Usage limits](#usage-limits-mcc-list-and-mcc-usage) for what it sends where.

To check every account once without turning this on, run `mcc usage --all`: it looks every profile's usage up live for that run only, the default profile included, and changes nothing in the config. It reads and sends each profile's login just as `live = true` does, so it prints this risk notice on stderr **every time** it runs (with `-q` too; `--json` on stdout stays clean):

> ⚠ --all looks usage up live for every account, the default included: mcc reads each profile's Claude Code login (its OAuth access token, from .credentials.json or the macOS Keychain) and sends it to Anthropic's undocumented, rate-limited usage endpoint (https://api.anthropic.com/api/oauth/usage). Anthropic says third-party tools may not collect or intermediate Claude.ai credentials (https://code.claude.com/docs/en/legal-and-compliance), so use this at your own discretion, only with accounts you own, and never to get around usage limits. For an account whose token has expired, it also starts one tiny Claude Code session as that profile (`claude -p ok`, in a project mapped to it, else in a new empty folder), so Claude Code refreshes the token itself; that uses a little quota. Without --all, `mcc usage` reads the `mcc statusline` cache (unless `[usage] live = true`).

What `--all` finds is saved to the statusline cache (`~/.mcc/state/<profile>/usage.json`), so the next `mcc usage` without `--all`, and `mcc list` and `mcc run`, show those numbers with their age (`UPDATED`) until a window resets or `mcc statusline` caches newer ones. An account it can't read (logged out, expired token, rate limited) keeps whatever was cached. Only the percentages and reset times are saved, never the token. When a run of every account ends (without `--only`), mcc also records when, in `~/.mcc/usage-refreshed.json`: `mcc usage --json-v2` shows it as `refreshed_at` (see [JSON output](#json-output-and-its-schema-version)).

**Expired tokens.** When `--all` finds an account's access token expired (past its `expiresAt`, or rejected by the API), it lets Claude Code refresh it, then looks that account up again, and that second lookup is what the table shows and the cache keeps. mcc runs one tiny `claude -p ok` request as the profile, isolated like [`mcc login --refresh-only`](#login-expiry-and-mcc-login) (`--model haiku --max-turns 1 --tools "" --no-session-persistence --strict-mcp-config --setting-sources user` with hooks off, credential variables such as `ANTHROPIC_API_KEY` removed, output discarded), in the first existing project mapped to that profile with `mcc project set` (where `mcc run` starts it), or, for a profile no project maps to, in a new empty folder outside every project, started as that profile the way `mcc run --profile` starts it, and removed afterwards. Claude Code runs in that project as in any session there, so it sees the project's git status and `CLAUDE.md` (but only your user settings, and no tools, MCP servers or hooks). Each request is announced on stderr before it starts (with `-q` too), naming the account and the folder; it uses a little of that account's quota. mcc never sends a refresh token or calls the OAuth endpoint itself.

Nothing is started for an account that is logged out, whose login has passed its deadline (sign in again with `mcc login PROFILE`), whose token the API rejected while it is still valid, that another mcc command is refreshing (`~/.mcc/state/<profile>/refresh.lock`), or whose refresh failed in the last 30 minutes (`~/.mcc/state/<profile>/refresh-failed-at`). One run spends at most 3 minutes on refreshes, each request at most 2. An account that could not be refreshed is named on stderr with how to refresh it by hand: start it once in Claude Code with `mcc run --profile PROFILE`. Ctrl+C during a request stops the remaining ones, still prints the table, and exits 130. A failed refresh never fails the command. Plain `mcc usage` and `[usage] live = true` never start anything.

`--all` can't be combined with a profile name (`mcc usage work --all` is a usage error, exit 2), and `MCC_NO_USAGE=1` still turns usage off: no lookup and no notice. `mcc list` and `mcc run` have no `--all`; they read the cache unless `live = true`.

**Watching usage.** `mcc usage --watch SECS` keeps the table on screen and redraws it every SECS seconds until Ctrl+C, which exits 0, so a terminal window can stay open on every account's usage. Each refresh reads every profile again (one added meanwhile included) as plain `mcc usage` does: from the statusline cache unless `live = true`, so an account not in use keeps its last numbers. `mcc usage --all --watch SECS` looks every account up live at each refresh instead, prints the risk notice once, and may start a `claude -p` refresh for an expired token each time (a little quota). The interval is at least 5 seconds, and at least 60 when each refresh looks usage up live (`--all` or `live = true`; a shorter one is a usage error, exit 2), as the endpoint is rate-limited. If `live = true` is turned on while it runs, the next refresh shows the one-time live usage notice before it looks anything up, as plain `mcc usage` does. `--watch` can't be combined with `--json`, `--json-v2` or `--remote`.

The same settings look [Devin](#devin-mcc-devin)'s usage up live when the Devin CLI is signed in: with `live = true` after a one-time Devin note (recorded as `devin_disclosed_at`), and with `--all`, whose notice then gains a line naming `https://app.devin.ai/api`.

</details>

#### Devin: `mcc devin`

<details>
<summary>Starting the Devin CLI, and Devin's usage in mcc list and mcc usage</summary>

Devin is a provider mcc shows beside your Claude Code profiles. It is not a profile: it has one login, the Devin CLI's own, kept where the CLI keeps it (`$XDG_DATA_HOME/devin/credentials.toml`, else `~/.local/share/devin/credentials.toml`). mcc never signs Devin in, never moves, copies or writes that file, and has no separate sign-in or credential location for it; sign in with `devin auth login` (or `mcc devin -- auth login`).

**Starting it.** `mcc devin` runs the `devin` command (`MCC_DEVIN_BIN`, else the first on `PATH`, else `~/.local/bin/devin`, where Devin's installer links it) with your arguments as given: no `--config`, and no change to `HOME`, `XDG_*` or any other variable, so Devin starts with its default configuration (`~/.config/devin`) and its own login. Put Devin's arguments after `--` (`mcc devin -- auth status`), since mcc reads `--help`, `--version`, `-v` and `-q` before them. `--dry-run` prints the command instead. Without the Devin CLI it says how to install it (exit 1); without a login it starts anyway, with a hint. mcc never creates `~/.local/bin/devin`, and `devin` is a reserved name for profiles.

**Usage.** When the Devin CLI is signed in (its credentials file exists; nothing else is checked), `mcc list` and bare `mcc` add a `devin` row after the profiles (ACCOUNT is Devin's organization, 5H is `n/a`, WEEK its weekly quota; `--long` adds the daily window and the overage balance), and `mcc usage` adds a block under its table:

```text
# PROVIDER  DAILY           RESETS IN  WEEKLY          RESETS IN  OVERAGE  UPDATED
4 devin     █░░░░░░░░░ 12%  8h 0m      █████░░░░░ 54%  3d 4h      $3.50    12m ago
```

Devin has a daily and a weekly quota, never a 5-hour window (`DAILY` is `—` when the plan hides it), plus an overage balance in dollars, shown when it is positive. `mcc usage devin` shows Devin alone.

mcc reads it the way custats-macos's Devin provider does: it takes the session token from the top-level `windsurf_api_key` of `credentials.toml` (re-read each time, sent whole as a bearer token), asks `GET https://app.devin.ai/api/organizations` for the primary organization (else the first), then `GET https://app.devin.ai/api/<org>/billing/quota/usage` with that organization in `x-cog-org-id`, with mcc's own `User-Agent`, no redirects and a 4-second limit. A rejected token (HTTP 401/403) shows "Devin rejected the session token; run `devin auth login`", unless Devin answers that the login has no organization (`no_organizations`). A live lookup reuses the organization the last one saved; when Devin refuses that one (the Devin CLI signed in to another account, say), mcc asks for the organization again, once, and saves the new one.

That lookup sends Devin's token over the network, so it follows the [live usage](#live-usage-lookup-opt-in) settings: it runs only with `[usage] live = true` (after a one-time note) or for `mcc usage --all`, and never with `MCC_NO_USAGE=1`. Otherwise mcc shows what the last lookup saved in `~/.mcc/providers/devin/quota.json` (the numbers and the organization, never the token) with its age, or `— (not looked up; mcc usage --all looks it up)` (`mcc list` and bare `mcc` add a hint saying so after the table), and reads no token at all. Bare `mcc` never looks it up live. A failed lookup leaves the saved numbers as they were.

`mcc doctor` (or `mcc doctor devin`) checks Devin when its CLI or its login is there: the `devin` command, the login (whether it holds a token is read only with `[usage] live = true`, and the token is never shown) and how its usage is looked up. Devin's findings are warnings at most, never problems.

</details>

#### API-key profiles

<details>
<summary>Adding a profile that uses an Anthropic API key, where the key is kept, and its estimated spend</summary>

An API-key profile uses an Anthropic API key (API usage billing) instead of a Claude login. `mcc add` gives it the key through Claude Code's [`apiKeyHelper`](https://code.claude.com/docs/en/settings-reference#apikeyhelper) in the profile's `settings.json`, skips the sign-in, and marks Claude Code's first-run setup as done:

```console
$ mcc add api --fresh --api-key-stdin --budget 50 < key.txt
$ mcc add api --clone --api-key-prompt
$ mcc add api --clone --api-key-helper "op read op://Private/anthropic/key"
```

- **Where the key is kept.** With `--api-key-helper CMD`, Claude Code runs your command and mcc stores nothing. With `--api-key-stdin` (a pipe) or `--api-key-prompt` (hidden, at a terminal), mcc writes the key to a `0600` file in `~/.mcc/keys` (a `0700` directory), named after the profile's directory, when the profile is added or its key rotated, and sets `apiKeyHelper` to `cat` that file. mcc never reads it. A key is never accepted as an argument: anything containing `sk-ant-` is refused as an alias and redacted from the command line mcc logs and from argument-parsing (usage) errors. Other commands' errors (an unknown profile name, say) may still repeat a mistyped value, so never paste a key as an argument.
- **Starting it.** Its launcher, `mcc run`, `mcc exec` and `mcc env` unset `ANTHROPIC_API_KEY` and `ANTHROPIC_AUTH_TOKEN`, which would otherwise replace the profile's key.
- **Its spend.** `mcc add` installs the [mcc statusline](#status-line-mcc-statusline) in the profile's [settings overlay](#per-profile-settings-overlays), so sync never removes it or spreads it. The statusline records the cost Claude Code reports for each session. `mcc list`, `mcc usage` and bare `mcc` show API-key profiles in their own `API KEY` block, with no 5-hour or weekly window, as `est. $1.50 this month of $50.00 budget (3%)`. This is Claude Code's list-price estimate for this machine only. `--budget` (or `mcc config set profiles.ALIAS.api_budget_usd 75`) sets the budget it is compared with. In `--json`, the profile has `"auth": "api_key"` and its `usage` adds `est_cost_usd` and `budget_usd`.
- **Rotating the key.** `mcc key rotate api --api-key-stdin < new-key.txt` (or `--api-key-prompt`) replaces the key of a profile added with `--api-key-stdin` or `--api-key-prompt`, without deleting and adding it again. The new key is read the same way, never as an argument, and written over the same file in one step: the file is never missing, and a failure keeps the old key. The alias, `settings.json`, the budget and the spend recorded so far stay as they are. New sessions use the new key; a running session switches once Claude Code's `apiKeyHelper` cache expires (5 minutes by default) or when it restarts, so revoke the old key after that. The default profile, Claude-login profiles and `--api-key-helper` profiles (change the key where your helper reads it) are refused before any key is read.
- **What doesn't apply.** `mcc login` and `mcc default` refuse an API-key profile, `mcc usage --all` never refreshes one, and `mcc delete` also removes the key file mcc wrote (`--keep-auth` keeps it), never a helper's own.

mcc can't read the account's credit balance or Console spend limit: there is no API for them. [docs/api-key-profiles.md](docs/api-key-profiles.md) lists what can and can't be tracked, with sources.

</details>

#### Multiple machines

<details>
<summary>Usage of the accounts on your other machines, over SSH</summary>

If you use Claude Code on more than one machine, `mcc usage --remote` can show every machine's accounts in one view. Add each other machine to `~/.mcc/config.toml` with `mcc config edit` (`mcc config set` doesn't set these):

```toml
[machines.lab]
host = "me@lab-box"                 # what `ssh` connects to: a host, user@host, or a Host from your SSH config
mcc = "/home/me/.cargo/bin/mcc"     # optional: mcc's full path there
```

Plain `mcc usage` still shows this machine alone, since SSH slows it down. `mcc usage --remote` runs `mcc usage` on each machine over SSH and shows one table per machine after this one's, which is called `local`. Each table sits under a rule that names its machine and says when its numbers were last updated:

```text
── local · updated 30m ago ──────────────────────────────────────────────────────────────────────────────────────
# PROFILE    ALSO ON  LAST ACTIVE  LOGIN ENDS  5-HOUR  RESETS IN  WEEKLY          RESETS IN  PACE         UPDATED
1 default ★  lab      just now     unknown     —                  ██░░░░░░░░ 20%  1d 0h      ~77% unused  30m ago

── lab (me@lab-box) · updated 5m ago ────────────────────────────────────────────────────────────────────────────
# PROFILE    ALSO ON  LAST ACTIVE  LOGIN ENDS  5-HOUR  RESETS IN  WEEKLY          RESETS IN  PACE         UPDATED
1 work       local    unknown      unknown     —                  ██░░░░░░░░ 20%  1d 0h      ~77% unused  30m ago
2 default ★  —        just now     unknown     —                  ███░░░░░░░ 30%  1d 0h      ~65% unused  5m ago
```

- **The same account on several machines.** Accounts are matched by a SHA-256 of their email and organization, so the email never leaves its machine and a personal plan and a work seat on one email stay apart, and ALSO ON names the other machines each one is on. Every row of an account shows its newest numbers from any machine, and this machine saves them to its own cache when they are newer, so `mcc list`, `mcc run` and the status line show them too. A time from another machine more than a minute ahead of this machine's clock is not believed: those numbers never count as the newest.
- **Refreshing.** `mcc usage --all --remote` refreshes every machine with one live lookup per account: an account this machine has is looked up here; any other account is looked up on one machine that has it (the first, in name order, whose login hasn't run out), with `mcc usage --all --only PROFILES` there. Its notice gains a line saying so.
- **A machine that can't be read** shows `updated —` and why (unreachable, too old, no mcc found…) in its heading; the others still show, and the command still succeeds.
- **SSH.** mcc runs `ssh -o BatchMode=yes -o ConnectTimeout=10 -- HOST …` with your own SSH keys and config (it never reads `~/.ssh/config` itself), so key-based login must work without a prompt: check with `ssh HOST true`. A non-interactive SSH session may not load the PATH your login shell sets; when the heading says no mcc was found, set `mcc` to its full path. Each machine needs this version of mcc or newer.
- **What reads only this machine:** `mcc usage` without `--remote`, `mcc usage PROFILE`, `--json` (schema 1), `--only`, and `MCC_NO_USAGE=1`. `--json-v2 --remote` adds `updated_at` (this machine's own last update, from its own numbers; `null` when it has none) and a `machines` key after `profiles` (and `refreshed_at`, which every `--json-v2` has; see [JSON output](#json-output-and-its-schema-version)): `[{"name", "host", "updated_at", "error", "profiles": [...]}]`, and each profile row gains `account_id` and `also_on`. Rows keep `account` null for other machines whatever `show_email` says.

The first `mcc usage --remote` that reads other machines explains this on stderr once, and records when as `machines_disclosed_at` under `[usage]`.

The same `[machines]` entries let a profile do a task on a machine: see [Run a task on another machine](#run-a-task-on-another-machine-mcc-remote).

</details>

##### Run a task on another machine: `mcc remote`

<details>
<summary>A profile works on a server, a deployment target or a lab box that has no Claude Code</summary>

```sh
mcc remote work lab "free disk space under /var/log, then report what you removed"
mcc remote work lab --task-file deploy.md --max-turns 50 --timeout 1800
echo "check that nginx answers on port 80" | mcc remote work web -
mcc remote work lab "list failed systemd units" --json | jq -r .result
```

`lab` is a machine under [`[machines]`](#multiple-machines), set up as for `mcc usage`; `mcc` there is not used. The machine needs only sshd and a shell for your SSH user: no Claude Code, no mcc, no login.

- **How it works.** Claude Code runs on this machine, as the profile, in its documented [headless mode](https://code.claude.com/docs/en/headless) (`claude -p`), with the task on stdin. It has no tools of its own and one [MCP](https://code.claude.com/docs/en/mcp) tool, `run`, which mcc serves itself (`--mcp-config` with `--strict-mcp-config`, so no other MCP server loads). `run` runs one command on the machine through `ssh -n -o BatchMode=yes -o ConnectTimeout=10` with agent, X11 and port forwarding and Kerberos credential delegation off, no TTY, no shared connection and no `RemoteCommand`, the command as one word after `--` and the host, and returns its exit status, stdout and stderr (256 KiB of each at most); a command still running after 10 minutes is stopped here. `--allowedTools mcp__mcc-remote__run` with [`--permission-mode dontAsk`](https://code.claude.com/docs/en/permissions) and `--permission-prompts none` means Claude Code refuses any other tool without asking. Claude Code also loads only your user settings, no hooks and no saved session, and runs from a private folder under `~/.mcc/state/remote/` that mcc removes afterwards. `--permission-prompts` needs Claude Code v2.1.259 or later.
- **Before it starts**, mcc checks the machine with `ssh HOST true` the same way. If that fails it says why (no key login without a prompt, no answer in time, a shell that can't run `true`) and Claude Code doesn't start.
- **How it ended.** Claude's closing report goes to stdout (`--json`: Claude Code's whole result as JSON), then a summary on stderr: `✓ lab: success, 4 turns, $0.0420, 3 remote commands (0 failed)`, and a `refused:` line for each tool call Claude Code refused. There, `success` is how Claude Code's run ended: without an error. Whether the task itself succeeded is for Claude's report to say. Exit status: `0` when Claude Code's run finished without an error; `1` when Claude Code reports an error (such as `error_max_turns`: raise `--max-turns`, 30 by default) or its result can't be read, or the machine can't be reached; Claude Code's own status when it fails; `124` after `--timeout SECS`; `130` on Ctrl+C, `143` on SIGTERM, `129` on SIGHUP, `131` on SIGQUIT (`Ctrl+\`). An unknown profile or machine exits `2`, a host that isn't plain letters, digits and `._@:-` exits `3`, and no `claude` here exits `127`.
- **Stopping.** `--timeout`, Ctrl+C, SIGTERM, SIGHUP and SIGQUIT (`Ctrl+\`) stop Claude Code, its tool and every `ssh` they started. A command already running on the machine may keep running there: check before running the task again. Ctrl+Z suspends Claude Code, its tool and their `ssh` with mcc, and `fg` (or `bg`) resumes them; a command already running on the machine goes on there meanwhile, and the time suspended doesn't count against `--timeout`.
- **What it sends where.** mcc sends no login or token to the machine. The task goes to Claude Code on stdin, so to Anthropic as any Claude Code prompt; it never reaches mcc's log, which records only the profile, the machine and how the run ended. The commands Claude writes go to the machine over SSH, with your own key and config, as the remote user, and ssh gets only the variables it needs (`PATH`, `HOME`, `USER`, `LOGNAME`, `LANG`, `LC_*`, `TMPDIR`, `XDG_RUNTIME_DIR`, `KRB5CCNAME`, `SSH_*` but `SSH_ASKPASS*`).
- **Limits.** Whatever Claude knows (the task, the profile's `CLAUDE.md`, earlier output) can reach the machine in a command, and output from the machine can steer Claude (prompt injection): use it on machines and tasks you trust, with an SSH user that has only the rights the task needs. Claude Code can't read or change files on this machine during the run. Each command is a new SSH session, so the working directory and variables don't carry over.

This is not Claude Code Desktop's [SSH sessions](https://code.claude.com/docs/en/desktop), which install Claude Code on the remote machine, nor `claude setup-token`, which moves a credential, nor Remote Control, which runs a session here and shows it elsewhere. Every run prints this note on stderr (also in `mcc help remote`):

> ⓘ mcc remote sends no login or token to the machine. Claude Code runs here, as the profile, with no tools of its own: it can only run commands on the machine through mcc, over SSH with your own key and config, as the remote user. What Claude knows (the task, the profile's CLAUDE.md, earlier output) can reach the machine in those commands, and output from the machine can steer Claude. A command may keep running there after mcc stops.

</details>

#### Sharing sessions between profiles

<details>
<summary>Groups, organizations, what is and isn't shared, terms notes</summary>

Each profile keeps its sessions to itself unless you turn sharing on. Sharing is a per-profile setting and is **off by default**. Sharing profiles are put in groups: once two or more profiles of a group share, `claude --resume` and `/resume` in any of them list the sessions of all of them, and of no profile outside the group.

```sh
mcc share work               # turn sharing on for `work`, in the `default` group
mcc share work --group acme  # …or in group `acme`, with a store of its own
work --mcc-share             # the same, while starting `work` (the flag must come first)
mcc share work --off         # turn it off again
```

The setting is stored per profile in `~/.mcc/config.toml`:

```toml
[profiles.work]
share_sessions = true  # default: false; set it with `mcc share`
share_group = "acme"   # left out for the `default` group
```

Editing the key by hand does nothing on its own. `mcc share <alias>` does the actual work, and it is the only supported way to change the setting:

- **What is shared:** the profile's `projects/` directory, where Claude Code keeps the session transcripts `--resume` lists. It is replaced with a link to its group's store: `~/.mcc/shared/groups/<name>/projects` for `--group <name>`, else `~/.mcc/shared/projects` (the `default` group). The sessions the profile already had are moved into that store without overwriting anything. If a file of the same name with different contents is already there, the store's copy is kept and the profile's copy goes to `~/.mcc/backups/shared-projects-<alias>-<time>/`, with a warning.
- **What is never shared:** credentials (`.credentials.json`, the keychain login), the account (`.claude.json`), `policy-limits.json`, `remote-settings.json`, prompt history (`history.jsonl`), live session state (`sessions/`), `shell-snapshots/`, `file-history/` and `todos/`. Each profile keeps its own login and `CLAUDE_CONFIG_DIR`.
- **The first time sharing is turned on for a profile**, by `mcc share` or by `--mcc-share`, mcc prints this note on stderr and records when as `share_note_acknowledged_at` under `[profiles.<alias>]`:

  > ⚠ Session sharing makes conversation history available across your Claude Code accounts. Use it only between accounts you own. Don't use it to get around usage limits, and never let other people use your account or credentials — doing so can violate Anthropic's Consumer Terms (https://www.anthropic.com/legal/consumer-terms) and Usage Policy (https://www.anthropic.com/legal/aup), including the updated Usage Policy that takes effect November 12, 2026.

  After that, every `mcc share` or `--mcc-share` for that profile prints a one-line reminder instead:

  > ⚠ Session sharing is on: use it only between accounts you own, never to get around usage limits or to let other people use your account (Anthropic's Consumer Terms and Usage Policy; full note: `mcc share --help`).

- **Groups.** A profile shares in one group at a time. `mcc share <alias>` and `--mcc-share` reuse the group recorded as `share_group` (the `default` group when there is none). To move a profile to another group, run `mcc share <alias> --off`, then `mcc share <alias> --group <name>`. A group name is 1–64 letters, digits, `-`, `_` or `.`, starting with a letter or digit; `--group default` is the default group.
- **Organizations.** A work transcript (commercial terms, a customer's confidential information) resumed under a personal account goes to Anthropic under consumer terms. So `mcc share` compares the profile's account (as `mcc add` recorded it under `[profiles.<alias>.account]`, or as its `.claude.json` says now) with every other sharing profile of the group, by organization UUID, else by organization name. Claude Code gives personal plans an organization of their own, so the organization type tells them apart: Free, Pro and Max (or no organization at all) are personal, Team and Enterprise are work organizations, and an organization whose type mcc doesn't know is treated as a possible work organization.
  - Another work organization: refused, unless you pass `--allow-cross-org`.
  - An account mcc can't identify (`--no-login`, never logged in): refused the same way, so unknown never counts as "the same".
  - A work organization (or one of unknown type) and a personal or unidentified account, whichever joins: the strictest case. `--allow-cross-org` must also be confirmed at a prompt in a terminal (the default answer is no); without a terminal, and from `<alias> --mcc-share`, it is always refused.
  - A refusal changes nothing, and `<alias> --mcc-share` then exits without starting Claude Code. When `--allow-cross-org` is accepted, mcc records when as `share_cross_org_allowed_at`; `--off` clears it. Keeping work and personal profiles in separate groups (`--group`) needs no override.
- **`--off`** replaces the link with a directory of the profile's own, holding a copy of the shared sessions. The group's store stays for its other sharing profiles; mcc never deletes it, so remove it (or `~/.mcc/shared`) by hand once no profile uses it. The group stays recorded, so the next `mcc share` joins it again.
- **`mcc delete`** of a sharing profile removes only its link. The sessions stay in the store.
- **`mcc rename`** keeps sharing as it is.
- **The default profile** (`~/.claude`) can't share.
- **Caveats.** In `mcc list`, sharing profiles are marked `(shared)`, or `(shared: <group>)` in a named group (`"share_sessions": true` and `"share_group"` in `mcc list --json`), and their session counts include every sharing profile's sessions in the group. Claude Code removes old transcripts after `cleanupPeriodDays` (30 days unless set in `settings.json`): with sharing, the shortest setting among the sharing profiles applies to all of them.

**Upgrading from an older mcc:** profiles that already share keep using `~/.mcc/shared/projects`, which is now the `default` group's store: nothing is moved, and the config is not rewritten. If they mix organizations (or a work and a personal account), `mcc share` and `--mcc-share` warn on every run but never cut them off; to separate them, run `mcc share <alias> --off` (the profile keeps a copy of every shared session) and then `mcc share <alias> --group <name>`, or keep them together with `mcc share <alias> --allow-cross-org`. Existing launchers and shell aliases are left exactly as they were. `<alias> --mcc-share` needs the current launcher, and an alias that runs it. To get both, run `mcc refresh-launchers` once (or `mcc refresh-launchers work` for a single profile). `CLAUDE_CONFIG_DIR` stays the same, so logins are kept. `mcc share <alias>` works without it, and `mcc list` reminds you while a launcher is out of date (`"launcher_current": false` in `mcc list --json`).

</details>

#### Transcript disk space: `mcc transcripts`

<details>
<summary>See what sessions take on disk, and delete the ones you choose</summary>

Claude Code keeps every session under the account's `projects/` folder, and deletes one only after 30 days without use (`cleanupPeriodDays` in `settings.json`). With several accounts that adds up to gigabytes. `mcc transcripts` shows where they are:

```sh
mcc transcripts                              # accounts, the biggest projects, the last weeks
mcc transcripts --by project --account work  # or --by account, day, week, month, session
mcc transcripts --by day --since 2026-12-01
```

```text
ACCOUNT  SHARE              SIZE   DETAILS  SESSIONS  LAST
work     ██████░░░░  62%  4.2 GB    3.3 GB       304  just now
default  ████░░░░░░  38%  2.6 GB    1.4 GB       206  2d ago
```

- **DETAILS** is the part of the size that is subagent transcripts and saved tool outputs, usually most of it. The rest is the conversations.
- **What counts.** Sizes are disk space. A session counts on the day it was last active. Accounts that [share sessions](#sharing-sessions-between-profiles) are one row, counted once. Project memory and files of your own in those folders are neither counted nor deleted.
- **Filters**, the same for `clean`: `--account ALIAS` (`default` is `~/.claude`), `--project PATH|NAME` (`.` works), `--older-than 14d` (or `12h`, `2w`, `3m` for months of 30 days), `--since` and `--until YYYY-MM-DD`, `--larger-than 100MB`, `--session ID`. Different filters narrow each other; one given several times matches any of its values.
- **Scripts.** Piped, each row is a line of tab-separated fields without a header (in the overview the first field names the list). `--json` has exact bytes: `{"schema": 2, "groups": [{"name", "bytes", "details_bytes", "sessions", "last_active", …}], "by": "account", "total": {…}}`.

**Deleting.** `mcc transcripts clean` alone lets you tick projects, accounts or weeks. With filters it takes what they match. Either way it shows what would go and asks first, `no` being the default:

```sh
mcc transcripts clean
mcc transcripts clean --older-than 14d --dry-run       # preview only
mcc transcripts clean --older-than 7d --details-only   # keep the conversations
mcc transcripts clean --account work --older-than 2w --yes   # in a script
```

- **It is permanent.** There is no trash: the space is free at once.
- **A whole session** goes with its subagents, tool outputs, undo snapshots and task list, and can't be resumed or rewound any more. With **`--details-only`** the conversation stays and can still be resumed, but Claude can't open again what Claude Code had saved beside it: subagent transcripts, long tool outputs, images from MCP tools, and messages of yours too long to send in full.
- **Never deleted:** project memory, settings, logins, prompt history, sessions that are running, and sessions active in the last hour. Each session is checked again right before it is deleted.
- **Sharing accounts** lose sessions together, so naming only some of them with `--account` is refused.
- **Without a terminal** it needs `--yes` (or `--dry-run`) and a filter; `--all` stands for every session. mcc exits 1 when something could not be deleted, after deleting the rest.

</details>

#### Per-project profiles: `mcc project` and `mcc run`

<details>
<summary>mcc project set, mcc run at the limit, why there is no automatic switching</summary>

To keep a project on one account, give it a default profile and start Claude Code there with `mcc run` instead of `claude` or the profile's command:

```sh
cd ~/code/app
mcc project set work     # `mcc run` starts `work` anywhere in this repository
mcc run                  # starts Claude Code as `work`
mcc run -- --resume      # arguments after `--` go to claude
```

A project is a directory. `mcc project set` uses the top of the git repository you are in (or the current directory outside one; `--path DIR` picks another). It covers everything below it, and when projects are nested, the deepest one containing the current directory applies. Outside every project, `mcc run` starts the default profile (`~/.claude`), whose account [`mcc default`](#choosing-the-default-profile-mcc-default) switches.

**Workspace defaults.** Any folder can have a default, not only a git repository: set one on a folder that holds several projects, and every folder below it that has no default of its own inherits it. mcc looks at the current folder, then each parent folder up to `/`, and uses the first default it finds; with none, the default profile (`~/.claude`). So a subfolder's default overrides its workspace's, and `mcc project unset` on a subfolder makes it fall back to the next folder up. `mcc run` says when a default is inherited, and [`mcc here`](#which-account-applies-here-mcc-here) shows which default applies in any folder:

```console
$ mcc project set work --path ~/work      # the workspace
$ mcc project set lab --path ~/work/lab   # one project in it overrides it
$ cd ~/work/site/src && mcc run --dry-run
work
  ● would start `work` — inherited from parent folder ~/work (5h 12%, week 30% used · 48m ago)
```

`mcc run` starts the project's default. **It never switches to another account on its own.** When the project's profile is at its 5-hour or weekly limit (100% used), it shows when the limit resets and asks what to do. Waiting is preselected: it starts nothing and exits. Starting the profile anyway comes next. Other profiles are offered only when the project allows them, by name and without their usage:

```console
$ mcc project set work --allow lab
$ mcc run
  ⚠ `work` (the default for ~/code/app) is at its 5-hour limit, resets in 35m
? Wait, or start a profile? ›
❯ Wait — `work` resets in 35m
  Start `work` anyway
  Start `lab` instead
```

- **Allowed profiles:** `mcc project set work --allow lab` lets the prompt offer `lab` (repeat `--allow`, or separate names with commas). Running `mcc project set` again without `--allow` clears the list. Picking a profile other than the project's prints this note on stderr:

  > ⚠ You chose to start an account other than this project's. Use only accounts you own, and don't use several accounts to get around usage limits — doing so can violate Anthropic's Consumer Terms (https://www.anthropic.com/legal/consumer-terms) and Usage Policy (https://www.anthropic.com/legal/aup), including the updated Usage Policy that takes effect November 12, 2026.

- **`mcc run --profile NAME`** starts NAME without checking usage (`default` or `claude` for `~/.claude`). It is a one-off choice: the project's default doesn't change. Inside a project, a profile other than the project's prints the same note.
- **Without a terminal**, `mcc run` can't ask. At the limit it stops with exit code 2 and names `mcc run --profile <profile>` to start it anyway.
- **Unknown usage:** only the project profile's usage is ever fetched. If it can't be read (nothing cached for it, `MCC_NO_USAGE=1`, or, with the live lookup, offline or an expired login), that profile starts. Unknown usage never counts as being at the limit.
- **`mcc run --dry-run`** prints the project's profile on stdout and why on stderr (at its limit, that `mcc run` would ask and wait by default), and starts nothing.
- **Sessions:** Claude Code keeps sessions per profile. If you start another profile, `--resume` and `-c` there only see that profile's sessions, unless both profiles [share sessions](#sharing-sessions-between-profiles).
- **Why there's no automatic switching:** Anthropic's seat rules are worded differently for each plan, and both rule it out:
  - [Team](https://support.claude.com/en/articles/12004354-purchase-and-manage-seats-on-team-plans): "Users can't route their work through another user's account to use that user's remaining usage."
  - [Enterprise](https://support.claude.com/en/articles/13393991-purchase-and-manage-seats-on-enterprise-plans): "Users can't use another user's account to get around their own spend limits or usage limits."

  Its [Consumer Terms](https://www.anthropic.com/legal/consumer-terms) also forbid bypassing its systems or protective measures, and its [Usage Policy](https://www.anthropic.com/legal/aup), updated with effect from November 12, 2026, applies to every account. So which account to use when one is at its limit is always your call. `mcc usage`'s `PACE` column helps you make it: it reports each account's own weekly pace, and never ranks accounts or picks one.
- **`mcc list`** shows your projects under the profile table, with the profile and account each one starts with (and `← here` for the current directory). `mcc list --long` adds a `Default for` row to each profile's card, and `mcc list --json` has a `project_defaults` array per profile.
- `mcc project list` (`--json`) shows every project with its profile and allowed profiles (an `allow` array in the JSON), and `mcc project unset` removes the one that applies here (or the one given with `--path`).
- `mcc rename` updates the project defaults and allow lists that name the profile. `mcc delete` removes the project defaults naming it, and takes it off the allow lists.

- The usage it checks is the same as for `mcc usage`, described below: the statusline cache by default, so a profile at its limit is only recognized once its rate limits have been cached (or with `[usage] live = true`).

Project defaults live in `~/.mcc/config.toml`:

```toml
[projects."/Users/me/code/app"]
profile = "work"  # an mcc profile, or "default" for ~/.claude
allow = ["lab"]   # optional: other profiles `mcc run` may offer at the limit
```

</details>

#### Choosing the default profile: `mcc default`

<details>
<summary>mcc default PROFILE, mcc default --new, what moves and what doesn't</summary>

The default profile is always `~/.claude`. Plain `claude`, `mcc run` outside projects, IDEs and scripts start it. `mcc default` changes the account it is signed in to. It signs `~/.claude` out (`claude auth logout`) and in again (`claude auth login`, in the browser). mcc only runs those two commands: it never reads, copies or moves a credential.

```sh
mcc default                    # the account ~/.claude is signed in to
mcc default work               # trade accounts with `work` (asks first)
mcc default --new              # sign ~/.claude in to another account
mcc default --new --email me@acme.com --keep-as personal
```

**Trading with a profile.** `mcc default work` hands `~/.claude` the account `work` is signed in to. That account is already on this machine, so mcc shows both accounts and asks first (`-y` confirms). Then it trades: `~/.claude` signs out and in to `work`'s account, and `work` signs out and in to the account `~/.claude` had. Both accounts stay reachable. Each sign-in page is pre-filled with the account it expects (`--email`; a Claude Code without that option gets a warning and blank pages), and mcc checks that the sign-in landed on that account, in the same organization, before going on. In a terminal a mismatch offers another try. Otherwise mcc stops and prints the state it left and the command that recovers it:

- If `~/.claude` lands on the wrong account, `work` is not touched yet. Sign `~/.claude` back in with `claude auth login --email <old address>` and run `mcc default work` again.
- If `work` doesn't land on the old account, `~/.claude` already has `work`'s account and the registry already says so (below). Finish with `mcc exec work -- claude auth login --email <old address>`.

Projects whose default or allow list names `default` or `work` choose an account through that profile. Before anything signs out, mcc asks whether they follow their account, so `default` and `work` trade places in them (the default, and what `-y` does), or keep their profile (`--keep-projects`). As soon as `~/.claude` is verified on `work`'s account, mcc moves those projects, forgets the cached usage and failed-refresh mark of both profiles (`~/.mcc/state/<profile>/`), and drops what described that account under `work`: its recorded account, its label and its cross-organization sharing approval. Once `work` is verified, mcc records its new account under `[profiles.work.account]` and asks for a label (`--label LABEL`; none with `-y`).

Each profile keeps its history and sessions, so after a trade each account can resume what the other did in that profile. When the two accounts are not in the same organization (a personal plan and a work seat, or two organizations), mcc says so before asking.

**Signing in to another account.** `mcc default --new` signs `~/.claude` in to an account of your choice (`--email ADDRESS` pre-fills the page, `--sso` forces SSO). When no profile holds the account `~/.claude` is leaving, mcc first offers to keep it as a new profile: `mcc add ALIAS --clone`, signed in to that account, before `~/.claude` signs out. `--keep-as ALIAS` names it. `-y` alone signs the account out of this machine. If `--email` names a profile's account, or the account you sign in to turns out to be a profile's, mcc offers the trade instead, as `mcc default PROFILE` does. Landing on the account `~/.claude` already had stops with nothing else changed. A profile counts as holding an account only while it is signed in to it. If `~/.claude` is signed in to an Anthropic Console account, mcc warns that signing out removes it (no profile can keep it) before asking. If Claude Code can't say which account `~/.claude` is signed in to, mcc refuses, since it can't tell what signing out would lose. `--email` needs a Claude Code whose `claude auth login` has that option (exit 2 otherwise).

Refused before anything signs out:

- `mcc default default` (or `claude`): `~/.claude` is the default already (exit 2).
- A profile that is signed out, signed in to the same account as `~/.claude`, or signed in to an Anthropic Console account (API billing, which Claude Code keeps outside the profile's directory).
- An [API-key profile](#api-key-profiles), or a `~/.claude` whose `settings.json` gives Claude Code a key (`apiKeyHelper` or `env.ANTHROPIC_API_KEY`): neither has a Claude account to trade (exit 2).
- A session-sharing profile that would end up sharing across organizations with the account it receives. Stop sharing first with `mcc share work --off`.
- No terminal and no `-y` (exit 2).

mcc runs `claude` for these steps without the credential variables (`ANTHROPIC_API_KEY`, `CLAUDE_CODE_OAUTH_TOKEN`…), so it sees and changes each profile's stored login. Even plain `mcc default` asks `claude auth status`.

What doesn't change: every profile keeps its directory, setup, history and sessions. `~/.claude` stays the setup `mcc sync`, auto sync and `mcc add --clone` copy from. Close running Claude Code sessions of the profiles involved first: a sign-out ends their login. IDEs and sessions still running pick up the new account when they start again. `mcc list`, `mcc usage` and `mcc` mark `~/.claude` with ★, and `is_global_default` in `--json` and `--json-v2` is `true` for `default` only.

mcc 0.7.0 to 0.9.x made `mcc default PROFILE` a pointer instead: `default_profile` in `~/.mcc/config.toml` and a `claude` function in your rc file (`# >>> mcc:default >>>`) that started another profile. The next mcc command removes both, together, and says so once. Plain `claude` (in new shells) and `mcc run` then start `~/.claude` again. `mcc doctor` reports a leftover pointer or rc block, with `mcc default` as the fix.

</details>

#### Using a project's profile everywhere: `mcc env` and `mcc exec`

<details>
<summary>eval "$(mcc env)", direnv, mcc exec --all</summary>

`mcc run` only covers Claude Code started through it. `mcc env` prints the shell line that points `CLAUDE_CONFIG_DIR` at the profile `mcc run` would start here (the project's default, else the default profile), so plain `claude`, IDE extensions and scripts use it too. A second line sets `MCC_PROFILE=default` for the default profile and clears it for any other, which tells tools that `~/.claude` was chosen on purpose:

```sh
eval "$(mcc env)"        # this shell now uses the project's profile
mcc env work             # export CLAUDE_CONFIG_DIR='/Users/me/.mcc/profiles/work'
mcc env default          # unset CLAUDE_CONFIG_DIR; export MCC_PROFILE=default (~/.claude)
mcc env | source         # fish: set -gx CLAUDE_CONFIG_DIR '/Users/me/.mcc/profiles/work'
```

The shell is `--shell zsh|bash|fish`, else bash inside a direnv `.envrc`, else your `$SHELL` (pass `--shell bash` when evaluating it in another shell than your login shell). Paths are single-quoted, so spaces and quotes in them are safe. It never checks usage and writes nothing but its log entry in `~/.mcc/logs/mcc.log`; the choice stays the one you made with `mcc project set`, and naming a profile other than the project's prints the same note as `mcc run --profile`.

**With [direnv](https://direnv.net/)**, the project's profile applies whenever you `cd` into it. Put this in the project's `.envrc`, then run `direnv allow`:

```sh
eval "$(mcc env)"
```

direnv evaluates `.envrc` with bash (fish users included), and `mcc env` prints the bash form there. Leaving the directory restores the previous `CLAUDE_CONFIG_DIR`. `mcc project set` later changes what the `.envrc` prints, after `direnv reload`.

`mcc exec` runs any command with a profile's `CLAUDE_CONFIG_DIR`, which makes Claude Code's own [plugin](https://code.claude.com/docs/en/plugins/cli-reference) and [MCP](https://code.claude.com/docs/en/mcp) commands work per profile:

```sh
mcc exec work -- claude mcp list                         # as `work`; exits with the command's status
mcc exec --all -- claude plugin marketplace update       # once per profile, the default first
```

With `--all`, each profile's output comes under its name followed by its exit status, and mcc exits 0 only if the command succeeded everywhere (else with the first failing status). A command that can't be found counts as exit 127 (126 when it can't be run), and Ctrl+C stops at the current profile. mcc holds no lock while the command runs, so the command may run mcc itself.

</details>

#### Accounts, organizations, labels and colors

<details>
<summary>Recorded accounts, --email and --sso, labels, colors</summary>

After `mcc add` logs a profile in, it records the account under `[profiles.<alias>.account]` in `~/.mcc/config.toml`: its email, Claude Code's account UUID, and its organization's name and UUID, each when Claude Code reports it. If another profile (the default included) is already logged in to the same account in the same organization, `mcc add` warns: profiles on one account share its usage limits, so this is usually a mistake. The same login in another organization, such as a personal plan and a work seat, has limits of its own, so it only gets a note. It then asks for an optional label, such as `personal` or the account's organization; `--label LABEL` sets it without asking, and `-y` or a non-interactive run skips it.

`--email ADDRESS` and `--sso` are passed to `claude auth login`: the first pre-fills the address on the sign-in page, the second forces the SSO flow (`mcc add work --clone --email me@acme.com --sso`). mcc checks that `--email` looks like one address but never echoes it: its messages and errors leave it out, and the command line recorded in `~/.mcc/logs/mcc.log` has `<redacted>` in its place. Once the profile is signed in, its account email, usually the same address, appears in `mcc add`'s output and in `mcc.log`, as for any profile, and for a profile other than the default it is recorded under `[profiles.<alias>.account]` in `config.toml`. A profile signed in with an Anthropic Console account (API usage billing) gets a warning: Claude Code stores a Console sign-in outside the profile's directory, so profiles don't keep it separate. The profile is still added; to use a Claude subscription in it instead, run `ALIAS auth login --claudeai`. mcc tells a Console sign-in by what `claude auth status` reports (`apiKeySource` is `/login managed key`). When `mcc add` creates a missing `~/.claude` while Claude Code is already signed in there, it keeps that login, so `--email` and `--sso` go unused, with a warning; if `claude auth status` can't say whether it is signed in, mcc doesn't sign in either, and says to run `claude` or `mcc login default`.

```toml
[profiles.work]
label = "Corp (work)"
color = "blue"

[profiles.work.account]
email = "work@corp.com"
organization = "Corp"
organization_uuid = "…"
recorded_at = "2026-10-20T09:00:00+02:00"
```

`mcc list` shows the label in its `ACCOUNT` column, else the organization; `--long` shows the organization in its `Account` row and adds `Organization ID` and `Label` rows, and `--json` has `organization`, `organization_uuid` and `label` per profile. What the profile's `.claude.json` says now wins over what was recorded. Profiles added before mcc recorded accounts, or with `--no-login`, have no `account` table and show only what `.claude.json` says.

A profile can also have a `color`, so the account in use is obvious at a glance: one of `black`, `red`, `green`, `yellow`, `blue`, `magenta`, `cyan` or `white` (`mcc add --color COLOR`). `mcc list` shows the profile's name in it (the `NAME` column, the project table and the `--long` card, which adds a `Color` row), `mcc run` names the profile it starts in it, followed by its label (``starting `work` (Corp (work)) — …``), and `mcc statusline --prefix` colors its segment, which also carries the label: `[work · Corp (work)]`. `--json` has `color` per profile (`null` when unset and for the default profile). Colors are left out with `--no-color`, `NO_COLOR`, or when the output isn't a terminal; the status line is the exception to the last rule, since Claude Code reads it through a pipe and renders the colors itself. As in `mcc list`, a label that contains an email is left out of `mcc run` and the status line while emails are hidden. To change either on an existing profile:

```sh
mcc config set profiles.work.label "Corp (work)"   # "" removes it
mcc config set profiles.work.color green           # "" removes it
```

</details>

##### Launch banner (opt-in)

<details>
<summary>[launch] banner = true, one line on stderr at each start</summary>

With `[launch] banner = true` (`mcc config set launch.banner true`), starting a profile from its command (its launcher, `~/.local/bin/<alias>`) or with `mcc run` prints one line on stderr naming it: its name in its color, its label, and the 5-hour and weekly usage `mcc statusline` (or the last `mcc usage --all`) cached, e.g. `▶ work · Acme · 5h 42% · week 18%`. Parts that aren't known are left out, and labels are shown as `mcc run` shows them. It is off by default. The banner is printed only when stderr is a terminal (and not with `mcc run --quiet`), and never on stdout, so `work -p "…" | jq` sees only Claude Code's output. Starting a profile stays fast and offline: the banner reads only `~/.mcc/config.toml` and the usage cache, never the network, a token or the Keychain, even with `[usage] live = true`, and `MCC_NO_USAGE` leaves the usage out. Launchers include the banner call only while it is on, so a plain launch with the banner off runs nothing but Claude Code. After turning it on, run `mcc refresh-launchers` once so existing launchers show it (profiles added later get it straight away; `mcc doctor` says which launchers lack it); after turning it off, `mcc refresh-launchers` takes the call out again (a launcher that still has it just prints nothing). `mcc config set launch.banner` reminds you.

</details>

#### Usage limits: `mcc list` and `mcc usage`

<details>
<summary>Columns, bars, data sources, JSON fields, unavailable reasons</summary>

The `5H` and `WEEK` columns of `mcc list` show how much of each account's 5-hour and weekly limit is used, and how long until it resets, for every profile including the default. The table keeps to what fits 120 columns: `NAME`, `ACCOUNT` (the profile's label, else its organization; the email comes first only when [emails are shown](#showing-account-emails), and a long cell is cut with `…`), `5H`, `WEEK`, `LAST USED` and `SYNC`. Bars shrink when the terminal is narrower than the table:

```console
# NAME       ACCOUNT   5H                     WEEK                   LAST USED  SYNC
1 default ★  Acme      ████░░░░░░ 42% (2h)    ██░░░░░░░░ 18% (3d)    just now   —
2 work       personal  █████████░ 85%! (35m)  ██████████ 96%!! (3d)  2h ago     ✓
3 lab        —         —                      —                      1d ago     3 behind
```

`mcc list --long` has the rest: the command, the organization, the counts of skills, agents, commands, plugins, MCP servers and hooks, the size, and how old cached usage is. It spells usage out (`5h usage: ████████░░░░░░░░░░░░ 42% (resets in 2h 14m)`, `Usage updated: 12m ago (statusline cache)`), or says why there is none (`Usage: — (no recent usage cached; run /usage in Claude Code)`).

`mcc usage` shows only usage, as a compact table with one row per profile: for each window a bar with the percent used, the time until it resets, and the reset time in your local time zone. `mcc usage work` shows one profile (`mcc usage default` for `~/.claude`); an unknown name is a usage error (exit 2). Account emails are hidden by default, so the output is safe to share on screen; `--show-email` adds an `ACCOUNT` column for one run, and `show_email = true` under `[privacy]` in `~/.mcc/config.toml` shows it every time (`--hide-email` then hides it again). The same setting applies to `mcc list`. `mcc usage --all` looks every account's usage up live for that run instead of reading the cache, with a risk notice each time, and saves what it finds to the cache for later runs (see **Live lookup** below).

```console
$ mcc usage
# PROFILE    LAST ACTIVE  LOGIN ENDS  5-HOUR           RESETS IN                  WEEKLY            RESETS IN                 PACE         UPDATED
1 default ★  12m ago      27d 3h      ████░░░░░░ 42%   2h 14m (Sat Oct 10 16:00)  ██░░░░░░░░ 18%    3d 4h (Wed Oct 14 00:00)  ~67% unused  12m ago
2 work       just now     unknown     █████████░ 85%!  35m (Sat Oct 10 14:21)     ██████████ 96%!!  3d 4h (Wed Oct 14 00:00)  on pace      just now
3 lab        16d ago      1d 4h       — (no usage cached; run /usage)
  ⚠ Login for 'lab' expires in 1d 4h (Sun Oct 11 16:00) — run `mcc login lab` to renew it
```

`LAST ACTIVE` and `LOGIN ENDS` are explained under [Login expiry](#login-expiry-and-mcc-login).

- **The row order.** Rows are sorted by weekly usage, least to most, so the account with the most headroom leads — `--sort` orders them by `name` (alphabetical), `five-hour` or `weekly` (percent used, least to most), or `five-hour-reset` / `weekly-reset` (the window that resets soonest first), for that run; `mcc config set usage.sort ORDER` changes the default order the same way (`""` back to `weekly`). A profile missing the order's value — no such window, or no reset time for it — keeps its row and sorts last; [Devin](#devin-mcc-devin)'s row is appended after the table and never takes part. `--json` prints the rows in the same order.

- **Where it comes from (default).** The rate limits [`mcc statusline`](#status-line-mcc-statusline) caches in `~/.mcc/state/<profile>/usage.json` while you use Claude Code. No token is read (`mcc usage` reads only each login's expiry timestamps; see [Login expiry](#login-expiry-and-mcc-login)) and nothing touches the network. `UPDATED` (and `· 12m ago` in `mcc run`) is how old the cached numbers are; the last `mcc usage --all` saves to the same cache. A window whose reset time has passed is obsolete and shown as `—`. A profile with nothing current cached (an idle profile, a Team or Enterprise seat that reports no rate limits, or no `mcc statusline install` yet) shows `—` and a hint to run `/usage` inside Claude Code.

- **Reading the bars.** Each bar is the share of the limit used. `!` after the percent marks 80% or more and `!!` 95% or more. In a colour terminal the bar is also green, yellow (80%+) or red (95%+), but the markers carry the same meaning, so nothing depends on colour alone (`--no-color`, `NO_COLOR`, or piped output).
- **Weekly pace.** `PACE` says whether each account, using its weekly allowance at the rate it has so far this week, uses all of it by the weekly reset: `on pace`, or about how much would go unused, such as `~47% unused` (38% used with 5 of the 7 days gone comes to about 53% by the reset). It comes from that account's own weekly percent and reset time alone, as of when they were measured (the cached numbers' `UPDATED` time, or now for a live lookup), so you can plan your work across accounts; it never compares accounts, changes the row order or picks one. `—` when it can't be told: no weekly window, no weekly reset time, or less than 6 hours of the week gone. [Devin](#devin-mcc-devin)'s and API-key profiles' rows have no pace.
- **Narrow terminals.** When the output would not fit the terminal's width, bars shrink (`mcc usage` first drops the absolute reset time, keeping the time until the reset, then shrinks its bar in the same 10/5/0 steps as the `mcc list` table; with cached usage, the `UPDATED` column goes before the 5-cell bar does, so the table fits 80 columns, and `LAST ACTIVE` and `LOGIN ENDS` always stay). Weekly model limits (`FABLE`) and usage credits (`CREDITS`) are columns of the table after `WEEKLY`, and the weekly pace (`PACE`) follows its `RESETS IN`; when the table would need a narrower bar or lose its `UPDATED` column to fit them, they move to blocks under it (`PACE` first, so it never pushes the others out): the limits and credits in one that keeps its own `UPDATED` column whenever it fits, 80 columns included, and the pace in a `PROFILE  PACE` one. A profile without usage keeps its saved limits and credits in that block either way. From 80 columns up a compact bar always stays, even if the `mcc list` table has to wrap; below 80 columns bars disappear (leaving just the percent, such as `42%`) when nothing fits. Set `COLUMNS` to override the detected width. Piped output gets full-size bars unless `COLUMNS` is set, and `--json` never has bars or colour.
- **Live lookup (opt-in: `[usage] live = true`, or one run of `mcc usage --all`).** mcc reads each profile's own Claude Code login (`<config dir>/.credentials.json`, or on macOS the login Keychain item Claude Code created for that config dir, under your login name: `$USER`, or the system's name for your user when `USER` is unset, as under launchd or cron) and asks Anthropic's usage endpoint (`https://api.anthropic.com/api/oauth/usage`, the one behind Claude Code's `/usage` screen). It is off by default: Claude Code's [legal and compliance page](https://code.claude.com/docs/en/legal-and-compliance) says developers may not collect or intermediate Claude.ai credentials, and the endpoint is **undocumented**, rate-limited and may change; when it does, mcc shows "unavailable" rather than failing. With `live = true`, the first live lookup prints a one-time disclosure; `mcc usage --all` prints its risk notice every time it runs.
- **Never fatal.** If usage can't be determined (nothing cached; or, live: logged out, expired login, offline, API error), the profile shows `—` or `unavailable` with the reason (in `mcc usage` and `mcc list --long`), and the command still exits 0. Live requests run in parallel with short timeouts (2 s to connect, 4 s total).
- **Tokens stay private.** With the live lookup, the access token is only sent to that endpoint, for its own profile. It is never printed, logged, or written anywhere. mcc never refreshes a token itself (it never sends a refresh token or calls the OAuth endpoint): if an access token has expired, start the profile in Claude Code once (`mcc run --profile work`, …) and it refreshes itself, or let `mcc usage --all` start one tiny Claude Code session for it (see [Live usage lookup](#live-usage-lookup-opt-in)); a login past its deadline needs [`mcc login`](#login-expiry-and-mcc-login).
- **Turn it off** with `mcc list --no-usage` or `MCC_NO_USAGE=1` (which also applies to `mcc usage` and `mcc run`); usage then shows `—` and nothing reads the cache, the network or the keychain.

In `mcc list --json`, every profile has a `usage` object. `mcc usage --json` prints one object per profile with `name`, `command`, `is_default`, `account` (`null` when logged out, or when emails are hidden, as they are by default since v0.2.0; scripts that read `account` need `--show-email` or `[privacy] show_email = true`) and the same `usage` object. `mcc list --json` and `--json-v2` keep `account` the same way: `null` while emails are hidden, as are an `organization` and a `label` that contain an email (personal plans' organizations are named after it); the fields are never left out:

```json
"usage": {
  "status": "ok",
  "reason": null,
  "five_hour": { "percent": 42.0, "resets_at": "2026-10-10T16:00:00Z" },
  "weekly":    { "percent": 18.0, "resets_at": "2026-10-14T00:00:00Z" },
  "source": "cache",
  "updated_at": "2026-10-10T11:48:00Z"
}
```

`status` is `ok` or `unavailable`. `five_hour` and `weekly` are `null` when there is no data (`resets_at` can be `null` too). `source` is `cache` (the statusline cache), `live` (`[usage] live = true` or `mcc usage --all`) or `null` (not looked up); `updated_at` is when the numbers were cached, by the statusline or the last `mcc usage --all` (`null` for live lookups). When `status` is `unavailable`, `reason` is one of:

| `reason` | Meaning |
|---|---|
| `not_logged_in` | no Claude Code OAuth login found for the profile |
| `token_expired` | the stored login has expired, or the API rejected it (HTTP 401); start the profile to refresh it (`mcc usage --all` lets Claude Code refresh it first, and shows this only when that didn't work) |
| `unauthorized` | the API refused the token (HTTP 403), e.g. a login without the profile scope; for [Devin](#devin-mcc-devin)'s row, Devin rejected its session token (HTTP 401 or 403): run `devin auth login` |
| `rate_limited` | HTTP 429 (Claude Code profiles; Devin's HTTP 429 shows as `http_error`) |
| `network` | offline, timeout, or connection failure |
| `http_error` | any other HTTP status |
| `parse_error` | the response wasn't the expected JSON |
| `disabled` | not fetched (`--no-usage` / `MCC_NO_USAGE`) |
| `no_data` | nothing current in the statusline cache: never cached, or every cached window has reset since; run `/usage` in Claude Code |
| `not_looked_up` | [Devin](#devin-mcc-devin) only: nothing current from an earlier lookup (none saved, or every saved window has reset since) and none made now (`[usage] live` is off, or bare `mcc`, which never looks Devin up); `mcc usage --all` looks it up |
| `no_organizations` | Devin only: the Devin login has no organization; pick one at app.devin.ai |
| `missing_token` | Devin only: Devin's `credentials.toml` holds no session token; run `devin auth login` |
| `permission_denied` | Devin only: Devin's `credentials.toml` can't be read (permission denied) |
| `decode_failed` | Devin only: Devin's `credentials.toml` is not text, or can't be read for another reason (e.g. the path is a directory) |
| `missing_quota` | Devin only: Devin's quota response had neither a daily nor a weekly window |

The other reasons only come from the live lookup, except Devin's `not_looked_up`.

</details>

#### Login expiry and `mcc login`

<details>
<summary>LAST ACTIVE, LOGIN ENDS, the warning, and renewing a login</summary>

A Claude Code login lasts about 30 days from its last sign-in, and using the account doesn't extend it: an account you rarely use simply stops working one day and asks you to `/login` again. `mcc usage` shows this coming:

- **`LAST ACTIVE`** is when the profile was last used for a conversation: the newest of its prompt history (`history.jsonl`) and its transcripts (`projects/**/*.jsonl`). `.claude.json` and the credentials don't count, since they change without the account being used. A profile that shares its sessions (`mcc share`) counts only its own history, not the group's transcripts. `unknown` when there is neither.
- **`LOGIN ENDS`** is the time left before the login needs a new sign-in (Claude Code's `claudeAiOauth.refreshTokenExpiresAt`), `expired` once it has passed, or `unknown`.
- **The warning.** After the table, one line on stderr per profile whose login ends within `[usage] login_warn_days` (2 days by default), naming it and how to renew it: ``⚠ Login for 'work' expires in 1d 4h (…) — run `mcc login work` to renew it`` (or ``has expired — run `mcc login work` to sign in again``). Profiles further out get no warning. Set the window with `mcc config set usage.login_warn_days 5` (1 to 14 days, since a fresh sign-in lasts about 30; `""` goes back to 2). A profile whose last `mcc usage --all` on this machine failed for want of a login (`not_logged_in`, `token_expired` once Claude Code couldn't refresh it, or `unauthorized`) gets a line too, ``⚠ 'work' failed its last lookup on this machine (not logged in) — run `mcc login work` to sign in again``, while its row shows numbers cached earlier or taken from [another machine](#multiple-machines); a later `mcc usage --all` that works, a `mcc login` that works, or numbers the status line caches here after the failure clear it.
- **What it reads.** Plain `mcc usage` reads one timestamp from each profile's `.credentials.json`, the login deadline `refreshTokenExpiresAt`, into a structure that has no other field, so no token (nor the access token's `expiresAt`) is ever held, and nothing goes over the network apart from SSH to the [other machines](#multiple-machines) you list, which carries no token. `mcc login PROFILE --refresh-only`, and `mcc usage --all` for an account whose token it finds expired, additionally read the access token's `expiresAt`. The macOS Keychain is read for them only where the live lookup may read it anyway (`[usage] live = true`, `mcc usage --all`); when both have one, the later deadline wins. Each such read, and a `mcc login` that worked, saves the Keychain item's own deadline to `~/.mcc/state/<profile>/login.json` (replacing the one saved before, even a later one, and dropped when the item is gone), and plain `mcc usage` weighs that saved deadline the same way, without running `security`: an old `.credentials.json` Claude Code no longer updates doesn't warn when the Keychain's login is newer, and a Keychain-only login shows its deadline and warning. Until a live read has saved one, a Keychain-only login shows `unknown`, and a hint suggests `mcc usage --all`. `MCC_NO_USAGE=1` reads nothing (`unknown`).
- **JSON.** `mcc usage --json` (and `--json-v2`) adds to each profile, after `usage`: `last_activity` (RFC 3339 or `null`), `login_expires_at` (RFC 3339 or `null`), `login_expires_source` (`credentials_file`, `keychain` or `null`) and `login_warning` (`true` inside the warning window). Such a profile, as above, also has `local_reason` (that failure's code), left out otherwise. Existing fields are unchanged.

**Renewing: `mcc login PROFILE`** (also `mcc renew PROFILE`; `default` or `claude` for `~/.claude`) runs `claude auth login` for that profile, attached to your terminal: sign in in the browser with the same account. Nothing is logged out or reset first, and `~/.mcc/config.toml` isn't touched. mcc reads the login's deadline before and after (from `.credentials.json` and the macOS Keychain; timestamps only, and it says when it reads the Keychain) and reports success only when the new deadline is later than before and outside the warning window, so a sign-in that left the old login in place is reported as a failure (exit 1). If Claude Code records no deadline, before or after, it says the sign-in worked but the expiry is unknown (exit 0); a deadline that was known before but can't be read after the sign-in is a failure (exit 1), suggesting `mcc login PROFILE` again or `mcc usage --all`. Signing in to another account or organization than before is a failure too, naming both, and it is recorded as an account switch, as `mcc default` records one: the profile's usage export and cache go, and the status-line shim writes nothing for its sessions started before (see [Usage export for other apps](#usage-export-for-other-apps-mccshareusage)). The same account again records nothing. For a profile that shares its sessions, mcc checks the group again with the new account and fails if its sessions would now be shared across organizations, suggesting `mcc share PROFILE --off`. Ctrl+C during the sign-in exits 130.

```console
$ mcc login work
  ● signing `work` in again: Claude Code opens the sign-in page; use the same account
  …
  ✓ Login for `work` renewed: it now runs out in 29d 23h (Tue Nov 10 12:00)
```

**`--refresh-only`** skips the browser: mcc runs one tiny `claude -p` request as the profile (`--model haiku --max-turns 1 --tools "" --no-session-persistence --strict-mcp-config --setting-sources user` with hooks off, in a new empty directory, output discarded, stopped after 2 minutes) so that Claude Code refreshes the access token itself. mcc reads the access token's `expiresAt` (a timestamp, never the token) to know whether Claude Code would refresh now, never sends or refreshes a token itself, and variables that would make Claude Code use another credential (`ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`, …) are removed for it. It spends a little quota, makes no request while the access token is still valid (it lasts about 8 hours; Claude Code refreshes it 5 minutes before it ends), and usually does **not** move the login deadline, because a token refresh keeps it. Then it says "access token refreshed but login deadline unchanged" and exits 1: `mcc login PROFILE` is the way to renew. It holds the profile's `~/.mcc/state/<profile>/refresh.lock` while it runs, as `mcc usage --all` does when it refreshes an expired token, so the two never refresh one profile at once (the second says "a refresh of `PROFILE` is already running").

</details>

#### Status line: `mcc statusline`

<details>
<summary>Install, the shim, what it caches</summary>

Opt-in. Claude Code passes the session's 5-hour and weekly rate limits (`rate_limits.five_hour` and `rate_limits.seven_day`, each with `used_percentage` and `resets_at`) to its [status-line command](https://code.claude.com/docs/en/statusline) on stdin. `mcc statusline` is a small shim for that slot: it records them per profile, without reading any login, and can show which profile you're in.

```sh
mcc statusline install            # wrap your statusLine in ~/.claude/settings.json
mcc statusline install --prefix   # …and start it with the profile's name, e.g. [work], or [work · Acme] with a label
mcc statusline install --all-profiles   # …in every subscription profile too, each keeping its own statusLine
mcc statusline uninstall          # put the previous statusLine back (in every profile)
```

- **Install writes to the default profile.** Apart from `mcc add` creating a missing `~/.claude`, and `mcc sync` taking [settings changed in a profile](#settings-synced-key-by-key) into `~/.claude/settings.json` (backed up to `~/.claude/.mcc-backup/<timestamp>/` first), `install` and `uninstall` are the only mcc commands that change your default profile's settings. A symlinked `settings.json` (from a dotfiles manager, say) stays a symlink: its target is written. It copies `~/.claude/settings.json` to `~/.mcc/backups/settings.json.default.<timestamp>` first, records your current `statusLine` in `~/.mcc/state/default/statusline.json`, and sets `statusLine` to `mcc statusline` (keeping its other fields, such as `padding`). Running it again changes nothing: the shim is never wrapped twice. `--prefix` on an installed shim only switches the prefix.
- **Profiles.** Profiles get the shim with their settings on the next `mcc sync` (e.g. `mcc sync --all --only settings`), unless their [settings overlay](#per-profile-settings-overlays) sets a `statusLine` of its own, which wins. When `[sync] exclude` has `"settings"`, profiles never receive the default's settings, so `install` offers to add the shim to each profile's own `settings.json` (with a backup, and that profile's own `statusLine` recorded in `~/.mcc/state/<alias>/statusline.json`); `--yes` adds it without asking, and without a terminal it is skipped with a hint.
- **Every profile at once.** `install --all-profiles` puts the shim in the default and in each subscription (OAuth) profile's own `settings.json` straight away, whether its settings are synced or not, the same way: a backup first, that profile's own `statusLine` recorded in `~/.mcc/state/<alias>/statusline.json` and still run and printed by the shim, and no change on a second run. A profile with no `statusLine` of its own whose settings are synced records none: it follows the default's previous one, as after `mcc sync`. Passing it is the consent, so nothing more is asked. It skips API-key profiles (`mcc add` puts the shim in their [settings overlay](#per-profile-settings-overlays)) and profiles whose overlay sets a `statusLine` of its own (`mcc sync` would put that back), and says so. Fresh numbers for every profile are what let `mcc usage` and other local apps show each account's usage without a network request.
- **Offered once.** When the shim is missing from the default or a subscription profile, `mcc doctor` (after its report) and `mcc add` (after creating a profile) ask once, at a terminal, whether to install it in every profile, `no` being the default. The answer is kept in `~/.mcc/config.toml` as `[statusline] all_profiles = true` or `false` (with `all_profiles_answered_at`), and neither asks again. Without a terminal, with `--json`, with `mcc add -y` or with `mcc doctor PROFILE`, nothing is asked and nothing recorded. After a yes (or `install --all-profiles`), a profile you add later gets the shim too, and `mcc add` says so; `uninstall` records a no, so it stops. To be asked again, delete the `[statusline]` lines with `mcc config edit`.
- **On every refresh** Claude Code runs the shim with the session's JSON on stdin. The shim works out the profile from `CLAUDE_CONFIG_DIR`, which Claude Code passes on to the status-line command (unset means the default profile), saves the rate limits to `~/.mcc/state/<profile>/usage.json` (and the [usage export](#usage-export-for-other-apps-mccshareusage), `~/.mcc/share/usage/<profile>.json`; neither for a session started before the profile's account changed: `mcc default`, `mcc login` onto another account, an in-session `/login`), runs your previous `statusLine` command with the same stdin and `CLAUDE_CONFIG_DIR`, and prints its output (after `[<profile>] ` with `--prefix`, or `[<profile> · <label>] ` when the profile has a [label](#accounts-organizations-labels-and-colors), in the profile's color unless `NO_COLOR` is set). A profile that got the shim through sync runs the default's previous command, with paths rewritten as sync rewrites them. The shim never takes mcc's lock, never writes `~/.mcc/config.toml` or the log, and a failure to cache never blanks the status line.
- **Uninstall** restores the recorded `statusLine` (or removes it, if there was none) in the default profile and in every profile where the shim is set, backing each file up first. A `statusLine` you changed by hand since is left alone, with a warning. `uninstall --all-profiles` does the same (uninstall always covers every profile; the flag mirrors `install`'s).
- **Limits of the data.** Claude Code sends rate limits only to Pro and Max subscribers, and only after a session's first response. A profile you don't use keeps its last values, so check `updated_at`. A `statusLine` in a project's own `.claude/settings.json` overrides the user one, so the shim doesn't run (or cache) in such projects:

```json
{
  "profile": "work",
  "updated_at": "2026-10-20T10:00:00Z",
  "five_hour": { "used_percentage": 23.5, "resets_at": 1792500000 },
  "seven_day": { "used_percentage": 41.2, "resets_at": 1792900000 }
}
```

`mcc rename` moves a profile's `~/.mcc/state/<alias>/` with it and `mcc delete` removes it.

</details>

#### Usage export for other apps: `~/.mcc/share/usage`

<details>
<summary>The <code>mcc-usage/1</code> files: fields, when they change, the compatibility promise</summary>

mcc publishes each profile's 5-hour and weekly usage as one small JSON file per profile, `~/.mcc/share/usage/<alias>.json` (`default.json` for `~/.claude`), so another app on your Mac can show every account mcc manages by reading files, without running mcc and without any request to Anthropic. The first reader is CUStats for Mac. The files are a public contract, described here and by the JSON Schema [`docs/mcc-usage-1.schema.json`](docs/mcc-usage-1.schema.json).

```json
{
  "schema": "mcc-usage/1",
  "alias": "work",
  "account_uuid": "4b1f0c7e-9a52-4d3e-8f61-2c7d9e0a1b23",
  "org_uuid": "9e8d7c6b-5a49-4382-9170-6f5e4d3c2b1a",
  "org_type": "claude_max",
  "measured_at": "2026-12-02T20:10:29Z",
  "written_at": "2026-12-02T20:10:29Z",
  "source": "statusline",
  "five_hour": { "used_percentage": 2.0, "resets_at": "2026-12-03T00:40:00Z" },
  "seven_day": { "used_percentage": 33.0, "resets_at": "2026-12-04T07:00:00Z" }
}
```

| Field | Meaning |
|-------|---------|
| `schema` | `mcc-usage/1`. |
| `alias` | The mcc profile name, `default` for `~/.claude`; the file's name without `.json`. |
| `account_uuid` | The Claude account's UUID (Claude Code's `accountUuid`), or `null` when mcc doesn't know it. |
| `org_uuid` | The organization's UUID (`organizationUuid`; a personal plan has one too), or `null`. |
| `org_type` | Claude Code's `organizationType`, such as `claude_max` or `claude_team`, or `null`. |
| `measured_at` | When the numbers were observed: the status line's refresh, the live lookup, or the other machine's time for `remote`. |
| `written_at` | When mcc wrote the file. |
| `source` | `statusline` (Claude Code's status line, through the `mcc statusline` shim), `live` (a live lookup on this machine, `mcc usage --all`) or `remote` (newer numbers of the same account from another machine, saved by `mcc usage --remote`). |
| `five_hour`, `seven_day` | `{ "used_percentage": number, "resets_at": time or null }`, or `null` when there is no such window or it had already reset when the file was written. |

- **Identity.** The identifiers are those of the account Claude Code is signed in to, from the profile's state file (`oauthAccount` in `<dir>/.claude.json`; for the default profile, `~/.claude.json`), completed from its `[profiles.<alias>.account]` record in `~/.mcc/config.toml` when that is the same login; the record alone when the state file names no account. So a profile signed in to another account since `mcc add` never exports its numbers under the old account's identifiers. The status-line shim reads the state file again whenever it is not the very file it last read (its inode, size, modification and change times), or changed less than 2 seconds before that read, so an in-session `/login` shows at the next refresh, held back for sessions that may still be on the old account (below). When the state file can't be read or parsed (caught half written), or keeps changing while it is read, no file is written: the one there stays as it was. `mcc usage --all` and `--remote` write nothing for a profile whose account changed (`mcc default`, `mcc login`, an in-session `/login`) while they looked its usage up, and a session started with `CLAUDE_CONFIG_DIR` set to `~/.claude` gets no file (Claude Code keeps that session's login apart from `~/.claude.json`'s). The `--remote` merge exports another point (another machine's, or another profile's of the same account) only when that point records the same account (`account_uuid`, `org_uuid`) as the profile; a cache written by an older mcc carries no account, so it is never exported. A profile whose account mcc doesn't know still gets its file, with those fields `null`. The file never holds an email, a token, or anything from `.credentials.json` or the Keychain.
- **When it changes.** Wherever mcc saves a profile's usage cache (`~/.mcc/state/<alias>/usage.json`), it writes the export too: on every status-line refresh once `mcc statusline` is installed, after `mcc usage --all`, and when `mcc usage --remote` saves newer numbers from another machine. Without the shim, files change only when you run those commands, so readers should look at `measured_at`. An account it can't read keeps its last file.
- **Never backwards within a window, between sessions.** Several Claude Code sessions on one profile write the same files, each with what it saw last, so a session that refreshed a little earlier could write lower numbers back. Each status-line write merges with the file already there instead, window by window (`five_hour` and `seven_day` separately): with the same `resets_at` (less than 5 minutes apart, as the status line and the usage API round it differently), the higher `used_percentage` is kept, since usage only rises inside a window; a later `resets_at` (a new window) replaces it; an earlier one (a session still showing an old window) is ignored; a window the new numbers lack is kept until its `resets_at` passes, for at most 10 minutes. The numbers already there win only while they are at most 10 minutes older than the new ones and than the time of writing, and while a file keeps them its `measured_at` stays as it was (it understates freshness, never overstates it); after that the new numbers replace them, so numbers that should not be there give way once their writer stops. Otherwise `measured_at` only moves forward, never past the time of writing. This applies to the usage cache too, and only when both sides name the same account, organization and `org_type`, all known: numbers from another account, another plan, or with no account (a session started with `CLAUDE_CONFIG_DIR` set to `~/.claude`, an older mcc's cache) replace what is there, as before. Numbers `mcc usage --remote` saves from another machine or another profile of the same account (whose `org_type` mcc doesn't know) never merge either, in the cache or in the file: they replace it, and a file with `source: "remote"` is replaced by the next write. A live lookup (`mcc usage --all`, `source: "live"`) never merges either: it is what the server says at that moment, so it replaces the cache and the file, also with a lower number in the same window (Anthropic resetting limits early keeps the same `resets_at`); a session's next write merges with it as with any other. `source` and `written_at` are always the last writer's. There is no lock, so two writes at the very same moment can still lose one's merge, never more.
- **When it goes.** `mcc delete` removes the profile's file, even when it stops on an error, and `mcc rename` moves it to the new name, written again as of the rename (so a window that has reset since is `null`). Any mcc command but the shim removes a file no profile should have: one written again by a session of a deleted profile, or one of a profile that now uses an API key. `mcc default` removes the files of the profiles whose account it changed, so the old account's numbers never appear under the new account's identity; the next refresh writes them again.
- **Sessions started before an account switch.** A Claude Code session started before its profile's account changed may still report the old account's numbers. mcc records when each profile's account changed (`~/.mcc/state/<profile>/account-switched-at`): `mcc default`, `mcc login` when it lands on another account (not when it signs the same account in again), and an in-session `/login`, which the shim notices when the state file names another account (account and organization UUIDs, both known) than the one it saw last, or, the first time, than the file or the usage cache names. After that, the shim writes neither the file nor the usage cache for a session it can't show started at least 5 seconds after the switch. The session's start is the earlier of its Claude Code process's start (the nearest ancestor of the shim that is neither a shell nor started in the last 5 seconds; macOS and Linux) and the session's `cost.total_duration_ms`. So such a session keeps the last file as it was, and a new session writes the new account's. Elsewhere, sessions write nothing after a switch until `mcc usage --all` does.
- **The session that ran `/login`.** It started before the switch too, but reports the new account's numbers from its next response on. Its numbers are written once they can't be the old account's: when the shim notices the `/login`, it keeps the `resets_at` times the file had for the old account, and a reading from a session started after the switch before it (if any) is written when its weekly `resets_at` is still ahead and more than 5 minutes away from the old account's, while that old weekly window is still current, and its 5-hour `resets_at` is too while the old 5-hour window is. So its first refresh after `/login` (its last response was still the old account's) is held back, and the next one after a response is written. Any other session from before is held back while it still shows the old account's windows; once the old weekly window has reset, or after `mcc default` or `mcc login`, every session from before is held back until it starts again. Each change of account is recorded once. Close old sessions after switching anyway: they write nothing until they start again, and their own status line still shows the old account.
- **No file** for API-key profiles (they have no 5-hour or weekly windows), the default profile included when `~/.claude/settings.json` gives Claude Code an API key (`apiKeyHelper` or `env.ANTHROPIC_API_KEY`), Devin, a directory under `~/.mcc/profiles` that is no longer a profile (a deleted profile's session still running), or a profile with no usage cached yet.
- **Writing.** Each file is written whole to a temporary `.<alias>.json.mcc-tmp-<pid>` beside it, then renamed, so a reader never sees half a file. The folder is `0755` and the files `0644`. All times are ISO-8601 in UTC (`2026-12-02T20:10:29Z`).
- **Reading it.** Read every `*.json` in the folder and skip names that start with `.`. Ignore fields you don't know. Treat a window whose `resets_at` has passed as reset: the file is a snapshot, written when the numbers changed.
- **Health.** `mcc doctor` says, for each profile, whether the status-line shim keeps its file fresh, whether the file is there, how old its numbers are and whether it names the account (yes or no), and warns when it is missing or more than 24 hours old though the profile was used in the last 24 hours (see [Checking your setup](#checking-your-setup-mcc-doctor)).
- **Compatibility.** Within `mcc-usage/1`, fields are only ever added, never renamed, removed or given another meaning. A change that would break a reader comes with a new major, `mcc-usage/2`, and an updated schema file.

</details>

#### Which account applies here: `mcc here`

<details>
<summary>mcc here: the profile mcc run starts in this folder, why, and its account</summary>

`mcc here` answers "which account will `mcc run` use in this folder?" without starting or changing anything:

```console
$ cd ~/work/site && mcc here
Here: `work` (Acme) — inherited from parent folder ~/work
  directory  ~/work/site
  account    Acme (email hidden)
  config     ~/.mcc/profiles/work
    → set on ~/work with `mcc project set`, and inherited by every folder below it without a default of its own; `mcc project set <profile> --path .` gives this folder its own
```

The reason is `the default for DIR` (set on this folder), `inherited from parent folder DIR` (the nearest folder above with a default), or `no project default here or in a parent folder` (then `mcc run` starts the default profile, `~/.claude`). It resolves the profile exactly as `mcc run` does, so the two always agree (`mcc run --dry-run` names the same profile, with its usage). It is read-only: no sign-in, no account switch, no lock, no first-run setup, no usage lookup, and nothing written, not even a log line. The account comes from the files Claude Code and `mcc add` already keep; the email is hidden unless `[privacy] show_email` is set. Before mcc is set up it still answers (the default profile) and says that mcc is not set up yet. A project default naming no profile is reported with a warning that `mcc run` stops there; `mcc here` still exits 0.

</details>

#### Status at a glance: `mcc`

<details>
<summary>What bare mcc prints</summary>

Once mcc is set up, `mcc` with no command shows one screen:

```text
Here: `work` (Acme) — the default for ~/code/app

# NAME       ACCOUNT   5H                   WEEK                 LAST USED  SYNC
1 default ★  personal  ██░░░░░░░░ 18% (3h)  █░░░░░░░░░ 9% (5d)   2h ago     —
2 work       Acme      ████░░░░░░ 42% (2h)  ██░░░░░░░░ 18% (4d)  3m ago     3 behind
  ⚠ drift against the default: `work` (3 behind) — review with `mcc diff <alias>`, update with `mcc sync <alias>`
    → run `mcc doctor` for a full check of every profile, with a fix for each problem
```

`Here:` is the profile `mcc run` (and `mcc env`) uses in the current directory and why: a default set on this folder with `mcc project set`, one inherited from a parent folder, or none (the default profile, `~/.claude`). [`mcc here`](#which-account-applies-here-mcc-here) prints just this, with the account. The table is `mcc list`'s: each profile's account (its label, else its organization), its 5-hour and weekly usage as `mcc statusline` (or the last `mcc usage --all`) cached it, when it was last used, and its sync state. On stderr follow warnings for drift against the default, out-of-date launchers, missing profile directories and a project default naming no profile, then a pointer to `mcc doctor` when there is any.

It is meant to be run often, so it is fast and read-only: no lock, no first-run setup, no log line, and nothing written. Usage is read from the statusline cache only, never looked up live (even with `[usage] live = true`, so no token is read and nothing goes over the network; `mcc usage` looks it up), and the counts and sizes on disk are left to `mcc list --long`. Account emails stay hidden unless `[privacy] show_email` is set. Colors follow `--no-color` and `NO_COLOR`; piped, it prints the same text without colors, so `mcc | grep` works.

Before mcc is set up (no `~/.mcc/config.toml` with its `[env]`), bare `mcc` prints the help on stderr and exits 2, as it always did, and sets nothing up. `mcc help` and `mcc --help` print the help either way.

</details>

#### Checking your setup: `mcc doctor`

<details>
<summary>Every check and the fix it prints</summary>

`mcc doctor` checks every profile, the default included, and prints a fix for each problem it finds. It doesn't change your setup: it never writes `~/.mcc/config.toml` (not even the first-run setup), takes no lock, and writes no file except its line in `~/.mcc/logs/mcc.log`, and that only when the log folder already exists. The one exception is the [statusline offer](#status-line-mcc-statusline): at a terminal, when the `mcc statusline` shim is missing from a profile and the question was never answered, doctor asks once after its report whether to install it in every profile; only your answer takes the lock, to record it in `[statusline]` (and, on yes, to install). `mcc doctor work` checks one profile.

| Check | Fix it prints |
|---|---|
| mcc is set up, `claude` is found | `mcc init`; install Claude Code or set `MCC_CLAUDE_BIN` |
| `~/.local/bin` is on PATH | `source ~/.zshrc` when the rc file already adds it, else `mcc init --force` (or the line to add) |
| No pointer left by an older `mcc default PROFILE` (0.7.0 to 0.9.x): `default_profile` in `~/.mcc/config.toml`, or a `claude` function in your rc file between `# >>> mcc:default >>>` and `# <<< mcc:default <<<` (only reported when one is there) | `mcc default` (any other mcc command removes them too) |
| No rc file sets `CLAUDE_CONFIG_DIR` for every shell (`export`, a bare assignment, fish's `set -gx`); comments, aliases and mcc's own blocks are ignored. Such a line makes plain `claude` stop starting the default profile | remove line N from the rc file |
| `CLAUDE_CONFIG_DIR` set in the current shell (a warning: expected inside `mcc exec` or after `eval "$(mcc env)"`) | `unset CLAUDE_CONFIG_DIR` (fish: `set -e CLAUDE_CONFIG_DIR`) |
| Session transcripts of every account together take 10 GB at most (`transcripts`; a warning, not checked by `mcc doctor PROFILE`) | `mcc transcripts clean` |
| The profile's directory exists, with mode 0700 | `mcc delete ALIAS`; `chmod 700 DIR` |
| Its launcher is there, written by mcc, executable, starts the profile's directory, sets the plugins root exactly when the profile shares plugins, and is current | `mcc refresh-launchers ALIAS`; `chmod +x`; move a file mcc didn't write out of the way |
| Its alias block is in the rc file it was added to | the block to paste (no command adds it back) |
| `claude auth status` reports the profile's directory as `configDirectory` (Claude Code 2.1.268 or later; skipped before), run through the profile's launcher | `mcc refresh-launchers ALIAS` |
| It is logged in | `mcc exec ALIAS -- claude auth login` (`claude auth login` for the default) |
| Its OAuth token hasn't expired (a warning), checked only with `[usage] live = true` and `MCC_NO_USAGE` unset, the setting under which `mcc doctor` reads tokens | `mcc exec ALIAS -- claude auth login` |
| Its `projects/` links to its sharing group's store exactly when sharing is on, and the store exists | `mcc share ALIAS`, `mcc share ALIAS --off` |
| No `.projects.mcc-share-*` or `.projects.mcc-unshare-*` left by an interrupted `mcc share` | `mcc share ALIAS` for a sharing profile, else what to move or remove |
| Drift against the default, as `mcc list` shows it (a warning; local edits are kept by design and linked items, overlays and shared plugins never count) | `mcc sync ALIAS`, or `mcc sync ALIAS --force` for conflicts |
| With the `mcc statusline` shim installed, each profile's `settings.json` has it too unless its overlay sets a `statusLine` (a warning) | `mcc sync ALIAS --only settings`, or `mcc statusline install --yes` when settings aren't synced |
| Without it in the default either, the shim is set in the default and in each subscription profile (`statusline`; a warning, since without it the [usage export](#usage-export-for-other-apps-mccshareusage) changes only on `mcc usage --all`). After you answered no to the [statusline offer](#status-line-mcc-statusline) (`[statusline] all_profiles = false`), it is only reported | `mcc statusline install --all-profiles` |
| Usage export health, for the default and each subscription profile (`usage_export`; not API-key profiles): whether `~/.mcc/share/usage/<alias>.json` exists and is a valid `mcc-usage/1` file of that profile, how long ago its numbers were measured (`measured_at`), and `identity: yes` or `no` (whether it names the account; the identifiers themselves are never printed). A warning when it is missing or measured more than 24 hours ago while the profile was used in the last 24 hours (its prompt history or transcripts changed), or when it is not a valid export; an export of a profile not used since is fine. Doctor reads only the export file for this: no state file, token or email | the `statusline` check's fix when the shim is missing (`mcc statusline install --all-profiles`, or `mcc sync ALIAS --only settings` when only the profile lacks it); `mcc usage --all` after you declined it; else start a session of the profile (or `mcc usage --all`); remove an invalid file |
| Devin, only when its CLI or its login is there (profile `devin`; warnings at most): the `devin` command is found (`devin_cli`), the Devin CLI is signed in and, with `[usage] live = true`, its login holds a session token (`devin_auth`; never shown), and how Devin's usage is looked up (`devin_usage`) | install the Devin CLI or set `MCC_DEVIN_BIN`; `devin auth login` |

Each finding is `ok`, `warn`, `problem` or `skipped` (with the reason). mcc exits 1 when there is at least one problem, after printing them all; warnings don't fail it. `--json` prints the findings as a bare array of `{"profile", "check", "status", "message", "fix"}` objects (`profile` is `null` for the checks every profile shares, `fix` is `null` when there is nothing to do), and `--json-v2` wraps it as `{"schema": 2, "checks": [...]}`.

</details>

#### Alias validation

<details>
<summary>Rules for profile names</summary>

An alias must be 1–32 characters: lowercase letters, digits, `-` or `_`, starting with a letter. It is rejected if any of these already uses the name:

- mcc's reserved names: `claude`, `mcc`, `default`, `help`, `all`, `path`, `share`, `link`, `refresh-launchers`, `project`, `run`, `env`, `exec`, `statusline`, `doctor`, `devin`, `remote`, `remote-tool`
- shell keywords and builtins
- existing mcc profiles, and the old name of a renamed profile (its directory still uses that name; the error names the profile)
- executables on `$PATH`
- aliases and functions in your rc files (`.zshrc`, `.bashrc`, `.bash_profile`, `.profile`, fish config, …)
- anything your interactive shell resolves with `type <name>`, which catches plugin-defined aliases

</details>

### Environment variables

<details>
<summary>MCC_HOME, MCC_NO_USAGE, MCC_NO_AUTO_SYNC, MCC_USAGE_URL, MCC_DEVIN_BIN and more</summary>

| Variable | Effect |
|---|---|
| `MCC_HOME` | Use this directory instead of `$HOME` for everything mcc reads and writes (great for testing) |
| `MCC_CLAUDE_BIN` | Path to the `claude` binary |
| `MCC_NON_INTERACTIVE` | Set to any value (even empty) to never prompt, as when stdin or stderr isn't a terminal: required prompts stop and name the flag to pass instead, and optional ones take their default (useful in scripts and CI) |
| `MCC_NO_AUTO_SYNC` | Any value except empty or `0`: no [auto sync](#auto-sync) for that run (`mcc doctor` sets it when it runs a launcher) |
| `MCC_NO_USAGE` | Any value except empty or `0`: same as `mcc list --no-usage`; `mcc usage` shows usage as not fetched (and doesn't read login expiry), and `mcc run` starts the project's profile without checking its usage |
| `COLUMNS` | Terminal width used to size the usage bars in `mcc list` and `mcc usage`, and the tables of `mcc transcripts` (default: the detected width; unlimited when piped) |
| `MCC_USAGE_URL` | Test/debug override for the live usage endpoint (`[usage] live = true` or `mcc usage --all`). It receives bearer tokens, so only `https://` URLs and `http://` on loopback (`127.0.0.1`, `localhost`, `[::1]`) are accepted; any other value is refused and usage is not fetched at all |
| `MCC_DEVIN_BIN` | Path to the `devin` binary `mcc devin` starts (default: the first on `PATH`, else `~/.local/bin/devin`) |
| `MCC_DEVIN_API_URL` | Test/debug override for Devin's API base (`https://app.devin.ai/api`). It receives Devin's session token, so only `https://` URLs and `http://` on loopback are accepted; any other value is refused and Devin's usage is not fetched |
| `XDG_DATA_HOME` | Where the Devin CLI keeps its login: `$XDG_DATA_HOME/devin/credentials.toml` when set, else `~/.local/share/devin/credentials.toml` |
| `MCC_SECURITY_BIN` | Test/debug override for the macOS `security` binary used to read Keychain logins with `[usage] live = true`, `mcc usage --all` or `mcc login` (default `/usr/bin/security`, macOS only) |
| `MCC_SSH_BIN` | The `ssh` program used for `mcc usage` across [machines](#multiple-machines) and for `mcc remote` (default: `ssh` from `PATH`); for `mcc remote`, a full path or a name found on `PATH` |
| `NO_COLOR` | Disable colors |

</details>

### Exit codes

<details>
<summary>0, 1, 2, 3, 130, and those of mcc remote</summary>

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | Runtime error (I/O failure, `claude` missing, …), or `mcc doctor` found a problem |
| 2 | Usage error (bad arguments, invalid or taken alias, confirmation needed without a terminal) |
| 3 | Invalid input (corrupt `config.toml` or JSON) |
| 130 | Interrupted (Ctrl+C) |
| 124, 127, 129, 131, 143 | `mcc remote`: `--timeout` ran out (124), no `claude` or `ssh` here (127), stopped by SIGHUP (129), SIGQUIT (131) or SIGTERM (143); see [Run a task on another machine](#run-a-task-on-another-machine-mcc-remote) |

</details>

### Uninstall

<details>
<summary>Remove profiles, the binary and ~/.mcc</summary>

```sh
mcc statusline uninstall  # if you ran mcc statusline install: puts your previous statusLine back
for p in $(mcc list --json | jq -r '.[] | select(.is_default | not) | .name'); do mcc delete "$p" --yes; done
brew uninstall mcc      # if you installed with Homebrew
cargo uninstall mcc     # if you built from source with cargo
rm -f ~/.local/bin/mcc  # if you used the install script
rm -rf ~/.mcc
```

</details>

### Development

<details>
<summary>Tests and lints</summary>

```sh
cargo test       # unit + integration tests; all run in a temp HOME with a fake `claude`
cargo clippy --all-targets
```

The tests never touch your real `~/.claude`, rc files, or keychain, and never reach the network. The integration suite sets `MCC_HOME` to a temp dir, puts a fake `claude` script on `PATH`, points `MCC_SECURITY_BIN` at a fake `security` script, and points `MCC_USAGE_URL` at a refused loopback port or a local stub server.

</details>

## Contributing

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) for the development setup, checks, and pull request process, and follow the [Code of Conduct](CODE_OF_CONDUCT.md). Please report security vulnerabilities privately as described in [SECURITY.md](SECURITY.md), not in a public issue.

## License

mcc is licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE).

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in mcc by you, as defined in the Apache-2.0 license, shall be licensed as above, without any additional terms or conditions.
