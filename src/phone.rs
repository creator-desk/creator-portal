//! The copy of the portal a phone reads: one read-only document holding what
//! Content, Calendar and Reception show, with each number's reading time,
//! the design art at 64 by 64, and how many comments waited when the Inbox
//! was last read, and the account's own level and the running contest
//! (`account.rs`). It holds no comment, no commenter and no follower unless
//! the owner turns on `phone_people` or `phone_messages`; never anyone
//! else's id. Making it calls no platform tool.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use jiff::ToSpan;
use pk_cli_core::CliError;
use serde_json::{json, Map, Value};

use crate::art::{self, Variant};
use crate::config::Config;
use crate::inbox;
use crate::store::{self, Store};
use crate::thumb;
use crate::views;

pub const SCHEMA: &str = "creator-portal-phone/v1";
/// A post's hourly history reaches back this far in the copy.
const HISTORY_DAYS: i64 = 7;
/// Art moves in the copy until this many bytes of it do, for the designs
/// posted last first; the rest are stills.
const MOVING_BYTES: usize = 1024 * 1024;
/// A drawing whose moving copy is larger than this is a still.
const MOVING_EACH: usize = 96 * 1024;

fn value(v: impl serde::Serialize) -> Result<Value, CliError> {
    serde_json::to_value(v).map_err(|e| CliError::Other(e.to_string()))
}

/// The document, from the store and files on this computer only.
pub fn document(cfg: &Config, store: &Store, data: &Path) -> Result<Value, CliError> {
    let rec = views::records(cfg, store)?;
    let content = views::content(store, &rec)?;

    // A platform's state and when it was read. Not why it is not read:
    // that may quote a tool, and it is for the screen it can be fixed at.
    let status: Vec<Value> = views::status(cfg, store)?
        .into_iter()
        .map(|p| json!({"platform": p.platform, "state": p.state, "last_ok": p.last_ok, "last_try": p.last_try}))
        .collect();

    let mut reception = Map::new();
    for days in [7, 30, 90] {
        let mut v = value(views::reception(cfg, store, &rec, days)?)?;
        v["status"] = json!(status);
        reception.insert(days.to_string(), v);
    }
    // The site's counts, as the Reception ranges have them. Totals only, as
    // Cloudflare gives them; why a read failed stays on this computer.
    let website = match crate::website::configured(cfg) {
        None => Value::Null,
        Some(_) => {
            let mut m = Map::new();
            for days in [7, 30, 90] {
                let mut v = value(crate::website::view(cfg, store, days)?)?;
                // Of the read, only these: a field added later stays on
                // this computer until it is named here.
                let read = &v["read"];
                v["read"] = json!({
                    "state": read["state"], "last_ok": read["last_ok"], "last_try": read["last_try"],
                    "from": read["from"], "to": read["to"], "partial": read["partial"],
                });
                m.insert(days.to_string(), v);
            }
            Value::Object(m)
        }
    };
    // The Associates figures: the totals for each range and when they were
    // read, nothing more (`affiliate::phone_copy`).
    let affiliate = match crate::affiliate::configured(cfg) {
        None => Value::Null,
        Some(_) => {
            let mut m = Map::new();
            for days in [7, 30, 90] {
                let v = crate::affiliate::view(cfg, store, days)?;
                m.insert(days.to_string(), crate::affiliate::phone_copy(&v));
            }
            Value::Object(m)
        }
    };
    let mut sparks = Map::new();
    for days in [7, 30] {
        sparks.insert(days.to_string(), value(views::sparks(store, days)?)?);
    }

    let since = jiff::Timestamp::now()
        .checked_sub((HISTORY_DAYS * 24).hours())
        .map(store::hour_of)
        .map_err(|e| CliError::Other(e.to_string()))?;
    let mut history = Map::new();
    let joined = content.designs.iter().flat_map(|d| &d.posts);
    for p in joined.chain(&content.unjoined) {
        let all = views::history(store, &p.platform, &p.id)?;
        let points: Vec<_> = all.iter().filter(|x| x.hour >= since).collect();
        let cut = points.len() < all.len();
        history.insert(
            format!("{}:{}", p.platform, p.id),
            json!({"points": points, "cut": cut}),
        );
    }

    Ok(json!({
        "schema": SCHEMA,
        "made_at": store::now(),
        "status": {"writes": false, "platforms": status},
        "content": unwarned(value(&content)?),
        "calendar": calendar_copy(unwarned(value(views::calendar(store, &rec, "0000-01-01", "9999-12-31")?)?)),
        "reception": reception,
        "website": website,
        "affiliate": affiliate,
        // Whether the background jobs run: one line and what is not well.
        "health": crate::health::phone_copy(&crate::health::check(cfg, store)),
        "sparks": sparks,
        "history": history,
        "history_days": HISTORY_DAYS,
        "inbox": inbox::seen(data),
        "account": account(cfg, data),
        "people": people(cfg, store, &rec, data)?,
        "art": drawings(cfg, &content),
    }))
}

/// Each platform's own standing, and with `phone_messages` its message
/// threads (names, times and last messages).
fn account(cfg: &Config, data: &Path) -> Map<String, Value> {
    let names: Vec<String> = cfg.platforms().into_iter().map(|p| p.name).collect();
    let mut all = crate::account::all(data, &names);
    if cfg.phone_messages {
        for name in &names {
            if let Ok(Some(m)) = crate::messages::kept(data, name) {
                all.entry(name.clone()).or_insert_with(|| json!({}))["messages"] = m;
            }
        }
    }
    all
}

/// With `phone_people`, each platform that lists its followers: who
/// follows and is followed, every kept thread and what waits for an
/// answer, by name and text with no id (`people::phone`). Otherwise null.
fn people(
    cfg: &Config,
    store: &Store,
    rec: &views::Records,
    data: &Path,
) -> Result<Value, CliError> {
    if !cfg.phone_people {
        return Ok(Value::Null);
    }
    let posts = views::content_posts(store, rec)?;
    let mut out = Map::new();
    for p in cfg.platforms() {
        if crate::platforms::Cli::lists_follows(&p) {
            let v = crate::people::phone(&posts, data, &p.name);
            if !v.is_null() {
                out.insert(p.name, v);
            }
        }
    }
    Ok(Value::Object(out))
}

/// Without its warnings: they name this computer's files.
fn unwarned(mut v: Value) -> Value {
    if let Some(m) = v.as_object_mut() {
        m.shift_remove("warnings");
    }
    v
}

/// The calendar without the scheduler's own records and words: its error
/// text can name a path or quote a tool, and is for this computer's screen.
/// Each slot keeps its state, its link, when it was found and the reason
/// in the portal's own words.
fn calendar_copy(mut v: Value) -> Value {
    for e in v["entries"].as_array_mut().into_iter().flatten() {
        for s in e["slots"].as_array_mut().into_iter().flatten() {
            if let Some(m) = s.as_object_mut() {
                m.shift_remove("sent");
                m.shift_remove("error");
            }
        }
    }
    v
}

/// Each design's art as `data:` addresses, by variant.
fn drawings(
    cfg: &Config,
    content: &views::Content,
) -> BTreeMap<String, BTreeMap<&'static str, String>> {
    let newest = |d: &views::Design| d.posts.iter().filter_map(|p| p.published_at.clone()).max();
    let mut designs: Vec<&views::Design> = content.designs.iter().collect();
    designs.sort_by_key(|d| std::cmp::Reverse(newest(d)));
    let mut left = MOVING_BYTES;
    let mut out = BTreeMap::new();
    for d in designs {
        let posted = !d.posts.is_empty();
        let mut have = BTreeMap::new();
        for v in [Variant::Art, Variant::Face] {
            let Some(gif) = drawing(cfg, &d.slug, v, posted, &mut left) else {
                continue;
            };
            let data = base64::engine::general_purpose::STANDARD.encode(gif);
            have.insert(v.name(), format!("data:image/gif;base64,{data}"));
        }
        if !have.is_empty() {
            out.insert(d.slug.clone(), have);
        }
    }
    out
}

/// One drawing, moving while there is room for it.
fn drawing(
    cfg: &Config,
    slug: &str,
    v: Variant,
    posted: bool,
    left: &mut usize,
) -> Option<Vec<u8>> {
    let (path, _) = art::find(cfg, slug, v)?;
    let bytes = std::fs::read(path).ok()?;
    if posted {
        if let Ok(moving) = thumb::small(&bytes, usize::MAX) {
            if moving.len() <= MOVING_EACH.min(*left) {
                *left -= moving.len();
                return Some(moving);
            }
        }
    }
    thumb::small(&bytes, 1).ok()
}

/// The document as it is uploaded: gzipped JSON.
pub fn packed(doc: &Value) -> Result<Vec<u8>, CliError> {
    let bytes = serde_json::to_vec(doc).map_err(|e| CliError::Other(e.to_string()))?;
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&bytes)
        .and_then(|()| gz.finish())
        .map_err(|e| CliError::Other(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn the_copy_carries_a_design_s_art_small_and_says_what_it_is_made_of() {
        let dir = tempfile::tempdir().unwrap();
        let calendar = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/calendar.yaml");
        std::fs::copy(calendar, dir.path().join("calendar.yaml")).unwrap();
        std::fs::write(
            dir.path().join("example-lantern.gif"),
            thumb::tests::drawing(64, 8),
        )
        .unwrap();
        let cfg = Config {
            plan_dir: Some(dir.path().display().to_string()),
            art: vec![dir.path().join("{slug}.gif").display().to_string()],
            ..Config::default()
        };
        let store = Store::open(&dir.path().join("data")).unwrap();
        let doc = document(&cfg, &store, &dir.path().join("data")).unwrap();
        assert_eq!(doc["schema"], SCHEMA);
        assert_eq!(doc["status"]["writes"], false);
        assert!(
            doc["status"].get("data_dir").is_none(),
            "no path of this computer"
        );
        assert!(doc["inbox"].is_null(), "never read, so not 0");
        let art = doc["art"]["example-lantern"]["art"].as_str().unwrap();
        assert!(art.starts_with("data:image/gif;base64,R0lGOD"), "{art}");

        // What is kept of other people stays out of it.
        let data = dir.path().join("data");
        let people = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/kept/people-v1.json"
        );
        std::fs::create_dir_all(data.join("people")).unwrap();
        std::fs::copy(people, data.join("people/divoom.json")).unwrap();
        let read = crate::inbox::tests::read_inbox("2026-12-10T12:00:00Z");
        crate::inbox::keep_seen(&data, &read).unwrap();
        let doc = document(&cfg, &store, &data).unwrap();
        assert_eq!(doc["inbox"]["divoom"]["waiting"], 1);
        assert!(doc["account"].as_object().unwrap().is_empty(), "never read");
        let said = doc.to_string();
        for theirs in ["Commenter", "Follower", "Lovely"] {
            assert!(!said.contains(theirs), "{theirs}");
        }
        assert!(doc["people"].is_null(), "off unless the owner turns it on");

        // The site's counts go; why the last read failed does not.
        assert!(doc["website"].is_null(), "not set up");
        std::fs::write(
            data.join("website.json"),
            r#"{"schema": "creator-portal-website-read/v1", "last": {"state": "failed",
                "last_try": "2026-12-14T12:00:00Z", "problem": "cannot reach /Users/example/private"}}"#,
        )
        .unwrap();
        let mut site = cfg.clone();
        site.website_account = Some("0000000000000000000000000000dead".into());
        site.website_host = Some("site.example".into());
        let doc = document(&site, &store, &data).unwrap();
        let w = doc["website"]["30"].clone();
        assert_eq!(
            (
                w["read"]["state"].as_str(),
                w["days"].as_array().unwrap().len()
            ),
            (Some("failed"), 30)
        );
        assert!(
            !doc["website"].to_string().contains("/Users/example")
                && !doc.to_string().contains("0000000000000000000000000000dead"),
            "{}",
            doc["website"]
        );

        // The scheduler's error text stays on this computer; its verdict goes.
        let state = dir.path().join("state.json");
        std::fs::write(
            &state,
            r#"{"updated_at": "2026-11-20T12:00:00-05:00", "posts": {"divoom/snowy-harbour": {"at": "2026-11-20T11:00",
                "state": "failed", "error": "pixoo: cannot open /Users/example/private/drawing.gif"}}}"#,
        )
        .unwrap();
        let mut sched = cfg.clone();
        sched.scheduler_state = Some(state.display().to_string());
        let local = views::calendar(
            &store,
            &views::records(&sched, &store).unwrap(),
            "2026-11-20",
            "2026-11-20",
        )
        .unwrap();
        let slot = &local.entries[0].slots[0];
        assert_eq!(
            (slot.state, slot.error.as_deref()),
            (
                "failed",
                Some("pixoo: cannot open /Users/example/private/drawing.gif")
            )
        );
        let doc = document(&sched, &store, &data).unwrap();
        let cal = doc["calendar"].to_string();
        assert!(
            !cal.contains("/Users/example") && !cal.contains("drawing.gif"),
            "{cal}"
        );
        assert!(cal.contains("The scheduler recorded a failure."), "{cal}");

        // Turned on: names and words, and still no one's id.
        let mut on = cfg.clone();
        on.phone_people = true;
        let doc = document(&on, &store, &data).unwrap();
        let said = doc["people"].to_string();
        assert!(said.contains("Commenter A"), "{said}");
        assert!(!said.contains("900071"), "no one's id");

        let mut text = String::new();
        flate2::read::GzDecoder::new(&packed(&doc).unwrap()[..])
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), doc);
    }

    /// A drawing whose moving copy is larger than `MOVING_EACH`: frames of
    /// noise, which do not compress.
    fn busy_drawing() -> Vec<u8> {
        let palette: Vec<u8> = (0..=255).flat_map(|n| [n, n, n]).collect();
        let mut noise = 1u32;
        let mut out = Vec::new();
        {
            let mut enc = gif::Encoder::new(&mut out, 64, 64, &palette).unwrap();
            for _ in 0..40 {
                let pixels: Vec<u8> = std::iter::repeat_with(|| {
                    noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (noise >> 24) as u8
                })
                .take(64 * 64)
                .collect();
                let frame = gif::Frame {
                    width: 64,
                    height: 64,
                    buffer: pixels.into(),
                    ..gif::Frame::default()
                };
                enc.write_frame(&frame).unwrap();
            }
        }
        out
    }

    #[test]
    fn art_moves_for_a_posted_design_while_there_is_room() {
        let dir = tempfile::tempdir().unwrap();
        let small_art = thumb::tests::drawing(64, 8);
        std::fs::write(dir.path().join("example-lantern.gif"), &small_art).unwrap();
        std::fs::write(dir.path().join("example-storm.gif"), busy_drawing()).unwrap();
        let cfg = Config {
            art: vec![dir.path().join("{slug}.gif").display().to_string()],
            ..Config::default()
        };
        let frames = |slug: &str, posted: bool, left: &mut usize| {
            let gif = drawing(&cfg, slug, Variant::Art, posted, left).unwrap();
            thumb::tests::frames(&gif).2.len()
        };
        let moving = thumb::small(&small_art, usize::MAX).unwrap().len();
        let busy = thumb::small(&busy_drawing(), usize::MAX).unwrap().len();
        assert!(busy > MOVING_EACH, "{busy}");

        // Room for one moving copy, and one byte short of a second.
        let mut left = 2 * moving - 1;
        assert_eq!(frames("example-lantern", false, &mut left), 1, "not posted");
        assert_eq!(left, 2 * moving - 1, "a still takes no room");
        assert_eq!(frames("example-lantern", true, &mut left), 2);
        assert_eq!(left, moving - 1);
        assert_eq!(frames("example-lantern", true, &mut left), 1, "no room");
        assert_eq!(left, moving - 1);

        // Too large on its own, whatever room there is.
        let mut left = usize::MAX;
        assert_eq!(frames("example-storm", true, &mut left), 1);
        assert_eq!(left, usize::MAX);
    }
}
