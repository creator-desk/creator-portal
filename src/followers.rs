//! A daily card of each platform's followers: the count at its latest
//! reading, and the change over one day and over seven, from the store.
//!
//! The first scheduled run at or after `followers_hour` (local time, 20 by
//! default) each day sends it once through `followers_command`, the way
//! the alerts go (`alert.rs`): only a command that has run at the screen
//! (`creator-portal followers --send`), one call per run at most, and a
//! failure never fails the run. A failed send is tried by the next
//! scheduled run that day. A day on which no platform's count changed over
//! the day sends nothing. A card sent at the screen from that hour on is
//! the day's card.
//!
//! A change compares two real readings: the latest, and the newest one a
//! day (or seven) before it, no further back than the platform's pace plus
//! two hours. With none there, or a count the platform did not report, the
//! change is a dash: nothing is filled in.

use std::path::Path;
use std::time::Duration;

use pk_cli_core::CliError;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::alert;
use crate::config::Config;
use crate::kept;
use crate::runner::FileLock;
use crate::store::{hour_of, Store};

/// The local hour the card goes at, unless `followers_hour` says otherwise.
pub const DEFAULT_HOUR: u8 = 20;

/// The name the allowed command is kept under, beside the platforms'.
const KEY: &str = "followers_command";
pub(crate) const ALLOW_WITH: &str = "creator-portal followers --send";

/// Which day the card last went (or had nothing to say), through which
/// command, and the last attempt.
const SENT_FILE: &str = "followers-sent.json";
const SENT_SCHEMA: &str = "creator-portal-followers-sent/v1";

/// Held from reading which day was sent to marking it, so a scheduled run
/// and a send at the screen never both send the day's card.
const LOCK: &str = "followers-card";

/// How long a scheduled run waits for that lock. Not zero: a child process
/// forked at that moment holds a copy of the lock's descriptor until it
/// execs, so a lock just released can look taken for a moment.
const RUN_LOCK_WAIT: Duration = Duration::from_secs(5);

/// How far past a day (or a week) before the latest reading an earlier one
/// may be, beyond the platform's own pace.
const GRACE_HOURS: i64 = 2;

/// One platform's line on the card.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub platform: String,
    /// At the latest reading; none when the platform did not report it.
    pub followers: Option<i64>,
    /// When the latest reading was taken; none before the first.
    pub at: Option<String>,
    pub day: Option<i64>,
    pub week: Option<i64>,
    pub read_every: u32,
}

/// Followers summed over a platform's accounts at one hour: none when any
/// of them did not report the count.
const SUM: &str = "CASE WHEN COUNT(followers) = COUNT(*) THEN SUM(followers) END";

fn sql(e: rusqlite::Error) -> CliError {
    CliError::Other(format!("store: {e}"))
}

/// Each configured platform's row.
pub fn report(cfg: &Config, store: &Store) -> Result<Vec<Row>, CliError> {
    let mut rows = Vec::new();
    for p in cfg.platforms() {
        let every = cfg.every(&p);
        let latest: Option<(String, String, Option<i64>)> = store
            .conn
            .query_row(
                &format!(
                    "SELECT hour, MAX(at), {SUM} FROM account_counts WHERE platform = ?1
                     GROUP BY hour ORDER BY hour DESC LIMIT 1"
                ),
                params![p.name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(sql)?;
        let Some((hour, at, followers)) = latest else {
            rows.push(Row {
                platform: p.name,
                followers: None,
                at: None,
                day: None,
                week: None,
                read_every: every,
            });
            continue;
        };
        let back = |hours: i64| -> Result<Option<i64>, CliError> {
            let (Some(now), Ok(t)) = (followers, hour.parse::<jiff::Timestamp>()) else {
                return Ok(None);
            };
            let at = |h: i64| t.checked_sub(jiff::SignedDuration::from_hours(h)).ok();
            let (Some(target), Some(lower)) =
                (at(hours), at(hours + i64::from(every) + GRACE_HOURS))
            else {
                return Ok(None);
            };
            let then: Option<Option<i64>> = store
                .conn
                .query_row(
                    &format!(
                        "SELECT {SUM} FROM account_counts
                         WHERE platform = ?1 AND hour <= ?2 AND hour >= ?3
                         GROUP BY hour HAVING COUNT(followers) = COUNT(*)
                         ORDER BY hour DESC LIMIT 1"
                    ),
                    params![p.name, hour_of(target), hour_of(lower)],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql)?;
            Ok(then.flatten().map(|then| now - then))
        };
        rows.push(Row {
            day: back(24)?,
            week: back(24 * 7)?,
            platform: p.name,
            followers,
            at: Some(at),
            read_every: every,
        });
    }
    Ok(rows)
}

/// Whether any platform's count changed over the last day.
pub fn changed(rows: &[Row]) -> bool {
    rows.iter().any(|r| r.day.is_some_and(|d| d != 0))
}

/// What a count or change not known reads as in the text. The table has
/// its own, [`TABLE_DASH`].
const DASH: &str = "—";

/// The table's dash: plain ASCII, one column wide in any code font. Slack's
/// draws an em dash wider, which shifts every row that has one.
const TABLE_DASH: &str = "-";

fn count(n: Option<i64>) -> String {
    let Some(n) = n else {
        return DASH.into();
    };
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

fn change(n: Option<i64>) -> String {
    match n {
        None => DASH.into(),
        Some(n) if n > 0 => format!("+{}", count(Some(n))),
        Some(n) => count(Some(n)),
    }
}

/// The rows as a table in a fixed-width font: plain ASCII only, so every
/// character is one column in Slack's code font too, each column as wide as
/// its widest cell, two spaces apart, the platform left-aligned and the
/// numbers right-aligned. Six platforms with counts under 100,000 come to
/// 31 columns: narrow enough that it should fit a phone's code block
/// without wrapping.
pub fn table(rows: &[Row]) -> String {
    let ascii = |s: String| -> String {
        if s == DASH {
            TABLE_DASH.into()
        } else {
            s.chars()
                .map(|c| {
                    if c.is_ascii_graphic() || c == ' ' {
                        c
                    } else {
                        '?'
                    }
                })
                .collect()
        }
    };
    // "Count", not "Followers": the card's header names them, and each
    // column saved makes a wrap on a narrow screen less likely.
    let mut cells: Vec<[String; 4]> =
        vec![["Platform", "Count", "1 day", "7 days"].map(String::from)];
    for r in rows {
        cells.push(
            [
                alert::display_name(&r.platform),
                count(r.followers),
                change(r.day),
                change(r.week),
            ]
            .map(ascii),
        );
    }
    let width: Vec<usize> = (0..4)
        .map(|i| cells.iter().map(|c| c[i].len()).max().unwrap_or(0))
        .collect();
    cells
        .iter()
        .map(|c| {
            format!(
                "{:<w0$}  {:>w1$}  {:>w2$}  {:>w3$}",
                c[0],
                c[1],
                c[2],
                c[3],
                w0 = width[0],
                w1 = width[1],
                w2 = width[2],
                w3 = width[3]
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn and_list(xs: &[String]) -> String {
    match xs {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The platforms read every few hours, said once per pace.
fn paces(rows: &[Row]) -> Vec<String> {
    let mut every: Vec<u32> = rows
        .iter()
        .map(|r| r.read_every)
        .filter(|e| *e > 1)
        .collect();
    every.sort_unstable();
    every.dedup();
    every
        .into_iter()
        .map(|e| {
            let names: Vec<String> = rows
                .iter()
                .filter(|r| r.read_every == e)
                .map(|r| alert::display_name(&r.platform))
                .collect();
            let verb = if names.len() == 1 { "is" } else { "are" };
            format!("{} {verb} read every {e} hours.", and_list(&names))
        })
        .collect()
}

/// The card as plain text: the notification, and the whole message where
/// cards are off.
pub fn text(rows: &[Row]) -> String {
    let mut out = String::from("Followers today:");
    for r in rows {
        out.push_str(&format!(
            "\n{}: {} (1 day {}, 7 days {}; read {})",
            alert::display_name(&r.platform),
            count(r.followers),
            change(r.day),
            change(r.week),
            r.at.as_deref().unwrap_or("never")
        ));
    }
    for p in paces(rows) {
        out.push('\n');
        out.push_str(&p);
    }
    out
}

/// The card as Slack Block Kit: a header, the table, and when each
/// platform was last read.
pub fn blocks(rows: &[Row]) -> Value {
    // Platforms read in the same minute share one time, the first of them.
    let minute = |at: Option<&str>| at.map(|a| a.get(..16).unwrap_or(a).to_string());
    let mut groups: Vec<(Option<&str>, Vec<String>)> = Vec::new();
    for r in rows {
        let name = alert::display_name(&r.platform);
        let at = r.at.as_deref();
        match groups.iter_mut().find(|(g, _)| minute(*g) == minute(at)) {
            Some((_, names)) => names.push(name),
            None => groups.push((at, vec![name])),
        }
    }
    let read: Vec<String> = groups
        .iter()
        .map(|(at, names)| {
            let when = at.map_or("never".into(), alert::slack_date);
            format!("{} {when}", and_list(names))
        })
        .collect();
    let mut context = format!("Last read: {}.", read.join("; "));
    for p in paces(rows) {
        context.push(' ');
        context.push_str(&p);
    }
    json!([
        alert::header("Followers today"),
        {"type": "section", "text": alert::mrkdwn(format!("```\n{}\n```", table(rows)))},
        {"type": "context", "elements": [alert::mrkdwn(context)]},
    ])
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    command: Vec<String>,
    /// The local day the card last went, or had nothing to say.
    #[serde(default)]
    day: Option<String>,
    #[serde(default)]
    last: Option<Attempt>,
}

/// A scheduled run's attempt at the day's card.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attempt {
    pub day: String,
    pub at: String,
    /// `sent`, `nothing changed` or `not sent`.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What a scheduled run did about the day's card.
#[derive(Debug, Clone, Serialize)]
pub struct Sent {
    pub day: String,
    pub sent: bool,
    /// No platform's count changed over the day: nothing was sent.
    pub unchanged: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn read_kept(dir: &Path) -> (Kept, Option<String>) {
    let path = dir.join(SENT_FILE);
    let again = "the next scheduled attempt replaces it";
    match kept::read(&path, "/schema", SENT_SCHEMA, again) {
        Ok(None) => (Kept::default(), None),
        Ok(Some(v)) => match serde_json::from_value(v) {
            Ok(k) => (k, None),
            Err(e) => (Kept::default(), Some(kept::unusable(&path, e, again))),
        },
        Err(fault) => (Kept::default(), Some(fault.to_string())),
    }
}

fn keep(dir: &Path, k: &Kept) -> Result<(), CliError> {
    kept::write(
        &dir.join(SENT_FILE),
        &json!({"schema": SENT_SCHEMA, "command": k.command, "day": k.day, "last": k.last}),
    )
}

/// Whether the day's card may go at local time `now`.
fn due(cfg: &Config, now: &jiff::Zoned) -> bool {
    i8::try_from(cfg.followers_hour()).is_ok_and(|h| now.hour() >= h)
}

/// After a scheduled run at local time `now`: the day's card, once, when
/// its hour has come and `followers_command` is set. Never an error: what
/// went wrong is in the result.
pub fn after_run(cfg: &Config, store: &Store, now: &jiff::Zoned) -> Option<Sent> {
    after_run_waiting(cfg, store, now, RUN_LOCK_WAIT)
}

/// [`after_run`], waiting up to `wait` for the card's lock.
fn after_run_waiting(
    cfg: &Config,
    store: &Store,
    now: &jiff::Zoned,
    wait: Duration,
) -> Option<Sent> {
    let cmd = &cfg.followers_command;
    if cmd.is_empty() || !due(cfg, now) {
        return None;
    }
    let day = now.date().to_string();
    // Still taken: a send at the screen, or another run, is sending it now;
    // if that does not mark the day, the next scheduled run tries.
    let _lock = match FileLock::acquire(&store.dir, LOCK, wait) {
        Ok(Some(l)) => l,
        Ok(None) => return None,
        Err(e) => {
            return Some(Sent {
                day,
                sent: false,
                unchanged: false,
                error: Some(e.to_string()),
            })
        }
    };
    let (mut kept, unreadable) = read_kept(&store.dir);
    if kept.command != *cmd {
        // The day another command sent is not this one's.
        kept.day = None;
    }
    if kept.day.as_deref() == Some(day.as_str()) {
        return None;
    }
    let mut notes: Vec<String> = unreadable.into_iter().collect();
    let (sent, unchanged) = match report(cfg, store) {
        Err(e) => {
            notes.push(e.to_string());
            (false, false)
        }
        Ok(rows) if !changed(&rows) => (false, true),
        Ok(rows) => match alert::allowed(cmd, KEY, ALLOW_WITH, store) {
            Ok(Some(path)) => {
                let card = cfg.followers_blocks.then(|| blocks(&rows));
                match alert::call(&path, &cmd[1..], &text(&rows), card.as_ref(), &store.dir) {
                    Ok(note) => {
                        notes.extend(note);
                        (true, false)
                    }
                    Err((why, timed_out)) => {
                        notes.push(why);
                        if timed_out {
                            let _ = store.forget_binary(KEY);
                            notes.push(format!(
                                "scheduled runs send no followers card until `{ALLOW_WITH}` runs at the screen"
                            ));
                        }
                        (false, false)
                    }
                }
            }
            Ok(None) => return None,
            Err(why) => {
                notes.push(why);
                (false, false)
            }
        },
    };
    if sent || unchanged {
        kept.day = Some(day.clone());
    }
    let mut error = (!notes.is_empty()).then(|| notes.join("; "));
    kept.command = cmd.clone();
    kept.last = Some(Attempt {
        day: day.clone(),
        at: now.timestamp().to_string(),
        outcome: if sent {
            "sent"
        } else if unchanged {
            "nothing changed"
        } else {
            "not sent"
        }
        .into(),
        error: error.as_ref().map(|e| e.chars().take(300).collect()),
    });
    if let Err(e) = keep(&store.dir, &kept) {
        let note = format!("the day's card could not be marked, so it may go again: {e}");
        error = Some(error.map_or(note.clone(), |x| format!("{x}; {note}")));
    }
    Some(Sent {
        day,
        sent,
        unchanged,
        error,
    })
}

/// `creator-portal followers --send`, at the screen at local time `now`:
/// send the card, and once it has gone let scheduled runs call this
/// command. From `followers_hour` on, it is the day's card. Returns the
/// program, and a note when something was left out.
pub fn send_now(
    cfg: &Config,
    store: &Store,
    rows: &[Row],
    now: &jiff::Zoned,
) -> Result<(std::path::PathBuf, Option<String>), CliError> {
    // A scheduled run sending the card holds the lock for at most its call.
    let wait = alert::ALERT_TIMEOUT + Duration::from_secs(10);
    let _lock = FileLock::acquire(&store.dir, LOCK, wait)?.ok_or_else(|| {
        CliError::Other(format!(
            "a scheduled run is still sending the followers card after {} s; try again",
            wait.as_secs()
        ))
    })?;
    let card = cfg.followers_blocks.then(|| blocks(rows));
    let (path, mut note) = alert::send_and_allow(
        &cfg.followers_command,
        KEY,
        store,
        &text(rows),
        card.as_ref(),
    )?;
    if due(cfg, now) {
        let (mut kept, _) = read_kept(&store.dir);
        kept.command = cfg.followers_command.clone();
        kept.day = Some(now.date().to_string());
        if let Err(e) = keep(&store.dir, &kept) {
            let more = format!(
                "not marked as the day's card, so the next scheduled run sends it too: {e}"
            );
            note = Some(note.map_or(more.clone(), |n| format!("{n}; {more}")));
        }
    }
    Ok((path, note))
}

/// The followers card's command a scheduled run may call.
pub(crate) fn unattended(
    cfg: &Config,
    store: &Store,
) -> Result<Option<std::path::PathBuf>, String> {
    alert::allowed(&cfg.followers_command, KEY, ALLOW_WITH, store)
}

/// For `status`: the command, whether a scheduled run may call it, its
/// hour, and the last attempt.
pub fn status(cfg: &Config, store: &Store) -> Option<Value> {
    let program = cfg.followers_command.first()?;
    let r = unattended(cfg, store);
    let (kept, unreadable) = read_kept(&store.dir);
    Some(
        json!({"program": program, "ready": r.is_ok(), "detail": r.err(),
                "hour": cfg.followers_hour(), "last": kept.last, "kept_error": unreadable}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATEST: &str = "2026-01-10T20:00:00Z";

    fn ago(h: i64) -> String {
        let t: jiff::Timestamp = LATEST.parse().unwrap();
        hour_of(t - jiff::SignedDuration::from_hours(h))
    }

    fn put(store: &Store, platform: &str, account: &str, hour: &str, followers: Option<i64>) {
        store
            .conn
            .execute(
                "INSERT INTO account_counts (platform, account_id, hour, at, followers) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![platform, account, hour, hour, followers],
            )
            .unwrap();
    }

    /// Divoom hourly with a day and a week behind it; Instagram read every
    /// 6 hours; Facebook's latest unreported; Threads never read; TikTok
    /// unchanged; YouTube with nothing near a day back.
    fn store(dir: &Path) -> Store {
        let s = Store::open(dir).unwrap();
        put(&s, "divoom", "a", &ago(0), Some(1000));
        put(&s, "divoom", "a", &ago(24), Some(997));
        put(&s, "divoom", "a", &ago(168), Some(988));
        put(&s, "instagram", "a", &ago(1), Some(50));
        put(&s, "instagram", "a", &ago(31), Some(48));
        put(&s, "facebook", "a", &ago(0), None);
        put(&s, "facebook", "a", &ago(24), Some(7));
        put(&s, "tiktok", "a", &ago(0), Some(4));
        put(&s, "tiktok", "b", &ago(0), Some(6));
        put(&s, "tiktok", "a", &ago(24), Some(4));
        put(&s, "tiktok", "b", &ago(24), Some(6));
        put(&s, "youtube", "a", &ago(0), Some(5));
        put(&s, "youtube", "a", &ago(30), Some(3));
        s
    }

    #[test]
    fn each_change_compares_two_real_readings_or_is_a_dash() {
        let d = tempfile::tempdir().unwrap();
        let s = store(d.path());
        let rows = report(&Config::default(), &s).unwrap();
        type Line<'a> = (&'a str, Option<i64>, Option<i64>, Option<i64>);
        let got: Vec<Line> = rows
            .iter()
            .map(|r| (r.platform.as_str(), r.followers, r.day, r.week))
            .collect();
        assert_eq!(
            got,
            [
                ("divoom", Some(1000), Some(3), Some(12)),
                ("instagram", Some(50), Some(2), None),
                ("facebook", None, None, None),
                ("threads", None, None, None),
                ("tiktok", Some(10), Some(0), None),
                ("youtube", Some(5), None, None),
            ]
        );
        assert_eq!(rows[1].read_every, 6, "a day back within its 6-hour pace");
        assert_eq!(rows[3].at, None);
        assert!(changed(&rows));
    }

    #[test]
    fn the_card_is_a_table_with_when_each_platform_was_read() {
        let d = tempfile::tempdir().unwrap();
        let rows = report(&Config::default(), &store(d.path())).unwrap();
        let t = table(&rows);
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines[0], "Platform   Count  1 day  7 days");
        assert_eq!(lines[1], "Divoom     1,000     +3     +12");
        assert_eq!(lines[3], "Facebook       -      -       -");
        assert!(
            lines
                .iter()
                .all(|l| l.is_ascii() && l.len() == lines[0].len()),
            "plain ASCII, every row as wide as the header: {t}"
        );
        assert_eq!(lines[0].len(), 31);
        assert!(text(&rows).contains("7 days —"), "the text keeps its dash");
        let b = blocks(&rows);
        assert_eq!(b[0]["text"]["text"], "Followers today");
        assert!(b[1]["text"]["text"]
            .as_str()
            .unwrap()
            .starts_with("```\nPlatform"));
        let context = b[2]["elements"][0]["text"].as_str().unwrap();
        assert!(
            context.starts_with("Last read: Divoom, Facebook, TikTok and YouTube <!date^"),
            "read in the same minute, one time: {context}"
        );
        assert!(context.contains("; Instagram <!date^"), "{context}");
        assert!(context.contains("; Threads never. "), "{context}");
        assert!(
            context.ends_with("Instagram, Facebook and Threads are read every 6 hours."),
            "{context}"
        );
        let plain = text(&rows);
        assert!(plain.contains("\nDivoom: 1,000 (1 day +3, 7 days +12; read "));
    }

    #[test]
    fn a_new_command_is_tried_again_that_day_until_it_sends() {
        let d = tempfile::tempdir().unwrap();
        let s = store(&d.path().join("data"));
        let notify = tool(d.path());
        let at = |t: &str| {
            t.parse::<jiff::Timestamp>()
                .unwrap()
                .to_zoned(jiff::tz::TimeZone::UTC)
        };
        let noon = at("2026-01-09T12:00:00Z");
        let mut a = Config::default();
        a.set("followers_command", &format!("{}, a", notify.display()))
            .unwrap();
        let mut b = a.clone();
        b.set("followers_command", &format!("{}, b", notify.display()))
            .unwrap();
        send_now(&a, &s, &report(&a, &s).unwrap(), &noon).unwrap();
        assert!(after_run(&a, &s, &at("2026-01-10T20:07:00Z")).unwrap().sent);

        // B has not run at the screen: not sent, and tried by each run.
        for hour in ["21", "22"] {
            let r = after_run(&b, &s, &at(&format!("2026-01-10T{hour}:07:00Z"))).unwrap();
            assert!(!r.sent, "{hour}");
        }
        send_now(&b, &s, &report(&b, &s).unwrap(), &noon).unwrap();
        assert!(after_run(&b, &s, &at("2026-01-10T23:07:00Z")).unwrap().sent);
    }

    #[test]
    fn a_send_under_way_is_not_doubled() {
        let d = tempfile::tempdir().unwrap();
        let s = store(&d.path().join("data"));
        let notify = tool(d.path());
        let mut cfg = Config::default();
        cfg.set("followers_command", &notify.display().to_string())
            .unwrap();
        let noon = "2026-01-09T12:00:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC);
        send_now(&cfg, &s, &report(&cfg, &s).unwrap(), &noon).unwrap();
        // A wait, though the lock is free: a child another test forks can
        // hold the descriptor send_now just closed for a moment.
        let held = FileLock::acquire(&s.dir, LOCK, Duration::from_secs(1))
            .unwrap()
            .unwrap();
        let evening = "2026-01-10T20:07:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC);
        assert!(
            after_run_waiting(&cfg, &s, &evening, Duration::from_millis(200)).is_none(),
            "another is sending"
        );
        drop(held);
        assert!(after_run(&cfg, &s, &evening).unwrap().sent);
    }

    #[test]
    fn wide_numbers_widen_their_column_and_keep_it_aligned() {
        let row = |platform: &str, followers, day, week| Row {
            platform: platform.into(),
            followers,
            at: None,
            day,
            week,
            read_every: 1,
        };
        let t = table(&[
            row("divoom", Some(1_234_567), Some(-12_345), None),
            row("tiktok", None, Some(4), Some(0)),
            row("caf\u{e9}", Some(1), None, None),
        ]);
        let lines: Vec<&str> = t.lines().collect();
        assert!(
            lines
                .iter()
                .all(|l| l.is_ascii() && l.len() == lines[0].len()),
            "{t}"
        );
        assert_eq!(lines[1], "Divoom    1,234,567  -12,345       -");
        assert!(lines[3].starts_with("caf? "), "{t}");
    }

    #[test]
    fn counts_read_with_separators_and_signs() {
        assert_eq!(count(Some(1_234_567)), "1,234,567");
        assert_eq!(change(Some(-1200)), "-1,200");
        assert_eq!(change(Some(0)), "0");
        assert_eq!(change(None), "—");
    }

    fn tool(dir: &Path) -> std::path::PathBuf {
        let p = dir.join("notify");
        std::fs::write(
            &p,
            "#!/bin/sh\n[ -f \"$0.fail\" ] && { echo down >&2; exit 1; }\nfor a; do last=$a; done\nprintf '%s\\n=====\\n' \"$last\" >> \"$0.sent\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    #[test]
    fn the_card_goes_once_a_day_from_its_hour_and_not_when_nothing_changed() {
        let d = tempfile::tempdir().unwrap();
        let s = store(&d.path().join("data"));
        let notify = tool(d.path());
        let sent = || {
            std::fs::read_to_string(format!("{}.sent", notify.display()))
                .unwrap_or_default()
                .matches("=====")
                .count()
        };
        let mut cfg = Config::default();
        cfg.set(
            "followers_command",
            &format!("{}, send, community", notify.display()),
        )
        .unwrap();
        let at = |t: &str| {
            t.parse::<jiff::Timestamp>()
                .unwrap()
                .to_zoned(jiff::tz::TimeZone::UTC)
        };

        // Not run at the screen: not called, and said so.
        let r = after_run(&cfg, &s, &at("2026-01-10T20:07:00Z")).unwrap();
        assert!(!r.sent);
        assert!(r.error.unwrap().contains("followers --send"));
        let noon = at("2026-01-10T12:00:00Z");
        send_now(&cfg, &s, &report(&cfg, &s).unwrap(), &noon).unwrap();
        assert_eq!(sent(), 1, "before its hour, not the day's card");

        // Before its hour: nothing. At it: once that day.
        assert!(after_run(&cfg, &s, &at("2026-01-10T19:07:00Z")).is_none());
        assert!(
            after_run(&cfg, &s, &at("2026-01-10T20:07:00Z"))
                .unwrap()
                .sent
        );
        assert!(after_run(&cfg, &s, &at("2026-01-10T21:07:00Z")).is_none());
        assert_eq!(sent(), 2);

        // A failure is tried by the next run that day.
        std::fs::write(format!("{}.fail", notify.display()), "").unwrap();
        let r = after_run(&cfg, &s, &at("2026-01-11T20:07:00Z")).unwrap();
        assert!(!r.sent);
        assert_eq!(r.error.as_deref(), Some("notify exited 1: down"));
        assert_eq!(status(&cfg, &s).unwrap()["last"]["outcome"], "not sent");
        std::fs::remove_file(format!("{}.fail", notify.display())).unwrap();
        assert!(
            after_run(&cfg, &s, &at("2026-01-11T21:07:00Z"))
                .unwrap()
                .sent
        );
        assert_eq!(sent(), 3);

        // A day with no change sends nothing, and is done.
        let quiet = d.path().join("quiet");
        let q = Store::open(&quiet).unwrap();
        put(&q, "divoom", "a", &ago(0), Some(9));
        put(&q, "divoom", "a", &ago(24), Some(9));
        send_now(&cfg, &q, &report(&cfg, &q).unwrap(), &noon).unwrap();
        let r = after_run(&cfg, &q, &at("2026-01-12T20:07:00Z")).unwrap();
        assert!(r.unchanged && !r.sent);
        assert!(after_run(&cfg, &q, &at("2026-01-12T22:07:00Z")).is_none());
        assert_eq!(sent(), 4, "only the screen's card");

        // Another channel has had nothing today: once allowed, it gets the card.
        let mut other = cfg.clone();
        other
            .set(
                "followers_command",
                &format!("{}, send, elsewhere", notify.display()),
            )
            .unwrap();
        send_now(&other, &s, &report(&other, &s).unwrap(), &noon).unwrap();
        assert!(
            after_run(&other, &s, &at("2026-01-11T22:07:00Z"))
                .unwrap()
                .sent
        );
        assert_eq!(sent(), 6);

        // Sent at the screen from its hour on: that is the day's card.
        send_now(
            &other,
            &s,
            &report(&other, &s).unwrap(),
            &at("2026-01-13T20:30:00Z"),
        )
        .unwrap();
        assert!(after_run(&other, &s, &at("2026-01-13T21:07:00Z")).is_none());
        assert_eq!(sent(), 7);
    }
}
