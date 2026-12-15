//! `creator-portal recheck <platform>`: whether a stopped platform answers
//! again, asked with one `accounts list` instead of a snapshot.
//!
//! A platform's stop stands until its next snapshot, which for Meta is
//! hours away. A recheck asks now. What it found stands in place of the
//! platform's last run (`views::status`) until a later run; it is no run
//! itself, so the platform's pace and its stored hours stay as they were,
//! and the next snapshot reads the counts on its turn.
//!
//! It asks only a platform that is stopped, and one program at most once in
//! [`AGAIN_AFTER`], whatever came of the last time: one app may read several
//! platforms, and asking often during a block may make it last.

use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use pk_cli_core::CliError;
use serde::Serialize;

use crate::alert;
use crate::config::{Config, PlatformCfg};
use crate::platforms::{Cli, Problem};
use crate::profile;
use crate::runner::{self, PlatformLock};
use crate::snapshot;
use crate::store::{now, stamp, Store};
use crate::views;

/// How long after one recheck the same program is left alone.
pub const AGAIN_AFTER: SignedDuration = SignedDuration::from_mins(5);

/// The command that rechecks `platform`.
pub fn command(platform: &str) -> String {
    format!("creator-portal recheck {platform}")
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Recheck {
    pub platform: String,
    /// `ok` (it answered, and its stop is cleared), `not_stopped` (nothing
    /// to clear, so it was not asked), `waiting` (rechecked too recently,
    /// not asked), `busy`, or the state it is stopped in.
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Whether the platform's tool was called.
    pub asked: bool,
    /// The platforms whose stop this cleared: this one, and those a
    /// snapshot left unasked only because this one's app was blocked.
    pub cleared: Vec<String>,
    /// When `waiting`: the earliest time it may be asked again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_at: Option<String>,
}

impl Recheck {
    fn unasked(platform: &str, state: &str, detail: String) -> Self {
        Recheck {
            platform: platform.into(),
            state: state.into(),
            detail: Some(detail),
            asked: false,
            cleared: Vec::new(),
            next_at: None,
        }
    }

    /// 0 when the platform reads, 1 when it was not asked and may be later,
    /// 2 for a profile to put right, 3 for a sign-in to renew, else 5.
    pub fn exit_code(&self) -> i32 {
        match self.state.as_str() {
            "ok" | "not_stopped" => 0,
            "waiting" | "busy" => 1,
            "profile" | "account" => 2,
            "signin" => 3,
            _ => 5,
        }
    }
}

pub fn run(cfg: &Config, store: &Store, platform: &str) -> Result<Recheck, CliError> {
    let own = match platform {
        "website" => Some("creator-portal website read"),
        "affiliate" => Some("creator-portal affiliate read"),
        _ => None,
    };
    if let Some(own) = own {
        return Err(
            CliError::Usage(format!("{platform} is not a platform; it has its own read"))
                .with_remedy(format!("`{own}`")),
        );
    }
    let p = cfg.platform(platform)?;
    let Some(_lock) = PlatformLock::acquire(&store.dir, &p.name, snapshot::LOCK_WAIT_AT_SCREEN)?
    else {
        let why = "another of the portal's calls on this platform is running";
        return Ok(Recheck::unasked(&p.name, "busy", why.into()));
    };
    // The runs first: one recorded after this look outranks what is decided
    // on it, as a snapshot still at work on another platform may record.
    let mut runs = BTreeMap::new();
    for q in cfg.platforms() {
        runs.insert(q.name.clone(), store.last_run(&q.name)?);
    }
    let seen = |name: &str| runs.get(name).copied().unwrap_or(0);
    let before = views::status(cfg, store)?;
    let stopped = |name: &str| {
        before
            .iter()
            .any(|s| s.platform == name && alert::stopped(&s.state))
    };
    if !stopped(&p.name) {
        let why = "it is not stopped, so it was not asked";
        return Ok(Recheck::unasked(&p.name, "not_stopped", why.into()));
    }
    let t = Timestamp::now();
    if let Some(last) = store.begin_recheck(&p.name, &p.program, t, AGAIN_AFTER)? {
        let next = stamp(last + AGAIN_AFTER);
        let why = format!(
            "{} was last rechecked at {}; ask again from {next}",
            p.program,
            stamp(last)
        );
        return Ok(Recheck {
            next_at: Some(next),
            ..Recheck::unasked(&p.name, "waiting", why)
        });
    }

    // Read before the call: the build that answers is the one accepted.
    let build = runner::resolve(&p.program).map(|path| {
        let allowed = snapshot::approved_as(&path.display().to_string(), &p);
        (allowed, runner::build(&path))
    });
    if let Err(problem) = ask(&p, store) {
        store.finish_recheck(
            &p.name,
            &p.program,
            seen(&p.name),
            problem.state,
            Some(&problem.detail),
        )?;
        return Ok(Recheck {
            platform: p.name,
            state: problem.state.into(),
            detail: Some(problem.detail),
            asked: true,
            cleared: Vec::new(),
            next_at: None,
        });
    }
    // As an interactive snapshot that read the platform does.
    if let Some((allowed, build)) = build {
        store.accept_build(&p.name, &allowed, &build)?;
    }
    store.clear_hold(&p.name)?;
    let at = now();
    let mut cleared = vec![p.name.clone()];
    // Left unasked only because this platform's app was blocked.
    let unasked = snapshot::not_asked(&p.name);
    for s in &before {
        if s.program == p.program
            && s.state == "blocked"
            && s.detail.as_deref() == Some(unasked.as_str())
        {
            cleared.push(s.platform.clone());
        }
    }
    let detail = format!(
        "{} answered a recheck at {at}; the next snapshot on its turn reads the counts",
        alert::display_name(&p.name)
    );
    for name in &cleared {
        store.finish_recheck(name, &p.program, seen(name), "ok", Some(&detail))?;
    }
    Ok(Recheck {
        platform: p.name,
        state: "ok".into(),
        detail: Some(detail),
        asked: true,
        cleared,
        next_at: None,
    })
}

/// One `accounts list`, which must name the platform's account: the stored
/// one, when a profile is set and an account is stored.
fn ask(p: &PlatformCfg, store: &Store) -> Result<(), Problem> {
    let cli = Cli::probe(p)?;
    let name = &p.name;
    let Some(accounts) = cli.accounts_if_listed()? else {
        return Err(Problem::new(
            "failed",
            format!("{} has no accounts list to recheck with; `creator-portal snapshot --platform {name} --again` reads it", p.program),
        ));
    };
    if accounts.is_empty() {
        return Err(Problem::new(
            "failed",
            format!("{} accounts list: it named no {name} account", p.program),
        ));
    }
    let known = store
        .account_ids(name)
        .map_err(|e| Problem::new("failed", e.to_string()))?;
    if known.is_empty() {
        return Ok(());
    }
    profile::same_account(p, store, &accounts, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::RunRecord;
    use std::path::{Path, PathBuf};

    /// A tool for `--platform <name>` that logs its calls, and whose
    /// `accounts list` prints the file `answer`, or fails with it.
    fn tool(dir: &Path) -> PathBuf {
        let p = dir.join("meta");
        std::fs::write(
            &p,
            r#"#!/bin/sh
case "$1 $2" in
  "info --json") echo '{"schema":"cli-info/v1","name":"x","version":"1.0.0","profiles":["social/v1"]}'; exit 0 ;;
esac
d=$(dirname "$0")
echo "$*" >> "$d/calls"
cat "$d/answer"
exit $(cat "$d/code")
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

    fn answers(dir: &Path, code: i32, body: &str) {
        std::fs::write(dir.join("answer"), body).unwrap();
        std::fs::write(dir.join("code"), code.to_string()).unwrap();
    }

    fn works(dir: &Path, platform: &str) {
        answers(
            dir,
            0,
            &format!(
                r#"{{"schema":"account-list/v1","items":[{{"platform":"{platform}","id":"dummy1","name":"Example Studio","followers":3,"following":null,"posts":1}}]}}"#
            ),
        );
    }

    fn fails(dir: &Path, code: i32, message: &str) {
        answers(
            dir,
            code,
            &format!(r#"{{"error":{{"code":"x","message":"{message}"}}}}"#),
        );
    }

    fn calls(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    fn config(dir: &Path) -> Config {
        let program = tool(dir).display().to_string();
        let platforms = ["instagram", "facebook", "threads"]
            .map(|name| PlatformCfg {
                name: name.into(),
                program: program.clone(),
                prefix: vec![],
                args: vec!["--platform".into(), name.into()],
                legacy: None,
                disabled: false,
                profile: None,
            })
            .to_vec();
        Config {
            platforms: Some(platforms),
            ..Config::default()
        }
    }

    fn ran(store: &Store, platform: &str, state: &str, detail: Option<&str>) {
        let t = Timestamp::now();
        store
            .record_run(&RunRecord {
                platform: platform.into(),
                hour: crate::store::hour_of(t),
                started_at: stamp(t),
                finished_at: stamp(t),
                state: state.into(),
                detail: detail.map(String::from),
                cli_version: None,
                mode: None,
                posts: None,
                scheduled: true,
            })
            .unwrap();
    }

    /// As a snapshot leaves the three platforms when the app is blocked.
    fn blocked(store: &Store) {
        ran(store, "instagram", "blocked", Some("API access blocked"));
        let unasked = snapshot::not_asked("instagram");
        ran(store, "facebook", "blocked", Some(&unasked));
        ran(store, "threads", "blocked", Some(&unasked));
    }

    fn stopped(cfg: &Config, store: &Store) -> Vec<String> {
        views::status(cfg, store)
            .unwrap()
            .into_iter()
            .filter(|s| alert::stopped(&s.state))
            .map(|s| s.platform)
            .collect()
    }

    /// As though the last recheck were `AGAIN_AFTER` ago.
    fn later(store: &Store) {
        store
            .conn
            .execute("UPDATE rechecks SET tried_at = '2001-01-01T00:00:00Z'", [])
            .unwrap();
    }

    #[test]
    fn one_accounts_list_clears_the_stop_and_those_that_only_followed_it() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(&d.path().join("data")).unwrap();
        let cfg = config(d.path());
        blocked(&store);
        let hour = store.last_call_hour("instagram").unwrap();
        let remedies: Vec<_> = crate::health::check(&cfg, &store)
            .stops
            .into_iter()
            .map(|s| s.remedy.unwrap())
            .collect();
        // The two that were not asked name the one that was.
        assert_eq!(remedies, vec!["creator-portal recheck instagram"; 3]);

        works(d.path(), "instagram");
        let r = run(&cfg, &store, "instagram").unwrap();
        assert_eq!((r.state.as_str(), r.asked, r.exit_code()), ("ok", true, 0));
        assert_eq!(r.cleared, ["instagram", "facebook", "threads"]);
        assert_eq!(
            calls(d.path()),
            ["accounts list --json --platform instagram"]
        );
        assert!(stopped(&cfg, &store).is_empty());
        assert!(crate::health::check(&cfg, &store).stops.is_empty());
        // No run of its own: the pace and this hour's read are as they were.
        assert_eq!(store.last_call_hour("instagram").unwrap(), hour);
        assert!(!store.hour_done("instagram", &hour.unwrap()).unwrap());

        // Nothing is stopped now, so nothing is asked.
        let r = run(&cfg, &store, "instagram").unwrap();
        assert_eq!((r.state.as_str(), r.asked), ("not_stopped", false));
        assert_eq!(calls(d.path()).len(), 1);

        // A later run outranks what the recheck found.
        ran(&store, "threads", "signin", Some("the token has expired"));
        assert_eq!(stopped(&cfg, &store), ["threads"]);
    }

    #[test]
    fn a_platform_that_still_refuses_stays_stopped_and_is_not_asked_again_at_once() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(&d.path().join("data")).unwrap();
        let cfg = config(d.path());
        blocked(&store);
        fails(d.path(), 3, "API access blocked.");
        let r = run(&cfg, &store, "instagram").unwrap();
        assert_eq!((r.state.as_str(), r.exit_code()), ("blocked", 5));
        assert!(r.cleared.is_empty());
        assert_eq!(stopped(&cfg, &store).len(), 3);

        // Another platform of the same program waits as well.
        works(d.path(), "facebook");
        for name in ["instagram", "facebook"] {
            let r = run(&cfg, &store, name).unwrap();
            assert_eq!((r.state.as_str(), r.asked), ("waiting", false));
            assert!(r.next_at.is_some());
            assert_eq!(r.exit_code(), 1);
        }
        assert_eq!(calls(d.path()).len(), 1);

        // Asked itself, Facebook clears only itself.
        later(&store);
        let r = run(&cfg, &store, "facebook").unwrap();
        assert_eq!(r.cleared, ["facebook"]);
        assert_eq!(stopped(&cfg, &store), ["instagram", "threads"]);

        // A sign-in to renew is told as that, with its own exit code.
        later(&store);
        fails(d.path(), 3, "the token has expired");
        let r = run(&cfg, &store, "instagram").unwrap();
        assert_eq!((r.state.as_str(), r.exit_code()), ("signin", 3));
    }

    #[test]
    fn each_state_has_the_exit_code_the_readme_gives_it() {
        for (state, code) in [
            ("ok", 0),
            ("not_stopped", 0),
            ("waiting", 1),
            ("busy", 1),
            ("profile", 2),
            ("account", 2),
            ("signin", 3),
            ("blocked", 5),
            ("missing", 5),
            ("unavailable", 5),
            ("unverified", 5),
            ("timeout", 5),
            ("failed", 5),
        ] {
            let r = Recheck::unasked("threads", state, String::new());
            assert_eq!(r.exit_code(), code, "{state}");
        }
    }

    #[test]
    fn a_run_recorded_while_a_recheck_asks_outranks_it() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(&d.path().join("data")).unwrap();
        let cfg = config(d.path());
        blocked(&store);
        let seen = store.last_run("facebook").unwrap();
        ran(&store, "facebook", "signin", Some("the token has expired"));
        store
            .finish_recheck("facebook", "meta", seen, "ok", None)
            .unwrap();
        assert!(stopped(&cfg, &store).contains(&"facebook".to_string()));
    }

    #[test]
    fn an_answer_without_the_platform_s_account_clears_nothing() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(&d.path().join("data")).unwrap();
        let cfg = config(d.path());
        blocked(&store);
        // Another platform's account, then a tool with no accounts list.
        works(d.path(), "threads");
        assert_eq!(run(&cfg, &store, "instagram").unwrap().state, "failed");
        later(&store);
        fails(d.path(), 2, "unrecognized subcommand");
        let r = run(&cfg, &store, "instagram").unwrap();
        assert_eq!(r.state, "failed");
        assert!(r.detail.unwrap().contains("snapshot --platform instagram"));
        assert_eq!(stopped(&cfg, &store).len(), 3);
    }

    #[test]
    fn a_hold_is_lifted_only_once_the_platform_answers() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(&d.path().join("data")).unwrap();
        let cfg = config(d.path());
        store.set_hold("threads", "a new build").unwrap();
        fails(d.path(), 5, "the service is down");
        assert_eq!(run(&cfg, &store, "threads").unwrap().state, "failed");
        assert!(store.hold("threads").unwrap().is_some());
        later(&store);
        works(d.path(), "threads");
        assert_eq!(run(&cfg, &store, "threads").unwrap().state, "ok");
        assert!(store.hold("threads").unwrap().is_none());
        let tool = d.path().join("meta");
        let known = store.known(
            "threads",
            &tool.display().to_string(),
            &runner::build(&tool),
        );
        assert_eq!(known.unwrap(), crate::store::Known::Same);
    }

    #[test]
    fn a_source_that_is_no_platform_names_its_own_read() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(&d.path().join("data")).unwrap();
        let e = run(&config(d.path()), &store, "website").unwrap_err();
        assert_eq!(e.exit_code(), 2);
        assert!(e.to_string().contains("creator-portal website read"));
        assert!(run(&config(d.path()), &store, "nowhere").is_err());
    }
}
