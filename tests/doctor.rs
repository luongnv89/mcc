//! `mcc doctor`: read-only checks of every profile, each problem with a fix.

mod common;

use std::process::Output;

use common::{HOUR_MS, Sandbox, enable_live_usage, json, now_ms, with_profile};
use predicates::prelude::*;

fn out(o: &[u8]) -> String {
    String::from_utf8_lossy(o).into_owned()
}

/// `mcc doctor ARGS`, with Claude Code reporting `configDirectory`.
fn doctor(sb: &Sandbox, args: &[&str]) -> Output {
    sb.mcc()
        .env("FAKE_CONFIG_DIRECTORY", "1")
        .arg("doctor")
        .args(args)
        .output()
        .unwrap()
}

/// `mcc doctor` fails (exit 1); its stderr.
fn failing(sb: &Sandbox) -> String {
    let o = doctor(sb, &[]);
    let err = out(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    err
}

/// `mcc doctor` succeeds; its stderr.
fn passing(sb: &Sandbox) -> String {
    let o = doctor(sb, &[]);
    let err = out(&o.stderr);
    assert!(o.status.success(), "{err}");
    err
}

/// The `--json` findings.
fn findings(sb: &Sandbox, args: &[&str]) -> Vec<serde_json::Value> {
    let o = doctor(sb, &[&["--json"], args].concat());
    json(&o.stdout).as_array().expect("a bare array").clone()
}

/// The findings of `check` for `profile` (`None`: the setup checks).
fn of<'a>(
    all: &'a [serde_json::Value],
    profile: Option<&str>,
    check: &str,
) -> Vec<&'a serde_json::Value> {
    all.iter()
        .filter(|f| f["check"] == check && f["profile"].as_str() == profile)
        .collect()
}

/// The one finding of `check` for `profile`.
fn one<'a>(
    all: &'a [serde_json::Value],
    profile: Option<&str>,
    check: &str,
) -> &'a serde_json::Value {
    let found = of(all, profile, check);
    assert_eq!(found.len(), 1, "{check} for {profile:?}: {all:#?}");
    found[0]
}

/// Default + `work` (cloned, logged in) + `lab` (fresh, logged in).
fn healthy() -> Sandbox {
    let sb = Sandbox::new();
    sb.seed_default();
    with_profile(&sb, "work", "--clone");
    with_profile(&sb, "lab", "--fresh");
    sb
}

/// The identifiers the seeded exports name, never to be printed.
const ACCOUNT_UUID: &str = "acc-0d0c7e57-1111-4222-8333-444455556666";
const ORG_UUID: &str = "org-0d0c7e57-7777-4888-9999-aaaabbbbcccc";

/// A `mcc-usage/1` export of `alias` measured `secs_ago` seconds ago,
/// naming the seeded account when `identified`.
fn seed_export(sb: &Sandbox, alias: &str, secs_ago: i64, identified: bool) {
    let now = chrono::Utc::now();
    let iso =
        |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let id = |v: &str| identified.then(|| v.to_string());
    let export = serde_json::json!({
        "schema": "mcc-usage/1",
        "alias": alias,
        "account_uuid": id(ACCOUNT_UUID),
        "org_uuid": id(ORG_UUID),
        "org_type": id("claude_max"),
        "measured_at": iso(now - chrono::Duration::seconds(secs_ago)),
        "written_at": iso(now - chrono::Duration::seconds(secs_ago)),
        "source": "statusline",
        "five_hour": null,
        "seven_day": {"used_percentage": 12.5, "resets_at": iso(now + chrono::Duration::days(3))},
    });
    sb.write(
        &format!(".mcc/share/usage/{alias}.json"),
        &serde_json::to_string_pretty(&export).unwrap(),
    );
}

/// [`healthy`] with the `mcc statusline` shim in every profile and a fresh
/// usage export for the default and `work`.
fn healthy_with_exports() -> Sandbox {
    let sb = healthy();
    sb.mcc()
        .args(["statusline", "install", "--all-profiles"])
        .assert()
        .success();
    seed_export(&sb, "default", 2 * 3600, true);
    seed_export(&sb, "work", 2 * 3600, true);
    sb
}

/// Set back the modification time of `rel` (a file) by `secs` seconds.
fn age(sb: &Sandbox, rel: &str, secs: u64) {
    let t = std::time::SystemTime::now() - std::time::Duration::from_secs(secs);
    std::fs::File::options()
        .write(true)
        .open(sb.path(rel))
        .unwrap()
        .set_modified(t)
        .unwrap();
}

fn set_mode(sb: &Sandbox, rel: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(sb.path(rel), std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_healthy_setup_passes_and_nothing_is_written() {
    let sb = healthy_with_exports();
    let config = sb.read(".mcc/config.toml");
    let zshrc = sb.read(".zshrc");
    let err = passing(&sb);
    assert!(err.contains("no problems found"), "{err}");
    for header in ["Profile \"default\"", "Profile \"work\"", "Profile \"lab\""] {
        assert!(err.contains(header), "{err}");
    }
    // The seeded `alias cus_luong='CLAUDE_CONFIG_DIR=… claude'` is not global.
    assert!(
        err.contains("no rc file sets CLAUDE_CONFIG_DIR globally"),
        "{err}"
    );
    assert!(
        err.contains(
            "Claude Code uses ~/.mcc/profiles/work (through its launcher ~/.local/bin/work)"
        ),
        "{err}"
    );
    assert_eq!(sb.read(".mcc/config.toml"), config);
    assert_eq!(sb.read(".zshrc"), zshrc);

    let all = findings(&sb, &[]);
    assert!(
        all.iter()
            .all(|f| f["status"] != "problem" && f["status"] != "warn"),
        "{all:#?}"
    );
    assert_eq!(one(&all, Some("lab"), "drift")["status"], "skipped");
    assert_eq!(one(&all, Some("work"), "drift")["status"], "ok");
}

#[test]
fn first_use_is_reported_not_set_up() {
    let sb = Sandbox::new();
    sb.seed_default();
    let err = failing(&sb);
    assert!(err.contains("mcc is not set up yet"), "{err}");
    assert!(err.contains("fix: `mcc init`"), "{err}");
    assert!(!err.contains("First run"), "{err}");
    // Read-only: no config, no log, no ~/.mcc at all.
    assert!(!sb.exists(".mcc"), "doctor created ~/.mcc");
}

#[test]
fn a_missing_launcher_is_fixed_by_refresh_launchers() {
    let sb = healthy();
    std::fs::remove_file(sb.path(".local/bin/work")).unwrap();
    let err = failing(&sb);
    assert!(
        err.contains("the launcher ~/.local/bin/work is missing"),
        "{err}"
    );
    assert!(err.contains("fix: `mcc refresh-launchers work`"), "{err}");
    sb.mcc()
        .args(["refresh-launchers", "work"])
        .assert()
        .success();
    passing(&sb);
}

#[test]
fn launchers_mcc_did_not_write_or_cannot_run_are_problems() {
    let sb = healthy();
    sb.write(".local/bin/work", "#!/bin/sh\necho mine\n");
    set_mode(&sb, ".local/bin/lab", 0o644);
    let err = failing(&sb);
    assert!(
        err.contains("~/.local/bin/work is not a launcher written by mcc"),
        "{err}"
    );
    assert!(
        err.contains(
            "fix: move ~/.local/bin/work out of the way, then run `mcc refresh-launchers work`"
        ),
        "{err}"
    );
    assert!(
        err.contains("the launcher ~/.local/bin/lab is not executable"),
        "{err}"
    );
    assert!(err.contains("fix: `chmod +x ~/.local/bin/lab`"), "{err}");
}

#[test]
fn a_launcher_pointing_elsewhere_and_its_config_directory_mismatch() {
    let sb = healthy();
    let launcher = sb.read(".local/bin/work");
    sb.write(
        ".local/bin/work",
        &launcher.replace(
            "export CLAUDE_CONFIG_DIR=\"$HOME/.mcc/profiles/work\"",
            "export CLAUDE_CONFIG_DIR=\"$HOME/.claude-old\"",
        ),
    );
    let err = failing(&sb);
    assert!(
        err.contains("doesn't start the profile's directory ~/.mcc/profiles/work"),
        "{err}"
    );
    assert!(
        err.contains("Claude Code uses ~/.claude-old through its launcher ~/.local/bin/work, but the profile's directory is ~/.mcc/profiles/work"),
        "{err}"
    );
    let all = findings(&sb, &[]);
    let cd = one(&all, Some("work"), "config_dir");
    assert_eq!(cd["status"], "problem");
    assert_eq!(cd["fix"], "mcc refresh-launchers work");
    sb.mcc()
        .args(["refresh-launchers", "work"])
        .assert()
        .success();
    passing(&sb);
}

#[test]
fn config_directory_is_skipped_on_older_claude_code() {
    let sb = healthy();
    // Without FAKE_CONFIG_DIRECTORY, like Claude Code before 2.1.268.
    let o = sb.mcc().args(["doctor", "--json"]).output().unwrap();
    assert!(o.status.success(), "{}", out(&o.stderr));
    let all = json(&o.stdout);
    let cd = one(all.as_array().unwrap(), Some("work"), "config_dir");
    assert_eq!(cd["status"], "skipped");
    let msg = cd["message"].as_str().unwrap();
    assert!(msg.contains("9.9.9 (Claude Code)"), "{msg}");
    assert!(msg.contains("2.1.268"), "{msg}");
}

#[test]
fn a_missing_alias_block_prints_the_block_to_add() {
    let sb = healthy();
    let zshrc = sb.read(".zshrc");
    let start = zshrc.find("# >>> mcc:lab >>>").unwrap();
    let end = zshrc.find("# <<< mcc:lab <<<").unwrap() + "# <<< mcc:lab <<<".len();
    sb.write(".zshrc", &format!("{}{}", &zshrc[..start], &zshrc[end..]));
    let err = failing(&sb);
    assert!(
        err.contains("the alias block for `lab` is missing from ~/.zshrc"),
        "{err}"
    );
    assert!(err.contains("fix: add these lines to ~/.zshrc"), "{err}");
    assert!(err.contains("        # >>> mcc:lab >>>"), "{err}");
    assert!(
        err.contains("        alias lab='\"$HOME/.local/bin/lab\"'"),
        "{err}"
    );
}

#[test]
fn local_bin_off_path_is_a_problem() {
    let sb = healthy();
    let path = format!("{}:/usr/bin:/bin", sb.path("fakebin").display());
    let o = sb.mcc().env("PATH", path).arg("doctor").output().unwrap();
    let err = out(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(
        err.contains("~/.local/bin (where profile launchers live) is not on PATH"),
        "{err}"
    );
    assert!(err.contains("run `mcc init --force`"), "{err}");
    assert!(
        err.contains("export PATH=\"$HOME/.local/bin:$PATH\""),
        "{err}"
    );
}

#[test]
fn a_logged_out_profile_is_fixed_by_logging_in() {
    let sb = healthy();
    sb.mcc()
        .args(["add", "side", "--fresh", "--no-login"])
        .assert()
        .success();
    let err = failing(&sb);
    assert!(err.contains("not logged in"), "{err}");
    assert!(
        err.contains("fix: `mcc exec side -- claude auth login`"),
        "{err}"
    );
    sb.mcc()
        .args(["exec", "side", "--", "claude", "auth", "login"])
        .assert()
        .success();
    passing(&sb);
}

#[test]
fn profile_dir_mode_must_be_private() {
    let sb = healthy();
    set_mode(&sb, ".mcc/profiles/work", 0o755);
    let err = failing(&sb);
    assert!(err.contains("~/.mcc/profiles/work has mode 0755"), "{err}");
    assert!(
        err.contains("fix: `chmod 700 ~/.mcc/profiles/work`"),
        "{err}"
    );
}

#[test]
fn a_missing_profile_dir_is_fixed_by_delete() {
    let sb = healthy();
    std::fs::remove_dir_all(sb.path(".mcc/profiles/lab")).unwrap();
    let err = failing(&sb);
    assert!(
        err.contains("the profile's directory ~/.mcc/profiles/lab is missing"),
        "{err}"
    );
    assert!(err.contains("fix: `mcc delete lab`"), "{err}");
}

fn share(sb: &Sandbox, args: &[&str]) {
    sb.mcc().arg("share").args(args).assert().success();
}

#[test]
fn shared_profiles_and_groups_are_healthy() {
    let sb = healthy();
    share(&sb, &["work"]);
    share(&sb, &["lab", "--group", "acme"]);
    let all = findings(&sb, &[]);
    for p in ["work", "lab"] {
        assert_eq!(one(&all, Some(p), "share")["status"], "ok", "{all:#?}");
    }
    assert!(
        one(&all, Some("lab"), "share")["message"]
            .as_str()
            .unwrap()
            .contains("group \"acme\"")
    );
    passing(&sb);
}

#[test]
fn a_dangling_share_link_is_fixed_by_share() {
    let sb = healthy();
    share(&sb, &["work"]);
    std::fs::remove_dir_all(sb.path(".mcc/shared/projects")).unwrap();
    let err = failing(&sb);
    assert!(err.contains("which is missing"), "{err}");
    assert!(err.contains("fix: `mcc share work`"), "{err}");
    share(&sb, &["work"]);
    passing(&sb);
}

#[test]
fn share_flag_and_link_disagreeing_is_a_problem() {
    let sb = healthy();
    share(&sb, &["work"]);
    let cfg = sb.read(".mcc/config.toml");
    assert!(cfg.contains("share_sessions = true"), "{cfg}");
    sb.write(
        ".mcc/config.toml",
        &cfg.replacen("share_sessions = true", "share_sessions = false", 1),
    );
    let err = failing(&sb);
    assert!(err.contains("but sharing is off"), "{err}");
    assert!(
        err.contains("run `mcc share work --off` to give the profile its own copy, or `mcc share work` to keep sharing"),
        "{err}"
    );
    share(&sb, &["work", "--off"]);
    passing(&sb);

    // The other way round: the flag says sharing, the link is gone.
    share(&sb, &["lab"]);
    std::fs::remove_file(sb.path(".mcc/profiles/lab/projects")).unwrap();
    let err = failing(&sb);
    assert!(
        err.contains(
            "sharing is on in ~/.mcc/config.toml, but ~/.mcc/profiles/lab/projects doesn't link"
        ),
        "{err}"
    );
    share(&sb, &["lab"]);
    passing(&sb);
}

#[test]
fn share_leftovers_are_reported_with_their_fix() {
    let sb = healthy();
    sb.write(
        ".mcc/profiles/work/.projects.mcc-share-4242/-tmp-p/s.jsonl",
        "{}\n",
    );
    let err = failing(&sb);
    assert!(
        err.contains(
            "~/.mcc/profiles/work/.projects.mcc-share-4242 was left by an interrupted `mcc share`"
        ),
        "{err}"
    );
    assert!(
        err.contains("fix: move its contents into ~/.mcc/profiles/work/projects, then remove it"),
        "{err}"
    );

    // A sharing profile: `mcc share` merges it into the store.
    share(&sb, &["lab"]);
    sb.write(
        ".mcc/profiles/lab/.projects.mcc-share-77/-tmp-p/s.jsonl",
        "{}\n",
    );
    let err = failing(&sb);
    assert!(err.contains("fix: `mcc share lab`"), "{err}");
    share(&sb, &["lab"]);
    assert!(!sb.exists(".mcc/profiles/lab/.projects.mcc-share-77"));

    sb.write(".mcc/profiles/lab/.projects.mcc-unshare-9/x", "x");
    let err = failing(&sb);
    assert!(err.contains("interrupted `mcc share --off`"), "{err}");
    assert!(
        err.contains("fix: `rm -r ~/.mcc/profiles/lab/.projects.mcc-unshare-9`"),
        "{err}"
    );
}

#[test]
fn drift_is_a_warning_with_the_sync_command() {
    let sb = healthy_with_exports();
    sb.write(".claude/skills/gamma/SKILL.md", "gamma");
    let err = passing(&sb);
    assert!(err.contains("1 behind the default"), "{err}");
    assert!(err.contains("fix: `mcc sync work`"), "{err}");
    assert!(err.contains("no problems; 1 warning"), "{err}");

    // Changed on both sides: a conflict, which only --force overwrites.
    sb.mcc().args(["sync", "work", "--yes"]).assert().success();
    sb.write(".claude/skills/gamma/SKILL.md", "gamma 2");
    sb.write(".mcc/profiles/work/skills/gamma/SKILL.md", "mine");
    let err = passing(&sb);
    assert!(err.contains("1 conflict"), "{err}");
    assert!(err.contains("fix: `mcc sync work --force`"), "{err}");

    // Local edits alone are kept by design: no warning.
    sb.mcc()
        .args(["sync", "work", "--force", "--yes"])
        .assert()
        .success();
    sb.write(".mcc/profiles/work/skills/gamma/SKILL.md", "mine again");
    let all = findings(&sb, &[]);
    let drift = one(&all, Some("work"), "drift");
    assert_eq!(drift["status"], "ok", "{drift}");
    assert!(drift["message"].as_str().unwrap().contains("1 local edit"));
}

#[test]
fn overlays_links_and_shared_plugins_are_not_drift() {
    let sb = Sandbox::new();
    sb.seed_default();
    // Clones share the default's plugins (#47); link skills (#46) too.
    sb.mcc()
        .args(["add", "work", "--clone", "--link", "skills"])
        .assert()
        .success();
    sb.write(
        ".mcc/profiles/work/settings.mcc.json",
        r#"{"model":"sonnet"}"#,
    );
    let cfg = sb.read(".mcc/config.toml");
    sb.write(
        ".mcc/config.toml",
        &format!("{cfg}\n[profiles.work.settings]\ntheme = \"light\"\n"),
    );
    sb.mcc().args(["sync", "work", "--yes"]).assert().success();
    sb.write(".claude/skills/gamma/SKILL.md", "gamma");
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("work"), "drift")["status"], "ok", "{all:#?}");
    for f in of(&all, Some("work"), "launcher") {
        assert_eq!(f["status"], "ok", "{f}");
    }
    passing(&sb);
}

#[test]
fn a_launcher_without_the_shared_plugins_root_is_a_problem() {
    let sb = healthy();
    let launcher = sb.read(".local/bin/work");
    let kept: Vec<&str> = launcher
        .lines()
        .filter(|l| !l.starts_with("export CLAUDE_CODE_PLUGIN_CACHE_DIR="))
        .collect();
    assert!(kept.len() < launcher.lines().count(), "{launcher}");
    sb.write(".local/bin/work", &(kept.join("\n") + "\n"));
    let err = failing(&sb);
    assert!(
        err.contains("doesn't point Claude Code at the default's plugins"),
        "{err}"
    );
    assert!(err.contains("fix: `mcc refresh-launchers work`"), "{err}");
}

#[test]
fn a_global_claude_config_dir_in_an_rc_file_is_found() {
    let sb = healthy();
    let zshrc = sb.read(".zshrc");
    sb.write(
        ".zshrc",
        &format!(
            "{zshrc}# export CLAUDE_CONFIG_DIR=~/.commented\n# >>> mcc:other >>>\nexport CLAUDE_CONFIG_DIR=~/.in-block\n# <<< mcc:other <<<\nexport CLAUDE_CONFIG_DIR=~/.claude-work\n"
        ),
    );
    let line = sb.read(".zshrc").lines().count();
    sb.write(".bashrc", "CLAUDE_CONFIG_DIR=/x claude\n");
    let err = failing(&sb);
    assert!(
        err.contains(&format!(
            "~/.zshrc:{line} sets CLAUDE_CONFIG_DIR for every shell (`export CLAUDE_CONFIG_DIR=~/.claude-work`)"
        )),
        "{err}"
    );
    assert!(
        err.contains(&format!("fix: remove line {line} from ~/.zshrc")),
        "{err}"
    );
    let all = findings(&sb, &[]);
    let hits = of(&all, None, "rc_config_dir");
    assert_eq!(hits.len(), 1, "only the real export: {hits:#?}");
}

#[test]
fn claude_config_dir_in_this_shell_is_a_warning() {
    let sb = healthy();
    let o = sb
        .mcc()
        .env("CLAUDE_CONFIG_DIR", sb.path(".mcc/profiles/work"))
        .arg("doctor")
        .output()
        .unwrap();
    let err = out(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert!(
        err.contains("CLAUDE_CONFIG_DIR is set in this shell (~/.mcc/profiles/work)"),
        "{err}"
    );
    assert!(err.contains("fix: `unset CLAUDE_CONFIG_DIR`"), "{err}");
}

#[test]
fn claude_config_dir_in_a_fish_shell_is_cleared_with_set_e() {
    let sb = Sandbox::new();
    sb.seed_default();
    sb.mcc()
        .env("SHELL", "/usr/bin/fish")
        .args(["add", "work", "--clone"])
        .assert()
        .success();
    assert!(
        sb.read(".mcc/config.toml").contains("fish"),
        "set up for fish"
    );
    let o = sb
        .mcc()
        .env("SHELL", "/usr/bin/fish")
        .env("CLAUDE_CONFIG_DIR", sb.path(".mcc/profiles/work"))
        .arg("doctor")
        .output()
        .unwrap();
    let err = out(&o.stderr);
    assert!(
        err.contains("CLAUDE_CONFIG_DIR is set in this shell (~/.mcc/profiles/work)"),
        "{err}"
    );
    assert!(err.contains("after `mcc env | source`"), "{err}");
    assert!(err.contains("fix: `set -e CLAUDE_CONFIG_DIR`"), "{err}");
    assert!(!err.contains("unset CLAUDE_CONFIG_DIR"), "{err}");
}

#[test]
fn a_global_claude_config_dir_in_config_fish_points_at_mcc_env_source() {
    let sb = healthy();
    sb.write(
        ".config/fish/config.fish",
        "set -gx CLAUDE_CONFIG_DIR ~/.claude-work\n",
    );
    let err = failing(&sb);
    assert!(
        err.contains("fix: remove line 1 from ~/.config/fish/config.fish (start profiles with their alias, `mcc run`, or `mcc env <alias> | source` instead)"),
        "{err}"
    );
}

#[test]
fn token_expiry_is_not_checked_without_live_usage() {
    let sb = healthy();
    sb.seed_oauth(".mcc/profiles/work", "test-token-work", now_ms() - HOUR_MS);
    let o = doctor(&sb, &["--json"]);
    assert!(o.status.success(), "{}", out(&o.stderr));
    let all = json(&o.stdout);
    let token = one(all.as_array().unwrap(), Some("work"), "token");
    assert_eq!(token["status"], "skipped", "{token}");
    assert!(
        token["message"]
            .as_str()
            .unwrap()
            .contains("`[usage] live = true`")
    );
    // Nothing asked the keychain, and no token reached the output.
    assert!(!sb.exists("security.log"), "the keychain was queried");
    assert!(!out(&o.stdout).contains("test-token-work"));
    assert!(!out(&o.stderr).contains("test-token-work"));

    // MCC_NO_USAGE wins over live = true.
    enable_live_usage(&sb);
    let o = sb
        .mcc()
        .env("MCC_NO_USAGE", "1")
        .args(["doctor", "--json"])
        .output()
        .unwrap();
    let all = json(&o.stdout);
    assert_eq!(
        one(all.as_array().unwrap(), Some("work"), "token")["status"],
        "skipped"
    );
    assert!(!sb.exists("security.log"), "the keychain was queried");
}

#[test]
fn token_expiry_is_reported_with_live_usage() {
    let sb = healthy();
    sb.seed_oauth(".mcc/profiles/work", "test-token-work", now_ms() - HOUR_MS);
    sb.seed_oauth(".mcc/profiles/lab", "test-token-lab", now_ms() + HOUR_MS);
    enable_live_usage(&sb);
    let config = sb.read(".mcc/config.toml");
    let o = doctor(&sb, &[]);
    let err = out(&o.stderr);
    assert!(o.status.success(), "an expired token is a warning: {err}");
    assert!(err.contains("the OAuth access token has expired"), "{err}");
    assert!(
        err.contains("fix: `mcc exec work -- claude auth login`"),
        "{err}"
    );
    assert!(!err.contains("test-token"), "{err}");
    // No disclosure recorded: doctor writes nothing.
    assert_eq!(sb.read(".mcc/config.toml"), config);
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("lab"), "token")["status"], "ok");
}

#[test]
fn the_statusline_shim_is_expected_in_every_profile() {
    let sb = healthy();
    // Installed nowhere (#155): a warning in each subscription profile,
    // pointing at `--all-profiles`.
    let all = findings(&sb, &[]);
    for profile in ["default", "work", "lab"] {
        let f = one(&all, Some(profile), "statusline");
        assert_eq!(f["status"], "warn", "{f}");
        assert_eq!(f["fix"], "mcc statusline install --all-profiles", "{f}");
    }

    sb.write(
        ".claude/settings.json",
        r#"{"model":"opus","statusLine":{"type":"command","command":"/usr/local/bin/mcc statusline"}}"#,
    );
    let err = passing(&sb);
    assert!(
        err.contains("the mcc statusline is installed in the default profile but not in ~/.mcc/profiles/work/settings.json"),
        "{err}"
    );
    assert!(
        err.contains("fix: `mcc sync work --only settings`"),
        "{err}"
    );

    sb.mcc()
        .args(["sync", "work", "--only", "settings", "--yes"])
        .assert()
        .success();
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("work"), "statusline")["status"], "ok");

    // A statusLine of the profile's own overlay is not overridden.
    sb.write(
        ".mcc/profiles/lab/settings.mcc.json",
        r#"{"statusLine":{"type":"command","command":"echo lab"}}"#,
    );
    let all = findings(&sb, &[]);
    let lab = one(&all, Some("lab"), "statusline");
    assert_eq!(lab["status"], "ok", "{lab}");
    assert!(lab["message"].as_str().unwrap().contains("overlay"));
}

#[test]
fn a_statusline_blocked_by_a_settings_conflict_is_fixed_with_force() {
    let sb = healthy();
    // Edited in the profile since its last sync (every other key dropped)…
    sb.write(".mcc/profiles/work/settings.json", r#"{"model":"sonnet"}"#);
    // …and changed in the default by `mcc statusline install`.
    let mut d = json(sb.read(".claude/settings.json").as_bytes());
    d["statusLine"] =
        serde_json::json!({"type": "command", "command": "/usr/local/bin/mcc statusline"});
    sb.write(".claude/settings.json", &d.to_string());
    let err = passing(&sb);
    assert!(
        err.contains("fix: `mcc sync work --only settings --force`"),
        "{err}"
    );
    assert!(err.contains("--force backs it up first"), "{err}");

    // The default after each sync: the profile's model taken in (a basic
    // key it changed), but the keys it dropped kept (--yes never removes
    // them from the default), and the default's statusLine kept.
    let default_kept = |sb: &Sandbox| {
        let d = json(sb.read(".claude/settings.json").as_bytes());
        assert_eq!(d["model"], "sonnet", "{d}");
        assert_eq!(d["enabledPlugins"]["p1@m"], true, "{d}");
        assert!(d["hooks"]["Stop"].is_array(), "{d}");
        assert_eq!(
            d["statusLine"]["command"], "/usr/local/bin/mcc statusline",
            "{d}"
        );
    };
    // The plain sync would skip it; the printed fix clears the warning.
    let o = sb
        .mcc()
        .args(["sync", "work", "--only", "settings", "--yes"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("hooks: basic · from \"work\" · skipped (needs confirmation)"),
        "{err}"
    );
    default_kept(&sb);
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("work"), "statusline")["status"], "warn");
    sb.mcc()
        .args(["sync", "work", "--only", "settings", "--force", "--yes"])
        .assert()
        .success();
    default_kept(&sb);
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("work"), "statusline")["status"], "ok");
}

#[test]
fn json_lists_every_finding_and_json_v2_wraps_it() {
    let sb = healthy();
    std::fs::remove_file(sb.path(".local/bin/work")).unwrap();
    let o = doctor(&sb, &["--json"]);
    assert_eq!(o.status.code(), Some(1), "problems still fail the command");
    let bare = json(&o.stdout);
    let all = bare.as_array().unwrap();
    for f in all {
        let keys: Vec<&str> = f.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 5, "{f}");
        for k in ["profile", "check", "status", "message", "fix"] {
            assert!(keys.contains(&k), "{f}");
        }
        assert!(
            ["ok", "warn", "problem", "skipped"].contains(&f["status"].as_str().unwrap()),
            "{f}"
        );
    }
    let launcher = one(all, Some("work"), "launcher");
    assert_eq!(launcher["status"], "problem");
    assert_eq!(launcher["fix"], "mcc refresh-launchers work");
    assert_eq!(one(all, None, "path")["fix"], serde_json::Value::Null);

    let o = doctor(&sb, &["--json-v2"]);
    assert_eq!(o.status.code(), Some(1));
    let v = json(&o.stdout);
    assert_eq!(v["schema"], 2);
    assert_eq!(v["checks"], bare);
}

#[test]
fn one_profile_only() {
    let sb = healthy();
    let all = findings(&sb, &["work"]);
    assert!(
        all.iter()
            .all(|f| f["profile"].is_null() || f["profile"] == "work")
    );
    assert!(!of(&all, Some("work"), "launcher").is_empty());
    let all = findings(&sb, &["default"]);
    assert!(
        all.iter()
            .all(|f| f["profile"].is_null() || f["profile"] == "default")
    );
    assert_eq!(one(&all, Some("default"), "login")["status"], "ok");

    sb.mcc()
        .args(["doctor", "ghost"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("no profile named \"ghost\""));
}

#[test]
fn launchers_from_before_sharing_or_the_banner_are_out_of_date() {
    let sb = healthy();
    let current = sb.read(".local/bin/work");
    assert!(current.contains("# mcc-launcher: 2\n"), "{current}");

    // With the banner off (the default), a launcher without the banner block
    // is current: doctor is happy and `mcc list` has nothing to say.
    assert!(!current.contains("launch-banner"), "{current}");
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("work"), "launcher")["status"], "ok");
    sb.mcc()
        .arg("list")
        .assert()
        .success()
        .stderr(predicate::str::contains("refresh-launchers").not());

    // With it on, the same launcher doesn't show the banner: a warning, and
    // `mcc list` says so too.
    sb.mcc()
        .args(["config", "set", "launch.banner", "true"])
        .assert()
        .success();
    let all = findings(&sb, &[]);
    let f = one(&all, Some("work"), "launcher");
    assert_eq!(f["status"], "warn", "{f}");
    assert!(
        f["message"]
            .as_str()
            .unwrap()
            .contains("doesn't show the launch banner"),
        "{f}"
    );
    assert_eq!(f["fix"], "mcc refresh-launchers work");
    sb.mcc()
        .arg("list")
        .assert()
        .success()
        .stderr(predicate::str::contains(
            // Auto sync is on by default, so the note names it too.
            "2 launchers are out of date — run `mcc refresh-launchers` so `<alias> --mcc-share`, the launch banner and auto sync work",
        ));
    // A warning: doctor still passes, and refresh-launchers adds the block.
    passing(&sb);
    sb.mcc()
        .args(["refresh-launchers", "work"])
        .assert()
        .success();
    let with_banner = sb.read(".local/bin/work");
    assert!(
        with_banner.contains(" launch-banner 'work' "),
        "{with_banner}"
    );
    assert!(with_banner.contains("# mcc-launcher: 2\n"), "{with_banner}");
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("work"), "launcher")["status"], "ok");

    // Without a version it predates session sharing, banner or not.
    sb.write(
        ".local/bin/work",
        &with_banner.replace("# mcc-launcher: 2\n", ""),
    );
    let all = findings(&sb, &[]);
    let f = one(&all, Some("work"), "launcher");
    assert_eq!(f["status"], "warn", "{f}");
    assert!(
        f["message"]
            .as_str()
            .unwrap()
            .contains("predates session sharing"),
        "{f}"
    );
    assert_eq!(f["fix"], "mcc refresh-launchers work");

    // Turning the banner off again: a leftover block is harmless (no
    // warning), and refresh-launchers takes it out, back to the original.
    sb.write(".local/bin/work", &with_banner);
    sb.mcc()
        .args(["config", "set", "launch.banner", "false"])
        .assert()
        .success();
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("work"), "launcher")["status"], "ok");
    sb.mcc()
        .args(["refresh-launchers", "work"])
        .assert()
        .success();
    assert_eq!(sb.read(".local/bin/work"), current);
}

#[test]
fn doctor_says_nothing_about_devin_without_it() {
    let sb = healthy();
    let all = findings(&sb, &[]);
    assert!(
        all.iter()
            .all(|f| !f["check"].as_str().unwrap().starts_with("devin_")),
        "{all:#?}"
    );
}

#[test]
fn doctor_checks_devin_without_showing_its_token() {
    // #124: the CLI `mcc devin` starts, the CLI's own login, and how its
    // usage is looked up; at most warnings, never a problem.
    let sb = healthy();
    sb.install_fake_devin();
    sb.seed_devin_login(common::DEVIN_TOKEN);
    let all = findings(&sb, &[]);
    for check in ["devin_cli", "devin_auth", "devin_usage"] {
        assert_eq!(one(&all, Some("devin"), check)["status"], "ok", "{check}");
    }
    let err = passing(&sb);
    assert!(
        err.contains("Devin (~/.local/share/devin/credentials.toml)"),
        "{err}"
    );

    // With the live lookup on, the login is read to see that it holds a
    // token; an empty one is a warning with its fix.
    enable_live_usage(&sb);
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("devin"), "devin_auth")["status"], "ok");
    let usage = one(&all, Some("devin"), "devin_usage");
    assert!(
        usage["message"].as_str().unwrap().contains("app.devin.ai"),
        "{usage}"
    );
    sb.write(common::DEVIN_CREDENTIALS, "windsurf_api_key = \"\"\n");
    let all = findings(&sb, &["devin"]);
    let auth = one(&all, Some("devin"), "devin_auth");
    assert_eq!(auth["status"], "warn", "{auth}");
    assert_eq!(auth["fix"], "devin auth login");
    // `mcc doctor devin` checks Devin, not the profiles.
    assert!(of(&all, Some("work"), "launcher").is_empty());
    let o = doctor(&sb, &[]);
    assert!(o.status.success());

    // The token never appears, whatever doctor reads.
    sb.seed_devin_login(common::DEVIN_TOKEN);
    for args in [&[][..], &["--json"]] {
        let o = doctor(&sb, args);
        assert!(!out(&o.stdout).contains(common::DEVIN_TOKEN));
        assert!(!out(&o.stderr).contains(common::DEVIN_TOKEN));
    }

    // No CLI: a warning that says how to get it.
    std::fs::remove_file(sb.path("fakebin/devin")).unwrap();
    let all = findings(&sb, &[]);
    let cli = one(&all, Some("devin"), "devin_cli");
    assert_eq!(cli["status"], "warn", "{cli}");
    assert!(
        cli["fix"].as_str().unwrap().contains("MCC_DEVIN_BIN"),
        "{cli}"
    );
}

// ---------------------------------------------------------------------------
// Usage export health (#155)
// ---------------------------------------------------------------------------

/// The message of `profile`'s `check`.
fn message<'a>(all: &'a [serde_json::Value], profile: &str, check: &str) -> &'a str {
    one(all, Some(profile), check)["message"].as_str().unwrap()
}

#[test]
fn a_fresh_export_is_reported_with_its_age_and_identity() {
    let sb = healthy_with_exports();
    let all = findings(&sb, &[]);
    for profile in ["default", "work", "lab"] {
        assert_eq!(one(&all, Some(profile), "statusline")["status"], "ok");
    }
    for profile in ["default", "work"] {
        let f = one(&all, Some(profile), "usage_export");
        assert_eq!(f["status"], "ok", "{f}");
        let msg = f["message"].as_str().unwrap();
        assert!(
            msg.contains(&format!(
                "~/.mcc/share/usage/{profile}.json measured 2h ago"
            )),
            "{msg}"
        );
        assert!(msg.contains("by the status line"), "{msg}");
        assert!(msg.contains("identity: yes"), "{msg}");
        assert_eq!(f["fix"], serde_json::Value::Null);
    }
    // `lab` was never used: no export yet is fine.
    let lab = one(&all, Some("lab"), "usage_export");
    assert_eq!(lab["status"], "ok", "{lab}");
    assert!(
        lab["message"]
            .as_str()
            .unwrap()
            .contains("no usage export yet (~/.mcc/share/usage/lab.json)"),
        "{lab}"
    );
}

#[test]
fn an_export_without_identifiers_says_identity_no() {
    let sb = healthy_with_exports();
    seed_export(&sb, "work", 60, false);
    let all = findings(&sb, &[]);
    let f = one(&all, Some("work"), "usage_export");
    assert_eq!(f["status"], "ok", "{f}");
    assert!(
        f["message"].as_str().unwrap().contains("identity: no"),
        "{f}"
    );
    assert!(message(&all, "default", "usage_export").contains("identity: yes"));
}

#[test]
fn a_missing_export_warns_only_when_the_profile_was_used() {
    let sb = healthy_with_exports();
    std::fs::remove_file(sb.path(".mcc/share/usage/default.json")).unwrap();
    let err = passing(&sb);
    assert!(
        err.contains(
            "no usage export (~/.mcc/share/usage/default.json), though the profile was used "
        ),
        "{err}"
    );
    let all = findings(&sb, &[]);
    let f = one(&all, Some("default"), "usage_export");
    assert_eq!(f["status"], "warn", "{f}");
    // The shim is set: starting a session is what refreshes it.
    assert!(
        f["fix"]
            .as_str()
            .unwrap()
            .starts_with("start the profile in Claude Code"),
        "{f}"
    );
    // Not used in the last 24 hours: no warning.
    age(&sb, ".claude/history.jsonl", 2 * 86400);
    age(&sb, ".claude/projects/-tmp-proj/session1.jsonl", 2 * 86400);
    let all = findings(&sb, &[]);
    let f = one(&all, Some("default"), "usage_export");
    assert_eq!(f["status"], "ok", "{f}");
    assert!(
        f["message"]
            .as_str()
            .unwrap()
            .contains("the status line writes it in the profile's next session"),
        "{f}"
    );
}

#[test]
fn a_stale_export_warns_only_when_the_profile_was_used_since() {
    let sb = healthy_with_exports();
    seed_export(&sb, "default", 2 * 86400, true);
    seed_export(&sb, "lab", 3 * 86400, true);
    let o = doctor(&sb, &[]);
    let err = out(&o.stderr);
    assert!(o.status.success(), "warnings only: {err}");
    assert!(
        err.contains("usage export ~/.mcc/share/usage/default.json measured 2d ago (by the status line), identity: yes, though the profile was used "),
        "{err}"
    );
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("default"), "usage_export")["status"], "warn");
    // `lab` wasn't used: an old export is no warning.
    let lab = one(&all, Some("lab"), "usage_export");
    assert_eq!(lab["status"], "ok", "{lab}");
    assert!(
        lab["message"].as_str().unwrap().ends_with(
            "measured 3d ago (by the status line), identity: yes; the profile wasn't used in the last 24 hours"
        ),
        "{lab}"
    );
    // Used two days ago, after the export was measured, but not in the
    // last 24 hours: no warning either (it warns when the profile is used).
    sb.write(".mcc/profiles/lab/history.jsonl", "{}\n");
    age(&sb, ".mcc/profiles/lab/history.jsonl", 2 * 86400);
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("lab"), "usage_export")["status"], "ok");
    // Used now: a warning.
    sb.write(".mcc/profiles/lab/history.jsonl", "{}\n");
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("lab"), "usage_export")["status"], "warn");
}

#[test]
fn without_the_shim_a_stale_export_points_at_all_profiles() {
    let sb = healthy();
    seed_export(&sb, "work", 2 * 86400, true);
    sb.write(".mcc/profiles/work/history.jsonl", "{}\n");
    let o = doctor(&sb, &[]);
    let err = out(&o.stderr);
    assert!(o.status.success(), "warnings only: {err}");
    assert!(
        err.contains("fix: `mcc statusline install --all-profiles`"),
        "{err}"
    );
    let all = findings(&sb, &[]);
    for (profile, check) in [
        ("work", "usage_export"),
        ("default", "usage_export"),
        ("work", "statusline"),
    ] {
        let f = one(&all, Some(profile), check);
        assert_eq!(f["status"], "warn", "{f}");
        assert_eq!(f["fix"], "mcc statusline install --all-profiles", "{f}");
    }
    assert!(
        message(&all, "work", "statusline").contains(
            "the mcc statusline is not set in ~/.mcc/profiles/work/settings.json: the profile's usage export changes only on `mcc usage --all`"
        ),
        "{all:#?}"
    );
}

#[test]
fn a_declined_shim_is_reported_without_a_warning() {
    let sb = healthy();
    let cfg = sb.read(".mcc/config.toml");
    sb.write(
        ".mcc/config.toml",
        &format!("{cfg}\n[statusline]\nall_profiles = false\n"),
    );
    seed_export(&sb, "default", 2 * 3600, true);
    seed_export(&sb, "work", 2 * 3600, true);
    let all = findings(&sb, &[]);
    for profile in ["default", "work", "lab"] {
        let f = one(&all, Some(profile), "statusline");
        assert_eq!(f["status"], "ok", "{f}");
        assert!(
            f["message"]
                .as_str()
                .unwrap()
                .contains("[statusline] all_profiles = false"),
            "{f}"
        );
    }
    assert!(all.iter().all(|f| f["status"] != "warn"), "{all:#?}");
    // A stale export of a profile used since is still a warning, but its
    // fix is not the command declined.
    seed_export(&sb, "default", 2 * 86400, true);
    let all = findings(&sb, &[]);
    let f = one(&all, Some("default"), "usage_export");
    assert_eq!(f["status"], "warn", "{f}");
    assert_eq!(
        f["fix"],
        "run `mcc usage --all` (you chose not to have the status line keep it fresh)"
    );
}

#[test]
fn a_profile_missing_the_defaults_shim_gets_one_fix_for_both_checks() {
    let sb = healthy();
    let mut s = json(sb.read(".claude/settings.json").as_bytes());
    s["statusLine"] =
        serde_json::json!({"type": "command", "command": "/usr/local/bin/mcc statusline"});
    sb.write(".claude/settings.json", &s.to_string());
    seed_export(&sb, "work", 2 * 86400, true);
    sb.write(".mcc/profiles/work/history.jsonl", "{}\n");
    let all = findings(&sb, &[]);
    let shim = one(&all, Some("work"), "statusline");
    let export = one(&all, Some("work"), "usage_export");
    assert_eq!(shim["status"], "warn", "{shim}");
    assert_eq!(export["status"], "warn", "{export}");
    assert_eq!(shim["fix"], "mcc sync work --only settings");
    assert_eq!(export["fix"], shim["fix"]);
    // The default has it: its own finding says so.
    assert_eq!(one(&all, Some("default"), "statusline")["status"], "ok");
}

#[test]
fn an_invalid_export_is_a_warning() {
    let sb = healthy_with_exports();
    for bad in [
        "{not json".to_string(),
        sb.read(".mcc/share/usage/default.json")
            .replace("mcc-usage/1", "mcc-usage/9"),
        // Another profile's export under this name.
        sb.read(".mcc/share/usage/default.json")
            .replace("\"alias\": \"default\"", "\"alias\": \"other\""),
        sb.read(".mcc/share/usage/default.json")
            .replace("\"measured_at\": \"", "\"measured_at\": \"x"),
    ] {
        sb.write(".mcc/share/usage/work.json", &bad);
        let o = doctor(&sb, &["--json"]);
        assert!(o.status.success(), "{}", out(&o.stderr));
        let all = json(&o.stdout);
        let f = one(all.as_array().unwrap(), Some("work"), "usage_export");
        assert_eq!(f["status"], "warn", "{bad}: {f}");
        assert_eq!(
            f["message"],
            "~/.mcc/share/usage/work.json is not a valid mcc-usage/1 usage export of profile \"work\""
        );
        assert_eq!(
            f["fix"],
            "remove ~/.mcc/share/usage/work.json: mcc writes it again"
        );
    }
}

#[test]
fn an_overlay_statusline_gets_a_fix_that_works_for_it() {
    let sb = healthy_with_exports();
    sb.write(
        ".mcc/profiles/work/settings.mcc.json",
        r#"{"statusLine":{"type":"command","command":"echo work"}}"#,
    );
    sb.write(
        ".mcc/profiles/work/settings.json",
        r#"{"statusLine":{"type":"command","command":"echo work"}}"#,
    );
    seed_export(&sb, "work", 2 * 86400, true);
    sb.write(".mcc/profiles/work/history.jsonl", "{}\n");
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("work"), "statusline")["status"], "ok");
    let f = one(&all, Some("work"), "usage_export");
    assert_eq!(f["status"], "warn", "{f}");
    let fix = f["fix"].as_str().unwrap();
    assert!(
        fix.starts_with("the profile's settings overlay sets its own statusLine"),
        "{fix}"
    );
    assert!(fix.contains("run `mcc usage --all`"), "{fix}");
}

#[test]
fn api_key_profiles_get_no_export_check() {
    let sb = healthy_with_exports();
    sb.mcc()
        .args(["add", "api", "--fresh", "--api-key-stdin", "-y"])
        .write_stdin("sk-ant-test-doctor\n")
        .assert()
        .success();
    let all = findings(&sb, &[]);
    assert!(of(&all, Some("api"), "usage_export").is_empty(), "{all:#?}");
    // Its shim is in its overlay (`mcc add`), as before.
    assert_eq!(one(&all, Some("api"), "statusline")["status"], "ok");

    // Without the shim in the default, an API-key profile gets no finding.
    let sb = healthy();
    sb.mcc()
        .args(["add", "api", "--fresh", "--api-key-stdin", "-y"])
        .write_stdin("sk-ant-test-doctor\n")
        .assert()
        .success();
    let all = findings(&sb, &[]);
    assert!(of(&all, Some("api"), "statusline").is_empty(), "{all:#?}");
    assert!(of(&all, Some("api"), "usage_export").is_empty(), "{all:#?}");

    // An API-key default profile has no export either, nor the shim check.
    let sb = healthy();
    let mut s = json(sb.read(".claude/settings.json").as_bytes());
    s["apiKeyHelper"] = serde_json::json!("echo key");
    sb.write(".claude/settings.json", &s.to_string());
    let all = findings(&sb, &[]);
    assert!(of(&all, Some("default"), "usage_export").is_empty());
    assert!(of(&all, Some("default"), "statusline").is_empty());
}

#[test]
fn the_export_check_never_prints_identifiers_or_emails() {
    let sb = healthy_with_exports();
    // The state files name the same account, with an email.
    let mut state = json(sb.read(".claude.json").as_bytes());
    state["oauthAccount"] = serde_json::json!({
        "emailAddress": "secret-owner@example.com",
        "accountUuid": ACCOUNT_UUID,
        "organizationUuid": ORG_UUID,
        "organizationType": "claude_max",
    });
    sb.write(".claude.json", &state.to_string());
    seed_export(&sb, "lab", 2 * 86400, true);
    sb.write(".mcc/profiles/lab/history.jsonl", "{}\n");
    for args in [&[][..], &["--json"], &["--json-v2"]] {
        let o = doctor(&sb, args);
        for text in [out(&o.stdout), out(&o.stderr)] {
            for secret in [ACCOUNT_UUID, ORG_UUID, "0d0c7e57", "secret-owner"] {
                assert!(!text.contains(secret), "{secret} in {args:?}: {text}");
            }
        }
    }
    // The new findings name no email at all (the `login` check reports
    // `claude auth status`'s, as before).
    let all = findings(&sb, &[]);
    for f in all
        .iter()
        .filter(|f| f["check"] == "usage_export" || f["check"] == "statusline")
    {
        let text = f.to_string();
        assert!(!text.contains('@'), "{text}");
    }
}

/// Every file under `~/.mcc` but the log, with its contents.
fn mcc_tree(sb: &Sandbox) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let root = sb.path(".mcc");
    let mut files = Vec::new();
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.starts_with(root.join("logs")) {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                dirs.push(p);
            } else {
                let bytes = std::fs::read(&p).unwrap_or_default();
                files.push((p, bytes));
            }
        }
    }
    files.sort();
    files
}

#[test]
fn the_export_check_writes_nothing() {
    // Warnings for the missing shim and a missing export (the default was
    // just used): nothing written, no export folder made.
    let sb = healthy();
    let before = mcc_tree(&sb);
    for args in [&[][..], &["--json"]] {
        let o = doctor(&sb, args);
        assert!(o.status.success(), "{}", out(&o.stderr));
    }
    assert_eq!(mcc_tree(&sb), before);
    assert!(!sb.exists(".mcc/share"), "doctor created the export folder");
    // A stale export of a used profile: left as it was.
    seed_export(&sb, "work", 2 * 86400, true);
    sb.write(".mcc/profiles/work/history.jsonl", "{}\n");
    let before = mcc_tree(&sb);
    let all = findings(&sb, &[]);
    assert_eq!(one(&all, Some("work"), "usage_export")["status"], "warn");
    assert_eq!(mcc_tree(&sb), before);
    let sb = healthy_with_exports();
    let before = sb.read(".mcc/share/usage/work.json");
    doctor(&sb, &[]);
    assert_eq!(sb.read(".mcc/share/usage/work.json"), before);
    for alias in ["default", "work", "lab"] {
        let memo = format!(".mcc/state/{alias}/export-identity.json");
        assert!(!sb.exists(&memo), "{memo}");
    }
}

#[test]
fn transcripts_are_checked_for_all_accounts_together() {
    let sb = healthy();
    let all = findings(&sb, &[]);
    let f = one(&all, None, "transcripts");
    assert_eq!(f["status"], "ok", "{f}");
    assert!(f["fix"].is_null(), "{f}");
    assert!(of(&findings(&sb, &["work"]), None, "transcripts").is_empty());
}
