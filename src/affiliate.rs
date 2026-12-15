//! The brand's Amazon Associates figures, from the `amz-assoc` CLI: clicks,
//! items ordered and earnings per day, and items by product.
//!
//! Amazon has no reporting API for Associates; `amz-assoc` reads the
//! Reports page in a minimized Chrome window on the owner's profile, about
//! 6 s a call. So a scheduled run reads at most once a day: a read that
//! succeeded since local midnight, or one that needed the owner (exit 3) or
//! could not open its window (exit 1), holds the source until the next
//! day, and a "try later" (exit 5) is tried again at most [`TRIES_A_DAY`]
//! times a day. An address Amazon changed (`report_endpoint`) holds it
//! until `amz-assoc` itself changes. `creator-portal affiliate read` run
//! interactively reads at once.
//!
//! A read is three calls in a row, each logged in `affiliate-runs.jsonl`
//! with its exit code: `report daily` for the last [`READ_DAYS`] days, then
//! `report items` for the last [`ITEM_DAYS`] and `status` for Amazon's
//! notices. The daily figures go into the store; the items and notices are
//! kept as read. A failed read keeps the last good figures. The portal
//! never signs in: exit 3 shows `amz-assoc`'s remedy, which the owner runs.

use std::fs::OpenOptions;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::civil::Date;
use pk_cli_core::CliError;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::Config;
use crate::kept;
use crate::runner::{self, FileLock, Raw};
use crate::store::{now, Store};

/// Days each read covers, today included. Amazon's figures for a day change
/// as orders ship and return, so each read replaces them.
pub const READ_DAYS: i64 = 90;
/// Days the items by product cover.
pub const ITEM_DAYS: i64 = 30;
/// The oldest day kept, and the longest view: `amz-assoc`'s own limit.
pub const KEEP_DAYS: i64 = 366;
/// Products a view lists.
pub const TOP: usize = 10;
/// Scheduled tries a day while `amz-assoc` says to try later.
pub const TRIES_A_DAY: usize = 3;
/// The largest count and amount (in cents) read as figures: far beyond any
/// account's, and small enough that 366 days of them add up in an `i64`.
const MAX_COUNT: i64 = 1_000_000_000;
const MAX_CENTS: i64 = 1_000_000_000_000;
/// Runs the view lists, newest first.
const RUNS_SHOWN: usize = 14;
/// Per call; a call takes about 6 s, so a read that hangs holds the
/// snapshot for at most three of these.
const TIMEOUT: Duration = Duration::from_secs(60);
const SCHEMA: &str = "creator-portal-affiliate-read/v1";
pub const DEFAULT_PROGRAM: &str = "amz-assoc";
pub const READ_NOW: &str = "creator-portal affiliate read";

/// What the last read did, kept in `affiliate.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Read {
    /// `ok`; `off` (no profile set); `signin` (the owner must sign in
    /// again: exit 3); `later` (exit 5, tried again at the next run);
    /// `endpoint` (Amazon's address changed: held until `amz-assoc`
    /// changes); `window` (exit 1: Chrome would not start or stayed in
    /// sight); `missing` (not installed); `failed`; `busy` (a read was
    /// already running); or `waiting` (held by the once-a-day rule).
    pub state: String,
    pub last_try: Option<String>,
    pub last_ok: Option<String>,
    /// The days the last good read covered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// `amz-assoc`'s `error.reason` for the last try that failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Why the last try did not read, for this computer's screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// What the owner runs, from `amz-assoc`'s `error.remedy`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
    /// For `endpoint`: the program as it was (its size and change time),
    /// so a new build lifts the hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held_for: Option<String>,
}

/// A product's figures over [`ITEM_DAYS`], as `report items` gave them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub asin: String,
    pub title: String,
    pub clicks: i64,
    pub items_ordered: i64,
    pub items_shipped: i64,
    pub returns: i64,
    pub revenue: String,
    pub earnings: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Items {
    pub from: String,
    pub to: String,
    pub read_at: String,
    pub items: Vec<Item>,
}

/// One of Amazon's notices on the Associates home page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    /// `tax_info_missing`, `sales_deadline`, `payment_info_missing`,
    /// `account_review` or `other`.
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notices {
    pub read_at: String,
    pub notices: Vec<Notice>,
}

/// `affiliate.json`: the last read, and what it read beyond the days.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub last: Read,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Items>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notices: Option<Notices>,
}

/// One call to `amz-assoc`, as `affiliate-runs.jsonl` keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub at: String,
    /// `daily`, `items` or `status`.
    pub command: String,
    /// The exit code; `None` when it did not end (stopped, not installed).
    pub code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub seconds: f64,
    pub scheduled: bool,
}

fn record(data: &Path) -> PathBuf {
    data.join("affiliate.json")
}

fn runs_file(data: &Path) -> PathBuf {
    data.join("affiliate-runs.jsonl")
}

/// The kept copy: the default when nothing was kept yet, a fault when the
/// copy is there and cannot be used, so it is not taken for never read.
pub fn kept(data: &Path) -> Result<Kept, kept::Fault> {
    let path = record(data);
    match kept::read(&path, "/schema", SCHEMA, READ_NOW)? {
        None => Ok(Kept::default()),
        Some(mut v) => {
            if let Some(o) = v.as_object_mut() {
                o.remove("schema");
            }
            serde_json::from_value(v)
                .map_err(|e| kept::Fault::Unusable(kept::unusable(&path, e, READ_NOW)))
        }
    }
}

/// The last read, or a failed one that says why the copy is unusable.
pub fn last(data: &Path) -> Read {
    kept(data).map(|k| k.last).unwrap_or_else(|f| Read {
        state: "failed".into(),
        problem: Some(f.to_string()),
        ..Read::default()
    })
}

/// Set an unusable copy aside, beside it, so the next write does not
/// destroy what a newer build or a person may still want from it.
fn set_aside(data: &Path) -> Result<PathBuf, CliError> {
    let from = record(data);
    let to = data.join(format!(
        "affiliate.json.unusable-{}",
        now().replace([':', '-'], "")
    ));
    std::fs::rename(&from, &to)
        .map_err(|e| CliError::Other(format!("cannot set {} aside: {e}", from.display())))?;
    Ok(to)
}

fn keep(data: &Path, k: &Kept) -> Result<(), CliError> {
    let mut v = serde_json::to_value(k).map_err(|e| CliError::Other(e.to_string()))?;
    v["schema"] = json!(SCHEMA);
    kept::write(&record(data), &v)
}

/// Every logged call, oldest first; a line that does not read is skipped.
pub fn runs(data: &Path) -> Vec<Run> {
    let Ok(f) = std::fs::File::open(runs_file(data)) else {
        return Vec::new();
    };
    std::io::BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str(&l).ok())
        .collect()
}

fn log_run(data: &Path, run: &Run) -> Result<(), CliError> {
    let path = runs_file(data);
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| CliError::Other(format!("cannot open {}: {e}", path.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    let line = serde_json::to_string(run).map_err(|e| CliError::Other(e.to_string()))?;
    writeln!(f, "{line}").map_err(|e| CliError::Other(format!("{}: {e}", path.display())))
}

/// The profile when the source is set up.
pub fn configured(cfg: &Config) -> Option<&str> {
    cfg.affiliate_profile.as_deref().filter(|p| !p.is_empty())
}

pub(crate) fn program(cfg: &Config) -> &str {
    cfg.affiliate_program.as_deref().unwrap_or(DEFAULT_PROGRAM)
}

/// An amount in cents from a decimal string: `"12.34"`, `"-0.5"`, `"7"`.
/// More than two decimals, or anything else, is not an amount.
pub fn cents(s: &str) -> Option<i64> {
    let s = s.trim();
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let digits = |t: &str| t.chars().all(|c| c.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(frac) || frac.len() > 2 {
        return None;
    }
    let w: i64 = whole.parse().ok()?;
    let f: i64 = format!("{frac:0<2}").parse().ok()?;
    let c = w.checked_mul(100)?.checked_add(f)?;
    if c > MAX_CENTS {
        return None;
    }
    Some(if neg { -c } else { c })
}

/// Cents as a decimal string, as `amz-assoc` writes amounts.
pub fn decimal(c: i64) -> String {
    let sign = if c < 0 { "-" } else { "" };
    format!(
        "{sign}{}.{:02}",
        c.unsigned_abs() / 100,
        c.unsigned_abs() % 100
    )
}

/// A money field: `{"amount": "1.23", "currency": "USD"}`, or a bare string.
fn money(v: &Value, field: &str) -> Result<i64, String> {
    let m = &v[field];
    let s = m
        .get("amount")
        .and_then(Value::as_str)
        .or_else(|| m.as_str())
        .ok_or_else(|| format!("no `{field}` amount"))?;
    cents(s).ok_or_else(|| format!("`{field}` is not an amount: {s:?}"))
}

fn count(v: &Value, field: &str) -> Result<i64, String> {
    let n = v[field]
        .as_i64()
        .ok_or_else(|| format!("no `{field}` count"))?;
    if (0..=MAX_COUNT).contains(&n) {
        Ok(n)
    } else {
        Err(format!("`{field}` is not a count: {n}"))
    }
}

/// One day of `report daily`.
#[derive(Debug, Clone, PartialEq)]
pub struct DayRow {
    pub day: String,
    pub clicks: i64,
    pub ordered: i64,
    pub shipped: i64,
    pub returns: i64,
    pub revenue: i64,
    pub earnings: i64,
}

/// What `report daily` read: the store, the currency and the days.
#[derive(Debug, Clone, PartialEq)]
pub struct Daily {
    pub store_id: String,
    pub currency: String,
    pub from: String,
    pub to: String,
    pub days: Vec<DayRow>,
}

/// `associates-daily/v1`. A field that is not there is a changed answer,
/// never a 0: stored, it would pass for a day with no clicks.
pub fn parse_daily(v: &Value) -> Result<Daily, String> {
    if v["schema"].as_str() != Some("associates-daily/v1") {
        return Err(format!("not associates-daily/v1 (schema {})", v["schema"]));
    }
    let text = |k: &str| {
        v[k].as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("no `{k}`"))
    };
    let days = v["days"].as_array().ok_or("no `days` list")?;
    let mut out = Vec::new();
    for d in days {
        let day = d["date"].as_str().ok_or("a day without a date")?;
        day.parse::<Date>()
            .map_err(|e| format!("a day's date {day:?}: {e}"))?;
        let at = |e: String| format!("{day}: {e}");
        out.push(DayRow {
            day: day.to_string(),
            clicks: count(d, "clicks").map_err(at)?,
            ordered: count(d, "items_ordered").map_err(at)?,
            shipped: count(d, "items_shipped").map_err(at)?,
            returns: count(d, "returns").map_err(at)?,
            revenue: money(d, "revenue").map_err(at)?,
            earnings: money(d, "earnings").map_err(at)?,
        });
    }
    Ok(Daily {
        store_id: text("store_id")?,
        currency: text("currency")?,
        from: text("from")?,
        to: text("to")?,
        days: out,
    })
}

/// `associates-items/v1`, amounts as decimal strings.
pub fn parse_items(v: &Value) -> Result<Vec<Item>, String> {
    if v["schema"].as_str() != Some("associates-items/v1") {
        return Err(format!("not associates-items/v1 (schema {})", v["schema"]));
    }
    let list = v["items"].as_array().ok_or("no `items` list")?;
    list.iter()
        .map(|i| {
            Ok(Item {
                asin: i["asin"].as_str().unwrap_or_default().to_string(),
                title: i["title"].as_str().unwrap_or_default().to_string(),
                clicks: count(i, "clicks")?,
                items_ordered: count(i, "items_ordered")?,
                items_shipped: count(i, "items_shipped")?,
                returns: count(i, "returns")?,
                revenue: decimal(money(i, "revenue")?),
                earnings: decimal(money(i, "earnings")?),
            })
        })
        .collect()
}

/// `associates-status/v1`'s notices.
pub fn parse_status(v: &Value) -> Result<Vec<Notice>, String> {
    if v["schema"].as_str() != Some("associates-status/v1") {
        return Err(format!("not associates-status/v1 (schema {})", v["schema"]));
    }
    Ok(v["notices"]
        .as_array()
        .map(|l| {
            l.iter()
                .filter_map(|n| {
                    Some(Notice {
                        kind: n["kind"].as_str().unwrap_or("other").to_string(),
                        text: n["text"].as_str()?.trim().to_string(),
                    })
                })
                .filter(|n| !n.text.is_empty())
                .collect()
        })
        .unwrap_or_default())
}

/// Which account the figures are of: the store id and the currency.
pub fn source_key(store_id: &str, currency: &str) -> String {
    format!(
        "{} {}",
        store_id.trim().to_ascii_lowercase(),
        currency.trim().to_ascii_uppercase()
    )
}

/// Replace what is stored for the days `d` covers. When the figures are of
/// another store or currency, everything stored goes first, so two
/// accounts never add up. Days older than [`KEEP_DAYS`] go too.
pub fn store_days(store: &Store, d: &Daily, at: &str) -> Result<(), CliError> {
    let sql = |e: rusqlite::Error| CliError::Other(format!("database: {e}"));
    let source = source_key(&d.store_id, &d.currency);
    let tx = store.conn.unchecked_transaction().map_err(sql)?;
    let stored: Option<String> = tx
        .query_row(
            "SELECT source FROM affiliate_source WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    if stored.as_deref() != Some(source.as_str()) {
        tx.execute("DELETE FROM affiliate_days", []).map_err(sql)?;
    }
    tx.execute(
        "INSERT INTO affiliate_source (id, source) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET source = excluded.source",
        params![source],
    )
    .map_err(sql)?;
    if let Some(oldest) =
        d.to.parse::<Date>()
            .ok()
            .and_then(|t| t.checked_sub(jiff::Span::new().days(KEEP_DAYS - 1)).ok())
    {
        tx.execute(
            "DELETE FROM affiliate_days WHERE day < ?1",
            params![oldest.to_string()],
        )
        .map_err(sql)?;
    }
    tx.execute(
        "DELETE FROM affiliate_days WHERE day BETWEEN ?1 AND ?2",
        params![d.from, d.to],
    )
    .map_err(sql)?;
    for r in &d.days {
        tx.execute(
            "INSERT OR REPLACE INTO affiliate_days (day, clicks, ordered, shipped, returns, revenue_cents, earnings_cents, read_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![r.day, r.clicks, r.ordered, r.shipped, r.returns, r.revenue, r.earnings, at],
        )
        .map_err(sql)?;
    }
    tx.commit().map_err(sql)
}

/// How one call ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Ok(Value),
    /// The state it leaves the source in, `error.reason`, the message and
    /// the remedy.
    Failed {
        state: &'static str,
        reason: Option<String>,
        why: String,
        remedy: Option<String>,
    },
}

/// The state an exit leaves the source in: `amz-assoc` says to branch on
/// `error.reason`, not on the code alone.
pub fn state_of(code: i32, reason: Option<&str>) -> &'static str {
    match (code, reason) {
        (_, Some("report_endpoint")) => "endpoint",
        (3, _) => "signin",
        (5, _) => "later",
        (1, _) => "window",
        _ => "failed",
    }
}

/// Read one call's end into a [`Call`] and its log line.
pub fn classify(raw: Raw, prog: &str) -> (Call, Option<i32>, Option<String>) {
    match raw {
        Raw::Exited {
            code,
            stdout,
            stderr,
        } => {
            let doc: Option<Value> = serde_json::from_str(stdout.trim()).ok();
            if code == Some(0) {
                return match doc {
                    Some(v) => (Call::Ok(v), code, None),
                    None => (
                        Call::Failed {
                            state: "failed",
                            reason: None,
                            why: format!("{prog} printed no JSON document"),
                            remedy: None,
                        },
                        code,
                        None,
                    ),
                };
            }
            let err = doc.as_ref().map(|d| &d["error"]);
            let field = |k: &str| {
                err.and_then(|e| e.get(k))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            let reason = field("reason");
            let why = field("message").unwrap_or_else(|| {
                stderr
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("no message")
                    .chars()
                    .take(300)
                    .collect()
            });
            let c = code.unwrap_or(-1);
            (
                Call::Failed {
                    state: state_of(c, reason.as_deref()),
                    reason: reason.clone(),
                    why: format!("{prog} exit {c}: {why}"),
                    remedy: field("remedy"),
                },
                code,
                reason,
            )
        }
        Raw::TimedOut(d) => (
            Call::Failed {
                state: "failed",
                reason: None,
                why: format!("{prog} gave no answer in {} s; stopped", d.as_secs()),
                remedy: None,
            },
            None,
            None,
        ),
        Raw::Missing(p) => (
            Call::Failed {
                state: "missing",
                reason: None,
                why: format!("{p} is not installed"),
                remedy: None,
            },
            None,
            None,
        ),
        Raw::CouldNotStart(e) => (
            Call::Failed {
                state: "failed",
                reason: None,
                why: format!("{prog} could not start: {e}"),
                remedy: None,
            },
            None,
            None,
        ),
    }
}

/// The program's size and change time: a new build changes them.
fn fingerprint(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let t = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(format!("{} {t}", m.len()))
}

fn local_today() -> Date {
    jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::system())
        .date()
}

/// The local day a run's time falls on.
fn local_day(at: &str) -> Option<Date> {
    let t: jiff::Timestamp = at.parse().ok()?;
    Some(t.to_zoned(jiff::tz::TimeZone::system()).date())
}

/// Why a scheduled run leaves the source alone today, from today's daily
/// calls: one read, one that needed the owner or a window, or
/// [`TRIES_A_DAY`] tries.
pub fn held_today(runs: &[Run], today: Date) -> Option<&'static str> {
    let todays: Vec<&Run> = runs
        .iter()
        .filter(|r| r.command == "daily" && local_day(&r.at) == Some(today))
        .collect();
    if todays.iter().any(|r| r.code == Some(0)) {
        return Some("read today");
    }
    if todays.iter().any(|r| matches!(r.code, Some(1) | Some(3))) {
        return Some("held for the owner until tomorrow");
    }
    (todays.len() >= TRIES_A_DAY).then_some("tried enough for today")
}

/// Read the account. `scheduled`: nobody is watching, at most once a day.
pub fn read(cfg: &Config, store: &Store, scheduled: bool) -> Result<Read, CliError> {
    read_on(cfg, store, scheduled, local_today())
}

pub fn read_on(
    cfg: &Config,
    store: &Store,
    scheduled: bool,
    today: Date,
) -> Result<Read, CliError> {
    let data = &store.dir;
    // A copy that cannot be read now is left alone and nothing is read; one
    // this build cannot use is set aside and the read starts afresh.
    let mut aside = None;
    let mut k = match kept(data) {
        Ok(k) => k,
        Err(kept::Fault::Unread(why)) => {
            return Ok(Read {
                state: "failed".into(),
                problem: Some(why),
                ..Read::default()
            })
        }
        Err(kept::Fault::Unusable(why)) => {
            let to = set_aside(data)?;
            let said = format!("{why} (set aside as {})", to.display());
            // Written now: a run that then reads nothing (held for the
            // day, busy) still leaves the reason for the card.
            let k = Kept {
                last: Read {
                    state: "failed".into(),
                    problem: Some(said.clone()),
                    ..Read::default()
                },
                ..Kept::default()
            };
            keep(data, &k)?;
            aside = Some(said);
            k
        }
    };
    let before = k.last.clone();
    let Some(profile) = configured(cfg) else {
        return Ok(Read {
            state: "off".into(),
            ..before
        });
    };
    let prog = program(cfg);
    let Some(path) = runner::resolve(prog) else {
        let r = Read {
            state: "missing".into(),
            last_try: Some(now()),
            problem: Some(match &aside {
                Some(a) => format!("{a}; {prog} is not installed"),
                None => format!("{prog} is not installed"),
            }),
            reason: None,
            remedy: None,
            ..before
        };
        k.last = r.clone();
        keep(data, &k)?;
        return Ok(r);
    };
    if scheduled {
        if before.state == "endpoint"
            && before.held_for.is_some()
            && before.held_for == fingerprint(&path)
        {
            return Ok(before);
        }
        if held_today(&runs(data), today).is_some() {
            return Ok(Read {
                state: "waiting".into(),
                ..before
            });
        }
    }
    // One read at a time: a second Chrome on the profile only fails.
    let Some(_lock) = FileLock::acquire(data, "affiliate", Duration::ZERO)? else {
        return Ok(Read {
            state: "busy".into(),
            ..before
        });
    };
    // Again under the lock: a run that finished while this one waited may
    // have read today already.
    if scheduled && held_today(&runs(data), today).is_some() {
        return Ok(Read {
            state: "waiting".into(),
            ..before
        });
    }
    let call = |command: &str, args: &[String]| -> Result<Call, CliError> {
        let mut a = vec!["--profile".to_string(), profile.to_string()];
        a.extend(args.iter().cloned());
        a.push("--json".into());
        let start = Instant::now();
        let at = now();
        let (c, code, reason) = classify(runner::run_raw(&path, &a, TIMEOUT), prog);
        log_run(
            data,
            &Run {
                at,
                command: command.to_string(),
                code,
                reason,
                seconds: (start.elapsed().as_secs_f64() * 10.0).round() / 10.0,
                scheduled,
            },
        )?;
        Ok(c)
    };
    let range = |days: i64| -> Result<Vec<String>, CliError> {
        let from = today
            .checked_sub(jiff::Span::new().days(days - 1))
            .map_err(|e| CliError::Other(e.to_string()))?;
        Ok(vec![
            "--from".into(),
            from.to_string(),
            "--to".into(),
            today.to_string(),
        ])
    };
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let at = now();
    let mut daily_args = s(&["report", "daily"]);
    daily_args.extend(range(READ_DAYS)?);
    let failed = |state: &str, reason, why, remedy| Read {
        state: state.into(),
        last_try: Some(at.clone()),
        reason,
        problem: Some(why),
        remedy,
        held_for: (state == "endpoint").then(|| fingerprint(&path)).flatten(),
        ..before.clone()
    };
    let r = match call("daily", &daily_args)? {
        Call::Failed {
            state,
            reason,
            why,
            remedy,
        } => failed(state, reason, why, remedy),
        Call::Ok(v) => match parse_daily(&v) {
            Err(why) => failed(
                "failed",
                None,
                format!("{prog}'s daily report did not read: {why}"),
                None,
            ),
            Ok(d) => {
                // Another account's products and notices go with its days.
                let was: Option<String> = store
                    .conn
                    .query_row(
                        "SELECT source FROM affiliate_source WHERE id = 1",
                        [],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| CliError::Other(format!("database: {e}")))?;
                if was.as_deref() != Some(source_key(&d.store_id, &d.currency).as_str()) {
                    k.items = None;
                    k.notices = None;
                }
                store_days(store, &d, &at)?;
                let mut problems = Vec::new();
                let mut items_args = s(&["report", "items"]);
                items_args.extend(range(ITEM_DAYS)?);
                match call("items", &items_args)? {
                    Call::Ok(v) => match parse_items(&v) {
                        Ok(items) => {
                            k.items = Some(Items {
                                from: v["from"].as_str().unwrap_or_default().to_string(),
                                to: v["to"].as_str().unwrap_or_default().to_string(),
                                read_at: at.clone(),
                                items,
                            })
                        }
                        Err(why) => problems.push(format!("items: {why}")),
                    },
                    Call::Failed { why, .. } => problems.push(format!("items: {why}")),
                }
                match call("status", &s(&["status"]))? {
                    Call::Ok(v) => match parse_status(&v) {
                        Ok(notices) => {
                            k.notices = Some(Notices {
                                read_at: at.clone(),
                                notices,
                            })
                        }
                        Err(why) => problems.push(format!("notices: {why}")),
                    },
                    Call::Failed { why, .. } => problems.push(format!("notices: {why}")),
                }
                Read {
                    state: "ok".into(),
                    last_try: Some(at.clone()),
                    last_ok: Some(at.clone()),
                    from: Some(d.from),
                    to: Some(d.to),
                    reason: None,
                    problem: (!problems.is_empty()).then(|| problems.join("; ")),
                    remedy: None,
                    held_for: None,
                }
            }
        },
    };
    let mut r = r;
    if let Some(a) = aside {
        r.problem = Some(match r.problem {
            Some(p) if p.contains(&a) => p,
            Some(p) => format!("{a}; {p}"),
            None => a,
        });
    }
    k.last = r.clone();
    keep(data, &k)?;
    Ok(r)
}

/// One day's figures; `None` for a day no read covered.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Day {
    pub day: String,
    pub clicks: Option<i64>,
    pub items_ordered: Option<i64>,
    pub items_shipped: Option<i64>,
    pub returns: Option<i64>,
    pub revenue: Option<String>,
    pub earnings: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Totals {
    pub clicks: i64,
    pub items_ordered: i64,
    pub items_shipped: i64,
    pub returns: i64,
    pub revenue: String,
    pub earnings: String,
    /// Items ordered per click, in percent; absent with no clicks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversion_pct: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ItemsView {
    pub from: String,
    pub to: String,
    pub read_at: String,
    pub list: Vec<Item>,
    pub more: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct View {
    pub schema: &'static str,
    /// Whether a profile is set.
    pub configured: bool,
    /// The Associates store id the figures are of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    pub read: Read,
    /// Local days, as Amazon's report gives them.
    pub days: Vec<Day>,
    pub totals: Totals,
    /// Days in the range some read covered.
    pub days_read: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<ItemsView>,
    pub notices: Vec<Notice>,
    /// `amz-assoc`'s calls, newest first, with their exit codes.
    pub runs: Vec<Run>,
}

/// Items ordered per click, in percent to two places.
pub fn conversion(ordered: i64, clicks: i64) -> Option<String> {
    (clicks > 0).then(|| {
        let bp = (ordered * 10_000 + clicks / 2) / clicks;
        format!("{}.{:02}", bp / 100, bp % 100)
    })
}

/// The last `days` local days, ending today.
pub fn view(cfg: &Config, store: &Store, days: i64) -> Result<View, CliError> {
    view_until(cfg, store, days, local_today())
}

pub fn view_until(cfg: &Config, store: &Store, days: i64, today: Date) -> Result<View, CliError> {
    let days = days.clamp(1, KEEP_DAYS);
    let sql = |e: rusqlite::Error| CliError::Other(format!("database: {e}"));
    let from = today
        .checked_sub(jiff::Span::new().days(days - 1))
        .map_err(|e| CliError::Other(e.to_string()))?;
    type Fig = (i64, i64, i64, i64, i64, i64);
    let by_day: std::collections::HashMap<String, Fig> = {
        let mut st = store
            .conn
            .prepare(
                "SELECT day, clicks, ordered, shipped, returns, revenue_cents, earnings_cents
                 FROM affiliate_days WHERE day BETWEEN ?1 AND ?2",
            )
            .map_err(sql)?;
        let rows = st
            .query_map(params![from.to_string(), today.to_string()], |r| {
                Ok((
                    r.get(0)?,
                    (
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ),
                ))
            })
            .map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)?
    };
    let (mut out, mut sum, mut read) = (Vec::new(), (0, 0, 0, 0, 0, 0), 0);
    let mut d = from;
    while d <= today {
        let k = d.to_string();
        let f = by_day.get(&k);
        if let Some(&(c, o, s, r, rev, e)) = f {
            read += 1;
            sum = (
                sum.0 + c,
                sum.1 + o,
                sum.2 + s,
                sum.3 + r,
                sum.4 + rev,
                sum.5 + e,
            );
        }
        out.push(Day {
            day: k,
            clicks: f.map(|f| f.0),
            items_ordered: f.map(|f| f.1),
            items_shipped: f.map(|f| f.2),
            returns: f.map(|f| f.3),
            revenue: f.map(|f| decimal(f.4)),
            earnings: f.map(|f| decimal(f.5)),
        });
        d = d.tomorrow().map_err(|e| CliError::Other(e.to_string()))?;
    }
    let source: Option<String> = store
        .conn
        .query_row(
            "SELECT source FROM affiliate_source WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    let (store_id, currency) = match source.as_deref().and_then(|s| s.split_once(' ')) {
        Some((s, c)) => (Some(s.to_string()), Some(c.to_string())),
        None => (None, None),
    };
    // An unusable copy shows as a failed read that says why; the days in
    // the store are still shown.
    let k = kept(&store.dir).unwrap_or_else(|f| Kept {
        last: Read {
            state: "failed".into(),
            problem: Some(f.to_string()),
            ..Read::default()
        },
        ..Kept::default()
    });
    let items = k.items.map(|mut i| {
        i.items.sort_by(|a, b| {
            cents(&b.earnings)
                .cmp(&cents(&a.earnings))
                .then(b.clicks.cmp(&a.clicks))
                .then(a.title.cmp(&b.title))
        });
        let more = i.items.len().saturating_sub(TOP);
        i.items.truncate(TOP);
        ItemsView {
            from: i.from,
            to: i.to,
            read_at: i.read_at,
            list: i.items,
            more,
        }
    });
    let mut all = runs(&store.dir);
    all.reverse();
    all.truncate(RUNS_SHOWN);
    Ok(View {
        schema: "creator-portal-affiliate/v1",
        configured: configured(cfg).is_some(),
        store_id,
        currency,
        read: k.last,
        days: out,
        totals: Totals {
            clicks: sum.0,
            items_ordered: sum.1,
            items_shipped: sum.2,
            returns: sum.3,
            revenue: decimal(sum.4),
            earnings: decimal(sum.5),
            conversion_pct: conversion(sum.1, sum.0),
        },
        days_read: read,
        items,
        notices: k.notices.map(|n| n.notices).unwrap_or_default(),
        runs: all,
    })
}

/// The phone's copy of a view: the totals and when they were read, and
/// nothing else; what a field added later carries stays on this computer
/// until it is named here.
pub fn phone_copy(v: &View) -> Value {
    json!({
        "configured": v.configured,
        "currency": v.currency,
        "totals": v.totals,
        "days_read": v.days_read,
        "days_count": v.days.len(),
        "read": {"state": v.read.state, "last_ok": v.read.last_ok, "last_try": v.read.last_try},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    fn temp() -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "cp-affiliate-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn amounts_are_cents_and_back() {
        assert_eq!(cents("12.34"), Some(1234));
        assert_eq!(cents("0.5"), Some(50));
        assert_eq!(cents("7"), Some(700));
        assert_eq!(cents("-1.05"), Some(-105));
        assert_eq!(cents("1.005"), None);
        assert_eq!(cents("1,00"), None);
        assert_eq!(cents(""), None);
        assert_eq!(cents(".5"), None);
        assert_eq!(decimal(1234), "12.34");
        assert_eq!(decimal(-105), "-1.05");
        assert_eq!(decimal(0), "0.00");
    }

    #[test]
    fn conversion_is_ordered_per_click() {
        assert_eq!(conversion(0, 0), None);
        assert_eq!(conversion(0, 4), Some("0.00".into()));
        assert_eq!(conversion(1, 3), Some("33.33".into()));
        assert_eq!(conversion(2, 3), Some("66.67".into()));
    }

    #[test]
    fn daily_reads_the_fixture() {
        let d = parse_daily(&fixture("associates-daily.json")).unwrap();
        assert_eq!(d.store_id, "examplestore-20");
        assert_eq!(d.currency, "USD");
        assert_eq!(d.days.len(), 3);
        assert_eq!(d.days[2].clicks, 4);
        assert_eq!(d.days[1].earnings, 113);
    }

    #[test]
    fn a_missing_figure_is_an_error_not_a_zero() {
        let mut v = fixture("associates-daily.json");
        v["days"][0].as_object_mut().unwrap().remove("clicks");
        assert!(parse_daily(&v).unwrap_err().contains("clicks"));
        let mut v = fixture("associates-daily.json");
        v["days"][0]["earnings"]["amount"] = json!("a lot");
        assert!(parse_daily(&v).is_err());
        let mut v = fixture("associates-daily.json");
        v["schema"] = json!("associates-daily/v2");
        assert!(parse_daily(&v).is_err());
    }

    #[test]
    fn items_and_notices_read_the_fixtures() {
        let i = parse_items(&fixture("associates-items.json")).unwrap();
        assert_eq!(i.len(), 2);
        assert_eq!(i[0].earnings, "1.13");
        let n = parse_status(&fixture("associates-status.json")).unwrap();
        assert_eq!(n.len(), 2);
        assert_eq!(n[0].kind, "tax_info_missing");
    }

    #[test]
    fn counts_and_amounts_out_of_bounds_are_errors() {
        let mut v = fixture("associates-daily.json");
        v["days"][0]["clicks"] = json!(-1);
        assert!(parse_daily(&v).unwrap_err().contains("clicks"));
        let mut v = fixture("associates-daily.json");
        v["days"][0]["clicks"] = json!(i64::MAX);
        assert!(parse_daily(&v).is_err());
        assert_eq!(cents("10000000000.01"), None);
        assert_eq!(cents("10000000000.00"), Some(MAX_CENTS));
        assert_eq!(
            cents("-25.00"),
            Some(-2500),
            "a return can take earnings below zero"
        );
    }

    #[test]
    fn an_unusable_copy_is_said_and_set_aside() {
        let dir = temp();
        let store = Store::open(&dir).unwrap();
        std::fs::write(
            record(&dir),
            r#"{"schema": "creator-portal-affiliate-read/v9", "last": {"state": "endpoint"}}"#,
        )
        .unwrap();
        let cfg = Config {
            affiliate_profile: Some("p".into()),
            affiliate_program: Some("/nonexistent/amz-assoc".into()),
            ..Default::default()
        };
        let v = view_until(&cfg, &store, 7, "2026-01-03".parse().unwrap()).unwrap();
        assert_eq!(v.read.state, "failed");
        assert!(v.read.problem.unwrap().contains("v9"));
        let r = read_on(&cfg, &store, true, "2026-01-03".parse().unwrap()).unwrap();
        assert_eq!(r.state, "missing");
        let aside: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("affiliate.json.unusable-")
            })
            .collect();
        assert_eq!(aside.len(), 1, "the old copy is kept beside");
        assert!(r.problem.unwrap().contains("set aside"));
        // Unusable again, on a day already read: the run reads nothing, and
        // the card still says why.
        std::fs::write(record(&dir), "not json").unwrap();
        log_run(&dir, &run(&format!("{}T12:00:00Z", local_today()), Some(0))).unwrap();
        let r = read_on(&cfg, &store, true, local_today()).unwrap();
        assert_eq!(r.state, "missing");
        let cfg = Config {
            affiliate_program: Some("/bin/sh".into()),
            ..cfg
        };
        std::fs::write(record(&dir), "not json").unwrap();
        let r = read_on(&cfg, &store, true, local_today()).unwrap();
        assert_eq!(r.state, "waiting");
        assert!(last(&dir).problem.unwrap().contains("set aside"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn states_follow_the_reason() {
        assert_eq!(state_of(3, Some("signin_required")), "signin");
        assert_eq!(state_of(3, Some("bot_check")), "signin");
        assert_eq!(state_of(5, Some("browser_busy")), "later");
        assert_eq!(state_of(5, Some("report_endpoint")), "endpoint");
        assert_eq!(state_of(1, Some("window_visible")), "window");
        assert_eq!(state_of(2, None), "failed");
        let (c, code, reason) = classify(
            Raw::Exited {
                code: Some(3),
                stdout: fixture("associates-error-signin.json").to_string(),
                stderr: String::new(),
            },
            "amz-assoc",
        );
        assert_eq!(
            (code, reason.as_deref()),
            (Some(3), Some("signin_required"))
        );
        match c {
            Call::Failed { state, remedy, .. } => {
                assert_eq!(state, "signin");
                assert!(remedy.unwrap().contains("auth login"));
            }
            other => panic!("{other:?}"),
        }
    }

    fn run(at: &str, code: Option<i32>) -> Run {
        Run {
            at: at.into(),
            command: "daily".into(),
            code,
            reason: None,
            seconds: 6.0,
            scheduled: true,
        }
    }

    #[test]
    fn a_day_is_held_after_a_read_or_a_sign_in() {
        // Noon UTC is the same local day in every zone within ±11 hours.
        let today: Date = "2026-12-14".parse().unwrap();
        let noon = |d: &str| format!("{d}T12:00:00Z");
        assert_eq!(held_today(&[], today), None);
        assert_eq!(
            held_today(&[run(&noon("2026-12-13"), Some(0))], today),
            None
        );
        assert!(held_today(&[run(&noon("2026-12-14"), Some(0))], today).is_some());
        assert!(held_today(&[run(&noon("2026-12-14"), Some(3))], today).is_some());
        assert!(held_today(&[run(&noon("2026-12-14"), Some(1))], today).is_some());
        let later = vec![run(&noon("2026-12-14"), Some(5)); TRIES_A_DAY - 1];
        assert_eq!(held_today(&later, today), None);
        let enough = vec![run(&noon("2026-12-14"), Some(5)); TRIES_A_DAY];
        assert!(held_today(&enough, today).is_some());
    }

    #[test]
    fn another_store_replaces_the_figures() {
        let dir = temp();
        let store = Store::open(&dir).unwrap();
        let mut d = parse_daily(&fixture("associates-daily.json")).unwrap();
        store_days(&store, &d, "2026-01-03T12:00:00Z").unwrap();
        let cfg = Config::default();
        let to: Date = "2026-01-03".parse().unwrap();
        let v = view_until(&cfg, &store, 7, to).unwrap();
        assert_eq!(v.days_read, 3);
        assert_eq!(v.totals.clicks, 7);
        assert_eq!(v.totals.earnings, "1.13");
        assert_eq!(v.totals.conversion_pct.as_deref(), Some("14.29"));
        assert_eq!(v.store_id.as_deref(), Some("examplestore-20"));
        assert_eq!(v.days[0].clicks, None, "a day never read is not a zero");
        d.store_id = "otherstore-20".into();
        d.days.truncate(1);
        store_days(&store, &d, "2026-01-03T13:00:00Z").unwrap();
        let v = view_until(&cfg, &store, 7, to).unwrap();
        assert_eq!(v.days_read, 1);
        assert_eq!(v.store_id.as_deref(), Some("otherstore-20"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    fn stub(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("amz-stub");
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn a_read_runs_three_calls_and_logs_each() {
        let dir = temp();
        let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        // `--profile p report daily …`, `--profile p status --json`.
        let script = format!(
            "#!/bin/sh\ncase \"$3 $4\" in\n 'report daily') cat '{0}/associates-daily.json';;\n 'report items') cat '{0}/associates-items.json';;\n *) cat '{0}/associates-status.json';;\nesac\n",
            fx.display()
        );
        let prog = stub(&dir, &script);
        let cfg = Config {
            affiliate_profile: Some("p".into()),
            affiliate_program: Some(prog.display().to_string()),
            ..Default::default()
        };
        let store = Store::open(&dir).unwrap();
        let today: Date = "2026-01-03".parse().unwrap();
        let r = read_on(&cfg, &store, true, today).unwrap();
        assert_eq!(r.state, "ok", "{r:?}");
        assert_eq!(r.problem, None);
        let log = runs(&dir);
        let cmds: Vec<_> = log.iter().map(|r| (r.command.as_str(), r.code)).collect();
        assert_eq!(
            cmds,
            [("daily", Some(0)), ("items", Some(0)), ("status", Some(0))]
        );
        let v = view_until(&cfg, &store, 7, today).unwrap();
        assert_eq!(v.items.as_ref().unwrap().list.len(), 2);
        assert_eq!(v.notices.len(), 2);
        assert_eq!(v.runs.len(), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_sign_in_keeps_the_figures_and_holds_the_day() {
        let dir = temp();
        let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let store = Store::open(&dir).unwrap();
        let d = parse_daily(&fixture("associates-daily.json")).unwrap();
        store_days(&store, &d, "2026-01-02T12:00:00Z").unwrap();
        let prog = stub(
            &dir,
            &format!(
                "#!/bin/sh\ncat '{}/associates-error-signin.json'\nexit 3\n",
                fx.display()
            ),
        );
        let cfg = Config {
            affiliate_profile: Some("p".into()),
            affiliate_program: Some(prog.display().to_string()),
            ..Default::default()
        };
        let today = local_today();
        let r = read_on(&cfg, &store, true, today).unwrap();
        assert_eq!(r.state, "signin");
        assert_eq!(r.reason.as_deref(), Some("signin_required"));
        assert!(r.remedy.as_deref().unwrap().contains("auth login"));
        assert_eq!(
            runs(&dir).len(),
            1,
            "no items or status after a failed daily read"
        );
        // The next scheduled run that day leaves it alone; one interactively reads.
        let again = read_on(&cfg, &store, true, today).unwrap();
        assert_eq!(again.state, "waiting");
        assert_eq!(runs(&dir).len(), 1);
        let asked = read_on(&cfg, &store, false, today).unwrap();
        assert_eq!(asked.state, "signin");
        assert_eq!(runs(&dir).len(), 2);
        let v = view_until(&cfg, &store, 7, "2026-01-03".parse().unwrap()).unwrap();
        assert_eq!(v.totals.clicks, 7, "the last good figures stay");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_changed_address_holds_until_the_program_changes() {
        let dir = temp();
        let prog = stub(
            &dir,
            "#!/bin/sh\necho '{\"error\":{\"code\":\"upstream\",\"message\":\"gone\",\"reason\":\"report_endpoint\"}}'\nexit 5\n",
        );
        let cfg = Config {
            affiliate_profile: Some("p".into()),
            affiliate_program: Some(prog.display().to_string()),
            ..Default::default()
        };
        let store = Store::open(&dir).unwrap();
        let today: Date = "2026-01-03".parse().unwrap();
        let r = read_on(&cfg, &store, true, today).unwrap();
        assert_eq!(r.state, "endpoint");
        let tomorrow: Date = "2026-01-04".parse().unwrap();
        assert_eq!(
            read_on(&cfg, &store, true, tomorrow).unwrap().state,
            "endpoint"
        );
        assert_eq!(runs(&dir).len(), 1, "held across days");
        // A new build: written again, a different size.
        stub(&dir, "#!/bin/sh\necho '{\"error\":{\"message\":\"gone\",\"reason\":\"report_endpoint\"}}'\nexit 5\n");
        read_on(&cfg, &store, true, tomorrow).unwrap();
        assert_eq!(runs(&dir).len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_phone_copy_carries_only_totals() {
        let dir = temp();
        let store = Store::open(&dir).unwrap();
        let d = parse_daily(&fixture("associates-daily.json")).unwrap();
        store_days(&store, &d, "2026-01-03T12:00:00Z").unwrap();
        let cfg = Config {
            affiliate_profile: Some("p".into()),
            ..Default::default()
        };
        let v = view_until(&cfg, &store, 7, "2026-01-03".parse().unwrap()).unwrap();
        let c = phone_copy(&v).to_string();
        assert!(c.contains("\"clicks\":7"));
        for absent in ["examplestore", "2026-01-01", "asin", "notices", "runs"] {
            assert!(!c.contains(absent), "{absent} in {c}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
