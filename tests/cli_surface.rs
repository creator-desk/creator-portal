//! The binary from outside: help for every command, exit codes, the `--json`
//! error document, `info`, completions, settings, and a snapshot through a
//! stand-in platform CLI. Every test has its own data and config paths, so
//! none reads the owner's store, config or platform tools.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use assert_cmd::Command;
use serde_json::Value;

static N: AtomicUsize = AtomicUsize::new(0);

struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("portal-{}-", N.fetch_add(1, Ordering::SeqCst)))
            .tempdir()
            .unwrap();
        let root = dir.path().to_path_buf();
        Env { _dir: dir, root }
    }

    fn cmd(&self) -> Command {
        let mut c = Command::cargo_bin("creator-portal").unwrap();
        c.env("CREATOR_PORTAL_DATA", self.root.join("data"))
            .env("CREATOR_PORTAL_CONFIG", self.root.join("config.json"))
            .env("PATH", "/usr/bin:/bin")
            .env_remove("NO_COLOR");
        c
    }

    fn write_config(&self, v: Value) {
        std::fs::write(self.root.join("config.json"), v.to_string()).unwrap();
    }

    fn json(&self, args: &[&str]) -> (i32, Value) {
        let out = self.cmd().args(args).arg("--json").output().unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "{args:?}: stdout is not one JSON document ({e}): {}",
                String::from_utf8_lossy(&out.stdout)
            )
        });
        (out.status.code().unwrap_or(-1), v)
    }
}

fn fake_cli(dir: &Path) -> PathBuf {
    let p = dir.join("fake-yt");
    std::fs::write(
        &p,
        r#"#!/bin/sh
case "$1 $2" in
  "info --json") echo '{"schema":"cli-info/v1","name":"fake","version":"1.0.0","profiles":["social/v1"]}' ;;
  "accounts list") echo '{"schema":"account-list/v1","items":[{"platform":"youtube","id":"UCdummy","name":"Example Studio","followers":3,"following":null,"posts":1}]}' ;;
  "posts list") echo '{"schema":"post-list/v1","items":[{"platform":"youtube","id":"dummyVid001","title":"Snowy Harbour","views":7,"likes":1,"comments":0,"shares":null,"saves":null}]}' ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

const COMMANDS: &[&[&str]] = &[
    &[],
    &["serve"],
    &["snapshot"],
    &["status"],
    &["designs"],
    &["posts"],
    &["history"],
    &["reception"],
    &["calendar"],
    &["inbox"],
    &["comments"],
    &["people"],
    &["people", "refresh"],
    &["people", "forget"],
    &["playlists"],
    &["playlists", "refresh"],
    &["reply"],
    &["link"],
    &["release"],
    &["recheck"],
    &["backup"],
    &["backup", "status"],
    &["backup", "upload"],
    &["backup", "restore"],
    &["schedule"],
    &["schedule", "install"],
    &["schedule", "remove"],
    &["schedule", "status"],
    &["publish"],
    &["publish", "status"],
    &["publish", "schedule"],
    &["drive"],
    &["drive", "login"],
    &["drive", "folder"],
    &["config"],
    &["config", "show"],
    &["config", "path"],
    &["config", "set"],
    &["ledger"],
    &["ledger", "list"],
    &["ledger", "add"],
    &["ledger", "remove"],
    &["completions"],
    &["info"],
];

#[test]
fn every_command_has_help() {
    let e = Env::new();
    for c in COMMANDS {
        let out = e.cmd().args(*c).arg("--help").output().unwrap();
        assert!(
            out.status.success(),
            "{c:?} --help: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.stdout.is_empty(), "{c:?} --help printed nothing");
    }
}

#[test]
fn info_says_what_the_binary_is_and_needs_no_sign_in() {
    let e = Env::new();
    let out = e.cmd().arg("info").output().unwrap();
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema"], "cli-info/v1");
    assert_eq!(v["name"], "creator-portal");
    assert_eq!(v["auth"]["required"], false);
    assert!(v["build"]["commit"].is_string() || v["build"].is_object());
    assert!(v["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "serve"));
}

#[test]
fn completions_render() {
    let e = Env::new();
    for shell in ["bash", "zsh", "fish"] {
        let out = e.cmd().args(["completions", shell]).output().unwrap();
        assert!(out.status.success() && !out.stdout.is_empty(), "{shell}");
    }
}

#[test]
fn bad_arguments_are_usage_errors() {
    let e = Env::new();
    assert_eq!(
        e.cmd()
            .args(["calendar", "--from", "12/09/2026"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        e.cmd()
            .args(["reception", "--days", "0"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        e.cmd()
            .args(["config", "set", "colour", "blue"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        e.cmd()
            .args(["snapshot", "--platform", "myspace"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(2)
    );
    let (code, v) = e.json(&["reply", "youtube", "v", "c", "   "]);
    assert_eq!(code, 2);
    assert_eq!(v["error"]["code"], "usage");
}

#[test]
fn a_reply_that_cannot_ask_stops_before_calling_anything() {
    let e = Env::new();
    let out = e
        .cmd()
        .args(["reply", "youtube", "v", "c", "Thank you!"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(6),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn no_color_of_any_value_is_accepted() {
    let e = Env::new();
    let out = e
        .cmd()
        .env("NO_COLOR", "1")
        .args(["config", "path"])
        .output()
        .unwrap();
    assert!(out.status.success());
}

#[test]
fn settings_round_trip_and_ledgers_are_listed() {
    let e = Env::new();
    assert!(e
        .cmd()
        .args(["config", "set", "port", "9001"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(e
        .cmd()
        .args(["config", "set", "plan_dir", "~/plan"])
        .output()
        .unwrap()
        .status
        .success());
    let (code, v) = e.json(&["config", "show"]);
    assert_eq!(code, 0);
    assert_eq!(v["schema"], "creator-portal-config/v1");
    assert_eq!(
        (v["port"].as_u64(), v["plan_dir"].as_str()),
        (Some(9001), Some("~/plan"))
    );
    assert_eq!(v["platforms"].as_array().unwrap().len(), 6);
    let (code, _) = e.json(&[
        "ledger",
        "add",
        "~/ledger.json",
        "--platform",
        "divoom",
        "--id-key",
        "gallery_id",
    ]);
    assert_eq!(code, 0);
    let (_, v) = e.json(&["ledger", "list"]);
    assert_eq!(v["items"][0]["id_key"], "gallery_id");
    assert_eq!(e.json(&["ledger", "remove", "~/nope.json"]).0, 4);
}

#[test]
fn a_profile_is_set_shown_and_cleared_for_one_platform() {
    let e = Env::new();
    let set = |value: &str| e.json(&["config", "set", "profile.divoom", value]);
    let (code, v) = set("work");
    assert_eq!(code, 0);
    assert_eq!(v["profiles"], serde_json::json!({"divoom": "work"}));
    assert!(v.get("platforms").is_none(), "the built-in list stays so");

    let (_, v) = e.json(&["config", "show"]);
    assert_eq!(v["platforms"][0]["profile"], "work");
    assert!(v["platforms"][1].get("profile").is_none());
    let (_, v) = e.json(&["status"]);
    assert_eq!(v["platforms"][0]["profile"], "work");
    assert!(v["platforms"][1].get("profile").is_none());
    let out = e.cmd().arg("status").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
    assert!(text.contains("profile") && text.contains("work"), "{text}");

    let (code, v) = set("Not A Name");
    assert_eq!((code, v["error"]["code"].as_str()), (2, Some("usage")));
    let (code, v) = e.json(&["config", "set", "profile.myspace", "work"]);
    assert_eq!((code, v["error"]["code"].as_str()), (2, Some("usage")));
    assert_eq!(set("").0, 0);
    let left = std::fs::read_to_string(e.root.join("config.json")).unwrap();
    let left: Value = serde_json::from_str(&left).unwrap();
    assert_eq!(left, serde_json::json!({}), "as if never set");
}

/// A post whose title is a design's is suggested, never joined, until the
/// person links it: --dry-run lists it, a run that cannot ask exits 6, and
/// --force links it.
#[test]
fn suggested_links_are_listed_then_made_only_when_confirmed() {
    let e = Env::new();
    let cli = fake_cli(&e.root);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    e.write_config(serde_json::json!({
        "plan_dir": fixtures.display().to_string(),
        "platforms": [{"name": "youtube", "program": cli.display().to_string()}]
    }));
    assert_eq!(e.json(&["snapshot"]).0, 0);
    let (_, v) = e.json(&["posts", "--unjoined"]);
    assert_eq!(v["items"][0]["suggested"], "snowy-harbour");
    let (code, v) = e.json(&["link", "--suggested", "--dry-run"]);
    assert_eq!(code, 0);
    assert_eq!(
        v["would_link"],
        serde_json::json!([{"platform": "youtube", "post_id": "dummyVid001", "design": "snowy-harbour"}])
    );
    assert_eq!(
        (v["dry_run"].as_bool(), v["linked"].as_array().map(Vec::len)),
        (Some(true), Some(0))
    );
    assert_eq!(
        e.cmd()
            .args(["link", "--suggested", "--dry-run", "--force"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(2),
        "--dry-run and --force conflict"
    );
    let out = e.cmd().args(["link", "--suggested"]).output().unwrap();
    assert_eq!(out.status.code(), Some(6), "no terminal to ask in");
    assert_eq!(
        e.json(&["posts", "--unjoined"]).1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (code, v) = e.json(&["link", "--suggested", "--force"]);
    assert_eq!((code, v["linked"].as_array().unwrap().len()), (0, 1));
    let (_, v) = e.json(&["posts", "--unjoined"]);
    assert!(v["items"].as_array().unwrap().is_empty());
    let (_, v) = e.json(&["posts"]);
    assert_eq!(
        (
            v["items"][0]["design"].as_str(),
            v["items"][0]["joined_by"].as_str()
        ),
        (Some("snowy-harbour"), Some("suggestion"))
    );
    let out = e.cmd().args(["link", "--suggested"]).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "nothing left to link: no question to ask, so no exit 6"
    );
}

#[test]
fn a_snapshot_through_a_platform_cli_feeds_every_view() {
    let e = Env::new();
    let cli = fake_cli(&e.root);
    e.write_config(serde_json::json!({
        "platforms": [{"name": "youtube", "program": cli.display().to_string()}]
    }));
    let (code, v) = e.json(&["snapshot"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["schema"], "creator-portal-snapshot/v1");
    assert_eq!(v["platforms"][0]["state"], "ok");
    assert_eq!(
        e.json(&["snapshot"]).1["platforms"][0]["state"],
        "skipped",
        "one snapshot per hour"
    );

    let (_, v) = e.json(&["posts"]);
    let post = &v["items"][0];
    assert_eq!(
        (post["id"].as_str(), post["counts"]["views"].as_u64()),
        (Some("dummyVid001"), Some(7))
    );
    assert!(
        post["counts"]["shares"].is_null(),
        "not reported stays null"
    );
    assert!(post["as_of"].is_string(), "every count carries its age");

    let (_, v) = e.json(&["status"]);
    assert_eq!(v["platforms"][0]["state"], "ok");
    let (code, v) = e.json(&["history", "youtube", "dummyVid001"]);
    assert_eq!((code, v["points"].as_array().unwrap().len()), (0, 1));
    assert_eq!(e.json(&["history", "youtube", "nope"]).0, 4);
    let (code, v) = e.json(&["reception", "--days", "2"]);
    assert_eq!(code, 0);
    assert_eq!(
        v["followers"][0]["values"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| !x.is_null())
            .count(),
        1
    );
    assert_eq!(
        e.json(&["designs"]).1["unjoined"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        e.json(&["link", "youtube", "dummyVid001", "snowy-harbour"])
            .0,
        0
    );
    let (_, v) = e.json(&["designs"]);
    assert_eq!(v["designs"][0]["slug"], "snowy-harbour");
    assert_eq!(v["designs"][0]["posts"][0]["joined_by"], "link");
    assert_eq!(e.json(&["release", "youtube"]).1["was_held"], false);
    let (code, v) = e.json(&["recheck", "youtube"]);
    assert_eq!((code, v["state"].as_str()), (0, Some("not_stopped")));
    assert_eq!(v["asked"], false);
    assert!(e.json(&["backup"]).1["path"]
        .as_str()
        .unwrap()
        .contains("backups"));
}

#[test]
fn a_backup_is_checked_then_restored_only_when_forced() {
    let e = Env::new();
    let file = e.json(&["backup"]).1["path"].as_str().unwrap().to_string();
    let (code, doc) = e.json(&["backup", "restore", &file, "--dry-run"]);
    assert_eq!((code, &doc["restored"]), (0, &serde_json::json!(false)));
    assert_eq!(e.json(&["backup", "restore", &file]).0, 6);
    let (code, doc) = e.json(&["backup", "restore", &file, "--force"]);
    assert_eq!((code, &doc["restored"]), (0, &serde_json::json!(true)));
    assert!(doc["before"].as_str().unwrap().contains("before-restore"));
    e.cmd()
        .args(["backup", "restore", "--force"])
        .assert()
        .code(2);
    // No folder is set, so nothing is asked of Drive.
    assert_eq!(e.json(&["backup", "upload"]).0, 2);
    assert_eq!(e.json(&["backup", "restore", "--drive", "--force"]).0, 2);
    let (code, doc) = e.json(&["backup", "status"]);
    assert_eq!((code, &doc["file"]), (0, &serde_json::Value::Null));
}

#[test]
fn a_platform_without_its_cli_is_missing_and_the_others_still_load() {
    let e = Env::new();
    let cli = fake_cli(&e.root);
    e.write_config(serde_json::json!({
        "platforms": [
            {"name": "youtube", "program": cli.display().to_string()},
            {"name": "tiktok", "program": "/nonexistent/tiktok"}
        ]
    }));
    let (code, v) = e.json(&["snapshot"]);
    assert_eq!(code, 0);
    let states: Vec<&str> = v["platforms"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["ok", "missing"]);
}
