//! The brand site's visits, from Cloudflare Web Analytics: visits and page
//! views per day, and by page, by referrer and by country.
//!
//! One GraphQL request a run reads the last [`READ_DAYS`] days (Cloudflare's
//! days, in UTC) and replaces what is stored for them, so a day read while
//! it was still going is completed by the next read. A day no read covered
//! stays missing, never zero. The hourly snapshot reads it at most once an
//! hour.
//!
//! The token (Account Analytics: Read, on one account) is a keychain item,
//! service `piekstra.creator-portal`, account `cloudflare-analytics`. A
//! scheduled run reads it with the keychain's dialogs off: an item that
//! would need a person holds the source, and `creator-portal website read`
//! at the screen allows it once. Cloudflare's numbers are counts over all
//! visitors; nothing per visitor is asked for or kept.

use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::civil::Date;
use pk_cli_core::CliError;
use pk_cli_secrets::{AskedRead, CredentialStore, QuietRead, Secret};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::Config;
use crate::kept;
use crate::store::{now, Store};

/// The keychain item that holds the token.
pub const SERVICE: &str = "piekstra.creator-portal";
pub const ACCOUNT: &str = "cloudflare-analytics";
const API: &str = "https://api.cloudflare.com/client/v4/graphql";
/// Days each read covers, today included.
pub const READ_DAYS: i64 = 30;
/// Groups asked for per kind of breakdown; a full answer may be cut short.
const LIMIT: usize = 5000;
/// Entries a view lists per breakdown.
pub const TOP: usize = 10;
/// Minutes before a scheduled run reads again.
const EVERY_MINUTES: i64 = 55;
const TIMEOUT: Duration = Duration::from_secs(30);
const SCHEMA: &str = "creator-portal-website-read/v1";
pub const ALLOW: &str = "creator-portal website read";

/// The breakdowns, by the name stored and Cloudflare's dimension.
const KINDS: [(&str, Option<&str>); 4] = [
    ("total", None),
    ("page", Some("requestPath")),
    ("referrer", Some("refererHost")),
    ("country", Some("countryName")),
];

/// What the last read did, kept in `website.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Read {
    /// `ok`, `off` (not set up), `token` (no token, or Cloudflare refused
    /// it), `allow` (the keychain needs a person), `failed`, or `waiting`
    /// (read less than an hour ago).
    pub state: String,
    pub last_try: Option<String>,
    pub last_ok: Option<String>,
    /// The days the last good read covered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Some breakdown reached Cloudflare's group limit: its smallest
    /// entries may be missing.
    #[serde(default)]
    pub partial: bool,
    /// Why the last try did not read, for this computer's screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// One stored count: a day's total, or one page's, referrer's or country's.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub day: String,
    pub kind: &'static str,
    pub key: String,
    pub visits: i64,
    pub views: i64,
}

fn record(data: &Path) -> PathBuf {
    data.join("website.json")
}

pub fn last(data: &Path) -> Read {
    kept::read(&record(data), "/schema", SCHEMA, ALLOW)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v["last"].clone()).ok())
        .unwrap_or_default()
}

fn keep(data: &Path, r: &Read) -> Result<(), CliError> {
    kept::write(&record(data), &json!({"schema": SCHEMA, "last": r}))
}

/// Whether the source is set up: an account and a host.
pub fn configured(cfg: &Config) -> Option<(&str, &str)> {
    Some((
        cfg.website_account.as_deref()?,
        cfg.website_host.as_deref()?,
    ))
}

/// The GraphQL request for the days `from` to `to`.
pub fn query(account: &str, host: &str, from: Date, to: Date) -> Value {
    let groups = KINDS
        .iter()
        .map(|(kind, dim)| {
            let dims = dim.map(|d| format!(" {d}")).unwrap_or_default();
            format!(
                "{kind}: rumPageloadEventsAdaptiveGroups(filter: $filter, limit: {LIMIT}, orderBy: [count_DESC]) \
                 {{ count sum {{ visits }} dimensions {{ date{dims} }} }}"
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    json!({
        "query": format!(
            "query Website($account: string!, $filter: AccountRumPageloadEventsAdaptiveGroupsFilter_InputObject!) \
             {{ viewer {{ accounts(filter: {{accountTag: $account}}) {{ {groups} }} }} }}"
        ),
        "variables": {
            "account": account,
            "filter": {"AND": [
                {"date_geq": from.to_string()},
                {"date_leq": to.to_string()},
                {"requestHost_in": hosts(host)},
            ]},
        },
    })
}

/// The host and its `www.` twin: a site served at both is counted at both.
pub fn hosts(host: &str) -> Vec<String> {
    let bare = host.trim().trim_end_matches('/').to_ascii_lowercase();
    let bare = bare.strip_prefix("www.").unwrap_or(&bare).to_string();
    vec![bare.clone(), format!("www.{bare}")]
}

/// Cloudflare's answer, as rows. Errors are Cloudflare's own words.
pub fn parse(v: &Value) -> Result<(Vec<Row>, bool), Fault> {
    if let Some(errs) = v
        .get("errors")
        .and_then(Value::as_array)
        .filter(|e| !e.is_empty())
    {
        let said: Vec<&str> = errs
            .iter()
            .filter_map(|e| e.get("message").and_then(Value::as_str))
            .collect();
        // Cloudflare's code when it gives one; its words otherwise.
        let authz = errs.iter().any(|e| {
            e.pointer("/extensions/code").and_then(Value::as_str) == Some("authz")
                || e["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("authz") || m.contains("not authorized"))
        });
        return Err(Fault {
            authz,
            why: if said.is_empty() {
                "Cloudflare answered with an error".into()
            } else {
                said.join("; ")
            },
        });
    }
    let acc = v
        .pointer("/data/viewer/accounts/0")
        .ok_or("Cloudflare named no account: is the account id right, and the token for it?")?;
    let (mut rows, mut partial) = (Vec::new(), false);
    for (kind, dim) in KINDS {
        let groups = acc
            .get(kind)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("Cloudflare's answer has no `{kind}` list"))?;
        partial |= groups.len() >= LIMIT;
        for g in groups {
            let d = &g["dimensions"];
            let day = d["date"]
                .as_str()
                .ok_or("a group without a date")?
                .to_string();
            let key = match dim {
                None => String::new(),
                Some(name) => d[name].as_str().unwrap_or_default().to_string(),
            };
            rows.push(Row {
                day,
                kind,
                key,
                // A count that is not there is a changed answer, not a 0:
                // stored, it would pass for a day with no visits.
                visits: g
                    .pointer("/sum/visits")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| format!("a `{kind}` group without `sum.visits`"))?,
                views: g["count"]
                    .as_i64()
                    .ok_or_else(|| format!("a `{kind}` group without `count`"))?,
            });
        }
    }
    Ok((rows, partial))
}

/// Why Cloudflare's answer was not read: its words, and whether it was
/// about the token.
#[derive(Debug, Clone, PartialEq)]
pub struct Fault {
    pub authz: bool,
    pub why: String,
}

impl<S: Into<String>> From<S> for Fault {
    fn from(why: S) -> Self {
        Fault {
            authz: false,
            why: why.into(),
        }
    }
}

/// The oldest day kept: the longest view.
pub const KEEP_DAYS: i64 = 184;

/// Which site the counts are of: the account and the bare host, so
/// `Site.example`, `site.example/` and `www.site.example` are one site.
pub fn source_key(account: &str, host: &str) -> String {
    format!("{} {}", account.trim().to_ascii_lowercase(), hosts(host)[0])
}

/// Replace what is stored for the days `from` to `to`. The site the stored
/// counts are of is kept beside them (`website_source`, in the same
/// transaction); when `source` is another site, everything stored is
/// dropped first, so two sites never add up. Days older than
/// [`KEEP_DAYS`] go too.
pub fn store_rows(
    store: &Store,
    from: &str,
    to: &str,
    rows: &[Row],
    at: &str,
    source: &str,
) -> Result<(), CliError> {
    let sql = |e: rusqlite::Error| CliError::Other(format!("database: {e}"));
    let tx = store.conn.unchecked_transaction().map_err(sql)?;
    let stored: Option<String> = tx
        .query_row("SELECT source FROM website_source WHERE id = 1", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(sql)?;
    // Counts with no source said are of an unknown site: they go too.
    let any: i64 = tx
        .query_row("SELECT COUNT(*) FROM website_days", [], |r| r.get(0))
        .map_err(sql)?;
    if stored.as_deref() != Some(source) && (stored.is_some() || any > 0) {
        tx.execute_batch("DELETE FROM website; DELETE FROM website_days;")
            .map_err(sql)?;
    }
    tx.execute(
        "INSERT INTO website_source (id, source) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET source = excluded.source",
        params![source],
    )
    .map_err(sql)?;
    let oldest = to
        .parse::<Date>()
        .ok()
        .and_then(|d| d.checked_sub(jiff::Span::new().days(KEEP_DAYS - 1)).ok())
        .map(|d| d.to_string());
    if let Some(o) = oldest {
        tx.execute("DELETE FROM website WHERE day < ?1", params![o])
            .map_err(sql)?;
        tx.execute("DELETE FROM website_days WHERE day < ?1", params![o])
            .map_err(sql)?;
    }
    tx.execute(
        "DELETE FROM website WHERE day BETWEEN ?1 AND ?2",
        params![from, to],
    )
    .map_err(sql)?;
    let mut day: Date = from
        .parse()
        .map_err(|e| CliError::Other(format!("{from}: {e}")))?;
    let last: Date = to
        .parse()
        .map_err(|e| CliError::Other(format!("{to}: {e}")))?;
    while day <= last {
        tx.execute(
            "INSERT OR REPLACE INTO website_days (day, read_at) VALUES (?1, ?2)",
            params![day.to_string(), at],
        )
        .map_err(sql)?;
        day = day.tomorrow().map_err(|e| CliError::Other(e.to_string()))?;
    }
    for r in rows {
        // The same key may come twice (a host in two cases): add them.
        tx.execute(
            "INSERT INTO website (day, kind, key, visits, views) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (day, kind, key) DO UPDATE SET visits = visits + excluded.visits, views = views + excluded.views",
            params![r.day, r.kind, r.key, r.visits, r.views],
        )
        .map_err(sql)?;
    }
    tx.commit().map_err(sql)
}

/// The token, read without a dialog (`scheduled`) or asking once.
fn token(scheduled: bool) -> Result<Secret, (&'static str, String)> {
    let keys = CredentialStore::new(SERVICE);
    let none = || {
        (
            "token",
            format!("no Cloudflare token in the keychain (service {SERVICE}, account {ACCOUNT})"),
        )
    };
    if scheduled {
        match keys.get_quiet(ACCOUNT) {
            Ok(QuietRead::Found(s)) => Ok(s),
            Ok(QuietRead::Absent | QuietRead::AbsentLocked) => Err(none()),
            Ok(QuietRead::NeedsPerson) => Err((
                "allow",
                format!("the keychain asks before this build reads the token: run `{ALLOW}` at the screen"),
            )),
            Ok(_) => Err(("allow", format!("the keychain cannot be read without asking: run `{ALLOW}`"))),
            Err(e) => Err(("failed", e.to_string())),
        }
    } else {
        match keys.get_asking(ACCOUNT) {
            Ok(AskedRead::Found(s)) => Ok(s),
            Ok(AskedRead::Absent) => Err(none()),
            Ok(_) => Err((
                "allow",
                "the keychain did not let this build read the token".into(),
            )),
            Err(e) => Err(("failed", e.to_string())),
        }
    }
}

/// Ask Cloudflare. Errors are (state, why).
fn ask(endpoint: &str, token: &Secret, body: &Value) -> Result<Value, (&'static str, String)> {
    let client = pk_cli_http::builder(crate::paths::APP, env!("CARGO_PKG_VERSION"))
        .timeout(TIMEOUT)
        .build()
        .map_err(|e| ("failed", e.to_string()))?;
    let resp = client
        .post(endpoint)
        .bearer_auth(token.expose())
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .map_err(|e| ("failed", format!("Cloudflare did not answer: {e}")))?;
    let status = resp.status();
    let text = resp.text().map_err(|e| ("failed", e.to_string()))?;
    if status == 401 || status == 403 {
        return Err(("token", format!("Cloudflare refused the token ({status})")));
    }
    if !status.is_success() {
        return Err(("failed", format!("Cloudflare answered {status}")));
    }
    serde_json::from_str(&text)
        .map_err(|e| ("failed", format!("Cloudflare's answer is not JSON: {e}")))
}

/// Read the site's last [`READ_DAYS`] days. `scheduled`: nobody is
/// watching, no dialog, and not again within the hour.
pub fn read(cfg: &Config, store: &Store, scheduled: bool) -> Result<Read, CliError> {
    read_with(cfg, store, scheduled, API, || token(scheduled))
}

fn read_with(
    cfg: &Config,
    store: &Store,
    scheduled: bool,
    endpoint: &str,
    token: impl FnOnce() -> Result<Secret, (&'static str, String)>,
) -> Result<Read, CliError> {
    let data = &store.dir;
    let before = last(data);
    let Some((account, host)) = configured(cfg) else {
        return Ok(Read {
            state: "off".into(),
            ..before
        });
    };
    let at = now();
    if scheduled {
        let recent = before
            .last_try
            .as_deref()
            .and_then(|t| t.parse::<jiff::Timestamp>().ok())
            .is_some_and(|t| jiff::Timestamp::now().duration_since(t).as_mins() < EVERY_MINUTES);
        if recent {
            return Ok(Read {
                state: "waiting".into(),
                ..before
            });
        }
    }
    let to = jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date();
    let from = to
        .checked_sub(jiff::Span::new().days(READ_DAYS - 1))
        .map_err(|e| CliError::Other(e.to_string()))?;
    let got = token()
        .and_then(|t| ask(endpoint, &t, &query(account, host, from, to)))
        .and_then(|v| parse(&v).map_err(|f| (if f.authz { "token" } else { "failed" }, f.why)));
    let r = match got {
        Ok((rows, partial)) => {
            store_rows(
                store,
                &from.to_string(),
                &to.to_string(),
                &rows,
                &at,
                &source_key(account, host),
            )?;
            Read {
                state: "ok".into(),
                last_try: Some(at.clone()),
                last_ok: Some(at),
                from: Some(from.to_string()),
                to: Some(to.to_string()),
                partial,
                problem: None,
            }
        }
        Err((state, why)) => Read {
            state: state.into(),
            last_try: Some(at),
            problem: Some(why),
            ..before
        },
    };
    keep(data, &r)?;
    Ok(r)
}

/// One day's totals; `None` for a day no read covered.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Day {
    pub day: String,
    pub visits: Option<i64>,
    pub views: Option<i64>,
}

/// One entry of a breakdown, over the view's days.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Entry {
    /// What Cloudflare said: a path, a host or a country code. Empty for a
    /// visit with no referrer.
    pub key: String,
    /// For a referrer, the platform its host belongs to (`instagram`, …),
    /// `direct` (none said), `site` (the site's own pages) or `other`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    /// For a page, the design it shows (`/d/<design>/`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub design: Option<String>,
    pub visits: i64,
    pub views: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct View {
    pub schema: &'static str,
    /// Whether an account and a host are set.
    pub configured: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub read: Read,
    /// Cloudflare's days are UTC days.
    pub days: Vec<Day>,
    pub visits: i64,
    pub views: i64,
    /// Days in the range some read covered.
    pub days_read: usize,
    pub pages: Vec<Entry>,
    pub pages_more: usize,
    pub referrers: Vec<Entry>,
    pub referrers_more: usize,
    /// Visits by where they came from: each platform, direct, the site
    /// itself, and other sites.
    pub sources: Vec<Entry>,
    pub countries: Vec<Entry>,
    pub countries_more: usize,
}

/// The design a page shows: `/d/<design>` or `/d/<design>/`.
pub fn design_of(path: &str) -> Option<String> {
    let slug = path.strip_prefix("/d/")?.trim_end_matches('/');
    (!slug.is_empty()
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    .then(|| slug.to_string())
}

/// Which source a referrer's host is.
pub fn source_of(host: &str, own: Option<&str>) -> &'static str {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let h = h.strip_prefix("www.").unwrap_or(&h);
    if h.is_empty() {
        return "direct";
    }
    if own.is_some_and(|o| {
        let o = o.to_ascii_lowercase();
        let o = o.strip_prefix("www.").unwrap_or(&o).to_string();
        h == o || h.ends_with(&format!(".{o}"))
    }) {
        return "site";
    }
    let under = |d: &str| h == d || h.ends_with(&format!(".{d}"));
    const PLATFORMS: [(&str, &[&str]); 6] = [
        ("instagram", &["instagram.com"]),
        ("facebook", &["facebook.com", "fb.com", "fb.me"]),
        ("threads", &["threads.net", "threads.com"]),
        ("tiktok", &["tiktok.com"]),
        ("youtube", &["youtube.com", "youtu.be"]),
        ("divoom", &["divoom.com", "divoom-gz.com"]),
    ];
    PLATFORMS
        .iter()
        .find(|(_, ds)| ds.iter().any(|d| under(d)))
        .map(|(p, _)| *p)
        .unwrap_or("other")
}

/// The last `days` UTC days, ending today.
pub fn view(cfg: &Config, store: &Store, days: i64) -> Result<View, CliError> {
    let today = jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date();
    view_until(cfg, store, days, today)
}

pub fn view_until(cfg: &Config, store: &Store, days: i64, today: Date) -> Result<View, CliError> {
    let days = days.clamp(1, KEEP_DAYS);
    let sql = |e: rusqlite::Error| CliError::Other(format!("database: {e}"));
    let from = today
        .checked_sub(jiff::Span::new().days(days - 1))
        .map_err(|e| CliError::Other(e.to_string()))?;
    let (f, t) = (from.to_string(), today.to_string());
    let mut covered = std::collections::HashSet::new();
    {
        let mut st = store
            .conn
            .prepare("SELECT day FROM website_days WHERE day BETWEEN ?1 AND ?2")
            .map_err(sql)?;
        for d in st
            .query_map(params![f, t], |r| r.get::<_, String>(0))
            .map_err(sql)?
        {
            covered.insert(d.map_err(sql)?);
        }
    }
    let by_day: std::collections::HashMap<String, (i64, i64)> = {
        let mut st = store
            .conn
            .prepare("SELECT day, visits, views FROM website WHERE kind = 'total' AND day BETWEEN ?1 AND ?2")
            .map_err(sql)?;
        let rows = st
            .query_map(params![f, t], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))
            .map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)?
    };
    let mut out_days = Vec::new();
    let mut d = from;
    while d <= today {
        let k = d.to_string();
        let (visits, views) = match by_day.get(&k) {
            Some(&(v, p)) => (Some(v), Some(p)),
            None if covered.contains(&k) => (Some(0), Some(0)),
            None => (None, None),
        };
        out_days.push(Day {
            day: k,
            visits,
            views,
        });
        d = d.tomorrow().map_err(|e| CliError::Other(e.to_string()))?;
    }
    let own = cfg.website_host.as_deref();
    let breakdown = |kind: &str| -> Result<Vec<Entry>, CliError> {
        let mut st = store
            .conn
            .prepare(
                "SELECT key, SUM(visits), SUM(views) FROM website WHERE kind = ?1 AND day BETWEEN ?2 AND ?3
                 GROUP BY key ORDER BY SUM(visits) DESC, SUM(views) DESC, key",
            )
            .map_err(sql)?;
        let rows = st
            .query_map(params![kind, f, t], |r| {
                Ok(Entry {
                    key: r.get(0)?,
                    source: None,
                    design: None,
                    visits: r.get(1)?,
                    views: r.get(2)?,
                })
            })
            .map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    };
    let cut = |mut v: Vec<Entry>| {
        let more = v.len().saturating_sub(TOP);
        v.truncate(TOP);
        (v, more)
    };
    let mut refs = breakdown("referrer")?;
    for e in &mut refs {
        e.source = Some(source_of(&e.key, own));
    }
    let mut sources: Vec<Entry> = Vec::new();
    for e in &refs {
        let s = e.source.unwrap_or("other");
        match sources.iter_mut().find(|x| x.source == Some(s)) {
            Some(x) => {
                x.visits += e.visits;
                x.views += e.views;
            }
            None => sources.push(Entry {
                key: s.to_string(),
                source: Some(s),
                design: None,
                visits: e.visits,
                views: e.views,
            }),
        }
    }
    sources.sort_by(|a, b| {
        (b.visits, b.views)
            .cmp(&(a.visits, a.views))
            .then(a.key.cmp(&b.key))
    });
    let mut pages = breakdown("page")?;
    for e in &mut pages {
        e.design = design_of(&e.key);
    }
    let (pages, pages_more) = cut(pages);
    let (referrers, referrers_more) = cut(refs);
    let (countries, countries_more) = cut(breakdown("country")?);
    Ok(View {
        schema: "creator-portal-website/v1",
        configured: configured(cfg).is_some(),
        host: cfg.website_host.clone(),
        read: last(&store.dir),
        visits: out_days.iter().filter_map(|d| d.visits).sum(),
        views: out_days.iter().filter_map(|d| d.views).sum(),
        days_read: out_days.iter().filter(|d| d.visits.is_some()).count(),
        days: out_days,
        pages,
        pages_more,
        referrers,
        referrers_more,
        sources,
        countries,
        countries_more,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/cloudflare-web-analytics.json"
        ))
        .unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn cfg() -> Config {
        Config {
            website_account: Some("0000000000000000000000000000dead".into()),
            website_host: Some("site.example".into()),
            ..Config::default()
        }
    }

    #[test]
    fn the_request_asks_for_one_account_one_host_and_the_days() {
        let q = query(
            "acct",
            "site.example",
            "2026-12-01".parse().unwrap(),
            "2026-12-14".parse().unwrap(),
        );
        let text = q["query"].as_str().unwrap();
        for want in [
            "total: rumPageloadEventsAdaptiveGroups",
            "requestPath",
            "refererHost",
            "countryName",
            "sum { visits }",
        ] {
            assert!(text.contains(want), "{want}");
        }
        assert_eq!(q["variables"]["account"], "acct");
        assert_eq!(
            q["variables"]["filter"]["AND"],
            json!([{"date_geq": "2026-12-01"}, {"date_leq": "2026-12-14"}, {"requestHost_in": ["site.example", "www.site.example"]}])
        );
    }

    #[test]
    fn an_answer_becomes_rows_and_an_error_is_cloudflare_s_words() {
        let (rows, partial) = parse(&fixture()).unwrap();
        assert!(!partial);
        let total: Vec<_> = rows.iter().filter(|r| r.kind == "total").collect();
        assert_eq!(total.len(), 2);
        assert!(
            rows.iter()
                .any(|r| r.kind == "referrer" && r.key.is_empty()),
            "no referrer is kept as empty"
        );
        let err = parse(
            &json!({"data": null, "errors": [{"message": "not authorized for that account"}]}),
        );
        assert_eq!(
            err.unwrap_err(),
            Fault {
                authz: true,
                why: "not authorized for that account".into()
            }
        );
        let coded = parse(&json!({"errors": [{"message": "no", "extensions": {"code": "authz"}}]}));
        assert!(coded.unwrap_err().authz);
        // A group missing its counts is a changed answer, not zero visits.
        let mut changed = fixture();
        changed["data"]["viewer"]["accounts"][0]["total"][0]["sum"] = json!({});
        let f = parse(&changed).unwrap_err();
        assert!(!f.authz && f.why.contains("sum.visits"), "{f:?}");
        assert!(parse(&json!({"data": {"viewer": {"accounts": []}}})).is_err());
    }

    #[test]
    fn a_referrer_s_host_names_its_platform() {
        let own = Some("site.example");
        for (host, want) in [
            ("l.instagram.com", "instagram"),
            ("www.instagram.com", "instagram"),
            ("lm.facebook.com", "facebook"),
            ("l.threads.net", "threads"),
            ("www.tiktok.com", "tiktok"),
            ("m.youtube.com", "youtube"),
            ("", "direct"),
            ("www.site.example", "site"),
            ("search.example", "other"),
            ("notinstagram.com", "other"),
        ] {
            assert_eq!(source_of(host, own), want, "{host}");
        }
    }

    #[test]
    fn days_add_up_from_the_store_and_a_day_never_read_stays_missing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let (rows, _) = parse(&fixture()).unwrap();
        store_rows(
            &store,
            "2026-12-12",
            "2026-12-14",
            &rows,
            "2026-12-14T12:00:00Z",
            "a site.example",
        )
        .unwrap();
        let v = view_until(&cfg(), &store, 4, "2026-12-14".parse().unwrap()).unwrap();
        let days: Vec<_> = v.days.iter().map(|d| (d.day.as_str(), d.visits)).collect();
        assert_eq!(
            days,
            [
                ("2026-12-11", None),
                ("2026-12-12", Some(0)),
                ("2026-12-13", Some(30)),
                ("2026-12-14", Some(12))
            ]
        );
        assert_eq!((v.visits, v.views, v.days_read), (42, 61, 3));
        assert_eq!(v.pages[0].key, "/");
        assert_eq!(v.pages[1].design.as_deref(), Some("example-lake"));
        assert_eq!(design_of("/d/example-lake/"), Some("example-lake".into()));
        assert_eq!(design_of("/d/"), None);
        assert_eq!(design_of("/d/a/b"), None);
        assert_eq!(v.countries[0].key, "US");
        let src: Vec<_> = v
            .sources
            .iter()
            .map(|e| (e.key.as_str(), e.visits))
            .collect();
        assert_eq!(
            src,
            [
                ("instagram", 20),
                ("direct", 15),
                ("threads", 5),
                ("site", 2)
            ]
        );

        // A later read of the same days replaces them.
        store_rows(
            &store,
            "2026-12-13",
            "2026-12-14",
            &[],
            "2026-12-14T13:00:00Z",
            "a site.example",
        )
        .unwrap();
        let v = view_until(&cfg(), &store, 4, "2026-12-14".parse().unwrap()).unwrap();
        assert_eq!(v.visits, 0);
        assert_eq!(v.days_read, 3);

        // Another site's read drops this one's days, and nothing older than
        // the longest view is kept.
        store_rows(
            &store,
            "2026-12-14",
            "2026-12-14",
            &[],
            "t",
            "b other.example",
        )
        .unwrap();
        let v = view_until(&cfg(), &store, 4, "2026-12-14".parse().unwrap()).unwrap();
        assert_eq!(v.days_read, 1, "only the new site's day");
        assert_eq!(source_key("ABC", "WWW.Other.example/"), "abc other.example");
        store_rows(
            &store,
            "2026-01-01",
            "2026-01-01",
            &[],
            "t",
            "b other.example",
        )
        .unwrap();
        store_rows(
            &store,
            "2026-12-14",
            "2026-12-14",
            &[],
            "t",
            "b other.example",
        )
        .unwrap();
        let old: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM website_days WHERE day = '2026-01-01'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(old, 0);
        // A range is bounded.
        assert_eq!(
            view_until(&cfg(), &store, 5_000_000, "2026-12-14".parse().unwrap())
                .unwrap()
                .days
                .len(),
            184
        );
        assert_eq!(
            view_until(&cfg(), &store, -3, "2026-12-14".parse().unwrap())
                .unwrap()
                .days
                .len(),
            1
        );
    }

    #[test]
    fn a_read_stores_what_cloudflare_said_and_a_refusal_keeps_the_last_good_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/graphql", server.server_addr().to_ip().unwrap());
        let answer = fixture().to_string();
        let t = std::thread::spawn(move || {
            let mut req = server.recv().unwrap();
            let auth = req
                .headers()
                .iter()
                .find(|h| h.field.equiv("authorization"))
                .map(|h| h.value.to_string());
            let mut body = String::new();
            req.as_reader().read_to_string(&mut body).unwrap();
            req.respond(tiny_http::Response::from_string(answer))
                .unwrap();
            let req = server.recv().unwrap();
            req.respond(tiny_http::Response::from_string("{}").with_status_code(403))
                .unwrap();
            (auth, body)
        });
        let tok = || Ok(Secret::new("dummy-token"));
        let r = read_with(&cfg(), &store, false, &url, tok).unwrap();
        assert_eq!(r.state, "ok", "{r:?}");
        let r2 = read_with(&cfg(), &store, false, &url, tok).unwrap();
        assert_eq!(
            (r2.state.as_str(), r2.last_ok.as_deref()),
            ("token", r.last_ok.as_deref())
        );
        let (auth, body) = t.join().unwrap();
        assert_eq!(auth.as_deref(), Some("Bearer dummy-token"));
        assert!(body.contains("site.example"));
        assert_eq!(last(&store.dir).state, "token");

        // Within the hour, a scheduled run does not ask.
        let r3 = read_with(&cfg(), &store, true, &url, || panic!("no token read")).unwrap();
        assert_eq!(r3.state, "waiting");
        // Not set up: nothing read.
        let off = read_with(&Config::default(), &store, false, &url, || {
            panic!("no token read")
        })
        .unwrap();
        assert_eq!(off.state, "off");
    }
}
