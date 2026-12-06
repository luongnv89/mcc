//! The usage export (#152): `~/.mcc/share/usage/<alias>.json`, schema
//! `mcc-usage/1`, written beside each profile's statusline cache by the
//! status-line shim, `mcc usage --all` and the `--remote` merge, for apps
//! that read files only (CUStats for Mac). Every test runs in a sandbox
//! (`MCC_HOME`), with the usage endpoint a local stub and ssh a fake.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use common::{
    HOUR_MS, Sandbox, UsageStub, json, now_ms, seed_usage_cache, seed_usage_cache_by, stdout_of,
    usage_sandbox, usage_stub, with_profile,
};
use serde_json::{Value, json};

const STATUS: &str = r#"{"model":{"id":"claude-opus-5"},"rate_limits":{"five_hour":{"used_percentage":23.5,"resets_at":RESET5},"seven_day":{"used_percentage":41.2,"resets_at":RESET7}}}"#;

/// The keys an export has, in order: nothing else, ever, from mcc-usage/1.
const KEYS: [&str; 10] = [
    "schema",
    "alias",
    "account_uuid",
    "org_uuid",
    "org_type",
    "measured_at",
    "written_at",
    "source",
    "five_hour",
    "seven_day",
];

const ACCOUNT_UUID: &str = "acc-11111111-2222-4333-8444-555555555555";
const ORG_UUID: &str = "org-66666666-7777-4888-9999-000000000000";

/// Claude Code's status JSON, with windows resetting in 2 hours and 3 days.
fn status() -> String {
    let now = chrono::Utc::now().timestamp();
    STATUS
        .replace("RESET5", &(now + 2 * 3600).to_string())
        .replace("RESET7", &(now + 3 * 86400).to_string())
}

fn export_rel(alias: &str) -> String {
    format!(".mcc/share/usage/{alias}.json")
}

/// `alias`'s export, checked against the schema and the key list.
fn export(sb: &Sandbox, alias: &str) -> Value {
    let raw = sb.read(&export_rel(alias));
    let v = json(raw.as_bytes());
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, KEYS, "{raw}");
    assert_eq!(v["alias"], alias);
    if let Err(e) = validate(&schema(), &v, &schema()) {
        panic!("{e}: {raw}");
    }
    v
}

/// The default signed in with full identifiers in `~/.claude.json`,
/// `work` (a clone) recorded by `mcc add` as fake@example.com, its state
/// file naming the same login with its identifiers, and `lab` (fresh)
/// never signed in. The shim is installed and synced to the profiles.
fn sandbox() -> Sandbox {
    let sb = Sandbox::new();
    sb.seed_default();
    let mut state = json(sb.read(".claude.json").as_bytes());
    state["oauthAccount"] = json!({
        "emailAddress": "me@example.com",
        "accountUuid": ACCOUNT_UUID,
        "organizationUuid": ORG_UUID,
        "organizationType": "claude_max",
        "organizationName": "Acme",
        "displayName": "Me",
    });
    sb.write(".claude.json", &state.to_string());
    with_profile(&sb, "work", "--clone");
    with_profile(&sb, "lab", "--fresh");
    sb.write(
        ".mcc/profiles/work/.claude.json",
        r#"{"oauthAccount":{"emailAddress":"fake@example.com","accountUuid":"acc-work","organizationUuid":"org-work","organizationType":"claude_team"}}"#,
    );
    sb.mcc().args(["statusline", "install"]).assert().success();
    sb.mcc()
        .args(["sync", "--all", "--only", "settings", "--yes"])
        .assert()
        .success();
    sb
}

/// Run the shim as Claude Code does for the config dir `dir` (`None`: the
/// default profile), with `umask` set first.
fn render(sb: &Sandbox, dir: Option<&str>, input: &str, umask: &str) {
    let settings = match dir {
        Some(d) => format!("{d}/settings.json"),
        None => ".claude/settings.json".into(),
    };
    let cmd = json(sb.read(&settings).as_bytes())["statusLine"]["command"]
        .as_str()
        .unwrap()
        .to_string();
    let base = sb.mcc();
    let mut c = std::process::Command::new("sh");
    c.env_clear()
        .envs(base.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))))
        .current_dir(sb.home())
        .args(["-c", &format!("umask {umask}; {cmd}")]);
    if let Some(d) = dir {
        c.env("CLAUDE_CONFIG_DIR", sb.path(d));
    }
    assert_cmd::Command::from_std(c)
        .write_stdin(input)
        .timeout(Duration::from_secs(20))
        .assert()
        .success();
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

/// Neither an email nor a token anywhere in the exports.
fn assert_no_secrets(sb: &Sandbox) {
    let dir = sb.path(".mcc/share/usage");
    for entry in std::fs::read_dir(&dir).unwrap() {
        let raw = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        for secret in [
            "@",
            "me@example.com",
            "fake@example.com",
            "default-token",
            "test-token",
            "token",
            "email",
            "Acme",
            "credentials",
        ] {
            assert!(!raw.contains(secret), "{secret:?} in {raw}");
        }
    }
}

#[test]
fn the_shim_writes_the_export_of_the_default_and_of_a_profile() {
    let sb = sandbox();
    render(&sb, None, &status(), "022");
    let d = export(&sb, "default");
    assert_eq!(d["schema"], "mcc-usage/1");
    assert_eq!(d["source"], "statusline");
    // The default's identity comes from ~/.claude.json.
    assert_eq!(d["account_uuid"], ACCOUNT_UUID);
    assert_eq!(d["org_uuid"], ORG_UUID);
    assert_eq!(d["org_type"], "claude_max");
    assert_eq!(d["five_hour"]["used_percentage"], 23.5);
    assert_eq!(d["seven_day"]["used_percentage"], 41.2);
    // ISO times, the reset converted from Claude Code's epoch seconds.
    let cache = json(sb.read(".mcc/state/default/usage.json").as_bytes());
    let reset =
        chrono::DateTime::from_timestamp(cache["seven_day"]["resets_at"].as_i64().unwrap(), 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    assert_eq!(d["seven_day"]["resets_at"], reset);
    assert_eq!(d["measured_at"], cache["updated_at"]);
    assert_eq!(d["written_at"], d["measured_at"]);

    // A profile: `mcc add`'s record, completed from its state file (the
    // same login).
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    let w = export(&sb, "work");
    assert_eq!(w["source"], "statusline");
    assert_eq!(w["account_uuid"], "acc-work");
    assert_eq!(w["org_uuid"], "org-work");
    assert_eq!(w["org_type"], "claude_team");
    assert_no_secrets(&sb);

    // No rate limits (before the first response): the export stays as is.
    let before = sb.read(&export_rel("work"));
    render(&sb, Some(".mcc/profiles/work"), r#"{"model":{}}"#, "022");
    assert_eq!(sb.read(&export_rel("work")), before);
}

/// `work`'s `[profiles.work.account]` record with these identifiers added
/// to what `mcc add` recorded (its email, fake@example.com).
fn record_identity(sb: &Sandbox, uuid: &str, org_uuid: &str, org_type: &str) {
    let cfg = sb.read(".mcc/config.toml");
    let cfg = cfg.replacen(
        "[profiles.work.account]\n",
        &format!(
            "[profiles.work.account]\nuuid = \"{uuid}\"\norganization_uuid = \"{org_uuid}\"\norganization_type = \"{org_type}\"\n"
        ),
        1,
    );
    assert!(cfg.contains(uuid), "{cfg}");
    sb.write(".mcc/config.toml", &cfg);
}

#[test]
fn the_state_files_login_wins_and_the_record_only_fills_its_gaps() {
    // Signed in to another account since `mcc add` (an in-session /login):
    // its numbers go out under its own identity, never the record's, and
    // no field of the record is mixed in.
    let sb = sandbox();
    record_identity(&sb, "acc-recorded", "org-recorded", "claude_pro");
    sb.write(
        ".mcc/profiles/work/.claude.json",
        r#"{"oauthAccount":{"emailAddress":"other@example.com","accountUuid":"acc-other","organizationType":"claude_max"}}"#,
    );
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    let w = export(&sb, "work");
    assert_eq!(w["account_uuid"], "acc-other");
    assert_eq!(w["org_uuid"], Value::Null);
    assert_eq!(w["org_type"], "claude_max");

    // The same login (same email): the record fills what the state file
    // lacks, in the same organization.
    let sb = sandbox();
    record_identity(&sb, "acc-work", "org-work", "claude_pro");
    sb.write(
        ".mcc/profiles/work/.claude.json",
        r#"{"oauthAccount":{"emailAddress":"fake@example.com","organizationUuid":"org-work"}}"#,
    );
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    let w = export(&sb, "work");
    assert_eq!(w["account_uuid"], "acc-work");
    assert_eq!(w["org_uuid"], "org-work");
    assert_eq!(w["org_type"], "claude_pro");

    // No account in the state file: the record's.
    sb.write(".mcc/profiles/work/.claude.json", r#"{"theme":"dark"}"#);
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    assert_eq!(export(&sb, "work")["org_type"], "claude_pro");

    // A state file caught half written keeps the identity already
    // exported, not the record's.
    sb.write(
        ".mcc/profiles/work/.claude.json",
        r#"{"oauthAccount":{"emailAddress":"fake@example.com","accountUuid":"acc-now","organizationUuid":"org-now","organizationType":"claude_team"}}"#,
    );
    after_switch(&sb);
    assert_eq!(export(&sb, "work")["account_uuid"], "acc-now");
    sb.write(
        ".mcc/profiles/work/.claude.json",
        r#"{"oauthAccount":{"emailAddress":"fake@exa"#,
    );
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    let w = export(&sb, "work");
    assert_eq!(w["account_uuid"], "acc-now");
    assert_eq!(w["org_type"], "claude_team");
}

/// Set `rel`'s mtime to `t`.
fn set_mtime(sb: &Sandbox, rel: &str, t: std::time::SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(sb.path(rel))
        .unwrap()
        .set_modified(t)
        .unwrap();
}

#[test]
fn a_login_since_the_last_export_shows_whatever_the_file_times_say() {
    // Review of #157: the shim used to keep the exported identity while
    // the state file looked older than the export, so an in-session
    // `/login` caught between its read and its write stuck. Now only the
    // very file read, unchanged and settled, is not read again.
    let sb = sandbox();
    let state = ".mcc/profiles/work/.claude.json";
    // Let the state file settle (2 s), so the shim remembers it.
    std::thread::sleep(Duration::from_millis(2100));
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    assert_eq!(export(&sb, "work")["account_uuid"], "acc-work");
    assert!(sb.exists(".mcc/state/work/export-identity.json"));
    let remembered = sb.read(".mcc/state/work/export-identity.json");
    assert!(!remembered.contains('@'), "{remembered}");
    // Another account, same size, its mtime set back even an hour: the
    // new account is read.
    let mtime = std::fs::metadata(sb.path(state))
        .unwrap()
        .modified()
        .unwrap();
    let before = sb.read(state);
    let after = before
        .replace("acc-work", "acc-next")
        .replace("org-work", "org-next");
    assert_eq!(before.len(), after.len());
    sb.write(state, &after);
    set_mtime(&sb, state, mtime - Duration::from_secs(3600));
    after_switch(&sb);
    let w = export(&sb, "work");
    assert_eq!(w["account_uuid"], "acc-next");
    assert_eq!(w["org_uuid"], "org-next");
    // And changed again within the same second: read again.
    sb.write(state, &before);
    set_mtime(&sb, state, mtime - Duration::from_secs(3600));
    after_switch(&sb);
    assert_eq!(export(&sb, "work")["account_uuid"], "acc-work");
}

/// `work`'s state file names another account: a session from before is
/// held back, which records the switch (#160), then a session started
/// after it writes the new account's numbers.
fn after_switch(sb: &Sandbox) {
    let exported = sb.read(&export_rel("work"));
    render(sb, Some(".mcc/profiles/work"), &status(), "022");
    assert_eq!(sb.read(&export_rel("work")), exported, "an older session");
    assert!(sb.exists(".mcc/state/work/account-switched-at"));
    backdate_switch(sb, "work");
    render(sb, Some(".mcc/profiles/work"), &status(), "022");
}

#[test]
fn a_session_with_claude_config_dir_set_to_the_default_dir_gets_no_export() {
    // Claude Code keeps an explicitly set `CLAUDE_CONFIG_DIR`'s login
    // apart (`<dir>/.claude.json`, its own Keychain entry), even when it is
    // ~/.claude: its numbers may not be ~/.claude.json's account.
    let sb = sandbox();
    render(&sb, Some(".claude"), &status(), "022");
    assert!(sb.exists(".mcc/state/default/usage.json"), "still cached");
    assert!(!sb.exists(&export_rel("default")));
    // Unset, as Claude Code started plainly: written.
    render(&sb, None, &status(), "022");
    assert_eq!(export(&sb, "default")["account_uuid"], ACCOUNT_UUID);
}

#[test]
fn a_directory_mcc_no_longer_manages_gets_no_export() {
    // A deleted profile's session still running: its directory is under
    // ~/.mcc/profiles but no longer registered.
    let sb = sandbox();
    let settings = sb.read(".mcc/profiles/work/settings.json");
    sb.write(".mcc/profiles/ghost/settings.json", &settings);
    render(&sb, Some(".mcc/profiles/ghost"), &status(), "022");
    assert!(sb.exists(".mcc/state/ghost/usage.json"));
    assert!(!sb.exists(&export_rel("ghost")));
}

#[test]
fn a_profile_without_identity_still_gets_its_export() {
    let sb = sandbox();
    render(&sb, Some(".mcc/profiles/lab"), &status(), "022");
    let lab = export(&sb, "lab");
    for key in ["account_uuid", "org_uuid", "org_type"] {
        assert_eq!(lab[key], Value::Null, "{key}: {lab}");
    }
    assert_eq!(lab["five_hour"]["used_percentage"], 23.5);
}

#[test]
fn the_export_is_world_readable_whatever_the_umask() {
    let sb = sandbox();
    render(&sb, None, &status(), "077");
    assert_eq!(mode(&sb.path(&export_rel("default"))), 0o644);
    assert_eq!(mode(&sb.path(".mcc/share/usage")), 0o755);
    assert_eq!(mode(&sb.path(".mcc/share")), 0o755);
    // Rewritten over a 0600 file: 0644 again, and no temp file left.
    std::fs::set_permissions(
        sb.path(&export_rel("default")),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    render(&sb, None, &status(), "077");
    assert_eq!(mode(&sb.path(&export_rel("default"))), 0o644);
    let names: Vec<String> = std::fs::read_dir(sb.path(".mcc/share/usage"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["default.json"]);
}

#[test]
fn a_window_that_has_reset_is_written_as_null() {
    let sb = sandbox();
    let now = chrono::Utc::now().timestamp();
    let input = STATUS
        .replace("RESET5", &(now - 60).to_string())
        .replace("RESET7", &(now + 86400).to_string());
    render(&sb, None, &input, "022");
    let d = export(&sb, "default");
    assert_eq!(d["five_hour"], Value::Null);
    assert_eq!(d["seven_day"]["used_percentage"], 41.2);
}

#[test]
fn an_api_key_profile_gets_no_export() {
    let sb = Sandbox::new();
    sb.seed_default();
    sb.mcc()
        .args(["add", "api", "--fresh", "--api-key-helper", "echo x", "-y"])
        .assert()
        .success();
    // `mcc add` gave its settings the shim (in its overlay). Even a status with rate
    // limits writes no export for it.
    render(&sb, Some(".mcc/profiles/api"), &status(), "022");
    render(
        &sb,
        Some(".mcc/profiles/api"),
        r#"{"cost":{"total_cost_usd":0.5},"session_id":"s1"}"#,
        "022",
    );
    // The shim did run for it (it cached what it got), yet no export.
    assert!(sb.exists(".mcc/state/api/usage.json"));
    assert!(!sb.exists(&export_rel("api")));
}

#[test]
fn usage_all_writes_a_live_export_for_each_profile_it_looked_up() {
    let sb = usage_sandbox();
    let mut state = json(sb.read(".claude.json").as_bytes());
    state["oauthAccount"]["accountUuid"] = json!(ACCOUNT_UUID);
    sb.write(".claude.json", &state.to_string());
    let stub = usage_stub();
    let before = chrono::Utc::now().timestamp();
    sb.mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .args(["usage", "--all"])
        .assert()
        .success();
    let d = export(&sb, "default");
    assert_eq!(d["source"], "live");
    assert_eq!(d["account_uuid"], ACCOUNT_UUID);
    assert_eq!(d["five_hour"]["used_percentage"], 42.4);
    assert_eq!(d["seven_day"]["used_percentage"], 18.0);
    let measured = chrono::DateTime::parse_from_rfc3339(d["measured_at"].as_str().unwrap())
        .unwrap()
        .timestamp();
    assert!(measured >= before, "{d}");
    let w = export(&sb, "work");
    assert_eq!(w["source"], "live");
    assert_eq!(w["seven_day"]["used_percentage"], 64.0);
    // `lab` is signed out: nothing looked up, no export.
    assert!(!sb.exists(&export_rel("lab")));
    assert_no_secrets(&sb);

    // A failed lookup leaves the export as it was.
    let before = sb.read(&export_rel("work"));
    let down = UsageStub::start(|_| (500, "{}".into()));
    sb.mcc()
        .env("MCC_USAGE_URL", &down.url)
        .args(["usage", "--all"])
        .assert()
        .success();
    assert_eq!(sb.read(&export_rel("work")), before);
}

/// A machine with the default signed in to `email` (a valid token).
fn machine(email: &str, token: &str) -> Sandbox {
    let sb = Sandbox::new();
    sb.seed_default();
    sb.sign_in(".claude", ".claude.json", email);
    sb.seed_oauth(".claude", token, now_ms() + HOUR_MS);
    sb
}

/// Ann's account and organization, as her state files and caches name it.
const ANN: (&str, &str) = ("acc-ann", "org-ann");

/// [`machine`], its `~/.claude.json` naming the account `(uuid, org)` too.
fn machine_of(email: &str, token: &str, (uuid, org): (&str, &str)) -> Sandbox {
    let sb = machine(email, token);
    let mut state = json(sb.read(".claude.json").as_bytes());
    state["oauthAccount"]["accountUuid"] = json!(uuid);
    state["oauthAccount"]["organizationUuid"] = json!(org);
    sb.write(".claude.json", &state.to_string());
    sb
}

/// `mcc usage --json-v2 --remote` on `local`, nothing looked up live.
fn remote_merge(local: &Sandbox) {
    let stub = UsageStub::start(|_| (500, "{}".into()));
    stdout_of(
        local
            .mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .args(["usage", "--json-v2", "--remote"]),
    );
    assert!(stub.requests().is_empty(), "nothing looked up live");
}

#[test]
fn the_remote_merge_writes_a_remote_export_with_the_other_machines_time() {
    let local = machine_of("ann@example.com", "tok-1", ANN);
    let lab = machine_of("ann@example.com", "tok-2", ANN);
    seed_usage_cache(&local, "default", None, Some((20.0, 86400)), 30 * 60);
    seed_usage_cache_by(&lab, "default", ANN, None, Some((70.0, 86400)), 60);
    local.add_machine("lab", "lab-host", Some(&lab), None);
    let stub = UsageStub::start(|_| (500, "{}".into()));
    stdout_of(
        local
            .mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .args(["usage", "--json-v2", "--remote"]),
    );
    let d = export(&local, "default");
    assert_eq!(d["source"], "remote");
    assert_eq!(d["seven_day"]["used_percentage"], 70.0);
    assert_eq!(d["account_uuid"], ANN.0);
    let theirs = json(lab.read(".mcc/state/default/usage.json").as_bytes());
    assert_eq!(d["measured_at"], theirs["updated_at"]);
    assert_ne!(d["written_at"], d["measured_at"]);
    assert!(stub.requests().is_empty(), "nothing looked up live");
    assert_no_secrets(&local);

    // An older point elsewhere writes nothing.
    std::fs::remove_file(local.path(&export_rel("default"))).unwrap();
    seed_usage_cache(&local, "default", None, Some((10.0, 86400)), 10);
    stdout_of(
        local
            .mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .args(["usage", "--json-v2", "--remote"]),
    );
    assert!(!local.exists(&export_rel("default")));
}

#[test]
fn the_remote_merge_exports_no_point_that_records_another_account() {
    // Lab's cache was written while its default was signed in to another
    // account; its state file names Ann now (a `/login` that left the
    // cache), so its row is matched to Ann's. The numbers are saved here as
    // before, but never exported under Ann's identity.
    let local = machine_of("ann@example.com", "tok-1", ANN);
    let lab = machine_of("ann@example.com", "tok-2", ANN);
    seed_usage_cache(&local, "default", None, Some((20.0, 86400)), 30 * 60);
    seed_usage_cache_by(
        &lab,
        "default",
        ("acc-bob", "org-bob"),
        None,
        Some((70.0, 86400)),
        60,
    );
    local.add_machine("lab", "lab-host", Some(&lab), None);
    remote_merge(&local);
    let cache = json(local.read(".mcc/state/default/usage.json").as_bytes());
    assert_eq!(cache["seven_day"]["used_percentage"], 70.0, "{cache}");
    assert_eq!(cache["account_uuid"], "acc-bob", "it keeps whose they are");
    assert!(!local.exists(&export_rel("default")));
    // Nor later, from this machine's cache, by another merge.
    remote_merge(&local);
    assert!(!local.exists(&export_rel("default")));
}

#[test]
fn the_remote_merge_exports_no_point_that_records_no_account() {
    // An older mcc's cache (here or on the other machine) names no account:
    // in doubt, so saved but not exported.
    let local = machine_of("ann@example.com", "tok-1", ANN);
    let lab = machine_of("ann@example.com", "tok-2", ANN);
    seed_usage_cache(&local, "default", None, Some((20.0, 86400)), 30 * 60);
    seed_usage_cache(&lab, "default", None, Some((70.0, 86400)), 60);
    local.add_machine("lab", "lab-host", Some(&lab), None);
    remote_merge(&local);
    let cache = json(local.read(".mcc/state/default/usage.json").as_bytes());
    assert_eq!(cache["seven_day"]["used_percentage"], 70.0, "{cache}");
    assert!(cache.get("account_uuid").is_none(), "{cache}");
    assert!(!local.exists(&export_rel("default")));
}

#[test]
fn the_shims_cache_names_the_account_unless_the_login_is_its_own() {
    let sb = sandbox();
    render(&sb, None, &status(), "022");
    let cache = json(sb.read(".mcc/state/default/usage.json").as_bytes());
    assert_eq!(cache["account_uuid"], ACCOUNT_UUID);
    assert_eq!(cache["org_uuid"], ORG_UUID);
    assert!(!sb.read(".mcc/state/default/usage.json").contains('@'));
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    let cache = json(sb.read(".mcc/state/work/usage.json").as_bytes());
    assert_eq!(cache["account_uuid"], "acc-work");
    assert_eq!(cache["org_uuid"], "org-work");
    // `CLAUDE_CONFIG_DIR` set to ~/.claude: its login is its own.
    render(&sb, Some(".claude"), &status(), "022");
    let cache = json(sb.read(".mcc/state/default/usage.json").as_bytes());
    assert!(cache["seven_day"].is_object(), "{cache}");
    for key in ["account_uuid", "org_uuid"] {
        assert!(cache.get(key).is_none(), "{key}: {cache}");
    }
    // A profile whose account mcc doesn't know: no account either.
    render(&sb, Some(".mcc/profiles/lab"), &status(), "022");
    let cache = json(sb.read(".mcc/state/lab/usage.json").as_bytes());
    assert!(cache.get("account_uuid").is_none(), "{cache}");
}

/// Claude Code's status JSON with these numbers and resets (epoch seconds).
fn status_of(five: (f64, i64), seven: (f64, i64)) -> String {
    json!({"rate_limits": {
        "five_hour": {"used_percentage": five.0, "resets_at": five.1},
        "seven_day": {"used_percentage": seven.0, "resets_at": seven.1},
    }})
    .to_string()
}

#[test]
fn two_sessions_of_one_profile_never_step_the_numbers_backwards() {
    // #153: two Claude Code sessions on `work` refresh in turn; the one
    // that saw less writes last. Cache and export keep the higher numbers.
    let sb = sandbox();
    let now = chrono::Utc::now().timestamp();
    let (r5, r7) = (now + 2 * 3600, now + 3 * 86400);
    let work = Some(".mcc/profiles/work");
    render(&sb, work, &status_of((30.0, r5), (50.0, r7)), "022");
    render(&sb, work, &status_of((25.0, r5), (51.0, r7)), "022");
    let cache = json(sb.read(".mcc/state/work/usage.json").as_bytes());
    assert_eq!(cache["five_hour"]["used_percentage"], 30.0, "{cache}");
    assert_eq!(cache["seven_day"]["used_percentage"], 51.0, "{cache}");
    assert_eq!(cache["account_uuid"], "acc-work");
    let e = export(&sb, "work");
    assert_eq!(e["five_hour"]["used_percentage"], 30.0);
    assert_eq!(e["seven_day"]["used_percentage"], 51.0);
    assert_eq!(e["account_uuid"], "acc-work");

    // The 5-hour window resets: the new one replaces it, lower or not; a
    // session still showing the old window is ignored after that.
    let next = r5 + 5 * 3600;
    render(&sb, work, &status_of((2.0, next), (51.0, r7)), "022");
    render(&sb, work, &status_of((31.0, r5), (51.0, r7)), "022");
    let e = export(&sb, "work");
    assert_eq!(e["five_hour"]["used_percentage"], 2.0);
    let next_iso = chrono::DateTime::from_timestamp(next, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    assert_eq!(e["five_hour"]["resets_at"], next_iso);
    assert_no_secrets(&sb);
}

#[test]
fn a_live_lookup_replaces_the_numbers_even_when_lower() {
    // `mcc usage --all` is what the server says now: it replaces what is
    // cached and exported, also with lower numbers in the same window
    // (limits reset early), which a merge (#153) would hold back.
    let sb = usage_sandbox();
    let mut state = json(sb.read(".claude.json").as_bytes());
    state["oauthAccount"]["accountUuid"] = json!(ACCOUNT_UUID);
    state["oauthAccount"]["organizationUuid"] = json!(ORG_UUID);
    state["oauthAccount"]["organizationType"] = json!("claude_max");
    sb.write(".claude.json", &state.to_string());
    let (five, week) = (common::rfc3339_in(2 * 3600), common::rfc3339_in(3 * 86400));
    let lookup = |p5: f64, p7: f64| {
        let (five, week) = (five.clone(), week.clone());
        let stub = UsageStub::start(move |_| {
            (
                200,
                format!(
                    r#"{{"five_hour":{{"utilization":{p5},"resets_at":"{five}"}},"seven_day":{{"utilization":{p7},"resets_at":"{week}"}}}}"#
                ),
            )
        });
        sb.mcc()
            .env("MCC_USAGE_URL", &stub.url)
            .args(["usage", "--all"])
            .assert()
            .success();
    };
    lookup(50.0, 100.0);
    lookup(40.0, 0.0);
    let cache = json(sb.read(".mcc/state/default/usage.json").as_bytes());
    assert_eq!(cache["five_hour"]["used_percentage"], 40.0, "{cache}");
    assert_eq!(cache["seven_day"]["used_percentage"], 0.0, "{cache}");
    let d = export(&sb, "default");
    assert_eq!(d["source"], "live");
    assert_eq!(d["account_uuid"], ACCOUNT_UUID);
    assert_eq!(d["five_hour"]["used_percentage"], 40.0);
    assert_eq!(d["seven_day"]["used_percentage"], 0.0);
    assert_no_secrets(&sb);
}

#[test]
fn a_live_lookup_replaces_what_the_status_line_cached_and_the_next_refresh_merges() {
    // The live lookup replaces the status line's numbers, lower or not.
    // The status line gives whole epoch seconds; the usage API gives a
    // fraction of a second earlier, which the cache cuts to the second
    // before. Still one window for the session's next refresh: its lower
    // number doesn't replace the live one, its higher one does.
    let sb = usage_sandbox();
    let mut state = json(sb.read(".claude.json").as_bytes());
    state["oauthAccount"]["accountUuid"] = json!(ACCOUNT_UUID);
    state["oauthAccount"]["organizationUuid"] = json!(ORG_UUID);
    state["oauthAccount"]["organizationType"] = json!("claude_max");
    sb.write(".claude.json", &state.to_string());
    let now = chrono::Utc::now().timestamp();
    let (r5, r7) = (now + 2 * 3600, now + 3 * 86400);
    sb.mcc()
        .arg("statusline")
        .write_stdin(status_of((60.0, r5), (30.0, r7)))
        .assert()
        .success();
    let api = |t: i64| {
        (chrono::DateTime::from_timestamp(t, 0).unwrap() - chrono::Duration::milliseconds(100))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };
    let (five, week) = (api(r5), api(r7));
    let stub = UsageStub::start(move |_| {
        (
            200,
            format!(
                r#"{{"five_hour":{{"utilization":55,"resets_at":"{five}"}},"seven_day":{{"utilization":35,"resets_at":"{week}"}}}}"#
            ),
        )
    });
    sb.mcc()
        .env("MCC_USAGE_URL", &stub.url)
        .args(["usage", "--all"])
        .assert()
        .success();
    let cache = json(sb.read(".mcc/state/default/usage.json").as_bytes());
    assert_eq!(cache["five_hour"]["used_percentage"], 55.0, "{cache}");
    assert_eq!(cache["seven_day"]["used_percentage"], 35.0, "{cache}");
    let d = export(&sb, "default");
    assert_eq!(d["five_hour"]["used_percentage"], 55.0);
    assert_eq!(d["seven_day"]["used_percentage"], 35.0);
    assert_eq!(d["account_uuid"], ACCOUNT_UUID);
    sb.mcc()
        .arg("statusline")
        .write_stdin(status_of((50.0, r5), (36.0, r7)))
        .assert()
        .success();
    let cache = json(sb.read(".mcc/state/default/usage.json").as_bytes());
    assert_eq!(cache["five_hour"]["used_percentage"], 55.0, "{cache}");
    assert_eq!(cache["seven_day"]["used_percentage"], 36.0, "{cache}");
    let d = export(&sb, "default");
    assert_eq!(d["five_hour"]["used_percentage"], 55.0);
    assert_eq!(d["seven_day"]["used_percentage"], 36.0);
}

#[test]
fn a_session_whose_login_is_its_own_is_never_merged_into_the_export() {
    // `CLAUDE_CONFIG_DIR` set to ~/.claude: maybe another account. Its
    // numbers replace the default's cache (they name no account) and are
    // never exported; the default's export keeps its own account's.
    let sb = sandbox();
    let now = chrono::Utc::now().timestamp();
    let (r5, r7) = (now + 2 * 3600, now + 3 * 86400);
    render(&sb, None, &status_of((40.0, r5), (60.0, r7)), "022");
    let before = sb.read(&export_rel("default"));
    render(
        &sb,
        Some(".claude"),
        &status_of((90.0, r5), (95.0, r7)),
        "022",
    );
    let cache = json(sb.read(".mcc/state/default/usage.json").as_bytes());
    assert_eq!(cache["five_hour"]["used_percentage"], 90.0, "{cache}");
    assert!(cache.get("account_uuid").is_none(), "{cache}");
    assert_eq!(sb.read(&export_rel("default")), before);
    // The default's own session next: the unstamped cache is replaced,
    // not merged (90 is not this account's), and so is the export's 5h.
    render(&sb, None, &status_of((41.0, r5), (61.0, r7)), "022");
    let cache = json(sb.read(".mcc/state/default/usage.json").as_bytes());
    assert_eq!(cache["five_hour"]["used_percentage"], 41.0, "{cache}");
    let e = export(&sb, "default");
    assert_eq!(e["five_hour"]["used_percentage"], 41.0);
    assert_eq!(e["seven_day"]["used_percentage"], 61.0);
    assert_eq!(e["account_uuid"], ACCOUNT_UUID);
}

#[test]
fn the_remote_merge_keeps_this_machines_own_live_lookup_live() {
    // `--remote --all`: this machine's own lookup is the newest point; the
    // merge saving it again must not relabel it `remote`.
    let local = machine("ann@example.com", "tok-1");
    let lab = machine("bob@example.com", "tok-2");
    local.add_machine("lab", "lab-host", Some(&lab), None);
    let (five, week) = (common::rfc3339_in(2 * 3600), common::rfc3339_in(3 * 86400));
    let stub = UsageStub::start(move |_| {
        (
            200,
            format!(
                r#"{{"five_hour":{{"utilization":5,"resets_at":"{five}"}},"seven_day":{{"utilization":30,"resets_at":"{week}"}}}}"#
            ),
        )
    });
    stdout_of(local.mcc().env("MCC_USAGE_URL", &stub.url).args([
        "usage",
        "--all",
        "--json-v2",
        "--remote",
    ]));
    let d = export(&local, "default");
    assert_eq!(d["source"], "live");
    assert_eq!(d["seven_day"]["used_percentage"], 30.0);
}

#[test]
fn delete_removes_the_export_and_rename_moves_it() {
    let sb = sandbox();
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    render(&sb, Some(".mcc/profiles/lab"), &status(), "022");
    let before = export(&sb, "work");

    sb.mcc().args(["rename", "work", "job"]).assert().success();
    assert!(!sb.exists(&export_rel("work")));
    let job = export(&sb, "job");
    // Built again as of the rename: only `alias` and `written_at` change.
    for key in KEYS
        .iter()
        .filter(|k| !matches!(**k, "alias" | "written_at"))
    {
        assert_eq!(job[*key], before[*key], "{key}");
    }

    sb.mcc()
        .args(["delete", "job", "--yes", "--keep-auth"])
        .assert()
        .success();
    assert!(!sb.exists(&export_rel("job")));
    // Another profile's export stays.
    assert!(sb.exists(&export_rel("lab")));
}

#[test]
fn switching_the_default_account_drops_the_old_accounts_exports() {
    let sb = Sandbox::new();
    sb.seed_default();
    with_profile(&sb, "work", "--clone");
    sb.sign_in(".claude", ".claude.json", "me@home.test");
    sb.sign_in(
        ".mcc/profiles/work",
        ".mcc/profiles/work/.claude.json",
        "dev@acme.test",
    );
    sb.mcc().args(["statusline", "install"]).assert().success();
    sb.mcc()
        .args(["sync", "work", "--only", "settings", "--yes"])
        .assert()
        .success();
    render(&sb, None, &status(), "022");
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    assert!(sb.exists(&export_rel("default")));
    assert!(sb.exists(&export_rel("work")));

    // A trade: both profiles change accounts, so neither keeps the old
    // account's numbers under its new identity.
    sb.mcc()
        .env("FAKE_PER_DIR", "1")
        .args(["default", "work", "-y"])
        .assert()
        .success();
    assert!(!sb.exists(&export_rel("default")));
    assert!(!sb.exists(&export_rel("work")));
    // Both sides' switches are recorded.
    for side in ["default", "work"] {
        assert!(
            sb.exists(&format!(".mcc/state/{side}/account-switched-at")),
            "{side}"
        );
    }

    // A session started before the switch (this test, the shim's
    // session) may still report the old account: nothing is written for
    // it, neither the export nor the cache the `--remote` merge exports.
    render(&sb, None, &status(), "022");
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    assert!(!sb.exists(&export_rel("default")));
    assert!(!sb.exists(&export_rel("work")));
    assert!(!sb.exists(".mcc/state/default/usage.json"));
    assert!(!sb.exists(".mcc/state/work/usage.json"));

    // A session started after it writes the new account's.
    backdate_switch(&sb, "default");
    render(&sb, None, &status(), "022");
    export(&sb, "default");
    assert!(sb.exists(".mcc/state/default/usage.json"));
}

/// Move `alias`'s recorded account switch back to 2000, before any
/// process of this test started: its sessions then count as after it.
fn backdate_switch(sb: &Sandbox, alias: &str) {
    sb.write(
        &format!(".mcc/state/{alias}/account-switched-at"),
        "2000-01-01T00:00:00Z\n",
    );
}

#[test]
fn signing_the_default_in_to_a_new_account_drops_its_export() {
    let sb = Sandbox::new();
    sb.seed_default();
    sb.sign_in(".claude", ".claude.json", "me@home.test");
    sb.mcc().args(["statusline", "install"]).assert().success();
    render(&sb, None, &status(), "022");
    assert!(sb.exists(&export_rel("default")));
    sb.mcc()
        .env("FAKE_PER_DIR", "1")
        .args(["default", "--new", "--email", "new@else.test", "-y"])
        .assert()
        .success();
    assert!(!sb.exists(&export_rel("default")));
    assert!(sb.exists(".mcc/state/default/account-switched-at"));
    render(&sb, None, &status(), "022");
    assert!(!sb.exists(&export_rel("default")), "a session from before");
}

#[test]
fn a_session_started_after_a_switch_long_ago_still_writes() {
    // The guard costs nothing once every session is newer than the switch.
    let sb = sandbox();
    backdate_switch(&sb, "default");
    render(&sb, None, &status(), "022");
    assert_eq!(export(&sb, "default")["account_uuid"], ACCOUNT_UUID);
    // ...unless the status line says the session is older than it.
    sb.write(
        ".mcc/state/default/account-switched-at",
        &format!("{}\n", common::rfc3339_in(-3600)),
    );
    std::fs::remove_file(sb.path(&export_rel("default"))).unwrap();
    let long = status().replace(
        r#""model""#,
        r#""cost":{"total_duration_ms":7200000},"model""#,
    );
    render(&sb, None, &long, "022");
    assert!(!sb.exists(&export_rel("default")));
}

// ---- account switches without `mcc default` (#160) ---------------------------

/// `work`'s state file before (`sandbox()`) and after a sign-in to another
/// account.
const WORK_A: &str = r#"{"oauthAccount":{"emailAddress":"fake@example.com","accountUuid":"acc-work","organizationUuid":"org-work","organizationType":"claude_team"}}"#;
const WORK_B: &str = r#"{"oauthAccount":{"emailAddress":"other@example.com","accountUuid":"acc-other","organizationUuid":"org-other","organizationType":"claude_max"}}"#;

const WORK: Option<&str> = Some(".mcc/profiles/work");

/// Windows of the old account (`a`) and of the new one (`b`), as epoch
/// seconds: (5-hour reset, weekly reset).
fn windows() -> ((i64, i64), (i64, i64)) {
    let now = chrono::Utc::now().timestamp();
    (
        (now + 2 * 3600, now + 3 * 86400),
        (now + 4 * 3600, now + 5 * 86400),
    )
}

/// `work` exports the old account's numbers, then a session of it runs
/// `/login` to another account: Claude Code rewrites its state file.
fn login_in_session(sb: &Sandbox, (a5, a7): (i64, i64)) {
    render(sb, WORK, &status_of((30.0, a5), (50.0, a7)), "022");
    assert_eq!(export(sb, "work")["account_uuid"], "acc-work");
    assert!(!sb.exists(".mcc/state/work/account-switched-at"));
    sb.write(".mcc/profiles/work/.claude.json", WORK_B);
}

#[test]
fn an_in_session_login_never_puts_the_old_accounts_numbers_under_the_new_identity() {
    let sb = sandbox();
    let ((a5, a7), (b5, b7)) = windows();
    login_in_session(&sb, (a5, a7));

    // A session still on the old account (or the `/login` session itself,
    // whose last response was the old account's): the switch is recorded,
    // and nothing is written under the new identity, export or cache.
    render(&sb, WORK, &status_of((35.0, a5), (52.0, a7)), "022");
    let switched = sb.read(".mcc/state/work/account-switched-at");
    let e = export(&sb, "work");
    assert_eq!(e["account_uuid"], "acc-work");
    assert_eq!(e["five_hour"]["used_percentage"], 30.0);
    let cache = json(sb.read(".mcc/state/work/usage.json").as_bytes());
    assert_eq!(cache["account_uuid"], "acc-work");
    assert_eq!(cache["five_hour"]["used_percentage"], 30.0);
    // Its next refreshes are held back too, and don't move the switch.
    render(&sb, WORK, &status_of((36.0, a5), (53.0, a7)), "022");
    assert_eq!(export(&sb, "work")["account_uuid"], "acc-work");
    assert_eq!(sb.read(".mcc/state/work/account-switched-at"), switched);

    // The `/login` session after a response from the new account: its
    // windows can't be the old account's, so it is written, under the new
    // identity.
    render(&sb, WORK, &status_of((5.0, b5), (10.0, b7)), "022");
    let e = export(&sb, "work");
    assert_eq!(e["account_uuid"], "acc-other");
    assert_eq!(e["org_uuid"], "org-other");
    assert_eq!(e["five_hour"]["used_percentage"], 5.0);
    assert_eq!(e["seven_day"]["used_percentage"], 10.0);
    // The old session again: still held back, the new numbers stay.
    render(&sb, WORK, &status_of((37.0, a5), (54.0, a7)), "022");
    let e = export(&sb, "work");
    assert_eq!(e["account_uuid"], "acc-other");
    assert_eq!(e["five_hour"]["used_percentage"], 5.0);
    let cache = json(sb.read(".mcc/state/work/usage.json").as_bytes());
    assert_eq!(cache["account_uuid"], "acc-other");
    assert_eq!(cache["five_hour"]["used_percentage"], 5.0);
    assert_eq!(sb.read(".mcc/state/work/account-switched-at"), switched);

    // A session started after the switch writes freely.
    backdate_switch(&sb, "work");
    render(&sb, WORK, &status_of((6.0, b5), (11.0, b7)), "022");
    assert_eq!(export(&sb, "work")["five_hour"]["used_percentage"], 6.0);
    assert_no_secrets(&sb);
}

#[test]
fn the_ten_minute_merge_rule_still_holds_after_an_in_session_login() {
    // #153 after #160: the new account's numbers merge as before; stored
    // ones win only while at most 10 minutes older.
    let sb = sandbox();
    let ((a5, a7), (b5, b7)) = windows();
    login_in_session(&sb, (a5, a7));
    render(&sb, WORK, &status_of((40.0, b5), (10.0, b7)), "022");
    assert_eq!(export(&sb, "work")["account_uuid"], "acc-other");
    // Lower numbers in the same window: the higher stay.
    render(&sb, WORK, &status_of((35.0, b5), (10.0, b7)), "022");
    assert_eq!(export(&sb, "work")["five_hour"]["used_percentage"], 40.0);
    // Stored 11 minutes ago: they no longer win.
    let eleven = common::rfc3339_in(-660);
    let mut e = export(&sb, "work");
    e["measured_at"] = json!(eleven);
    sb.write(&export_rel("work"), &e.to_string());
    let mut cache = json(sb.read(".mcc/state/work/usage.json").as_bytes());
    cache["updated_at"] = json!(eleven);
    sb.write(".mcc/state/work/usage.json", &cache.to_string());
    render(&sb, WORK, &status_of((35.0, b5), (10.0, b7)), "022");
    let e = export(&sb, "work");
    assert_eq!(e["account_uuid"], "acc-other");
    assert_eq!(e["five_hour"]["used_percentage"], 35.0);
}

/// `mcc login work`, Claude Code signing it in to the account in `state`.
fn mcc_login_work(sb: &Sandbox, state: &str) -> std::process::Output {
    sb.seed_login(
        ".mcc/profiles/work",
        "tok-work-b2",
        now_ms() + HOUR_MS,
        now_ms() + common::DAY_MS,
    );
    let renewed = common::oauth_blob_with_deadline(
        "tok-renewed-c3",
        now_ms() + 8 * HOUR_MS,
        Some(now_ms() + 30 * common::DAY_MS),
    );
    sb.mcc()
        .env("FAKE_LOGIN_CREDS", &renewed)
        .env("FAKE_LOGIN_STATE", state)
        .args(["login", "work"])
        .output()
        .unwrap()
}

#[test]
fn mcc_login_onto_another_account_holds_older_sessions_back() {
    let sb = sandbox();
    let ((a5, a7), (b5, b7)) = windows();
    render(&sb, WORK, &status_of((30.0, a5), (50.0, a7)), "022");
    assert!(sb.exists(&export_rel("work")));
    let o = mcc_login_work(&sb, WORK_B);
    // Still a failure, as before #160...
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    // ...that records the switch and drops the old account's numbers.
    assert!(sb.exists(".mcc/state/work/account-switched-at"));
    assert!(!sb.exists(&export_rel("work")));
    assert!(!sb.exists(".mcc/state/work/usage.json"));

    // A session from before (this test's): nothing written, whatever its
    // numbers, since mcc made this switch, not a `/login` in a session.
    render(&sb, WORK, &status_of((35.0, a5), (52.0, a7)), "022");
    render(&sb, WORK, &status_of((5.0, b5), (10.0, b7)), "022");
    assert!(!sb.exists(&export_rel("work")));
    assert!(!sb.exists(".mcc/state/work/usage.json"));

    // A session started after it writes the new account's.
    backdate_switch(&sb, "work");
    render(&sb, WORK, &status_of((5.0, b5), (10.0, b7)), "022");
    assert_eq!(export(&sb, "work")["account_uuid"], "acc-other");
    assert_no_secrets(&sb);
}

#[test]
fn mcc_login_to_the_same_account_records_no_switch() {
    let sb = sandbox();
    let ((a5, a7), _) = windows();
    render(&sb, WORK, &status_of((30.0, a5), (50.0, a7)), "022");
    let o = mcc_login_work(&sb, WORK_A);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(!sb.exists(".mcc/state/work/account-switched-at"));
    assert_eq!(export(&sb, "work")["account_uuid"], "acc-work");
    // Sessions from before keep writing.
    render(&sb, WORK, &status_of((33.0, a5), (51.0, a7)), "022");
    let e = export(&sb, "work");
    assert_eq!(e["account_uuid"], "acc-work");
    assert_eq!(e["five_hour"]["used_percentage"], 33.0);
}

#[test]
fn a_delete_that_stops_early_still_removes_the_export() {
    // Review of #157: an error before the registry step returned before
    // the export was removed.
    let sb = sandbox();
    render(&sb, Some(".mcc/profiles/work"), &status(), "022");
    assert!(sb.exists(&export_rel("work")));
    // A folder the directory removal can't empty.
    sb.write(".mcc/profiles/work/locked/file", "x");
    let locked = sb.path(".mcc/profiles/work/locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    let out = sb
        .mcc()
        .args(["delete", "work", "--yes", "--keep-auth"])
        .output()
        .unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!out.status.success(), "the removal was meant to fail");
    assert!(
        sb.read(".mcc/config.toml").contains("[profiles.work]"),
        "stopped before the registry"
    );
    assert!(!sb.exists(&export_rel("work")));
}

#[test]
fn an_orphan_export_is_removed_by_the_next_command() {
    // A session of a deleted profile that wrote its export again after
    // `mcc delete` removed it (it loaded the config before): the next mcc
    // command removes it. Temp files of writers are left alone.
    let sb = sandbox();
    render(&sb, Some(".mcc/profiles/lab"), &status(), "022");
    let lab = sb.read(&export_rel("lab"));
    sb.write(&export_rel("gone"), &lab.replace(r#""lab""#, r#""gone""#));
    sb.write(".mcc/share/usage/.gone.json.mcc-tmp-1", "{}");
    sb.mcc().args(["list", "--no-usage"]).assert().success();
    assert!(!sb.exists(&export_rel("gone")));
    assert!(sb.exists(".mcc/share/usage/.gone.json.mcc-tmp-1"));
    assert_eq!(sb.read(&export_rel("lab")), lab);
}

#[test]
fn a_default_profile_on_an_api_key_gets_no_export() {
    // Review of #157: ~/.claude set up with an API key, like an API-key
    // profile, has no export, even from a status that has rate limits.
    let sb = sandbox();
    render(&sb, None, &status(), "022");
    assert!(sb.exists(&export_rel("default")));
    let mut settings = json(sb.read(".claude/settings.json").as_bytes());
    settings["apiKeyHelper"] = json!("echo x");
    sb.write(".claude/settings.json", &settings.to_string());
    // The export from before goes with the next command...
    sb.mcc().args(["list", "--no-usage"]).assert().success();
    assert!(!sb.exists(&export_rel("default")));
    // ...and the shim writes none.
    render(&sb, None, &status(), "022");
    assert!(sb.exists(".mcc/state/default/usage.json"));
    assert!(!sb.exists(&export_rel("default")));
    // `env.ANTHROPIC_API_KEY` too.
    settings.as_object_mut().unwrap().remove("apiKeyHelper");
    settings["env"] = json!({"ANTHROPIC_API_KEY": "placeholder"});
    sb.write(".claude/settings.json", &settings.to_string());
    render(&sb, None, &status(), "022");
    assert!(!sb.exists(&export_rel("default")));
}

#[test]
fn rename_writes_a_window_that_has_reset_since_as_null() {
    // Review of #157: the export moved by `mcc rename` is built again as of
    // the rename, with the same rule as any export.
    let sb = sandbox();
    let hours_ago = |h: i64| common::rfc3339_in(-h * 3600);
    let in_days = |d: i64| common::rfc3339_in(d * 86400);
    let old = json!({
        "schema": "mcc-usage/1",
        "alias": "work",
        "account_uuid": "acc-work",
        "org_uuid": "org-work",
        "org_type": "claude_team",
        "measured_at": hours_ago(3),
        "written_at": hours_ago(3),
        "source": "statusline",
        "five_hour": {"used_percentage": 50.0, "resets_at": hours_ago(1)},
        "seven_day": {"used_percentage": 40.0, "resets_at": in_days(2)},
    });
    sb.write(&export_rel("work"), &old.to_string());
    sb.mcc().args(["rename", "work", "job"]).assert().success();
    assert!(!sb.exists(&export_rel("work")));
    let job = export(&sb, "job");
    assert_eq!(job["five_hour"], Value::Null, "reset an hour ago");
    assert_eq!(job["seven_day"], old["seven_day"]);
    for key in [
        "account_uuid",
        "org_uuid",
        "org_type",
        "measured_at",
        "source",
    ] {
        assert_eq!(job[key], old[key], "{key}");
    }
    assert_ne!(job["written_at"], old["written_at"]);

    // No reset time: current for a whole window after it was measured.
    let mut old = old;
    old["alias"] = json!("job");
    old["measured_at"] = json!(hours_ago(6));
    old["five_hour"] = json!({"used_percentage": 50.0, "resets_at": null});
    sb.write(&export_rel("job"), &old.to_string());
    sb.mcc().args(["rename", "job", "work"]).assert().success();
    let work = export(&sb, "work");
    assert_eq!(work["five_hour"], Value::Null, "measured 6 hours ago");
    assert_eq!(work["seven_day"], old["seven_day"]);
}

#[test]
fn the_schema_validates_the_fixtures_and_rejects_bad_documents() {
    let schema = schema();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mcc-usage-1");
    let mut n = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let doc = json(&std::fs::read(&path).unwrap());
        if let Err(e) = validate(&schema, &doc, &schema) {
            panic!("{}: {e}", path.display());
        }
        n += 1;
    }
    assert!(n >= 3, "fixtures found: {n}");

    let good = json(&std::fs::read(dir.join("statusline.json")).unwrap());
    let bad = |edit: &dyn Fn(&mut Value)| {
        let mut doc = good.clone();
        edit(&mut doc);
        validate(&schema, &doc, &schema).err()
    };
    type Edit = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Edit)> = vec![
        ("schema 2", Box::new(|d| d["schema"] = json!("mcc-usage/2"))),
        (
            "no alias",
            Box::new(|d| drop(d.as_object_mut().unwrap().remove("alias"))),
        ),
        (
            "no org_type",
            Box::new(|d| drop(d.as_object_mut().unwrap().remove("org_type"))),
        ),
        (
            "epoch time",
            Box::new(|d| d["measured_at"] = json!(1792500000)),
        ),
        (
            "local time",
            Box::new(|d| d["written_at"] = json!("2026-12-02T20:10:29+01:00")),
        ),
        ("unknown source", Box::new(|d| d["source"] = json!("cache"))),
        (
            "string percent",
            Box::new(|d| d["five_hour"]["used_percentage"] = json!("2")),
        ),
        (
            "negative percent",
            Box::new(|d| d["five_hour"]["used_percentage"] = json!(-1)),
        ),
        (
            "window without reset",
            Box::new(|d| drop(d["seven_day"].as_object_mut().unwrap().remove("resets_at"))),
        ),
        (
            "bad reset",
            Box::new(|d| d["seven_day"]["resets_at"] = json!("tomorrow")),
        ),
        ("uuid number", Box::new(|d| d["account_uuid"] = json!(5))),
        ("not an object", Box::new(|d| *d = json!([]))),
    ];
    for (name, edit) in cases {
        assert!(bad(&*edit).is_some(), "{name} was accepted");
    }
}

// ---- a small JSON Schema validator ------------------------------------------
//
// mcc has no JSON Schema crate (and adding one would fetch it); this checks
// the keywords docs/mcc-usage-1.schema.json uses and fails on any other, so
// the schema can't grow a keyword these tests silently ignore.

fn schema() -> Value {
    json(
        &std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/mcc-usage-1.schema.json"))
            .unwrap(),
    )
}

fn validate(s: &Value, v: &Value, root: &Value) -> Result<(), String> {
    let s = s.as_object().ok_or("a schema is an object")?;
    for (key, want) in s {
        match key.as_str() {
            "$schema" | "$id" | "title" | "description" | "$defs" => {}
            "type" => {
                let types: Vec<&str> = match want {
                    Value::String(t) => vec![t],
                    Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect(),
                    _ => return Err("bad type".into()),
                };
                if !types.iter().any(|t| is_type(v, t)) {
                    return Err(format!("{v} is not {types:?}"));
                }
            }
            "const" if v != want => return Err(format!("{v} is not {want}")),
            "const" => {}
            "enum" => {
                if !want.as_array().unwrap().contains(v) {
                    return Err(format!("{v} is not one of {want}"));
                }
            }
            "required" => {
                for k in want.as_array().unwrap() {
                    let k = k.as_str().unwrap();
                    if v.as_object().is_some_and(|o| !o.contains_key(k)) {
                        return Err(format!("{k} is missing"));
                    }
                }
            }
            "properties" => {
                if let Some(o) = v.as_object() {
                    for (k, sub) in want.as_object().unwrap() {
                        if let Some(x) = o.get(k) {
                            validate(sub, x, root).map_err(|e| format!("{k}: {e}"))?;
                        }
                    }
                }
            }
            "$ref" => {
                let name = want
                    .as_str()
                    .and_then(|r| r.strip_prefix("#/$defs/"))
                    .ok_or("only local $defs refs")?;
                validate(&root["$defs"][name], v, root)?;
            }
            "anyOf" => {
                let all = want.as_array().unwrap();
                if !all.iter().any(|sub| validate(sub, v, root).is_ok()) {
                    return Err(format!("{v} matches no anyOf branch"));
                }
            }
            "pattern" => {
                if let Some(text) = v.as_str() {
                    let re = regex::Regex::new(want.as_str().unwrap()).unwrap();
                    if !re.is_match(text) {
                        return Err(format!("{text:?} doesn't match {want}"));
                    }
                }
            }
            "minimum" => {
                if let Some(n) = v.as_f64()
                    && n < want.as_f64().unwrap()
                {
                    return Err(format!("{n} < {want}"));
                }
            }
            "minLength" => {
                if let Some(text) = v.as_str()
                    && (text.chars().count() as u64) < want.as_u64().unwrap()
                {
                    return Err(format!("{text:?} is too short"));
                }
            }
            other => return Err(format!("the test validator doesn't know {other:?}")),
        }
    }
    Ok(())
}

fn is_type(v: &Value, t: &str) -> bool {
    match t {
        "null" => v.is_null(),
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64(),
        "boolean" => v.is_boolean(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        _ => false,
    }
}

#[test]
fn the_validator_checks_types_and_refs() {
    let root = json!({"$defs": {"t": {"type": "string", "pattern": "^a$"}}});
    let s = json!({"anyOf": [{"type": "null"}, {"$ref": "#/$defs/t"}]});
    assert!(validate(&s, &json!(null), &root).is_ok());
    assert!(validate(&s, &json!("a"), &root).is_ok());
    assert!(validate(&s, &json!("b"), &root).is_err());
    assert!(validate(&s, &json!(1), &root).is_err());
    assert!(validate(&json!({"oneOf": []}), &json!(1), &root).is_err());
}
