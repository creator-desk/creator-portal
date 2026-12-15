//! What each view shows, built from the snapshot store and the library's
//! records. The same documents serve the web page and `--json`.
//!
//! Numbers carry their age: every count says when it was read (`as_of`), and
//! a platform whose last snapshot failed says so beside its numbers. A
//! series over time has a `null` at every hour with no stored snapshot, and a
//! platform's total also at an hour that read only some of its posts, so a
//! chart breaks the line there instead of drawing across it.

use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::{tz::TimeZone, Timestamp, ToSpan};
use pk_cli_core::CliError;
use pk_cli_social::PostCounts;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

use crate::config::Config;
use crate::plan::{self, Calendar, Join, LedgerPost};
use crate::store::{hour_of, sql, Hold, Store};

pub const METRICS: [&str; 5] = ["views", "likes", "comments", "shares", "saves"];

/// How many hours past its pace a platform's last good snapshot may be
/// before its numbers count as stale: 3 hours for an hourly platform.
const STALE_GRACE_HOURS: i64 = 2;

#[derive(Debug, Clone, Serialize)]
pub struct PlatformStatus {
    pub platform: String,
    pub program: String,
    /// Hours between its scheduled reads (`read_every`).
    pub read_every: u32,
    /// The profile its tool is given; none when none is set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// `ok`, `stale` (the last good snapshot is older than its pace and two
    /// hours more: three hours for an hourly platform),
    /// `held` (waits for a person), `signin` (the sign-in needs renewing),
    /// `blocked` (the platform has blocked the app), `unavailable`, `missing`, `busy`, `timeout`, `failed`,
    /// `profile` (its tool wants another `--profile`), `account` (the profile is not the account stored),
    /// `unverified` (which build its tool is could not be told, several runs in a row), `never`.
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_ok: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_try: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold: Option<Hold>,
}

struct LastRun {
    at: String,
    state: String,
    detail: Option<String>,
}

pub fn status(cfg: &Config, store: &Store) -> Result<Vec<PlatformStatus>, CliError> {
    let mut out = Vec::new();
    let now = Timestamp::now();
    for p in cfg.platforms() {
        // The last run, or a recheck made since (`recheck.rs`).
        let last: Option<LastRun> = store
            .conn
            .query_row(
                "SELECT at, state, detail FROM (
                   SELECT finished_at AS at, state, detail, id, 0 AS recheck FROM runs
                   WHERE platform = ?1 AND state NOT IN ('skipped', 'unchecked')
                   UNION ALL
                   SELECT at, state, detail, run, 1 FROM rechecks
                   WHERE platform = ?1 AND state IS NOT NULL)
                 ORDER BY id DESC, recheck DESC LIMIT 1",
                params![p.name],
                |r| {
                    Ok(LastRun {
                        at: r.get(0)?,
                        state: r.get(1)?,
                        detail: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(sql)?;
        let last_ok: Option<(String, Option<String>, Option<String>)> = store
            .conn
            .query_row(
                "SELECT finished_at, mode, cli_version FROM runs WHERE platform = ?1 AND state = 'ok' ORDER BY id DESC LIMIT 1",
                params![p.name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(sql)?;
        let hold = store.hold(&p.name)?;
        let (mut state, detail) = match (&hold, &last) {
            (Some(h), _) => ("held".to_string(), Some(h.reason.clone())),
            (None, Some(l)) => (l.state.clone(), l.detail.clone()),
            (None, None) => ("never".to_string(), Some("no snapshot yet".into())),
        };
        let every = cfg.every(&p);
        let stale_after = i64::from(every) + STALE_GRACE_HOURS;
        if state == "ok" {
            let fresh = last_ok
                .as_ref()
                .and_then(|(t, _, _)| t.parse::<Timestamp>().ok())
                .is_some_and(|t| now.duration_since(t).as_hours() < stale_after);
            if !fresh {
                state = "stale".into();
            }
        }
        out.push(PlatformStatus {
            platform: p.name.clone(),
            program: p.program.clone(),
            read_every: every,
            profile: p.profile.as_ref().map(|n| n.to_string()),
            state,
            detail,
            last_ok: last_ok.as_ref().map(|l| l.0.clone()),
            last_try: last.as_ref().map(|l| l.at.clone()),
            mode: last_ok.as_ref().and_then(|l| l.1.clone()),
            cli_version: last_ok.as_ref().and_then(|l| l.2.clone()),
            hold,
        });
    }
    Ok(out)
}

/// One stored post with its newest counts and what it is joined to.
#[derive(Debug, Clone, Serialize)]
pub struct PostRow {
    pub platform: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub design: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joined_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    /// For a post no record joins: the one design whose title is exactly
    /// the post's (or the post's without " Clock Face"). A suggestion the
    /// person confirms with `link --suggested` or the page's Link, never a
    /// join by itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested: Option<String>,
    pub counts: PostCounts,
    /// When the counts were read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    /// The last time a snapshot saw the post.
    pub last_seen: String,
}

/// The records a view joins posts with.
pub struct Records {
    pub calendar: Calendar,
    pub ledger: Vec<LedgerPost>,
    pub links: Vec<(String, String, String)>,
    /// Links made by confirming a suggestion: outranked by every record.
    pub suggested_links: Vec<(String, String, String)>,
    /// Problems reading them, shown beside the view rather than failing it.
    pub warnings: Vec<String>,
    /// What the posting scheduler recorded about each send; none when its
    /// state file is not configured.
    pub sent: Option<crate::sent::SentLog>,
    /// Each platform's newest successful snapshot.
    pub checked: BTreeMap<String, String>,
}

pub fn records(cfg: &Config, store: &Store) -> Result<Records, CliError> {
    let names: Vec<String> = cfg.platforms().into_iter().map(|p| p.name).collect();
    let mut warnings = Vec::new();
    let calendar = match crate::config::path(&cfg.plan_dir) {
        Some(dir) => plan::load_calendar(&dir, &names).unwrap_or_else(|e| {
            warnings.push(e.to_string());
            Calendar::default()
        }),
        None => Calendar::default(),
    };
    warnings.extend(calendar.warnings.iter().cloned());
    let mut ledger = Vec::new();
    for l in &cfg.ledgers {
        match plan::load_ledger(l) {
            Ok(mut posts) => ledger.append(&mut posts),
            Err(e) => warnings.push(e.to_string()),
        }
    }
    // The scheduler's records name what it sent by the address it was given
    // back, which joins a post sent under another id (TikTok, through Buffer).
    // A file that cannot be read leaves the records unread, and says so:
    // never "the scheduler recorded no send".
    let sent =
        crate::config::path(&cfg.scheduler_state).and_then(|path| match crate::sent::load(&path) {
            Ok(log) => Some(log),
            Err(e) => {
                warnings.push(e.to_string());
                None
            }
        });
    let sent = sent.map(|log| crate::sent::SentLog {
        tz: Some(calendar.tz()),
        ..log
    });
    if let Some(s) = &sent {
        warnings.extend(s.warnings.iter().cloned());
        if let Some(at) = s.old_since(Timestamp::now()) {
            warnings.push(format!(
                "the scheduler last wrote its records at {at}: they may be out of date"
            ));
        }
        ledger.extend(s.ledger());
    }
    // Each platform's newest good read, for the calendar; a store that
    // cannot say leaves it empty and the views up.
    let checked = last_good_reads(store).unwrap_or_else(|e| {
        warnings.push(format!("cannot read when each platform was last read: {e}"));
        BTreeMap::new()
    });
    Ok(Records {
        calendar,
        ledger,
        links: store.links()?,
        suggested_links: store.suggested_links()?,
        warnings,
        sent,
        checked,
    })
}

/// Each platform's newest successful snapshot.
fn last_good_reads(store: &Store) -> Result<BTreeMap<String, String>, CliError> {
    let mut st = store
        .conn
        .prepare("SELECT platform, MAX(finished_at) FROM runs WHERE state = 'ok' GROUP BY platform")
        .map_err(sql)?;
    let rows = st
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(sql)?;
    let mut out = BTreeMap::new();
    for row in rows {
        if let (p, Some(at)) = row.map_err(sql)? {
            out.insert(p, at);
        }
    }
    Ok(out)
}

/// Every stored post with its newest counts.
pub fn posts(store: &Store, rec: &Records) -> Result<Vec<PostRow>, CliError> {
    let mut st = store
        .conn
        .prepare(
            "SELECT p.platform, p.id, p.url, p.title, p.caption, p.kind, p.visibility, p.published_at, p.scheduled_at,
                    p.last_seen, c.at, c.views, c.likes, c.comments, c.shares, c.saves
             FROM posts p
             LEFT JOIN counts c ON c.platform = p.platform AND c.post_id = p.id
               AND c.hour = (SELECT MAX(hour) FROM counts WHERE platform = p.platform AND post_id = p.id)
             ORDER BY COALESCE(p.published_at, p.scheduled_at, p.first_seen) DESC",
        )
        .map_err(sql)?;
    let n = |v: Option<i64>| v.map(|x| x as u64);
    let rows = st
        .query_map([], |r| {
            Ok(PostRow {
                platform: r.get(0)?,
                id: r.get(1)?,
                url: r.get(2)?,
                title: r.get(3)?,
                caption: r.get(4)?,
                kind: r.get(5)?,
                visibility: r.get(6)?,
                published_at: r.get(7)?,
                scheduled_at: r.get(8)?,
                last_seen: r.get(9)?,
                as_of: r.get(10)?,
                counts: PostCounts {
                    views: n(r.get(11)?),
                    likes: n(r.get(12)?),
                    comments: n(r.get(13)?),
                    shares: n(r.get(14)?),
                    saves: n(r.get(15)?),
                },
                design: None,
                joined_by: None,
                suggested: None,
                variant: None,
                series: None,
            })
        })
        .map_err(sql)?;
    let mut posts: Vec<PostRow> = rows.collect::<Result<_, _>>().map_err(sql)?;
    let mut urls = plan::Addresses::default();
    for p in &posts {
        if let Some(url) = &p.url {
            urls.add(&p.platform, url, &p.id);
        }
    }
    let joins = plan::joins(
        &rec.links,
        &rec.suggested_links,
        &rec.ledger,
        &rec.calendar,
        &urls,
    );
    let series_of = series_by_design(&rec.calendar);
    for p in &mut posts {
        if let Some(Join {
            design,
            by,
            variant,
        }) = joins.get(&(p.platform.clone(), p.id.clone()))
        {
            p.series = series_of.get(design).cloned();
            p.design = Some(design.clone());
            p.joined_by = Some(by.to_string());
            p.variant = variant.clone();
        }
    }
    Ok(posts)
}

fn series_by_design(cal: &Calendar) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for e in &cal.entries {
        if let Some(s) = &e.series {
            m.entry(e.design.clone()).or_insert_with(|| s.clone());
        }
    }
    m
}

#[derive(Debug, Clone, Serialize)]
pub struct Design {
    pub slug: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_title: Option<String>,
    /// Planned dates in the calendar.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub planned: Vec<String>,
    pub posts: Vec<PostRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Content {
    pub designs: Vec<Design>,
    /// Posts no record joins to a design.
    pub unjoined: Vec<PostRow>,
    /// The day the plan starts posting on each platform, so a platform with
    /// nothing yet can say when it begins.
    pub starts: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Every post with its join, and for an unjoined post the design its
/// title suggests: the content view's posts, flat.
pub fn content_posts(store: &Store, rec: &Records) -> Result<Vec<PostRow>, CliError> {
    let c = content(store, rec)?;
    let mut out: Vec<PostRow> = c.designs.into_iter().flat_map(|d| d.posts).collect();
    out.extend(c.unjoined);
    Ok(out)
}

pub fn content(store: &Store, rec: &Records) -> Result<Content, CliError> {
    let posts = posts(store, rec)?;
    let mut designs: BTreeMap<String, Design> = BTreeMap::new();
    let design = |slug: &str| -> Design {
        Design {
            slug: slug.to_string(),
            title: slug.to_string(),
            series: None,
            series_title: None,
            planned: Vec::new(),
            posts: Vec::new(),
        }
    };
    for e in &rec.calendar.entries {
        let d = designs
            .entry(e.design.clone())
            .or_insert_with(|| design(&e.design));
        if let Some(t) = &e.title {
            d.title = t.clone();
        }
        if d.series.is_none() {
            d.series = e.series.clone();
            d.series_title = e.series.as_deref().map(|s| rec.calendar.series_title(s));
        }
        d.planned.push(e.date.clone());
    }
    for l in &rec.ledger {
        let d = designs
            .entry(l.design.clone())
            .or_insert_with(|| design(&l.design));
        if d.title == d.slug && l.variant.as_deref() == Some("art") {
            if let Some(t) = &l.title {
                d.title = t.clone();
            }
        }
    }
    let mut unjoined = Vec::new();
    for p in posts {
        match p.design.clone() {
            Some(slug) => designs
                .entry(slug.clone())
                .or_insert_with(|| design(&slug))
                .posts
                .push(p),
            None => unjoined.push(p),
        }
    }
    suggest(&designs, &mut unjoined);
    let mut designs: Vec<Design> = designs.into_values().collect();
    designs.sort_by(|a, b| {
        let newest = |d: &Design| d.posts.iter().filter_map(|p| p.published_at.clone()).max();
        newest(b).cmp(&newest(a)).then(a.title.cmp(&b.title))
    });
    Ok(Content {
        designs,
        unjoined,
        starts: rec.calendar.starts.clone(),
        warnings: rec.warnings.clone(),
    })
}

/// One standing suggestion: an unjoined post and the design its title names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Suggestion {
    pub platform: String,
    pub post_id: String,
    pub design: String,
}

/// Every suggestion standing now, newest post first.
pub fn suggestions(store: &Store, rec: &Records) -> Result<Vec<Suggestion>, CliError> {
    Ok(content(store, rec)?
        .unjoined
        .into_iter()
        .filter_map(|p| {
            Some(Suggestion {
                design: p.suggested?,
                platform: p.platform,
                post_id: p.id,
            })
        })
        .collect())
}

/// Link the posts the person confirmed, each only if it is still unjoined
/// and still suggests that design: a page shown before a ledger caught up,
/// or before another link, links nothing it no longer showed. Returns the
/// ones linked and the ones skipped.
pub fn link_suggested(
    store: &Store,
    rec: &Records,
    confirmed: &[Suggestion],
) -> Result<(Vec<Suggestion>, Vec<Suggestion>), CliError> {
    let standing = suggestions(store, rec)?;
    let (candidates, mut skipped): (Vec<Suggestion>, Vec<Suggestion>) = confirmed
        .iter()
        .cloned()
        .partition(|s| standing.contains(s));
    // One transaction that never replaces a link: one made meanwhile (in
    // another tab, or from a shell) wins, and its post is reported skipped.
    let stored = store.link_suggestions(
        candidates
            .iter()
            .map(|s| (s.platform.as_str(), s.post_id.as_str(), s.design.as_str())),
    )?;
    let mut linked = Vec::new();
    for (s, ok) in candidates.into_iter().zip(stored) {
        if ok {
            linked.push(s);
        } else {
            skipped.push(s);
        }
    }
    Ok((linked, skipped))
}

/// Suggest a design for each unjoined post whose title is exactly one
/// design's title, or else that title followed by " Clock Face". A title
/// two designs share suggests nothing.
fn suggest(designs: &BTreeMap<String, Design>, unjoined: &mut [PostRow]) {
    let mut by_title: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    for d in designs.values().filter(|d| d.title != d.slug) {
        by_title
            .entry(d.title.trim())
            .and_modify(|s| *s = None)
            .or_insert(Some(d.slug.as_str()));
    }
    for p in unjoined.iter_mut() {
        let Some(title) = p.title.as_deref().map(str::trim) else {
            continue;
        };
        // The whole title first: a design may itself be called "… Clock Face".
        let found = match by_title.get(title) {
            Some(hit) => *hit,
            None => title
                .strip_suffix(" Clock Face")
                .and_then(|base| by_title.get(base).copied().flatten()),
        };
        p.suggested = found.map(str::to_string);
    }
}

/// A post's counts at every hour from its first snapshot to its last; an
/// hour with none stored is all `null`.
#[derive(Debug, Clone, Serialize)]
pub struct HistoryPoint {
    pub hour: String,
    #[serde(flatten)]
    pub counts: PostCounts,
    /// Whether a snapshot was stored for this hour.
    pub stored: bool,
}

pub fn history(
    store: &Store,
    platform: &str,
    post_id: &str,
) -> Result<Vec<HistoryPoint>, CliError> {
    let mut st = store
        .conn
        .prepare("SELECT hour, views, likes, comments, shares, saves FROM counts WHERE platform = ?1 AND post_id = ?2 ORDER BY hour")
        .map_err(sql)?;
    let n = |v: Option<i64>| v.map(|x| x as u64);
    let rows: Vec<(String, PostCounts)> = st
        .query_map(params![platform, post_id], |r| {
            Ok((
                r.get(0)?,
                PostCounts {
                    views: n(r.get(1)?),
                    likes: n(r.get(2)?),
                    comments: n(r.get(3)?),
                    shares: n(r.get(4)?),
                    saves: n(r.get(5)?),
                },
            ))
        })
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?;
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return Ok(Vec::new());
    };
    let by_hour: HashMap<String, PostCounts> = rows.iter().cloned().collect();
    Ok(hours_between(&first.0, &last.0)
        .into_iter()
        .map(|h| match by_hour.get(&h) {
            Some(c) => HistoryPoint {
                hour: h,
                counts: c.clone(),
                stored: true,
            },
            None => HistoryPoint {
                hour: h,
                counts: PostCounts::default(),
                stored: false,
            },
        })
        .collect())
}

/// Every post's views, likes and comments at each hour of the last `days`
/// days (1-30), from one query: the page's sparklines. An hour without a
/// reading is null, never the previous value carried over.
#[derive(Debug, Clone, Serialize)]
pub struct Sparks {
    pub hours: Vec<String>,
    /// Keyed `platform:post`, then by measure, aligned to `hours`.
    pub posts: BTreeMap<String, BTreeMap<&'static str, Vec<Option<u64>>>>,
}

pub fn sparks(store: &Store, days: i64) -> Result<Sparks, CliError> {
    sparks_at(store, days, Timestamp::now())
}

fn sparks_at(store: &Store, days: i64, now: Timestamp) -> Result<Sparks, CliError> {
    let since_t = now
        .checked_sub((days.clamp(1, 30) * 24).hours())
        .unwrap_or(now);
    let since = hour_of(since_t);
    let first: Option<String> = store
        .conn
        .query_row(
            "SELECT MIN(hour) FROM counts WHERE hour >= ?1",
            params![since],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let Some(first) = first else {
        return Ok(Sparks {
            hours: Vec::new(),
            posts: BTreeMap::new(),
        });
    };
    let hours = hours_between(&first, &hour_of(now));
    let index: HashMap<&str, usize> = hours
        .iter()
        .enumerate()
        .map(|(i, h)| (h.as_str(), i))
        .collect();
    let mut st = store
        .conn
        .prepare(
            "SELECT platform, post_id, hour, views, likes, comments FROM counts WHERE hour >= ?1",
        )
        .map_err(sql)?;
    let rows = st
        .query_map(params![first], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                [
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                ],
            ))
        })
        .map_err(sql)?;
    let mut posts: BTreeMap<String, BTreeMap<&'static str, Vec<Option<u64>>>> = BTreeMap::new();
    for row in rows {
        let (platform, post, hour, values) = row.map_err(sql)?;
        let Some(&i) = index.get(hour.as_str()) else {
            continue;
        };
        let entry = posts
            .entry(format!("{platform}:{post}"))
            .or_insert_with(|| {
                ["views", "likes", "comments"]
                    .into_iter()
                    .map(|m| (m, vec![None; hours.len()]))
                    .collect()
            });
        for (m, v) in ["views", "likes", "comments"].into_iter().zip(values) {
            entry.get_mut(m).expect("every measure")[i] = v.map(|x| x as u64);
        }
    }
    Ok(Sparks { hours, posts })
}

/// Every hour from `from` to `to`, both included, as the store keys them.
pub fn hours_between(from: &str, to: &str) -> Vec<String> {
    let (Ok(a), Ok(b)) = (from.parse::<Timestamp>(), to.parse::<Timestamp>()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut t = a;
    while t <= b && out.len() < 24 * 800 {
        out.push(hour_of(t));
        t = match t.checked_add(1.hour()) {
            Ok(n) => n,
            Err(_) => break,
        };
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub key: String,
    /// One value per hour of `Reception::hours`; `null` where none is stored.
    pub values: Vec<Option<u64>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SeriesTotal {
    pub series: String,
    pub title: String,
    pub posts: usize,
    pub totals: BTreeMap<String, Option<u64>>,
    pub by_platform: BTreeMap<String, BTreeMap<String, Option<u64>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HourBucket {
    /// Hour of day, 0–23, in `Reception::timezone`.
    pub hour: u8,
    pub posts: usize,
    /// The median of each metric over those posts' newest counts; `null`
    /// where none of them reports it.
    pub median: BTreeMap<String, Option<f64>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Reception {
    pub since: String,
    /// The first stored hour, when it is later than the range's start.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_starts: Option<String>,
    pub timezone: String,
    pub hours: Vec<String>,
    /// Per metric, one line per platform: the sum over its posts at each
    /// hour that read every one of them.
    pub platform_totals: BTreeMap<String, Vec<Line>>,
    /// Per platform, the hours that read only some of its posts: gaps in
    /// its totals, since a sum over fewer posts reads as a fall.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub partial: BTreeMap<String, Vec<String>>,
    /// One line per platform: followers at each hour.
    pub followers: Vec<Line>,
    pub series: Vec<SeriesTotal>,
    pub posting_hour: Vec<HourBucket>,
    pub status: Vec<PlatformStatus>,
}

/// The hours a platform was known to have a post.
struct Known {
    /// The first hour that read it.
    first: String,
    /// The first hour after its last reading at which the portal listed every
    /// post and did not find it. `None` while it may still be there.
    gone: Option<String>,
}

impl Known {
    fn at(&self, hour: &str) -> bool {
        self.first.as_str() <= hour && self.gone.as_deref().is_none_or(|g| g > hour)
    }
}

/// Every post with a reading, per platform. Only the portal's own list says
/// a post is gone: a watcher's log may follow the newest posts alone, and so
/// does a list as long as `limit`, which may have been cut there.
fn posts_known(store: &Store, limit: u32) -> Result<HashMap<String, Vec<Known>>, CliError> {
    let mut st = store
        .conn
        .prepare(
            "SELECT s.platform, s.first,
                    (SELECT MIN(r.hour) FROM runs r
                     WHERE r.platform = s.platform AND r.hour > s.last AND r.state = 'ok' AND r.posts < ?1)
             FROM (SELECT platform, MIN(hour) AS first, MAX(hour) AS last
                   FROM counts GROUP BY platform, post_id) s",
        )
        .map_err(sql)?;
    let mut rows = st.query(params![limit]).map_err(sql)?;
    let mut out: HashMap<String, Vec<Known>> = HashMap::new();
    while let Some(r) = rows.next().map_err(sql)? {
        out.entry(r.get(0).map_err(sql)?).or_default().push(Known {
            first: r.get(1).map_err(sql)?,
            gone: r.get(2).map_err(sql)?,
        });
    }
    Ok(out)
}

pub fn reception(
    cfg: &Config,
    store: &Store,
    rec: &Records,
    days: i64,
) -> Result<Reception, CliError> {
    let now = Timestamp::now();
    let since_t = now
        .checked_sub((days.clamp(1, 800) * 24).hours())
        .unwrap_or(now);
    let mut since = hour_of(since_t);
    // Before the first stored hour there is no history, not a gap: the
    // range starts there.
    let first: Option<String> = store
        .conn
        .query_row(
            "SELECT MIN(h) FROM (SELECT MIN(hour) AS h FROM counts WHERE hour >= ?1
                                 UNION ALL SELECT MIN(hour) FROM account_counts WHERE hour >= ?1)",
            params![since],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let history_starts = first.clone().filter(|f| *f > since);
    if let Some(f) = &history_starts {
        since = f.clone();
    }
    let hours = hours_between(&since, &hour_of(now));
    let index: HashMap<&str, usize> = hours
        .iter()
        .enumerate()
        .map(|(i, h)| (h.as_str(), i))
        .collect();
    let platforms: Vec<String> = cfg.platforms().into_iter().map(|p| p.name).collect();

    let mut totals: BTreeMap<String, Vec<Line>> = BTreeMap::new();
    for m in METRICS {
        totals.insert(
            m.to_string(),
            platforms
                .iter()
                .map(|p| Line {
                    key: p.clone(),
                    values: vec![None; hours.len()],
                })
                .collect(),
        );
    }
    let known = posts_known(store, cfg.post_limit())?;
    let mut partial: BTreeMap<String, Vec<String>> = BTreeMap::new();
    {
        let mut st = store
            .conn
            .prepare(
                "SELECT platform, hour, SUM(views), SUM(likes), SUM(comments), SUM(shares), SUM(saves), COUNT(*)
                 FROM counts WHERE hour >= ?1 GROUP BY platform, hour ORDER BY hour",
            )
            .map_err(sql)?;
        let mut rows = st.query(params![since]).map_err(sql)?;
        while let Some(r) = rows.next().map_err(sql)? {
            let platform: String = r.get(0).map_err(sql)?;
            let hour: String = r.get(1).map_err(sql)?;
            let (Some(pi), Some(&hi)) = (
                platforms.iter().position(|p| *p == platform),
                index.get(hour.as_str()),
            ) else {
                continue;
            };
            let read: i64 = r.get(7).map_err(sql)?;
            let all = known
                .get(&platform)
                .map_or(0, |posts| posts.iter().filter(|k| k.at(&hour)).count());
            if (read as usize) < all {
                partial.entry(platform).or_default().push(hour);
                continue;
            }
            for (mi, m) in METRICS.iter().enumerate() {
                let v: Option<i64> = r.get(2 + mi).map_err(sql)?;
                totals.get_mut(*m).unwrap()[pi].values[hi] = v.map(|x| x as u64);
            }
        }
    }

    let mut followers: Vec<Line> = platforms
        .iter()
        .map(|p| Line {
            key: p.clone(),
            values: vec![None; hours.len()],
        })
        .collect();
    {
        let mut st = store
            .conn
            .prepare("SELECT platform, hour, SUM(followers) FROM account_counts WHERE hour >= ?1 GROUP BY platform, hour")
            .map_err(sql)?;
        let mut rows = st.query(params![since]).map_err(sql)?;
        while let Some(r) = rows.next().map_err(sql)? {
            let platform: String = r.get(0).map_err(sql)?;
            let hour: String = r.get(1).map_err(sql)?;
            let v: Option<i64> = r.get(2).map_err(sql)?;
            if let (Some(pi), Some(&hi)) = (
                platforms.iter().position(|p| *p == platform),
                index.get(hour.as_str()),
            ) {
                followers[pi].values[hi] = v.map(|x| x as u64);
            }
        }
    }

    let posts = posts(store, rec)?;
    let mut series: BTreeMap<String, SeriesTotal> = BTreeMap::new();
    for p in posts.iter().filter(|p| p.series.is_some()) {
        let slug = p.series.clone().unwrap();
        let s = series.entry(slug.clone()).or_insert_with(|| SeriesTotal {
            title: rec.calendar.series_title(&slug),
            series: slug,
            posts: 0,
            totals: METRICS.iter().map(|m| (m.to_string(), None)).collect(),
            by_platform: BTreeMap::new(),
        });
        s.posts += 1;
        let bp = s
            .by_platform
            .entry(p.platform.clone())
            .or_insert_with(|| METRICS.iter().map(|m| (m.to_string(), None)).collect());
        for m in METRICS {
            if let Some(v) = metric(&p.counts, m) {
                *s.totals.get_mut(m).unwrap() = Some(s.totals[m].unwrap_or(0) + v);
                *bp.get_mut(m).unwrap() = Some(bp[m].unwrap_or(0) + v);
            }
        }
    }

    let tz = rec.calendar.tz();
    let mut by_hour: Vec<Vec<&PostRow>> = vec![Vec::new(); 24];
    for p in &posts {
        if let Some(h) = local_hour(p.published_at.as_deref(), &tz) {
            by_hour[h as usize].push(p);
        }
    }
    let posting_hour = by_hour
        .iter()
        .enumerate()
        .map(|(h, ps)| HourBucket {
            hour: h as u8,
            posts: ps.len(),
            median: METRICS
                .iter()
                .map(|m| {
                    (
                        m.to_string(),
                        median(ps.iter().filter_map(|p| metric(&p.counts, m)).collect()),
                    )
                })
                .collect(),
        })
        .collect();

    Ok(Reception {
        since,
        history_starts,
        timezone: tz.iana_name().unwrap_or("local").to_string(),
        hours,
        platform_totals: totals,
        partial,
        followers,
        series: series.into_values().collect(),
        posting_hour,
        status: status(cfg, store)?,
    })
}

pub fn metric(c: &PostCounts, m: &str) -> Option<u64> {
    match m {
        "views" => c.views,
        "likes" => c.likes,
        "comments" => c.comments,
        "shares" => c.shares,
        "saves" => c.saves,
        _ => None,
    }
}

fn local_hour(t: Option<&str>, tz: &TimeZone) -> Option<i8> {
    let t: Timestamp = t?.parse().ok()?;
    Some(t.to_zoned(tz.clone()).hour())
}

pub fn median(mut v: Vec<u64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2] as f64
    } else {
        (v[n / 2 - 1] + v[n / 2]) as f64 / 2.0
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct SlotView {
    pub platform: String,
    /// Absent when nothing planned the post.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planned_local: Option<String>,
    /// The local day this slot falls on (YYYY-MM-DD), which can be weeks
    /// from its entry's date: its planned day, or for a slot planned only as
    /// "posted before …", the day its post went out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub day: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planned_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// From evidence: `out` (a snapshot or the scheduler found the post on
    /// its platform), `planned` (still ahead), `due` (its time passed under
    /// two hours ago), `failed` (the scheduler recorded a failure and no post
    /// is found), `unconfirmed` (its time passed and neither says it is out;
    /// `reason` says why it cannot tell). Never `failed` on a guess.
    pub state: &'static str,
    /// Who found the post on the platform: `snapshot` (the portal's own
    /// read) or `scheduler` (its look-up after sending).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen_by: Option<&'static str>,
    /// When it was last found there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<String>,
    /// Its address on the platform.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Why a `failed` or `unconfirmed` slot is so, in words of this
    /// portal's own: never the text of an error, which can name a path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The scheduler's own words for its error, shown on this computer
    /// only: the phone copy leaves it out, with `sent`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What the scheduler recorded for this slot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<crate::sent::Sent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post: Option<PostRow>,
    /// Minutes the post went out after (positive) or before the plan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub off_by_minutes: Option<i64>,
    /// A post on the platform that no record joins to a design, published
    /// within three hours of the plan: perhaps this one. Never joined on its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub perhaps: Option<PostRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EntryView {
    pub date: String,
    /// Null for a post on no plan that no record joins to a design.
    pub design: Option<String>,
    pub title: String,
    /// Posts that went out on this day with no entry in the plan.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unplanned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub slots: Vec<SlotView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CalendarView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    pub from: String,
    pub to: String,
    pub entries: Vec<EntryView>,
    /// When the portal last looked for posts on each platform: its newest
    /// successful snapshot, keyed by platform.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub checked: BTreeMap<String, String>,
    /// When the scheduler last wrote its records. Absent when they are not
    /// read (`scheduler_state` unset or unreadable), or it never said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduler_checked: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

fn slot_day(planned_local: &str, post: Option<&PostRow>, tz: &TimeZone) -> Option<String> {
    if let Some(d) = planned_local.get(..10) {
        if d.parse::<jiff::civil::Date>().is_ok() {
            return Some(d.to_string());
        }
    }
    let at: Timestamp = post?.published_at.as_deref()?.parse().ok()?;
    Some(at.to_zoned(tz.clone()).date().to_string())
}

/// The posts that went out between two days and are in no entry's slot
/// (`placed`, by platform and id), one entry per design and day. A private
/// post has not gone out.
fn unplanned(
    posts: &[PostRow],
    placed: &HashSet<(String, String)>,
    titles: &HashMap<String, String>,
    rec: &Records,
    in_range: impl Fn(&str) -> bool,
) -> Vec<EntryView> {
    let tz = rec.calendar.tz();
    let mut entries: BTreeMap<(String, String), EntryView> = BTreeMap::new();
    for p in posts {
        if p.visibility.as_deref() == Some("private")
            || placed.contains(&(p.platform.clone(), p.id.clone()))
        {
            continue;
        }
        let Some(day) = slot_day("", Some(p), &tz).filter(|d| in_range(d)) else {
            continue;
        };
        let what = p
            .design
            .clone()
            .unwrap_or_else(|| format!("{} {}", p.platform, p.id));
        let entry = entries.entry((day.clone(), what)).or_insert_with(|| {
            let title = match &p.design {
                Some(d) => titles.get(d).or(Some(d)),
                None => p.title.as_ref(),
            };
            EntryView {
                date: day.clone(),
                design: p.design.clone(),
                title: title.unwrap_or(&p.id).clone(),
                unplanned: true,
                series: p.series.clone(),
                series_title: p.series.as_deref().map(|s| rec.calendar.series_title(s)),
                status: None,
                slots: Vec::new(),
            }
        });
        entry.slots.push(SlotView {
            platform: p.platform.clone(),
            planned_local: None,
            day: Some(day),
            planned_at: None,
            caption: None,
            state: "out",
            seen_by: Some("snapshot"),
            seen_at: Some(p.last_seen.clone()),
            url: p.url.clone(),
            reason: None,
            error: None,
            sent: None,
            post: Some(p.clone()),
            off_by_minutes: None,
            perhaps: None,
        });
    }
    entries.into_values().collect()
}

pub fn calendar(
    store: &Store,
    rec: &Records,
    from: &str,
    to: &str,
) -> Result<CalendarView, CliError> {
    let content = content(store, rec)?;
    let titles: HashMap<String, String> = content
        .designs
        .iter()
        .map(|d| (d.slug.clone(), d.title.clone()))
        .collect();
    let mut posts: Vec<PostRow> = content.designs.into_iter().flat_map(|d| d.posts).collect();
    posts.extend(content.unjoined);
    let now = Timestamp::now();
    let tz = rec.calendar.tz();
    let in_range = |d: &str| d >= from && d <= to;
    let scheduler_old = rec.sent.as_ref().and_then(|s| s.old_since(now));
    let mut entries = Vec::new();
    let mut placed = HashSet::new();
    for e in &rec.calendar.entries {
        let slots: Vec<SlotView> = e
            .slots
            .iter()
            .map(|s| {
                let planned: Option<Timestamp> =
                    s.planned_at.as_deref().and_then(|t| t.parse().ok());
                let mine: Vec<&PostRow> = posts
                    .iter()
                    .filter(|p| {
                        p.platform == s.platform && p.design.as_deref() == Some(e.design.as_str())
                    })
                    .filter(|p| s.post_id.as_ref().is_none_or(|id| *id == p.id))
                    .collect();
                let post = closest(&mine, planned).cloned();
                let off = match (&post, planned) {
                    (Some(p), Some(t)) => p
                        .published_at
                        .as_deref()
                        .and_then(|x| x.parse::<Timestamp>().ok())
                        .map(|x| x.duration_since(t).as_mins()),
                    _ => None,
                };
                let sent = rec
                    .sent
                    .as_ref()
                    .and_then(|l| l.find(&s.platform, &e.design, Some(&s.planned_local)))
                    .cloned();
                let ev = evidence(
                    post.as_ref(),
                    sent.as_ref(),
                    planned,
                    now,
                    &Seen {
                        platform: &s.platform,
                        checked: rec.checked.get(&s.platform).map(String::as_str),
                        scheduler_read: rec.sent.is_some(),
                        scheduler_old: scheduler_old.as_deref(),
                        tz: &tz,
                    },
                );
                let state = ev.state;
                let perhaps = if post.is_none() {
                    planned.and_then(|t| {
                        posts
                            .iter()
                            .filter(|p| p.platform == s.platform && p.design.is_none())
                            .filter_map(|p| {
                                let at: Timestamp = p.published_at.as_deref()?.parse().ok()?;
                                let gap = at.duration_since(t).as_mins().abs();
                                (gap <= 180).then_some((gap, p))
                            })
                            .min_by_key(|(gap, _)| *gap)
                            .map(|(_, p)| p.clone())
                    })
                } else {
                    None
                };
                SlotView {
                    platform: s.platform.clone(),
                    planned_local: Some(s.planned_local.clone()),
                    day: slot_day(&s.planned_local, post.as_ref(), &tz),
                    planned_at: s.planned_at.clone(),
                    caption: s.caption.clone(),
                    state,
                    seen_by: ev.seen_by,
                    seen_at: ev.seen_at,
                    url: ev.url,
                    reason: ev.reason,
                    error: sent
                        .as_ref()
                        .filter(|_| matches!(state, "failed" | "unconfirmed"))
                        .and_then(|s| s.error.clone()),
                    sent,
                    post,
                    off_by_minutes: off,
                    perhaps,
                }
            })
            .collect();
        for p in slots.iter().flat_map(|s| s.post.iter().chain(&s.perhaps)) {
            placed.insert((p.platform.clone(), p.id.clone()));
        }
        // An entry belongs to a range when its date or any of its slots does.
        if !in_range(&e.date) && !slots.iter().any(|s| s.day.as_deref().is_some_and(in_range)) {
            continue;
        }
        entries.push(EntryView {
            date: e.date.clone(),
            design: Some(e.design.clone()),
            title: e.title.clone().unwrap_or_else(|| e.design.clone()),
            unplanned: false,
            series: e.series.clone(),
            series_title: e.series.as_deref().map(|s| rec.calendar.series_title(s)),
            status: e.status.clone(),
            slots,
        });
    }
    entries.extend(unplanned(&posts, &placed, &titles, rec, in_range));
    entries.sort_by(|a, b| a.date.cmp(&b.date));
    Ok(CalendarView {
        timezone: rec.calendar.timezone.clone(),
        from: from.to_string(),
        to: to.to_string(),
        entries,
        checked: rec.checked.clone(),
        scheduler_checked: rec.sent.as_ref().and_then(|s| s.updated_at.clone()),
        warnings: rec.warnings.clone(),
    })
}

/// What a slot's status rests on.
struct Evidence {
    state: &'static str,
    seen_by: Option<&'static str>,
    seen_at: Option<String>,
    url: Option<String>,
    reason: Option<String>,
}

/// Where to look for a slot's post, and when each source last looked.
struct Seen<'a> {
    platform: &'a str,
    /// The platform's newest successful snapshot.
    checked: Option<&'a str>,
    scheduler_read: bool,
    /// When the scheduler last wrote its records, if that is long ago.
    scheduler_old: Option<&'a str>,
    tz: &'a TimeZone,
}

/// A time as the calendar's readers say it: "Dec 12, 9:05 AM".
fn said(at: &str, tz: &TimeZone) -> String {
    match crate::sent::parse_time(at) {
        Some(t) => t
            .to_zoned(tz.clone())
            .strftime("%b %-d, %-I:%M %p")
            .to_string(),
        None => at.to_string(),
    }
}

/// A slot's status from evidence. Still ahead or just due, it is Planned or
/// Due now. A post found on the platform (by a snapshot, or by the scheduler
/// after sending) is out. Failed only when the scheduler recorded a failure
/// for this slot and no post is found. Otherwise not confirmed yet, with what
/// each source last said, in this portal's own words: the scheduler's error
/// text stays with the slot's `error`, for this computer only.
fn evidence(
    post: Option<&PostRow>,
    sent: Option<&crate::sent::Sent>,
    planned: Option<Timestamp>,
    now: Timestamp,
    seen: &Seen,
) -> Evidence {
    let none = |state| Evidence {
        state,
        seen_by: None,
        seen_at: None,
        url: None,
        reason: None,
    };
    if let Some(p) = post {
        return Evidence {
            state: "out",
            seen_by: Some("snapshot"),
            seen_at: Some(p.last_seen.clone()),
            url: p.url.clone(),
            reason: None,
        };
    }
    if let Some(live) = sent.and_then(|s| s.live.as_ref()) {
        return Evidence {
            state: "out",
            seen_by: Some("scheduler"),
            seen_at: Some(live.at.clone()),
            url: live
                .url
                .clone()
                .or_else(|| sent.and_then(|s| s.url.clone())),
            reason: None,
        };
    }
    match planned {
        Some(t) if t > now => return none("planned"),
        Some(t) if now.duration_since(t).as_hours() < 2 => return none("due"),
        None if sent.is_none() => return none("planned"),
        _ => {}
    }
    let name = crate::alert::display_name(seen.platform);
    let looked = match seen.checked {
        Some(t) => format!(
            "no snapshot has found it on {name} (last read {})",
            said(t, seen.tz)
        ),
        None => format!("{name} has not been read yet"),
    };
    let old = seen
        .scheduler_old
        .map(|t| {
            format!(
                " The scheduler's records were last written {}.",
                said(t, seen.tz)
            )
        })
        .unwrap_or_default();
    let (state, reason) = match sent {
        Some(s) if s.state == "failed" && !s.may_be_out => (
            "failed",
            format!("The scheduler recorded a failure. {}.", cap(&looked)),
        ),
        Some(s) if s.state == "failed" => (
            "unconfirmed",
            format!("The scheduler could not tell whether it went out; {looked}."),
        ),
        Some(s) if s.state == "sent" => (
            "unconfirmed",
            format!(
                "Sent{}; the scheduler has not seen it live yet, and {looked}.",
                s.sent_at
                    .as_deref()
                    .map(|t| format!(" {}", said(t, seen.tz)))
                    .unwrap_or_default()
            ),
        ),
        Some(s) if s.state == "unknown" => (
            "unconfirmed",
            format!("The scheduler is not sure it went out; {looked}."),
        ),
        Some(s) if s.state == "sending" => (
            "unconfirmed",
            format!("The scheduler is sending it; {looked}."),
        ),
        Some(s) if s.state == "pending" => (
            "unconfirmed",
            format!("Not sent yet; the scheduler tries again. {}.", cap(&looked)),
        ),
        Some(_) => (
            "unconfirmed",
            format!("The scheduler recorded a state this portal does not know; {looked}."),
        ),
        None if seen.scheduler_read => (
            "unconfirmed",
            format!("The scheduler recorded no send for this time, and {looked}."),
        ),
        None => (
            "unconfirmed",
            format!(
                "{}; the scheduler's records are not read here.",
                cap(&looked)
            ),
        ),
    };
    Evidence {
        reason: Some(format!("{reason}{old}")),
        ..none(state)
    }
}

fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// Of a design's posts on one platform, the public one published nearest the plan.
fn closest<'a>(posts: &[&'a PostRow], planned: Option<Timestamp>) -> Option<&'a PostRow> {
    let key = |p: &&&PostRow| {
        let private = p.visibility.as_deref() == Some("private");
        let gap = match (
            planned,
            p.published_at
                .as_deref()
                .and_then(|x| x.parse::<Timestamp>().ok()),
        ) {
            (Some(t), Some(at)) => at.duration_since(t).as_mins().abs(),
            _ => i64::MAX,
        };
        (private, gap)
    };
    posts.iter().min_by_key(key).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LedgerCfg;
    use crate::store::RunRecord;
    use pk_cli_social::{platform, Post};

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    fn setup() -> (tempfile::TempDir, Store, Records) {
        let d = tempfile::tempdir().unwrap();
        let mut store = Store::open(d.path()).unwrap();
        let mut a = Post::new(platform::DIVOOM, "900002");
        a.published_at = Some("2026-11-20T16:00:00Z".into());
        a.visibility = Some("public".into());
        a.counts.views = Some(100);
        let mut face = Post::new(platform::DIVOOM, "900003");
        face.published_at = Some("2026-11-20T16:05:00Z".into());
        face.visibility = Some("private".into());
        face.counts.views = Some(0);
        let mut stray = Post::new(platform::DIVOOM, "900009");
        stray.published_at = Some("2026-12-10T05:00:00Z".into());
        store
            .store_posts(
                &[a.clone(), face, stray],
                "2026-12-10T05:00:00Z",
                "2026-12-10T05:07:00Z",
            )
            .unwrap();
        a.counts.views = Some(130);
        store
            .store_posts(&[a], "2026-12-10T07:00:00Z", "2026-12-10T07:07:00Z")
            .unwrap();
        let cfg = LedgerCfg {
            path: String::new(),
            platform: "divoom".into(),
            id_key: "gallery_id".into(),
        };
        let ledger = plan::ledger_posts(
            &serde_json::from_str(&fixture("ledger.json")).unwrap(),
            &cfg,
        );
        let calendar = plan::parse_calendar(
            &fixture("calendar.yaml"),
            &["divoom".into(), "youtube".into()],
        )
        .unwrap();
        (
            d,
            store,
            Records {
                calendar,
                ledger,
                links: vec![],
                suggested_links: vec![],
                warnings: vec![],
                sent: None,
                checked: BTreeMap::new(),
            },
        )
    }

    #[test]
    fn content_groups_posts_under_their_design_and_keeps_the_rest_apart() {
        let (_d, store, rec) = setup();
        let c = content(&store, &rec).unwrap();
        let harbour = c
            .designs
            .iter()
            .find(|d| d.slug == "snowy-harbour")
            .unwrap();
        assert_eq!(harbour.title, "Snowy Harbour");
        assert_eq!(harbour.series_title.as_deref(), Some("Example Coasts"));
        assert_eq!(harbour.posts.len(), 2);
        let art = harbour.posts.iter().find(|p| p.id == "900002").unwrap();
        assert_eq!(
            (art.counts.views, art.as_of.as_deref()),
            (Some(130), Some("2026-12-10T07:07:00Z"))
        );
        assert_eq!(
            c.unjoined.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["900009"]
        );
    }

    #[test]
    fn a_reel_joins_the_ledger_that_knows_it_by_another_id() {
        let (_d, mut store, mut rec) = setup();
        let mut reel = Post::new(platform::FACEBOOK, "900040_900051");
        reel.url = Some("https://www.social.example/reel/900041/".into());
        let at = ("2026-12-10T07:00:00Z", "2026-12-10T07:07:00Z");
        store.store_posts(&[reel], at.0, at.1).unwrap();
        let reel_of = |store: &Store, rec: &Records| {
            let mut all = posts(store, rec).unwrap().into_iter();
            all.find(|p| p.id == "900040_900051").unwrap()
        };
        assert_eq!(reel_of(&store, &rec).design, None);

        let cfg = LedgerCfg {
            path: String::new(),
            platform: "facebook".into(),
            id_key: "post_id".into(),
        };
        let social = serde_json::from_str(&fixture("ledger-social.json")).unwrap();
        rec.ledger.extend(plan::ledger_posts(&social, &cfg));
        let p = reel_of(&store, &rec);
        assert_eq!(p.design.as_deref(), Some("example-lantern"));
        assert_eq!(p.joined_by.as_deref(), Some("ledger"));
        assert_eq!(p.variant, None);
    }

    #[test]
    fn an_exact_title_suggests_a_design_and_a_shared_title_suggests_none() {
        let d = |slug: &str, title: &str| Design {
            slug: slug.into(),
            title: title.into(),
            series: None,
            series_title: None,
            planned: vec![],
            posts: vec![],
        };
        let designs: BTreeMap<String, Design> = [
            d("snowy-harbour", "Snowy Harbour"),
            d("lantern-a", "Lantern"),
            d("lantern-b", "Lantern"),
            d("untitled", "untitled"),
            d("lamp-face", "Lamp Clock Face"),
            d("lamp", "Lamp"),
        ]
        .into_iter()
        .map(|d| (d.slug.clone(), d))
        .collect();
        let post = |id: &str, title: Option<&str>| PostRow {
            platform: "divoom".into(),
            id: id.into(),
            url: None,
            title: title.map(str::to_string),
            caption: None,
            kind: None,
            visibility: None,
            published_at: None,
            scheduled_at: None,
            design: None,
            joined_by: None,
            suggested: None,
            variant: None,
            series: None,
            counts: PostCounts::default(),
            as_of: None,
            last_seen: String::new(),
        };
        let mut rows = vec![
            post("900001", Some("Snowy Harbour")),
            post("900002", Some("Snowy Harbour Clock Face")),
            post("900003", Some("Lantern")),
            post("900004", Some("snowy harbour")),
            post("900005", Some("untitled")),
            post("900006", None),
            post("900007", Some("Lamp Clock Face")),
        ];
        suggest(&designs, &mut rows);
        let got: Vec<Option<&str>> = rows.iter().map(|p| p.suggested.as_deref()).collect();
        assert_eq!(
            got,
            [
                Some("snowy-harbour"),
                Some("snowy-harbour"),
                None,
                None,
                None,
                None,
                Some("lamp-face"),
            ]
        );
    }

    #[test]
    fn only_standing_suggestions_are_linked_and_none_replaces_a_link() {
        let (_d, mut store, rec) = setup();
        let mut harbour = Post::new(platform::DIVOOM, "900011");
        harbour.title = Some("Snowy Harbour".into());
        let mut lantern = Post::new(platform::DIVOOM, "900012");
        lantern.title = Some("Example Lantern".into());
        store
            .store_posts(
                &[harbour, lantern],
                "2026-12-10T05:00:00Z",
                "2026-12-10T05:07:00Z",
            )
            .unwrap();
        let sug = |id: &str, d: &str| Suggestion {
            platform: "divoom".into(),
            post_id: id.into(),
            design: d.into(),
        };
        // Linked by hand after `rec` was read, as from another tab.
        store
            .link("divoom", "900012", Some("snowy-harbour"))
            .unwrap();
        let (linked, skipped) = link_suggested(
            &store,
            &rec,
            &[
                sug("900011", "snowy-harbour"),
                sug("900002", "snowy-harbour"),
                sug("900011", "example-lantern"),
                sug("900099", "snowy-harbour"),
                sug("900012", "example-lantern"),
            ],
        )
        .unwrap();
        assert_eq!(linked, [sug("900011", "snowy-harbour")]);
        assert_eq!(
            skipped,
            [
                sug("900002", "snowy-harbour"),
                sug("900011", "example-lantern"),
                sug("900099", "snowy-harbour"),
                sug("900012", "example-lantern"),
            ],
            "joined by the ledger, not its suggestion, no such post, linked meanwhile"
        );
        let link = |id: &str, d: &str| ("divoom".to_string(), id.to_string(), d.to_string());
        assert_eq!(store.links().unwrap(), [link("900012", "snowy-harbour")]);
        assert_eq!(
            store.suggested_links().unwrap(),
            [link("900011", "snowy-harbour")]
        );
    }

    #[test]
    fn history_has_a_gap_where_no_snapshot_was_stored() {
        let (_d, store, _) = setup();
        let h = history(&store, "divoom", "900002").unwrap();
        let views: Vec<Option<u64>> = h.iter().map(|p| p.counts.views).collect();
        assert_eq!(
            views,
            [Some(100), None, Some(130)],
            "06:00 failed: a gap, never a value drawn across it"
        );
        assert!(!h[1].stored);
    }

    #[test]
    fn sparks_keep_the_gap_and_carry_nothing_over() {
        let (_d, store, _) = setup();
        let now: Timestamp = "2026-12-10T09:30:00Z".parse().unwrap();
        let s = sparks_at(&store, 30, now).unwrap();
        let views = &s.posts["divoom:900002"]["views"];
        let shown: Vec<Option<u64>> = views.iter().copied().filter(|v| v.is_some()).collect();
        assert_eq!(shown, [Some(100), Some(130)]);
        let first = views.iter().position(Option::is_some).unwrap();
        assert_eq!(views[first + 1], None, "the failed hour stays empty");
        assert_eq!(views.len(), s.hours.len());
    }

    #[test]
    fn a_slot_is_out_on_evidence_and_failed_only_on_a_recorded_failure() {
        let log =
            crate::sent::parse(&serde_json::from_str(&fixture("scheduler-state.json")).unwrap());
        let tz = TimeZone::get("America/New_York").unwrap();
        let t = |s: &str| s.parse::<Timestamp>().unwrap();
        let now = t("2026-12-14T11:00:00Z");
        let seen = |platform, checked| Seen {
            platform,
            checked,
            scheduler_read: true,
            scheduler_old: None,
            tz: &tz,
        };
        let planned = Some(t("2026-12-12T18:00:00Z"));
        let read = Some("2026-12-14T10:07:00Z");

        // The scheduler saw it live, before any snapshot joined it.
        let tiktok = log.find("tiktok", "example-lake", Some("2026-12-12T13:00"));
        let ev = evidence(None, tiktok, planned, now, &seen("tiktok", read));
        assert_eq!((ev.state, ev.seen_by), ("out", Some("scheduler")));
        assert_eq!(
            ev.url.as_deref(),
            Some("https://tiktok.example/@example/video/900000000000000001")
        );
        assert_eq!(ev.seen_at.as_deref(), Some("2026-12-12T14:16:00-05:00"));

        // A failure the scheduler recorded, and no post found.
        let yt = log.find("youtube", "example-lake", None);
        let ev = evidence(None, yt, planned, now, &seen("youtube", read));
        assert_eq!(ev.state, "failed");
        assert_eq!(
            ev.reason.as_deref(),
            Some("The scheduler recorded a failure. No snapshot has found it on YouTube (last read Dec 14, 5:07 AM)."),
            "the portal's words; the scheduler's error stays in `error`"
        );
        // Still ahead, a recorded failure does not make it Failed.
        let ahead = evidence(
            None,
            yt,
            Some(t("2026-12-15T00:00:00Z")),
            now,
            &seen("youtube", read),
        );
        assert_eq!(ahead.state, "planned");

        // A failure that may have gone out is not one.
        let fb = log.find("facebook", "example-lake", None);
        let ev = evidence(None, fb, planned, now, &seen("facebook", read));
        assert_eq!(ev.state, "unconfirmed");
        assert!(ev
            .reason
            .unwrap()
            .starts_with("The scheduler could not tell whether it went out"));

        // Sent, not yet seen by anyone: not confirmed, never failed.
        let th = log.find("threads", "example-lake", None);
        let ev = evidence(None, th, planned, now, &seen("threads", None));
        assert_eq!(ev.state, "unconfirmed");
        assert_eq!(
            ev.reason.as_deref(),
            Some("Sent Dec 12, 8:00 AM; the scheduler has not seen it live yet, and Threads has not been read yet.")
        );

        // Nothing recorded, the time long past: still only not confirmed.
        let ev = evidence(None, None, planned, now, &seen("instagram", read));
        assert_eq!(ev.state, "unconfirmed");
        assert!(ev
            .reason
            .unwrap()
            .starts_with("The scheduler recorded no send for this time"));
        // Records long unwritten say so.
        let old = Seen {
            scheduler_old: Some("2026-12-13T06:00:00-05:00"),
            ..seen("instagram", read)
        };
        let ev = evidence(None, None, planned, now, &old);
        assert!(ev
            .reason
            .unwrap()
            .ends_with("The scheduler's records were last written Dec 13, 6:00 AM."));

        // Ahead, or just due, whatever the scheduler says.
        assert_eq!(
            evidence(
                None,
                None,
                Some(t("2026-12-15T00:00:00Z")),
                now,
                &seen("tiktok", read)
            )
            .state,
            "planned"
        );
        assert_eq!(
            evidence(
                None,
                None,
                Some(t("2026-12-14T10:00:00Z")),
                now,
                &seen("tiktok", read)
            )
            .state,
            "due"
        );
    }

    #[test]
    fn a_post_sent_under_another_id_joins_by_the_address_the_scheduler_kept() {
        let log =
            crate::sent::parse(&serde_json::from_str(&fixture("scheduler-state.json")).unwrap());
        let ledger = log.ledger();
        let mut urls = plan::Addresses::default();
        urls.add(
            "tiktok",
            "https://www.tiktok.example/@example/video/900000000000000001",
            "900000000000000001",
        );
        let j = plan::joins(&[], &[], &ledger, &Calendar::default(), &urls);
        assert_eq!(
            j[&("tiktok".into(), "900000000000000001".into())].design,
            "example-lake"
        );
    }

    #[test]
    fn the_calendar_shows_what_went_out_against_the_plan() {
        let (_d, store, rec) = setup();
        let v = calendar(&store, &rec, "2026-11-01", "2026-12-31").unwrap();
        let harbour = &v.entries[0];
        let divoom = harbour
            .slots
            .iter()
            .find(|s| s.platform == "divoom")
            .unwrap();
        assert_eq!(divoom.state, "out");
        assert_eq!(
            divoom.post.as_ref().unwrap().id,
            "900002",
            "the public art post, not the private face"
        );
        assert_eq!(divoom.off_by_minutes, Some(0));
        let lantern = v
            .entries
            .iter()
            .find(|e| e.design.as_deref() == Some("example-lantern"))
            .unwrap();
        assert_eq!(lantern.slots[0].state, "planned");
        assert_eq!(divoom.day.as_deref(), Some("2026-11-20"));
    }

    #[test]
    fn a_range_holds_every_entry_with_a_slot_in_it() {
        let (_d, store, rec) = setup();
        // Snowy Harbour is dated in November; its YouTube slot is in January.
        let jan = calendar(&store, &rec, "2027-01-01", "2027-01-31").unwrap();
        let harbour = jan
            .entries
            .iter()
            .find(|e| e.design.as_deref() == Some("snowy-harbour"))
            .expect("an entry with a slot in the range");
        let yt = harbour
            .slots
            .iter()
            .find(|s| s.platform == "youtube")
            .unwrap();
        assert_eq!(yt.day.as_deref(), Some("2027-01-10"));
        let feb = calendar(&store, &rec, "2027-02-01", "2027-02-28").unwrap();
        assert!(feb.entries.is_empty());
        let posted = slot_day(
            "posted before 2026-12-21",
            harbour.slots[0].post.as_ref(),
            &TimeZone::get("America/New_York").unwrap(),
        );
        assert_eq!(
            posted.as_deref(),
            Some("2026-11-20"),
            "the day its post went out"
        );
    }

    #[test]
    fn a_post_nothing_planned_is_on_the_day_it_went_out() {
        let (_d, mut store, mut rec) = setup();
        let mut post = |platform: &str, id: &str, at: &str| {
            let mut p = Post::new(platform, id);
            p.published_at = Some(at.into());
            let (hour, read) = ("2026-12-12T07:00:00Z", "2026-12-12T07:07:00Z");
            store.store_posts(&[p], hour, read).unwrap();
        };
        // 02:30Z on the 12th is still the 11th in New York.
        post(platform::TIKTOK, "dummyVid001", "2026-12-12T02:30:00Z");
        post(platform::DIVOOM, "900010", "2026-12-11T18:00:00Z");
        rec.links = [("tiktok", "dummyVid001"), ("divoom", "900010")]
            .map(|(p, id)| (p.to_string(), id.to_string(), "snowy-harbour".to_string()))
            .to_vec();

        let v = calendar(&store, &rec, "2026-12-01", "2026-12-31").unwrap();
        let shown: Vec<_> = v
            .entries
            .iter()
            .map(|e| {
                (
                    e.date.as_str(),
                    e.title.as_str(),
                    e.unplanned,
                    e.slots.len(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("2026-12-10", "900009", true, 1),
                ("2026-12-11", "Snowy Harbour", true, 2),
                ("2026-12-21", "Example Lantern", false, 1),
            ],
            "by day; the private face is not out"
        );
        assert_eq!(v.entries[0].design, None);
        let out = &v.entries[1].slots[0];
        assert_eq!((out.state, &out.planned_local), ("out", &None));
        assert_eq!(out.day.as_deref(), Some("2026-12-11"));

        let nov = calendar(&store, &rec, "2026-11-01", "2026-11-30").unwrap();
        assert_eq!(nov.entries.len(), 1);
        assert!(!nov.entries[0].unplanned, "its planned post is in its slot");
    }

    #[test]
    fn an_hour_that_missed_posts_is_a_gap_and_a_deleted_post_is_not_missed() {
        let d = tempfile::tempdir().unwrap();
        let mut store = Store::open(d.path()).unwrap();
        let now = Timestamp::now();
        let hour = |ago: i64| hour_of(now.checked_sub(ago.hours()).unwrap());
        // `listed`: the portal's own list, not a watcher's log.
        let read = |store: &mut Store, ago: i64, listed: bool, posts: &[(&str, u64)]| {
            let at = hour(ago);
            let read: Vec<Post> = posts
                .iter()
                .map(|(id, views)| {
                    let mut p = Post::new(platform::DIVOOM, *id);
                    p.counts.views = Some(*views);
                    p
                })
                .collect();
            store.store_posts(&read, &at, &at).unwrap();
            let run = RunRecord {
                platform: "divoom".into(),
                hour: at.clone(),
                started_at: at.clone(),
                finished_at: at,
                state: "ok".into(),
                detail: None,
                cli_version: None,
                mode: None,
                posts: listed.then_some(read.len() as i64),
                scheduled: true,
            };
            store.record_run(&run).unwrap();
        };
        let views = |store: &Store, post_limit: Option<u32>| {
            let rec = Records {
                calendar: Calendar::default(),
                ledger: vec![],
                links: vec![],
                suggested_links: vec![],
                warnings: vec![],
                sent: None,
                checked: BTreeMap::new(),
            };
            let cfg = Config {
                post_limit,
                ..Default::default()
            };
            let r = reception(&cfg, store, &rec, 7).unwrap();
            let mut lines = r.platform_totals["views"].iter();
            let mut values = lines.find(|l| l.key == "divoom").unwrap().values.clone();
            // An hour that turned over as the test ran is empty.
            values.resize(6, None);
            (values, r.partial.get("divoom").cloned().unwrap_or_default())
        };

        let (a, b, c) = ("900001", "900002", "900003");
        read(&mut store, 5, false, &[(a, 100), (b, 50)]);
        read(&mut store, 4, false, &[(b, 60)]); // the log let go of the older post
        read(&mut store, 3, true, &[(a, 110), (b, 70), (c, 1)]);
        read(&mut store, 2, false, &[(c, 2)]); // and again, with no list since
        assert_eq!(
            views(&store, None),
            (
                vec![Some(150), None, Some(181), None, None, None],
                vec![hour(4), hour(2)]
            )
        );

        // The list holds all but one: that post was deleted.
        read(&mut store, 1, true, &[(b, 80), (c, 3)]);
        read(&mut store, 0, false, &[(b, 90), (c, 4)]);
        let whole = [Some(150), None, Some(181), None, Some(83), Some(94)];
        assert_eq!(views(&store, None).0, whole);
        // A list as long as the limit may have been cut there.
        let cut = [Some(150), None, Some(181), None, None, None];
        assert_eq!(views(&store, Some(2)).0, cut);
    }

    #[test]
    fn medians_and_hours() {
        assert_eq!(median(vec![]), None);
        assert_eq!(median(vec![3, 1, 2]), Some(2.0));
        assert_eq!(median(vec![4, 1, 2, 3]), Some(2.5));
        assert_eq!(
            hours_between("2026-12-10T05:00:00Z", "2026-12-10T07:00:00Z").len(),
            3
        );
    }
}
