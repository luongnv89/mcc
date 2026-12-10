//! `mcc usage`: detailed 5-hour and weekly usage per profile.

mod common;

use common::{REFUSED_URL, by_name, json, stdout_of, usage_sandbox, usage_stub};
use predicates::prelude::*;

/// "(Sat Oct 10 16:00)": the reset time in local time.
const LOCAL_TIME: &str = r"\([A-Z][a-z]{2} [A-Z][a-z]{2} \d{1,2} \d{2}:\d{2}\)";

/// A PACE cell short of the allowance (#180): "~67% unused". The fixtures'
/// numbers are relative to the real clock, so the exact figure is left to
/// the unit tests.
const UNUSED: &str = r"~\d+% unused";

fn assert_match(re: &str, text: &str) {
    assert!(
        regex::Regex::new(re).unwrap().is_match(text),
        "{re}\n{text}"
    );
}

fn usage_json(out: &str) -> Vec<serde_json::Value> {
    json(out.as_bytes()).as_array().unwrap().clone()
}

/// Turn `show_email` on in the sandbox's config, under `table`
/// (`[privacy]`, or `[usage]`, its old home).
fn show_email_in_config(sb: &common::Sandbox, table: &str) {
    let cfg = sb.read(".mcc/config.toml");
    assert!(!cfg.contains("show_email"), "{cfg}");
    let head = format!("[{table}]\n");
    let cfg = if cfg.contains(&head) {
        cfg.replacen(&head, &format!("{head}show_email = true\n"), 1)
    } else {
        format!("{cfg}\n{head}show_email = true\n")
    };
    sb.write(".mcc/config.toml", &cfg);
}

#[test]
fn usage_shows_every_profile_as_a_table() {
    let sb = usage_sandbox();
    let stub = usage_stub();
    let out = stdout_of(sb.mcc().env("MCC_USAGE_URL", &stub.url).arg("usage"));

    // The 5-hour RESETS IN column is as wide as its widest cell, whose
    // local time is one character longer on two-digit days, so the gap
    // before WEEKLY is that width less the header, plus the separator.
    let resets_width = regex::Regex::new(&format!(
        r"(?m)^\d+ \S+(?: ★)? +(?:just now|unknown) +unknown +\S+ \d+% +(2h 14m {LOCAL_TIME})  "
    ))
    .unwrap()
    .captures_iter(&out)
    .map(|c| c[1].chars().count())
    .max()
    .unwrap_or_else(|| panic!("no 5-hour reset cell\n{out}"));
    let gap = resets_width - "RESETS IN".len() + 2;
    assert_match(
        &format!(
            r"(?m)^# PROFILE    LAST ACTIVE  LOGIN ENDS  5-HOUR          RESETS IN {{{gap}}}WEEKLY          RESETS IN\s+PACE$"
        ),
        &out,
    );
    assert_match(
        &format!(
            r"(?m)^\d+ default ★  just now     unknown     ████░░░░░░ 42%  2h 14m {LOCAL_TIME}  ██░░░░░░░░ 18%  3d 4h {LOCAL_TIME}  {UNUSED}$"
        ),
        &out,
    );
    assert_match(
        r"(?m)^\d+ lab        unknown      unknown     unavailable \(not logged in\)$",
        &out,
    );
    assert_match(
        &format!(
            r"(?m)^\d+ work       unknown      unknown     █░░░░░░░░░ 7%   2h 14m {LOCAL_TIME}  ██████░░░░ 64%  3d 4h {LOCAL_TIME}  on pace$"
        ),
        &out,
    );
    // Header, then the rows by weekly usage, least to most (#126):
    // default (18%), work (64%), then lab with none.
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    assert!(
        lines[1].starts_with("1 default")
            && lines[2].starts_with("2 work")
            && lines[3].starts_with("3 lab")
    );
    // Account emails are hidden by default.
    assert!(
        !out.contains("me@example.com") && !out.contains("ACCOUNT"),
        "{out}"
    );
    assert_eq!(stub.tokens(), ["test-token-default", "test-token-work"]);
}

#[test]
fn usage_shows_emails_only_when_asked() {
    let sb = usage_sandbox();
    let stub = usage_stub();
    let run = |args: &[&str]| stdout_of(sb.mcc().env("MCC_USAGE_URL", &stub.url).args(args));
    let shown = |out: &str| {
        assert_match(
            r"(?m)^# PROFILE    ACCOUNT         LAST ACTIVE  LOGIN ENDS  5-HOUR ",
            out,
        );
        assert_match(
            r"(?m)^\d+ default ★  me@example\.com  just now     unknown     ████░░░░░░ 42%  ",
            out,
        );
        assert_match(
            r"(?m)^\d+ lab        —               unknown      unknown     unavailable \(not logged in\)$",
            out,
        );
    };
    let hidden = |out: &str| assert!(!out.contains("me@example.com"), "{out}");

    shown(&run(&["usage", "--show-email"]));
    hidden(&run(&["usage", "--hide-email"]));
    sb.mcc()
        .args(["usage", "--show-email", "--hide-email"])
        .assert()
        .code(2);
    let json_account =
        |args: &[&str]| by_name(&usage_json(&run(args)), "default")["account"].clone();
    assert_eq!(json_account(&["usage", "--json"]), serde_json::Value::Null);
    assert_eq!(
        json_account(&["usage", "--json", "--show-email"]),
        "me@example.com"
    );

    // `[privacy] show_email = true` makes it the default, for `mcc list`
    // too (issue #57); --hide-email wins.
    show_email_in_config(&sb, "privacy");
    shown(&run(&["usage"]));
    assert_eq!(json_account(&["usage", "--json"]), "me@example.com");
    hidden(&run(&["usage", "--hide-email"]));
    let list = run(&["list"]);
    assert_match(r"(?m)^\d+ default ★\s+me@example\.com \(Acme\)\s", &list);
    assert_eq!(json_account(&["list", "--json"]), "me@example.com");
    hidden(&run(&["list", "--hide-email"]));
    // Other commands keep the setting when they save the config.
    sb.mcc()
        .args(["add", "other", "--fresh", "--no-login"])
        .assert()
        .success();
    assert!(sb.read(".mcc/config.toml").contains("show_email = true"));
}

/// Issue #57: `[usage] show_email = true`, the setting's old name, still
/// shows emails, in `mcc usage` and `mcc list` alike.
#[test]
fn legacy_usage_show_email_still_applies_to_both_commands() {
    let sb = usage_sandbox();
    let stub = usage_stub();
    let run = |args: &[&str]| stdout_of(sb.mcc().env("MCC_USAGE_URL", &stub.url).args(args));
    assert!(!run(&["list"]).contains("me@example.com"));
    show_email_in_config(&sb, "usage");
    for args in [&["usage"][..], &["list"], &["list", "--long"]] {
        assert!(run(args).contains("me@example.com"), "{args:?}");
    }
}

#[test]
fn usage_limits_output_to_one_profile() {
    let sb = usage_sandbox();
    let stub = usage_stub();
    let work = stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .args(["usage", "work"]),
    );
    assert_match(
        r"(?m)^\d+ work     unknown      unknown     █░░░░░░░░░ 7%  ",
        &work,
    );
    assert!(work.contains("64%"), "{work}");
    assert!(!work.contains("default") && !work.contains("lab"), "{work}");
    assert_eq!(work.lines().count(), 2, "{work}");
    // Only the selected profile's usage is fetched.
    assert_eq!(stub.tokens(), ["test-token-work"]);

    for alias in ["default", "claude"] {
        let out = stdout_of(
            sb.mcc()
                .env("MCC_USAGE_URL", &stub.url)
                .args(["usage", alias]),
        );
        assert_match(
            r"(?m)^\d+ default ★  just now     unknown     ████░░░░░░ 42%  ",
            &out,
        );
        assert_eq!(out.lines().count(), 2, "{out}");
    }
}

#[test]
fn usage_unknown_profile_is_a_usage_error() {
    let sb = usage_sandbox();
    let stub = usage_stub();
    sb.mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .args(["usage", "nope"])
        .assert()
        .code(2)
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("no profile named \"nope\""))
        .stderr(predicate::str::contains(
            "run `mcc list` to see your profiles",
        ));
    assert!(stub.requests().is_empty());
}

#[test]
fn usage_unavailable_still_succeeds() {
    let sb = usage_sandbox();
    let out = stdout_of(sb.mcc().env("MCC_USAGE_URL", REFUSED_URL).arg("usage"));
    assert_match(
        r"(?m)^\d+ default ★  just now     unknown     unavailable \(offline or the usage API timed out\)$",
        &out,
    );
    assert_match(
        r"(?m)^\d+ work       unknown      unknown     unavailable \(offline or the usage API timed out\)$",
        &out,
    );
    assert_match(
        r"(?m)^\d+ lab        unknown      unknown     unavailable \(not logged in\)$",
        &out,
    );

    let arr = usage_json(&stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", REFUSED_URL)
            .args(["usage", "--json"]),
    ));
    assert_eq!(by_name(&arr, "default")["usage"]["reason"], "network");
    assert_eq!(by_name(&arr, "lab")["usage"]["reason"], "not_logged_in");
}

#[test]
fn usage_json_has_the_same_information() {
    let sb = usage_sandbox();
    let stub = usage_stub();
    let run = |args: &[&str]| {
        stdout_of(
            sb.mcc()
                .env_remove("NO_COLOR")
                .env("MCC_USAGE_URL", &stub.url)
                .args(args),
        )
    };
    let out = run(&["usage", "--json", "--show-email"]);
    for glyph in ['█', '░', '◆', '\x1b'] {
        assert!(!out.contains(glyph), "{glyph:?} in {out}");
    }
    let arr = usage_json(&out);
    let names: Vec<&str> = arr.iter().map(|p| p["name"].as_str().unwrap()).collect();
    // Weekly usage, least to most (#126): lab has none and comes last.
    assert_eq!(names, ["default", "work", "lab"]);
    let keys: Vec<&str> = arr[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    // Schema 1 only gains fields (#100 added four, #104 one more, #124
    // another, #180 `pacing` where it is known).
    assert_eq!(
        keys,
        [
            "name",
            "command",
            "is_default",
            "account",
            "usage",
            "last_activity",
            "login_expires_at",
            "login_expires_source",
            "login_warning",
            "is_global_default",
            "provider",
            "pacing"
        ]
    );
    let d = by_name(&arr, "default");
    assert_eq!(d["command"], "claude");
    assert_eq!(d["is_default"], true);
    assert_eq!(d["account"], "me@example.com");
    assert_eq!(d["usage"]["status"], "ok");
    assert_eq!(d["usage"]["five_hour"]["percent"], 42.4);
    assert!(
        d["usage"]["five_hour"]["resets_at"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    assert_eq!(d["usage"]["weekly"]["percent"], 18.0);
    let lab = by_name(&arr, "lab");
    assert_eq!(lab["is_default"], false);
    assert_eq!(lab["account"], serde_json::Value::Null);
    assert_eq!(lab["usage"]["status"], "unavailable");
    assert_eq!(lab["usage"]["reason"], "not_logged_in");

    // The usage objects are exactly those of `mcc list --json`.
    let list = usage_json(&run(&["list", "--json"]));
    for name in ["default", "lab", "work"] {
        assert_eq!(
            by_name(&arr, name)["usage"],
            by_name(&list, name)["usage"],
            "{name}"
        );
    }

    let one = usage_json(&run(&["usage", "work", "--json"]));
    assert_eq!(one.len(), 1);
    assert_eq!(one[0]["name"], "work");
    assert_eq!(one[0]["usage"]["weekly"]["percent"], 64.0);
}

#[test]
fn usage_honors_mcc_no_usage() {
    let sb = usage_sandbox();
    let stub = usage_stub();
    let out = stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .env("MCC_NO_USAGE", "1")
            .arg("usage"),
    );
    assert_eq!(
        out.matches("  — (not fetched: --no-usage or MCC_NO_USAGE)\n")
            .count(),
        3,
        "{out}"
    );
    assert!(!out.contains("unavailable"), "{out}");
    let arr = usage_json(&stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .env("MCC_NO_USAGE", "1")
            .args(["usage", "--json"]),
    ));
    for p in &arr {
        assert_eq!(p["usage"]["reason"], "disabled");
    }
    assert!(stub.requests().is_empty(), "{:?}", stub.requests());
}

#[test]
fn usage_drops_bars_in_narrow_terminals() {
    let sb = usage_sandbox();
    let stub = usage_stub();
    let out = stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .env("COLUMNS", "40")
            .arg("usage"),
    );
    // No bar and no absolute reset time; the time until the reset stays.
    assert_match(
        r"(?m)^\d+ default ★  just now     unknown     42%     2h 14m     18%     3d 4h$",
        &out,
    );
    assert!(!out.contains('█') && !out.contains('░'), "{out}");
    let wide = stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .env("COLUMNS", "500")
            .arg("usage"),
    );
    assert_match(&format!(r"████░░░░░░ 42%  2h 14m {LOCAL_TIME}"), &wide);
}

#[test]
fn usage_keeps_bars_at_80_columns() {
    let sb = usage_sandbox();
    let stub = usage_stub();
    let out = stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .env("COLUMNS", "90")
            .arg("usage"),
    );
    // The absolute reset time goes before the bar shrinks, so the full
    // 10-cell bar still fits (90 columns since LAST ACTIVE and LOGIN ENDS
    // joined the table, #100).
    assert_match(
        r"(?m)^\d+ default ★  just now     unknown     ████░░░░░░ 42%  2h 14m     ██░░░░░░░░ 18%  3d 4h$",
        &out,
    );
    assert_match(
        r"(?m)^\d+ work       unknown      unknown     █░░░░░░░░░ 7%   2h 14m     ██████░░░░ 64%  3d 4h$",
        &out,
    );
    for line in out.lines() {
        assert!(console::measure_text_width(line) <= 90, "{line}");
    }
    // At 80 columns the bars shrink but stay.
    let out = stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .env("COLUMNS", "80")
            .arg("usage"),
    );
    assert_match(
        r"(?m)^\d+ default ★  just now     unknown     ██░░░ 42%  2h 14m     █░░░░ 18%  3d 4h$",
        &out,
    );
    for line in out.lines() {
        assert!(console::measure_text_width(line) <= 80, "{line}");
    }
    // Also with the account column, which since #100 needs 100 columns
    // (ACCOUNT, LAST ACTIVE and LOGIN ENDS) to keep its bars in the width.
    let out = stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .env("COLUMNS", "100")
            .args(["usage", "--show-email"]),
    );
    assert!(out.contains("me@example.com  just now"), "{out}");
    assert!(out.contains("░ 42%"), "{out}");
    for line in out.lines() {
        assert!(console::measure_text_width(line) <= 100, "{line}");
    }
}

#[test]
fn usage_output_has_no_colour_codes_when_piped() {
    let sb = usage_sandbox();
    let stub = usage_stub();
    for args in [&["usage"][..], &["--no-color", "usage"]] {
        let out = stdout_of(
            sb.mcc()
                .env_remove("NO_COLOR")
                .env("CLICOLOR_FORCE", "1")
                .env("MCC_USAGE_URL", &stub.url)
                .args(args),
        );
        assert!(out.contains('█') && out.contains("42%"), "{out}");
        assert!(!out.contains('\x1b'), "{out:?}");
    }
}

// ---- the statusline cache (the default) and the opt-in live lookup ----------

/// default + `work` logged in and `lab` logged out, the live lookup off (the
/// default): usage comes from what `mcc statusline` cached.
fn cache_sandbox() -> common::Sandbox {
    let sb = common::Sandbox::new();
    sb.seed_default();
    common::with_profile(&sb, "work", "--clone");
    common::with_profile(&sb, "lab", "--fresh");
    sb.seed_oauth(
        ".claude",
        "test-token-default",
        common::now_ms() + common::HOUR_MS,
    );
    sb.seed_oauth(
        ".mcc/profiles/work",
        "test-token-work",
        common::now_ms() + common::HOUR_MS,
    );
    sb.seed_keychain(
        "Claude Code-credentials",
        "test-token-default",
        common::now_ms() + common::HOUR_MS,
    );
    // default: both windows, cached 12 minutes ago; work: the weekly window
    // only, an hour ago; lab: nothing cached.
    common::seed_usage_cache(
        &sb,
        "default",
        Some((42.4, 2 * 3600 + 14 * 60)),
        Some((18.0, 3 * 86400 + 4 * 3600)),
        12 * 60 + 5,
    );
    common::seed_usage_cache(
        &sb,
        "work",
        None,
        Some((64.0, 3 * 86400 + 4 * 3600)),
        3600 + 5,
    );
    sb
}

/// Nothing may read a token or reach the network: the stub stays unasked and
/// the fake `security` is never run.
fn assert_no_token_lookup(sb: &common::Sandbox, stub: &common::UsageStub) {
    assert!(stub.requests().is_empty(), "{:?}", stub.requests());
    assert!(!sb.exists("security.log"), "the keychain was read");
}

#[test]
fn usage_reads_the_statusline_cache_by_default() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    let o = sb
        .mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .arg("usage")
        .assert()
        .success();
    let out = String::from_utf8(o.get_output().stdout.clone()).unwrap();
    let err = String::from_utf8(o.get_output().stderr.clone()).unwrap();
    assert_match(r"(?m)^# PROFILE .* RESETS IN\s+PACE\s+UPDATED$", &out);
    assert_match(
        &format!(
            r"(?m)^\d+ default ★  just now     unknown     ████░░░░░░ 42%  2h 14m {LOCAL_TIME}  ██░░░░░░░░ 18%  3d 4h {LOCAL_TIME}  {UNUSED}  12m ago$"
        ),
        &out,
    );
    assert_match(
        &format!(
            r"(?m)^\d+ work       unknown      unknown     —\s+██████░░░░ 64%  3d 4h {LOCAL_TIME}  on pace\s+1h ago$"
        ),
        &out,
    );
    // No cached data: a dash, and a hint to use /usage.
    assert_match(
        r"(?m)^\d+ lab        unknown      unknown     — \(no usage cached; run /usage\)$",
        &out,
    );
    assert!(err.contains("no recent usage cached for `lab`"), "{err}");
    assert!(err.contains("/usage"), "{err}");
    assert!(!err.contains("Live usage lookup"), "{err}");
    assert_no_token_lookup(&sb, &stub);

    let arr = usage_json(&stdout_of(sb.mcc().args(["usage", "--json"])));
    let d = &by_name(&arr, "default")["usage"];
    assert_eq!(d["status"], "ok");
    assert_eq!(d["source"], "cache");
    assert_eq!(d["five_hour"]["percent"], 42.4);
    assert!(d["updated_at"].as_str().unwrap().ends_with('Z'));
    let lab = &by_name(&arr, "lab")["usage"];
    assert_eq!(lab["status"], "unavailable");
    assert_eq!(lab["reason"], "no_data");
    assert_eq!(lab["source"], "cache");
}

#[test]
fn cached_usage_fits_80_columns() {
    // The cached table (UPDATED column, a profile with nothing cached) keeps
    // to 80 columns: UPDATED goes before the 5-cell bar, and LAST ACTIVE and
    // LOGIN ENDS stay (#100).
    let sb = cache_sandbox();
    let stub = usage_stub();
    for cols in ["80", "76"] {
        let out = stdout_of(
            sb.mcc()
                .env("MCC_USAGE_URL", &stub.url)
                .env("COLUMNS", cols)
                .arg("usage"),
        );
        let header = out.lines().next().unwrap_or_default();
        assert!(
            header.contains("LAST ACTIVE") && header.contains("LOGIN ENDS"),
            "{out}"
        );
        for line in out.lines() {
            assert!(
                console::measure_text_width(line) <= cols.parse().unwrap(),
                "{cols} columns: {line}"
            );
        }
        assert_match(
            r"(?m)^\d+ lab        unknown      unknown     — \(no usage cached; run /usage\)$",
            &out,
        );
    }
    let out = stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .env("COLUMNS", "80")
            .arg("usage"),
    );
    assert_match(
        r"(?m)^\d+ default ★  just now     unknown     ██░░░ 42%  2h 14m     █░░░░ 18%  3d 4h$",
        &out,
    );
    assert!(!out.contains("UPDATED"), "{out}");
}

#[test]
fn model_limits_are_columns_of_the_table_unless_too_narrow() {
    // default's Fable limit, saved by `mcc usage --all` 2 hours ago, resets
    // with its weekly window.
    let sb = cache_sandbox();
    let now = chrono::Utc::now();
    let secs = |s: i64| {
        (now + chrono::Duration::seconds(s)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    };
    sb.write(
        ".mcc/state/default/usage-extras.json",
        &serde_json::json!({
            "updated_at": secs(-2 * 3600),
            "models": [{"model": "Fable", "percent": 31.0, "resets_at": secs(3 * 86400 + 4 * 3600)}],
            "credits": null,
        })
        .to_string(),
    );
    let stub = usage_stub();
    let run = |cols: &str| {
        stdout_of(
            sb.mcc()
                .env("MCC_USAGE_URL", &stub.url)
                .env("COLUMNS", cols)
                .arg("usage"),
        )
    };
    // Wide: one table, FABLE right after the weekly window, without a
    // RESETS IN of its own, and the saved limit's age beside the usage's.
    let wide = run("500");
    assert_match(
        r"(?m)^# PROFILE .* WEEKLY\s+FABLE\s+RESETS IN\s+PACE\s+UPDATED$",
        &wide,
    );
    assert_match(
        &format!(
            r"(?m)^\d+ default ★ .* 18%\s+███░░░░░░░ 31%\s+3d 4h .*  {UNUSED}  12m ago, Fable 2h ago$"
        ),
        &wide,
    );
    assert_match(
        r"(?m)^\d+ work .* 64%  —\s+3d 4h .*  on pace\s+1h ago$",
        &wide,
    );
    assert!(!wide.contains("MODEL"), "{wide}");
    // 80 columns: the table fits without them, and they go under it.
    let narrow = run("80");
    for line in narrow.lines() {
        assert!(console::measure_text_width(line) <= 80, "{line}");
    }
    let header = narrow.lines().next().unwrap_or_default();
    assert!(!header.contains("FABLE"), "{narrow}");
    assert_match(
        r"(?m)^PROFILE\s+MODEL\s+WEEKLY\s+RESETS IN\s+UPDATED$",
        &narrow,
    );
    assert_match(r"(?m)^default\s+Fable\s+.*31%\s+3d 4h\s+2h ago$", &narrow);
    // 110 columns: the table would fit FABLE only by dropping its UPDATED
    // column, so the extras stay in the block and the table keeps its
    // 10-cell bars and UPDATED (#178).
    let mid = run("110");
    let header = mid.lines().next().unwrap_or_default();
    assert!(!header.contains("FABLE"), "{mid}");
    assert_match(r"(?m)^# PROFILE .* WEEKLY\s+RESETS IN\s+UPDATED$", &mid);
    assert_match(
        r"(?m)^\d+ default ★ .* ██░░░░░░░░ 18%\s+3d 4h\s+12m ago$",
        &mid,
    );
    assert_match(
        r"(?m)^default\s+Fable\s+███░░░░░░░ 31%\s+3d 4h\s+2h ago$",
        &mid,
    );
    assert_no_token_lookup(&sb, &stub);
}

/// Save `profile`'s extras as `mcc usage --all` does, 2 hours ago:
/// `models` (each resetting with the weekly window) and `credits`.
fn save_extras(
    sb: &common::Sandbox,
    profile: &str,
    models: serde_json::Value,
    credits: serde_json::Value,
) {
    let now = chrono::Utc::now();
    let at = |s: i64| {
        (now + chrono::Duration::seconds(s)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    };
    let models: Vec<serde_json::Value> = models
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let mut m = m.clone();
            m["resets_at"] = at(3 * 86400 + 4 * 3600).into();
            m
        })
        .collect();
    sb.write(
        &format!(".mcc/state/{profile}/usage-extras.json"),
        &serde_json::json!({
            "updated_at": at(-2 * 3600),
            "models": models,
            "credits": credits,
        })
        .to_string(),
    );
}

/// The width of the bar before `42%` on default's row, 0 without one.
fn five_hour_bar(out: &str) -> usize {
    let row = out
        .lines()
        .find(|l| l.contains(" default "))
        .unwrap_or_default();
    regex::Regex::new(r"([█░]+) 42%")
        .unwrap()
        .captures(row)
        .map_or(0, |c| c[1].chars().count())
}

#[test]
fn model_limits_never_cost_the_table_its_bars_or_updated() {
    // The same profiles with and without default's saved Fable limit: at
    // every width, the table with it keeps the bar and UPDATED column the
    // table without it has; past that, the limit goes in the block (#178).
    let plain = cache_sandbox();
    let sb = cache_sandbox();
    save_extras(
        &sb,
        "default",
        serde_json::json!([{"model": "Fable", "percent": 31.0}]),
        serde_json::Value::Null,
    );
    let stub = usage_stub();
    let run = |sb: &common::Sandbox, cols: &str| {
        stdout_of(
            sb.mcc()
                .env("MCC_USAGE_URL", &stub.url)
                .env("COLUMNS", cols)
                .arg("usage"),
        )
    };
    for cols in ["80", "90", "95", "100", "105", "110", "120", "500"] {
        let (without, with) = (run(&plain, cols), run(&sb, cols));
        let has_updated = |out: &str| out.lines().next().unwrap_or_default().contains("UPDATED");
        assert!(five_hour_bar(&without) > 0, "{cols} columns: {without}");
        assert!(
            five_hour_bar(&with) >= five_hour_bar(&without),
            "{cols} columns, a narrower bar:\n{with}\nthan:\n{without}"
        );
        assert!(
            has_updated(&with) || !has_updated(&without),
            "{cols} columns, UPDATED dropped:\n{with}\nthan:\n{without}"
        );
        // Either way, the limit shows: in the table or in the block.
        assert!(with.contains("31%"), "{cols} columns: {with}");
    }
    // 95 columns: FABLE would cost the table its 10-cell bars and UPDATED,
    // so the limit goes in the block under it.
    let mid = run(&sb, "95");
    let header = mid.lines().next().unwrap_or_default();
    assert!(!header.contains("FABLE"), "{mid}");
    assert_match(r"(?m)^# PROFILE .* WEEKLY\s+RESETS IN\s+UPDATED$", &mid);
    assert_match(r"(?m)^default\s+Fable\s+[█░]+ 31%\s+3d 4h\s+2h ago$", &mid);
    for line in mid.lines() {
        assert!(console::measure_text_width(line) <= 95, "{line}");
    }
    assert_no_token_lookup(&sb, &stub);
}

#[test]
fn saved_credits_of_a_row_without_usage_stay_in_the_block() {
    // lab has no usage cached but credits saved by `mcc usage --all`;
    // default's Fable limit and work's credits are columns of the wide
    // table. lab's reason spans the table's usage cells, so its credits go
    // under the table instead (#178).
    let sb = cache_sandbox();
    save_extras(
        &sb,
        "default",
        serde_json::json!([{"model": "Fable", "percent": 31.0}]),
        serde_json::Value::Null,
    );
    let usd =
        |minor: i64| serde_json::json!({"amount_minor": minor, "currency": "USD", "exponent": 2});
    save_extras(
        &sb,
        "lab",
        serde_json::json!([]),
        serde_json::json!({"enabled": true, "used": usd(320), "limit": usd(5000), "balance": null}),
    );
    save_extras(
        &sb,
        "work",
        serde_json::json!([]),
        serde_json::json!({"enabled": true, "used": usd(1200), "limit": null, "balance": null}),
    );
    let stub = usage_stub();
    let out = stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .env("COLUMNS", "500")
            .arg("usage"),
    );
    assert_match(
        r"(?m)^# PROFILE .* WEEKLY\s+FABLE\s+CREDITS\s+RESETS IN\s+PACE\s+UPDATED$",
        &out,
    );
    // Credits and no model limit: "credits" names the saved age.
    assert_match(
        r"(?m)^\d+ work .* 64%  —\s+\$12\.00 used\s+3d 4h .*  on pace\s+1h ago, credits 2h ago$",
        &out,
    );
    assert_match(
        r"(?m)^\d+ lab        unknown      unknown     — \(no usage cached; run /usage\)$",
        &out,
    );
    assert_match(
        r"(?m)^PROFILE\s+MODEL\s+WEEKLY\s+RESETS IN\s+CREDITS\s+UPDATED$",
        &out,
    );
    assert_match(r"(?m)^lab\s+—\s+\$3\.20 of \$50\.00 used\s+2h ago$", &out);
    // default's and work's extras are in the table only, not again below.
    assert!(
        !out.lines()
            .any(|l| l.starts_with("default ") || l.starts_with("work ")),
        "{out}"
    );
    assert_no_token_lookup(&sb, &stub);
}

/// cache_sandbox, plus `lab`'s weekly usage cached without a reset time
/// and `new`'s a week whose first hour has just gone (#180).
fn pace_sandbox() -> common::Sandbox {
    let sb = cache_sandbox();
    common::with_profile(&sb, "new", "--fresh");
    sb.write(
        ".mcc/state/lab/usage.json",
        &serde_json::json!({
            "profile": "lab",
            "updated_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "five_hour": null,
            "seven_day": {"used_percentage": 30.0, "resets_at": null},
        })
        .to_string(),
    );
    common::seed_usage_cache(&sb, "new", None, Some((2.0, 7 * 86400 - 3600)), 60);
    sb
}

#[test]
fn usage_shows_each_accounts_weekly_pace_where_it_is_known() {
    let sb = pace_sandbox();
    let stub = usage_stub();
    let out = stdout_of(sb.mcc().env("MCC_USAGE_URL", &stub.url).arg("usage"));
    assert_match(r"(?m)^# PROFILE .* RESETS IN\s+PACE\s+UPDATED$", &out);
    // default has used 18% with 4 of its 7 days gone: well short.
    assert_match(
        &format!(r"(?m)^\d+ default ★ .* 18%  3d 4h {LOCAL_TIME}\s+{UNUSED}  12m ago$"),
        &out,
    );
    assert_match(
        &format!(r"(?m)^\d+ work .* 64%  3d 4h {LOCAL_TIME}\s+on pace\s+1h ago$"),
        &out,
    );
    // No reset time, or too little of the week gone to tell: no guess.
    assert_match(r"(?m)^\d+ lab .* 30%\s+—\s+just now$", &out);
    assert_match(
        &format!(r"(?m)^\d+ new .* 2%\s+6d 23h {LOCAL_TIME}  —\s+1m ago$"),
        &out,
    );

    for flag in ["--json", "--json-v2"] {
        let doc = json(stdout_of(sb.mcc().args(["usage", flag])).as_bytes());
        let arr = doc
            .get("profiles")
            .unwrap_or(&doc)
            .as_array()
            .unwrap()
            .clone();
        let d = &by_name(&arr, "default")["pacing"];
        assert_eq!(d["on_pace"], false, "{flag}: {d}");
        let unused = d["unused_percent"].as_u64().unwrap();
        assert!((1..100).contains(&unused), "{flag}: {d}");
        assert_eq!(
            by_name(&arr, "work")["pacing"],
            serde_json::json!({"on_pace": true, "unused_percent": 0}),
            "{flag}"
        );
        for name in ["lab", "new"] {
            let p = by_name(&arr, name);
            assert_eq!(p["usage"]["status"], "ok", "{flag}: {p}");
            assert!(p.get("pacing").is_none(), "{flag}: {p}");
        }
    }
    assert_no_token_lookup(&sb, &stub);
}

#[test]
fn weekly_pace_stays_visible_at_80_columns() {
    // At 80 columns the table can't keep its bars with a PACE column, so
    // the pace goes in a block under it (#180), as the model limits do.
    let sb = pace_sandbox();
    let stub = usage_stub();
    for cols in ["80", "76"] {
        let out = stdout_of(
            sb.mcc()
                .env("MCC_USAGE_URL", &stub.url)
                .env("COLUMNS", cols)
                .arg("usage"),
        );
        for line in out.lines() {
            assert!(
                console::measure_text_width(line) <= cols.parse().unwrap(),
                "{cols} columns: {line}"
            );
        }
        let header = out.lines().next().unwrap_or_default();
        assert!(!header.contains("PACE"), "{out}");
        assert_match(r"(?m)^PROFILE\s+PACE$", &out);
        assert_match(&format!(r"(?m)^default\s+{UNUSED}$"), &out);
        assert_match(r"(?m)^work\s+on pace$", &out);
        assert!(
            !out.lines()
                .any(|l| l.starts_with("lab ") || l.starts_with("new ")),
            "{out}"
        );
    }
    // The block costs the table nothing: at 80 columns it keeps a bar.
    let out = stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .env("COLUMNS", "80")
            .arg("usage"),
    );
    assert!(five_hour_bar(&out) > 0, "{out}");
}

#[test]
fn weekly_pace_never_pushes_model_limits_out_of_the_table() {
    // 135 columns fit the table with FABLE (#176) but not with PACE too:
    // FABLE stays a column and the pace goes in its block (#180).
    let sb = cache_sandbox();
    save_extras(
        &sb,
        "default",
        serde_json::json!([{"model": "Fable", "percent": 31.0}]),
        serde_json::Value::Null,
    );
    let stub = usage_stub();
    let run = |cols: &str| {
        stdout_of(
            sb.mcc()
                .env("MCC_USAGE_URL", &stub.url)
                .env("COLUMNS", cols)
                .arg("usage"),
        )
    };
    let out = run("135");
    assert_match(
        r"(?m)^# PROFILE .* WEEKLY\s+FABLE\s+RESETS IN\s+UPDATED$",
        &out,
    );
    assert_match(r"(?m)^PROFILE\s+PACE$", &out);
    assert_match(&format!(r"(?m)^default\s+{UNUSED}$"), &out);
    for line in out.lines() {
        assert!(console::measure_text_width(line) <= 135, "{line}");
    }
    // Wide enough for both: one table, no block.
    let wide = run("500");
    assert_match(
        r"(?m)^# PROFILE .* FABLE\s+RESETS IN\s+PACE\s+UPDATED$",
        &wide,
    );
    assert!(!wide.contains("\nPROFILE"), "{wide}");
}

#[test]
fn cached_usage_past_its_reset_is_obsolete() {
    let sb = cache_sandbox();
    // default's 5-hour window reset a minute ago; work's only window too.
    common::seed_usage_cache(
        &sb,
        "default",
        Some((99.0, -60)),
        Some((18.0, 3 * 86400)),
        6 * 3600,
    );
    common::seed_usage_cache(&sb, "work", None, Some((64.0, -60)), 8 * 86400);
    let arr = usage_json(&stdout_of(sb.mcc().args(["usage", "--json"])));
    let d = &by_name(&arr, "default")["usage"];
    assert_eq!(d["status"], "ok");
    assert_eq!(d["five_hour"], serde_json::Value::Null);
    assert_eq!(d["weekly"]["percent"], 18.0);
    assert_eq!(by_name(&arr, "work")["usage"]["reason"], "no_data");
    let out = stdout_of(sb.mcc().arg("usage"));
    assert_match(
        r"(?m)^\d+ work       unknown      unknown     — \(no usage cached; run /usage\)$",
        &out,
    );
}

#[test]
fn list_reads_the_statusline_cache_and_shows_its_age() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    let o = sb
        .mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .arg("list")
        .assert()
        .success();
    let out = String::from_utf8(o.get_output().stdout.clone()).unwrap();
    let err = String::from_utf8(o.get_output().stderr.clone()).unwrap();
    // The table keeps to 120 columns; the age is in --long (issue #56).
    assert_match(
        r"(?m)^# NAME\s+ACCOUNT\s+5H\s+WEEK\s+LAST USED\s+SYNC$",
        &out,
    );
    assert_match(
        r"(?m)^\d+ default ★\s+Acme\s+████░░░░░░ 42% \(2h\)\s+██░░░░░░░░ 18% \(3d\)\s",
        &out,
    );
    assert_match(r"(?m)^\d+ lab\s+—\s+—\s+—\s", &out);
    assert!(err.contains("no recent usage cached for `lab`"), "{err}");

    let long = stdout_of(sb.mcc().args(["list", "--long"]));
    assert!(
        long.contains("Usage updated:   12m ago (statusline cache)"),
        "{long}"
    );
    assert!(
        long.contains("Usage:           — (no recent usage cached; run /usage in Claude Code)"),
        "{long}"
    );
    let arr = json(
        &sb.mcc()
            .args(["list", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let arr = arr.as_array().unwrap();
    assert_eq!(by_name(arr, "work")["usage"]["source"], "cache");
    assert_no_token_lookup(&sb, &stub);
}

#[test]
fn run_reads_the_statusline_cache_and_shows_its_age() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    let o = sb
        .mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .args(["run", "--dry-run"])
        .assert()
        .success();
    let err = String::from_utf8(o.get_output().stderr.clone()).unwrap();
    assert!(
        err.contains(
            "would start `default` — no project default here or in a parent folder (5h 42%, week 18% used · 12m ago)"
        ),
        "{err}"
    );
    // A cached window at its limit stops `mcc run` like a live one.
    common::seed_usage_cache(&sb, "default", Some((100.0, 35 * 60)), None, 60);
    sb.mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .args(["run", "--dry-run"])
        .assert()
        .stderr(predicate::str::contains(
            "`default` (no project default here or in a parent folder) is at its 5-hour limit, resets in 35m",
        ));
    assert_no_token_lookup(&sb, &stub);
}

#[test]
fn live_lookup_shows_its_disclosure_once_and_records_it() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    let cfg = sb.read(".mcc/config.toml");
    sb.write(
        ".mcc/config.toml",
        &cfg.replacen("[usage]\n", "[usage]\n# opted in by hand\nlive = true\n", 1),
    );
    // Commands that don't look usage up neither show nor record it.
    for args in [
        &["list", "--no-usage"][..],
        &["run", "--dry-run", "--profile", "work"],
    ] {
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .args(args)
            .assert()
            .success()
            .stderr(predicate::str::contains("Live usage lookup").not());
    }
    sb.mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .env("MCC_NO_USAGE", "1")
        .arg("usage")
        .assert()
        .success()
        .stderr(predicate::str::contains("Live usage lookup").not());
    assert!(!sb.read(".mcc/config.toml").contains("live_disclosed_at"));
    assert!(stub.requests().is_empty());

    let o = sb
        .mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .arg("usage")
        .assert()
        .success();
    let err = String::from_utf8(o.get_output().stderr.clone()).unwrap();
    assert!(
        err.contains("⚠ Live usage lookup is on ([usage] live = true"),
        "{err}"
    );
    assert!(err.contains("OAuth access token"), "{err}");
    let cfg = sb.read(".mcc/config.toml");
    assert!(cfg.contains("# opted in by hand\nlive = true\n"), "{cfg}");
    assert!(
        regex::Regex::new(r#"(?m)^live_disclosed_at = "\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ"$"#)
            .unwrap()
            .is_match(&cfg),
        "{cfg}"
    );
    // Live numbers, no UPDATED column.
    let out = String::from_utf8(o.get_output().stdout.clone()).unwrap();
    assert!(!out.contains("UPDATED"), "{out}");
    assert_eq!(stub.tokens(), ["test-token-default", "test-token-work"]);

    // Shown once: later commands look usage up quietly.
    for args in [&["usage"][..], &["list"]] {
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .args(args)
            .assert()
            .success()
            .stderr(predicate::str::contains("Live usage lookup").not());
    }
    let arr = usage_json(&stdout_of(
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .args(["usage", "--json"]),
    ));
    assert_eq!(by_name(&arr, "default")["usage"]["source"], "live");
}

#[test]
fn live_lookup_reads_the_keychain_without_user() {
    use sha2::{Digest, Sha256};
    let sb = usage_sandbox();
    // `work` is logged in through the keychain only.
    std::fs::remove_file(sb.path(".mcc/profiles/work/.credentials.json")).unwrap();
    let work_dir = sb.path(".mcc/profiles/work").display().to_string();
    let hash: String = Sha256::digest(work_dir.as_bytes())[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let service = format!("Claude Code-credentials-{hash}");
    sb.seed_keychain(
        &service,
        "test-token-work",
        common::now_ms() + common::HOUR_MS,
    );
    // The login name, as the system knows it.
    let id = std::process::Command::new("id")
        .arg("-un")
        .output()
        .unwrap();
    let account = String::from_utf8(id.stdout).unwrap().trim().to_string();
    assert!(!account.is_empty());
    let stub = usage_stub();

    // launchd, cron and IDE tasks may run without USER.
    let arr = usage_json(&stdout_of(
        sb.mcc()
            .env_remove("USER")
            .env("FAKE_KEYCHAIN_ACCOUNT", &account)
            .env("MCC_USAGE_URL", &stub.url)
            .args(["usage", "--json"]),
    ));
    let work = &by_name(&arr, "work")["usage"];
    assert_eq!(work["status"], "ok", "{work}");
    assert_eq!(work["weekly"]["percent"], 64.0);
    assert_eq!(stub.tokens(), ["test-token-default", "test-token-work"]);
    let calls = sb.read("security.log");
    assert!(
        calls.contains(&format!(
            "find-generic-password -s {service} -a {account} -w"
        )),
        "{calls}"
    );
}

// ---- `mcc usage --all`: every account looked up live, on demand (#94) ------

/// The risk notice `mcc usage --all` prints each time, verbatim (issue #94).
const ALL_NOTE: &str = "⚠ --all looks usage up live for every account, the default included: mcc reads each profile's Claude Code login (its OAuth access token, from .credentials.json or the macOS Keychain) and sends it to Anthropic's undocumented, rate-limited usage endpoint (https://api.anthropic.com/api/oauth/usage). Anthropic says third-party tools may not collect or intermediate Claude.ai credentials (https://code.claude.com/docs/en/legal-and-compliance), so use this at your own discretion, only with accounts you own, and never to get around usage limits. For an account whose token has expired, it also starts one tiny Claude Code session as that profile (`claude -p ok`, in a project mapped to it, else in a new empty folder), so Claude Code refreshes the token itself; that uses a little quota. Without --all, `mcc usage` reads the `mcc statusline` cache (unless `[usage] live = true`).";

/// True when `stderr` carries the `--all` notice as a line of its own.
fn has_all_note(stderr: &str) -> bool {
    stderr.lines().any(|l| l == ALL_NOTE)
}

/// `mcc usage --all` with the stub as the usage endpoint: (stdout, stderr).
fn usage_all(sb: &common::Sandbox, stub: &common::UsageStub, args: &[&str]) -> (String, String) {
    let o = sb
        .mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .args(args)
        .assert()
        .success();
    let out = o.get_output();
    (
        String::from_utf8(out.stdout.clone()).unwrap(),
        String::from_utf8(out.stderr.clone()).unwrap(),
    )
}

#[test]
fn usage_all_looks_every_account_up_live_with_a_risk_notice() {
    // The live lookup is off in the config: --all alone turns it on.
    let sb = cache_sandbox();
    let stub = usage_stub();
    let cfg = sb.read(".mcc/config.toml");
    let (out, err) = usage_all(&sb, &stub, &["usage", "--all"]);

    // Every account, the default included, with its own login.
    assert_eq!(stub.tokens(), ["test-token-default", "test-token-work"]);
    // Live numbers: no UPDATED column, work's 5-hour window (not cached),
    // and the logged-out `lab` is unavailable rather than uncached.
    assert!(!out.contains("UPDATED"), "{out}");
    assert_match(
        &format!(
            r"(?m)^\d+ default ★  just now     unknown     ████░░░░░░ 42%  2h 14m {LOCAL_TIME}  ██░░░░░░░░ 18%  3d 4h {LOCAL_TIME}  {UNUSED}$"
        ),
        &out,
    );
    assert_match(
        &format!(
            r"(?m)^\d+ work       unknown      unknown     █░░░░░░░░░ 7%   2h 14m {LOCAL_TIME}  ██████░░░░ 64%  3d 4h {LOCAL_TIME}  on pace$"
        ),
        &out,
    );
    assert_match(
        r"(?m)^\d+ lab        unknown      unknown     unavailable \(not logged in\)$",
        &out,
    );

    // The risk notice, on a line of its own; not the config's disclosure,
    // and the config untouched: no opt-in, no acknowledgement.
    assert!(has_all_note(&err), "{err}");
    assert!(!err.contains("Live usage lookup is on"), "{err}");
    assert_eq!(sb.read(".mcc/config.toml"), cfg);

    // Each time, not once.
    let (_, err) = usage_all(&sb, &stub, &["usage", "--all"]);
    assert!(has_all_note(&err), "{err}");
    assert_eq!(stub.tokens().len(), 4);
}

#[test]
fn usage_all_saves_what_it_finds_for_the_next_plain_usage() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    // `lab` is logged out, so its live lookup fails: its own cache stays.
    common::seed_usage_cache(&sb, "lab", None, Some((12.0, 86400)), 600);
    let lab = sb.read(".mcc/state/lab/usage.json");
    usage_all(&sb, &stub, &["usage", "--all"]);
    assert_eq!(sb.read(".mcc/state/lab/usage.json"), lab);

    // Plain `mcc usage` now shows the live numbers from the cache, with their
    // age: work's 5-hour window was never cached before --all.
    let requests = stub.requests().len();
    let keychain = || sb.exists("security.log").then(|| sb.read("security.log"));
    let keychain_before = keychain();
    let out = stdout_of(sb.mcc().env("MCC_USAGE_URL", &stub.url).arg("usage"));
    // The weekly resets are 1 and 3 days away, whose dates can differ in
    // width ("Sun Nov 8", "Tue Nov 10"), so the gap before UPDATED varies.
    assert_match(r"(?m)^# PROFILE .* RESETS IN\s+PACE\s+UPDATED$", &out);
    assert_match(
        &format!(
            r"(?m)^\d+ default ★  just now     unknown     ████░░░░░░ 42%  2h 14m {LOCAL_TIME}  ██░░░░░░░░ 18%  3d 4h {LOCAL_TIME}\s{{2,}}{UNUSED}  just now$"
        ),
        &out,
    );
    assert_match(
        &format!(
            r"(?m)^\d+ work       unknown      unknown     █░░░░░░░░░ 7%   2h 14m {LOCAL_TIME}  ██████░░░░ 64%  3d 4h {LOCAL_TIME}\s{{2,}}on pace\s+just now$"
        ),
        &out,
    );
    assert_match(
        &format!(
            r"(?m)^\d+ lab        unknown      unknown     —\s+█░░░░░░░░░ 12%  1d 0h {LOCAL_TIME}\s{{2,}}{UNUSED}  10m ago$"
        ),
        &out,
    );
    // Read from the cache: no token, no request.
    assert_eq!(stub.requests().len(), requests);
    assert_eq!(keychain(), keychain_before);

    let arr = usage_json(&stdout_of(sb.mcc().args(["usage", "--json"])));
    let w = &by_name(&arr, "work")["usage"];
    assert_eq!(w["source"], "cache");
    assert_eq!(w["five_hour"]["percent"], 7.0);
}

#[test]
fn usage_all_keeps_the_notice_off_stdout_and_on_with_quiet() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    // --json: the notice goes to stderr only, so stdout stays parseable.
    let (out, err) = usage_all(&sb, &stub, &["usage", "--all", "--json"]);
    let arr = usage_json(&out);
    assert_eq!(arr.len(), 3, "{out}");
    let d = &by_name(&arr, "default")["usage"];
    assert_eq!(d["source"], "live");
    assert_eq!(d["updated_at"], serde_json::Value::Null);
    assert_eq!(by_name(&arr, "work")["usage"]["five_hour"]["percent"], 7.0);
    assert_eq!(by_name(&arr, "lab")["usage"]["reason"], "not_logged_in");
    assert!(!out.contains('⚠'), "{out}");
    assert!(has_all_note(&err), "{err}");

    // --quiet drops hints, never the notice.
    let (out, err) = usage_all(&sb, &stub, &["-q", "usage", "--all"]);
    assert!(out.contains("42%"), "{out}");
    assert!(has_all_note(&err), "{err}");
}

#[test]
fn usage_all_respects_mcc_no_usage_and_takes_no_profile() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    // MCC_NO_USAGE wins: no lookup, so no notice either.
    let o = sb
        .mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .env("MCC_NO_USAGE", "1")
        .args(["usage", "--all"])
        .assert()
        .success();
    let out = String::from_utf8(o.get_output().stdout.clone()).unwrap();
    let err = String::from_utf8(o.get_output().stderr.clone()).unwrap();
    assert_eq!(
        out.matches("  — (not fetched: --no-usage or MCC_NO_USAGE)\n")
            .count(),
        3,
        "{out}"
    );
    assert!(!err.contains("⚠ --all"), "{err}");

    // One profile, or every account: not both (a usage error).
    sb.mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .args(["usage", "work", "--all"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--all").and(predicate::str::contains("⚠").not()));
    assert_no_token_lookup(&sb, &stub);
}

#[test]
fn usage_help_documents_all_and_its_notice() {
    let sb = common::Sandbox::new();
    let help = stdout_of(sb.mcc().args(["usage", "--help"]));
    for needle in [
        "--all",
        "mcc usage --all",
        "risk notice",
        "MCC_NO_USAGE=1 still skips usage",
    ] {
        assert!(help.contains(needle), "missing {needle:?} in:\n{help}");
    }
    // clap wraps long lines; the note's words are all there, in order.
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(words(&help).contains(&words(ALL_NOTE)), "{help}");
}

#[test]
fn usage_without_devin_has_no_devin_block() {
    // #124: Devin shows only when its CLI's login exists; the sandbox has
    // none, so the output is the profiles' alone.
    let sb = usage_sandbox();
    let stub = usage_stub();
    let o = sb
        .mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .args(["usage", "--all"])
        .assert()
        .success();
    let out = String::from_utf8(o.get_output().stdout.clone()).unwrap();
    let err = String::from_utf8(o.get_output().stderr.clone()).unwrap();
    assert!(!out.contains("PROVIDER") && !out.contains("devin"), "{out}");
    assert!(!err.contains("Devin"), "{err}");
    let arr = usage_json(&stdout_of(sb.mcc().args(["usage", "--json"])));
    assert!(arr.iter().all(|p| p["provider"] == "claude"), "{arr:?}");
}

// ---- the row order (--sort, [usage] sort; #126) ------------------------------

/// default (5h 42.4% resets in 1h, week 18% resets in 5d), `work` (5h 7%
/// in 4h, week 64% in 1d) and `lab` (a 5-hour window without a reset
/// time, no weekly), all from the statusline cache — so every order puts
/// the rows differently.
fn sort_sandbox() -> common::Sandbox {
    let sb = common::Sandbox::new();
    sb.seed_default();
    common::with_profile(&sb, "work", "--clone");
    common::with_profile(&sb, "lab", "--fresh");
    common::seed_usage_cache(
        &sb,
        "default",
        Some((42.4, 3600)),
        Some((18.0, 5 * 86400)),
        600,
    );
    common::seed_usage_cache(&sb, "work", Some((7.0, 4 * 3600)), Some((64.0, 86400)), 600);
    sb.write(
        ".mcc/state/lab/usage.json",
        &serde_json::json!({
            "profile": "lab",
            "updated_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "five_hour": {"used_percentage": 90.0, "resets_at": null},
            "seven_day": null,
        })
        .to_string(),
    );
    sb
}

/// The profile names in `mcc usage` table order (the header skipped).
fn row_order(out: &str) -> Vec<String> {
    out.lines()
        .skip(1)
        .filter(|l| !l.is_empty())
        .map(|l| {
            common::unnumbered(l)
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

#[test]
fn usage_sorts_by_weekly_usage_by_default_and_keeps_rows_without_it() {
    let sb = sort_sandbox();
    // default (18%) before work (64%); lab has no weekly window, last.
    let out = stdout_of(sb.mcc().arg("usage"));
    assert_eq!(row_order(&out), ["default", "work", "lab"], "{out}");
    assert!(
        out.lines().nth(1).unwrap().starts_with("1 default ★"),
        "{out}"
    );
    // --json shares the same order.
    let arr = usage_json(&stdout_of(sb.mcc().args(["usage", "--json"])));
    let names: Vec<&str> = arr.iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["default", "work", "lab"]);
}

#[test]
fn usage_sort_orders_the_rows_as_asked() {
    let sb = sort_sandbox();
    for (order, want) in [
        ("name", ["default", "lab", "work"]),
        // lab has a 5-hour window, so it counts here.
        ("five-hour", ["work", "default", "lab"]),
        // Soonest reset first; lab's window has no reset time, so last.
        ("five-hour-reset", ["default", "work", "lab"]),
        ("weekly", ["default", "work", "lab"]),
        ("weekly-reset", ["work", "default", "lab"]),
    ] {
        let out = stdout_of(sb.mcc().args(["usage", "--sort", order]));
        assert_eq!(row_order(&out), want, "--sort {order}\n{out}");
    }
}

#[test]
fn weekly_pace_never_changes_the_row_order() {
    // #180: the same profiles and percentages with and without reset times
    // (so with and without a pace) are in the same order, whatever the
    // order asked for that doesn't read the reset times.
    let paced = sort_sandbox();
    let unpaced = sort_sandbox();
    for name in ["default", "work"] {
        let rel = format!(".mcc/state/{name}/usage.json");
        let mut record = json(unpaced.read(&rel).as_bytes());
        record["seven_day"]["resets_at"] = serde_json::Value::Null;
        unpaced.write(&rel, &record.to_string());
    }
    let order = |sb: &common::Sandbox, args: &[&str]| {
        let out = stdout_of(sb.mcc().args(args));
        (row_order(&out), out)
    };
    for args in [
        &["usage"][..],
        &["usage", "--sort", "weekly"],
        &["usage", "--sort", "five-hour"],
        &["usage", "--sort", "name"],
    ] {
        let (with, out) = order(&paced, args);
        assert!(out.contains("PACE"), "{out}");
        let (without, bare) = order(&unpaced, args);
        assert!(!bare.contains("PACE"), "{bare}");
        assert_eq!(
            with, without,
            "{args:?}
{out}
{bare}"
        );
    }
}

#[test]
fn usage_sort_config_sets_the_default_order_and_the_flag_wins() {
    let sb = sort_sandbox();
    sb.mcc()
        .args(["config", "set", "usage.sort", "name"])
        .assert()
        .success();
    let out = stdout_of(sb.mcc().arg("usage"));
    assert_eq!(row_order(&out), ["default", "lab", "work"], "{out}");
    // --sort wins over the configured default for the run.
    let out = stdout_of(sb.mcc().args(["usage", "--sort", "five-hour"]));
    assert_eq!(row_order(&out), ["work", "default", "lab"], "{out}");
}

#[test]
fn usage_sort_rejects_an_unknown_order() {
    let sb = sort_sandbox();
    sb.mcc()
        .args(["usage", "--sort", "bogus"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("invalid value"))
        .stderr(predicate::str::contains("name"))
        .stderr(predicate::str::contains("five-hour-reset"))
        .stderr(predicate::str::contains("weekly-reset"));
}

// ---- --watch (#168) ----------------------------------------------------------

/// `mcc usage` with `args` against `stub`, stopped after `ticks` refreshes
/// with no wait between them (the undocumented test knobs).
fn watch(
    sb: &common::Sandbox,
    stub: &common::UsageStub,
    ticks: u32,
    args: &[&str],
) -> assert_cmd::assert::Assert {
    sb.mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .env("MCC_WATCH_TICKS", ticks.to_string())
        .env("MCC_WATCH_SLEEP_MS", "0")
        .timeout(std::time::Duration::from_secs(60))
        .args(args)
        .assert()
}

fn stdout_text(a: &assert_cmd::assert::Assert) -> String {
    String::from_utf8(a.get_output().stdout.clone()).unwrap()
}

fn stderr_text(a: &assert_cmd::assert::Assert) -> String {
    String::from_utf8(a.get_output().stderr.clone()).unwrap()
}

/// How many tables `out` holds: one per refresh.
fn tables(out: &str) -> usize {
    out.lines().filter(|l| l.starts_with("# PROFILE")).count()
}

/// How many rows of profile `name` `out` holds, over all its tables.
fn rows_of(out: &str, name: &str) -> usize {
    out.lines()
        .filter(|l| common::unnumbered(l).split_whitespace().next() == Some(name))
        .count()
}

#[test]
fn usage_watch_redraws_every_profile_at_each_refresh() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    let a = watch(&sb, &stub, 3, &["usage", "--watch", "5"]).success();
    let out = stdout_text(&a);
    // A table per refresh, each under a line saying how often, when, and
    // how to stop.
    assert_eq!(tables(&out), 3, "{out}");
    let heading =
        regex::Regex::new(r"(?m)^Every 5s · updated \d{2}:\d{2}:\d{2} · Ctrl\+C to quit$").unwrap();
    assert_eq!(heading.find_iter(&out).count(), 3, "{out}");
    // Every account in every table, not only the current one.
    for name in ["default", "work", "lab"] {
        assert_eq!(rows_of(&out, name), 3, "{name}\n{out}");
    }
    // Piped: no screen clearing, no cursor or color escapes.
    assert!(!out.contains('\x1b'), "{out:?}");
    // From the statusline cache, as plain `mcc usage`: no token, no request.
    assert_no_token_lookup(&sb, &stub);
}

#[test]
fn usage_watch_escapes_nothing_when_piped_even_with_colors_allowed() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    let a = sb
        .mcc()
        .env_remove("NO_COLOR")
        .env("CLICOLOR_FORCE", "1")
        .env("MCC_WATCH_TICKS", "2")
        .env("MCC_WATCH_SLEEP_MS", "0")
        .env("MCC_USAGE_URL", &stub.url)
        .timeout(std::time::Duration::from_secs(60))
        .args(["usage", "--watch", "5"])
        .assert()
        .success();
    let out = stdout_text(&a);
    assert_eq!(tables(&out), 2, "{out}");
    assert!(!out.contains('\x1b'), "{out:?}");
}

#[test]
fn usage_watch_refuses_an_interval_under_its_floor() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    // 4 is under the 5-second floor; 5 is the floor itself.
    for secs in ["4", "0"] {
        watch(&sb, &stub, 1, &["usage", "--watch", secs])
            .code(2)
            .stderr(predicate::str::contains("--watch"));
    }
    watch(&sb, &stub, 1, &["usage", "--watch", "5"]).success();
    assert_no_token_lookup(&sb, &stub);
}

#[test]
fn usage_watch_all_looks_every_account_up_live_at_each_refresh() {
    let sb = cache_sandbox();
    let stub = usage_stub();
    // A live lookup needs 60 seconds between refreshes: 59 is refused
    // before any token is read or sent.
    let a = watch(&sb, &stub, 2, &["usage", "--all", "--watch", "59"]).code(2);
    let err = stderr_text(&a);
    assert!(
        err.contains("--watch 59: a live usage lookup needs at least 60 seconds between refreshes"),
        "{err}"
    );
    assert!(err.contains("drop --all"), "{err}");
    assert!(!has_all_note(&err), "{err}");
    assert_no_token_lookup(&sb, &stub);

    let a = watch(&sb, &stub, 2, &["usage", "--all", "--watch", "60"]).success();
    let (out, err) = (stdout_text(&a), stderr_text(&a));
    assert_eq!(tables(&out), 2, "{out}");
    // Each refresh looks up every account with a login (lab has none).
    assert_eq!(
        stub.tokens(),
        [
            "test-token-default",
            "test-token-default",
            "test-token-work",
            "test-token-work"
        ]
    );
    for name in ["default", "work", "lab"] {
        assert_eq!(rows_of(&out, name), 2, "{name}\n{out}");
    }
    // The risk notice once, not at every refresh.
    assert_eq!(err.lines().filter(|l| *l == ALL_NOTE).count(), 1, "{err}");
}

#[test]
fn usage_watch_with_live_config_has_the_live_floor_too() {
    // `[usage] live = true`: plain `mcc usage` looks usage up live.
    let sb = usage_sandbox();
    let stub = usage_stub();
    let a = watch(&sb, &stub, 2, &["usage", "--watch", "59"]).code(2);
    let err = stderr_text(&a);
    assert!(err.contains("at least 60 seconds"), "{err}");
    assert!(err.contains("mcc config set usage.live false"), "{err}");
    assert!(stub.requests().is_empty(), "{:?}", stub.requests());

    let cfg = sb.read(".mcc/config.toml");
    let a = watch(&sb, &stub, 2, &["usage", "--watch", "60"]).success();
    assert_eq!(tables(&stdout_text(&a)), 2);
    assert_eq!(stub.tokens().len(), 4, "{:?}", stub.tokens());
    // The notice was shown before (#171): a reload shows it again nowhere,
    // and writes nothing.
    let err = stderr_text(&a);
    assert!(!err.contains("Live usage lookup"), "{err}");
    assert_eq!(sb.read(".mcc/config.toml"), cfg);
}

#[test]
fn usage_watch_shows_a_profile_added_between_refreshes() {
    let sb = cache_sandbox();
    // The first request of the first refresh adds a profile to the config,
    // as `mcc add` in another terminal would; the next refresh shows it.
    let config = sb.path(".mcc/config.toml");
    let dir = sb.path(".mcc/profiles/extra");
    let added = std::sync::atomic::AtomicBool::new(false);
    let reset = common::rfc3339_in(3600);
    let stub = common::UsageStub::start(move |_| {
        if !added.swap(true, std::sync::atomic::Ordering::SeqCst) {
            std::fs::create_dir_all(&dir).unwrap();
            let mut cfg = std::fs::read_to_string(&config).unwrap();
            cfg.push_str(&format!(
                "\n[profiles.extra]\ndir = {:?}\nmode = \"fresh\"\ncreated_at = \"2026-01-01T00:00:00Z\"\n",
                dir.display().to_string()
            ));
            std::fs::write(&config, cfg).unwrap();
        }
        (
            200,
            format!(
                r#"{{"five_hour":{{"utilization":10,"resets_at":"{reset}"}},"seven_day":{{"utilization":20,"resets_at":"{reset}"}}}}"#
            ),
        )
    });
    let a = watch(&sb, &stub, 2, &["usage", "--all", "--watch", "60"]).success();
    let out = stdout_text(&a);
    assert_eq!(tables(&out), 2, "{out}");
    let second = out.split("# PROFILE").nth(2).unwrap();
    assert_eq!(rows_of(&out, "extra"), 1, "{out}");
    assert_eq!(rows_of(second, "extra"), 1, "{out}");
    assert_eq!(rows_of(&out, "work"), 2, "{out}");
}

#[test]
fn usage_watch_shows_the_live_notice_when_live_is_turned_on_meanwhile() {
    // [usage] live off when the watch starts; `mcc config set usage.live
    // true` in another terminal before the second refresh (#171).
    let sb = cache_sandbox();
    let config = sb.path(".mcc/config.toml");
    // For each request: whether the notice was recorded before it was sent.
    let disclosed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = std::sync::Arc::clone(&disclosed);
    let reset = common::rfc3339_in(3600);
    let stub = common::UsageStub::start(move |_| {
        let cfg = std::fs::read_to_string(&config).unwrap();
        seen.lock().unwrap().push(cfg.contains("live_disclosed_at"));
        (
            200,
            format!(
                r#"{{"five_hour":{{"utilization":10,"resets_at":"{reset}"}},"seven_day":{{"utilization":20,"resets_at":"{reset}"}}}}"#
            ),
        )
    });
    let (out, err) = common::watch_changed_between(
        &sb,
        &["usage", "--watch", "60"],
        &[("MCC_USAGE_URL", &stub.url)],
        3,
        || {
            // The first refresh read the statusline cache only.
            assert!(stub.requests().is_empty(), "{:?}", stub.requests());
            let cfg = sb.read(".mcc/config.toml");
            assert!(!cfg.contains("live"), "{cfg}");
            common::replace_file(
                &sb,
                ".mcc/config.toml",
                &cfg.replacen("[usage]\n", "[usage]\nlive = true\n", 1),
            );
        },
    );
    assert_eq!(tables(&out), 3, "{out}");
    // The next two refreshes look every account with a login up live...
    assert_eq!(
        stub.tokens(),
        [
            "test-token-default",
            "test-token-default",
            "test-token-work",
            "test-token-work"
        ]
    );
    // ...each after the notice was shown and recorded, and it was shown once.
    assert_eq!(*disclosed.lock().unwrap(), [true; 4]);
    assert_eq!(err.matches("Live usage lookup is on (").count(), 1, "{err}");
    let cfg = sb.read(".mcc/config.toml");
    assert_match(
        r#"(?m)^live_disclosed_at = "\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ"$"#,
        &cfg,
    );
    assert!(cfg.contains("live = true"), "{cfg}");
}

#[test]
fn usage_watch_on_first_run_shows_the_live_notice() {
    // No setup yet: the first run's setup holds the config lock while the
    // watch shows and records the live notice (#171).
    let sb = common::Sandbox::new();
    sb.seed_default();
    sb.write(".mcc/config.toml", "[usage]\nlive = true\n");
    let stub = usage_stub();
    let a = watch(&sb, &stub, 1, &["usage", "--watch", "60"]).success();
    let err = stderr_text(&a);
    assert_eq!(err.matches("Live usage lookup is on (").count(), 1, "{err}");
    assert!(sb.read(".mcc/config.toml").contains("live_disclosed_at"));
}

#[test]
fn usage_watch_cannot_be_combined_with_json_or_remote() {
    let sb = cache_sandbox();
    for flag in ["--json", "--json-v2", "--remote"] {
        sb.mcc()
            .env("MCC_WATCH_TICKS", "1")
            .args(["usage", "--watch", "5", flag])
            .timeout(std::time::Duration::from_secs(60))
            .assert()
            .code(2)
            .stderr(predicate::str::contains("--watch"));
    }
}

#[test]
fn usage_help_documents_watch() {
    let sb = common::Sandbox::new();
    let help = stdout_of(sb.mcc().args(["usage", "--help"]));
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let help = words(&help);
    for needle in [
        "--watch <SECS>",
        "mcc usage --watch 30",
        "mcc usage --all --watch 300",
        "(at least 5) until Ctrl+C, which exits 0",
        "needs at least 60 seconds between refreshes",
        "with --json, --json-v2 or --remote",
    ] {
        assert!(help.contains(needle), "missing {needle:?} in:\n{help}");
    }
}

/// Ctrl+C while the watch waits for its next refresh ends it with exit 0,
/// not as an interruption.
#[test]
fn usage_watch_exits_cleanly_on_ctrl_c() {
    use std::io::BufRead;
    let sb = cache_sandbox();
    std::fs::create_dir_all(sb.path(".mcc/logs")).unwrap();
    let mut child = sb
        .command(common::mcc_bin())
        .env("MCC_WATCH_SLEEP_MS", "600000")
        .args(["usage", "--watch", "5"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id() as i32;
    let out = std::io::BufReader::new(child.stdout.take().unwrap());
    let (tx, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let wait = std::time::Duration::from_secs(20);
    // The first table, header and three rows: the watch then waits.
    let mut rows = None;
    while rows != Some(3) {
        let line = lines.recv_timeout(wait).unwrap_or_else(|_| {
            // SAFETY: a plain signal to the child started above.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            panic!("no table");
        });
        rows = match rows {
            None => line.starts_with("# PROFILE").then_some(0),
            Some(n) => Some(n + 1),
        };
    }
    // SAFETY: as above.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGINT) }, 0);
    let (done, status) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(child.wait_with_output().unwrap());
    });
    let o = status.recv_timeout(wait).unwrap_or_else(|_| {
        // SAFETY: as above.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        panic!("the watch did not stop on Ctrl+C");
    });
    let err = String::from_utf8(o.stderr).unwrap();
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(!err.contains("interrupted"), "{err}");
    let log = sb.read(".mcc/logs/mcc.log");
    assert!(log.contains("mcc usage --watch stopped by Ctrl+C"), "{log}");
    assert!(!log.contains("interrupted by Ctrl+C"), "{log}");
}
