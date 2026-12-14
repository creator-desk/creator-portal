//! What the posting scheduler recorded about each post it sends: from its
//! state file, the `posts` map keyed `<platform>/<design>`. Each record says
//! where the send got to (`sending`, `sent`, `pending`, `failed`, `unknown`),
//! the error when there was one, and `live` once the scheduler has looked the
//! post up on its platform and found it.
//!
//! The calendar reads these as evidence beside the snapshots: a post the
//! scheduler saw live has gone out, even before a snapshot has read it; a
//! failure shows only when the scheduler recorded one and no post is found.
//! The scheduler also keeps the address of what it sent, which joins a post
//! whose id at sending differs from the platform's own (TikTok, sent through
//! Buffer, is sent under Buffer's id).

use std::path::Path;

use pk_cli_core::CliError;
use serde::Serialize;
use serde_json::Value;

use crate::plan::LedgerPost;

/// The scheduler's look-up of a sent post on its platform.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Live {
    /// When the scheduler found it.
    pub at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The platform's word for it (`public`, `published`), or `seen`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// One post the scheduler handled.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sent {
    pub platform: String,
    pub design: String,
    /// The planned local time it was sent for (`YYYY-MM-DDTHH:MM`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// `sending`, `sent`, `pending`, `failed`, `unknown`.
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The tool said it was sent or tried before: it may be out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub may_be_out: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
}

/// The scheduler's records, and when it last wrote them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SentLog {
    pub posts: Vec<Sent>,
    pub updated_at: Option<String>,
    /// What in the file was not as expected: said beside the view, so an
    /// unreadable shape never passes for "nothing recorded".
    pub warnings: Vec<String>,
    /// The plan's time zone, for a record time written as an instant (with
    /// an offset or `Z`); without it such a time matches no slot.
    pub tz: Option<jiff::tz::TimeZone>,
    /// The scheduler's open stops (its `stopped` map), by scope: each
    /// waits for a person to clear it. The scope `notify` is its own
    /// alerts, which then cannot say anything.
    pub stopped: Vec<(String, String)>,
}

/// Hours after which the scheduler's records are said to be old.
pub const STALE_HOURS: i64 = 3;

impl SentLog {
    /// The record for a platform's slot of a design planned at `at`: the
    /// one sent for that time. Only when the slot or the record has no time
    /// of day to compare is the design's only record on that platform taken;
    /// a record for another time is never another slot's evidence.
    pub fn find(&self, platform: &str, design: &str, at: Option<&str>) -> Option<&Sent> {
        let tz = self.tz.as_ref();
        let minute = |t: &str| minute(t, tz);
        // A record time that names a time at all, placeable here or not, is
        // never taken as untimed.
        let timed = |t: &str| {
            parse_time(t).is_some()
                || t.parse::<jiff::civil::DateTime>().is_ok()
                || t.get(..16)
                    .is_some_and(|x| x.parse::<jiff::civil::DateTime>().is_ok())
        };
        let at = at.and_then(minute);
        let mine = || {
            self.posts
                .iter()
                .filter(move |s| s.platform == platform && s.design == design)
        };
        if let Some(t) = at {
            if let Some(s) = mine().find(|s| s.at.as_deref().and_then(minute) == Some(t)) {
                return Some(s);
            }
        }
        let untimed = |s: &&Sent| at.is_none() || !s.at.as_deref().is_some_and(timed);
        let mut all = mine().filter(untimed);
        let one = all.next();
        all.next().is_none().then_some(one).flatten()
    }

    /// When the scheduler last wrote its records, if that is more than
    /// [`STALE_HOURS`] ago or it never said.
    pub fn old_since(&self, now: jiff::Timestamp) -> Option<String> {
        let at = self.updated_at.as_deref();
        match at.and_then(parse_time) {
            Some(t) if now.duration_since(t).as_hours() < STALE_HOURS => None,
            _ => Some(at.unwrap_or("an unknown time").to_string()),
        }
    }

    /// Each sent post as a ledger names it, by its id and by its address.
    pub fn ledger(&self) -> Vec<LedgerPost> {
        self.posts
            .iter()
            .filter(|s| s.post_id.is_some())
            .map(|s| LedgerPost {
                platform: s.platform.clone(),
                post_id: s.post_id.clone().unwrap_or_default(),
                url: s.url.clone(),
                design: s.design.clone(),
                variant: None,
                title: None,
            })
            .collect()
    }
}

/// Reads the state file. A configured file that is missing is said, not
/// taken for an empty log: a mistyped path must not read as "nothing sent".
pub fn load(path: &Path) -> Result<SentLog, CliError> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        CliError::Other(format!(
            "cannot read the scheduler's state file {}: {e}",
            path.display()
        ))
    })?;
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| CliError::Other(format!("{} is not JSON: {e}", path.display())))?;
    Ok(parse(&v))
}

/// A planned local time to the minute. A bare local time is read as
/// written, with or without seconds; one with an offset or `Z` is an
/// instant, turned into the plan's zone, and matches nothing without it.
fn minute(t: &str, tz: Option<&jiff::tz::TimeZone>) -> Option<jiff::civil::DateTime> {
    let dt = match parse_time(t) {
        Some(instant) => instant.to_zoned(tz?.clone()).datetime(),
        None => t.parse::<jiff::civil::DateTime>().ok()?,
    };
    dt.with().second(0).subsec_nanosecond(0).build().ok()
}

/// A time the scheduler writes, with or without its offset.
pub fn parse_time(s: &str) -> Option<jiff::Timestamp> {
    s.parse::<jiff::Timestamp>()
        .ok()
        .or_else(|| s.parse::<jiff::Zoned>().ok().map(|z| z.timestamp()))
}

/// An address fit to link to: http or https only.
fn web(u: Option<String>) -> Option<String> {
    u.filter(|u| {
        let l = u.to_ascii_lowercase();
        l.starts_with("https://") || l.starts_with("http://")
    })
}

pub fn parse(v: &Value) -> SentLog {
    let text = |m: &serde_json::Map<String, Value>, k: &str| -> Option<String> {
        match m.get(k)? {
            Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    };
    let Some(top) = v.as_object() else {
        return SentLog {
            warnings: vec![
                "the scheduler's state file is not a JSON object; none of its records are read"
                    .into(),
            ],
            ..Default::default()
        };
    };
    let updated_at = text(top, "updated_at");
    let mut stopped: Vec<(String, String)> = top
        .get("stopped")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(scope, why)| {
                    let why = why.as_str().map_or_else(|| why.to_string(), String::from);
                    (scope.clone(), why)
                })
                .collect()
        })
        .unwrap_or_default();
    stopped.sort();
    let Some(map) = top.get("posts").and_then(Value::as_object) else {
        return SentLog {
            updated_at,
            stopped,
            warnings: vec![
                "the scheduler's state file has no `posts` map; none of its records are read"
                    .into(),
            ],
            ..Default::default()
        };
    };
    let mut posts = Vec::new();
    let mut skipped = 0;
    for (key, rec) in map {
        let Some(m) = rec.as_object() else {
            skipped += 1;
            continue;
        };
        let (kp, kd) = key.split_once('/').unwrap_or(("", key));
        let platform = text(m, "platform").unwrap_or_else(|| kp.to_string());
        let design = text(m, "design").unwrap_or_else(|| kd.to_string());
        if platform.is_empty() || design.is_empty() {
            skipped += 1;
            continue;
        }
        let live = m.get("live").and_then(Value::as_object).and_then(|l| {
            Some(Live {
                at: text(l, "at")?,
                url: web(text(l, "url")),
                status: text(l, "status"),
            })
        });
        posts.push(Sent {
            url: live
                .as_ref()
                .and_then(|l| l.url.clone())
                .or_else(|| web(text(m, "url"))),
            platform,
            design,
            at: text(m, "at"),
            state: text(m, "state").unwrap_or_else(|| "unknown".into()),
            post_id: text(m, "post_id"),
            sent_at: text(m, "sent_at"),
            error: text(m, "error"),
            may_be_out: m.get("already_posted").and_then(Value::as_bool) == Some(true),
            live,
        });
    }
    posts.sort_by(|a, b| (&a.platform, &a.design, &a.at).cmp(&(&b.platform, &b.design, &b.at)));
    let mut warnings = Vec::new();
    if skipped > 0 {
        warnings.push(format!(
            "{skipped} of the scheduler's records are not in the shape this portal reads; they are left out"
        ));
    }
    SentLog {
        posts,
        updated_at,
        warnings,
        tz: None,
        stopped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> SentLog {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/scheduler-state.json"
        ))
        .unwrap();
        parse(&serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn each_record_says_how_far_its_send_got_and_what_was_seen_live() {
        let log = fixture();
        assert_eq!(log.updated_at.as_deref(), Some("2026-12-14T06:03:00-05:00"));
        let tiktok = log
            .find("tiktok", "example-lake", Some("2026-12-12T13:00"))
            .unwrap();
        assert_eq!(tiktok.state, "sent");
        assert_eq!(
            tiktok.post_id.as_deref(),
            Some("dummy-buffer-0001"),
            "Buffer's id"
        );
        assert_eq!(
            tiktok.url.as_deref(),
            Some("https://tiktok.example/@example/video/900000000000000001"),
            "the live address names the platform's own id"
        );
        let failed = log
            .find("youtube", "example-lake", Some("2026-12-12T15:00"))
            .unwrap();
        assert_eq!(
            (failed.state.as_str(), failed.live.is_none()),
            ("failed", true)
        );
        assert!(failed.error.as_deref().unwrap().contains("quota"));
        let maybe = log
            .find("facebook", "example-lake", Some("2026-12-12T09:00"))
            .unwrap();
        assert!(maybe.may_be_out);
    }

    #[test]
    fn a_slot_finds_its_send_by_time_and_never_another_time_s() {
        let log = fixture();
        assert!(log
            .find("tiktok", "example-lake", Some("2026-12-12T13:00"))
            .is_some());
        assert!(
            log.find("tiktok", "example-lake", Some("2026-12-13T13:00"))
                .is_none(),
            "a record for another time is not this slot's"
        );
        assert!(
            log.find("tiktok", "example-lake", Some("posted before 2026-12-21"))
                .is_some(),
            "a slot with no time of day takes the only one"
        );
        assert!(
            log.find("tiktok", "example-lake", Some("2026-12-12T13:00:00"))
                .is_some(),
            "the same minute, written with seconds"
        );
        let secs = parse(
            &serde_json::json!({"posts": {"tiktok/example-lake": {"state": "sent",
            "at": "2026-12-12T13:00:00-05:00"}}}),
        );
        assert!(
            secs.find("tiktok", "example-lake", Some("2026-12-12T13:00"))
                .is_none(),
            "an instant with no zone to read it in matches nothing"
        );
        let ny = Some(jiff::tz::TimeZone::get("America/New_York").unwrap());
        let secs = SentLog {
            tz: ny.clone(),
            ..secs
        };
        assert!(
            secs.find("tiktok", "example-lake", Some("2026-12-12T13:00"))
                .is_some(),
            "with an offset"
        );
        assert!(secs
            .find("tiktok", "example-lake", Some("2026-12-12T13:01"))
            .is_none());
        let utc = parse(
            &serde_json::json!({"posts": {"tiktok/example-lake": {"state": "sent",
            "at": "2026-12-12T18:00:00Z"}, "tiktok/example-lake-2": {"design": "example-lake",
            "platform": "tiktok", "state": "sent", "at": "2026-12-12T18:00"}}}),
        );
        let utc = SentLog { tz: ny, ..utc };
        assert_eq!(
            utc.find("tiktok", "example-lake", Some("2026-12-12T13:00"))
                .unwrap()
                .at
                .as_deref(),
            Some("2026-12-12T18:00:00Z"),
            "18:00 in UTC is the 13:00 slot in New York, not the 18:00 one"
        );
        assert!(log.find("tiktok", "example-hill", None).is_none());
        assert_eq!(
            log.find("instagram", "example-twice", Some("2026-12-13T09:00"))
                .unwrap()
                .post_id
                .as_deref(),
            Some("900000000000000020")
        );
        assert!(log
            .find("instagram", "example-twice", Some("2026-12-14T09:00"))
            .is_none());
    }

    #[test]
    fn a_missing_file_or_an_unknown_shape_is_said_not_read_as_nothing_sent() {
        let d = tempfile::tempdir().unwrap();
        assert!(load(&d.path().join("state.json")).is_err());
        let log = parse(&serde_json::json!({"updated_at": "2026-12-14T06:00:00Z", "sends": []}));
        assert!(log.posts.is_empty() && log.warnings[0].contains("no `posts` map"));
        assert!(!parse(&serde_json::json!([])).warnings.is_empty());
        assert_eq!(
            fixture().warnings,
            vec!["1 of the scheduler's records are not in the shape this portal reads; they are left out"]
        );
    }

    #[test]
    fn only_a_web_address_is_kept_and_old_records_are_said_to_be() {
        let log = parse(
            &serde_json::json!({"updated_at": "2026-12-14T06:00:00-05:00", "posts": {
            "tiktok/example-lake": {"state": "sent", "post_id": "900001", "url": "javascript:alert(1)",
                "live": {"at": "2026-12-12T14:00:00-05:00", "url": "file:///example/x"}}}}),
        );
        assert_eq!(log.posts[0].url, None);
        assert_eq!(log.posts[0].live.as_ref().unwrap().url, None);
        let t = |s: &str| s.parse::<jiff::Timestamp>().unwrap();
        assert_eq!(log.old_since(t("2026-12-14T12:00:00Z")), None);
        assert_eq!(
            log.old_since(t("2026-12-14T15:00:00Z")).as_deref(),
            Some("2026-12-14T06:00:00-05:00")
        );
    }
}
