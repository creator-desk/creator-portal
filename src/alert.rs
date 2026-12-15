//! Telling the owner, away from the screen, that a scheduled snapshot
//! stopped reading a platform, or reads it again.
//!
//! Each scheduled run compares every platform it called with what the
//! alerts last told: a platform that stopped in a state not yet told, and
//! one told stopped that reads again, are news. The configured
//! `alert_command` (a program, then its arguments) is run at most once per
//! scheduled run, and only for a run with news, with the message as its
//! last argument, for at most [`ALERT_TIMEOUT`]. What was told moves on
//! only once a message has gone, so news a run could not send, or a run
//! that ended before sending, is news again for the next run, and nothing
//! is told twice. Nothing is retried within a run. What was told belongs
//! to the command that told it: another channel or tool is told afresh.
//!
//! The command is called like a platform's tool: a scheduled run calls it
//! only as it last ran at the screen, binary and arguments alike
//! (`creator-portal alert` sends a test and allows it), and one that timed
//! out is not called again until it has run there once more.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pk_cli_core::CliError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::Config;
use crate::kept;
use crate::runner::{self, Raw};
use crate::snapshot::PlatformResult;
use crate::store::Store;

pub const ALERT_TIMEOUT: Duration = if cfg!(test) {
    Duration::from_secs(2)
} else {
    Duration::from_secs(30)
};

/// The name the alert command a person allowed is kept under, beside the
/// platforms' binaries.
pub(crate) const BINARY_KEY: &str = "alert_command";

/// The most of a tool's own message an alert quotes.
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
/// own consequence. A platform the run did not call (skipped, busy) is
/// left as it was.
pub fn events(told: &Told, results: &[PlatformResult]) -> Vec<Event> {
    results
        .iter()
        .filter(|r| {
            let was = told.get(&r.platform).map(String::as_str);
            if stopped(&r.state) {
                was != Some(r.state.as_str()) && !(r.state == "held" && was == Some("timeout"))
            } else {
                r.state == "ok" && was.is_some()
            }
        })
        .map(|r| Event {
            platform: r.platform.clone(),
            state: r.state.clone(),
            since: None,
            detail: r.detail.clone().filter(|_| r.state != "ok"),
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
        "never" => "No snapshot yet",
        other => other,
    }
}

/// The alert's text: the run's hour, then a line for each platform, with
/// the hour a stop began when that was an earlier run.
pub fn message(hour: &str, events: &[Event]) -> String {
    let mut text = format!("creator-portal, scheduled snapshot of {hour}:");
    for e in events {
        text.push_str(&format!("\n{}: {}", e.platform, label(&e.state)));
        if let Some(since) = e.since.as_deref().filter(|s| *s != hour) {
            text.push_str(&format!(" since {since}"));
        }
        if let Some(d) = &e.detail {
            let clipped: String = d.chars().take(DETAIL_CHARS).collect();
            let more = if clipped.len() < d.len() { "…" } else { "" };
            text.push_str(&format!(" ({clipped}{more})"));
        }
    }
    text
}

/// What a person allows by running `alert` at the screen: the binary and
/// every argument, so a changed argument (another profile, which may read
/// another keychain item) is a command not yet run at the screen.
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
    /// This build, with these arguments, has not run at the screen.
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
    let hash = match runner::read_cdhash(&path) {
        Ok(h) => h,
        Err(e) => return Approval::Unreadable(e),
    };
    match store.accepted_binary(key) {
        Err(e) => Approval::Unreadable(e.to_string()),
        Ok(Some((c, kept))) if c == approved_as(&path, lead) && kept == hash => {
            Approval::Allowed(path)
        }
        Ok(_) => Approval::NotAllowed(format!(
            "this {key} (this build of {program}, with these arguments) has not run here at the \
             screen yet; its first keychain read may ask for permission"
        )),
    }
}

/// The program of `cmd`, the setting kept under `key`, that a scheduled
/// run may call: none when it is not set, and the reason when it may not
/// be called (`allow_with` is the command that allows it at the screen).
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
        Approval::NotAllowed(why) => Err(format!("{why}. Run `{allow_with}` at the screen")),
    }
}

/// The command that allows the alert tool at the screen.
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

/// The most platforms one message gives a card; the text names them all.
const MAX_CARDS: usize = 10;

/// How a platform's name reads in a card's header.
pub(crate) fn display_name(platform: &str) -> String {
    match platform {
        "divoom" => "Divoom".into(),
        "instagram" => "Instagram".into(),
        "facebook" => "Facebook".into(),
        "threads" => "Threads".into(),
        "tiktok" => "TikTok".into(),
        "youtube" => "YouTube".into(),
        "website" => "The website".into(),
        "affiliate" => "Amazon Associates".into(),
        other => other.to_string(),
    }
}

/// Text from elsewhere, safe in Slack's mrkdwn.
pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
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

pub(crate) fn header(text: &str) -> Value {
    json!({"type": "header", "text": {"type": "plain_text", "text": text, "emoji": true}})
}

pub(crate) fn mrkdwn(text: String) -> Value {
    json!({"type": "mrkdwn", "text": text})
}

/// The alert as Slack Block Kit: a card per platform, a header saying it
/// stopped or reads again, its state and since when, and the tool's
/// message; then the snapshot's hour.
pub fn blocks(hour: &str, events: &[Event]) -> Value {
    let mut out: Vec<Value> = Vec::new();
    for (i, e) in events.iter().take(MAX_CARDS).enumerate() {
        if i > 0 {
            out.push(json!({"type": "divider"}));
        }
        let name = display_name(&e.platform);
        if e.state == "ok" {
            out.push(header(&format!("Creator portal: {name} reads again")));
            continue;
        }
        out.push(header(&format!("Creator portal: {name} stopped")));
        let since = e.since.as_deref().unwrap_or(hour);
        out.push(json!({"type": "section", "fields": [
            mrkdwn(format!("*State*\n{}", label(&e.state))),
            mrkdwn(format!("*Since*\n{}", slack_date(since))),
        ]}));
        if let Some(d) = &e.detail {
            let clipped: String = d.chars().take(DETAIL_CHARS).collect();
            let more = if clipped.len() < d.len() { "…" } else { "" };
            out.push(json!({"type": "section",
                "text": mrkdwn(format!("*Tool's message*\n{}{more}", escape(&clipped)))}));
        }
    }
    if events.len() > MAX_CARDS {
        let rest: Vec<String> = events[MAX_CARDS..]
            .iter()
            .map(|e| format!("{} ({})", display_name(&e.platform), label(&e.state)))
            .collect();
        out.push(json!({"type": "section",
            "text": mrkdwn(format!("*Also*\n{}", escape(&rest.join(", "))))}));
    }
    out.push(json!({"type": "context", "elements": [
        mrkdwn(format!("Scheduled snapshot of {}", slack_date(hour))),
    ]}));
    Value::Array(out)
}

/// The card `creator-portal alert` sends.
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
    let mut notes: Vec<String> = unreadable.into_iter().collect();
    let sent = match unattended(cfg, store) {
        Ok(Some(path)) => match call(
            &path,
            &cfg.alert_command[1..],
            &message(hour, &news),
            cfg.alert_blocks.then(|| blocks(hour, &news)).as_ref(),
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
                    // unattended calls until one runs it at the screen.
                    let _ = store.forget_binary(BINARY_KEY);
                    notes.push(
                        "scheduled runs send no alert until `creator-portal alert` runs at the screen"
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
/// command as a scheduled run may: only the build allowed at the screen,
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
                    "{why}; scheduled runs send no alert until `creator-portal alert` runs at the screen"
                ));
            }
            Err(why)
        }
    }
}

/// `creator-portal alert`, at the screen: send `text` now, and once it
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

/// At the screen: send `text` (and `blocks`) through `cmd`, the setting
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
        return Err(CliError::Usage(format!(
            "no {key}: `creator-portal config set {key} <program>,<argument>,…` \
             (the message is added as the last argument)"
        )));
    };
    let path = runner::resolve(program)
        .ok_or_else(|| CliError::NotFound(format!("{program} is not installed")))?;
    let skipped =
        call(&path, lead, text, blocks, &store.dir).map_err(|(why, _)| CliError::Upstream(why))?;
    store.accept_binary(
        key,
        &approved_as(&path, lead),
        runner::cdhash(&path).as_deref(),
    )?;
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

    #[test]
    fn a_card_per_platform_with_its_state_since_when_and_the_tool_s_words() {
        let hour = "2026-01-01T00:00:00Z";
        let secs = |h: &str| h.parse::<jiff::Timestamp>().unwrap().as_second();
        let b = blocks(
            hour,
            &[
                Event {
                    platform: "instagram".into(),
                    state: "blocked".into(),
                    since: Some("2025-12-31T21:00:00Z".into()),
                    detail: Some("code <200> & more".into()),
                },
                Event {
                    platform: "tiktok".into(),
                    state: "ok".into(),
                    since: None,
                    detail: None,
                },
            ],
        );
        let types: Vec<&str> = b
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            types,
            ["header", "section", "section", "divider", "header", "context"]
        );
        assert_eq!(b[0]["text"]["text"], "Creator portal: Instagram stopped");
        assert_eq!(b[1]["fields"][0]["text"], "*State*\nApp blocked");
        assert_eq!(
            b[1]["fields"][1]["text"],
            format!(
                "*Since*\n<!date^{}^{{date_short_pretty}} at {{time}}|2025-12-31T21:00:00Z>",
                // Three hours before the hour.
                secs(hour) - 3 * 3600
            )
        );
        assert_eq!(
            b[2]["text"]["text"],
            "*Tool's message*\ncode &lt;200&gt; &amp; more"
        );
        assert_eq!(b[4]["text"]["text"], "Creator portal: TikTok reads again");
        assert_eq!(
            b[5]["elements"][0]["text"],
            format!(
                "Scheduled snapshot of <!date^{}^{{date_short_pretty}} at {{time}}|{hour}>",
                secs(hour)
            )
        );
    }

    #[test]
    fn untrusted_words_are_clipped_and_escaped_and_an_hour_that_does_not_parse_stays_text() {
        let long = "é<".repeat(DETAIL_CHARS);
        let b = blocks(
            "2026-01-01T00:00:00Z",
            &[Event {
                platform: "youtube".into(),
                state: "failed".into(),
                since: Some("not an hour <x>".into()),
                detail: Some(long.clone()),
            }],
        );
        let since = b[1]["fields"][1]["text"].as_str().unwrap();
        assert_eq!(since, "*Since*\nnot an hour &lt;x&gt;");
        let words = b[2]["text"]["text"].as_str().unwrap();
        let first: String = long.chars().take(DETAIL_CHARS).collect();
        assert_eq!(words, format!("*Tool's message*\n{}…", escape(&first)));
        let short = blocks(
            "2026-01-01T00:00:00Z",
            &[Event {
                platform: "youtube".into(),
                state: "failed".into(),
                since: None,
                detail: Some("é".repeat(DETAIL_CHARS)),
            }],
        );
        assert!(
            !short[2]["text"]["text"].as_str().unwrap().ends_with('…'),
            "exactly the limit is not clipped"
        );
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

    #[test]
    fn many_platforms_beyond_the_cards_are_named_together() {
        let many: Vec<Event> = (0..MAX_CARDS + 2)
            .map(|i| Event {
                platform: format!("example{i}"),
                state: "failed".into(),
                since: None,
                detail: None,
            })
            .collect();
        let b = blocks("2026-01-01T00:00:00Z", &many);
        let b = b.as_array().unwrap();
        assert!(b.len() <= 50, "Slack takes at most 50 blocks: {}", b.len());
        assert_eq!(
            b[b.len() - 2]["text"]["text"],
            format!(
                "*Also*\nexample{} (Failed), example{} (Failed)",
                MAX_CARDS,
                MAX_CARDS + 1
            )
        );
    }

    #[test]
    fn the_message_names_each_platform_in_the_pages_words_and_when_a_stop_began() {
        let event =
            |platform: &str, state: &str, since: Option<&str>, detail: Option<String>| Event {
                platform: platform.into(),
                state: state.into(),
                since: since.map(String::from),
                detail,
            };
        let hour = "2026-01-01T00:00:00Z";
        let text = message(
            hour,
            &[
                event(
                    "instagram",
                    "blocked",
                    Some(hour),
                    Some("the app is blocked".into()),
                ),
                event(
                    "youtube",
                    "failed",
                    None,
                    Some("x".repeat(DETAIL_CHARS + 50)),
                ),
                event(
                    "threads",
                    "signin",
                    Some("2025-12-31T21:00:00Z"),
                    Some("signed out".into()),
                ),
                event("tiktok", "ok", None, None),
            ],
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "creator-portal, scheduled snapshot of 2026-01-01T00:00:00Z:",
                "instagram: App blocked (the app is blocked)",
                &format!("youtube: Failed ({}…)", "x".repeat(DETAIL_CHARS)),
                "threads: Sign-in needs renewing since 2025-12-31T21:00:00Z (signed out)",
                "tiktok: reads again",
            ]
        );
    }
}
