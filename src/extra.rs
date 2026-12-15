//! The pace of the reads a snapshot makes of Divoom beyond its posts: the
//! account's level and the contest, and for the phone the follow lists,
//! changed comment threads and messages.
//!
//! Divoom publishes no limit on reads, so these are kept few and give way
//! first. They run one at a time with [`GAP`] before each, at most once an
//! hour in scheduled runs, and never while the portal's lock is held for
//! longer than one call. The first one that Divoom refuses, or that gets no
//! answer, ends them for that run: nothing is retried. The time to the next
//! is then doubled, up to [`MOST_HOURS`], and halved again after each run
//! with no refusal. The posts are read every hour either way, and other
//! tools' calls to Divoom wait for none of this.
//!
//! One file per platform keeps the pace and, for each hour, how many calls
//! were made, so `creator-portal status` can say what they cost.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::inbox::LOCK_WAIT;
use crate::kept::{self, Fault};
use crate::platforms::Problem;
use crate::profile;
use crate::runner::{self, FileLock, PlatformLock};
use crate::snapshot::{later, PlatformResult};
use crate::store::now;

/// After the platform's name, what its extra reads are called in the alerts.
pub const SUFFIX: &str = " extra reads";

const SCHEMA: &str = "creator-portal-extra-reads/v1";
const GAP: Duration = if cfg!(test) {
    Duration::ZERO
} else {
    Duration::from_secs(3)
};
/// One run's reads of a platform at a time; the underscore keeps the name
/// apart from any platform's lock.
const TURN_LOCK: &str = "_extra-";
/// The longest the reads wait after refusals.
const MOST_HOURS: u32 = 6;
/// Two weeks of hours.
const HOURS_KEPT: usize = 24 * 14;

/// What one hour's reads cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Hour {
    hour: String,
    /// Times the platform's tool was run.
    calls: u32,
    /// The requests those runs make to the platform, at least: the tool
    /// makes one more for each further page of a long list.
    requests: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    /// Hours from one scheduled run's reads to the next.
    every_hours: u32,
    /// The first hour in which a scheduled run reads again.
    next: String,
    #[serde(default)]
    hours: Vec<Hour>,
}

fn path(data: &Path, platform: &str) -> PathBuf {
    data.join("extra")
        .join(format!("{}.json", runner::safe_name(platform)))
}

fn load(file: &Path) -> Result<Option<Kept>, Fault> {
    let again = "the next snapshot starts a new one";
    match kept::read(file, "/schema", SCHEMA, again)? {
        None => Ok(None),
        Some(v) => serde_json::from_value(v)
            .map(Some)
            .map_err(|e| Fault::Unusable(kept::unusable(file, e, again))),
    }
}

fn write(file: &Path, k: &Kept) -> Result<(), String> {
    let mut doc = json!(k);
    doc["schema"] = json!(SCHEMA);
    file.parent()
        .map_or(Ok(()), crate::paths::ensure_private_dir)
        .and_then(|()| kept::write(file, &doc))
        .map_err(|e| e.to_string())
}

/// Whether the reads run now.
pub enum Turn {
    Now(Pace),
    /// Not this run, and why when a person should know.
    Later(Option<String>),
}

/// One run's reads.
pub struct Pace {
    data: PathBuf,
    platform: String,
    hour: String,
    kept: Kept,
    calls: u32,
    requests: u32,
    /// Whether any call was answered.
    answered: bool,
    refused: Option<String>,
    stopped: bool,
    pub warnings: Vec<String>,
    /// The account these reads are of, when a profile says which.
    account: Option<Box<profile::Watch>>,
    /// Held to the end, so no run beside this one loses its refusal.
    _turn: FileLock,
}

impl Pace {
    /// Take this hour's turn. It is written down before anything is asked,
    /// so a run that ends early, or one beside it, does not ask again; a
    /// turn that cannot be written is not taken. `again` (a person asked)
    /// reads a second time in an hour, but not during a wait after a
    /// refusal.
    pub fn begin(data: &Path, platform: &str, hour: &str, again: bool) -> Turn {
        let file = path(data, platform);
        let said = |why: String| Turn::Later(Some(format!("extra reads: {why}")));
        let name = format!("{TURN_LOCK}{platform}");
        let turn = match FileLock::acquire(data, &name, Duration::ZERO) {
            Ok(Some(l)) => l,
            Ok(None) => return said("another run is making them".into()),
            Err(e) => return said(e.to_string()),
        };
        let mut warnings = Vec::new();
        let mut kept = match load(&file) {
            Ok(Some(k)) => k,
            Ok(None) => Kept::new(hour),
            Err(Fault::Unusable(why)) => {
                let stamp = now().replace([':', '-'], "");
                let aside = file.with_extension(format!("set-aside-{stamp}.json"));
                if let Err(e) = std::fs::rename(&file, &aside) {
                    return said(format!("{why}; it could not be set aside ({e})"));
                }
                warnings.push(format!(
                    "extra reads: {why}; set aside as {}",
                    aside.display()
                ));
                Kept::new(hour)
            }
            Err(Fault::Unread(why)) => return said(why),
        };
        let waiting = kept.every_hours > 1;
        if hour < kept.next.as_str() && (waiting || !again) {
            return Turn::Later(
                waiting
                    .then(|| format!("extra reads: waiting until {} after a refusal", kept.next)),
            );
        }
        kept.next = later(hour, kept.every_hours).unwrap_or_else(|| hour.to_string());
        if let Err(e) = write(&file, &kept) {
            return said(format!("not made, since their pace could not be kept: {e}"));
        }
        Turn::Now(Pace {
            data: data.to_path_buf(),
            platform: platform.to_string(),
            hour: hour.to_string(),
            kept,
            calls: 0,
            requests: 0,
            answered: false,
            refused: None,
            stopped: false,
            warnings,
            account: None,
            _turn: turn,
        })
    }

    /// The account the run has just checked: checked again when the reads go
    /// on for a minute, before what they keep replaces the last copy.
    pub fn watch(&mut self, account: profile::Watch) {
        self.account = Some(Box::new(account));
    }

    /// Run one call that makes `requests` requests, after the gap and under
    /// the platform's lock, and keep a warning when it fails. None when it
    /// failed or the reads have stopped.
    pub fn ask<T>(
        &mut self,
        what: &str,
        requests: u32,
        call: impl FnOnce() -> Result<T, Problem>,
    ) -> Option<T> {
        if self.stopped {
            return None;
        }
        std::thread::sleep(GAP);
        let _lock = match PlatformLock::acquire(&self.data, &self.platform, LOCK_WAIT) {
            Ok(Some(l)) => l,
            Ok(None) => {
                self.warnings.push(format!(
                    "{what}: another of the portal's calls on this platform is running; left for the next snapshot"
                ));
                return None;
            }
            Err(e) => {
                self.warnings.push(format!("{what}: {e}"));
                return None;
            }
        };
        let account = match &mut self.account {
            Some(a) => a.check(&self.data),
            None => Ok(false),
        };
        // The check itself is a call too, made or refused.
        if !matches!(account, Ok(false)) {
            self.calls += 1;
            self.requests += 1;
        }
        let answer = account.and_then(|_| {
            self.calls += 1;
            self.requests += requests;
            call()
        });
        match answer {
            Ok(v) => {
                self.answered = true;
                Some(v)
            }
            Err(p) => {
                let why = format!("{what}: {}", p.detail);
                if p.refusal {
                    // Ask for nothing more. `finish` gives the warning,
                    // with when the next is.
                    self.stopped = true;
                    self.refused = Some(why);
                    return None;
                }
                // The next call would meet the same.
                self.stopped = matches!(
                    p.state,
                    "signin" | "blocked" | "missing" | "timeout" | "profile" | "account"
                );
                self.warnings.push(why);
                None
            }
        }
    }

    /// Requests a call turned out to make beyond those it was counted as.
    pub fn also(&mut self, requests: u32) {
        self.requests += requests;
    }

    /// Keep what this run cost and when the next may ask. Answers the run's
    /// warnings, and its result as the alerts read one: `failed` after a
    /// refusal, `ok` after a run with none, and nothing when no call was
    /// answered or the reads stopped for a reason the posts' own read
    /// reports: such a run says nothing about the wait either.
    pub fn finish(mut self) -> (Vec<String>, Option<PlatformResult>) {
        let k = &mut self.kept;
        let clean = self.answered && !self.stopped;
        k.every_hours = match &self.refused {
            Some(_) => (k.every_hours * 2).min(MOST_HOURS),
            None if clean => (k.every_hours / 2).max(1),
            None => k.every_hours,
        };
        k.next = later(&self.hour, k.every_hours).unwrap_or_else(|| self.hour.clone());
        match k.hours.last_mut().filter(|h| h.hour == self.hour) {
            Some(h) => {
                h.calls += self.calls;
                h.requests += self.requests;
                h.refused = self.refused.clone().or(h.refused.take());
            }
            None => k.hours.push(Hour {
                hour: self.hour.clone(),
                calls: self.calls,
                requests: self.requests,
                refused: self.refused.clone(),
            }),
        }
        let over = k.hours.len().saturating_sub(HOURS_KEPT);
        k.hours.drain(..over);
        if let Err(e) = write(&path(&self.data, &self.platform), k) {
            self.warnings
                .push(format!("extra reads: their pace was not kept: {e}"));
        }
        let detail = self.refused.map(|why| {
            format!(
                "{why}. Nothing more was asked; the next of these reads is at {}, {} hours on",
                k.next, k.every_hours
            )
        });
        if let Some(d) = &detail {
            self.warnings.push(d.clone());
        }
        let state = match &detail {
            Some(_) => Some("failed"),
            None => clean.then_some("ok"),
        };
        let next_at = detail.is_some().then(|| k.next.clone());
        let told = state.map(|s| PlatformResult {
            next_at,
            ..crate::snapshot::result(&format!("{}{SUFFIX}", self.platform), s, detail)
        });
        (self.warnings, told)
    }
}

impl Kept {
    fn new(hour: &str) -> Kept {
        Kept {
            every_hours: 1,
            next: hour.to_string(),
            hours: Vec::new(),
        }
    }
}

/// What the reads cost and when they run next, for `status`; null when none
/// were made yet.
pub fn status(data: &Path, platform: &str, hour: &str) -> Value {
    let k = match load(&path(data, platform)) {
        Ok(Some(k)) => k,
        Ok(None) => return Value::Null,
        Err(e) => return json!({"error": e.to_string()}),
    };
    let day: Vec<&Hour> = k
        .hours
        .iter()
        .filter(|h| later(&h.hour, 24).is_some_and(|end| end.as_str() > hour))
        .collect();
    json!({
        "every_hours": k.every_hours,
        "next": k.next,
        "last_24_hours": {
            "runs": day.len(),
            "calls": day.iter().map(|h| h.calls).sum::<u32>(),
            "requests": day.iter().map(|h| h.requests).sum::<u32>(),
            "refused": day.iter().filter(|h| h.refused.is_some()).count(),
        },
        "last_refused": k.hours.iter().rev().find(|h| h.refused.is_some()),
        "hours": k.hours,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: &str = "divoom";

    fn hour(n: u32) -> String {
        later("2026-12-12T00:00:00Z", n).unwrap()
    }

    /// One run in hour `n` whose reads answer `states` in turn; None when
    /// it was not its turn. Answers how many were asked, and the state told.
    fn go(data: &Path, n: u32, states: &[&'static str]) -> Option<(u32, Option<String>)> {
        let Turn::Now(mut p) = Pace::begin(data, D, &hour(n), false) else {
            return None;
        };
        for s in states {
            p.ask("part", 2, || match *s {
                "ok" => Ok(()),
                s => Err(Problem {
                    refusal: matches!(s, "failed" | "timeout"),
                    ..Problem::new(s, "ReturnCode 19")
                }),
            });
        }
        let calls = p.calls;
        Some((calls, p.finish().1.map(|r| r.state)))
    }

    #[test]
    fn a_refusal_ends_the_run_and_doubles_the_wait_up_to_six_hours() {
        let d = tempfile::tempdir().unwrap();
        let ok = |calls| Some((calls, Some("ok".to_string())));
        let refused = |calls| Some((calls, Some("failed".to_string())));
        assert_eq!(go(d.path(), 0, &["ok", "ok"]), ok(2));
        assert_eq!(go(d.path(), 0, &["ok"]), None, "once an hour");
        assert_eq!(go(d.path(), 1, &["ok", "failed", "ok"]), refused(2));
        assert_eq!(go(d.path(), 2, &["ok"]), None, "two hours on");
        assert_eq!(go(d.path(), 3, &["timeout", "ok"]), refused(1));
        assert_eq!(go(d.path(), 6, &["ok"]), None, "four hours on");
        assert_eq!(go(d.path(), 7, &["failed"]), refused(1));
        assert_eq!(go(d.path(), 12, &["ok"]), None);
        assert_eq!(go(d.path(), 13, &["failed"]), refused(1), "six at most");
        assert_eq!(go(d.path(), 19, &["ok"]), ok(1));
        assert_eq!(go(d.path(), 21, &["ok"]), None, "three after one clean run");
        assert_eq!(go(d.path(), 22, &["ok"]), ok(1));
        assert_eq!(go(d.path(), 23, &["ok"]), ok(1), "hourly again");

        let s = status(d.path(), D, &hour(23));
        assert_eq!(s["every_hours"], 1);
        assert_eq!(s["last_24_hours"]["calls"], 10);
        assert_eq!(s["last_24_hours"]["requests"], 20);
        assert_eq!(s["last_24_hours"]["refused"], 4);
        assert_eq!(status(d.path(), D, &hour(30))["last_24_hours"]["runs"], 5);
    }

    #[test]
    fn a_person_may_read_again_in_the_hour_but_not_during_a_wait() {
        let d = tempfile::tempdir().unwrap();
        go(d.path(), 0, &["ok"]);
        let Turn::Now(_first) = Pace::begin(d.path(), D, &hour(0), true) else {
            panic!("a person asked");
        };
        assert!(
            matches!(Pace::begin(d.path(), D, &hour(0), true), Turn::Later(Some(w)) if w.contains("another run")),
            "one run at a time, so neither loses the other's refusal"
        );
        drop(_first);
        go(d.path(), 1, &["failed"]);
        assert!(matches!(
            Pace::begin(d.path(), D, &hour(1), true),
            Turn::Later(Some(_))
        ));
    }

    #[test]
    fn a_sign_in_stops_the_reads_and_a_shape_does_not_and_neither_is_a_refusal() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            go(d.path(), 0, &["signin", "ok"]),
            Some((1, None)),
            "the posts' own read reports it"
        );
        assert_eq!(
            go(d.path(), 1, &["unavailable", "ok"]),
            Some((2, Some("ok".into())))
        );
    }

    #[test]
    fn a_profile_to_set_stops_the_reads_and_does_not_lengthen_the_wait() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(go(d.path(), 0, &["ok", "profile", "ok"]), Some((2, None)));
        assert_eq!(status(d.path(), D, &hour(0))["every_hours"], 1);
        assert_eq!(go(d.path(), 1, &["ok"]), Some((1, Some("ok".into()))));
    }

    #[test]
    fn a_run_that_got_no_answer_leaves_the_wait_as_it_was() {
        let d = tempfile::tempdir().unwrap();
        go(d.path(), 0, &["failed"]);
        // Nothing asked, and one thing that is not there.
        assert_eq!(go(d.path(), 2, &[]), Some((0, None)));
        assert_eq!(go(d.path(), 4, &["unavailable"]), Some((1, None)));
        assert_eq!(status(d.path(), D, &hour(4))["every_hours"], 2);
    }

    #[test]
    fn with_no_place_to_keep_the_pace_nothing_is_asked() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("extra"), "not a folder").unwrap();
        assert!(matches!(
            Pace::begin(d.path(), D, &hour(0), true),
            Turn::Later(Some(_))
        ));
        std::fs::remove_file(d.path().join("extra")).unwrap();
        std::fs::create_dir(d.path().join("extra")).unwrap();
        std::fs::write(path(d.path(), D), "{}").unwrap();
        let Turn::Now(p) = Pace::begin(d.path(), D, &hour(0), true) else {
            panic!("a copy this build cannot use is set aside");
        };
        assert!(p.warnings[0].contains("set aside"), "{:?}", p.warnings);
    }
}
