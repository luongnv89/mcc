//! Command-line interface definition.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::env_detect::Shell;
use crate::usage::SortOrder;

/// The terms-of-service note printed the first time session sharing is
/// turned on for a profile.
/// A macro so the help text below can include it verbatim.
macro_rules! share_tos_note {
    () => {
        "⚠ Session sharing makes conversation history available across your Claude Code accounts. Use it only between accounts you own. Don't use it to get around usage limits, and never let other people use your account or credentials — doing so can violate Anthropic's Consumer Terms (https://www.anthropic.com/legal/consumer-terms) and Usage Policy (https://www.anthropic.com/legal/aup), including the updated Usage Policy that takes effect November 12, 2026."
    };
}
pub(crate) use share_tos_note;

/// The one-line reminder printed instead of the note once a profile's
/// sharing note was shown. A macro so the help text below can include it.
macro_rules! share_tos_reminder {
    () => {
        "⚠ Session sharing is on: use it only between accounts you own, never to get around usage limits or to let other people use your account (Anthropic's Consumer Terms and Usage Policy; full note: `mcc share --help`)."
    };
}
pub(crate) use share_tos_reminder;

/// The terms-of-service note printed whenever `mcc run` starts a profile
/// other than the project's. A macro so the help text below can include it
/// verbatim.
macro_rules! run_tos_note {
    () => {
        "⚠ You chose to start an account other than this project's. Use only accounts you own, and don't use several accounts to get around usage limits — doing so can violate Anthropic's Consumer Terms (https://www.anthropic.com/legal/consumer-terms) and Usage Policy (https://www.anthropic.com/legal/aup), including the updated Usage Policy that takes effect November 12, 2026."
    };
}
pub(crate) use run_tos_note;

/// The risk notice printed each time `mcc usage --all` looks every
/// account's usage up live. A macro so the help text below can include it
/// verbatim.
macro_rules! usage_all_note {
    () => {
        "⚠ --all looks usage up live for every account, the default included: mcc reads each profile's Claude Code login (its OAuth access token, from .credentials.json or the macOS Keychain) and sends it to Anthropic's undocumented, rate-limited usage endpoint (https://api.anthropic.com/api/oauth/usage). Anthropic says third-party tools may not collect or intermediate Claude.ai credentials (https://code.claude.com/docs/en/legal-and-compliance), so use this at your own discretion, only with accounts you own, and never to get around usage limits. For an account whose token has expired, it also starts one tiny Claude Code session as that profile (`claude -p ok`, in a project mapped to it, else in a new empty folder), so Claude Code refreshes the token itself; that uses a little quota. Without --all, `mcc usage` reads the `mcc statusline` cache (unless `[usage] live = true`)."
    };
}
pub(crate) use usage_all_note;

/// The line `mcc usage --all` adds to its notice when Devin is set up
/// (#124). A macro so the help text below can include it verbatim.
macro_rules! usage_all_devin_note {
    () => {
        "⚠ Devin is set up here, so --all also looks Devin's usage up live: mcc reads the Devin CLI's login (its session token, from Devin's credentials.toml, never changed or stored by mcc) and sends it to Devin's quota API (https://app.devin.ai/api)."
    };
}
pub(crate) use usage_all_devin_note;

/// The line `mcc usage --all --remote` adds to its notice when other
/// machines are set up (#130). A macro so the help text below can include it verbatim.
macro_rules! usage_all_machines_note {
    () => {
        "⚠ Other machines are set up ([machines] in ~/.mcc/config.toml), so --all --remote also refreshes them: over SSH, it runs `mcc usage --all` there for the accounts this machine doesn't have, each account looked up once, on one machine, with that machine's own login."
    };
}
pub(crate) use usage_all_machines_note;

/// Printed on stderr the first time `mcc usage --remote` reads the machines set up
/// under `[machines]` (#130); `[usage] machines_disclosed_at` records that
/// it was. A macro so the help text below can include it verbatim.
macro_rules! machines_disclosure {
    () => {
        "ⓘ mcc usage --remote reads the other machines set up under [machines] in ~/.mcc/config.toml: it runs `mcc usage` on each over SSH (ssh -o BatchMode=yes, with your own SSH keys and config) and shows their tables after this machine's. No login or token leaves any machine; an account on several machines is matched by a SHA-256 of its email and organization, never the email itself. This note is shown once."
    };
}
pub(crate) use machines_disclosure;

/// The fewest seconds `mcc usage --watch` waits between refreshes (#168).
/// A macro so the help text below can name it.
macro_rules! watch_min_secs {
    () => {
        5
    };
}
pub(crate) use watch_min_secs;

/// The fewest seconds `mcc usage --watch` waits between refreshes that look
/// usage up live (`--all`, or `[usage] live = true`): the usage endpoint is
/// rate-limited. A macro so the help text below can name it.
macro_rules! watch_live_min_secs {
    () => {
        60
    };
}
pub(crate) use watch_live_min_secs;

/// Printed on stderr by every `mcc remote` run (#142). A macro so the
/// help text below can include it verbatim.
macro_rules! remote_disclosure {
    () => {
        "ⓘ mcc remote sends no login or token to the machine. Claude Code runs here, as the profile, with no tools of its own: it can only run commands on the machine through mcc, over SSH with your own key and config, as the remote user. What Claude knows (the task, the profile's CLAUDE.md, earlier output) can reach the machine in those commands, and output from the machine can steer Claude. A command may keep running there after mcc stops."
    };
}
pub(crate) use remote_disclosure;

const ABOUT: &str = "mcc — run several Claude Code accounts side by side.

Each profile is a separate Claude Code config directory (CLAUDE_CONFIG_DIR)
with its own login, launched by its own command. The default profile is
~/.claude, started with `claude`; mcc profiles live in ~/.mcc/profiles/<alias>.";

const EXAMPLES: &str = "\
Examples:
  mcc                            Status: this directory's profile and why, every profile's account,
                                 usage and drift, and warnings (once mcc is set up; else this help)
  mcc init                       Detect OS, terminal and shell (runs automatically on first use)
  mcc add work --clone           New profile `work` with the default's setup, then log in
  mcc add personal --fresh       New, empty profile `personal`
  mcc list                       Show all profiles with skills, plugins, MCP servers, size…
  mcc list --json | jq '.[].name'
  mcc usage                      5-hour and weekly usage of every profile, in detail
  mcc usage work --json          The same for `work`, as JSON
  mcc devin                      Start the Devin CLI with its own login and configuration
  mcc login work                 Sign `work` in again before its login runs out
  mcc sync work --dry-run        Preview copying the default's setup into `work`
  mcc sync --all                 Bring every profile up to date with the default
  mcc diff work                  Show how `work` differs from the default
  mcc rename work job            Rename profile `work` (and its command) to `job`
  mcc default work               Trade accounts: ~/.claude signs in to `work`'s account, `work` to the old one
  mcc share work                 Share `work`'s sessions with your other sharing profiles
  mcc transcripts                Disk space of session transcripts, by account, project and week
  mcc transcripts clean          Choose transcripts to delete
  mcc project set work           Start `work` in this project (git repo) with `mcc run`
  mcc here                       Which profile (account) `mcc run` starts in this directory, and why
  mcc run                        Start Claude Code with this project's profile
  eval \"$(mcc env)\"              Point CLAUDE_CONFIG_DIR at this project's profile
  mcc remote work box \"free disk space\"
                                 Have `work` do a task on machine `box` over SSH (no Claude Code there)
  mcc exec --all -- claude plugin marketplace update
  mcc statusline install         Show the profile in Claude Code's status line, cache rate limits
  mcc refresh-launchers          Update older launchers so `<alias> --mcc-share` works
  mcc doctor                     Check every profile's setup and print a fix for each problem
  mcc delete personal            Log out and remove the profile completely

Run `mcc help <command>` for details on a command.
Logs: ~/.mcc/logs/mcc.log";

#[derive(Debug, Parser)]
#[command(
    name = "mcc",
    version,
    about = "Manage multiple Claude Code profiles (accounts)",
    long_about = ABOUT,
    after_help = EXAMPLES,
    propagate_version = true,
    arg_required_else_help = true
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalArgs,

    /// `None` for bare `mcc` once mcc is set up: the status view. Before
    /// that, clap prints the help instead (see `main.rs`).
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Args)]
pub struct GlobalArgs {
    /// Show detailed progress (also always written to ~/.mcc/logs/mcc.log)
    #[arg(short, long, global = true, conflicts_with = "quiet")]
    pub verbose: bool,

    /// Only print errors and requested data
    #[arg(short, long, global = true)]
    pub quiet: bool,

    /// Disable colored output (also honors the NO_COLOR environment variable)
    #[arg(long, global = true)]
    pub no_color: bool,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Detect OS, terminal, shell and rc file so mcc's setup takes effect
    #[command(after_help = "Examples:\n  mcc init\n  mcc init --force --shell bash")]
    Init(InitArgs),

    /// Add a Claude Code profile (creates the default one if ~/.claude is missing)
    #[command(
        after_help = "Examples:\n  mcc add                       Interactive: asks for alias and setup\n  mcc add work --clone          Copy the default's setup (no credentials), then log in\n  mcc add lab --fresh --no-login\n  mcc add side --clone --label personal\n  mcc add work --clone --label \"Acme (work)\" --color blue\n  mcc add work --clone --email me@acme.com --sso\n\n--email and --sso are passed to `claude auth login`: --email pre-fills the\naddress on the sign-in page and --sso forces the SSO flow. mcc does not\nprint the --email address itself, and mcc.log records it as <redacted>\n(the signed-in account's email is shown and logged as usual). An Anthropic\nConsole sign-in (API usage billing) gets a warning: Claude Code stores it\noutside the profile's directory, so profiles don't keep it separate.\n\nAfter logging in, mcc records the account's email and organization under\n[profiles.ALIAS.account] in ~/.mcc/config.toml (shown by `mcc list`) and\nwarns when another profile is already logged in to the same account. It\nthen asks for an optional label, such as \"personal\" or the work\norganization; --label sets it without asking, and -y skips it. --color\nshows the profile's name in that color in `mcc list`, `mcc run` and the\n`mcc statusline --prefix` segment. `mcc config set profiles.ALIAS.label`\nand `profiles.ALIAS.color` change either later.\n\nAPI-key profiles: --api-key-stdin, --api-key-prompt or --api-key-helper CMD\nmake a profile that uses an Anthropic API key (API usage billing) instead of\na Claude login, through Claude Code's apiKeyHelper in the profile's\nsettings.json. With --api-key-helper, Claude Code runs your command to get\nthe key and mcc stores nothing. With the other two, mcc writes the key to a\n0600 file under ~/.mcc/keys (named after the profile's directory) when the\nprofile is added or its key rotated (`mcc key rotate`), and never reads it;\napiKeyHelper cats that file. A key is never accepted\nas an argument. mcc skips the sign-in, installs its statusline in the\nprofile (its settings overlay) to estimate the month's spend, and starts the\nprofile with ANTHROPIC_API_KEY and ANTHROPIC_AUTH_TOKEN unset, so a key in\nyour shell can't replace it. --budget USD sets a monthly budget to compare\nwith (`mcc config set profiles.ALIAS.api_budget_usd` changes it). `mcc list`\nand `mcc usage` show API-key profiles apart, without 5-hour or weekly\nwindows. The default profile is never an API-key profile.\n  mcc add api --fresh --api-key-stdin --budget 50 < key.txt\n  mcc add api --clone --api-key-helper \"op read op://Private/anthropic/key\"\n\nAfter it finishes, start the profile with its alias, e.g. `work`."
    )]
    Add(AddArgs),

    /// List all profiles with their metrics
    #[command(
        visible_alias = "ls",
        after_help = "Examples:\n  mcc list\n  mcc list --long               Every metric: command, org, skills, plugins, size...\n  mcc list --show-email\n  mcc list --no-usage\n  mcc list --json | jq '.[] | {name, skills, plugins_installed}'\n  mcc list --json | jq '.[] | {name, five_hour: .usage.five_hour.percent}'\n  mcc list --json-v2 | jq '.profiles[].name'    Versioned: {\"schema\": 2, \"profiles\": [...]}\n\nThe table fits 120 columns: NAME, ACCOUNT (the profile's label, else its\norganization; with the email in front when emails are shown), 5H, WEEK,\nLAST USED and SYNC. `--long` has the rest: command, organization, counts\nof skills, agents, commands, plugins, MCP servers and hooks, size, and\nwhen usage was cached.\n\n5H and WEEK show each account's 5-hour and weekly usage (a bar, percent used\nand time until reset) as `mcc statusline` cached it; `!` marks 80% or more\nand `!!` 95% or more. Bars shrink to fit the terminal; under 80 columns\nthey are dropped when even the smallest does not fit. \"—\" when nothing\ncurrent is cached (run /usage in Claude Code); `[usage] live = true` looks\nusage up with each profile's login instead (`mcc list --long` says why it\nis unavailable). `mcc usage` shows every window in detail.\n\nAccount emails are hidden by default, as in `mcc usage` (`account` is null\nin --json and --json-v2, and so are an `organization` and `label` that\ncontain an email). --show-email shows them for one run; to always show them, set in\n~/.mcc/config.toml:\n\n  [privacy]\n  show_email = true"
    )]
    List(ListArgs),

    /// Show each profile's 5-hour and weekly usage in detail
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc usage                     Every profile, the default included\n",
        "  mcc usage work                Only the `work` profile\n",
        "  mcc usage default             Only the default profile (~/.claude)\n",
        "  mcc usage --all               Every account looked up live, the default included (risk notice)\n",
        "  mcc usage --show-email        Also show each profile's account email\n",
        "  mcc usage --sort five-hour    Rows by 5-hour usage, least to most\n",
        "  mcc usage devin               Only Devin (when the Devin CLI is signed in)\n",
        "  mcc usage --all --only work   Look up only `work` live (and refresh it)\n",
        "  mcc usage --json | jq '.[] | {name, weekly: .usage.weekly.percent}'\n",
        "  mcc usage --json | jq '.[] | {name, pacing}'   Each account's own weekly pace, where known\n",
        "  mcc usage --json-v2 | jq '.profiles[].name'   Versioned: {\"schema\": 2, \"profiles\": [...]}\n",
        "  mcc usage --json-v2 | jq .refreshed_at   When the last --all of every account finished (or null)\n",
        "  mcc usage --watch 30          Redraw every 30 seconds until Ctrl+C\n",
        "  mcc usage --all --watch 300   Look every account up live every 5 minutes\n",
        "\n",
        "One table row per profile: for the 5-hour and weekly windows, a bar of the\n",
        "limit used with its percent, then the time until it resets (and the reset\n",
        "time when it fits). `!` marks 80% or more and `!!` 95% or more. On a narrow\n",
        "terminal the reset time goes first, then bars shrink; under 80 columns bars\n",
        "are dropped when nothing fits. UPDATED is how old the numbers cached by\n",
        "`mcc statusline` (or the last --all) are; a profile with nothing current\n",
        "cached shows \"—\" (run /usage in Claude Code), and one whose usage can't\n",
        "be read shows \"unavailable\" and why. MCC_NO_USAGE=1 skips usage entirely.\n",
        "\n",
        "PACE says whether each account, at its rate so far this week, uses its\n",
        "weekly allowance by the weekly reset (\"on pace\"), or about how much\n",
        "would go unused (\"~47% unused\"). It comes from that account's own\n",
        "numbers alone, \"—\" when they can't tell (no weekly reset time, or under\n",
        "6 hours of the week gone), and never changes the row order or picks an\n",
        "account. --json has it as `pacing` where it is known.\n",
        "\n",
        "Rows sort by weekly usage, least to most; --sort picks another order\n",
        "for the run: name (alphabetical), five-hour or weekly (that window's\n",
        "usage, least to most), or five-hour-reset or weekly-reset (the soonest\n",
        "reset first). A profile without the order's value sorts last. The\n",
        "default order is set with `mcc config set usage.sort ORDER`.\n",
        "\n",
        "LAST ACTIVE is when the profile was last used (its prompt history or\n",
        "transcripts) and LOGIN ENDS the time left before its login needs a new\n",
        "sign-in (about 30 days after the last one); \"unknown\" when mcc can't\n",
        "tell. Each login ending within [usage] login_warn_days (2 by default) gets\n",
        "a warning on stderr naming the profile; `mcc login PROFILE` renews it.\n",
        "Only the login deadline is read from .credentials.json, never a token;\n",
        "the macOS Keychain only with `[usage] live` or --all.\n",
        "\n",
        "Account emails are hidden by default (also `null` in --json). To always\n",
        "show them, or to look usage up live with each profile's login (off by\n",
        "default; a one-time note explains what it sends), set in ~/.mcc/config.toml:\n",
        "\n",
        "  [privacy]\n",
        "  show_email = true\n",
        "\n",
        "  [usage]\n",
        "  live = true\n",
        "\n",
        "`[privacy] show_email` applies to `mcc list` too; `[usage] show_email`, its\n",
        "old name, is still read.\n",
        "\n",
        "--all looks every account's usage up live for this one run, the default\n",
        "included, with each profile's login instead of the statusline cache: no\n",
        "config change, and `[usage] live` isn't needed. It can't be combined with\n",
        "PROFILE, and MCC_NO_USAGE=1 still skips usage (no lookup, no note). What\n",
        "it finds is saved to the statusline cache, so `mcc usage`, `mcc list` and\n",
        "`mcc run` show it afterwards with its age, until a window resets or newer\n",
        "numbers are cached; an account it can't read keeps what was cached. For\n",
        "an account whose token has expired, it lets Claude Code refresh it with\n",
        "one tiny `claude -p` session as that profile, in a project mapped to it,\n",
        "else in a new empty folder (said on stderr first), then looks it up\n",
        "again. Each time it looks usage up, it prints this note on stderr:\n",
        "\n",
        usage_all_note!(),
        "\n\n",
        "--watch SECS keeps the table on screen and redraws it every SECS seconds\n",
        "(at least ", watch_min_secs!(), ") until Ctrl+C, which exits 0. Each refresh reads every profile\n",
        "again, one added meanwhile included, as plain `mcc usage` does: from the\n",
        "statusline cache (unless `[usage] live = true`), so an account not in use\n",
        "keeps its last numbers. For live numbers, `--watch --all` looks every\n",
        "account up live at each refresh (the note above is printed once), and\n",
        "may refresh an expired token with a `claude -p` session each time, which\n",
        "uses a little quota. A live lookup (--all, or `[usage] live = true`) needs\n",
        "at least ", watch_live_min_secs!(), " seconds between refreshes: the usage endpoint is\n",
        "rate-limited. --watch can't be combined with --json, --json-v2 or\n",
        "--remote (SSH is too slow to repeat).\n",
        "\n",
        "Devin: when the Devin CLI is signed in (its credentials.toml exists in\n",
        "$XDG_DATA_HOME/devin, else ~/.local/share/devin), a Devin block follows the\n",
        "table, with Devin's DAILY and WEEKLY quota (never a 5-hour window) and its\n",
        "overage balance when positive (`provider: \"devin\"` in --json). mcc uses\n",
        "the Devin CLI's own login and never writes it. Devin's usage is looked up\n",
        "live only as above (`[usage] live = true`, after a one-time note, or\n",
        "--all) and never with MCC_NO_USAGE=1; otherwise the last lookup is shown.\n",
        "--all then adds this line to its note:\n",
        "\n",
        usage_all_devin_note!(),
        "\n\n",
        "Other machines (#130): with machines set up in ~/.mcc/config.toml, for\n",
        "example\n",
        "\n",
        "  [machines.lab]\n",
        "  host = \"me@lab-box\"               # what `ssh` connects to\n",
        "  mcc = \"/home/me/.cargo/bin/mcc\"  # optional: mcc's full path there\n",
        "\n",
        "`mcc usage --remote` also runs `mcc usage` on each of them over SSH\n",
        "(BatchMode, so key-based login must work without a prompt) and shows one table per\n",
        "machine after this one's (`local`), each headed by its name and when its\n",
        "numbers were last updated, or by why it couldn't be read; a machine that\n",
        "fails never fails the command. ALSO ON names the other machines an\n",
        "account is signed in on (matched by a SHA-256 of its email and\n",
        "organization: a personal plan and a work seat stay apart), and every\n",
        "row of that account shows its newest numbers from any machine, which\n",
        "are saved to this machine's cache too. --sort orders each table. Each\n",
        "machine needs this version of mcc or newer; set `mcc` to its full path\n",
        "when a non-interactive SSH session doesn't find it. --json-v2 adds a\n",
        "`machines` key: [{name, host, updated_at, error, profiles}]. Without\n",
        "--remote (the default, as SSH is slow), and with --json, `mcc usage\n",
        "PROFILE` or MCC_NO_USAGE=1, only this machine is read. With --all,\n",
        "each account is looked up live once, on one machine (this one when it\n",
        "has it), and the note gains this line:\n",
        "\n",
        usage_all_machines_note!(),
        "\n\n",
        "The first time, mcc prints this note:\n",
        "\n",
        machines_disclosure!()
    ))]
    Usage(UsageArgs),

    /// Renew a profile's Claude Code sign-in before its login runs out
    #[command(
        visible_alias = "renew",
        after_help = concat!(
            "Examples:\n",
            "  mcc login work                Sign `work` in again in the browser, in place\n",
            "  mcc login default             The same for the default profile (~/.claude)\n",
            "  mcc renew work                The same as `mcc login work`\n",
            "  mcc login work --refresh-only Ask Claude Code to refresh the access token (no browser)\n",
            "\n",
            "A Claude Code login lasts about 30 days from its last sign-in; using the\n",
            "account does not extend it. `mcc usage` shows when each profile's login\n",
            "runs out (LOGIN ENDS) and warns [usage] login_warn_days (2 by default)\n",
            "before. `mcc login PROFILE` runs `claude auth login` for that profile,\n",
            "attached to the terminal: sign in with the same account. Nothing is logged\n",
            "out, reset or written to ~/.mcc/config.toml.\n",
            "\n",
            "It succeeds only when the login's deadline (refreshTokenExpiresAt, read\n",
            "from the profile's .credentials.json and the macOS Keychain; timestamps\n",
            "only, never a token) moved later and out of the warning window. When\n",
            "Claude Code records no deadline before or after, it says the sign-in\n",
            "worked but the expiry is unknown; a deadline known before but unreadable\n",
            "after is a failure. Signing in to another account or organization than\n",
            "before is reported as a failure, as is a profile that shares sessions\n",
            "(`mcc share`) ending up across organizations from its group.\n",
            "\n",
            "--refresh-only skips the browser: it runs one tiny `claude -p` request as\n",
            "the profile (haiku, no tools, hooks, MCP servers or saved session, in an\n",
            "empty directory) so Claude Code refreshes the access token itself; mcc\n",
            "never sends or refreshes a token. It spends a little quota, does nothing\n",
            "while the access token is still valid (it lasts about 8 hours), and\n",
            "usually does not move the login deadline, since a refresh keeps it: then\n",
            "it says so and fails, and `mcc login PROFILE` is the way to renew."
        )
    )]
    Login(LoginArgs),

    /// Manage an API-key profile's key: `mcc key rotate` replaces it
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc key rotate api --api-key-stdin < new-key.txt\n",
        "  mcc key rotate api --api-key-prompt   Type the new key at a hidden prompt\n",
        "\n",
        "`mcc key rotate ALIAS` replaces the key of an API-key profile added with\n",
        "--api-key-stdin or --api-key-prompt: mcc writes the new key over the 0600\n",
        "file under ~/.mcc/keys that the profile's apiKeyHelper reads, in one step\n",
        "(the file is never missing, and a failure keeps the old key). Nothing else\n",
        "changes: the alias, settings.json and its apiKeyHelper, the budget and the\n",
        "spend recorded so far stay as they are. The key is never accepted as an\n",
        "argument, and never printed or logged.\n",
        "\n",
        "New sessions of the profile use the new key. Claude Code caches the\n",
        "apiKeyHelper's output (5 minutes by default), so a running session switches\n",
        "once that expires or when it restarts: revoke the old key after that.\n",
        "\n",
        "The default profile, profiles that sign in with a Claude login, and\n",
        "profiles whose apiKeyHelper is your own command (--api-key-helper; mcc\n",
        "stores no key for them) are refused, before any key is read."
    ))]
    Key(KeyArgs),

    /// Delete a profile: log out, remove its directory, command and shell alias
    #[command(
        visible_alias = "rm",
        after_help = "Examples:\n  mcc delete lab\n  mcc delete lab --yes --keep-auth"
    )]
    Delete(DeleteArgs),

    /// Copy the default profile's setup into a profile (settings changed in a profile reach the default first)
    #[command(
        after_help = "Items: settings, claude-md, keybindings, statusline, agents, skills,\n       commands, hooks, output-styles, plugins, mcp\n\nEach sync records what it wrote in <profile>/.mcc-sync.json. The next sync\ncompares the default and the profile with it: a path changed only in the\ndefault is updated; one edited (or deleted) only in the profile is kept and\nreported as a local edit; one changed in both is a conflict, kept unless\n--force. Everything overwritten or removed is first backed up to\n<profile>/.mcc-backup/<timestamp>/. `mcc diff ALIAS` shows the differences.\nItems linked to the default with `mcc link` are left alone.\n\nsettings.json is synced key by key (each env variable on its own). First,\nthe settings of EVERY profile are read: a key changed in one of them is\ntaken into the default's settings.json (backed up first), then into the\nprofiles this sync names (the others on their next sync or auto sync; a\nshared secret only on their next sync, which asks).\nEach key has a category: basic (synced), shared secret, e.g. an env name\nwith API_KEY or TOKEN (synced only if you agree at a terminal; the value is\nnever shown; --yes never agrees), or account-bound, e.g.\nANTHROPIC_API_KEY, ANTHROPIC_BASE_URL, apiKeyHelper (never copied). Each\nkey is reported with its category, profile and outcome. A key changed\ndifferently in two places is a conflict; one removed in a profile leaves\nthe default only once you confirm it at a terminal (--yes never does, and\nwithout a terminal it is skipped), and so does a key only a profile has\nwhose record, from an older mcc, can't tell whether the default dropped it. [sync] account_keys and secret_keys add\nkeys. settings.local.json is synced as a whole file, but never with the\ndefault's account-bound keys, and a profile keeps its own.\n\nAuto sync ([sync] auto, on by default): when a profile starts (its launcher or\n`mcc run`), mcc first does the safe part of this for it, then for the other\nprofiles the default changed for: adds and updates only, backed up first\n(to <timestamp>-auto/, of which the 10 latest are kept); local edits and\nconflicts kept; nothing written for a profile without a sync record or when\nsomething would be removed; settings are never taken from a profile,\nand a shared secret new in the default is left for `mcc sync` to ask about.\n`mcc list --long` shows what it did. Turn it off\nwith `mcc config set sync.auto false` (every profile) or\n`mcc config set profiles.ALIAS.auto_sync false` (one profile).\n\nTwo profiles with each other (--with): `mcc sync work --with lab` syncs the\nsetup of two profiles on this machine both ways, without the default: a\npath, MCP server or settings key changed in only one of them since their\nlast pair sync is copied to the other; one changed in both (and, on their\nfirst pair sync, one they have differently) is a conflict, kept in both.\nNothing only one profile has is removed, account-bound keys and each\nprofile's overlay stay its own, and neither the default nor any other profile is changed. Each\nprofile's record of the pair is kept in its .mcc-sync.json. Neither can be\nthe default; not with --all, --force or --prune.\n\nExamples:\n  mcc sync work --dry-run\n  mcc sync work --only skills,agents\n  mcc sync work --force\n  mcc sync --all --prune\n  mcc sync work --with lab --dry-run"
    )]
    Sync(SyncArgs),

    /// Show how a profile differs from the default's setup, as `mcc sync` sees it
    #[command(
        after_help = "Each differing path (and MCP server) is listed as one of:\n  new in default       the next `mcc sync` adds it\n  changed in default   the next `mcc sync` updates it\n  local edit           edited (or deleted) in the profile; `mcc sync` keeps it\n  conflict             changed in both; `mcc sync` keeps it unless --force\n  only in profile      the default doesn't have it; kept unless --prune\nwith a line diff (default → profile) for text files. Nothing is written.\n\nExamples:\n  mcc diff work\n  mcc diff work --only skills,settings"
    )]
    Diff(DiffArgs),

    /// Rename a profile: its command, launcher, shell alias and registry entry
    #[command(
        visible_alias = "mv",
        after_help = "Examples:\n  mcc rename work job\n\nThe new name is checked like `mcc add` checks an alias: it must not be an\nexisting profile, command, alias, function or shell builtin. The profile's\ndirectory, login and setup stay as they are; only the command changes."
    )]
    Rename(RenameArgs),

    /// Show or change the account of the default profile (~/.claude), the one plain `claude` starts
    #[command(
        after_help = "Examples:\n  mcc default                    Show the account ~/.claude is signed in to\n  mcc default work               Trade accounts: ~/.claude takes `work`'s account, `work` takes the old one\n  mcc default --new              Sign ~/.claude in to another account (offers to keep the old one as a profile)\n  mcc default --new --email me@acme.com --keep-as personal\n\n~/.claude is always the default profile: plain `claude`, `mcc run` outside\nprojects, IDEs and scripts start it. `mcc default` changes the account it is\nsigned in to by logging it out and signing it in again (`claude auth logout`,\nthen `claude auth login` in the browser). Its setup, history and sessions\nstay where they are. mcc never reads or moves a Claude login (an API-key\nprofile's key, whose file under ~/.mcc/keys mcc writes when the profile is\nadded or its key rotated, and never reads, is the one credential it stores;\nsee `mcc help add`).\n\n`mcc default PROFILE` hands ~/.claude the account PROFILE is signed in to.\nThat account is already on this machine, so mcc asks first, then swaps:\n~/.claude signs in to PROFILE's account, and PROFILE signs out and in to the\naccount ~/.claude had, so both accounts stay reachable. Two browser sign-ins,\neach pre-filled with the account it expects (`--email`, where Claude Code has\nit); mcc checks that each landed on that account (and organization) before\ngoing on, and stops with the exact state and a recovery command otherwise.\nOnce ~/.claude is verified, mcc forgets both profiles' cached usage and\nPROFILE's recorded account and label, and moves the projects mapped to either\nprofile with their account (asked first; -y moves them, --keep-projects\nleaves them); after PROFILE's sign-in it records PROFILE's new account and\nasks for its label (--label, or none with -y). Each profile keeps its history\nand sessions, so mcc warns when the accounts are in different organizations.\n\n`mcc default --new` signs ~/.claude in to another account. When no profile\nholds the account it is signed in to now, mcc offers to keep it as a new\nprofile first (`mcc add --clone`, signed in to that account; --keep-as ALIAS\nnames it, -y alone just signs it out). When the new account (--email, or the\none you signed in to) turns out to be a profile's, mcc asks to swap instead,\nas `mcc default PROFILE` does.\n\nClose running Claude Code sessions of the profiles involved first: a sign-out\nends their login. A trade refuses Console (API billing) sign-ins, API-key\nprofiles (they have no Claude account to trade), and session-sharing profiles that would end up sharing across organizations;\n`--new` signs a Console sign-in out after a warning (no profile can keep it).\nmcc runs `claude` with the credential variables (ANTHROPIC_API_KEY…) removed,\nso it sees each profile's stored login. Even plain `mcc default` asks\n`claude auth status`. An older mcc's\n`mcc default PROFILE` pointer (`default_profile` and the `# >>> mcc:default\n>>>` block that made plain `claude` start another profile) is removed the\nnext time mcc runs."
    )]
    Default(DefaultArgs),

    /// Share a profile's sessions with your other sharing profiles (off by default)
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc share work                Share `work`'s sessions with the other sharing profiles\n",
        "  mcc share work --group acme   …only with the profiles of group `acme`\n",
        "  mcc share work --off          Stop sharing; `work` keeps a copy of the shared sessions\n",
        "  work --mcc-share              Start `work`, turning sharing on first (like `mcc share work`)\n",
        "  work --mcc-share --resume     …then pick a session from any sharing profile\n",
        "\n",
        "Sharing links the profile's projects/ directory (the sessions `claude --resume`\n",
        "and /resume list) to the store of its group: ~/.mcc/shared/groups/<name>/projects\n",
        "with `--group <name>`, else ~/.mcc/shared/projects (the `default` group, the one\n",
        "store older mcc versions used). A profile shares in one group at a time; the\n",
        "group is kept as `share_group` and reused by the next `mcc share` and\n",
        "`--mcc-share`. To change it, run `mcc share <alias> --off` first.\n",
        "\n",
        "Joining a group with profiles of another work organization (by the account in\n",
        "the profile's .claude.json, else the one `mcc add` recorded) is refused unless\n",
        "`--allow-cross-org` is passed, and so is joining with an account mcc can't\n",
        "identify. Personal plans (Free, Pro, Max) have an organization of their own;\n",
        "its type tells them from Team and Enterprise, and an unknown type counts as a\n",
        "possible work organization. Organization ↔ personal (or an unknown account) is\n",
        "the strictest: `--allow-cross-org` must also be confirmed in a terminal, since\n",
        "work sessions resumed under a personal account fall under\n",
        "consumer terms. Profiles that already share are warned, never cut off.\n",
        "Nothing else is shared: credentials, the account (.claude.json), prompt history,\n",
        "live sessions and shell snapshots stay per profile. The default profile\n",
        "(~/.claude) can't share. `--mcc-share` must be the first argument; launchers\n",
        "written by an older mcc need `mcc refresh-launchers` once before it works.\n",
        "\n",
        "The setting is kept per profile in ~/.mcc/config.toml (default: off):\n",
        "\n",
        "  [profiles.work]\n",
        "  share_sessions = true  # default: false; set it with `mcc share`\n",
        "\n",
        "Editing the key by hand does nothing on its own: `mcc share <alias>` links the\n",
        "directory. The first time sharing is turned on for a profile, this note is\n",
        "printed on stderr, and when is kept as `share_note_acknowledged_at`:\n",
        "\n",
        share_tos_note!(),
        "\n\n",
        "After that, each `mcc share` or `--mcc-share` prints a one-line reminder:\n",
        "\n",
        share_tos_reminder!()
    ))]
    Share(ShareArgs),

    /// Link read-mostly items (or share plugins) with the default profile instead of copying them
    #[command(after_help = concat!(
        "Items: claude-md, agents, skills, commands, output-styles, plugins\n",
        "\n",
        "Examples:\n",
        "  mcc link work                 Show which items `work` links\n",
        "  mcc link work skills,agents   Link `work`'s skills/ and agents/ to the default's\n",
        "  mcc link work skills --off    Give `work` its own copy of skills/ again\n",
        "  mcc add lab --clone --link skills   Clone, linking skills/ instead of copying it\n",
        "  mcc link work plugins         Use the default's plugins instead of a copy\n",
        "  mcc link work plugins --off   Give `work` its own copy of the plugins again\n",
        "\n",
        "A linked item is a symlink to the default profile's (~/.claude/skills), so\n",
        "every profile that links it sees the same files: nothing is duplicated and\n",
        "nothing drifts, and `mcc sync` (and `mcc diff`) leave it alone.\n",
        "\n",
        "Write-through: editing a linked item in the profile, by hand or by Claude Code\n",
        "(e.g. installing a skill), changes the default's real files, and so every other\n",
        "profile that links it. This note is printed each time link mode is turned on.\n",
        "\n",
        "Turning link mode on first backs up the profile's own copy (it may hold local\n",
        "edits) to <profile>/.mcc-backup/<timestamp>/. `--off` removes only the symlink,\n",
        "never the default's files it points at, and copies the default's item in its\n",
        "place. A failed step undoes the whole change. settings can't be linked: each\n",
        "profile's settings.json is merged with its own overlay.\n",
        "\n",
        "plugins is shared, not symlinked: the profile's launcher (and `mcc run`,\n",
        "`mcc exec`, `mcc env`) sets CLAUDE_CODE_PLUGIN_CACHE_DIR to ~/.claude/plugins,\n",
        "the plugins root Claude Code then uses instead of <profile>/plugins. That root\n",
        "holds installed_plugins.json, known_marketplaces.json, marketplaces/, cache/\n",
        "and each plugin's data/, so all of it is shared. Which plugins are enabled\n",
        "stays per profile (enabledPlugins in settings.json and its overlay), but\n",
        "installing, updating or uninstalling a plugin in one profile does it for\n",
        "every profile sharing plugins and the default. A profile started without\n",
        "the variable (e.g. `CLAUDE_CONFIG_DIR=... claude`) has no plugins. Linking\n",
        "moves the profile's own plugins/ to <profile>/.mcc-backup/<timestamp>/\n",
        "(remove it to free the space); `mcc add --clone` shares plugins unless\n",
        "--copy-plugins is given.\n",
        "\n",
        "The setting is kept per profile in ~/.mcc/config.toml (default: none linked):\n",
        "\n",
        "  [profiles.work]\n",
        "  link = [\"skills\", \"agents\"]  # set it with `mcc link`\n",
    ))]
    Link(LinkArgs),

    /// Show how much disk space session transcripts take, and delete the ones you choose
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc transcripts                            Overview: accounts, biggest projects, weeks\n",
        "  mcc transcripts --by project --account work\n",
        "  mcc transcripts --by day --since 2026-12-01\n",
        "  mcc transcripts --by session --project . --limit 0\n",
        "  mcc transcripts --by account --json | jq '.total.bytes'\n",
        "  mcc transcripts clean                      Choose what to delete from a list\n",
        "  mcc transcripts clean --older-than 14d --dry-run\n",
        "\n",
        "Options narrow each other; one given several times matches any of its values.\n",
        "\n",
        "A session is its conversation and its DETAILS: the transcripts of its subagents\n",
        "and what was too long for the conversation, mostly tool outputs. It counts on\n",
        "the day it was last active. Accounts that share sessions (`mcc share`) are one row, counted\n",
        "once. Sizes are disk space. Project memory and files of your own are neither\n",
        "counted nor deleted.\n",
        "\n",
        "Piped, each row is one line of tab-separated fields without a header; in the\n",
        "overview the first field says which list the row is of. --json has exact bytes:\n",
        "{\"schema\": 2, \"groups\": [...], \"by\": ..., \"total\": {...}}, by account without\n",
        "--by, and every row unless --limit is given.\n",
        "\n",
        "Claude Code itself deletes sessions idle for 30 days (`cleanupPeriodDays` in\n",
        "settings.json).",
    ))]
    Transcripts(TranscriptsArgs),

    /// Choose the profile `mcc run` starts with in a project
    #[command(
        after_help = "Examples:\n  mcc project set work          `mcc run` starts `work` in this project\n  mcc project set work --allow lab\n  mcc project set default --path ~/code/site\n  mcc project set work --path ~/work   A workspace: every folder below it inherits `work`\n  mcc project list              Every project, its profile and allowed profiles\n  mcc project unset             Remove the project default that applies here\n\nA project is a directory: by default the top of the git repository you are\nin, else the current directory; --path picks any folder, such as a workspace\nholding several repositories. A folder without a default of its own inherits\nthe one of the nearest parent folder that has one, up to /, so a subfolder's\ndefault overrides its parent's. With none up to /, `mcc run` starts the\ndefault profile (~/.claude). Removing a folder's default with `unset` makes\nit fall back to the next folder up. `mcc here` shows which one applies.\n\nWhen the project's profile is at its limit, `mcc run` asks whether to wait\n(the default) or start it anyway. It offers another profile only when the\nproject allows it with `--allow` (repeat it, or separate names with commas).\nRunning `set` again replaces the list: without `--allow`, it is cleared.\nProject defaults are kept in ~/.mcc/config.toml:\n\n  [projects.\"/Users/me/code/app\"]\n  profile = \"work\"\n  allow = [\"lab\"]\n\n`mcc rename` updates them; `mcc delete` removes the ones naming the profile\nand takes it off the allow lists."
    )]
    Project(ProjectArgs),

    /// Show which profile (account) `mcc run` starts in the current directory, and why (read-only)
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc here                      In any directory: the profile, why, its account\n",
        "  cd ~/work/site && mcc here    A folder inheriting its workspace's default\n",
        "\n",
        "The first line is the one bare `mcc` starts with:\n",
        "\n",
        "  Here: `work` (Acme) — inherited from parent folder ~/work\n",
        "    directory  ~/work/site\n",
        "    account    Acme (email hidden)\n",
        "    config     ~/.mcc/profiles/work\n",
        "\n",
        "Why is one of: `the default for DIR` (set on this folder with `mcc project\n",
        "set`), `inherited from parent folder DIR` (the nearest folder above with a\n",
        "default), or `no project default here or in a parent folder` (then `mcc run`\n",
        "starts the default profile, ~/.claude). It resolves the profile exactly as\n",
        "`mcc run` does, so the two always agree; `mcc run --dry-run` shows the\n",
        "same profile, with its usage.\n",
        "\n",
        "It changes nothing: no sign-in, no account switch, no lock, no first-run\n",
        "setup, no usage lookup, and nothing written, not even a log line. The\n",
        "account comes from the files Claude Code keeps (`.claude.json`) and the\n",
        "one `mcc add` recorded; its email is hidden unless `[privacy] show_email`\n",
        "is set. Before mcc is set up it still answers (the default profile), and\n",
        "says so. A project default naming no profile is reported with a warning\n",
        "(`mcc run` stops with an error there); mcc here still exits 0."
    ))]
    Here,

    /// Start Claude Code with the current project's profile
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc run                       Start Claude Code with this project's profile\n",
        "  mcc run -- --resume           Pass arguments to claude after `--`\n",
        "  mcc run --profile lab         Start `lab` here instead (usage isn't checked)\n",
        "  mcc run --dry-run             Print the profile that would start, and why\n",
        "\n",
        "The profile that starts is the default of the current folder, else of the\n",
        "nearest parent folder that has one (`mcc project set`), else the default\n",
        "profile (~/.claude). mcc never switches\n",
        "accounts on its own. When that profile is at its 5-hour or weekly limit,\n",
        "`mcc run` asks what to do. Waiting (starting nothing) is the default, and\n",
        "starting it anyway comes next. Other profiles are offered only when the\n",
        "project allows them (`mcc project set work --allow lab`), by name and\n",
        "without their usage. Without a terminal it stops instead (exit 2).\n",
        "\n",
        "Starting a profile other than the project's, from the prompt or with\n",
        "`--profile`, prints this note on stderr:\n",
        "\n",
        run_tos_note!(),
        "\n\n",
        "If the profile's usage can't be read (offline, expired login,\n",
        "MCC_NO_USAGE=1), it starts. Sessions are kept per profile, so `--resume` in\n",
        "another profile won't list this project's sessions unless both profiles\n",
        "share sessions (`mcc help share`)."
    ))]
    Run(RunArgs),

    /// Start the Devin CLI with its default configuration and its own login
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc devin                     Start Devin\n",
        "  mcc devin -- auth status      Run `devin auth status`\n",
        "  mcc devin -- auth login       Sign the Devin CLI in (its own login)\n",
        "  mcc devin --dry-run           Print the command that would run\n",
        "\n",
        "mcc runs the `devin` command (MCC_DEVIN_BIN, else the first on PATH, else\n",
        "~/.local/bin/devin) with your arguments as given: no --config, and no\n",
        "change to HOME, XDG_* or any other variable, so Devin starts with its\n",
        "default configuration and the login it keeps in its credentials.toml\n",
        "($XDG_DATA_HOME/devin, else ~/.local/share/devin). mcc never signs Devin\n",
        "in, never moves or writes its login, and never creates ~/.local/bin/devin.\n",
        "Put Devin's arguments after `--`: mcc reads --help, --version, -v and -q\n",
        "before them. `mcc list` and `mcc usage` show Devin's usage (`mcc help usage`)."
    ))]
    Devin(DevinArgs),

    /// Print the shell code that sets CLAUDE_CONFIG_DIR for a profile (for eval or direnv)
    #[command(after_help = concat!(
        "Examples:\n",
        "  eval \"$(mcc env)\"             Use this project's profile in the current shell\n",
        "  mcc env work                  export CLAUDE_CONFIG_DIR='/Users/me/.mcc/profiles/work'\n",
        "  mcc env work --shell fish     set -gx CLAUDE_CONFIG_DIR '/Users/me/.mcc/profiles/work'\n",
        "  mcc env default               unset CLAUDE_CONFIG_DIR; export MCC_PROFILE=default (~/.claude)\n",
        "  mcc env | source              The same as eval, in fish\n",
        "\n",
        "Without PROFILE it prints the profile `mcc run` would start here: the\n",
        "project's default (`mcc project set`), else the default profile. A\n",
        "second line sets MCC_PROFILE=default for the default profile (~/.claude)\n",
        "and clears it for any other, which tells tools that ~/.claude was chosen\n",
        "on purpose. Usage isn't checked. The shell is --shell, else bash inside a direnv .envrc\n",
        "(direnv evaluates it with bash), else $SHELL; zsh and bash get the same\n",
        "POSIX line. With direnv, put this in the project's .envrc:\n",
        "\n",
        "  eval \"$(mcc env)\"\n",
        "\n",
        "Then `claude`, IDE extensions and scripts started in the project use its\n",
        "profile. Naming a profile other than the project's prints the note shown\n",
        "by `mcc help run` on stderr."
    ))]
    Env(EnvArgs),

    /// Run a command with one profile's CLAUDE_CONFIG_DIR, or once per profile
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc exec work -- claude mcp list\n",
        "  mcc exec default -- claude plugin list\n",
        "  mcc exec --all -- claude plugin marketplace update\n",
        "\n",
        "With PROFILE the command runs with that profile's CLAUDE_CONFIG_DIR (unset for\n",
        "the default profile), and mcc exits with its exit status. With --all it runs\n",
        "once per profile, the default first, one after the other. Each profile's output\n",
        "comes under its name, followed by its exit status. mcc then exits 0 if the\n",
        "command succeeded in every profile, else with the first failing exit status.\n",
        "A command that can't be found counts as exit 127 (126 when it can't be run).\n",
        "Ctrl+C stops at the current profile. mcc holds no lock while the command runs, so it may run mcc itself."
    ))]
    Exec(ExecArgs),

    /// Have a profile do a task on another machine over SSH (Claude Code runs here)
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc remote work box \"free disk space under /var/log, then report what you removed\"\n",
        "  mcc remote work box --task-file deploy.md --max-turns 50 --timeout 1800\n",
        "  echo \"check that nginx answers on port 80\" | mcc remote work web -\n",
        "  mcc remote work box \"list failed systemd units\" --json | jq -r .result\n",
        "\n",
        "MACHINE is a [machines.NAME] in ~/.mcc/config.toml (`mcc config edit`), whose host is\n",
        "what ssh connects to. It needs only sshd and a shell: no Claude Code, no mcc.\n",
        "Claude Code runs here as PROFILE in headless mode (`claude -p`) with no tools of\n",
        "its own and one MCP tool, served by mcc: `run`, which runs one command on the\n",
        "machine through ssh (-o BatchMode=yes; no agent, X11 or port forwarding, no\n",
        "Kerberos credential delegation, no TTY) and returns its exit status and output.\n",
        "Claude Code's permission mode (dontAsk) refuses every other tool. mcc first\n",
        "checks that `ssh HOST true` works without a prompt; if it doesn't, it says why\n",
        "and Claude Code is not started.\n",
        "\n",
        "Claude's closing report goes to stdout (with --json, Claude Code's whole result),\n",
        "then a summary on stderr: how the run ended, its turns and cost, how many commands\n",
        "ran on the machine and how many failed, and each tool call that was refused.\n",
        "Exit status: 0 when Claude Code's run finished without an error (whether the\n",
        "task itself succeeded is for Claude's report to say); 1 when Claude Code reports\n",
        "an error (such as error_max_turns) or its result can't be read, or the machine\n",
        "can't be reached; Claude Code's own status when it fails; 124 after --timeout;\n",
        "130 on Ctrl+C, 143 on SIGTERM, 129 on SIGHUP and 131 on SIGQUIT (Ctrl+\\)\n",
        "(Claude Code and its commands are stopped first). Ctrl+Z suspends Claude Code\n",
        "and its ssh with mcc, and `fg` resumes them; a command already running on the\n",
        "machine goes on there, and the time suspended doesn't count against --timeout.\n",
        "The task is never written to mcc's log.\n",
        "\n",
        "Every run prints this note on stderr:\n",
        "\n",
        remote_disclosure!()
    ))]
    Remote(RemoteArgs),

    /// The `run` tool `mcc remote` gives Claude Code (an MCP server on stdio)
    #[command(name = "remote-tool", hide = true)]
    RemoteTool(RemoteToolArgs),

    /// Show the active profile in Claude Code's status line and cache its rate limits (opt-in)
    #[command(
        after_help = "Examples:\n  mcc statusline install         Wrap your statusLine in ~/.claude/settings.json\n  mcc statusline install --prefix\n                                 …and start the status line with the profile's name, e.g. [work]\n                                 ([work · Acme] with a label, in the profile's color)\n  mcc statusline install --all-profiles\n                                 …in every subscription profile too, each keeping its own statusLine\n  mcc statusline uninstall       Put the previous statusLine back everywhere mcc installed it\n\n`install` and `uninstall` change the default profile's settings\n(~/.claude/settings.json; a symlinked file stays a symlink), as `mcc sync`\ndoes with settings changed in a profile (backed up to ~/.claude/.mcc-backup/).\n`install` backs the file up to ~/.mcc/backups/ first,\nkeeps your statusLine command and sets `mcc statusline` in its place; running\nit again never wraps the shim twice. Profiles receive it with their next\n`mcc sync`; when [sync] exclude has \"settings\", install offers to add it to\neach profile directly (`--yes` accepts). `--all-profiles` puts it in every\nsubscription profile's own settings.json now, synced or not (API-key profiles\nhave theirs already). `mcc doctor` and `mcc add` offer that once at a terminal;\nthe answer is kept in [statusline] all_profiles and `uninstall` records a no.\n\nClaude Code then runs `mcc statusline` on every status-line refresh, with the\nsession's JSON on stdin. The shim works out the profile from CLAUDE_CONFIG_DIR\n(unset means the default profile), saves the 5-hour and weekly rate limits in\nthat JSON to ~/.mcc/state/<profile>/usage.json, runs your previous statusLine\ncommand with the same stdin and prints its output. It never touches\ncredentials and never writes ~/.mcc/config.toml. Claude Code sends rate limits\nonly to Pro and Max subscribers, after the session's first response, so an idle\nprofile's file goes stale. A statusLine in a project's own .claude/settings.json\noverrides the shim there."
    )]
    Statusline(StatuslineArgs),

    /// Print the launch banner of a profile (called by its launcher)
    #[command(name = "launch-banner", hide = true)]
    LaunchBanner(LaunchBannerArgs),

    /// Catch profiles up with the default as one starts (called by its launcher)
    #[command(name = "launch-sync", hide = true)]
    LaunchSync(LaunchSyncArgs),

    /// Rewrite profiles' launchers and shell aliases from the current templates
    #[command(
        after_help = "Examples:\n  mcc refresh-launchers          Every profile\n  mcc refresh-launchers work lab Only these profiles\n\nNeeded once for profiles created by an older mcc, so that `<alias> --mcc-share`\nworks: the shell alias then runs the launcher (~/.local/bin/<alias>) instead of\nclaude directly.\nAlso run it after turning the launch banner ([launch] banner) or auto sync\n([sync] auto, profiles.ALIAS.auto_sync) on or off: launchers include those\ncalls only while they are on, and this adds or removes them. CLAUDE_CONFIG_DIR stays exactly the same, so logins are kept.\nmcc never rewrites existing launchers on its own. Launchers that are already\ncurrent are left alone, and files mcc didn't write are skipped."
    )]
    RefreshLaunchers(RefreshLaunchersArgs),

    /// Check every profile's setup and print a fix for each problem (read-only)
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc doctor                    Every profile, the default included\n",
        "  mcc doctor work               Only `work` (and the checks every profile shares)\n",
        "  mcc doctor --json | jq '.[] | select(.status == \"problem\")'\n",
        "  mcc doctor --json-v2 | jq '.checks[].fix'   Versioned: {\"schema\": 2, \"checks\": [...]}\n",
        "\n",
        "Checks: mcc is set up and claude is found; ~/.local/bin is on PATH;\n",
        "no rc file exports CLAUDE_CONFIG_DIR globally (plain `claude` would then\n",
        "stop starting the default profile). Per profile: its directory exists\n",
        "with mode 0700; its launcher is present and current; its alias block is\n",
        "in the rc file; `claude auth status` reports the profile's directory\n",
        "(configDirectory, Claude Code 2.1.268+) and a login; its session\n",
        "sharing link and leftovers of an interrupted `mcc share`; drift against\n",
        "the default; and the `mcc statusline` shim when it is installed.\n",
        "\n",
        "Each finding is ok, warn, problem or skipped; warnings and problems come\n",
        "with a fix. mcc exits 1 when there is a problem. Nothing is written: not\n",
        "~/.mcc/config.toml, not even on first use. Token expiry is checked only\n",
        "with `[usage] live = true`, the one setting that lets mcc doctor read\n",
        "tokens."
    ))]
    Doctor(DoctorArgs),

    /// Read or change ~/.mcc/config.toml: get, set, edit, path
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc config get usage.live          Print a value (lists one item per line)\n",
        "  mcc config set usage.live true\n",
        "  mcc config set sync.exclude plugins,mcp\n",
        "  mcc config set sync.exclude \"\"     Exclude nothing\n",
        "  mcc config set profiles.work.label \"Acme (work)\"\n",
        "  mcc config set profiles.work.color blue\n",
        "  mcc config edit                    Open the file in $VISUAL or $EDITOR\n",
        "  mcc config path                    Print the file's path\n",
        "\n",
        "Settable keys:\n",
        "  sync.exclude           sync items to skip, comma-separated (\"\" for none)\n",
        "  sync.extra             extra paths to sync, relative to the config dir\n",
        "  privacy.show_email     true or false (account emails in list and usage)\n",
        "  usage.live             true or false\n",
        "  usage.login_warn_days  days before a login runs out that `mcc usage`\n",
        "                         warns, 1–14 (\"\" for the default, 2)\n",
        "  usage.sort             the order `mcc usage` sorts rows in: name,\n",
        "                         five-hour, five-hour-reset, weekly or\n",
        "                         weekly-reset (\"\" for the default, weekly)\n",
        "  launch.banner          true or false (a one-line banner on stderr when a\n",
        "                         profile starts; then run `mcc refresh-launchers`)\n",
        "  sync.auto              true or false (catch profiles up with the default\n",
        "                         when one starts; on by default; then run\n",
        "                         `mcc refresh-launchers`)\n",
        "  profiles.ALIAS.label   1–64 characters (\"\" removes it)\n",
        "  profiles.ALIAS.color   black, red, green, yellow, blue, magenta, cyan or\n",
        "                         white (\"\" removes it)\n",
        "  profiles.ALIAS.auto_sync\n",
        "                         true or false (auto sync for this profile alone)\n",
        "\n",
        "`get` reads any key, dotted as in TOML (projects.\"/Users/me/app\".profile).\n",
        "A value `set` rejects leaves the file unchanged, and comments are kept.\n",
        "Keys other commands manage say which one to use (`mcc share`, `mcc project`).\n",
        "\n",
        "`edit` opens a copy of the file and saves it only when it is valid mcc\n",
        "config; otherwise it offers to edit again, or leaves the file unchanged.\n",
        "mcc holds no lock while the editor is open, so other mcc commands keep\n",
        "working. If one of them changes the file meanwhile, nothing is saved and\n",
        "your edited copy is kept next to it."
    ))]
    Config(ConfigArgs),

    /// Print a shell completion script to stdout
    #[command(
        after_help = "Examples:\n  mcc completions zsh > ~/.zfunc/_mcc\n  mcc completions bash > ~/.local/share/bash-completion/completions/mcc\n  mcc completions fish > ~/.config/fish/completions/mcc.fish"
    )]
    Completions(CompletionsArgs),
}

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Re-run detection even if mcc is already initialized
    #[arg(long)]
    pub force: bool,

    /// Shell whose rc file mcc manages (default: detected from $SHELL)
    #[arg(long, value_enum)]
    pub shell: Option<Shell>,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// Command name for the new profile (prompted if omitted)
    pub alias: Option<String>,

    /// Copy the default profile's setup (settings, skills, plugins, MCP…; never credentials)
    #[arg(long, conflicts_with = "fresh")]
    pub clone: bool,

    /// Start with an empty profile
    #[arg(long)]
    pub fresh: bool,

    /// Skip `claude auth login` (log in later by running the alias)
    #[arg(long)]
    pub no_login: bool,

    /// Pre-fill this email address on the sign-in page (passed to `claude auth login --email`)
    #[arg(long, value_name = "ADDRESS", conflicts_with = "no_login")]
    pub email: Option<String>,

    /// Sign in through your organization's SSO (passed to `claude auth login --sso`)
    #[arg(long, conflicts_with = "no_login")]
    pub sso: bool,

    /// Link these items to the default's copy instead of copying them (see `mcc help link`)
    #[arg(
        long,
        value_delimiter = ',',
        value_name = "ITEMS",
        conflicts_with = "fresh"
    )]
    pub link: Vec<String>,

    /// Give the clone its own copy of the default's plugins instead of sharing them (see `mcc help link`)
    #[arg(long, conflicts_with = "fresh")]
    pub copy_plugins: bool,

    /// Label the account, e.g. "personal" or the work organization (asked if omitted)
    #[arg(long, value_name = "LABEL")]
    pub label: Option<String>,

    /// Show the profile's name in this color in `mcc list`, `mcc run` and the statusline: black, red, green, yellow, blue, magenta, cyan or white
    #[arg(long, value_name = "COLOR")]
    pub color: Option<String>,

    /// Authenticate with an Anthropic API key typed at a hidden prompt (needs a terminal); mcc stores it in a 0600 file under ~/.mcc/keys
    #[arg(long, group = "api_key", conflicts_with_all = ["email", "sso", "no_login"])]
    pub api_key_prompt: bool,

    /// Authenticate with an Anthropic API key read from stdin, e.g. `mcc add api --api-key-stdin < key.txt`; stored like --api-key-prompt
    #[arg(long, group = "api_key", conflicts_with_all = ["email", "sso", "no_login"])]
    pub api_key_stdin: bool,

    /// Authenticate with an Anthropic API key that this command prints (Claude Code's apiKeyHelper); mcc stores no key
    #[arg(
        long,
        value_name = "CMD",
        group = "api_key",
        conflicts_with_all = ["email", "sso", "no_login"]
    )]
    pub api_key_helper: Option<String>,

    /// Monthly budget in US dollars for an API-key profile, shown against its estimated spend
    #[arg(long, value_name = "USD", value_parser = crate::config::parse_budget)]
    pub budget: Option<f64>,

    /// Accept defaults without prompting
    #[arg(short, long)]
    pub yes: bool,

    /// Set by `mcc default --new --keep-as`: the account moves here from
    /// the default profile, so the default holding it is no duplicate.
    #[arg(skip)]
    pub from_default: bool,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Output JSON (to stdout) instead of a table: a bare array (schema 1)
    #[arg(long, conflicts_with_all = ["long", "json_v2"])]
    pub json: bool,

    /// Output versioned JSON: {"schema": 2, "profiles": [...]}
    #[arg(long = "json-v2", conflicts_with = "long")]
    pub json_v2: bool,

    /// Show a detailed card per profile
    #[arg(short, long)]
    pub long: bool,

    /// Skip fetching 5-hour/weekly usage (no network; also MCC_NO_USAGE=1)
    #[arg(long)]
    pub no_usage: bool,

    /// Show account emails (overrides `[privacy] show_email` in ~/.mcc/config.toml)
    #[arg(long, conflicts_with = "hide_email")]
    pub show_email: bool,

    /// Hide account emails (the default)
    #[arg(long)]
    pub hide_email: bool,
}

#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// Only check this profile (`default` or `claude` for ~/.claude)
    pub profile: Option<String>,

    /// Output JSON (to stdout): a bare array of checks (schema 1)
    #[arg(long, conflicts_with = "json_v2")]
    pub json: bool,

    /// Output versioned JSON: {"schema": 2, "checks": [...]}
    #[arg(long = "json-v2")]
    pub json_v2: bool,
}

#[derive(Debug, Args)]
pub struct UsageArgs {
    /// Only this profile (`default` or `claude` for ~/.claude; `devin` for Devin)
    pub profile: Option<String>,

    /// Look up every account's usage live with its login, the default included, and save it to the statusline cache (prints a risk notice); an expired token is refreshed by a one-turn Claude Code session first
    #[arg(long, conflicts_with = "profile")]
    pub all: bool,

    /// Output JSON (to stdout) instead of a table: a bare array (schema 1)
    #[arg(long, conflicts_with = "json_v2")]
    pub json: bool,

    /// Output versioned JSON: {"schema": 2, "profiles": [...]}
    #[arg(long = "json-v2")]
    pub json_v2: bool,

    /// Show account emails (overrides `[privacy] show_email` in ~/.mcc/config.toml)
    #[arg(long, conflicts_with = "hide_email")]
    pub show_email: bool,

    /// Hide account emails (the default)
    #[arg(long)]
    pub hide_email: bool,

    /// Order the rows by name, 5-hour or weekly usage (least to most), or the soonest 5-hour or weekly reset first; a profile without the value sorts last (default: `[usage] sort`, else weekly usage)
    #[arg(long, value_enum)]
    pub sort: Option<SortOrder>,

    /// With --all: look up and refresh only these profiles of this machine (comma-separated; `default` for ~/.claude), and show only them
    #[arg(
        long,
        value_name = "PROFILES",
        value_delimiter = ',',
        requires = "all",
        value_parser = profile_name
    )]
    pub only: Option<Vec<String>>,

    /// How another machine's mcc asks for this one's usage (#130): with
    /// --json-v2, each row's account as a hash, numbers from the cache
    /// unless --all, and `[machines]` ignored.
    #[arg(long, hide = true, requires = "json_v2")]
    pub machine_protocol: bool,

    /// Also read the other machines set up under [machines] in ~/.mcc/config.toml, over SSH (slower; without it, only this machine's accounts are shown)
    #[arg(long, conflicts_with_all = ["profile", "json", "only", "machine_protocol"])]
    pub remote: bool,

    #[arg(
        long,
        value_name = "SECS",
        value_parser = clap::value_parser!(u64).range(crate::commands::usage::WATCH_MIN_SECS..),
        conflicts_with_all = ["json", "json_v2", "remote"],
        help = concat!(
            "Keep the table on screen and redraw it every SECS seconds until Ctrl+C (at least ",
            watch_min_secs!(),
            "; ",
            watch_live_min_secs!(),
            " with a live lookup: --all or `[usage] live = true`)"
        )
    )]
    pub watch: Option<u64>,
}

/// A profile name as `--only` takes it: the alias rules, so a name can be
/// passed on to another machine's command line safely.
fn profile_name(name: &str) -> Result<String, String> {
    crate::validate::check_syntax(name).map(|()| name.to_string())
}

#[derive(Debug, Args)]
pub struct LoginArgs {
    /// Profile whose login to renew (`default` or `claude` for ~/.claude)
    pub profile: String,

    /// Ask Claude Code to refresh the access token instead of signing in (no browser; usually leaves the login deadline as it is)
    #[arg(long)]
    pub refresh_only: bool,
}

#[derive(Debug, Args)]
pub struct KeyArgs {
    #[command(subcommand)]
    pub action: KeyAction,
}

#[derive(Debug, Subcommand)]
pub enum KeyAction {
    /// Replace the API key of an API-key profile, keeping everything else
    #[command(
        group = clap::ArgGroup::new("api_key").required(true).multiple(false),
        after_help = "Examples:\n  mcc key rotate api --api-key-stdin < new-key.txt\n  mcc key rotate api --api-key-prompt\n\nNew sessions use the new key; a running session switches once Claude Code's\napiKeyHelper cache expires (5 minutes by default) or when it restarts, so\nrevoke the old key after that. See `mcc help key`."
    )]
    Rotate {
        /// API-key profile whose key to replace
        alias: String,

        /// Type the new key at a hidden prompt (needs a terminal)
        #[arg(long, group = "api_key")]
        api_key_prompt: bool,

        /// Read the new key from stdin (a pipe, e.g. `< key.txt`; a terminal is refused)
        #[arg(long, group = "api_key")]
        api_key_stdin: bool,
    },
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    /// Profile to delete
    pub alias: String,

    /// Skip the confirmation prompt
    #[arg(short, long)]
    pub yes: bool,

    /// Do not run `claude auth logout` before deleting
    #[arg(long)]
    pub keep_auth: bool,
}

#[derive(Debug, Args)]
pub struct RenameArgs {
    /// Profile to rename
    pub alias: String,

    /// New name, which becomes the profile's command
    pub new_alias: String,
}

#[derive(Debug, Args)]
pub struct DefaultArgs {
    /// Profile whose account ~/.claude takes over (the profile gets ~/.claude's account in exchange); omit to show the current account
    #[arg(conflicts_with = "new")]
    pub profile: Option<String>,

    /// Sign ~/.claude in to another account instead of trading with a profile
    #[arg(long)]
    pub new: bool,

    /// Pre-fill this address on the sign-in page (passed to `claude auth login --email`)
    #[arg(long, value_name = "ADDRESS")]
    pub email: Option<String>,

    /// Sign in through your organization's SSO (passed to `claude auth login --sso`)
    #[arg(long)]
    pub sso: bool,

    /// Keep the account ~/.claude is leaving as a new profile with this name (`mcc add ALIAS --clone`)
    #[arg(long, value_name = "ALIAS")]
    pub keep_as: Option<String>,

    /// Label for the profile that receives ~/.claude's old account (asked if omitted; none with -y)
    #[arg(long, value_name = "LABEL")]
    pub label: Option<String>,

    /// Leave project defaults on their profiles instead of moving them with their account
    #[arg(long)]
    pub keep_projects: bool,

    /// Don't ask: confirm the switch, swap with a profile on the same account, move project defaults with their account
    #[arg(short, long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct ShareArgs {
    /// Profile whose sessions to share
    pub alias: String,

    /// Stop sharing: give the profile its own copy of the shared sessions
    #[arg(long)]
    pub off: bool,

    /// Share only with the profiles of this group, through a store of its
    /// own (default: the profile's current group, else `default`)
    #[arg(long, value_name = "NAME", conflicts_with = "off")]
    pub group: Option<String>,

    /// Allow sharing with profiles of another organization (or whose
    /// organization is unknown); organization ↔ personal also asks to confirm
    #[arg(long, conflicts_with_all = ["off", "from_launch"])]
    pub allow_cross_org: bool,

    /// Called by the launcher for `<alias> --mcc-share`: only the note and errors, on stderr
    #[arg(long, hide = true, conflicts_with = "off")]
    pub from_launch: bool,
}

#[derive(Debug, Args)]
pub struct LinkArgs {
    /// Profile whose items to link
    pub alias: String,

    /// Items to link (comma- or space-separated); none shows each item's mode
    #[arg(value_delimiter = ',', value_name = "ITEMS")]
    pub items: Vec<String>,

    /// Stop linking: give the profile its own copy of the items again
    #[arg(long)]
    pub off: bool,
}

#[derive(Debug, Args)]
pub struct ProjectArgs {
    #[command(subcommand)]
    pub action: ProjectAction,
}

#[derive(Debug, Subcommand)]
pub enum ProjectAction {
    /// Make PROFILE the one `mcc run` starts with in this project
    Set {
        /// Profile to start (`default` or `claude` for ~/.claude)
        profile: String,

        /// Project directory, any folder such as a workspace; folders below it inherit its default (default: the top of the current git repository, else the current directory)
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,

        /// Another profile `mcc run` may offer here when PROFILE is at its limit (repeatable or comma-separated; replaces the list)
        #[arg(long, value_name = "PROFILE", value_delimiter = ',')]
        allow: Vec<String>,
    },

    /// Remove a project default (default: the one that applies here)
    Unset {
        /// Project directory, as listed by `mcc project list`
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,
    },

    /// List every project with its profile and allowed profiles
    #[command(visible_alias = "ls")]
    List {
        /// Output JSON (to stdout) instead of a table: a bare array (schema 1)
        #[arg(long, conflicts_with = "json_v2")]
        json: bool,

        /// Output versioned JSON: {"schema": 2, "projects": [...]}
        #[arg(long = "json-v2")]
        json_v2: bool,
    },
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: ConfigAction,
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// Print a value (dotted key, e.g. usage.live or profiles.work.label)
    Get {
        /// The key, dotted as in TOML
        key: String,
    },

    /// Set a value, checking it first (see `mcc help config` for the keys)
    Set {
        /// The key, e.g. usage.live, sync.exclude or profiles.work.label
        key: String,

        /// The value: true/false, a comma-separated list, or text; "" clears a list or label
        #[arg(allow_hyphen_values = true)]
        value: String,
    },

    /// Edit the file in $VISUAL or $EDITOR; saved only when it is valid
    Edit,

    /// Print the path of the config file
    Path,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// Start this profile instead (`default` or `claude` for ~/.claude); usage isn't checked
    #[arg(long, value_name = "PROFILE")]
    pub profile: Option<String>,

    /// Print the profile that would start (on stdout) and why, without starting it
    #[arg(long)]
    pub dry_run: bool,

    /// Arguments for claude; put them after `--` (e.g. `mcc run -- --resume`)
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "CLAUDE_ARGS"
    )]
    pub args: Vec<OsString>,
}

#[derive(Debug, Args)]
pub struct DevinArgs {
    /// Print the command that would run (on stdout), without running it
    #[arg(long)]
    pub dry_run: bool,

    /// Arguments for devin; put them after `--` (e.g. `mcc devin -- auth status`)
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "DEVIN_ARGS"
    )]
    pub args: Vec<OsString>,
}

#[derive(Debug, Args)]
pub struct EnvArgs {
    /// Profile to print (`default` or `claude` for ~/.claude; default: the one `mcc run` would start here)
    pub profile: Option<String>,

    /// Print for this shell (default: bash inside a direnv .envrc, else detected from $SHELL)
    #[arg(long, value_enum)]
    pub shell: Option<Shell>,
}

#[derive(Debug, Args)]
pub struct ExecArgs {
    /// Profile to run the command as (`default` or `claude` for ~/.claude)
    #[arg(required_unless_present = "all", conflicts_with = "all")]
    pub profile: Option<String>,

    /// Run the command once per profile, the default first
    #[arg(long)]
    pub all: bool,

    /// The command and its arguments, after `--`
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub command: Vec<OsString>,
}

#[derive(Debug, Args)]
pub struct RemoteArgs {
    /// Profile Claude Code runs as (`default` or `claude` for ~/.claude)
    pub profile: String,

    /// Machine to work on: a [machines.NAME] in ~/.mcc/config.toml
    pub machine: String,

    /// The task, in plain words; `-` reads it from stdin
    #[arg(required_unless_present = "task_file", conflicts_with = "task_file")]
    pub task: Option<String>,

    /// Read the task from this file instead
    #[arg(long, value_name = "PATH")]
    pub task_file: Option<PathBuf>,

    /// The most turns Claude Code may take
    #[arg(long, value_name = "N", default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..))]
    pub max_turns: u32,

    /// Stop the whole run after this many seconds (exit 124)
    #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,

    /// Print Claude Code's whole result as JSON on stdout, instead of its report
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct RemoteToolArgs {
    /// The ssh program, as an absolute path
    #[arg(long, value_name = "ABS_PATH")]
    pub ssh: PathBuf,

    /// What ssh connects to
    #[arg(long)]
    pub host: String,

    /// Where each command's exit status is recorded (never the command)
    #[arg(long, value_name = "FILE")]
    pub log: PathBuf,

    /// How long one command may run before ssh is stopped
    #[arg(long, value_name = "SECS", default_value_t = crate::remote_tool::COMMAND_TIMEOUT_SECS, value_parser = clap::value_parser!(u64).range(1..))]
    pub command_timeout: u64,
}

#[derive(Debug, Args)]
pub struct LaunchBannerArgs {
    /// The profile starting
    pub alias: String,
}

#[derive(Debug, Args)]
pub struct LaunchSyncArgs {
    /// The profile starting
    pub alias: String,
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct StatuslineArgs {
    #[command(subcommand)]
    pub action: Option<StatuslineAction>,

    /// Start the output with the active profile's name and label in its color, e.g. `[work · Acme]` (set by `install --prefix`)
    #[arg(long)]
    pub prefix: bool,
}

#[derive(Debug, Subcommand)]
pub enum StatuslineAction {
    /// Set the shim as the default profile's statusLine, keeping the previous one
    Install {
        /// Start the status line with the active profile's name and label in its color, e.g. `[work · Acme]`
        #[arg(long)]
        prefix: bool,

        /// Also add it to profiles that don't sync settings, without asking
        #[arg(short, long)]
        yes: bool,

        /// Install it in the default profile and in every subscription (OAuth) profile's own settings.json, each keeping its own statusLine
        #[arg(long)]
        all_profiles: bool,
    },

    /// Restore the previous statusLine wherever the shim is set
    Uninstall {
        /// In every profile (what uninstall always does; accepted for symmetry with `install --all-profiles`)
        #[arg(long)]
        all_profiles: bool,
    },
}

#[derive(Debug, Args)]
pub struct RefreshLaunchersArgs {
    /// Profiles to refresh (default: all)
    pub aliases: Vec<String>,
}

#[derive(Debug, Args)]
pub struct SyncArgs {
    /// Profile to update from the default
    #[arg(required_unless_present = "all", conflicts_with = "all")]
    pub alias: Option<String>,

    /// Sync every mcc profile
    #[arg(long)]
    pub all: bool,

    /// Show what would change without writing anything
    #[arg(long)]
    pub dry_run: bool,

    /// Also remove items that exist in the profile but not in the default
    #[arg(long)]
    pub prune: bool,

    /// Also overwrite conflicts: paths changed in the default and edited in the profile
    #[arg(long)]
    pub force: bool,

    /// Only sync these items (comma-separated)
    #[arg(long, value_delimiter = ',', value_name = "ITEMS")]
    pub only: Option<Vec<String>>,

    /// Sync ALIAS with this other profile, both ways, instead of from the default
    #[arg(long = "with", value_name = "PEER")]
    pub with: Option<String>,

    /// Do not ask for confirmation
    #[arg(short, long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct TranscriptsArgs {
    #[command(subcommand)]
    pub action: Option<TranscriptsAction>,

    /// What each row is (default: an overview by account, project and week)
    #[arg(long, value_enum, value_name = "VIEW")]
    pub by: Option<TranscriptsBy>,

    /// Show at most N rows, 0 for all (default: 20; fewer in the overview)
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,

    /// Output JSON, with exact sizes in bytes
    #[arg(long)]
    pub json: bool,

    #[command(flatten)]
    pub filter: TranscriptsFilter,
}

#[derive(Debug, Subcommand)]
pub enum TranscriptsAction {
    /// Delete transcripts: preview, confirm, delete
    #[command(after_help = concat!(
        "Examples:\n",
        "  mcc transcripts clean                      Choose accounts, projects or weeks from a list\n",
        "  mcc transcripts clean --older-than 14d --dry-run\n",
        "  mcc transcripts clean --older-than 7d --details-only\n",
        "  mcc transcripts clean --project asm --larger-than 1GB\n",
        "  mcc transcripts clean --account work --older-than 2w --yes\n",
        "\n",
        "Deleting is permanent and frees the space at once. mcc always shows what it is\n",
        "about to delete and asks first, unless --yes is given.\n",
        "\n",
        "A whole session goes with its subagents, tool outputs, undo snapshots and task\n",
        "list, and can't be resumed or rewound any more. With --details-only the\n",
        "conversation stays and can still be resumed, but Claude can't open again what\n",
        "Claude Code had saved beside it: subagent transcripts, long tool outputs,\n",
        "images from MCP tools, and messages of yours too long to send in full.\n",
        "\n",
        "Never deleted: project memory, settings, logins, prompt history, sessions that\n",
        "are running, and sessions active in the last hour. Each session is checked again\n",
        "right before it is deleted.\n",
        "\n",
        "Accounts that share sessions (`mcc share`) lose them together, so naming only\n",
        "some of them with --account is refused.\n",
        "\n",
        "Exit codes: 0 done, or nothing to delete; 1 something could not be deleted;\n",
        "2 bad options; 130 interrupted.",
    ))]
    Clean(TranscriptsCleanArgs),
}

#[derive(Debug, Args)]
pub struct TranscriptsCleanArgs {
    /// Every session of every account
    #[arg(long, conflicts_with_all = ["account", "project", "older_than", "since", "until", "larger_than", "session"])]
    pub all: bool,

    /// Delete only subagent transcripts and saved tool outputs (with MCP images and very long messages); keep the conversations
    #[arg(long)]
    pub details_only: bool,

    /// Show what would be deleted, and delete nothing
    #[arg(long)]
    pub dry_run: bool,

    /// Do not ask for confirmation (needs a filter, or --all)
    #[arg(short, long)]
    pub yes: bool,

    #[command(flatten)]
    pub filter: TranscriptsFilter,
}

/// Which sessions `mcc transcripts` and its `clean` are about.
#[derive(Debug, Args)]
#[command(next_help_heading = "Filters")]
pub struct TranscriptsFilter {
    /// Only this account (a profile's alias; "default" is ~/.claude)
    #[arg(long, value_name = "ALIAS", value_delimiter = ',')]
    pub account: Vec<String>,

    /// Only this project: a path (. works) or its folder's name
    #[arg(long, value_name = "PATH|NAME")]
    pub project: Vec<String>,

    /// Last active longer ago than this: 12h, 14d, 2w or 3m (months)
    #[arg(long, value_name = "AGE", value_parser = crate::transcripts::parse_age)]
    pub older_than: Option<std::time::Duration>,

    /// Last active on this day or later
    #[arg(long, value_name = "YYYY-MM-DD", value_parser = crate::transcripts::parse_date)]
    pub since: Option<chrono::NaiveDate>,

    /// Last active on this day or earlier
    #[arg(long, value_name = "YYYY-MM-DD", value_parser = crate::transcripts::parse_date)]
    pub until: Option<chrono::NaiveDate>,

    /// Only sessions bigger than this: 500KB, 100MB or 1.5GB
    #[arg(long, value_name = "SIZE", value_parser = crate::transcripts::parse_size)]
    pub larger_than: Option<u64>,

    /// Only this session: its id, or at least the first 8 characters
    #[arg(long, value_name = "ID", value_parser = crate::transcripts::parse_session)]
    pub session: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum TranscriptsBy {
    Account,
    Project,
    /// The day sessions were last active
    #[value(alias = "date")]
    Day,
    /// Weeks from Monday
    Week,
    Month,
    Session,
}

#[derive(Debug, Args)]
pub struct DiffArgs {
    /// Profile to compare with the default
    pub alias: String,

    /// Only compare these items (comma-separated)
    #[arg(long, value_delimiter = ',', value_name = "ITEMS")]
    pub only: Option<Vec<String>>,
}

#[derive(Debug, Args)]
pub struct CompletionsArgs {
    /// Shell to generate completions for
    #[arg(value_enum)]
    pub shell: clap_complete::Shell,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_is_well_formed() {
        Cli::command().debug_assert();
    }
}
