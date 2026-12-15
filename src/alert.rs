//! Telling the owner, away from the screen, that a scheduled snapshot
//! stopped reading a platform, or reads it again.
//!
//! Each scheduled run compares every platform it called with what the
//! alerts last told: a platform that stopped in a state not yet told, and
//! one told stopped that reads again, are news. The configured
//! `alert_command` (a program, then its arguments) is run at most once per
//! scheduled run, and only for a run with news, with the message as its
//! last argument, for at most [`ALERT_TIMEOUT`]. The channel is for
//! problems only: a platform that stops in another way than was told is
//! told again only when that asks something else of the person. What was told moves on
//! only once a message has gone, so news a run could not send, or a run
//! that ended before sending, is news again for the next run, and nothing
//! is told twice. Nothing is retried within a run. What was told belongs
//! to the command that told it: another channel or tool is told afresh.
//!
//! The command is called like a platform's tool: a scheduled run calls it
//! only as it last ran interactively, binary and arguments alike
//! (`creator-portal alert` has it read its key, which posts nothing, and
//! allows it), and one that timed
//! out is not called again until it has run there once more.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp, Zoned};
use pk_cli_core::CliError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::Config;
use crate::kept;
use crate::notice::{self, names, when, Notice};
pub(crate) use crate::notice::{escape, header, mrkdwn};
use crate::runner::{self, Build, Raw};
use crate::snapshot::{PlatformResult, UNCHECKED_RUNS};
use crate::store::{Known, Store};

pub const ALERT_TIMEOUT: Duration = if cfg!(test) {
    Duration::from_secs(2)
} else {
    Duration::from_secs(30)
};

/// The name the alert command a person allowed is kept under, beside the
/// platforms' binaries.
pub(crate) const BINARY_KEY: &str = "alert_command";

/// The most of an error kept for `status`.
const DETAIL_CHARS: usize = 300;

/// What the alerts last told, through which command, and the last attempt.
const TOLD_FILE: &str = "alerts-told.json";
const TOLD_SCHEMA: &str = "creator-portal-alerts-told/v1";

/// Each platform last told stopped, and the state it was told in. A
/// platform not in it was last told reading, or never mentioned.
type Told = BTreeMap<String, String>;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    /// The `alert_command` that told `stopped`. Another command (another
    /// channel, another tool) has been told nothing.
    #[serde(default)]
    command: Vec<String>,
    #[serde(default)]
    stopped: Told,
    #[serde(default)]
    last: Option<Attempt>,
}

/// A scheduled run's attempt to tell its news.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attempt {
    pub hour: String,
    pub platforms: Vec<String>,
    pub sent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// States in which a run did not read the platform.
pub fn stopped(state: &str) -> bool {
    matches!(
        state,
        "held"
            | "signin"
            | "blocked"
            | "missing"
            | "unavailable"
            | "timeout"
            | "failed"
            | "profile"
            | "account"
            | "unverified"
    )
}

/// One platform's news.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    pub platform: String,
    /// The state it stopped in, or `ok` when it reads again.
    pub state: String,
    /// For a stop, the hour of the first scheduled run in that state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// When its reads run next, where the result says so itself.
    #[serde(skip)]
    pub next_at: Option<String>,
}

/// What a scheduled run did about its news.
#[derive(Debug, Clone, Serialize)]
pub struct Sent {
    pub events: Vec<Event>,
    pub sent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The news in one run's results, against what was last `told`: each
/// platform stopped in a state it was not told in, and each told stopped
/// that reads again. A hold that follows a told timeout is the timeout's
/// own consequence, and a plain failure (or a tool that could not be
/// checked) after any told stop is the same
/// news: it still cannot be read, and asks nothing new of anyone. A
/// platform the run did not call (skipped, busy) is left as it was.
pub fn events(told: &Told, results: &[PlatformResult]) -> Vec<Event> {
    results
        .iter()
        .filter(|r| {
            let was = told.get(&r.platform).map(String::as_str);
            if stopped(&r.state) {
                was != Some(r.state.as_str())
                    && !(r.state == "held" && was == Some("timeout"))
                    && !(matches!(r.state.as_str(), "failed" | "unverified") && was.is_some())
            } else {
                r.state == "ok" && was.is_some()
            }
        })
        .map(|r| Event {
            platform: r.platform.clone(),
            state: r.state.clone(),
            since: None,
            detail: r.detail.clone().filter(|_| r.state != "ok"),
            next_at: r.next_at.clone(),
        })
        .collect()
}

/// The words the portal's pages use for a state.
pub(crate) fn label(state: &str) -> &str {
    match state {
        "ok" => "reads again",
        "held" => "Held for you",
        "signin" => "Sign-in needs renewing",
        "blocked" => "App blocked",
        "missing" => "CLI not installed",
        "unavailable" => "Not social/v1",
        "timeout" => "Timed out",
        "failed" => "Failed",
        "profile" => "Profile to set",
        "account" => "Profile is another account",
        "unchecked" => "Tool not checked yet",
        "unverified" => "Tool could not be checked",
        "never" => "No snapshot yet",
        other => other,
    }
}

/// What the words for an event need beside it.
#[derive(Debug, Clone, Default)]
struct Facts {
    /// The tool the platform is read through, by its own name.
    tool: String,
    last_ok: Option<Timestamp>,
    next: Option<Timestamp>,
}

/// What the store and the settings say about an event of the run of `hour`.
fn facts(cfg: &Config, store: &Store, hour: &str, e: &Event) -> Facts {
    let time = |t: Option<String>| t.and_then(|t| t.parse::<Timestamp>().ok());
    // The minute the scheduled snapshot runs at.
    let run = |h: Option<String>| {
        time(h).map(|t| t + SignedDuration::from_mins(i64::from(crate::schedule::SNAPSHOT.minute)))
    };
    let hourly = || crate::snapshot::later(hour, 1);
    match e.platform.as_str() {
        "website" => Facts {
            last_ok: time(crate::website::last(&store.dir).last_ok),
            next: run(hourly()),
            ..Facts::default()
        },
        "affiliate" => Facts {
            tool: tool_name(crate::affiliate::program(cfg)),
            last_ok: time(crate::affiliate::last(&store.dir).last_ok),
            next: None,
        },
        name => {
            let p = cfg.listed().into_iter().find(|p| p.name == name);
            let due = p.as_ref().and_then(|p| {
                let last = store.last_call_hour(name).ok().flatten()?;
                crate::snapshot::later(&last, cfg.every(p))
            });
            Facts {
                tool: p.map(|p| tool_name(&p.program)).unwrap_or_default(),
                last_ok: time(store.last_ok(name).ok().flatten()),
                // Hours compare as text: never earlier than the next run.
                next: run(e.next_at.clone().or_else(|| due.max(hourly()))),
            }
        }
    }
}

fn tool_name(program: &str) -> String {
    Path::new(program)
        .file_stem()
        .map_or_else(|| program.to_string(), |n| n.to_string_lossy().into_owned())
}

/// The events in words, one notice for the platforms that stopped the same
/// way through the same tool, and one for all that read again.
fn notices(events: &[(Event, Facts)], now: &Zoned) -> Vec<Notice> {
    let mut groups: Vec<Vec<&(Event, Facts)>> = Vec::new();
    for e in events {
        let same = |g: &&mut Vec<&(Event, Facts)>| {
            let first = g[0];
            first.0.state == e.0.state
                && extra_of(&first.0.platform).is_none()
                && extra_of(&e.0.platform).is_none()
                && (e.0.state == "ok" || (!e.1.tool.is_empty() && first.1.tool == e.1.tool))
        };
        match groups.iter_mut().find(same) {
            Some(g) => g.push(e),
            None => groups.push(vec![e]),
        }
    }
    groups.iter().map(|g| stop_words(g, now)).collect()
}

/// The platform whose reads beyond its posts an event is about.
fn extra_of(platform: &str) -> Option<&str> {
    platform.strip_suffix(crate::extra::SUFFIX)
}

/// One group in words: its events share a state and a tool.
fn stop_words(group: &[&(Event, Facts)], now: &Zoned) -> Notice {
    let (first, f) = group[0];
    let who = names(
        &group
            .iter()
            .map(|(e, _)| display_name(&e.platform))
            .collect::<Vec<_>>(),
    );
    let many = group.len() > 1;
    if first.state == "ok" {
        if let Some(name) = extra_of(&first.platform) {
            let name = display_name(name);
            return Notice::over(format!("{name} answers all of the portal's reads again"));
        }
        let verb = if many || first.platform == "website" {
            "are"
        } else {
            "is"
        };
        return Notice::over(format!("{who} {verb} updating again"));
    }
    let next = group.iter().filter_map(|(_, f)| f.next).min();
    let again = match next {
        Some(t) => format!("the portal tries again {}", when(t, now)),
        None => "the portal tries again at its next read".into(),
    };
    let last = group.iter().filter_map(|(_, f)| f.last_ok).min();
    let as_of = last.map_or("as they were".to_string(), |t| {
        format!("as they were {}", when(t, now))
    });
    let follows = "A message follows when it works.";
    if let Some(name) = extra_of(&first.platform) {
        let name = display_name(name);
        return Notice::problem(
            format!("{name} refused some reads"),
            format!("{name}'s posts and counts still update. Its level, contest, followers, comments and messages in the portal stay as last read."),
            format!("{again}. {follows} Nothing to do unless this lasts a day."),
        );
    }
    match first.platform.as_str() {
        "website" => return website_words(&first.state, &as_of, &again),
        "affiliate" => return affiliate_words(&first.state, &f.tool, &as_of),
        _ => {}
    }
    let tool = &f.tool;
    let its = if many { "Their" } else { "Its" };
    let stay = format!("{its} posts, views and followers in the portal stay {as_of}.");
    // Reads the platforms now, and lifts what holds them once they answer.
    let read: String = group
        .iter()
        .map(|(e, _)| format!(" --platform {}", e.platform))
        .collect();
    let read = format!("`creator-portal snapshot{read}`");
    let stopped = format!("{who} stopped updating");
    let (why, next) = match first.state.as_str() {
        // Only Meta's blocks are told apart (`platforms::app_blocked`).
        "blocked" => (
            "Meta has blocked the app the portal reads through.".to_string(),
            format!("{again}. Open developers.facebook.com/apps and confirm anything Meta asks for. {follows}"),
        ),
        "signin" => (
            "The sign-in has ended.".into(),
            format!("sign in to {who} again on the Mac. After that, {again}."),
        ),
        "held" => (
            format!("The Mac has to allow `{tool}` to use its saved sign-in."),
            format!("nothing is read until you run {read} on the Mac and choose Always Allow if it asks."),
        ),
        "timeout" => (
            "The read got no answer. The Mac is most likely waiting on a permission question.".into(),
            format!("nothing is read until you answer it: run {read} on the Mac and choose Always Allow if it asks."),
        ),
        "missing" => (
            format!("`{tool}`, which the portal reads through, is no longer installed on the Mac."),
            format!("install `{tool}` again. After that, {again}."),
        ),
        "unavailable" => (
            format!("The portal could not use what `{tool}` answered."),
            format!("{again}. If no message follows that it works, update `{tool}` on the Mac."),
        ),
        "unverified" => (
            format!("The Mac gave no answer when the portal checked `{tool}`, {UNCHECKED_RUNS} reads in a row. It may be overloaded."),
            format!("{again}. {follows} If none comes within a day, restart the Mac."),
        ),
        "profile" => (
            format!("`{tool}` does not know which account to use."),
            "the portal's Health card on the Mac says what to set.".into(),
        ),
        "account" => (
            format!("`{tool}` is set to another account than the one the portal has stored, so nothing was saved."),
            "the portal's Health card on the Mac says what to set.".into(),
        ),
        _ => (
            "The last read failed.".into(),
            format!("{again}. {follows} Nothing to do unless this lasts a day."),
        ),
    };
    Notice::problem(stopped, format!("{why} {stay}"), next)
}

fn website_words(state: &str, as_of: &str, again: &str) -> Notice {
    let (why, next) = match state {
        "signin" => (
            "The portal's Cloudflare token is missing or no longer accepted.",
            "store a new Cloudflare token on the Mac, then run `creator-portal website read`."
                .to_string(),
        ),
        "held" => (
            "The Mac has to allow the portal to use its Cloudflare token.",
            "run `creator-portal website read` on the Mac and choose Always Allow.".to_string(),
        ),
        _ => (
            "The last read failed.",
            format!(
                "{again}. A message follows when it works. Nothing to do unless this lasts a day."
            ),
        ),
    };
    Notice::problem(
        "Website visits stopped updating".into(),
        format!("{why} The visits in the portal stay {as_of}."),
        next,
    )
}

fn affiliate_words(state: &str, tool: &str, as_of: &str) -> Notice {
    let (why, next) = match state {
        "missing" => (
            format!("`{tool}`, which the portal reads through, is no longer installed on the Mac."),
            format!("install `{tool}` again. The next daily read picks up from there."),
        ),
        _ => (
            "Amazon changed the page the portal reads.".to_string(),
            format!(
                "`{tool}` needs an update. The daily read starts again once a new one is installed."
            ),
        ),
    };
    Notice::problem(
        "Amazon Associates stopped updating".into(),
        format!("{why} Clicks, orders and earnings in the portal stay {as_of}."),
        next,
    )
}

/// What a person allows by running `alert` interactively: the binary and
/// every argument, so a changed argument (another profile, which may read
/// another keychain item) is a command not yet run interactively.
fn approved_as(path: &Path, lead: &[String]) -> String {
    let all: Vec<String> = std::iter::once(path.display().to_string())
        .chain(lead.iter().cloned())
        .collect();
    serde_json::to_string(&all).expect("strings serialize")
}

/// Whether a scheduled run may call the program of a command setting.
#[derive(Debug, PartialEq)]
pub(crate) enum Approval {
    /// The setting is empty.
    NotSet,
    Allowed(PathBuf),
    /// Its program is not on the PATH.
    NotInstalled(String),
    /// This build, with these arguments, has not run interactively.
    NotAllowed(String),
    /// The store could not say.
    Unreadable(String),
}

/// Whether a scheduled run may call `cmd`, the setting kept under `key`.
pub(crate) fn approval(cmd: &[String], key: &str, store: &Store) -> Approval {
    let Some((program, lead)) = cmd.split_first() else {
        return Approval::NotSet;
    };
    let Some(path) = runner::resolve(program) else {
        return Approval::NotInstalled(format!("{program} is not installed"));
    };
    match store.known(key, &approved_as(&path, lead), &runner::build(&path)) {
        Err(e) => Approval::Unreadable(e.to_string()),
        Ok(Known::Unread(why)) => Approval::Unreadable(why),
        Ok(Known::Same) => Approval::Allowed(path),
        Ok(Known::Changed) => Approval::NotAllowed(format!(
            "this {key} (this build of {program}, with these arguments) has not run here \
             interactively yet; its first keychain read may ask for permission"
        )),
    }
}

/// The program of `cmd`, the setting kept under `key`, that a scheduled
/// run may call: none when it is not set, and the reason when it may not
/// be called (`allow_with` is the command that allows it interactively).
pub(crate) fn allowed(
    cmd: &[String],
    key: &str,
    allow_with: &str,
    store: &Store,
) -> Result<Option<PathBuf>, String> {
    match approval(cmd, key, store) {
        Approval::NotSet => Ok(None),
        Approval::Allowed(path) => Ok(Some(path)),
        Approval::NotInstalled(why) | Approval::Unreadable(why) => Err(why),
        Approval::NotAllowed(why) => Err(format!("{why}. Run `{allow_with}` interactively")),
    }
}

/// The command that allows the alert tool interactively.
pub(crate) const ALLOW_WITH: &str = "creator-portal alert";

/// The alert tool a scheduled run may call.
fn unattended(cfg: &Config, store: &Store) -> Result<Option<PathBuf>, String> {
    allowed(&cfg.alert_command, BINARY_KEY, ALLOW_WITH, store)
}

/// What the alerts last told through this `alert_command`, and why a
/// kept copy could not be read (then taken as nothing told, so a stop is
/// told again rather than not at all).
fn told(store: &Store, cfg: &Config) -> (Kept, Option<String>) {
    let path = store.dir.join(TOLD_FILE);
    let again = "the next alert a scheduled run attempts replaces it";
    let (mut kept, fault) = match kept::read(&path, "/schema", TOLD_SCHEMA, again) {
        Ok(None) => (Kept::default(), None),
        Ok(Some(v)) => match serde_json::from_value(v) {
            Ok(k) => (k, None),
            Err(e) => (Kept::default(), Some(kept::unusable(&path, e, again))),
        },
        Err(fault) => (Kept::default(), Some(fault.to_string())),
    };
    if kept.command != cfg.alert_command {
        kept.stopped.clear();
    }
    (kept, fault)
}

fn keep_told(store: &Store, k: &Kept) -> Result<(), CliError> {
    kept::write(
        &store.dir.join(TOLD_FILE),
        &json!({"schema": TOLD_SCHEMA, "command": k.command, "stopped": k.stopped, "last": k.last}),
    )
}

/// How a platform's name reads in a card's header.
pub(crate) fn display_name(platform: &str) -> String {
    match platform {
        "divoom" => "Divoom".into(),
        "instagram" => "Instagram".into(),
        "facebook" => "Facebook".into(),
        "threads" => "Threads".into(),
        "tiktok" => "TikTok".into(),
        "youtube" => "YouTube".into(),
        "website" => "Website visits".into(),
        "affiliate" => "Amazon Associates".into(),
        other => other.to_string(),
    }
}

/// An hour as Slack shows a date: in each reader's own time zone, with the
/// hour as given where a client cannot.
pub(crate) fn slack_date(hour: &str) -> String {
    match hour.parse::<jiff::Timestamp>() {
        Ok(t) => format!(
            "<!date^{}^{{date_short_pretty}} at {{time}}|{hour}>",
            t.as_second()
        ),
        Err(_) => escape(hour),
    }
}

/// The card `creator-portal alert <text>` sends.
fn test_blocks(text: &str) -> Value {
    json!([
        header("Creator portal: alerts reach this channel"),
        {"type": "section", "text": mrkdwn(escape(text))},
        {"type": "context", "elements": [mrkdwn("Sent by `creator-portal alert`".into())]},
    ])
}

/// Staged cards older than any call lasts: left by a call that never
/// returned (the portal stopped mid-call).
const STALE_CARDS: Duration = Duration::from_secs(600);
const CARD_PREFIX: &str = ".alert-blocks-";

/// Remove the staged cards in `dir` that a call left behind.
fn sweep_stale_cards(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if !e.file_name().to_string_lossy().starts_with(CARD_PREFIX) {
            continue;
        }
        let age = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a > STALE_CARDS) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Run the alert tool once with `text` last, and `blocks`, when given, as
/// its standard input through a file in `dir` removed afterwards. A card
/// that cannot be staged is left out and the text goes alone, said in the
/// note returned. The error says why the call failed, and whether it ran
/// out of time.
pub(crate) fn call(
    path: &Path,
    lead: &[String],
    text: &str,
    blocks: Option<&Value>,
    dir: &Path,
) -> Result<Option<String>, (String, bool)> {
    let mut args = lead.to_vec();
    args.push(text.to_string());
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let input = dir.join(format!("{CARD_PREFIX}{}.json", std::process::id()));
    let mut skipped = None;
    let stdin = match blocks {
        None => std::process::Stdio::null(),
        Some(b) => {
            sweep_stale_cards(dir);
            let opened =
                std::fs::write(&input, b.to_string()).and_then(|_| std::fs::File::open(&input));
            match opened {
                Ok(f) => f.into(),
                Err(e) => {
                    let _ = std::fs::remove_file(&input);
                    skipped = Some(format!(
                        "sent as text alone: the card could not be staged in {}: {e}",
                        dir.display()
                    ));
                    std::process::Stdio::null()
                }
            }
        }
    };
    let ran = runner::run_raw_from(path, &args, stdin, ALERT_TIMEOUT);
    if blocks.is_some() {
        let _ = std::fs::remove_file(&input);
    }
    match ran {
        Raw::Exited { code: Some(0), .. } => Ok(skipped),
        Raw::Exited {
            code,
            stdout,
            stderr,
        } => {
            let code = code.map_or("on a signal".to_string(), |c| format!("{c}"));
            let said = [stderr, stdout]
                .iter()
                .find_map(|s| {
                    s.lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .map(str::trim)
                        .map(String::from)
                })
                .unwrap_or_default();
            Err((format!("{name} exited {code}: {said}"), false))
        }
        Raw::TimedOut(d) => Err((format!("{name} gave no answer in {} s", d.as_secs()), true)),
        Raw::Missing(p) => Err((format!("{p} is not installed"), false)),
        Raw::CouldNotStart(e) => Err((format!("{name} could not start: {e}"), false)),
    }
}

/// After a scheduled run (its results already recorded): send its news in
/// one call, when there is some and an `alert_command` is set, and move
/// what was told on once it has gone. Never an error: what went wrong is
/// in the result.
pub fn after_run(
    cfg: &Config,
    store: &Store,
    hour: &str,
    results: &[PlatformResult],
) -> Option<Sent> {
    if cfg.alert_command.is_empty() {
        return None;
    }
    let (mut kept, unreadable) = told(store, cfg);
    let mut news = events(&kept.stopped, results);
    if news.is_empty() {
        return unreadable.map(|u| Sent {
            events: news,
            sent: false,
            error: Some(u),
        });
    }
    for e in news.iter_mut().filter(|e| e.state != "ok") {
        e.since = store.stopped_since(&e.platform, &e.state).ok().flatten();
    }
    let told_now: Vec<(Event, Facts)> = news
        .iter()
        .map(|e| (e.clone(), facts(cfg, store, hour, e)))
        .collect();
    let words = notices(&told_now, &Zoned::now());
    let mut notes: Vec<String> = unreadable.into_iter().collect();
    let sent = match unattended(cfg, store) {
        Ok(Some(path)) => match call(
            &path,
            &cfg.alert_command[1..],
            &notice::text(&words),
            cfg.alert_blocks.then(|| notice::blocks(&words)).as_ref(),
            &store.dir,
        ) {
            Ok(skipped) => {
                notes.extend(skipped);
                true
            }
            Err((why, timed_out)) => {
                notes.push(why);
                if timed_out {
                    // Most likely a dialog waiting for a person: no more
                    // unattended calls until one runs it interactively.
                    let _ = store.forget_binary(BINARY_KEY);
                    notes.push(
                        "scheduled runs send no alert until `creator-portal alert` runs interactively"
                            .into(),
                    );
                }
                false
            }
        },
        Ok(None) => return None,
        Err(why) => {
            notes.push(why);
            false
        }
    };
    if sent {
        for e in &news {
            if e.state == "ok" {
                kept.stopped.remove(&e.platform);
            } else {
                kept.stopped.insert(e.platform.clone(), e.state.clone());
            }
        }
    }
    let error = (!notes.is_empty()).then(|| notes.join("; "));
    kept.command = cfg.alert_command.clone();
    kept.last = Some(Attempt {
        hour: hour.to_string(),
        platforms: news.iter().map(|e| e.platform.clone()).collect(),
        sent,
        error: error
            .as_ref()
            .map(|e| e.chars().take(DETAIL_CHARS).collect()),
    });
    let mut error = error;
    if let Err(e) = keep_told(store, &kept) {
        let what = if sent {
            "what was sent could not be kept, so it may be sent again"
        } else {
            "this attempt could not be kept for `status`"
        };
        let note = format!("{what}: {e}");
        error = Some(error.map_or(note.clone(), |x| format!("{x}; {note}")));
    }
    Some(Sent {
        events: news,
        sent,
        error,
    })
}

/// Send `text` (and `blocks`, when the cards are on) through the alert
/// command as a scheduled run may: only the build allowed interactively,
/// and after a timeout none until it runs there again. `Ok(None)` when no
/// command is set; `Ok(Some(notes))` once it has gone.
pub(crate) fn send_unattended(
    cfg: &Config,
    store: &Store,
    text: &str,
    blocks: Option<&Value>,
) -> Result<Option<Vec<String>>, String> {
    let path = match unattended(cfg, store)? {
        Some(p) => p,
        None => return Ok(None),
    };
    let blocks = blocks.filter(|_| cfg.alert_blocks);
    match call(&path, &cfg.alert_command[1..], text, blocks, &store.dir) {
        Ok(skipped) => Ok(Some(skipped.into_iter().collect())),
        Err((why, timed_out)) => {
            if timed_out {
                let _ = store.forget_binary(BINARY_KEY);
                return Err(format!(
                    "{why}; scheduled runs send no alert until `creator-portal alert` runs interactively"
                ));
            }
            Err(why)
        }
    }
}

/// The flags of a family tool that say which key it reads.
const KEY_FLAGS: [&str; 2] = ["--profile", "--backend"];
const KEY_SWITCHES: [&str; 2] = ["--as-user", "--as-bot"];

/// Those of `lead`'s arguments that say which key the tool reads.
fn key_args(lead: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = lead.iter();
    while let Some(a) = it.next() {
        if KEY_FLAGS.contains(&a.as_str()) {
            out.push(a.clone());
            out.extend(it.next().cloned());
        } else if KEY_SWITCHES.contains(&a.as_str())
            || KEY_FLAGS.iter().any(|f| a.starts_with(&format!("{f}=")))
        {
            out.push(a.clone());
        }
    }
    out
}

/// `creator-portal alert`, interactively: have the alert tool read its key
/// (`auth key`, which may ask, and posts nothing), and once this build may
/// read it without asking, let scheduled runs call this command.
pub fn allow(cfg: &Config, store: &Store) -> Result<PathBuf, CliError> {
    let Some((program, lead)) = cfg.alert_command.split_first() else {
        return Err(not_set(BINARY_KEY));
    };
    let path = runner::resolve(program)
        .ok_or_else(|| CliError::NotFound(format!("{program} is not installed")))?;
    let (build, hash) = readable(&path)?;
    crate::snapshot::key_reads_for_good(&path, &key_args(lead), hash.as_deref()).map_err(
        |why| {
            CliError::Other(format!("{program} is not allowed: {why}")).with_remedy(
                "choose Always Allow when the keychain asks; for a tool with no `auth key`, `creator-portal alert \"<text>\"` allows it by sending that text",
            )
        },
    )?;
    store.accept_build(BINARY_KEY, &approved_as(&path, lead), &build)?;
    Ok(path)
}

/// The build at `path` and its hash, or why it cannot be allowed now.
fn readable(path: &Path) -> Result<(Build, Option<String>), CliError> {
    let build = runner::build(path);
    match build.hash.clone() {
        Ok(hash) => Ok((build, hash)),
        Err(why) => Err(CliError::Other(format!("not allowed: {why}")).with_remedy("try again")),
    }
}

fn not_set(key: &str) -> CliError {
    CliError::Usage(format!(
        "no {key}: `creator-portal config set {key} <program>,<argument>,…` \
         (the message is added as the last argument)"
    ))
}

/// `creator-portal alert <text>`, interactively: send `text` now, and once it
/// has gone, let scheduled runs call this command. Returns the program,
/// and a note when the card was left out.
pub fn send_now(
    cfg: &Config,
    store: &Store,
    text: &str,
) -> Result<(PathBuf, Option<String>), CliError> {
    let card = cfg.alert_blocks.then(|| test_blocks(text));
    send_and_allow(&cfg.alert_command, BINARY_KEY, store, text, card.as_ref())
}

/// Interactive: send `text` (and `blocks`) through `cmd`, the setting
/// kept under `key`, and once it has gone let scheduled runs call that
/// exact command. Returns the program, and a note when the card was left
/// out.
pub(crate) fn send_and_allow(
    cmd: &[String],
    key: &str,
    store: &Store,
    text: &str,
    blocks: Option<&Value>,
) -> Result<(PathBuf, Option<String>), CliError> {
    let Some((program, lead)) = cmd.split_first() else {
        return Err(not_set(key));
    };
    let path = runner::resolve(program)
        .ok_or_else(|| CliError::NotFound(format!("{program} is not installed")))?;
    // Before anything is posted: one that cannot be read is not allowed.
    let (build, _) = readable(&path)?;
    let skipped =
        call(&path, lead, text, blocks, &store.dir).map_err(|(why, _)| CliError::Upstream(why))?;
    store.accept_build(key, &approved_as(&path, lead), &build)?;
    Ok((path, skipped))
}

/// For `status`: the alert tool, whether a scheduled run may call it,
/// which platforms it last told stopped, and its last attempt.
pub fn status(cfg: &Config, store: &Store) -> Option<Value> {
    let program = cfg.alert_command.first()?;
    let r = unattended(cfg, store);
    let (kept, unreadable) = told(store, cfg);
    Some(
        json!({"program": program, "ready": r.is_ok(), "detail": r.err(),
                "told_stopped": kept.stopped, "last": kept.last, "told_error": unreadable}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(platform: &str, state: &str, detail: Option<&str>) -> PlatformResult {
        PlatformResult {
            platform: platform.into(),
            state: state.into(),
            detail: detail.map(String::from),
            mode: None,
            cli_version: None,
            posts: None,
            warnings: vec![],
            next_at: None,
            extra: None,
        }
    }

    #[test]
    fn news_is_a_platform_stopping_in_a_state_not_told_or_reading_again_after_one() {
        let told: Told = [
            ("instagram", "blocked"),
            ("threads", "timeout"),
            ("tiktok", "failed"),
            ("youtube", "signin"),
            ("facebook", "failed"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let results = [
            result("divoom", "failed", Some("the service answered 503")),
            result("instagram", "blocked", Some("still blocked")),
            result("facebook", "busy", None),
            result("threads", "held", Some("a dialog, most likely")),
            result("tiktok", "ok", None),
            result("youtube", "blocked", Some("now blocked")),
            result("example", "ok", None),
            result("other", "skipped", Some("stored")),
        ];
        let got = events(&told, &results);
        let names: Vec<(&str, &str)> = got
            .iter()
            .map(|e| (e.platform.as_str(), e.state.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("divoom", "failed"),
                ("tiktok", "ok"),
                ("youtube", "blocked")
            ]
        );
        assert_eq!(got[0].detail.as_deref(), Some("the service answered 503"));
        assert_eq!(got[1].detail, None, "reading again needs no detail");
    }

    const NOW: &str = "2001-03-10T15:07:30-05:00[America/New_York]";

    fn event(platform: &str, state: &str, tool: &str) -> (Event, Facts) {
        let at = |t: &str| Some(t.parse::<Timestamp>().unwrap());
        (
            Event {
                platform: platform.into(),
                state: state.into(),
                since: None,
                detail: Some("exit 3: answered 400 (code 200, subcode 5)".into()),
                next_at: None,
            },
            Facts {
                tool: tool.into(),
                last_ok: at("2001-03-10T14:07:00Z"),
                next: at("2001-03-11T02:07:00Z"),
            },
        )
    }

    fn said(events: &[(Event, Facts)]) -> Vec<Notice> {
        notices(events, &NOW.parse().unwrap())
    }

    #[test]
    fn platforms_stopped_by_one_cause_are_one_notice_in_plain_words() {
        let n = said(&[
            event("instagram", "blocked", "meta"),
            event("youtube", "failed", "youtube"),
            event("facebook", "blocked", "meta"),
            event("tiktok", "ok", "tiktok"),
            event("threads", "blocked", "meta"),
            event("website", "ok", ""),
        ]);
        assert_eq!(n.len(), 3);
        assert_eq!(
            notice::text(&n[..1]),
            "Creator portal: Instagram, Facebook and Threads stopped updating.\n\
             Meta has blocked the app the portal reads through. Their posts, views and followers in the portal stay as they were today at 9:07 AM.\n\
             Next: the portal tries again today at 9:07 PM. Open developers.facebook.com/apps and confirm anything Meta asks for. A message follows when it works."
        );
        assert_eq!(n[1].title, "YouTube stopped updating");
        assert_eq!(
            notice::text(&n[2..]),
            "Creator portal: TikTok and Website visits are updating again."
        );
        let n = said(&[
            event("website", "ok", ""),
            event("divoom extra reads", "ok", ""),
        ]);
        assert_eq!(n[0].title, "Website visits are updating again");
        assert_eq!(n[1].title, "Divoom answers all of the portal's reads again");
    }

    #[test]
    fn every_stop_says_what_it_affects_and_what_happens_next_without_the_tool_s_words() {
        for state in [
            "held",
            "signin",
            "blocked",
            "missing",
            "unavailable",
            "timeout",
            "failed",
            "profile",
            "account",
            "unverified",
        ] {
            assert!(stopped(state));
            for name in ["threads", "website", "affiliate", "divoom extra reads"] {
                let n = said(&[event(name, state, "meta")]);
                assert!(!n[0].affects.is_empty() && !n[0].next.is_empty());
                let t = notice::text(&n);
                for raw in ["exit", "code", "400", "social/v1", "T14:07", "extra reads"] {
                    assert!(!t.contains(raw), "{name} {state} has {raw}: {t}");
                }
            }
        }
        let n = said(&[
            event("instagram", "held", "meta"),
            event("threads", "held", "meta"),
        ]);
        assert!(n[0]
            .next
            .contains("`creator-portal snapshot --platform instagram --platform threads`"));
    }

    #[test]
    fn the_facts_come_from_the_store_and_the_pace() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(d.path()).unwrap();
        let cfg = Config::default();
        let hour = "2001-03-10T20:00:00Z";
        let run = |hour: &str, state: &str| {
            store
                .record_run(&crate::store::RunRecord {
                    platform: "threads".into(),
                    hour: hour.into(),
                    started_at: hour.into(),
                    finished_at: hour.replace(":00:00Z", ":07:40Z"),
                    state: state.into(),
                    detail: None,
                    cli_version: None,
                    mode: None,
                    posts: None,
                    scheduled: true,
                })
                .unwrap()
        };
        run("2001-03-10T14:00:00Z", "ok");
        run(hour, "blocked");
        let (e, _) = event("threads", "blocked", "");
        let f = facts(&cfg, &store, hour, &e);
        let said = |t: Option<Timestamp>| t.unwrap().to_string();
        assert_eq!(f.tool, "meta");
        assert_eq!(said(f.last_ok), "2001-03-10T14:07:40Z");
        assert_eq!(
            said(f.next),
            "2001-03-11T02:07:00Z",
            "six hours on, at minute 7"
        );
        // A platform never called is due at the next run; a time the result
        // gave itself stands.
        let (mut e, _) = event("youtube", "missing", "");
        assert_eq!(
            said(facts(&cfg, &store, hour, &e).next),
            "2001-03-10T21:07:00Z"
        );
        e.next_at = Some("2001-03-11T00:00:00Z".into());
        assert_eq!(
            said(facts(&cfg, &store, hour, &e).next),
            "2001-03-11T00:07:00Z"
        );
    }

    #[test]
    fn a_plain_failure_after_a_told_stop_is_no_news() {
        let told: Told = [("threads".to_string(), "blocked".to_string())].into();
        assert!(events(&told, &[result("threads", "failed", None)]).is_empty());
        assert!(events(&told, &[result("threads", "unverified", None)]).is_empty());
        assert!(events(&Told::new(), &[result("threads", "unchecked", None)]).is_empty());
        assert_eq!(events(&told, &[result("threads", "signin", None)]).len(), 1);
        assert_eq!(events(&told, &[result("threads", "ok", None)]).len(), 1);
    }

    #[test]
    fn a_tool_whose_signature_cannot_be_read_is_neither_allowed_nor_posted_through() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(&d.path().join("data")).unwrap();
        let tool = script(d.path(), r#"echo "$*" >> "$0.sent""#);
        let posted = || PathBuf::from(format!("{}.sent", tool.display())).exists();
        let mut cfg = Config::default();
        cfg.set("alert_command", &tool.display().to_string())
            .unwrap();
        let slow = tool.with_extension("no-answer");
        std::fs::write(&slow, "").unwrap();
        for e in [
            send_now(&cfg, &store, "a text").unwrap_err(),
            allow(&cfg, &store).unwrap_err(),
        ] {
            assert!(e.to_string().contains("codesign gave no answer"), "{e}");
        }
        assert!(!posted());
        let approval = || approval(&cfg.alert_command, BINARY_KEY, &store);
        assert!(matches!(approval(), Approval::Unreadable(_)));

        // Once allowed, the same file stays allowed while it cannot be read.
        std::fs::remove_file(&slow).unwrap();
        assert!(matches!(approval(), Approval::NotAllowed(_)));
        send_now(&cfg, &store, "a text").unwrap();
        assert!(posted());
        std::fs::write(&slow, "").unwrap();
        assert!(matches!(approval(), Approval::Allowed(_)));
    }

    #[test]
    fn allowing_the_tool_has_it_read_its_key_and_posts_nothing() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(&d.path().join("data")).unwrap();
        let grant = |g: &str| {
            script(
                d.path(),
                &format!(
                    r#"echo "$*" >> "$0.calls"
[ "$1 $2" = "auth key" ] || exit 2
echo '{{"schema":"auth-key/v1","read":true,"outcome":"read","grant":"{g}"}}'"#
                ),
            )
        };
        let tool = grant("once");
        let mut cfg = Config::default();
        assert_eq!(allow(&cfg, &store).unwrap_err().exit_code(), 2);
        cfg.set(
            "alert_command",
            &format!("{},--profile,studio,messages,send,alerts", tool.display()),
        )
        .unwrap();
        let e = allow(&cfg, &store).unwrap_err().to_string();
        assert!(e.contains("grant once"), "{e}");
        assert!(unattended(&cfg, &store).is_err(), "not allowed for good");
        grant("always");
        allow(&cfg, &store).unwrap();
        assert!(unattended(&cfg, &store).unwrap().is_some());
        let calls = std::fs::read_to_string(format!("{}.calls", tool.display())).unwrap();
        assert_eq!(calls, "auth key --json --profile studio\n".repeat(2));

        // A tool with no `auth key` is allowed by sending a text.
        script(d.path(), "exit 2");
        let e = allow(&cfg, &store).unwrap_err().to_string();
        assert!(e.contains("creator-portal alert \"<text>\""), "{e}");
    }

    fn script(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("notify");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    #[test]
    fn a_card_that_cannot_be_staged_leaves_the_text_to_go_alone() {
        let d = tempfile::tempdir().unwrap();
        let tool = script(
            d.path(),
            r#"cat > "$0.stdin"; for a; do last=$a; done; printf '%s' "$last" > "$0.text""#,
        );
        let nowhere = d.path().join("no-such-directory");
        let note = call(&tool, &[], "the text", Some(&json!([])), &nowhere).unwrap();
        assert!(note
            .unwrap()
            .starts_with("sent as text alone: the card could not be staged"));
        let read =
            |ext: &str| std::fs::read_to_string(format!("{}.{ext}", tool.display())).unwrap();
        assert_eq!(read("text"), "the text");
        assert_eq!(read("stdin"), "", "no card on its input");
    }

    #[test]
    fn a_card_left_behind_by_a_call_that_never_returned_is_swept() {
        let d = tempfile::tempdir().unwrap();
        let old = d.path().join(format!("{CARD_PREFIX}1.json"));
        let fresh = d.path().join(format!("{CARD_PREFIX}2.json"));
        let other = d.path().join("alerts-told.json");
        for p in [&old, &fresh, &other] {
            std::fs::write(p, "[]").unwrap();
        }
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
        for p in [&old, &other] {
            std::fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(hour_ago)
                .unwrap();
        }
        sweep_stale_cards(d.path());
        assert!(!old.exists());
        assert!(fresh.exists(), "a call may be using it");
        assert!(other.exists(), "only staged cards");
    }
}
