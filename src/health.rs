//! Health: whether the background jobs run, and what is stopped.
//!
//! One look at the launchd jobs the portal depends on: its own (the
//! snapshot, the phone copy's upload, the page server, each when its plist
//! is installed) and any others `health_jobs` names. A job on a schedule is
//! overdue once twice its interval has passed since it last ran (its
//! heartbeat file's change time), counted from the later of that run and
//! the Mac's last wake or start, so a Mac that slept is not a job that
//! stopped. A job kept running is down when launchd has no process for it.
//! Beside the jobs, the stops each source keeps open: the posting
//! scheduler's, the community watcher's, and the portal's own platforms,
//! website and Amazon Associates read.
//!
//! Everything here is read: one `launchctl list`, one `ps`, two `sysctl`
//! reads, a `codesign -dvvv` (5 s at most) for each alert or followers
//! command set, and a few small files. None of them can raise a dialog.
//!
//! A scheduled snapshot or upload tells the owner through `alert_command`
//! when a job turns overdue or down, or a stop appears that no other alert
//! tells (the scheduler and the watcher send their own stops, and the
//! snapshot its platforms'), once per incident, and once more when it
//! clears. A warning is no problem yet, so it is only shown. Each run checks the others, so either hourly job notices the
//! other one stopping.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::{Timestamp, Zoned};
use pk_cli_core::CliError;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{self, Config};
use crate::kept;
use crate::notice::{self, when, Notice};
use crate::runner::{self, FileLock, Raw};
use crate::store::{self, Store};

pub const SCHEMA: &str = "creator-portal-health/v1";
const TOLD_FILE: &str = "health-told.json";
const TOLD_SCHEMA: &str = "creator-portal-health-told/v1";
/// Each probe's limit: launchctl and ps answer in milliseconds.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// The least a scheduled run may last before it counts as stuck: a pass
/// that uploads a video takes minutes.
const STUCK_FLOOR_SECS: i64 = 3600;
/// The most of a source's own words a stop or an alert quotes.
const WHY_CHARS: usize = 300;

/// A job to watch.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub label: String,
    pub name: String,
    /// Minutes between runs; none for a job kept running.
    pub every_minutes: Option<u32>,
    pub heartbeat: Option<PathBuf>,
}

/// The portal's own jobs whose plists are installed, then `health_jobs`
/// (one of those with the same label replaces the portal's).
pub fn jobs(cfg: &Config, data: &Path) -> Vec<Job> {
    let agents = crate::paths::home()
        .map(|h| h.join("Library/LaunchAgents"))
        .ok();
    // Tests watch only the jobs they name, never this Mac's.
    let installed = |label: &str| {
        !cfg!(test)
            && agents
                .as_ref()
                .is_some_and(|d| d.join(format!("{label}.plist")).exists())
    };
    let logs = crate::paths::logs(data);
    let own = [
        (
            crate::schedule::SNAPSHOT.label,
            SNAPSHOT,
            Some(60),
            Some("snapshot.log"),
        ),
        (
            crate::schedule::PUBLISH.label,
            UPLOAD,
            Some(60),
            Some("publish.log"),
        ),
        (crate::schedule::SERVE_LABEL, SERVER, None, None),
    ];
    let mut out: Vec<Job> = own
        .into_iter()
        .filter(|(label, ..)| installed(label))
        .map(|(label, name, every, log)| Job {
            label: label.into(),
            name: name.into(),
            every_minutes: every,
            heartbeat: log.map(|l| logs.join(l)),
        })
        .collect();
    with_configured(&mut out, &cfg.health_jobs);
    name_by_state(cfg, &mut out);
    out
}

/// The names of the jobs whose messages say what they are for.
const SNAPSHOT: &str = "Portal snapshot";
const UPLOAD: &str = "Phone copy upload";
const SERVER: &str = "Portal server";
const SCHEDULER: &str = "Posting scheduler";
const WATCHER: &str = "Community watcher";

/// A job whose heartbeat is the scheduler's or the watcher's own state file
/// is that tool, whatever its label.
fn name_by_state(cfg: &Config, jobs: &mut [Job]) {
    for (state, name) in [
        (&cfg.scheduler_state, SCHEDULER),
        (&cfg.watcher_state, WATCHER),
    ] {
        let Some(file) = config::path(state) else {
            continue;
        };
        for j in jobs.iter_mut() {
            if j.heartbeat.as_ref() == Some(&file) {
                j.name = name.into();
            }
        }
    }
}

fn with_configured(out: &mut Vec<Job>, configured: &[config::HealthJob]) {
    for j in configured {
        let job = Job {
            label: j.label.clone(),
            name: name_of(&j.label),
            every_minutes: j.every_minutes,
            heartbeat: config::path(&j.heartbeat),
        };
        match out.iter_mut().find(|o| o.label == j.label) {
            Some(o) => {
                *o = Job {
                    name: o.name.clone(),
                    ..job
                }
            }
            None => out.push(job),
        }
    }
}

/// A label's last part: `com.example.pixoo-scheduler` is `pixoo-scheduler`.
fn name_of(label: &str) -> String {
    label.rsplit('.').next().unwrap_or(label).to_string()
}

/// What launchd and the kernel said.
#[derive(Debug, Clone, Default)]
pub struct Launchd {
    /// By label, each job launchd has loaded: its process, and the last
    /// exit status (negative: the signal that ended it).
    pub loaded: HashMap<String, (Option<u32>, Option<i64>)>,
    /// By process, seconds since it started.
    pub up: HashMap<u32, u64>,
    /// The later of the Mac's last wake and its start.
    pub awake_since: Option<Timestamp>,
    pub problems: Vec<String>,
}

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    match runner::run_raw(Path::new(program), &args, PROBE_TIMEOUT) {
        Raw::Exited {
            code: Some(0),
            stdout,
            ..
        } => Ok(stdout),
        Raw::Exited { code, stderr, .. } => Err(format!(
            "{program} exited {}: {}",
            code.map_or("on a signal".into(), |c| c.to_string()),
            stderr.trim()
        )),
        Raw::TimedOut(d) => Err(format!("{program} gave no answer in {} s", d.as_secs())),
        Raw::Missing(p) => Err(format!("{p} is not installed")),
        Raw::CouldNotStart(e) => Err(format!("{program} could not start: {e}")),
    }
}

/// Ask launchd, ps and the kernel.
pub fn probe() -> Launchd {
    let mut l = Launchd::default();
    match output("/bin/launchctl", &["list"]) {
        Ok(text) => l.loaded = parse_list(&text),
        Err(e) => l.problems.push(e),
    }
    let pids: Vec<String> = l
        .loaded
        .values()
        .filter_map(|(pid, _)| pid.map(|p| p.to_string()))
        .collect();
    if !pids.is_empty() {
        match output("/bin/ps", &["-o", "pid=,etime=", "-p", &pids.join(",")]) {
            Ok(text) => l.up = parse_ps(&text),
            // ps exits 1 when one of the processes has just ended.
            Err(e) if e.contains("exited 1") => {}
            Err(e) => l.problems.push(e),
        }
    }
    let times: Vec<Timestamp> = ["kern.waketime", "kern.boottime"]
        .iter()
        .filter_map(|k| output("/usr/sbin/sysctl", &["-n", k]).ok())
        .filter_map(|t| parse_kern_time(&t))
        .collect();
    l.awake_since = times.into_iter().max();
    l
}

/// `launchctl list`: `PID\tStatus\tLabel` rows, `-` for no process.
pub fn parse_list(text: &str) -> HashMap<String, (Option<u32>, Option<i64>)> {
    text.lines()
        .skip_while(|l| l.starts_with("PID"))
        .filter_map(|line| {
            let mut f = line.split('\t');
            let (pid, status, label) = (f.next()?, f.next()?, f.next()?);
            Some((
                label.trim().to_string(),
                (pid.trim().parse().ok(), status.trim().parse().ok()),
            ))
        })
        .collect()
}

/// `ps -o pid=,etime=`: elapsed as `[[dd-]hh:]mm:ss`.
pub fn parse_ps(text: &str) -> HashMap<u32, u64> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let pid = f.next()?.parse().ok()?;
            Some((pid, parse_etime(f.next()?)?))
        })
        .collect()
}

pub fn parse_etime(s: &str) -> Option<u64> {
    let (days, rest) = match s.split_once('-') {
        Some((d, r)) => (d.parse::<u64>().ok()?, r),
        None => (0, s),
    };
    let parts: Vec<u64> = rest
        .split(':')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let (h, m, sec) = match parts[..] {
        [m, s] => (0, m, s),
        [h, m, s] => (h, m, s),
        _ => return None,
    };
    Some(((days * 24 + h) * 60 + m) * 60 + sec)
}

/// `sysctl -n kern.waketime`: `{ sec = <seconds>, usec = <micros> } <date>`.
pub fn parse_kern_time(text: &str) -> Option<Timestamp> {
    let sec: i64 = text
        .split("sec = ")
        .nth(1)?
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    (sec > 0)
        .then(|| Timestamp::from_second(sec).ok())
        .flatten()
}

#[derive(Debug, Clone, Serialize)]
pub struct JobHealth {
    pub label: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every_minutes: Option<u32>,
    /// `ok`, `running` (a scheduled job in its run now), `overdue`, `down`
    /// (a job kept running has no process), `unloaded` (launchd has not
    /// loaded it), `exit` (its last run ended with an error), or `unknown`
    /// (no heartbeat to tell its last run by).
    pub state: String,
    /// Red: overdue, down or unloaded.
    pub bad: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub up_since: Option<String>,
    /// The last exit status launchd kept (negative: the signal).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_exit: Option<i64>,
    pub detail: String,
}

/// A stop a source keeps open until a person clears it.
#[derive(Debug, Clone, Serialize)]
pub struct Stop {
    pub key: String,
    /// `scheduler`, `watcher`, `portal`, `website` or `affiliate`.
    pub source: String,
    /// What is stopped: a platform, a scope, the read.
    pub what: String,
    pub why: String,
    /// The command that clears it, when the source names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
    /// Whose alert tells it: none when these alerts do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub told_by: Option<String>,
    /// No alert tells it: the alert command is what stopped.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub untold: bool,
    /// Not stopped yet, but will be unless a person acts: a platform whose
    /// reads near `post_limit`. Such a stop goes in `warnings`, never in
    /// `stops`.
    #[serde(skip)]
    pub warning: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Health {
    pub checked_at: String,
    /// Everything was checked, no job is red, and no stop is open.
    pub ok: bool,
    /// Something could not be checked (launchd did not answer, a state
    /// file did not read): `problems` says what.
    pub partial: bool,
    /// One line for the phone: "All jobs healthy", or what is not.
    pub line: String,
    pub jobs: Vec<JobHealth>,
    pub stops: Vec<Stop>,
    /// What will stop unless a person acts (a platform near `post_limit`).
    /// Apart from `stops`, and not counted against `ok`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Stop>,
    /// The store's copy off this computer; none when `backup_drive` is not
    /// set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<crate::offsite::Shown>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub awake_since: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

fn local_time(t: Timestamp) -> String {
    t.to_zoned(jiff::tz::TimeZone::system())
        .strftime("%b %-d %H:%M")
        .to_string()
}

fn ago(secs: i64) -> String {
    match secs {
        s if s < 90 => format!("{s} s"),
        s if s < 90 * 60 => format!("{} min", s / 60),
        s if s < 48 * 3600 => format!("{} h", s / 3600),
        s => format!("{} days", s / 86400),
    }
}

fn every_words(m: u32) -> String {
    match m {
        m if m % 60 == 0 && m >= 60 => match m / 60 {
            1 => "every hour".into(),
            h => format!("every {h} hours"),
        },
        m => format!("every {m} min"),
    }
}

fn modified(p: &Path) -> Option<Timestamp> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Timestamp::try_from(t).ok()
}

fn one(job: &Job, l: &Launchd, now: Timestamp) -> JobHealth {
    let mut h = JobHealth {
        label: job.label.clone(),
        name: job.name.clone(),
        every_minutes: job.every_minutes,
        state: "ok".into(),
        bad: false,
        last_run: None,
        up_since: None,
        last_exit: None,
        detail: String::new(),
    };
    let set = |h: &mut JobHealth, state: &str, detail: String| {
        h.state = state.into();
        h.bad = matches!(state, "overdue" | "stuck" | "down" | "unloaded");
        h.detail = detail;
    };
    let Some(&(pid, status)) = l.loaded.get(&job.label) else {
        if l.problems.iter().any(|p| p.contains("launchctl")) {
            set(&mut h, "unknown", "launchd could not be asked".into());
        } else {
            set(&mut h, "unloaded", "launchd has not loaded it".into());
        }
        return h;
    };
    h.last_exit = status;
    let started = pid
        .and_then(|p| l.up.get(&p))
        .map(|s| now - jiff::SignedDuration::from_secs(*s as i64));
    h.up_since = started.map(store::stamp);
    let exit_words = |s: i64| {
        if s < 0 {
            format!("its last run ended on signal {}", -s)
        } else {
            format!("its last run exited {s}")
        }
    };
    let Some(every) = job.every_minutes else {
        match pid {
            None => set(
                &mut h,
                "down",
                match status {
                    Some(s) if s != 0 => format!("not running; {}", exit_words(s)),
                    _ => "not running".into(),
                },
            ),
            Some(_) => {
                let since = started.map(|t| format!("running since {}", local_time(t)));
                set(&mut h, "ok", since.unwrap_or_else(|| "running".into()));
            }
        }
        return h;
    };
    let last = job.heartbeat.as_deref().and_then(modified);
    h.last_run = last.map(store::stamp);
    if pid.is_some() {
        // A run that outlasts twice its interval, and an hour, is stuck:
        // launchd starts no other while it lives.
        let limit = (i64::from(every) * 120).max(STUCK_FLOOR_SECS);
        match started {
            Some(t) if now.duration_since(t).as_secs() > limit => set(
                &mut h,
                "stuck",
                format!(
                    "running since {}, {}; it runs {}",
                    local_time(t),
                    ago(now.duration_since(t).as_secs()),
                    every_words(every)
                ),
            ),
            _ => set(&mut h, "running", "running now".into()),
        }
        return h;
    }
    let pace = every_words(every);
    if job.heartbeat.is_none() {
        let detail = format!("no heartbeat file to tell its last run by; it runs {pace}");
        set(&mut h, "unknown", detail);
        return h;
    }
    let since = match (last, l.awake_since) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let last_words = last.map_or("no run recorded".to_string(), |t| {
        format!(
            "last ran {}, {} ago",
            local_time(t),
            ago(now.duration_since(t).as_secs())
        )
    });
    match since {
        Some(s) if now.duration_since(s).as_secs() > i64::from(every) * 120 => {
            set(&mut h, "overdue", format!("{last_words}; it runs {pace}"))
        }
        None => set(
            &mut h,
            "unknown",
            format!("no heartbeat file to tell its last run by; it runs {pace}"),
        ),
        _ => match status {
            Some(s) if s != 0 => set(&mut h, "exit", format!("{last_words}; {}", exit_words(s))),
            _ => set(&mut h, "ok", format!("{last_words}; it runs {pace}")),
        },
    }
    h
}

fn clip(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= WHY_CHARS {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(WHY_CHARS).collect();
        t.push('…');
        t
    }
}

/// The scope of the scheduler's own alerts in its state file: while it
/// is stopped, the scheduler can tell nothing, so these alerts tell it.
const SCHEDULER_ALERTS_SCOPE: &str = "notify";

/// The stop of the store's copy off this computer.
const BACKUP_STOP: &str = "backup:offsite";

/// The scheduler's open stops, through its state file's reader.
fn scheduler_stops(cfg: &Config, problems: &mut Vec<String>) -> Vec<Stop> {
    let Some(path) = config::path(&cfg.scheduler_state).filter(|p| p.exists()) else {
        return vec![];
    };
    let log = match crate::sent::load(&path) {
        Ok(l) => l,
        Err(e) => {
            problems.push(e.to_string());
            return vec![];
        }
    };
    log.stopped
        .into_iter()
        .map(|(scope, why)| Stop {
            key: format!("scheduler:{scope}"),
            source: "scheduler".into(),
            told_by: (scope != SCHEDULER_ALERTS_SCOPE).then(|| "the scheduler's own alert".into()),
            untold: false,
            warning: false,
            what: scope,
            why: clip(&why),
            remedy: None,
        })
        .collect()
}

fn portal_stops(cfg: &Config, store: &Store, problems: &mut Vec<String>) -> Vec<Stop> {
    let mut out = Vec::new();
    match crate::views::status(cfg, store) {
        Ok(list) => {
            let names: Vec<String> = list.iter().map(|p| p.platform.clone()).collect();
            for p in list.into_iter().filter(|p| crate::alert::stopped(&p.state)) {
                // One left unasked because another's app was blocked is
                // cleared by rechecking that other.
                let ask = names
                    .iter()
                    .find(|n| p.detail.as_deref() == Some(&crate::snapshot::not_asked(n)))
                    .unwrap_or(&p.platform);
                let remedy = Some(crate::recheck::command(ask));
                out.push(Stop {
                    key: format!("portal:{}:{}", p.platform, p.state),
                    source: "portal".into(),
                    what: crate::alert::display_name(&p.platform),
                    why: clip(&format!(
                        "{}{}",
                        crate::alert::label(&p.state),
                        p.detail.map(|d| format!(": {d}")).unwrap_or_default()
                    )),
                    remedy,
                    told_by: Some("the snapshot's own alert".into()),
                    untold: false,
                    warning: false,
                });
            }
        }
        Err(e) => problems.push(format!("the platforms' states: {e}")),
    }
    if crate::website::configured(cfg).is_some() {
        let w = crate::website::last(&store.dir);
        if matches!(w.state.as_str(), "token" | "allow" | "failed") {
            out.push(Stop {
                key: format!("website:{}", w.state),
                source: "website".into(),
                what: "Website".into(),
                why: clip(w.problem.as_deref().unwrap_or(&w.state)),
                remedy: Some("creator-portal website read".into()),
                told_by: Some("the snapshot's own alert".into()),
                untold: false,
                warning: false,
            });
        }
    }
    if crate::affiliate::configured(cfg).is_some() {
        let a = crate::affiliate::last(&store.dir);
        let told = match a.state.as_str() {
            // A sign-in Amazon asks for is told by no other alert.
            "signin" => Some(None),
            "endpoint" | "missing" => Some(Some("the snapshot's own alert".to_string())),
            _ => None,
        };
        if let Some(told_by) = told {
            out.push(Stop {
                key: format!("affiliate:{}", a.state),
                source: "affiliate".into(),
                what: "Amazon Associates".into(),
                why: clip(a.problem.as_deref().unwrap_or(&a.state)),
                remedy: a.remedy.clone(),
                told_by,
                untold: false,
                warning: false,
            });
        }
    }
    out.extend(approval_stops(cfg, store, problems));
    match limit_stops(cfg, store) {
        Ok(w) => out.extend(w),
        Err(e) => problems.push(format!("the posts each platform last gave: {e}")),
    }
    out
}

/// A command a scheduled run calls only as allowed interactively: after an
/// upgrade changes its build, scheduled runs leave it alone, and nothing
/// else would say so. Reading it asks no keychain.
fn approval_stops(cfg: &Config, store: &Store, problems: &mut Vec<String>) -> Vec<Stop> {
    use crate::alert::Approval;
    let mut out = Vec::new();
    for (setting, cmd, key, what, allow_with) in [
        (
            "alert_command",
            &cfg.alert_command,
            crate::alert::BINARY_KEY,
            "Alerts",
            crate::alert::ALLOW_WITH,
        ),
        (
            "followers_command",
            &cfg.followers_command,
            crate::followers::KEY,
            "Followers card",
            crate::followers::ALLOW_WITH,
        ),
    ] {
        let (state, why, remedy) = match crate::alert::approval(cmd, key, store) {
            Approval::NotSet | Approval::Allowed(_) => continue,
            Approval::Unreadable(e) => {
                problems.push(format!("whether {setting} is allowed: {e}"));
                continue;
            }
            // Allowing it interactively cannot help until it is installed.
            Approval::NotInstalled(why) => ("missing", why, None),
            Approval::NotAllowed(why) => ("approval", why, Some(allow_with.to_string())),
        };
        // An alert command that may not run cannot tell its own stop.
        let untold = setting == "alert_command";
        out.push(Stop {
            key: format!("{state}:{setting}"),
            source: "portal".into(),
            what: what.into(),
            why: clip(&why),
            remedy,
            told_by: None,
            untold,
            warning: false,
        });
    }
    out
}

/// Near `post_limit` (within a tenth of it), a platform's newest posts
/// soon push its oldest out of the read, and their counts stop: a warning,
/// and at the limit a stop.
fn limit_stops(cfg: &Config, store: &Store) -> Result<Vec<Stop>, String> {
    let limit = cfg.post_limit();
    let most = config::MAX_POST_LIMIT;
    let mut out = Vec::new();
    for p in cfg.platforms() {
        let gave: Option<i64> = store
            .conn
            .query_row(
                "SELECT posts FROM runs WHERE platform = ?1 AND state = 'ok' AND posts IS NOT NULL
                 ORDER BY id DESC LIMIT 1",
                rusqlite::params![p.name],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let lim = i64::from(limit);
        let Some(n) = gave.filter(|n| n * 10 >= lim * 9) else {
            continue;
        };
        let name = crate::alert::display_name(&p.name);
        let mut why = if n >= lim {
            format!("its last read gave {n} posts, as many as post_limit allows: posts older than those {limit} are no longer read, and their counts stop")
        } else {
            format!("its last read gave {n} posts, near post_limit's {limit}: past {limit}, the oldest posts are no longer read, and their counts stop")
        };
        let remedy = (limit < most).then(|| {
            format!(
                "creator-portal config set post_limit {}",
                (limit * 2).min(most)
            )
        });
        if remedy.is_none() {
            why.push_str(&format!("; post_limit is already at its most, {most}"));
        }
        out.push(Stop {
            key: format!(
                "limit:{}:{}",
                p.name,
                if n >= lim { "reached" } else { "near" }
            ),
            source: "portal".into(),
            what: format!("{name} posts"),
            why,
            remedy,
            told_by: None,
            untold: false,
            warning: n < lim,
        });
    }
    Ok(out)
}

/// The store's copy off this computer: a stop once every upload has failed
/// for a day, and a warning until there is a first one.
fn backup_stop(b: &crate::offsite::Shown) -> Option<Stop> {
    let last = match &b.last_ok {
        Some(t) => match t.parse::<Timestamp>() {
            Ok(t) => format!("the last good copy is of {}", local_time(t)),
            Err(_) => format!("the last good copy is of {t}"),
        },
        None => "there is no copy yet".into(),
    };
    if !b.stopped && b.last_ok.is_some() {
        return None;
    }
    let why = match &b.problem {
        Some(p) => format!("{last}: {p}"),
        None => last,
    };
    Some(Stop {
        key: BACKUP_STOP.into(),
        source: "backup".into(),
        what: "Copy off this Mac".into(),
        why: clip(&why),
        remedy: Some(crate::offsite::UPLOAD.into()),
        told_by: None,
        untold: false,
        warning: !b.stopped,
    })
}

/// Check now.
pub fn check(cfg: &Config, store: &Store) -> Health {
    let jobs = jobs(cfg, &store.dir);
    // Tests never ask this Mac's launchd.
    let l = if cfg!(test) {
        Launchd::default()
    } else {
        probe()
    };
    check_with(cfg, store, &jobs, &l, Timestamp::now())
}

pub fn check_with(
    cfg: &Config,
    store: &Store,
    jobs: &[Job],
    l: &Launchd,
    now: Timestamp,
) -> Health {
    let jobs: Vec<JobHealth> = jobs.iter().map(|j| one(j, l, now)).collect();
    let mut problems = l.problems.clone();
    let mut stops = scheduler_stops(cfg, &mut problems);
    let w = crate::watcher::read(cfg);
    if let Some(why) = w.stopped {
        stops.push(Stop {
            key: "watcher".into(),
            source: "watcher".into(),
            what: "community watcher".into(),
            why: clip(&why),
            remedy: None,
            told_by: Some("the watcher's own alert".into()),
            untold: false,
            warning: false,
        });
    }
    stops.extend(portal_stops(cfg, store, &mut problems));
    let backup = crate::offsite::shown(cfg, &store.dir, now);
    stops.extend(backup.as_ref().and_then(backup_stop));
    let (warnings, stops): (Vec<Stop>, Vec<Stop>) = stops.into_iter().partition(|s| s.warning);
    let bad: Vec<String> = jobs
        .iter()
        .filter(|j| j.bad)
        .map(|j| format!("{} {}", j.name, state_words(&j.state)))
        .collect();
    // A check that could not see everything is never a clean bill.
    let partial = !problems.is_empty();
    let open: Vec<&Stop> = stops.iter().collect();
    let warned: Vec<&Stop> = warnings.iter().collect();
    let mut parts = Vec::new();
    if !bad.is_empty() {
        parts.push(bad.join(", "));
    }
    if !open.is_empty() {
        parts.push(stops_words(&open));
    }
    if !warned.is_empty() {
        parts.push(warning_words(&warned));
    }
    let mut line = match (parts.is_empty(), bad.is_empty()) {
        (true, _) if partial => "Could not check everything".to_string(),
        (true, _) => "All jobs healthy".to_string(),
        (false, true) if !partial => format!("All jobs running; {}", parts.join("; ")),
        (false, _) => parts.join("; "),
    };
    if partial && !parts.is_empty() {
        line.push_str("; could not check everything");
    }
    Health {
        checked_at: store::stamp(now),
        ok: !partial && bad.is_empty() && stops.is_empty(),
        partial,
        line,
        jobs,
        stops,
        warnings,
        backup,
        awake_since: l.awake_since.map(store::stamp),
        problems,
    }
}

fn source_words(source: &str) -> &str {
    match source {
        "scheduler" => "posting scheduler",
        "watcher" => "community watcher",
        "portal" => "portal snapshot",
        "website" => "website read",
        "affiliate" => "affiliate read",
        "backup" => "store backup",
        s => s,
    }
}

fn state_words(state: &str) -> &str {
    match state {
        "overdue" => "overdue",
        "stuck" => "stuck",
        "down" => "not running",
        "unloaded" => "not loaded",
        s => s,
    }
}

fn stops_words(stops: &[&Stop]) -> String {
    match stops {
        [one] => format!("1 open stop ({})", one.what),
        _ => format!("{} open stops", stops.len()),
    }
}

fn warning_words(warned: &[&Stop]) -> String {
    match warned {
        [one] => format!("1 warning ({})", one.what),
        _ => format!("{} warnings", warned.len()),
    }
}

/// What the alerts last told, by incident.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Told {
    #[serde(default)]
    command: Vec<String>,
    #[serde(default)]
    told: BTreeMap<String, String>,
}

/// One incident in an alert.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    pub key: String,
    /// What is wrong or over, in a line.
    pub text: String,
    /// It was told before and has ended.
    pub cleared: bool,
    #[serde(skip)]
    pub notice: Notice,
}

#[derive(Debug, Clone, Serialize)]
pub struct Sent {
    pub events: Vec<Event>,
    pub sent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The incidents these alerts tell, by key and in words: each red job, and
/// each stop no other alert tells. Not the warnings: nothing is wrong yet.
pub fn incidents(h: &Health, now: &Zoned) -> BTreeMap<String, Notice> {
    let jobs = h
        .jobs
        .iter()
        .filter(|j| j.bad)
        .map(|j| (format!("job:{}", j.label), job_words(j, now)));
    let stops = h
        .stops
        .iter()
        .filter(|s| s.told_by.is_none() && !s.untold)
        .map(|s| (s.key.clone(), stop_words(s)));
    jobs.chain(stops).collect()
}

/// What stands still while a job does not run.
fn job_effect(name: &str) -> &'static str {
    match name {
        SNAPSHOT => "No platform is being read, so the numbers in the portal stand still.",
        UPLOAD => "The portal on your phone stays as it was last uploaded.",
        SERVER => "The portal does not open on the Mac.",
        SCHEDULER => "Scheduled posts may not go out.",
        WATCHER => "New comments and followers may go unanswered.",
        _ => "What it does is not being done.",
    }
}

fn job_words(j: &JobHealth, now: &Zoned) -> Notice {
    let time = |t: &Option<String>| {
        t.as_deref()
            .and_then(|t| t.parse::<Timestamp>().ok())
            .map(|t| when(t, now))
    };
    let effect = job_effect(&j.name);
    let restart = format!(
        "restart the Mac, or run `launchctl kickstart -k gui/$(id -u)/{}` on it",
        j.label
    );
    let alone = format!("the Mac starts it again by itself if it can, and a message follows when it runs. If none comes within the hour, {restart}.");
    let (title, why, next) = match j.state.as_str() {
        "stuck" => (
            format!("{} is hanging", j.name),
            time(&j.up_since).map(|t| format!("It started {t} and has not finished.")),
            format!("it does not recover by itself: {restart}."),
        ),
        "unloaded" => (
            format!("{} is switched off", j.name),
            None,
            format!("it stays off until it is loaded again: log out of the Mac and back in, or run `launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/{}.plist` on it.", j.label),
        ),
        _ => (
            format!("{} stopped running", j.name),
            match (time(&j.last_run), j.every_minutes) {
                (Some(t), Some(m)) => Some(format!("It last ran {t} and should run {}.", every_words(m))),
                _ => None,
            },
            alone,
        ),
    };
    let affects = match why {
        Some(w) => format!("{w} {effect}"),
        None => effect.to_string(),
    };
    Notice::problem(title, affects, next)
}

fn stop_words(s: &Stop) -> Notice {
    let run = |before: &str, after: &str| match &s.remedy {
        Some(r) => format!("{before}run `{r}` on the Mac{after}."),
        None => "the portal's Health card on the Mac says what it needs.".into(),
    };
    match subject(&s.key) {
        "affiliate" => Notice::problem(
            "Amazon asks you to sign in again".into(),
            "Clicks, orders and earnings in the portal stand still until then.".into(),
            run("", " and sign in. The next daily read picks up from there"),
        ),
        "scheduler:notify" => Notice::problem(
            "The posting scheduler cannot send its alerts".into(),
            "If a scheduled post fails, no message says so.".into(),
            run("", ""),
        ),
        "followers_command" => Notice::problem(
            "The daily followers message cannot be sent".into(),
            "It stays away until the Mac may send it again.".into(),
            match s.remedy {
                Some(_) => run("", " and choose Always Allow if it asks"),
                None => "install its program on the Mac again.".into(),
            },
        ),
        BACKUP_STOP => Notice::problem(
            "The portal's history is no longer copied off the Mac".into(),
            "The portal itself works. If the Mac's disk failed now, the newest counts would be lost for good.".into(),
            run("the portal tries again every hour, and a message follows when it works. To see what is wrong, ", ""),
        ),
        k if k.starts_with("limit:") => Notice::problem(
            format!("{} are more than the portal reads", s.what),
            "The views and likes of the oldest ones stand still. New posts are not affected."
                .into(),
            match s.remedy {
                Some(_) => run("to read more of them, ", ""),
                None => "the portal already reads as many as it can, so this stays.".into(),
            },
        ),
        _ => Notice::problem(
            format!("{} stopped", s.what),
            "It stays stopped until someone clears it.".into(),
            run("", ""),
        ),
    }
}

/// What a stop's key is about, whichever way that is stopped.
fn subject(key: &str) -> &str {
    if key.starts_with("affiliate:") {
        return "affiliate";
    }
    if let Some(setting) = key
        .strip_prefix("approval:")
        .or(key.strip_prefix("missing:"))
    {
        return setting;
    }
    match key.rsplit_once(':') {
        Some((platform, _)) if key.starts_with("limit:") => platform,
        _ => key,
    }
}

/// Whether a told stop that is no incident now has only changed: its
/// subject is stopped another way, which is told as that, here or by
/// another alert. It is not over.
fn unfinished(key: &str, h: &Health) -> bool {
    h.stops
        .iter()
        .any(|s| s.key != key && subject(&s.key) == subject(key))
}

/// The end of an incident, in words.
fn over(key: &str, h: &Health) -> Notice {
    let title = match subject(key) {
        "affiliate" => "Amazon Associates can be read again".into(),
        "scheduler:notify" => "The posting scheduler can send its alerts again".into(),
        "followers_command" => "The daily followers message can be sent again".into(),
        BACKUP_STOP => "The portal's history is copied off the Mac again".into(),
        k if k.starts_with("limit:") => {
            let name = crate::alert::display_name(&k["limit:".len()..]);
            format!("All of the {name} posts are read again")
        }
        k => match k.strip_prefix("job:") {
            Some(label) => {
                let job = h.jobs.iter().find(|j| j.label == label);
                let name = job.map_or_else(|| name_of(label), |j| j.name.clone());
                match job {
                    Some(_) => format!("{name} is running again"),
                    None => format!("{name} is no longer watched"),
                }
            }
            None => format!("{k} works again"),
        },
    };
    Notice::over(title)
}

/// The news against what was told: each incident not yet told, then each
/// told that has ended.
pub fn news(
    told: &BTreeMap<String, String>,
    now: &BTreeMap<String, Notice>,
    h: &Health,
) -> Vec<Event> {
    let event = |key: &String, notice: Notice, cleared| Event {
        key: key.clone(),
        text: notice.title.clone(),
        cleared,
        notice,
    };
    let new = now
        .iter()
        .filter(|(k, _)| !told.contains_key(*k))
        .map(|(k, n)| event(k, n.clone(), false));
    let ended = told
        .keys()
        .filter(|k| !now.contains_key(*k))
        .map(|k| event(k, over(k, h), true));
    new.chain(ended).collect()
}

/// After a scheduled snapshot or upload: tell what is new, once. `None`
/// when no alert command is set, another run is telling, or nothing is new.
pub fn after_run(cfg: &Config, store: &Store) -> Option<Sent> {
    if cfg.alert_command.is_empty() {
        return None;
    }
    let _lock = match FileLock::acquire(&store.dir, "health", Duration::ZERO) {
        Ok(Some(l)) => l,
        // Another run is telling.
        Ok(None) => return None,
        Err(e) => {
            return Some(Sent {
                events: vec![],
                sent: false,
                error: Some(format!("the health lock: {e}")),
            })
        }
    };
    let h = check(cfg, store);
    tell(cfg, store, &h)
}

fn tell(cfg: &Config, store: &Store, h: &Health) -> Option<Sent> {
    let path = store.dir.join(TOLD_FILE);
    let again = "the next scheduled run's health alert replaces it";
    let (mut told, fault) = match kept::read(&path, "/schema", TOLD_SCHEMA, again) {
        Ok(None) => (Told::default(), None),
        Ok(Some(v)) => match serde_json::from_value::<Told>(v) {
            Ok(t) => (t, None),
            Err(e) => (Told::default(), Some(kept::unusable(&path, e, again))),
        },
        Err(f) => (Told::default(), Some(f.to_string())),
    };
    if told.command != cfg.alert_command {
        told.told.clear();
    }
    let now = incidents(h, &Zoned::now());
    let before = told.told.len();
    told.told
        .retain(|k, _| now.contains_key(k) || !unfinished(k, h));
    let moved = told.told.len() != before;
    let mut events = news(&told.told, &now, h);
    // A check that could not see everything ends nothing: an incident it
    // could not judge is still open as far as anyone knows.
    let unsure = !h.problems.is_empty();
    events.retain(|e| {
        !e.cleared
            || (!unsure
                && !h
                    .jobs
                    .iter()
                    .any(|j| format!("job:{}", j.label) == e.key && j.state == "unknown"))
    });
    if events.is_empty() {
        let kept = moved.then(|| keep(&path, &told).err()).flatten();
        return fault.or(kept).map(|f| Sent {
            events,
            sent: false,
            error: Some(f),
        });
    }
    let words: Vec<Notice> = events.iter().map(|e| e.notice.clone()).collect();
    let mut notes: Vec<String> = fault.into_iter().collect();
    let sent = match crate::alert::send_unattended(
        cfg,
        store,
        &notice::text(&words),
        Some(&notice::blocks(&words)),
    ) {
        Ok(Some(n)) => {
            notes.extend(n);
            true
        }
        Ok(None) => return None,
        Err(why) => {
            notes.push(why);
            false
        }
    };
    if sent {
        for e in &events {
            if e.cleared {
                told.told.remove(&e.key);
            } else {
                told.told.insert(e.key.clone(), e.text.clone());
            }
        }
        told.command = cfg.alert_command.clone();
        notes.extend(keep(&path, &told).err());
    }
    Some(Sent {
        events,
        sent,
        error: (!notes.is_empty()).then(|| notes.join("; ")),
    })
}

fn keep(path: &Path, told: &Told) -> Result<(), String> {
    let doc = json!({"schema": TOLD_SCHEMA, "command": told.command, "told": told.told});
    kept::write(path, &doc)
        .map_err(|e| format!("what was told could not be kept, so it may be told again: {e}"))
}

/// The phone copy: the line, and each thing that is not well, in words.
pub fn phone_copy(h: &Health) -> Value {
    let jobs: Vec<String> = h
        .jobs
        .iter()
        .filter(|j| j.bad)
        .map(|j| format!("{} {}", j.name, state_words(&j.state)))
        .collect();
    let words = |list: &[Stop]| -> Vec<String> {
        list.iter()
            .map(|s| format!("{} ({})", s.what, source_words(&s.source)))
            .collect()
    };
    json!({"ok": h.ok, "partial": h.partial, "line": h.line, "checked_at": h.checked_at, "jobs": jobs,
           "stops": words(&h.stops), "warnings": words(&h.warnings)})
}

/// For `/api/health` and `creator-portal health`.
pub fn view(cfg: &Config, store: &Store) -> Result<Value, CliError> {
    let h = check(cfg, store);
    let mut v = serde_json::to_value(&h).map_err(|e| CliError::Other(e.to_string()))?;
    v["schema"] = json!(SCHEMA);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn the_copy_off_this_mac_warns_until_there_is_one_and_stops_after_a_day() {
        let b = |last_ok: Option<&str>, problem: Option<&str>, stopped| crate::offsite::Shown {
            last_ok: last_ok.map(String::from),
            file: None,
            bytes: None,
            problem: problem.map(String::from),
            stopped,
        };
        let at = Some("2001-01-01T00:00:00Z");
        assert!(backup_stop(&b(at, None, false)).is_none());
        assert!(backup_stop(&b(at, Some("no network"), false)).is_none());
        assert!(backup_stop(&b(None, None, false)).unwrap().warning);
        let s = backup_stop(&b(at, Some("no network"), true)).unwrap();
        assert!(!s.warning && s.why.ends_with(": no network"), "{}", s.why);
        let n = stop_words(&s);
        assert!(n.title.contains("no longer copied off the Mac"));
        assert!(n.next.contains("`creator-portal backup upload`"));
        assert!(!n.affects.contains("no network") && !n.next.contains("no network"));
    }

    #[test]
    fn launchctl_ps_and_sysctl_answers_parse() {
        let list = "PID\tStatus\tLabel\n-\t0\tcom.example.every\n1431\t0\tcom.example.daemon\n-\t78\tcom.example.failing\n64796\t-15\tcom.example.server\n";
        let l = parse_list(list);
        assert_eq!(l["com.example.every"], (None, Some(0)));
        assert_eq!(l["com.example.daemon"], (Some(1431), Some(0)));
        assert_eq!(l["com.example.failing"], (None, Some(78)));
        assert_eq!(l["com.example.server"], (Some(64796), Some(-15)));
        assert_eq!(l.len(), 4);

        let ps = parse_ps("  1431    01:23:45\n64796 2-03:04:05\n  99      00:07\n");
        assert_eq!(ps[&1431], 5025);
        assert_eq!(ps[&64796], 2 * 86400 + 3 * 3600 + 4 * 60 + 5);
        assert_eq!(ps[&99], 7);
        assert_eq!(parse_etime("bad"), None);

        let t = parse_kern_time("{ sec = 999999999, usec = 123456 } Mon Dec 14 16:30:00 2026\n");
        assert_eq!(t, Some(Timestamp::from_second(999999999).unwrap()));
        assert_eq!(parse_kern_time("{ sec = 0, usec = 0 }"), None);
        assert_eq!(parse_kern_time("nonsense"), None);
    }

    #[test]
    fn health_jobs_are_set_as_label_every_and_heartbeat() {
        let mut c = Config::default();
        c.set(
            "health_jobs",
            "com.example.every=3m@~/state.json, com.example.daemon=always, com.example.hourly=1h@/tmp/x.log",
        )
        .unwrap();
        assert_eq!(c.health_jobs.len(), 3);
        assert_eq!(c.health_jobs[0].every_minutes, Some(3));
        assert_eq!(c.health_jobs[1].every_minutes, None);
        assert_eq!(c.health_jobs[2].every_minutes, Some(60));
        for bad in [
            "no-equals",
            "com.example.x=3",
            "com.example.x=3m",
            "com.example.x=0m@/a",
            "com.example.x=25h@/a",
            "bad label=3m@/a",
            "com.example.x=3é@/a",
            "com.example.x=é@/a",
        ] {
            assert!(c.set("health_jobs", bad).is_err(), "{bad}");
        }
        c.set("health_jobs", "").unwrap();
        assert!(c.health_jobs.is_empty());
    }

    fn launchd(
        rows: &[(&str, Option<u32>, i64)],
        up: &[(u32, u64)],
        awake: Option<Timestamp>,
    ) -> Launchd {
        Launchd {
            loaded: rows
                .iter()
                .map(|(l, p, s)| (l.to_string(), (*p, Some(*s))))
                .collect(),
            up: up.iter().copied().collect(),
            awake_since: awake,
            problems: vec![],
        }
    }

    fn job(label: &str, every: Option<u32>, heartbeat: Option<PathBuf>) -> Job {
        Job {
            label: label.into(),
            name: name_of(label),
            every_minutes: every,
            heartbeat,
        }
    }

    /// A heartbeat file last changed `mins` minutes ago.
    fn beat(dir: &Path, name: &str, mins: u64) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, "").unwrap();
        let t = std::time::SystemTime::now() - Duration::from_secs(mins * 60);
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(t)
            .unwrap();
        p
    }

    #[test]
    fn a_job_is_overdue_past_twice_its_interval_counted_from_the_last_wake() {
        let d = temp();
        let store = Store::open(&d.path().join("data")).unwrap();
        let cfg = Config::default();
        let now = Timestamp::now();
        let mins = |m: i64| now - jiff::SignedDuration::from_mins(m);
        let jobs = [
            job(
                "com.example.fresh",
                Some(3),
                Some(beat(d.path(), "fresh", 4)),
            ),
            job("com.example.late", Some(3), Some(beat(d.path(), "late", 7))),
            job(
                "com.example.slept",
                Some(60),
                Some(beat(d.path(), "slept", 600)),
            ),
            job(
                "com.example.failing",
                Some(5),
                Some(beat(d.path(), "failing", 1)),
            ),
            job(
                "com.example.busy",
                Some(5),
                Some(beat(d.path(), "busy", 30)),
            ),
            job("com.example.daemon", None, None),
            job("com.example.dead", None, None),
            job("com.example.gone", Some(5), Some(beat(d.path(), "gone", 1))),
            job("com.example.blind", Some(5), None),
            job(
                "com.example.hung",
                Some(5),
                Some(beat(d.path(), "hung", 130)),
            ),
        ];
        let l = launchd(
            &[
                ("com.example.fresh", None, 0),
                ("com.example.late", None, 0),
                ("com.example.slept", None, 0),
                ("com.example.failing", None, 1),
                ("com.example.busy", Some(7), 0),
                ("com.example.daemon", Some(8), 0),
                ("com.example.dead", None, -9),
                ("com.example.blind", None, 0),
                ("com.example.hung", Some(9), 0),
            ],
            &[(8, 3600), (9, 7800)],
            // Awake again 20 minutes ago, after the night.
            Some(mins(20)),
        );
        let h = check_with(&cfg, &store, &jobs, &l, now);
        let states: Vec<(&str, &str, bool)> = h
            .jobs
            .iter()
            .map(|j| (j.name.as_str(), j.state.as_str(), j.bad))
            .collect();
        assert_eq!(
            states,
            [
                ("fresh", "ok", false),
                ("late", "overdue", true),
                ("slept", "ok", false),
                ("failing", "exit", false),
                ("busy", "running", false),
                ("daemon", "ok", false),
                ("dead", "down", true),
                ("gone", "unloaded", true),
                ("blind", "unknown", false),
                ("hung", "stuck", true),
            ]
        );
        assert!(
            h.jobs[1].detail.contains("it runs every 3 min"),
            "{}",
            h.jobs[1].detail
        );
        assert!(h.jobs[3].detail.contains("its last run exited 1"));
        assert!(h.jobs[6].detail.contains("signal 9"));
        assert!(h.jobs[5].up_since.is_some());
        assert!(!h.ok);
        assert_eq!(
            h.line,
            "late overdue, dead not running, gone not loaded, hung stuck"
        );
        assert!(h.jobs[9].detail.contains("2 h"), "{}", h.jobs[9].detail);

        // Without a wake to count from, the night is overdue, and a job
        // with no heartbeat cannot be judged.
        let l = Launchd {
            awake_since: None,
            ..l
        };
        let h = check_with(&cfg, &store, &jobs, &l, now);
        assert_eq!(h.jobs[2].state, "overdue");
        assert_eq!(h.jobs[8].state, "unknown");
        assert!(!h.jobs[8].bad);
    }

    #[test]
    fn stops_come_from_the_scheduler_the_watcher_and_the_portal() {
        let d = temp();
        let store = Store::open(&d.path().join("data")).unwrap();
        let sched = d.path().join("scheduler.json");
        std::fs::write(
            &sched,
            r#"{"stopped": {"threads": "the app is blocked", "notify": "Slack refused the token"}, "posts": {}}"#,
        )
        .unwrap();
        let watch = d.path().join("watch.json");
        std::fs::write(
            &watch,
            r#"{"stopped": "a new build; its first keychain read may raise a dialog"}"#,
        )
        .unwrap();
        let cfg = Config {
            scheduler_state: Some(sched.display().to_string()),
            watcher_state: Some(watch.display().to_string()),
            platforms: Some(vec![]),
            ..Config::default()
        };
        let h = check_with(&cfg, &store, &[], &Launchd::default(), Timestamp::now());
        let keys: Vec<&str> = h.stops.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["scheduler:notify", "scheduler:threads", "watcher"]);
        assert!(
            h.stops[0].told_by.is_none(),
            "its own notifier is what stopped"
        );
        assert!(h.stops[1].told_by.is_some());
        assert_eq!(h.stops[1].why, "the app is blocked");
        assert_eq!(h.line, "All jobs running; 3 open stops");

        // Only the stop no other alert tells is an incident here.
        let inc = incidents(&h, &zoned());
        assert_eq!(inc.keys().collect::<Vec<_>>(), ["scheduler:notify"]);
        assert_eq!(
            inc["scheduler:notify"].title,
            "The posting scheduler cannot send its alerts"
        );

        std::fs::write(&sched, r#"{"stopped": {}}"#).unwrap();
        std::fs::write(&watch, r#"{"stopped": null}"#).unwrap();
        let h = check_with(&cfg, &store, &[], &Launchd::default(), Timestamp::now());
        assert!(h.ok);
        assert_eq!(h.line, "All jobs healthy");
    }

    fn zoned() -> Zoned {
        "2001-03-10T15:07:30-05:00[America/New_York]"
            .parse()
            .unwrap()
    }

    fn red(name: &str, state: &str, every: Option<u32>) -> JobHealth {
        JobHealth {
            label: "com.example.job".into(),
            name: name.into(),
            every_minutes: every,
            state: state.into(),
            bad: true,
            last_run: every.map(|_| "2001-03-10T14:07:00Z".into()),
            up_since: (state == "stuck").then(|| "2001-03-10T16:07:00Z".into()),
            last_exit: Some(78),
            detail: "EX_CONFIG".into(),
        }
    }

    #[test]
    fn a_job_that_stopped_is_told_in_plain_words() {
        let said = |j: &JobHealth| notice::text(&[job_words(j, &zoned())]);
        assert_eq!(
            said(&red(SCHEDULER, "overdue", Some(3))),
            "Creator portal: Posting scheduler stopped running.\n\
             It last ran today at 9:07 AM and should run every 3 min. Scheduled posts may not go out.\n\
             Next: the Mac starts it again by itself if it can, and a message follows when it runs. If none comes within the hour, restart the Mac, or run `launchctl kickstart -k gui/$(id -u)/com.example.job` on it."
        );
        assert!(said(&red(SNAPSHOT, "stuck", Some(60))).contains(
            "It started today at 11:07 AM and has not finished. No platform is being read"
        ));
        assert!(
            said(&red(SERVER, "down", None)).contains("\nThe portal does not open on the Mac.\n")
        );
        assert!(said(&red("example", "unloaded", None)).contains("launchctl bootstrap"));
        for state in ["overdue", "stuck", "down", "unloaded"] {
            let t = said(&red(UPLOAD, state, Some(60)));
            assert!(!t.contains("78") && !t.contains("EX_CONFIG"), "{t}");
        }
    }

    fn stop(key: &str, told_by: Option<&str>) -> Stop {
        Stop {
            key: key.into(),
            source: "portal".into(),
            what: "Divoom posts".into(),
            why: "exit 3: code 400".into(),
            remedy: Some("example fix".into()),
            told_by: told_by.map(String::from),
            untold: false,
            warning: false,
        }
    }

    fn health(jobs: Vec<JobHealth>, stops: Vec<Stop>) -> Health {
        let d = temp();
        let store = Store::open(d.path()).unwrap();
        let cfg = Config {
            platforms: Some(vec![]),
            ..Config::default()
        };
        Health {
            jobs,
            stops,
            ..check_with(&cfg, &store, &[], &Launchd::default(), Timestamp::now())
        }
    }

    #[test]
    fn each_stop_told_here_has_its_own_words_and_none_of_the_source_s() {
        for key in [
            "affiliate:signin",
            "scheduler:notify",
            "approval:followers_command",
            "missing:followers_command",
            "limit:divoom:reached",
        ] {
            let h = health(vec![], vec![stop(key, None)]);
            let n = &incidents(&h, &zoned())[key];
            assert!(n.next.contains("`example fix`"), "{key}: {n:?}");
            let t = notice::text(std::slice::from_ref(n));
            assert!(!t.contains("400") && !t.contains("exit"), "{t}");
            let end = over(key, &h).title;
            assert!(end.contains("again") && !end.contains(':'), "{end}");
        }
    }

    #[test]
    fn news_is_each_new_incident_once_and_each_one_ended() {
        let told: BTreeMap<String, String> = [
            ("job:a".to_string(), "as an older build said it".to_string()),
            ("job:com.example.job".to_string(), "x".to_string()),
        ]
        .into();
        let n = Notice::problem("t".into(), "a".into(), "n".into());
        let now = [("job:a".to_string(), n.clone()), ("job:b".to_string(), n)].into();
        let h = health(vec![red(WATCHER, "ok", Some(5))], vec![]);
        let n = news(&told, &now, &h);
        let keys: Vec<(&str, bool)> = n.iter().map(|e| (e.key.as_str(), e.cleared)).collect();
        assert_eq!(keys, [("job:b", false), ("job:com.example.job", true)]);
        assert_eq!(n[1].text, "Community watcher is running again");
        let gone = news(&told, &BTreeMap::new(), &h);
        assert_eq!(gone[0].text, "a is no longer watched");
    }

    #[test]
    fn a_stop_that_only_changed_is_not_told_as_over() {
        let moved = |stops| health(vec![], stops);
        // Now told by the snapshot's own alert, or here under another key.
        let h = moved(vec![stop(
            "affiliate:endpoint",
            Some("the snapshot's own alert"),
        )]);
        assert!(unfinished("affiliate:signin", &h));
        let h = moved(vec![stop("missing:followers_command", None)]);
        assert!(unfinished("approval:followers_command", &h));
        assert!(!unfinished("affiliate:signin", &h));
        let h = moved(vec![stop("limit:tiktok:reached", None)]);
        assert!(!unfinished("limit:divoom:reached", &h));
        // Still the same stop is not a change.
        assert!(!unfinished("limit:tiktok:reached", &h));
    }

    #[test]
    fn the_scheduler_and_the_watcher_are_known_by_their_state_files() {
        let cfg = Config {
            scheduler_state: Some("/x/scheduler.json".into()),
            watcher_state: Some("/x/watch.json".into()),
            ..Config::default()
        };
        let mut jobs = vec![
            job(
                "com.example.poster",
                Some(3),
                Some("/x/scheduler.json".into()),
            ),
            job("com.example.other", Some(3), Some("/x/else.json".into())),
            job("com.example.watch", Some(5), Some("/x/watch.json".into())),
            job("com.example.daemon", None, None),
        ];
        let before = jobs[1].name.clone();
        name_by_state(&cfg, &mut jobs);
        assert_eq!(jobs[0].name, SCHEDULER);
        assert_eq!(jobs[1].name, before);
        assert_eq!(jobs[2].name, WATCHER);
    }

    #[test]
    fn a_scheduled_run_tells_an_incident_once_and_again_when_it_ends() {
        let d = temp();
        let store = Store::open(&d.path().join("data")).unwrap();
        let tool = d.path().join("notify");
        std::fs::write(
            &tool,
            "#!/bin/sh\nfor a; do last=$a; done\nprintf '%s\\n=====\\n' \"$last\" >> \"$0.sent\"\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cfg = Config::default();
        cfg.set("alert_command", &tool.display().to_string())
            .unwrap();
        crate::alert::send_now(&cfg, &store, "a test").unwrap();
        let sent = || {
            std::fs::read_to_string(format!("{}.sent", tool.display()))
                .unwrap_or_default()
                .split("=====\n")
                .filter(|m| !m.is_empty())
                .count()
        };
        assert_eq!(sent(), 1);
        let jobs = [job("com.example.dead", None, None)];
        let down = launchd(&[("com.example.dead", None, 1)], &[], None);
        let up = launchd(&[("com.example.dead", Some(5), 0)], &[(5, 60)], None);
        let run = |l: &Launchd| {
            let h = check_with(&cfg, &store, &jobs, l, Timestamp::now());
            tell(&cfg, &store, &h)
        };
        let s = run(&down).unwrap();
        assert!(s.sent, "{:?}", s.error);
        assert_eq!(sent(), 2);
        assert!(run(&down).is_none(), "told once");
        assert_eq!(sent(), 2);
        // A check that could not ask launchd ends nothing.
        let blind = Launchd {
            problems: vec!["/bin/launchctl gave no answer in 5 s".into()],
            ..Launchd::default()
        };
        assert!(run(&blind).is_none(), "not a recovery");
        let h = check_with(&cfg, &store, &[], &blind, Timestamp::now());
        assert!(!h.ok && h.partial);
        assert_eq!(h.line, "Could not check everything");
        assert_eq!(sent(), 2);
        let s = run(&up).unwrap();
        assert!(s.sent && s.events[0].cleared);
        assert_eq!(sent(), 3);
        assert!(run(&up).is_none());
        assert_eq!(sent(), 3);
    }

    fn ran(store: &Store, platform: &str, posts: i64) {
        store
            .record_run(&crate::store::RunRecord {
                platform: platform.into(),
                hour: "2026-12-10T12:00:00Z".into(),
                started_at: "2026-12-10T12:07:00Z".into(),
                finished_at: "2026-12-10T12:07:30Z".into(),
                state: "ok".into(),
                detail: None,
                cli_version: None,
                mode: None,
                posts: Some(posts),
                scheduled: true,
            })
            .unwrap();
    }

    #[test]
    fn a_platform_near_its_post_limit_is_a_warning_and_at_it_a_stop() {
        let d = temp();
        let store = Store::open(&d.path().join("data")).unwrap();
        let cfg = Config::default();
        let limit = i64::from(cfg.post_limit());
        let check =
            |cfg: &Config| check_with(cfg, &store, &[], &Launchd::default(), Timestamp::now());

        ran(&store, "divoom", limit * 9 / 10 - 1);
        let h = check(&cfg);
        assert!(h.ok && h.warnings.is_empty(), "{:?}", h.warnings);

        ran(&store, "divoom", limit * 9 / 10);
        let h = check(&cfg);
        assert!(h.ok, "a warning is not a stop");
        assert!(h.stops.is_empty());
        let keys: Vec<&str> = h.warnings.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["limit:divoom:near"]);
        assert_eq!(h.warnings[0].what, "Divoom posts");
        let fix = format!("creator-portal config set post_limit {}", limit * 2);
        assert_eq!(h.warnings[0].remedy.as_deref(), Some(fix.as_str()));
        assert_eq!(h.line, "All jobs running; 1 warning (Divoom posts)");
        let v = serde_json::to_value(&h).unwrap();
        assert_eq!(v["stops"], json!([]), "a v1 reader sees no stop");
        assert!(v["warnings"][0].get("warning").is_none());
        assert!(incidents(&h, &zoned()).is_empty(), "nothing is wrong yet");
        let phone = phone_copy(&h);
        assert_eq!(phone["stops"], json!([]));
        assert_eq!(phone["warnings"], json!(["Divoom posts (portal snapshot)"]));

        ran(&store, "divoom", limit);
        let h = check(&cfg);
        assert!(!h.ok && h.warnings.is_empty());
        assert_eq!(h.stops.len(), 1);
        assert_eq!(h.stops[0].key, "limit:divoom:reached");
        assert_eq!(h.line, "All jobs running; 1 open stop (Divoom posts)");

        // The remedy never names more than config set allows.
        let most = config::MAX_POST_LIMIT;
        let mut high = Config::default();
        high.set("post_limit", &(most * 3 / 5).to_string()).unwrap();
        ran(&store, "divoom", i64::from(most * 3 / 5));
        let h = check(&high);
        let fix = format!("creator-portal config set post_limit {most}");
        assert_eq!(h.stops[0].remedy.as_deref(), Some(fix.as_str()));
        high.set("post_limit", &most.to_string()).unwrap();
        ran(&store, "divoom", i64::from(most));
        let h = check(&high);
        assert_eq!(h.stops[0].remedy, None);
        assert!(h.stops[0]
            .why
            .ends_with(&format!("already at its most, {most}")));

        // A higher limit clears it.
        ran(&store, "divoom", limit);
        let mut higher = Config::default();
        higher.set("post_limit", &(limit * 2).to_string()).unwrap();
        let h = check(&higher);
        assert!(h.ok && h.warnings.is_empty(), "{:?}", h.stops);
    }

    #[test]
    fn an_alert_or_followers_command_not_allowed_interactively_is_a_stop() {
        let d = temp();
        let store = Store::open(&d.path().join("data")).unwrap();
        let tool = d.path().join("notify");
        std::fs::write(&tool, "#!/bin/sh\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cfg = Config::default();
        cfg.set("alert_command", &tool.display().to_string())
            .unwrap();
        cfg.set("followers_command", &tool.display().to_string())
            .unwrap();
        let check =
            |cfg: &Config| check_with(cfg, &store, &[], &Launchd::default(), Timestamp::now());

        let h = check(&cfg);
        let keys: Vec<&str> = h.stops.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(
            keys,
            ["approval:alert_command", "approval:followers_command"]
        );
        let alert = &h.stops[0];
        assert_eq!(alert.remedy.as_deref(), Some("creator-portal alert"));
        assert!(alert.untold && alert.told_by.is_none());
        let why =
            "has not run here interactively yet; its first keychain read may ask for permission";
        assert!(alert.why.ends_with(why), "{}", alert.why);
        let followers = &h.stops[1];
        assert!(!followers.untold);
        assert!(followers.why.ends_with(why), "{}", followers.why);
        assert_eq!(
            followers.remedy.as_deref(),
            Some("creator-portal followers --send")
        );
        assert_eq!(
            incidents(&h, &zoned()).keys().collect::<Vec<_>>(),
            ["approval:followers_command"]
        );

        crate::alert::send_now(&cfg, &store, "a test").unwrap();
        let h = check(&cfg);
        let keys: Vec<&str> = h.stops.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["approval:followers_command"]);

        // A program that is not installed is not a missing approval: no
        // command interactively clears it.
        let mut gone = Config::default();
        gone.set("followers_command", "example-not-installed-9000")
            .unwrap();
        let h = check(&gone);
        assert_eq!(h.stops.len(), 1);
        assert_eq!(h.stops[0].key, "missing:followers_command");
        assert_eq!(h.stops[0].remedy, None);
        assert_eq!(
            h.stops[0].why,
            "example-not-installed-9000 is not installed"
        );
    }
}
