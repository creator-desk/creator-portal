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
}

impl SentLog {
    /// The record for a platform's slot of a design, planned at `at`: the
    /// one sent for that time, else the design's only one on that platform.
    pub fn find(&self, platform: &str, design: &str, at: Option<&str>) -> Option<&Sent> {
        let mine = || {
            self.posts
                .iter()
                .filter(move |s| s.platform == platform && s.design == design)
        };
        mine()
            .find(|s| at.is_some() && s.at.as_deref() == at)
            .or_else(|| {
                let mut all = mine();
                let one = all.next();
                all.next().is_none().then_some(one).flatten()
            })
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

/// Reads the state file; a missing file is an empty log.
pub fn load(path: &Path) -> Result<SentLog, CliError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(SentLog::default()),
        Err(e) => {
            return Err(CliError::Other(format!(
                "cannot read {}: {e}",
                path.display()
            )))
        }
    };
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| CliError::Other(format!("{} is not JSON: {e}", path.display())))?;
    Ok(parse(&v))
}

pub fn parse(v: &Value) -> SentLog {
    let text = |m: &serde_json::Map<String, Value>, k: &str| -> Option<String> {
        match m.get(k)? {
            Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    };
    let mut posts = Vec::new();
    for (key, rec) in v
        .get("posts")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let Some(m) = rec.as_object() else { continue };
        let (kp, kd) = key.split_once('/').unwrap_or(("", key));
        let platform = text(m, "platform").unwrap_or_else(|| kp.to_string());
        let design = text(m, "design").unwrap_or_else(|| kd.to_string());
        if platform.is_empty() || design.is_empty() {
            continue;
        }
        let live = m.get("live").and_then(Value::as_object).and_then(|l| {
            Some(Live {
                at: text(l, "at")?,
                url: text(l, "url"),
                status: text(l, "status"),
            })
        });
        posts.push(Sent {
            url: live
                .as_ref()
                .and_then(|l| l.url.clone())
                .or_else(|| text(m, "url")),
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
    SentLog {
        posts,
        updated_at: text(v.as_object().unwrap_or(&Default::default()), "updated_at"),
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
        let failed = log.find("youtube", "example-lake", None).unwrap();
        assert_eq!(
            (failed.state.as_str(), failed.live.is_none()),
            ("failed", true)
        );
        assert!(failed.error.as_deref().unwrap().contains("quota"));
        let maybe = log.find("facebook", "example-lake", None).unwrap();
        assert!(maybe.may_be_out);
    }

    #[test]
    fn a_slot_finds_its_send_by_time_or_as_the_only_one() {
        let log = fixture();
        assert!(log
            .find("tiktok", "example-lake", Some("2026-12-12T13:00"))
            .is_some());
        assert!(
            log.find("tiktok", "example-lake", Some("2026-12-13T13:00"))
                .is_some(),
            "the only one"
        );
        assert!(log.find("tiktok", "example-hill", None).is_none());
        assert_eq!(
            log.find("instagram", "example-twice", Some("2026-12-13T09:00"))
                .unwrap()
                .post_id
                .as_deref(),
            Some("900000000000000020")
        );
        assert!(
            log.find("instagram", "example-twice", Some("2026-12-14T09:00"))
                .is_none(),
            "two, neither at that time"
        );
    }

    #[test]
    fn a_missing_file_is_an_empty_log() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            load(&d.path().join("state.json")).unwrap(),
            SentLog::default()
        );
    }
}
