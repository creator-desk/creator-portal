//! One snapshot: every platform's accounts and posts, read through its CLI
//! and stored for the current hour.
//!
//! A scheduled run (launchd, non-interactive) never raises a dialog.
//! It does not call a platform that is held for a person. When the CLI's
//! binary changed since a person last let it run, it first asks that build
//! `auth key --no-dialog --json` (with the platform's profile), which reads
//! the tool's key with the keychain's dialogs turned off: a key read with
//! grant `always` means the build reads without asking, and the run accepts
//! it. Otherwise (a key that would need a dialog, or a tool with no such
//! command) it holds the platform, as it does when a call ran out of time
//! (most likely waiting on a dialog). A tool that refuses the profile there
//! is not held: the state is `profile`, and the next run that is due asks
//! again. An interactive run (`snapshot`, the portal's refresh button)
//! accepts the binary it finds and lifts the hold once the platform answers.
//!
//! A scheduled run that stops reading a platform, or reads one again,
//! says so once through the configured alert tool (`alert.rs`).

use std::collections::HashMap;
use std::time::Duration;

use pk_cli_core::CliError;
use serde::Serialize;
use serde_json::Value;

use crate::config::{Config, PlatformCfg};
use crate::extra::{Pace, Turn};
use crate::platforms::{Cli, Problem};
use crate::profile;
use crate::runner::{self, PlatformLock};
use crate::store::{hour_of, now, Known, RunRecord, Store};

/// How long a snapshot waits for another of the portal's calls on the same
/// platform (a reply, say) before it calls the platform busy.
const LOCK_WAIT_SCHEDULED: Duration = Duration::from_secs(120);
pub(crate) const LOCK_WAIT_AT_SCREEN: Duration = Duration::from_secs(20);

/// How long a changed build's `auth key --no-dialog` may take. It reads one
/// keychain item with dialogs off, which macOS answers in milliseconds.
const KEY_CHECK_TIMEOUT: Duration = if cfg!(test) {
    Duration::from_secs(2)
} else {
    Duration::from_secs(30)
};

/// From how many scheduled runs in a row that could not check a tool's
/// build the platform counts as stopped.
pub(crate) const UNCHECKED_RUNS: u32 = 3;

/// Whether the answer must name the build that gave it, matching the binary
/// found: on macOS, where both are known for a signed binary. A test's
/// stand-in tools are unsigned scripts.
const NEED_SIGNATURE: bool = cfg!(target_os = "macos") && !cfg!(test);

/// Why a build's key check did not let a scheduled run accept it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum KeyFault {
    /// Its key may need a dialog, or it did not say.
    Unsure(String),
    /// The check did not finish. It can raise no dialog, so this says
    /// nothing about the key: the Mac had too much to do, most likely.
    NoAnswer(String),
    /// The tool itself could not be started, which waiting does not mend.
    NoStart(String),
    /// It refused the profile, before it read any key.
    Profile(runner::Outcome),
}

impl<S: Into<String>> From<S> for KeyFault {
    fn from(why: S) -> Self {
        KeyFault::Unsure(why.into())
    }
}

/// What each build's key check said, by build and profile.
type KeyChecks = HashMap<String, Result<(), KeyFault>>;

/// What a person allows by reading a platform interactively: the binary,
/// and the profile it was given, since another may read another keychain
/// item.
pub(crate) fn approved_as(path: &str, p: &PlatformCfg) -> String {
    match &p.profile {
        Some(name) => format!("{path} --profile {name}"),
        None => path.to_string(),
    }
}

/// Whether the build at `path` reads its key with no dialog:
/// `<tool> auth key --no-dialog --json` (`auth-key/v1`), which cannot raise
/// one, with `profile` (`--profile <NAME>`, or nothing). Yes only for a key
/// read with grant `always` by this very build: its code signature `hash`, which the answer's own must equal (when
/// `need_signature`, both must be known). Otherwise why not.
fn key_reads_quietly(
    path: &std::path::Path,
    profile: &[String],
    hash: Option<&str>,
    need_signature: bool,
) -> Result<(), KeyFault> {
    let command = ["auth", "key", "--no-dialog", "--json"];
    key_reads(
        path,
        &command,
        profile,
        hash,
        need_signature,
        KEY_CHECK_TIMEOUT,
    )
}

/// How long an interactive key read waits for the keychain's answer.
const KEY_ASK_TIMEOUT: Duration = Duration::from_secs(120);

/// Interactive: the same check as `auth key --json`, which may put up the
/// keychain's dialog: whether the build at `path` read its key and may from
/// now on without asking. `args` say which key.
pub(crate) fn key_reads_for_good(
    path: &std::path::Path,
    args: &[String],
    hash: Option<&str>,
) -> Result<(), String> {
    let command = ["auth", "key", "--json"];
    key_reads(path, &command, args, hash, NEED_SIGNATURE, KEY_ASK_TIMEOUT).map_err(|f| match f {
        KeyFault::Unsure(why) | KeyFault::NoAnswer(why) | KeyFault::NoStart(why) => why,
        KeyFault::Profile(o) => o.describe(),
    })
}

fn key_reads(
    path: &std::path::Path,
    command: &[&str],
    profile: &[String],
    hash: Option<&str>,
    need_signature: bool,
    timeout: Duration,
) -> Result<(), KeyFault> {
    let mut args: Vec<String> = command.iter().map(|a| a.to_string()).collect();
    // As a person would type it: without the flag for the document.
    let asked = command[..command.len() - 1].join(" ");
    args.extend_from_slice(profile);
    match runner::run_raw(path, &args, timeout) {
        runner::Raw::Exited {
            code,
            stdout,
            stderr,
        } => {
            let doc = serde_json::from_str::<Value>(stdout.trim())
                .ok()
                .filter(|d| d["schema"] == "auth-key/v1");
            let Some(doc) = doc else {
                let o = runner::outcome(code, &stdout, &stderr);
                if o.refused_profile() {
                    return Err(KeyFault::Profile(o));
                }
                let said = stderr
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .map(|l| format!(": {}", l.trim()))
                    .unwrap_or_default();
                let code = code.map_or("on a signal".into(), |c| c.to_string());
                return Err(format!("it gave no `{asked}` answer (exit {code}{said})").into());
            };
            let ran = doc.pointer("/signing/cdhash").and_then(Value::as_str);
            match (ran, hash) {
                (Some(ran), Some(found)) if !ran.eq_ignore_ascii_case(found) => {
                    return Err(format!(
                        "the build that answered ({ran}) is not the one found ({found})"
                    )
                    .into());
                }
                (Some(_), Some(_)) => {}
                (None, _) if need_signature => {
                    return Err("its key check did not say which build answered".into());
                }
                (_, None) if need_signature => {
                    return Err("its code signature could not be read here".into());
                }
                _ => {}
            }
            let always = doc["read"] == true && doc["grant"] == "always";
            if always && code == Some(0) {
                return Ok(());
            }
            if always {
                let code = code.map_or("on a signal".into(), |c| c.to_string());
                return Err(
                    format!("its key check exited {code} though it reported a read").into(),
                );
            }
            let why: String = match doc["outcome"].as_str().unwrap_or("") {
                "needs_dialog" => "reading its key would need a dialog".into(),
                "absent" => "it has no key stored".into(),
                "read" => format!(
                    "its key read with grant {}, not always",
                    doc["grant"].as_str().unwrap_or("unknown")
                ),
                other => format!("its key check ended `{other}`"),
            };
            Err(why.into())
        }
        runner::Raw::TimedOut(d) => Err(KeyFault::NoAnswer(format!(
            "its key check gave no answer in {} s",
            d.as_secs()
        ))),
        runner::Raw::Missing(p) => Err(KeyFault::NoStart(format!("{p} is not installed"))),
        runner::Raw::CouldNotStart(e) => Err(KeyFault::NoStart(format!(
            "its key check could not start: {e}"
        ))),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PlatformResult {
    pub platform: String,
    /// `ok`, `skipped` (this hour is already stored, or a platform read
    /// every few hours that is not due, unless the run names it), `held`, `blocked` (the platform has
    /// blocked the app), `signin`, `missing`, `unavailable`, `busy`,
    /// `timeout`, `failed`, `profile` (its tool wants another `--profile`),
    /// `account` (the profile is not the account stored; nothing was kept),
    /// `unchecked` (which build its tool is could not be told, so it was not
    /// called), `unverified` (so for [`UNCHECKED_RUNS`] runs or more).
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub posts: Option<usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// A platform skipped because it is not its turn: the hour of its
    /// next read (`YYYY-MM-DDTHH:00:00Z`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_at: Option<String>,
    /// How the reads beyond the posts ended, as the alerts read it
    /// (`extra.rs`); the document has it in `warnings`.
    #[serde(skip)]
    pub extra: Option<Box<PlatformResult>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SnapshotRun {
    pub hour: String,
    pub scheduled: bool,
    pub platforms: Vec<PlatformResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
    /// The watcher's counts log, imported after the platforms are read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imported: Option<crate::import::Imported>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_error: Option<String>,
    /// A scheduled run's news, and whether `alert_command` sent it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alert: Option<crate::alert::Sent>,
    /// A scheduled run's health alert: a job overdue or down, or a stop
    /// no other alert tells, and each that ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<crate::health::Sent>,
    /// A scheduled run's daily followers card, when it was due.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub followers: Option<crate::followers::Sent>,
    /// The brand site's read, when it is set up and was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website: Option<crate::website::Read>,
    /// The Amazon Associates read, when it is set up and was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affiliate: Option<crate::affiliate::Read>,
}

/// How old a watcher's counts log may be and still stand in for the
/// portal's own read of that platform. The watcher writes once an hour.
const WATCHER_CURRENT_HOURS: i64 = 2;

pub struct Options {
    pub scheduled: bool,
    /// Read again even when this hour is already stored.
    pub again: bool,
    pub only: Vec<String>,
}

pub fn run(cfg: &Config, store: &mut Store, opts: &Options) -> Result<SnapshotRun, CliError> {
    let t = jiff::Timestamp::now();
    let hour = hour_of(t);
    let mut out = Vec::new();
    // By program, the platform whose app turned out to be blocked. One app
    // reads several platforms, and asking again during a block may make it
    // last, so the rest of this run leaves them alone.
    let mut blocked: HashMap<String, String> = HashMap::new();
    // By build, what its key check said: one build reads several platforms,
    // and once asked is enough for a run.
    let mut keys = KeyChecks::new();
    for p in cfg.platforms() {
        if !opts.only.is_empty() && !opts.only.contains(&p.name) {
            continue;
        }
        let first = blocked.get(&p.program).map(String::as_str);
        let mut r = one(cfg, store, &p, &hour, opts, first, &mut keys)?;
        // Whatever became of the platform, so the message threads do not
        // outlive the switch.
        if !cfg.phone_messages {
            r.warnings
                .extend(crate::messages::forget(&store.dir, &p.name));
        }
        if r.state == "blocked" {
            blocked.entry(p.program).or_insert(p.name);
        }
        out.push(r);
    }
    // After the platforms, so this hour's own read wins over a log line
    // from the same hour; the log fills the hours the portal missed.
    let (mut imported, mut import_error) = (None, None);
    if let Some(path) = crate::config::path(&cfg.watcher_stats) {
        match crate::import::counts_log(store, &path, &cfg.watcher_platform()) {
            Ok(r) => imported = Some(r),
            Err(e) => import_error = Some(e.to_string()),
        }
    }
    // The site's visits, beside the platforms: one request, at most hourly.
    let website = (crate::website::configured(cfg).is_some()
        && (opts.only.is_empty() || opts.only.iter().any(|p| p == "website")))
    .then(|| {
        crate::website::read(cfg, store, opts.scheduled).unwrap_or_else(|e| crate::website::Read {
            state: "failed".into(),
            problem: Some(e.to_string()),
            ..crate::website::last(&store.dir)
        })
    });
    let backup = store.daily_backup()?.map(|p| p.display().to_string());
    // The Associates figures: a minimized Chrome window per call, so at
    // most once a day (`affiliate.rs`). After the backup: a read that
    // hangs holds the run for minutes.
    // A snapshot interactively or from the page's Refresh leaves it alone
    // unless it is named: each call opens a Chrome window.
    let named = opts.only.iter().any(|p| p == "affiliate");
    let affiliate = (crate::affiliate::configured(cfg).is_some()
        && (named || (opts.scheduled && opts.only.is_empty())))
    .then(|| {
        crate::affiliate::read(cfg, store, opts.scheduled).unwrap_or_else(|e| {
            crate::affiliate::Read {
                state: "failed".into(),
                problem: Some(e.to_string()),
                ..crate::affiliate::last(&store.dir)
            }
        })
    });
    // Only unattended: an interactive run shows its results to the person who ran it.
    let (alert, followers) = if opts.scheduled {
        let local = t.to_zoned(jiff::tz::TimeZone::system());
        // Beside the platforms, whether the reads beyond the posts were
        // refused.
        let mut news: Vec<PlatformResult> = out.clone();
        news.extend(out.iter().filter_map(|r| r.extra.as_deref().cloned()));
        // The site, under the states the alerts know: a token to renew or a
        // keychain to allow needs a person, as a platform's sign-in does.
        if let Some(w) = &website {
            let state = match w.state.as_str() {
                "ok" => Some("ok"),
                "token" => Some("signin"),
                "allow" => Some("held"),
                "failed" => Some("failed"),
                _ => None,
            };
            if let Some(state) = state {
                news.push(result("website", state, w.problem.clone()));
            }
        }
        // A sign-in Amazon asks for is expected on some days and shows on
        // the card; an address that changed needs a new `amz-assoc`.
        if let Some(a) = &affiliate {
            let state = match a.state.as_str() {
                "ok" => Some("ok"),
                "endpoint" => Some("unavailable"),
                "missing" => Some("missing"),
                _ => None,
            };
            if let Some(state) = state {
                news.push(result("affiliate", state, a.problem.clone()));
            }
        }
        (
            crate::alert::after_run(cfg, store, &hour, &news),
            crate::followers::after_run(cfg, store, &local),
        )
    } else {
        (None, None)
    };
    // The background jobs and the sources' stops, told once each.
    let health = opts
        .scheduled
        .then(|| crate::health::after_run(cfg, store))
        .flatten();
    Ok(SnapshotRun {
        hour,
        scheduled: opts.scheduled,
        platforms: out,
        backup,
        imported,
        import_error,
        alert,
        health,
        followers,
        website,
        affiliate,
    })
}

/// Why a platform was left unasked when `first`, read through the same
/// program, answered that the app is blocked.
pub(crate) fn not_asked(first: &str) -> String {
    format!("not asked: in this run {first} answered that the app is blocked")
}

/// The hour `n` hours after `hour`.
pub(crate) fn later(hour: &str, n: u32) -> Option<String> {
    let t: jiff::Timestamp = hour.parse().ok()?;
    let n = jiff::SignedDuration::from_hours(i64::from(n));
    t.checked_add(n).ok().map(hour_of)
}

pub(crate) fn result(platform: &str, state: &str, detail: Option<String>) -> PlatformResult {
    PlatformResult {
        platform: platform.to_string(),
        state: state.to_string(),
        detail,
        mode: None,
        cli_version: None,
        posts: None,
        warnings: Vec::new(),
        next_at: None,
        extra: None,
    }
}

fn one(
    cfg: &Config,
    store: &mut Store,
    p: &PlatformCfg,
    hour: &str,
    opts: &Options,
    blocked: Option<&str>,
    keys: &mut KeyChecks,
) -> Result<PlatformResult, CliError> {
    let started = now();
    let record = |store: &Store, r: &PlatformResult| -> Result<(), CliError> {
        store.record_run(&RunRecord {
            platform: r.platform.clone(),
            hour: hour.to_string(),
            started_at: started.clone(),
            finished_at: now(),
            state: r.state.clone(),
            detail: r.detail.clone(),
            cli_version: r.cli_version.clone(),
            mode: r.mode.clone(),
            posts: r.posts.map(|n| n as i64),
            scheduled: opts.scheduled,
        })
    };

    // Whether this run leaves the platform alone: its hour is stored, or a
    // platform read every few hours is not due (counted from the last hour
    // its tool was called, by any run). The pace holds for every run, the
    // page's Refresh included: Meta has blocked an app after a day of
    // hourly reads. Only a run that names the platform (`--platform`)
    // reads it before its turn. Asked again once the lock is held, since
    // another run may have called it meanwhile.
    let named = opts.only.contains(&p.name);
    let not_due = |store: &Store| -> Result<Option<PlatformResult>, CliError> {
        if !opts.again && store.hour_done(&p.name, hour)? {
            let why = "this hour is already stored".to_string();
            return Ok(Some(result(&p.name, "skipped", Some(why))));
        }
        let every = cfg.every(p);
        if !named && every > 1 {
            let last = store.last_call_hour(&p.name)?;
            if let Some(next) = last.and_then(|h| later(&h, every)) {
                if next.as_str() > hour {
                    let why = format!(
                        "read every {every} hours; next at {next} (`snapshot --platform {}` reads it now)",
                        p.name
                    );
                    return Ok(Some(PlatformResult {
                        next_at: Some(next),
                        ..result(&p.name, "skipped", Some(why))
                    }));
                }
            }
        }
        Ok(None)
    };
    if let Some(r) = not_due(store)? {
        return Ok(r);
    }
    // A watcher that already reads this platform's counts every hour is
    // the source while its log is current: the portal imports it (in
    // `run`) instead of asking the platform a second time.
    if let Some(log) = crate::config::path(&cfg.watcher_stats) {
        if cfg.watcher_platform() == p.name {
            if let Some(at) = crate::import::last_at(&log) {
                let age = jiff::Timestamp::now().duration_since(at);
                if age.as_hours() < WATCHER_CURRENT_HOURS {
                    let r = PlatformResult {
                        mode: Some("watcher".into()),
                        ..result(
                            &p.name,
                            "ok",
                            Some(format!(
                                "counts come from the watcher's log, last written {at}; the portal reads {} itself once the log is {WATCHER_CURRENT_HOURS} hours old",
                                p.name
                            )),
                        )
                    };
                    record(store, &r)?;
                    return Ok(r);
                }
            }
        }
    }
    if opts.scheduled {
        if let Some(h) = store.hold(&p.name)? {
            let r = result(&p.name, "held", Some(h.reason));
            record(store, &r)?;
            return Ok(r);
        }
    }
    let Some(path) = runner::resolve(&p.program) else {
        let r = result(
            &p.name,
            "missing",
            Some(format!("{} is not installed", p.program)),
        );
        record(store, &r)?;
        return Ok(r);
    };
    let path_text = approved_as(&path.display().to_string(), p);
    let build = runner::build(&path);
    // A binary never run here counts as changed: its first keychain read
    // may ask, unless the build itself says its key reads with no dialog.
    let known = store.known(&p.name, &path_text, &build)?;
    let mut accepted_note = None;
    // Nothing is known against the tool, so no hold and no alert at first:
    // the next run asks again.
    let unsure = |store: &Store, why: &str| -> Result<PlatformResult, CliError> {
        let times = store.unchecked_runs(&p.name)? + 1;
        let state = if times < UNCHECKED_RUNS {
            "unchecked"
        } else {
            "unverified"
        };
        let detail = format!(
            "not read: whether {} is the build that ran here before could not be checked ({why}), {times} scheduled run(s) in a row; the next run tries again",
            p.program
        );
        let r = result(&p.name, state, Some(detail));
        record(store, &r)?;
        Ok(r)
    };
    if let (true, Known::Unread(why)) = (opts.scheduled, &known) {
        return unsure(store, why);
    }
    if opts.scheduled && known == Known::Changed {
        let hash = build.hash.clone().ok().flatten();
        let asked = format!("{path_text}\n{}", hash.as_deref().unwrap_or(""));
        let quiet = keys
            .entry(asked)
            .or_insert_with(|| {
                key_reads_quietly(&path, &p.profile_args(), hash.as_deref(), NEED_SIGNATURE)
            })
            .clone();
        let with = p.profile.as_ref();
        let with = with.map_or(String::new(), |n| format!(" with the profile `{n}`"));
        match quiet {
            Ok(()) => {
                store.accept_build(&p.name, &path_text, &build)?;
                accepted_note = Some(format!(
                    "a new build of {}: its key reads with no dialog (`auth key --no-dialog`: grant always), so this run accepted it",
                    p.program
                ));
            }
            // Nothing a dialog could mend, so no hold: the next run asks
            // again, with the profile set by then.
            Err(KeyFault::Profile(o)) => {
                let what = format!("{} auth key", p.program);
                let named = p.profile.as_ref();
                let problem = profile::refused(&p.name, &p.program, named, &what, &o);
                let r = result(&p.name, problem.state, Some(problem.detail));
                record(store, &r)?;
                return Ok(r);
            }
            Err(KeyFault::NoAnswer(why)) => return unsure(store, &why),
            Err(KeyFault::NoStart(why)) => {
                let r = result(&p.name, "failed", Some(format!("{}: {why}", p.program)));
                record(store, &r)?;
                return Ok(r);
            }
            Err(KeyFault::Unsure(why)) => {
                let reason = format!(
                    "{}{with} is a build that has not run here interactively yet, and {why}; its keychain may ask for permission. \
                     Run `creator-portal snapshot` or press Refresh in the portal",
                    p.program
                );
                store.set_hold(&p.name, &reason)?;
                let r = result(&p.name, "held", Some(reason));
                record(store, &r)?;
                return Ok(r);
            }
        }
    }

    if let Some(first) = blocked {
        let r = result(&p.name, "blocked", Some(not_asked(first)));
        record(store, &r)?;
        return Ok(r);
    }

    let data = store.dir.clone();
    let wait = if opts.scheduled {
        LOCK_WAIT_SCHEDULED
    } else {
        LOCK_WAIT_AT_SCREEN
    };
    let Some(_lock) = PlatformLock::acquire(&data, &p.name, wait)? else {
        let r = result(
            &p.name,
            "busy",
            Some("another of the portal's calls on this platform is running".into()),
        );
        record(store, &r)?;
        return Ok(r);
    };
    if let Some(r) = not_due(store)? {
        return Ok(r);
    }

    let read = (|| -> Result<(Cli, crate::platforms::PostsRead), Problem> {
        let cli = Cli::probe(p)?;
        let mut accounts = cli.accounts()?;
        let (posts, more, warnings) = cli.posts(cfg.post_limit())?;
        accounts.extend(more);
        profile::same_account(p, store, &accounts, &posts)?;
        Ok((cli, (posts, accounts, warnings)))
    })();

    let mut extra = None;
    let mut r = match read {
        Ok((cli, (posts, accounts, warnings))) => {
            let at = now();
            store.store_posts(&posts, hour, &at)?;
            store.store_accounts(&accounts, hour, &at)?;
            if Cli::lists_follows(p) {
                extra = Some((cli.clone(), posts.clone()));
            }
            if !opts.scheduled {
                store.accept_build(&p.name, &path_text, &build)?;
                store.clear_hold(&p.name)?;
            }
            PlatformResult {
                platform: p.name.clone(),
                state: "ok".into(),
                detail: accepted_note,
                mode: Some(cli.mode.as_str().into()),
                cli_version: cli.version.clone(),
                posts: Some(posts.len()),
                warnings,
                next_at: None,
                extra: None,
            }
        }
        Err(problem) => {
            if problem.state == "timeout" && opts.scheduled {
                store.set_hold(
                    &p.name,
                    &format!("{}; most likely a Keychain dialog is waiting. Do not retry; run the snapshot interactively to answer it", problem.detail),
                )?;
            }
            result(&p.name, problem.state, Some(problem.detail))
        }
    };
    // The account's level and the contest, and what the phone copy carries
    // only when the owner said so. Each call takes the platform's lock for
    // itself, so a reply or a refresh waits for one call at most; one that
    // fails is a warning, not the platform's failure (`extra.rs`).
    drop(_lock);
    if let Some((cli, posts)) = extra {
        match Pace::begin(&data, &p.name, hour, opts.again) {
            Turn::Later(why) => r.warnings.extend(why),
            Turn::Now(mut pace) => {
                pace.watch(profile::Watch::new(&cli));
                crate::account::read(&cli, &data, &mut pace);
                if cfg.phone_people {
                    crate::people::snapshot_read(&cli, &posts, &data, &mut pace);
                }
                if cfg.phone_messages {
                    crate::messages::read(&cli, &data, &mut pace);
                }
                let (warnings, told) = pace.finish();
                r.warnings.extend(warnings);
                r.extra = told.map(Box::new);
            }
        }
    }
    record(store, &r)?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// A stand-in CLI: answers `info` with or without social/v1, and the
    /// profile's lists from fixture text.
    fn fake_cli(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    fn platform(name: &str, program: &Path) -> PlatformCfg {
        PlatformCfg {
            name: name.into(),
            program: program.display().to_string(),
            prefix: vec![],
            args: vec![],
            legacy: None,
            disabled: false,
            profile: None,
        }
    }

    const SOCIAL: &str = r#"
case "$1 $2" in
  "info --json") echo '{"schema":"cli-info/v1","name":"x","version":"1.0.0","profiles":["social/v1"]}' ;;
  "accounts list") echo '{"schema":"account-list/v1","items":[{"platform":"youtube","id":"c1","name":"Studio","followers":3,"following":null,"posts":1}]}' ;;
  "posts list") echo '{"schema":"post-list/v1","items":[{"platform":"youtube","id":"v1","views":7,"likes":1,"comments":0,"shares":null,"saves":null}]}' ;;
  *) exit 2 ;;
esac"#;

    #[test]
    fn a_blocked_app_is_not_asked_again_in_the_same_run() {
        let d = tempfile::tempdir().unwrap();
        // Two platforms through one tool, then one through another.
        let refusing = |name: &str, message: &str| {
            fake_cli(
                d.path(),
                name,
                &format!(
                    r#"
case "$1 $2" in
  "info --json") echo '{{"schema":"cli-info/v1","name":"x","version":"1.0.0","profiles":["social/v1"]}}' ;;
  *) echo "$*" >> "$0.calls"; echo '{{"error":{{"code":"auth","message":"{message}"}}}}'; exit 3 ;;
esac"#
                ),
            )
        };
        let snapshot = |tool: &Path, data: &str| {
            let yt = fake_cli(d.path(), "yt", SOCIAL);
            let cfg = Config {
                platforms: Some(vec![
                    platform("instagram", tool),
                    platform("youtube", &yt),
                    platform("facebook", tool),
                    platform("threads", tool),
                ]),
                ..Config::default()
            };
            let mut store = Store::open(&d.path().join(data)).unwrap();
            let opts = Options {
                scheduled: false,
                again: false,
                only: vec![],
            };
            let r = run(&cfg, &mut store, &opts).unwrap();
            let calls = std::fs::read_to_string(format!("{}.calls", tool.display())).unwrap();
            (r.platforms, calls.lines().count())
        };

        for words in [
            "the Graph API answered 400 (code 200): API access blocked.",
            "the Graph API answered 400 (code 200): Cannot call API for app 900001",
        ] {
            let tool = refusing(&format!("meta{}", words.len()), words);
            let (r, calls) = snapshot(&tool, &format!("data{}", words.len()));
            let states: Vec<&str> = r.iter().map(|p| p.state.as_str()).collect();
            assert_eq!(states, ["blocked", "ok", "blocked", "blocked"]);
            assert_eq!(calls, 1, "{words}");
            assert!(r[0].detail.as_deref().unwrap().contains(words));
            assert_eq!(
                r[3].detail.as_deref(),
                Some("not asked: in this run instagram answered that the app is blocked")
            );
        }

        // Any other refusal is one platform's own: the others are asked.
        let tool = refusing("expired", "the token has expired");
        let (r, calls) = snapshot(&tool, "data-expired");
        assert_eq!((r[0].state.as_str(), calls), ("signin", 3));
    }

    #[test]
    fn a_scheduled_run_reads_a_slower_platform_only_on_its_turn() {
        let d = tempfile::tempdir().unwrap();
        let yt = fake_cli(d.path(), "yt", SOCIAL);
        let tt = fake_cli(d.path(), "tt", &SOCIAL.replace("youtube", "tiktok"));
        let mut cfg = Config {
            platforms: Some(vec![platform("youtube", &yt), platform("tiktok", &tt)]),
            ..Config::default()
        };
        cfg.set("read_every", "youtube=6").unwrap();
        let ago = |h: i64| hour_of(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(h));
        // A store whose last calls were `hours` ago, both binaries accepted.
        let store_after = |name: &str, hours: i64| {
            let mut store = Store::open(&d.path().join(name)).unwrap();
            for (p, prog) in [("youtube", &yt), ("tiktok", &tt)] {
                let path = prog.display().to_string();
                store.accept_build(p, &path, &runner::build(prog)).unwrap();
                let at = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(hours);
                store
                    .record_run(&RunRecord {
                        platform: p.into(),
                        hour: ago(hours),
                        started_at: at.to_string(),
                        finished_at: at.to_string(),
                        state: "ok".into(),
                        detail: None,
                        cli_version: None,
                        mode: None,
                        posts: Some(1),
                        scheduled: true,
                    })
                    .unwrap();
            }
            let opts = Options {
                scheduled: true,
                again: false,
                only: vec![],
            };
            let r = run(&cfg, &mut store, &opts).unwrap();
            let states: Vec<(String, String)> = r
                .platforms
                .iter()
                .map(|p| (p.state.clone(), p.detail.clone().unwrap_or_default()))
                .collect();
            (store, states)
        };

        let (store, states) = store_after("three-hours", 3);
        assert_eq!(states[0].0, "skipped");
        assert_eq!(
            states[0].1,
            format!(
                "read every 6 hours; next at {} (`snapshot --platform youtube` reads it now)",
                ago(-3)
            )
        );
        assert_eq!(states[1].0, "ok", "an hourly platform is read as before");
        // Its numbers are not stale while it waits its turn.
        let st = crate::views::status(&cfg, &store).unwrap();
        assert_eq!((st[0].state.as_str(), st[0].read_every), ("ok", 6));
        assert_eq!((st[1].state.as_str(), st[1].read_every), ("ok", 1));

        let (_, states) = store_after("six-hours", 6);
        assert_eq!((states[0].0.as_str(), states[1].0.as_str()), ("ok", "ok"));

        // A watcher's import calls no tool, so it does not count as one.
        let store = Store::open(&d.path().join("watcher")).unwrap();
        for (hours, mode) in [(6, None), (1, Some("watcher"))] {
            let at = jiff::Timestamp::now().to_string();
            store
                .record_run(&RunRecord {
                    platform: "youtube".into(),
                    hour: ago(hours),
                    started_at: at.clone(),
                    finished_at: at,
                    state: "ok".into(),
                    detail: None,
                    cli_version: None,
                    mode: mode.map(String::from),
                    posts: None,
                    scheduled: true,
                })
                .unwrap();
        }
        assert_eq!(store.last_call_hour("youtube").unwrap(), Some(ago(6)));

        // The page's Refresh (unscheduled, every platform, again) waits
        // its turn too.
        let mut store = store_after("refresh", 1).0;
        let opts = Options {
            scheduled: false,
            again: true,
            only: vec![],
        };
        let r = run(&cfg, &mut store, &opts).unwrap();
        assert_eq!(
            r.platforms[0].state, "skipped",
            "{:?}",
            r.platforms[0].detail
        );
        assert_eq!(
            r.platforms[0].next_at,
            Some(ago(-5)),
            "the page reads its turn here"
        );
        assert_eq!(
            r.platforms[1].state, "ok",
            "an hourly platform is read as before"
        );

        // A run that names the platform reads it whenever asked.
        let mut store = store_after("at-the-screen", 1).0;
        let opts = Options {
            scheduled: false,
            again: true,
            only: vec!["youtube".into()],
        };
        assert_eq!(
            run(&cfg, &mut store, &opts).unwrap().platforms[0].state,
            "ok"
        );
    }

    #[test]
    fn a_snapshot_stores_each_platform_and_skips_an_hour_already_stored() {
        let d = tempfile::tempdir().unwrap();
        let yt = fake_cli(d.path(), "yt", SOCIAL);
        let plain = fake_cli(
            d.path(),
            "plain",
            r#"echo '{"schema":"cli-info/v1","name":"y","version":"0.1.0"}'"#,
        );
        let cfg = Config {
            platforms: Some(vec![platform("youtube", &yt), platform("tiktok", &plain)]),
            ..Config::default()
        };
        let mut store = Store::open(&d.path().join("data")).unwrap();
        let opts = Options {
            scheduled: false,
            again: false,
            only: vec![],
        };
        let run1 = run(&cfg, &mut store, &opts).unwrap();
        let states: Vec<(&str, &str)> = run1
            .platforms
            .iter()
            .map(|r| (r.platform.as_str(), r.state.as_str()))
            .collect();
        assert_eq!(states, [("youtube", "ok"), ("tiktok", "unavailable")]);
        assert_eq!(run1.platforms[0].posts, Some(1));
        let run2 = run(&cfg, &mut store, &opts).unwrap();
        assert_eq!(run2.platforms[0].state, "skipped");
        let n: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM counts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn pixoo_s_level_and_contest_are_kept_and_one_that_fails_is_a_warning() {
        let d = tempfile::tempdir().unwrap();
        let pixoo = fake_cli(
            d.path(),
            "pixoo",
            r#"
case "$1 $2" in
  "info --json") echo '{"schema":"cli-info/v1","name":"pixoo","version":"1.0.0","profiles":["social/v1"]}' ;;
  "community accounts") echo '{"schema":"account-list/v1","items":[{"platform":"divoom","id":"dummy","name":"Example Studio","followers":7,"following":null,"posts":1}]}' ;;
  "community posts") echo '{"schema":"post-list/v1","items":[{"platform":"divoom","id":"900001","views":7,"likes":1,"comments":0,"shares":null,"saves":null}]}' ;;
  "community rewards") echo '{"schema":"pixoo-community-rewards/v1","level":4,"tier":"Bronze","points":55,"experience_to_next_level":20,"next_level_experience":200,"missions":[]}' ;;
  "community contest") echo '{"error":{"code":"network","message":"no answer"}}'; exit 5 ;;
  *) exit 2 ;;
esac"#,
        );
        let cfg = Config {
            platforms: Some(vec![PlatformCfg {
                prefix: vec!["community".into()],
                ..platform("divoom", &pixoo)
            }]),
            ..Config::default()
        };
        let data = d.path().join("data");
        let mut store = Store::open(&data).unwrap();
        let opts = Options {
            scheduled: false,
            again: false,
            only: vec![],
        };
        let r = run(&cfg, &mut store, &opts).unwrap();
        assert_eq!(r.platforms[0].state, "ok");
        assert!(
            r.platforms[0]
                .warnings
                .iter()
                .any(|w| w.starts_with("account contest")),
            "{:?}",
            r.platforms[0].warnings
        );
        let kept = crate::account::kept(&data, "divoom").unwrap().unwrap();
        assert_eq!(kept["rewards"]["level"], 4);
        assert!(kept.get("contest").is_none(), "never read, so absent");

        // The refusal makes the reads wait, whoever asks; the posts are read.
        let again = Options {
            again: true,
            ..opts
        };
        let r = run(&cfg, &mut store, &again).unwrap();
        assert_eq!(r.platforms[0].state, "ok");
        let w = &r.platforms[0].warnings;
        assert!(w[0].contains("after a refusal"), "{w:?}");
        let cost = crate::extra::status(&data, "divoom", &r.hour);
        assert_eq!(cost["every_hours"], 2);
        assert_eq!(cost["last_24_hours"]["calls"], 2);

        // A newer portal's copy is set aside, not written over.
        std::fs::remove_dir_all(data.join("extra")).unwrap();
        let file = data.join("account/divoom.json");
        std::fs::write(&file, r#"{"schema":"creator-portal-account/v2"}"#).unwrap();
        let r = run(&cfg, &mut store, &again).unwrap();
        assert_eq!(r.platforms[0].state, "ok");
        assert!(r.platforms[0]
            .warnings
            .iter()
            .any(|w| w.contains("set aside")));
        let aside: Vec<_> = std::fs::read_dir(data.join("account"))
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.contains("set-aside"))
            .collect();
        assert_eq!(aside.len(), 1, "{aside:?}");

        // A copy that cannot be kept is a warning; the platform's read stands.
        std::fs::remove_dir_all(data.join("extra")).unwrap();
        std::fs::remove_dir_all(data.join("account")).unwrap();
        std::fs::write(data.join("account"), "not a folder").unwrap();
        let r = run(&cfg, &mut store, &again).unwrap();
        assert_eq!(r.platforms[0].state, "ok");
        assert!(r.platforms[0]
            .warnings
            .iter()
            .any(|w| w.starts_with("account: ")));
    }

    #[test]
    fn a_refused_extra_read_is_told_once_and_the_platform_still_reads() {
        let d = tempfile::tempdir().unwrap();
        let pixoo = fake_cli(
            d.path(),
            "pixoo",
            r#"
echo "$*" >> "$0.calls"
case "$1 $2" in
  "info --json") echo '{"schema":"cli-info/v1","name":"pixoo","version":"1.0.0","profiles":["social/v1"]}' ;;
  "community accounts") echo '{"schema":"account-list/v1","items":[]}' ;;
  "community posts") echo '{"schema":"post-list/v1","items":[]}' ;;
  *) echo '{"error":{"code":"upstream","message":"answered ReturnCode 19"}}'; exit 5 ;;
esac"#,
        );
        let tool = fake_cli(
            d.path(),
            "notify",
            r#"for a; do last=$a; done
printf '%s' "$last" > "$0.text""#,
        );
        let mut cfg = Config {
            platforms: Some(vec![PlatformCfg {
                prefix: vec!["community".into()],
                ..platform("divoom", &pixoo)
            }]),
            phone_people: true,
            phone_messages: true,
            ..Config::default()
        };
        cfg.set("alert_command", &tool.display().to_string())
            .unwrap();
        let mut store = Store::open(&d.path().join("data")).unwrap();
        let hash = runner::build(&pixoo);
        store
            .accept_build("divoom", &pixoo.display().to_string(), &hash)
            .unwrap();
        crate::alert::send_now(&cfg, &store, "a test").unwrap();
        let opts = Options {
            scheduled: true,
            again: true,
            only: vec![],
        };
        let r = run(&cfg, &mut store, &opts).unwrap();
        assert_eq!(r.platforms[0].state, "ok");
        assert!(r.alert.unwrap().sent);
        let text = std::fs::read_to_string(format!("{}.text", tool.display())).unwrap();
        assert!(
            text.starts_with("Creator portal: Divoom refused some reads.\n"),
            "{text}"
        );
        assert!(!text.contains("ReturnCode"), "{text}");
        let calls = std::fs::read_to_string(format!("{}.calls", pixoo.display())).unwrap();
        assert!(calls.contains("rewards"));
        for after in ["contest", "followers", "following", "messages"] {
            assert!(!calls.contains(after), "nothing after a refusal: {calls}");
        }

        let r = run(&cfg, &mut store, &opts).unwrap();
        assert_eq!(r.platforms[0].state, "ok", "the posts are read every hour");
        assert!(r.alert.is_none(), "told once");
        let calls = std::fs::read_to_string(format!("{}.calls", pixoo.display())).unwrap();
        assert_eq!(calls.matches("rewards").count(), 1, "not asked again");
    }

    #[test]
    fn with_the_phone_s_people_on_the_snapshot_reads_follows_messages_and_only_changed_threads() {
        let d = tempfile::tempdir().unwrap();
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/people");
        let calls = d.path().join("calls");
        let pixoo = fake_cli(
            d.path(),
            "pixoo",
            &format!(
                r#"echo "$*" >> {calls}
case "$*" in
  "info --json") echo '{{"schema":"cli-info/v1","name":"pixoo","version":"1.0.0","profiles":["social/v1"]}}' ;;
  "community accounts list --json") echo '{{"schema":"account-list/v1","items":[]}}' ;;
  "community posts list --json --limit"*) echo '{{"schema":"post-list/v1","items":[{{"platform":"divoom","id":"900001","views":7,"likes":1,"comments":2,"shares":null,"saves":null}},{{"platform":"divoom","id":"900002","views":3,"likes":0,"comments":0,"shares":null,"saves":null}}]}}' ;;
  "community rewards --json") echo '{{"schema":"pixoo-community-rewards/v1","level":4,"missions":[]}}' ;;
  "community contest --json") echo '{{"schema":"pixoo-community-contest/v1","key":null,"announcements":[]}}' ;;
  "community messages --json --limit 10") echo '{{"schema":"pixoo-community-messages/v1","total":1,"truncated":false,"threads":[{{"user_id":900071,"name":"Commenter A","date":"2026-12-10T12:00:00Z","last_message":"Hello there"}}]}}' ;;
  "community followers --json") cat {fx}/followers.json ;;
  "community following --json") cat {fx}/following.json ;;
  "community comments list --json -- 900001") cat {fx}/thread-900001.json ;;
  *) exit 2 ;;
esac"#,
                calls = calls.display(),
                fx = fixtures
            ),
        );
        let cfg = Config {
            platforms: Some(vec![PlatformCfg {
                prefix: vec!["community".into()],
                ..platform("divoom", &pixoo)
            }]),
            phone_people: true,
            phone_messages: true,
            ..Config::default()
        };
        let data = d.path().join("data");
        let mut store = Store::open(&data).unwrap();
        let opts = Options {
            scheduled: false,
            again: true,
            only: vec![],
        };
        let r = run(&cfg, &mut store, &opts).unwrap();
        assert_eq!(r.platforms[0].state, "ok");
        assert!(
            r.platforms[0].warnings.is_empty(),
            "{:?}",
            r.platforms[0].warnings
        );
        let said = std::fs::read_to_string(&calls).unwrap();
        for call in [
            "community followers",
            "community following",
            "community messages",
            "-- 900001",
        ] {
            assert!(said.contains(call), "{call}: {said}");
        }
        assert!(
            !said.contains("-- 900002"),
            "a post with no comments and no thread is not read"
        );
        assert!(!said.contains("community inbox"));
        let kept = crate::messages::kept(&data, "divoom").unwrap().unwrap();
        assert_eq!(kept["threads"][0]["last_message"], "Hello there");
        assert!(!kept.to_string().contains("900071"), "no user id");

        // The same count again: the thread is not read again.
        std::fs::remove_file(&calls).unwrap();
        run(&cfg, &mut store, &opts).unwrap();
        let said = std::fs::read_to_string(&calls).unwrap();
        assert!(!said.contains("comments list"), "{said}");

        // Off (the default): none of it is read.
        std::fs::remove_file(&calls).unwrap();
        let off = Config {
            phone_people: false,
            phone_messages: false,
            ..cfg
        };
        // Held, so not read: the message threads go all the same.
        store.set_hold("divoom", "for the test").unwrap();
        let held = Options {
            scheduled: true,
            again: true,
            only: vec![],
        };
        let r = run(&off, &mut store, &held).unwrap();
        assert_ne!(r.platforms[0].state, "ok");
        assert!(
            crate::messages::kept(&data, "divoom").unwrap().is_none(),
            "the threads do not outlive the switch"
        );
        run(&off, &mut store, &opts).unwrap();
        let said = std::fs::read_to_string(&calls).unwrap();
        for call in ["followers", "following", "messages", "comments list"] {
            assert!(!said.contains(call), "{call}: {said}");
        }
        assert!(
            crate::messages::kept(&data, "divoom").unwrap().is_none(),
            "the threads do not outlive the switch"
        );
    }

    #[test]
    fn a_current_watcher_log_stands_in_for_the_platform_and_a_stale_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let calls = dir.path().join("calls");
        let cli = fake_cli(
            dir.path(),
            "pixoo",
            &format!("echo \"$@\" >> {}\n", calls.display()),
        );
        let log = dir.path().join("stats.jsonl");
        let line = |at: jiff::Timestamp| {
            format!(
                "{{\"v\":1,\"at\":\"{at}\",\"followers\":7,\"posts\":[{{\"id\":900001,\"title\":\"Example\",\"likes\":3,\"comments\":null,\"views\":40}}]}}\n"
            )
        };
        std::fs::write(&log, line(jiff::Timestamp::now())).unwrap();
        let cfg = Config {
            platforms: Some(vec![platform("divoom", &cli)]),
            watcher_stats: Some(log.display().to_string()),
            ..Default::default()
        };
        let mut store = Store::open(&dir.path().join("data")).unwrap();
        let opts = Options {
            scheduled: true,
            again: false,
            only: vec![],
        };
        let r = run(&cfg, &mut store, &opts).unwrap();
        assert_eq!(r.platforms[0].state, "ok");
        assert_eq!(r.platforms[0].mode.as_deref(), Some("watcher"));
        assert_eq!(r.imported.as_ref().map(|i| i.counts), Some(1));
        assert!(!calls.exists(), "the platform's tool was not called");

        // Three hours old: the watcher has stopped, so the portal reads the
        // platform itself (here held, since this binary never ran interactively).
        let old = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(3);
        std::fs::write(&log, line(old)).unwrap();
        let r = run(
            &cfg,
            &mut store,
            &Options {
                again: true,
                ..opts
            },
        )
        .unwrap();
        assert_eq!(r.platforms[0].state, "held");
    }

    /// A stand-in CLI that keeps each call in `<it>.calls` and answers
    /// `auth key` as `<it>.grant` says: `always`, or a key that needs a
    /// dialog.
    fn keyed_cli(dir: &Path) -> PathBuf {
        fake_cli(
            dir,
            "keyed",
            &format!(
                r#"echo "$*" >> "$0.calls"
if [ "$1 $2" = "auth key" ]; then
  if [ "$(cat "$0.grant" 2>/dev/null)" = always ]; then
    echo '{{"schema":"auth-key/v1","read":true,"source":"keychain","outcome":"read","account":"vault-key","dialog_needed":false,"grant":"always","elapsed_ms":3}}'
    exit 0
  fi
  echo '{{"schema":"auth-key/v1","read":false,"source":"none","outcome":"needs_dialog","account":"vault-key","dialog_needed":true,"elapsed_ms":2,"error":{{"code":"credential_unreadable","message":"a dialog is needed"}}}}'
  exit 3
fi
{SOCIAL}"#
            ),
        )
    }

    #[test]
    fn a_changed_build_whose_key_reads_with_no_dialog_is_accepted_unattended() {
        let d = tempfile::tempdir().unwrap();
        let cli = keyed_cli(d.path());
        let calls = |what: &str| {
            std::fs::read_to_string(format!("{}.calls", cli.display()))
                .unwrap_or_default()
                .lines()
                .filter(|l| l.starts_with(what))
                .count()
        };
        // Two platforms through one tool, as meta reads three.
        let cfg = Config {
            platforms: Some(vec![platform("youtube", &cli), platform("tiktok", &cli)]),
            ..Config::default()
        };
        let mut store = Store::open(&d.path().join("data")).unwrap();
        let opts = |scheduled| Options {
            scheduled,
            again: true,
            only: vec![],
        };

        // A key that would need a dialog: held, as a new build always was.
        let r = run(&cfg, &mut store, &opts(true)).unwrap();
        for p in &r.platforms {
            assert_eq!(p.state, "held", "{}", p.platform);
            assert!(
                p.detail
                    .as_deref()
                    .unwrap()
                    .contains("and reading its key would need a dialog"),
                "{:?}",
                p.detail
            );
        }
        assert_eq!(
            calls("auth key --no-dialog --json"),
            1,
            "once per build per run"
        );
        assert_eq!(calls("accounts"), 0, "a held platform is not read");

        // Its key reads with no dialog: accepted, and read in the same run.
        store.clear_hold("youtube").unwrap();
        store.clear_hold("tiktok").unwrap();
        std::fs::write(format!("{}.grant", cli.display()), "always").unwrap();
        let r = run(&cfg, &mut store, &opts(true)).unwrap();
        for p in &r.platforms {
            assert_eq!(p.state, "ok", "{}: {:?}", p.platform, p.detail);
            assert!(p
                .detail
                .as_deref()
                .unwrap()
                .contains("so this run accepted it"));
        }
        assert_eq!(calls("auth key --no-dialog --json"), 2);
        let path = cli.display().to_string();
        let known = store.known("tiktok", &path, &runner::build(&cli));
        assert_eq!(known.unwrap(), Known::Same);

        // The accepted build is not asked again.
        let r = run(&cfg, &mut store, &opts(true)).unwrap();
        assert!(r
            .platforms
            .iter()
            .all(|p| p.state == "ok" && p.detail.is_none()));
        assert_eq!(calls("auth key --no-dialog --json"), 2);

        // An interactive run accepts what it finds without asking.
        store
            .accept_build("youtube", "/somewhere/else", &runner::build(&cli))
            .unwrap();
        let r = run(&cfg, &mut store, &opts(false)).unwrap();
        assert_eq!(r.platforms[0].state, "ok");
        assert_eq!(calls("auth key"), 2);
    }

    #[test]
    fn a_key_check_counts_only_for_the_build_that_answered() {
        let d = tempfile::tempdir().unwrap();
        let answer = |name: &str, doc: &str, code: i32| {
            fake_cli(d.path(), name, &format!("echo '{doc}'\nexit {code}"))
        };
        let quiet = |path: &Path, hash: Option<&str>, need: bool| {
            key_reads_quietly(path, &[], hash, need).map_err(|e| match e {
                KeyFault::Unsure(why) | KeyFault::NoAnswer(why) | KeyFault::NoStart(why) => why,
                KeyFault::Profile(o) => panic!("{}", o.describe()),
            })
        };
        let always = r#"{"schema":"auth-key/v1","read":true,"outcome":"read","grant":"always","signing":{"kind":"certificate","cdhash":"aaa"}}"#;
        let same = answer("same", always, 0);
        assert_eq!(quiet(&same, Some("aaa"), true), Ok(()));
        assert_eq!(quiet(&same, Some("AAA"), true), Ok(()));
        let other = quiet(&same, Some("bbb"), false).unwrap_err();
        assert!(other.contains("is not the one found"), "{other}");
        let absent = answer(
            "absent",
            r#"{"schema":"auth-key/v1","read":false,"outcome":"absent"}"#,
            0,
        );
        assert_eq!(
            quiet(&absent, None, false).unwrap_err(),
            "it has no key stored"
        );
        let other_doc = answer("other", r#"{"schema":"auth-status/v1"}"#, 0);
        assert!(quiet(&other_doc, None, false)
            .unwrap_err()
            .starts_with("it gave no `auth key --no-dialog` answer"));
        // Where signatures are known, both sides must name the build.
        assert_eq!(
            quiet(&same, None, true).unwrap_err(),
            "its code signature could not be read here"
        );
        let unnamed = answer(
            "unnamed",
            r#"{"schema":"auth-key/v1","read":true,"outcome":"read","grant":"always"}"#,
            0,
        );
        assert_eq!(quiet(&unnamed, None, false), Ok(()));
        assert_eq!(
            quiet(&unnamed, Some("aaa"), true).unwrap_err(),
            "its key check did not say which build answered"
        );
        // A read reported by a check that then failed is not taken.
        let failed = answer("failed", always, 1);
        assert_eq!(
            quiet(&failed, Some("aaa"), true).unwrap_err(),
            "its key check exited 1 though it reported a read"
        );
    }

    #[test]
    fn a_scheduled_run_holds_a_platform_whose_binary_changed() {
        let d = tempfile::tempdir().unwrap();
        let yt = fake_cli(d.path(), "yt", SOCIAL);
        let cfg = Config {
            platforms: Some(vec![platform("youtube", &yt)]),
            ..Config::default()
        };
        let mut store = Store::open(&d.path().join("data")).unwrap();
        let first = run(
            &cfg,
            &mut store,
            &Options {
                scheduled: true,
                again: true,
                only: vec![],
            },
        )
        .unwrap();
        assert_eq!(
            first.platforms[0].state, "held",
            "a binary never run interactively is not run unattended"
        );
        store.clear_hold("youtube").unwrap();
        store
            .accept_build("youtube", "/somewhere/else/yt", &runner::build(&yt))
            .unwrap();
        let scheduled = Options {
            scheduled: true,
            again: true,
            only: vec![],
        };
        let r = run(&cfg, &mut store, &scheduled).unwrap();
        assert_eq!(r.platforms[0].state, "held");
        assert!(
            r.platforms[0]
                .detail
                .as_deref()
                .unwrap()
                .contains("it gave no `auth key --no-dialog` answer (exit 2"),
            "a tool with no key check is held as before: {:?}",
            r.platforms[0].detail
        );
        assert!(store.hold("youtube").unwrap().is_some());
        let r = run(&cfg, &mut store, &scheduled).unwrap();
        assert_eq!(
            r.platforms[0].state, "held",
            "a held platform is not called"
        );
        let at_screen = Options {
            scheduled: false,
            again: true,
            only: vec![],
        };
        assert_eq!(
            run(&cfg, &mut store, &at_screen).unwrap().platforms[0].state,
            "ok"
        );
        assert!(
            store.hold("youtube").unwrap().is_none(),
            "an interactive run lifts the hold"
        );
        assert_eq!(
            run(&cfg, &mut store, &scheduled).unwrap().platforms[0].state,
            "ok"
        );
    }

    #[test]
    fn a_signature_that_cannot_be_read_is_not_a_new_build() {
        let d = tempfile::tempdir().unwrap();
        let yt = fake_cli(d.path(), "yt", SOCIAL);
        let tool = fake_cli(d.path(), "notify", r#"echo sent >> "$0.sent""#);
        let sent = || {
            std::fs::read_to_string(format!("{}.sent", tool.display()))
                .unwrap_or_default()
                .lines()
                .count()
        };
        let slow = |on: bool| {
            let f = yt.with_extension("no-answer");
            if on {
                std::fs::write(f, "").unwrap()
            } else {
                std::fs::remove_file(f).unwrap()
            }
        };
        let mut cfg = Config {
            platforms: Some(vec![platform("youtube", &yt)]),
            ..Config::default()
        };
        cfg.set("alert_command", &tool.display().to_string())
            .unwrap();
        let mut store = Store::open(&d.path().join("data")).unwrap();
        crate::alert::send_now(&cfg, &store, "a test").unwrap();
        let mut go = |scheduled| {
            let opts = Options {
                scheduled,
                again: true,
                only: vec![],
            };
            let r = run(&cfg, &mut store, &opts).unwrap();
            assert!(store.hold("youtube").unwrap().is_none());
            let shown = crate::views::status(&cfg, &store).unwrap()[0].state.clone();
            (r.platforms[0].state.clone(), shown, sent())
        };
        let is = |state: &str, shown: &str, sent| (state.to_string(), shown.to_string(), sent);
        assert_eq!(go(false), is("ok", "ok", 1));

        // The very file a person ran: read as ever.
        slow(true);
        assert_eq!(go(true), is("ok", "ok", 1));

        // Another file, the signature unread: left alone in silence, then
        // told once as a stop, and read again once the signature is.
        std::fs::remove_file(&yt).unwrap();
        fake_cli(d.path(), "yt", SOCIAL);
        assert_eq!(go(true), is("unchecked", "ok", 1));
        assert_eq!(go(true), is("unchecked", "ok", 1));
        assert_eq!(go(true), is("unverified", "unverified", 2));
        assert_eq!(go(true), is("unverified", "unverified", 2));
        // An interactive run reads it, and keeps what was accepted.
        assert_eq!(go(false), is("ok", "ok", 2));
        assert_eq!(go(true), is("unchecked", "ok", 2), "counted afresh");
        slow(false);
        assert_eq!(go(true), is("ok", "ok", 3), "the same build after all");
        slow(true);
        assert_eq!(go(true), is("ok", "ok", 3), "and its new file is known");
    }

    #[test]
    fn a_key_check_with_no_answer_holds_nothing() {
        let d = tempfile::tempdir().unwrap();
        let yt = fake_cli(d.path(), "yt", "[ \"$1\" = auth ] && exec sleep 10\nexit 2");
        let cfg = Config {
            platforms: Some(vec![platform("youtube", &yt)]),
            ..Config::default()
        };
        let mut store = Store::open(&d.path().join("data")).unwrap();
        let opts = Options {
            scheduled: true,
            again: true,
            only: vec![],
        };
        let r = run(&cfg, &mut store, &opts).unwrap();
        assert_eq!(r.platforms[0].state, "unchecked");
        assert!(store.hold("youtube").unwrap().is_none());
        assert_eq!(store.last_call_hour("youtube").unwrap(), None);

        // One that cannot start at all has failed, and says why.
        // (No such interpreter, then one that may not be run.)
        for (by, why) in [
            ("/no/such/one", "is not installed"),
            ("/", "could not start"),
        ] {
            std::fs::write(&yt, format!("#!{by}\n")).unwrap();
            let r = run(&cfg, &mut store, &opts).unwrap();
            let detail = r.platforms[0].detail.clone().unwrap();
            assert_eq!(r.platforms[0].state, "failed", "{detail}");
            assert!(detail.contains(why), "{detail}");
            assert!(store.hold("youtube").unwrap().is_none());
        }
    }

    #[test]
    fn a_sign_in_to_renew_is_its_own_state() {
        let d = tempfile::tempdir().unwrap();
        let cli = fake_cli(
            d.path(),
            "tk",
            r#"case "$1" in info) echo '{"schema":"cli-info/v1","name":"t","version":"1","profiles":["social/v1"]}' ;;
               *) echo '{"error":{"code":"auth","message":"signed out"}}'; exit 3 ;; esac"#,
        );
        let cfg = Config {
            platforms: Some(vec![platform("tiktok", &cli)]),
            ..Config::default()
        };
        let mut store = Store::open(&d.path().join("data")).unwrap();
        store
            .accept_build("tiktok", &cli.display().to_string(), &runner::build(&cli))
            .unwrap();
        let r = run(
            &cfg,
            &mut store,
            &Options {
                scheduled: true,
                again: false,
                only: vec![],
            },
        )
        .unwrap();
        assert_eq!(r.platforms[0].state, "signin");
        assert!(
            store.hold("tiktok").unwrap().is_none(),
            "a clean exit 3 raises no dialog: no hold"
        );
    }

    #[test]
    fn with_alert_blocks_the_tool_also_gets_a_card_on_its_standard_input() {
        let d = tempfile::tempdir().unwrap();
        let yt = fake_cli(
            d.path(),
            "yt",
            &format!(
                "[ \"$1\" != info ] && {{ echo '{{\"error\":{{\"code\":\"upstream\",\"message\":\"the service answered 503\"}}}}'; exit 5; }}\n{SOCIAL}"
            ),
        );
        let tool = fake_cli(
            d.path(),
            "notify",
            r#"cat > "$0.stdin"
for a; do last=$a; done
printf '%s' "$last" > "$0.text""#,
        );
        let read = |ext: &str| {
            std::fs::read_to_string(format!("{}.{ext}", tool.display())).unwrap_or_default()
        };
        let mut cfg = Config {
            platforms: Some(vec![platform("youtube", &yt)]),
            ..Config::default()
        };
        cfg.set(
            "alert_command",
            &format!("{}, --blocks-stdin", tool.display()),
        )
        .unwrap();
        cfg.set("alert_blocks", "on").unwrap();
        let mut store = Store::open(&d.path().join("data")).unwrap();
        store
            .accept_build("youtube", &yt.display().to_string(), &runner::build(&yt))
            .unwrap();

        crate::alert::send_now(&cfg, &store, "a test").unwrap();
        let card: serde_json::Value = serde_json::from_str(&read("stdin")).unwrap();
        assert_eq!(
            card[0]["text"]["text"],
            "Creator portal: alerts reach this channel"
        );
        assert_eq!(read("text"), "a test");

        let r = run(
            &cfg,
            &mut store,
            &Options {
                scheduled: true,
                again: true,
                only: vec![],
            },
        )
        .unwrap();
        assert!(r.alert.unwrap().sent);
        let card: serde_json::Value = serde_json::from_str(&read("stdin")).unwrap();
        assert_eq!(
            card[0]["text"]["text"],
            ":warning: YouTube stopped updating"
        );
        assert!(
            read("text").starts_with("Creator portal: YouTube stopped updating.\n"),
            "the text stays the fallback"
        );
        let left: Vec<String> = std::fs::read_dir(&store.dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".alert-blocks"))
            .collect();
        assert!(left.is_empty(), "the blocks file is removed: {left:?}");
    }

    #[test]
    fn a_scheduled_run_sends_the_day_s_followers_card_after_reading() {
        let d = tempfile::tempdir().unwrap();
        let yt = fake_cli(d.path(), "yt", SOCIAL);
        let tool = fake_cli(
            d.path(),
            "notify",
            r#"cat > "$0.stdin"
for a; do last=$a; done
printf '%s' "$last" > "$0.text""#,
        );
        let read = |ext: &str| {
            std::fs::read_to_string(format!("{}.{ext}", tool.display())).unwrap_or_default()
        };
        let mut cfg = Config {
            platforms: Some(vec![platform("youtube", &yt)]),
            ..Config::default()
        };
        cfg.set("followers_command", &tool.display().to_string())
            .unwrap();
        cfg.set("followers_blocks", "on").unwrap();
        // Due from midnight, so whatever the hour the test runs at.
        cfg.set("followers_hour", "0").unwrap();
        let mut store = Store::open(&d.path().join("data")).unwrap();
        store
            .accept_build("youtube", &yt.display().to_string(), &runner::build(&yt))
            .unwrap();
        // A reading a day before this run's.
        let day_before = hour_of(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24));
        store
            .conn
            .execute(
                "INSERT INTO account_counts (platform, account_id, hour, at, followers) VALUES ('youtube', 'c1', ?1, ?1, 1)",
                rusqlite::params![day_before],
            )
            .unwrap();
        let opts = |scheduled| Options {
            scheduled,
            again: true,
            only: vec![],
        };

        let r = run(&cfg, &mut store, &opts(false)).unwrap();
        assert!(r.followers.is_none(), "an interactive run sends nothing");
        let r = run(&cfg, &mut store, &opts(true)).unwrap();
        let f = r.followers.unwrap();
        assert!(!f.sent);
        assert!(f.error.unwrap().contains("followers --send"));

        store
            .accept_build(
                "followers_command",
                &serde_json::to_string(&[tool.display().to_string()]).unwrap(),
                &runner::build(&tool),
            )
            .unwrap();
        let r = run(&cfg, &mut store, &opts(true)).unwrap();
        assert!(r.followers.unwrap().sent);
        assert!(
            read("text").starts_with("Followers today:\nYouTube: 3 (1 day +2, 7 days —; read "),
            "this run's own reading: {}",
            read("text")
        );
        let card: serde_json::Value = serde_json::from_str(&read("stdin")).unwrap();
        assert_eq!(card[0]["text"]["text"], "Followers today");
        assert!(
            run(&cfg, &mut store, &opts(true))
                .unwrap()
                .followers
                .is_none(),
            "once a day"
        );
    }

    #[test]
    fn a_scheduled_run_sends_a_stop_and_a_return_once_through_the_alert_tool() {
        let d = tempfile::tempdir().unwrap();
        // A platform that fails while `<it>.down` exists.
        let yt = fake_cli(
            d.path(),
            "yt",
            &format!(
                "[ -f \"$0.down\" ] && [ \"$1\" != info ] && {{ echo '{{\"error\":{{\"code\":\"upstream\",\"message\":\"the service answered 503\"}}}}'; exit 5; }}\n{SOCIAL}"
            ),
        );
        let down = |on: bool| {
            let f = format!("{}.down", yt.display());
            if on {
                std::fs::write(f, "").unwrap()
            } else {
                let _ = std::fs::remove_file(f);
            }
        };
        // An alert tool that keeps each message, fails while `<it>.fail`
        // exists, and hangs while `<it>.slow` does.
        let tool = fake_cli(
            d.path(),
            "notify",
            r#"[ -f "$0.slow" ] && exec sleep 10
[ -f "$0.fail" ] && { echo "not signed in" >&2; exit 4; }
for a; do last=$a; done
printf '%s %s|%s\n=====\n' "$1" "$2" "$last" >> "$0.sent""#,
        );
        let sent = || {
            std::fs::read_to_string(format!("{}.sent", tool.display()))
                .unwrap_or_default()
                .split("=====\n")
                .filter(|m| !m.is_empty())
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let flag = |name: &str, on: bool| {
            let f = format!("{}.{name}", tool.display());
            if on {
                std::fs::write(f, "").unwrap()
            } else {
                let _ = std::fs::remove_file(f);
            }
        };
        let mut cfg = Config {
            platforms: Some(vec![platform("youtube", &yt)]),
            ..Config::default()
        };
        cfg.set(
            "alert_command",
            &format!("{}, send, alerts", tool.display()),
        )
        .unwrap();
        let mut store = Store::open(&d.path().join("data")).unwrap();
        store
            .accept_build("youtube", &yt.display().to_string(), &runner::build(&yt))
            .unwrap();
        let scheduled = Options {
            scheduled: true,
            again: true,
            only: vec![],
        };
        let at_screen = Options {
            scheduled: false,
            again: true,
            only: vec![],
        };
        let sched = |store: &mut Store| run(&cfg, store, &scheduled).unwrap();

        // Never run interactively: not called, and the run says why.
        down(true);
        let r = sched(&mut store);
        assert_eq!(r.platforms[0].state, "failed");
        let a = r.alert.unwrap();
        assert!(!a.sent);
        assert!(a.error.unwrap().contains("has not run here interactively"));
        assert!(sent().is_empty());
        assert_eq!(crate::alert::status(&cfg, &store).unwrap()["ready"], false);

        // `creator-portal alert` interactively sends and allows it. The stop
        // was never told, so the next scheduled run tells it.
        crate::alert::send_now(&cfg, &store, "a test").unwrap();
        assert_eq!(sent(), ["send alerts|a test\n"]);
        assert_eq!(crate::alert::status(&cfg, &store).unwrap()["ready"], true);
        let a = sched(&mut store).alert.unwrap();
        assert!(a.sent);
        let m = &sent()[1];
        assert!(
            m.starts_with("send alerts|Creator portal: YouTube stopped updating.\n"),
            "{m}"
        );
        assert!(!m.contains("503"), "{m}");
        assert!(sched(&mut store).alert.is_none(), "told once");
        assert_eq!(
            crate::alert::status(&cfg, &store).unwrap()["told_stopped"],
            serde_json::json!({"youtube": "failed"})
        );

        // Up again: told once.
        down(false);
        assert!(sched(&mut store).alert.unwrap().sent);
        assert!(sent()[2].ends_with("|Creator portal: YouTube is updating again.\n"));
        assert!(sched(&mut store).alert.is_none());
        assert_eq!(sent().len(), 3);

        // An interactive run sends nothing and tells nothing.
        down(true);
        assert!(run(&cfg, &mut store, &at_screen).unwrap().alert.is_none());
        down(false);
        assert!(sched(&mut store).alert.is_none());
        assert_eq!(sent().len(), 3);

        // A tool that fails does not fail the run. What it could not tell is
        // news again for the next run, one call each, until it is told.
        flag("fail", true);
        down(true);
        let r = sched(&mut store);
        assert_eq!(r.platforms[0].state, "failed");
        let a = r.alert.unwrap();
        assert!(!a.sent);
        assert_eq!(a.error.as_deref(), Some("notify exited 4: not signed in"));
        let a = sched(&mut store).alert.unwrap();
        assert_eq!((a.events.len(), a.sent), (1, false));
        let last = &crate::alert::status(&cfg, &store).unwrap()["last"];
        assert_eq!(last["sent"], false, "status shows the failed attempt");
        assert_eq!(last["platforms"], serde_json::json!(["youtube"]));
        assert_eq!(last["error"], "notify exited 4: not signed in");
        flag("fail", false);
        assert!(sched(&mut store).alert.unwrap().sent);
        assert!(sched(&mut store).alert.is_none(), "told once");
        down(false);
        assert!(sched(&mut store).alert.unwrap().sent);
        assert_eq!(sent().len(), 5);

        // A run that ended after recording a stop and before telling it
        // (here, one with no alert tool) leaves it news for the next.
        down(true);
        let quiet = Config {
            alert_command: vec![],
            ..cfg.clone()
        };
        assert!(run(&quiet, &mut store, &scheduled).unwrap().alert.is_none());
        assert!(sched(&mut store).alert.unwrap().sent);
        assert!(sent()[5].contains("YouTube stopped updating"));
        down(false);
        sched(&mut store);
        assert_eq!(sent().len(), 7);

        // One that hangs is not called unattended again until it runs at
        // the screen; its news waits for then.
        flag("slow", true);
        down(true);
        let a = sched(&mut store).alert.unwrap();
        assert!(a.error.unwrap().contains("gave no answer in 2 s"));
        assert_eq!(crate::alert::status(&cfg, &store).unwrap()["ready"], false);
        flag("slow", false);
        let a = sched(&mut store).alert.unwrap();
        assert!(a.error.unwrap().contains("has not run here interactively"));
        assert_eq!(sent().len(), 7);
        crate::alert::send_now(&cfg, &store, "back").unwrap();
        assert!(sched(&mut store).alert.unwrap().sent);
        assert!(sent()[8].contains("YouTube stopped updating"));

        // The arguments are part of what was allowed: another profile may
        // read another keychain item.
        let mut other = cfg.clone();
        other
            .set(
                "alert_command",
                &format!("{}, send, elsewhere", tool.display()),
            )
            .unwrap();
        assert_eq!(
            crate::alert::status(&other, &store).unwrap()["ready"],
            false
        );
        assert_eq!(crate::alert::status(&cfg, &store).unwrap()["ready"], true);

        // A new channel has been told nothing: once allowed, it hears of
        // the stop still in effect.
        assert_eq!(
            crate::alert::status(&other, &store).unwrap()["told_stopped"],
            serde_json::json!({})
        );
        crate::alert::send_now(&other, &store, "moved").unwrap();
        assert!(
            run(&other, &mut store, &scheduled)
                .unwrap()
                .alert
                .unwrap()
                .sent
        );
        let m = sent().pop().unwrap();
        assert!(m.starts_with("send elsewhere|Creator portal: "), "{m}");
        assert!(m.contains("YouTube stopped updating"), "{m}");
        assert!(run(&other, &mut store, &scheduled).unwrap().alert.is_none());
    }

    /// A tool that requires `--profile`, whose profiles `work` and `home`
    /// are two invented accounts (`tests/fixtures/profiled`).
    fn profiled(dir: &Path) -> PathBuf {
        let tool = dir.join("pixoo");
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/profiled/cli.sh"
        );
        std::os::unix::fs::symlink(script, &tool).unwrap();
        // One account each: its id, its post, its number of followers.
        for (name, n, people) in [("work", 1, "900071"), ("home", 2, "")] {
            let follower = match people {
                "" => String::new(),
                id => format!(r#"{{"user_id":{id},"name":"Follower A","followed_back":true}}"#),
            };
            let body = format!(
                r#"case "$1 $2" in
  "auth key") echo '{{"schema":"auth-key/v1","read":true,"outcome":"read","grant":"always"}}' ;;
  "community accounts") echo '{{"schema":"account-list/v1","items":[{{"platform":"divoom","id":"dummy{n}","name":"Example Studio","followers":{n},"following":null,"posts":1}}]}}' ;;
  "community posts") echo '{{"schema":"post-list/v1","items":[{{"platform":"divoom","id":"90000{n}","views":7,"likes":1,"comments":0,"shares":null,"saves":null}}]}}' ;;
  "community rewards") echo '{{"schema":"pixoo-community-rewards/v1","level":{n},"missions":[]}}' ;;
  "community contest") echo '{{"schema":"pixoo-community-contest/v1","key":null,"announcements":[]}}' ;;
  "community followers") echo '{{"schema":"pixoo-community-followers/v1","followers":[{follower}],"truncated":false}}' ;;
  "community following") echo '{{"schema":"pixoo-community-following/v1","following":[],"truncated":false}}' ;;
  "community messages") echo '{{"schema":"pixoo-community-messages/v1","total":0,"truncated":false,"threads":[]}}' ;;
  *) echo "{{\"error\":{{\"code\":\"usage\",\"message\":\"unknown command $*\"}}}}"; exit 2 ;;
esac"#
            );
            std::fs::write(dir.join(format!("tool-{name}")), body).unwrap();
        }
        tool
    }

    fn calls(dir: &Path) -> Vec<String> {
        let all = std::fs::read_to_string(dir.join("calls")).unwrap_or_default();
        let _ = std::fs::remove_file(dir.join("calls"));
        all.lines().map(String::from).collect()
    }

    fn opts(scheduled: bool) -> Options {
        Options {
            scheduled,
            again: true,
            only: vec![],
        }
    }

    #[test]
    fn a_tool_that_wants_a_profile_is_told_once_held_back_by_nothing_and_read_once_it_is_set() {
        let d = tempfile::tempdir().unwrap();
        let tool = profiled(d.path());
        let notify = fake_cli(
            d.path(),
            "notify",
            r#"for a; do last=$a; done
printf '%s\n=====\n' "$last" >> "$0.sent""#,
        );
        let sent = || {
            std::fs::read_to_string(format!("{}.sent", notify.display()))
                .unwrap_or_default()
                .matches("=====")
                .count()
        };
        let mut cfg = Config {
            platforms: Some(vec![PlatformCfg {
                prefix: vec!["community".into()],
                ..platform("divoom", &tool)
            }]),
            phone_people: true,
            phone_messages: true,
            ..Config::default()
        };
        cfg.set("alert_command", &notify.display().to_string())
            .unwrap();
        cfg.set("read_every", "divoom=6").unwrap();
        let data = d.path().join("data");
        let mut store = Store::open(&data).unwrap();
        crate::alert::send_now(&cfg, &store, "a test").unwrap();
        let every_hour = Options {
            again: false,
            ..opts(true)
        };

        // A new build that wants a profile: its key check says so. No hold,
        // since the owner's command mends it, and told once.
        for run_n in 0..3 {
            let r = run(&cfg, &mut store, &every_hour).unwrap();
            let p = &r.platforms[0];
            assert_eq!(p.state, "profile", "run {run_n}: {:?}", p.detail);
            let said = p.detail.as_deref().unwrap();
            assert!(
                said.contains("run `creator-portal config set profile.divoom <NAME>`"),
                "{said}"
            );
            assert_eq!(calls(d.path()), ["auth key --no-dialog --json"]);
            assert!(store.hold("divoom").unwrap().is_none());
        }
        assert_eq!(sent(), 2, "the test, then one alert for three runs");

        // Run by hand: the same words, and no read beyond the refusal.
        let r = run(&cfg, &mut store, &opts(false)).unwrap();
        assert_eq!(r.platforms[0].state, "profile");
        assert_eq!(
            calls(d.path()),
            ["info --json", "community accounts list --json"]
        );
        // A build that had been let in, its profile since gone.
        cfg.set("profile.divoom", "gone").unwrap();
        let with = format!("{} --profile gone", tool.display());
        let hash = runner::build(&tool);
        store.accept_build("divoom", &with, &hash).unwrap();
        let r = run(&cfg, &mut store, &every_hour).unwrap();
        assert_eq!(r.platforms[0].state, "profile");
        assert!(r.platforms[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("refused the profile `gone`"));
        assert_eq!(sent(), 2);
        assert!(crate::extra::status(&data, "divoom", &r.hour).is_null());
        calls(d.path());

        // Set: the next scheduled run reads it, though it is read every six
        // hours, and gives the profile to every command but `info`.
        cfg.set("profile.divoom", "work").unwrap();
        let r = run(&cfg, &mut store, &every_hour).unwrap();
        assert_eq!(r.platforms[0].state, "ok", "{:?}", r.platforms[0]);
        assert!(
            r.platforms[0].warnings.is_empty(),
            "{:?}",
            r.platforms[0].warnings
        );
        assert_eq!(
            calls(d.path()),
            [
                "auth key --no-dialog --json --profile work",
                "info --json",
                "community accounts list --json --profile work",
                "community posts list --json --profile work --limit 200",
                "community rewards --json --profile work",
                "community contest --json --profile work",
                "community followers --json --profile work",
                "community following --json --profile work",
                "community messages --json --profile work --limit 10",
            ]
        );
        assert_eq!(sent(), 3, "reads again, told once");
        let cost = crate::extra::status(&data, "divoom", &r.hour);
        assert_eq!(cost["every_hours"], 1, "no refusal, so no longer wait");
        let st = crate::views::status(&cfg, &store).unwrap();
        assert_eq!(st[0].profile.as_deref(), Some("work"));
    }

    #[test]
    fn another_account_s_profile_changes_nothing_that_is_stored() {
        let d = tempfile::tempdir().unwrap();
        let tool = profiled(d.path());
        let mut cfg = Config {
            platforms: Some(vec![PlatformCfg {
                prefix: vec!["community".into()],
                ..platform("divoom", &tool)
            }]),
            phone_people: true,
            ..Config::default()
        };
        cfg.set("profile.divoom", "work").unwrap();
        let data = d.path().join("data");
        let mut store = Store::open(&data).unwrap();
        let r = run(&cfg, &mut store, &opts(false)).unwrap();
        assert_eq!(r.platforms[0].state, "ok", "{:?}", r.platforms[0]);
        // Every table of what was read, and every kept file.
        let held = |store: &Store| {
            let count = |t: &str| -> i64 {
                let q = format!("SELECT COUNT(*) FROM {t}");
                store.conn.query_row(&q, [], |r| r.get(0)).unwrap()
            };
            let files: Vec<String> = ["people", "account", "extra"]
                .iter()
                .map(|f| std::fs::read_to_string(data.join(f).join("divoom.json")).unwrap())
                .collect();
            (
                ["posts", "counts", "accounts", "account_counts"].map(count),
                files,
            )
        };
        let before = held(&store);
        assert!(before.1[0].contains("Follower A"));
        calls(d.path());

        cfg.set("profile.divoom", "home").unwrap();
        let r = run(&cfg, &mut store, &opts(false)).unwrap();
        assert_eq!(r.platforms[0].state, "account", "{:?}", r.platforms[0]);
        assert_eq!(
            calls(d.path()),
            [
                "info --json",
                "community accounts list --json --profile home",
                "community posts list --json --profile home --limit 200",
            ],
            "its people are not read"
        );
        // Nor when asked for them alone: no follower is taken for gone.
        for what in [
            crate::people::What::Followers,
            crate::people::What::Comments,
        ] {
            let r = crate::people::refresh(&cfg, &[], &data, "divoom", what);
            assert!(
                r.problems[0].contains("neither the account nor any post"),
                "{:?}",
                r.problems
            );
            assert!(calls(d.path()).iter().all(|c| !c.contains("follow")));
        }
        let inbox = crate::inbox::read(&cfg, &data, &[]);
        assert_eq!(inbox.platforms[0].state, "account");
        assert_eq!(held(&store), before);

        // The same name, signed in to the other account since it was last
        // found right: the name alone is not trusted.
        cfg.set("profile.divoom", "work").unwrap();
        let tool_of = |name: &str| d.path().join(format!("tool-{name}"));
        let right = std::fs::read(tool_of("work")).unwrap();
        std::fs::copy(tool_of("home"), tool_of("work")).unwrap();
        for what in [
            crate::people::What::Followers,
            crate::people::What::Comments,
        ] {
            let r = crate::people::refresh(&cfg, &[], &data, "divoom", what);
            assert!(
                r.problems[0].contains("neither the account nor any post"),
                "{:?}",
                r.problems
            );
        }
        let one = crate::people::read_thread(&cfg, &data, "divoom", "900001");
        assert_eq!(one.unwrap_err().state, "account");
        let inbox = crate::inbox::read(&cfg, &data, &[]);
        assert_eq!(inbox.platforms[0].state, "account");
        let r = run(&cfg, &mut store, &opts(false)).unwrap();
        assert_eq!(r.platforms[0].state, "account");
        // Signed in to it while the snapshot's later reads were going on.
        let cli = Cli::probe(&cfg.platform("divoom").unwrap()).unwrap();
        let Turn::Now(mut pace) = Pace::begin(&data, "divoom", "2099-01-01T00:00:00Z", true) else {
            panic!("its turn");
        };
        pace.watch(profile::Watch::every_call(&cli));
        crate::people::snapshot_read(&cli, &[], &data, &mut pace);
        crate::account::read(&cli, &data, &mut pace);
        let (warnings, told) = pace.finish();
        assert!(warnings[0].contains("neither the account"), "{warnings:?}");
        assert!(told.is_none(), "no refusal by Divoom, so no longer wait");
        assert!(calls(d.path())
            .iter()
            .all(|c| !c.contains("follow") && !c.contains("rewards") && !c.contains("comments")));
        let now = held(&store);
        assert_eq!((&now.0, &now.1[..2]), (&before.0, &before.1[..2]));
        std::fs::write(tool_of("work"), right).unwrap();

        // The right one again: the history goes on.
        cfg.set("profile.divoom", "work").unwrap();
        let r = run(&cfg, &mut store, &opts(false)).unwrap();
        assert_eq!(r.platforms[0].state, "ok");
    }

    /// `work` is signed in to another account while a person's refresh of the
    /// people is under way: what was not read yet stays as it was kept.
    #[test]
    fn an_account_that_changes_partway_through_a_refresh_stops_it() {
        let d = tempfile::tempdir().unwrap();
        let tool = profiled(d.path());
        let account = |n: u32| {
            format!(
                r#"next() {{ [ ! -f "$0.after-$1" ] || mv "$0.after-$1" "$0"; }}
case "$1 $2" in
  "community accounts") echo '{{"schema":"account-list/v1","items":[{{"platform":"divoom","id":"dummy{n}","name":"Example Studio","followers":1,"following":null,"posts":2}}]}}' ;;
  "community posts") echo '{{"schema":"post-list/v1","items":[{{"platform":"divoom","id":"90000{n}","views":7,"likes":1,"comments":1,"shares":null,"saves":null}},{{"platform":"divoom","id":"91000{n}","views":7,"likes":1,"comments":1,"shares":null,"saves":null}}]}}' ;;
  "community followers") echo '{{"schema":"pixoo-community-followers/v1","followers":[{{"user_id":90007{n},"name":"Follower {n}","followed_back":true}}],"truncated":false}}'; next followers ;;
  "community following") echo '{{"schema":"pixoo-community-following/v1","following":[{{"user_id":90007{n},"name":"Follower {n}","follows_back":true}}],"truncated":false}}' ;;
  "community comments") echo '{{"schema":"comment-list/v1","items":[]}}'; next comments ;;
  *) exit 5 ;;
esac"#
            )
        };
        let work = d.path().join("tool-work");
        std::fs::write(&work, account(1)).unwrap();
        let mut cfg = Config {
            platforms: Some(vec![PlatformCfg {
                prefix: vec!["community".into()],
                ..platform("divoom", &tool)
            }]),
            ..Config::default()
        };
        cfg.set("profile.divoom", "work").unwrap();
        let data = d.path().join("data");
        let mut store = Store::open(&data).unwrap();
        let r = run(&cfg, &mut store, &opts(false)).unwrap();
        assert_eq!(r.platforms[0].state, "ok", "{:?}", r.platforms[0]);
        let records = crate::views::records(&cfg, &store).unwrap();
        let posts = crate::views::posts(&store, &records).unwrap();
        let kept = || -> Value {
            let file = data.join("people").join("divoom.json");
            serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
        };
        let asked = |what: &str| calls(d.path()).iter().filter(|c| c.contains(what)).count();
        let people = |what| crate::people::refresh(&cfg, &posts, &data, "divoom", what);
        use crate::people::What;
        for what in [What::Followers, What::Comments] {
            let r = people(what);
            assert!(r.problems.is_empty(), "{:?}", r.problems);
        }
        let before = kept();
        assert_eq!(before["threads"].as_object().unwrap().len(), 2);
        calls(d.path());

        // After the followers: the list of those followed is not asked for.
        std::fs::write(d.path().join("tool-work.after-followers"), account(2)).unwrap();
        let r = people(What::Followers);
        assert_eq!((r.followers, r.following), (Some(1), None));
        assert!(r.problems[0].contains("neither the account"), "{r:?}");
        assert_eq!(asked("community following"), 0);
        assert_eq!(kept()["following"], before["following"]);

        // After the first thread: the second is not asked for.
        std::fs::write(&work, account(1)).unwrap();
        std::fs::write(d.path().join("tool-work.after-comments"), account(2)).unwrap();
        let cli = Cli::probe(&cfg.platform("divoom").unwrap()).unwrap();
        let mut r = crate::people::Refreshed {
            platform: "divoom".into(),
            ..Default::default()
        };
        let watch = profile::Watch::every_call(&cli);
        crate::people::read_every_thread(&cli, &posts, &data, watch, &mut r);
        assert_eq!(r.posts, Some((1, 2)));
        assert!(r.problems[0].contains("neither the account"), "{r:?}");
        assert_eq!(asked("community comments list"), 1);
        let (now, was) = (kept(), &before);
        let same = |id: &str| now["threads"][id] == was["threads"][id];
        assert!(same("900001") || same("910001"), "one is as it was");
    }

    #[test]
    fn an_old_tool_given_a_profile_says_to_update_it_or_clear_the_setting() {
        let d = tempfile::tempdir().unwrap();
        let yt = fake_cli(
            d.path(),
            "yt",
            &format!(
                r#"case " $* " in *" --profile "*)
  printf "error: unexpected argument '--profile' found\n\nUsage: yt\n\nFor more information, try '--help'.\n" >&2; exit 2 ;;
esac
{SOCIAL}"#
            ),
        );
        let mut cfg = Config {
            platforms: Some(vec![platform("youtube", &yt)]),
            ..Config::default()
        };
        let mut store = Store::open(&d.path().join("data")).unwrap();
        cfg.set("profile.youtube", "work").unwrap();
        for scheduled in [true, false] {
            let r = run(&cfg, &mut store, &opts(scheduled)).unwrap();
            assert_eq!(r.platforms[0].state, "profile");
            let said = r.platforms[0].detail.as_deref().unwrap();
            assert!(said.contains("takes no --profile"), "{said}");
            assert!(said.contains("config set profile.youtube \"\""), "{said}");
        }
        cfg.set("profile.youtube", "").unwrap();
        let r = run(&cfg, &mut store, &opts(false)).unwrap();
        assert_eq!(r.platforms[0].state, "ok");
    }
}
