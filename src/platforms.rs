//! Reading one platform through its CLI: which profile it declares, its
//! accounts, its posts, the comments waiting for an answer and a thread.
//!
//! A CLI that declares `social/v1` in `info.profiles` is read through the
//! profile's documents and nothing else. One that does not is unavailable,
//! with one exception kept until its producer ships the profile: `pixoo
//! community` (Divoom) is read through its own `pixoo-community-*` shapes,
//! for reads only, so its history starts now. A document that does not
//! parse makes that platform unavailable; the others go on.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use pk_cli_social::{
    kind, schema, Account, Comment, ListWarning, Paged, Post, Unanswered, Waiting, PROFILE,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::PlatformCfg;
use crate::profile;
use crate::runner::{self, Outcome};

pub const INFO_TIMEOUT: Duration = Duration::from_secs(30);
pub const READ_TIMEOUT: Duration = Duration::from_secs(120);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(90);

/// A platform's posts, the accounts read beside them, and the warnings the
/// list carried.
pub type PostsRead = (Vec<Post>, Vec<Account>, Vec<String>);

/// How a platform's CLI is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// `social/v1`.
    Social,
    /// `pixoo community`'s own shapes, reads only.
    PixooCommunity,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Social => "social/v1",
            Mode::PixooCommunity => "pixoo-community",
        }
    }

    pub fn can_reply(self) -> bool {
        self == Mode::Social
    }
}

/// Why a platform could not be read, as the views show it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    /// `blocked` (the platform has blocked the app), `signin`, `missing`,
    /// `unavailable`, `busy`, `timeout`, `failed`, `profile` (the tool
    /// wants another `--profile`), `account` (the profile is not known to be
    /// the account stored), `never` (no snapshot is stored yet to tell whose
    /// account the profile is).
    pub state: &'static str,
    pub detail: String,
    /// The platform itself failed the call, or did not answer in time, as
    /// it does when it is asked too often. Not a call the tool refused, or
    /// one for something that is not there.
    #[serde(skip)]
    pub refusal: bool,
}

impl Problem {
    pub fn new(state: &'static str, detail: impl Into<String>) -> Self {
        Problem {
            state,
            detail: detail.into(),
            refusal: false,
        }
    }

    pub fn from_outcome(what: &str, o: &Outcome) -> Self {
        let state = match o {
            o if app_blocked(o) => "blocked",
            o if o.needs_signin() => "signin",
            Outcome::Missing(_) => "missing",
            Outcome::TimedOut(_) => "timeout",
            Outcome::BadOutput(_) => "unavailable",
            _ => "failed",
        };
        Problem {
            // Exit 5 is the tools' code for a failure at the platform.
            refusal: matches!(state, "failed" | "timeout")
                && matches!(o, Outcome::Failed { code: 5, .. } | Outcome::TimedOut(_)),
            ..Problem::new(state, format!("{what}: {}", o.describe()))
        }
    }
}

/// Whether the platform refused the call because it has blocked the app the
/// tool signs in through, which signing in again does not lift. Meta is the
/// one known to. The tool reports it as any other refusal, with no code of
/// its own, so Meta's two wordings are all there is to go by.
pub fn app_blocked(o: &Outcome) -> bool {
    const META: [&str; 2] = ["API access blocked", "Cannot call API for app"];
    matches!(o, Outcome::Failed { message, .. } if META.iter().any(|m| message.contains(m)))
}

/// A platform's CLI, found and asked what it is.
#[derive(Debug, Clone)]
pub struct Cli {
    pub cfg: PlatformCfg,
    pub path: PathBuf,
    pub version: Option<String>,
    pub mode: Mode,
}

impl Cli {
    /// Find the program and read its `info`, which takes no profile.
    pub fn probe(cfg: &PlatformCfg) -> Result<Cli, Problem> {
        let path = runner::resolve(&cfg.program)
            .ok_or_else(|| Problem::new("missing", format!("{} is not installed", cfg.program)))?;
        let info = match runner::run(&path, &["info".into(), "--json".into()], INFO_TIMEOUT) {
            Outcome::Ok(v) => v,
            o => return Err(Problem::from_outcome(&format!("{} info", cfg.program), &o)),
        };
        let version = info
            .get("version")
            .and_then(Value::as_str)
            .map(str::to_string);
        let declares = info
            .get("profiles")
            .and_then(Value::as_array)
            .is_some_and(|ps| ps.iter().any(|p| p.as_str() == Some(PROFILE)));
        let mode = if declares {
            Mode::Social
        } else if cfg.legacy.as_deref() == Some("pixoo-community") {
            Mode::PixooCommunity
        } else {
            return Err(Problem::new(
                "unavailable",
                format!(
                    "{} {} does not declare {PROFILE}",
                    cfg.program,
                    version.as_deref().unwrap_or("")
                ),
            ));
        };
        Ok(Cli {
            cfg: cfg.clone(),
            path,
            version,
            mode,
        })
    }

    fn call(
        &self,
        command: &[&str],
        flags: &[&str],
        positionals: &[&str],
        timeout: Duration,
    ) -> Outcome {
        runner::run(
            &self.path,
            &runner::argv(&self.cfg, command, flags, positionals),
            timeout,
        )
    }

    /// Why a call was not answered, and what to run when it was the profile.
    fn problem(&self, what: &str, o: &Outcome) -> Problem {
        if !o.refused_profile() {
            return Problem::from_outcome(what, o);
        }
        let cfg = &self.cfg;
        profile::refused(&cfg.name, &cfg.program, cfg.profile.as_ref(), what, o)
    }

    fn read<T: DeserializeOwned>(
        &self,
        command: &[&str],
        flags: &[&str],
        positionals: &[&str],
        want: &str,
    ) -> Result<T, Problem> {
        let what = format!("{} {}", self.cfg.program, command.join(" "));
        match self.call(command, flags, positionals, READ_TIMEOUT) {
            Outcome::Ok(v) => {
                parse(&v, want).map_err(|e| Problem::new("unavailable", format!("{what}: {e}")))
            }
            o => Err(self.problem(&what, &o)),
        }
    }

    /// The platform's accounts, and the warnings the list carried. A CLI
    /// that has no `accounts list` (exit 2) gives none, which is not an error.
    pub fn accounts(&self) -> Result<Vec<Account>, Problem> {
        Ok(self.accounts_if_listed()?.unwrap_or_default())
    }

    /// [`Cli::accounts`], with `None` for a CLI that has no `accounts list`.
    pub fn accounts_if_listed(&self) -> Result<Option<Vec<Account>>, Problem> {
        match self.mode {
            Mode::Social => {
                let what = format!("{} accounts list", self.cfg.program);
                match self.call(&["accounts", "list"], &[], &[], READ_TIMEOUT) {
                    Outcome::Ok(v) => {
                        let list: Paged<Account> = parse(&v, schema::ACCOUNT_LIST)
                            .map_err(|e| Problem::new("unavailable", format!("{what}: {e}")))?;
                        Ok(Some(
                            list.items
                                .into_iter()
                                .filter(|a| a.platform == self.cfg.name)
                                .collect(),
                        ))
                    }
                    o @ Outcome::Failed { code: 2, .. } if !o.refused_profile() => Ok(None),
                    o => Err(self.problem(&what, &o)),
                }
            }
            Mode::PixooCommunity => Ok(None),
        }
    }

    /// The newest `limit` posts with their counts (and, for Divoom read
    /// through its own shapes, the account it reports beside them).
    pub fn posts(&self, limit: u32) -> Result<PostsRead, Problem> {
        match self.mode {
            Mode::Social => {
                let (posts, warnings) = match self.most_posts() {
                    Some(most) if most < limit => self.posts_in_pages(limit, most)?,
                    _ => self.posts_at_once(limit)?,
                };
                Ok((posts, Vec::new(), warnings))
            }
            Mode::PixooCommunity => {
                let what = format!("{} community posts", self.cfg.program);
                match self.call(&["posts"], &[], &[], READ_TIMEOUT) {
                    Outcome::Ok(v) => pixoo_posts(&v, &self.cfg.name)
                        .map_err(|e| Problem::new("unavailable", format!("{what}: {e}"))),
                    o => Err(self.problem(&what, &o)),
                }
            }
        }
    }

    /// The most posts one `posts list` gives: meta refuses to be asked for
    /// more than 100. None for the tools that take any number.
    fn most_posts(&self) -> Option<u32> {
        std::path::Path::new(&self.cfg.program)
            .file_stem()
            .is_some_and(|n| n == "meta")
            .then_some(100)
    }

    /// The newest `limit` posts, from one list.
    fn posts_at_once(&self, limit: u32) -> Result<(Vec<Post>, Vec<String>), Problem> {
        let list = self.post_list(limit, None)?;
        let mut warnings: Vec<String> = list.warnings.iter().map(said).collect();
        if list.next_cursor.is_some() {
            warnings.push(only_the_newest(limit));
        }
        let ours = |p: &Post| p.platform == self.cfg.name;
        Ok((list.items.into_iter().filter(ours).collect(), warnings))
    }

    /// The newest `limit` posts, from lists of at most `most`: after the
    /// first, each is of the posts up to the day the last one ended on. The
    /// posts of that day come twice, and are kept once. No post is passed
    /// over: meta's `--until` is a UTC day, and takes in the whole of it.
    fn posts_in_pages(&self, limit: u32, most: u32) -> Result<(Vec<Post>, Vec<String>), Problem> {
        let mut posts: Vec<Post> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut kept: HashSet<String> = HashSet::new();
        let mut until: Option<String> = None;
        loop {
            let list = self.post_list(most, until.as_deref())?;
            // That there are more is for the next page to answer.
            let (cut, others): (Vec<_>, Vec<_>) =
                list.warnings.iter().partition(|w| w.code == "more-posts");
            for w in others.into_iter().map(said) {
                if !warnings.contains(&w) {
                    warnings.push(w);
                }
            }
            let more = !cut.is_empty() || list.items.len() >= most as usize;
            let times = list.items.iter().filter_map(|p| p.published_at.as_deref());
            let oldest = times
                .filter_map(|at| at.parse::<jiff::Timestamp>().ok())
                .min()
                .map(|at| at.to_zoned(jiff::tz::TimeZone::UTC).date().to_string());
            for p in list.items {
                if p.platform == self.cfg.name && kept.insert(p.id.clone()) {
                    posts.push(p);
                }
            }

            let room = (limit as usize).checked_sub(posts.len());
            if room.is_none() || (room == Some(0) && more) {
                posts.truncate(limit as usize);
                warnings.push(only_the_newest(limit));
                break;
            }
            if !more {
                break;
            }
            let Some(day) = oldest else {
                warnings.push(format!(
                    "no time on the posts to read past: only the newest {} are read",
                    posts.len()
                ));
                break;
            };
            if until.as_ref() == Some(&day) {
                // The same day again. If the tool does not say there are
                // more, that was all of them.
                if !cut.is_empty() {
                    warnings.push(format!(
                        "more than {most} posts in one day: some older ones are not read"
                    ));
                }
                break;
            }
            until = Some(day);
        }
        Ok((posts, warnings))
    }

    fn post_list(&self, limit: u32, until: Option<&str>) -> Result<Paged<Post>, Problem> {
        let limit = limit.to_string();
        let mut flags = vec!["--limit", limit.as_str()];
        if let Some(day) = until {
            flags.extend(["--until", day]);
        }
        self.read(&["posts", "list"], &flags, &[], schema::POST_LIST)
    }

    /// The comments waiting for an answer, read fresh.
    pub fn unanswered(&self) -> Result<Unanswered, Problem> {
        match self.mode {
            Mode::Social => self.read(
                &["comments", "unanswered"],
                &[],
                &[],
                schema::COMMENT_UNANSWERED,
            ),
            Mode::PixooCommunity => {
                let what = format!("{} community unanswered", self.cfg.program);
                match self.call(&["unanswered"], &[], &[], READ_TIMEOUT) {
                    Outcome::Ok(v) => pixoo_unanswered(&v, &self.cfg.name)
                        .map_err(|e| Problem::new("unavailable", format!("{what}: {e}"))),
                    o => Err(self.problem(&what, &o)),
                }
            }
        }
    }

    /// One post's comments, each thread with its replies (social/v1 only).
    pub fn thread(&self, post_id: &str) -> Result<Vec<Comment>, Problem> {
        Ok(self.comments(post_id)?.items)
    }

    /// The same, saying whether the tool read all of them.
    pub fn comments(&self, post_id: &str) -> Result<Comments, Problem> {
        if !self.mode.can_reply() {
            return Err(Problem::new(
                "unavailable",
                format!("{} predates {PROFILE}", self.cfg.program),
            ));
        }
        let list: Paged<Comment> =
            self.read(&["comments", "list"], &[], &[post_id], schema::COMMENT_LIST)?;
        Ok(Comments {
            more: list.next_cursor.is_some() || !list.warnings.is_empty(),
            items: list.items,
        })
    }

    /// Whether the tool can list followers. social/v1 has no such document;
    /// `pixoo community` has its own.
    pub fn lists_follows(cfg: &PlatformCfg) -> bool {
        let pixoo = std::path::Path::new(&cfg.program)
            .file_stem()
            .is_some_and(|n| n == "pixoo");
        cfg.legacy.as_deref() == Some("pixoo-community") || (pixoo && cfg.prefix == ["community"])
    }

    /// The followers, or those followed, and whether the list is cut short.
    pub fn follows(&self, which: Follow) -> Result<(Vec<FollowRow>, bool), Problem> {
        let command = match which {
            Follow::Followers => "followers",
            Follow::Following => "following",
        };
        let what = format!("{} community {command}", self.cfg.program);
        match self.call(&[command], &[], &[], READ_TIMEOUT) {
            Outcome::Ok(v) => pixoo_follows(&v, which)
                .map_err(|e| Problem::new("unavailable", format!("{what}: {e}"))),
            o => Err(self.problem(&what, &o)),
        }
    }

    /// One of `pixoo community`'s own documents (`rewards`, `contest`), read
    /// fresh and checked for its schema. Only a tool that lists follows has them.
    pub fn pixoo_doc(&self, command: &str, flags: &[&str], want: &str) -> Result<Value, Problem> {
        let what = format!("{} community {command}", self.cfg.program);
        match self.call(&[command], flags, &[], READ_TIMEOUT) {
            Outcome::Ok(v) if v.get("schema").and_then(Value::as_str) == Some(want) => Ok(v),
            Outcome::Ok(v) => Err(Problem::new(
                "unavailable",
                format!(
                    "{what}: schema {}, expected {want}",
                    v.get("schema").unwrap_or(&Value::Null)
                ),
            )),
            o => Err(self.problem(&what, &o)),
        }
    }

    /// `comments reply`, as a dry run or for real.
    pub fn reply(
        &self,
        post_id: &str,
        comment_id: &str,
        text: &str,
        like: bool,
        dry_run: bool,
    ) -> Outcome {
        let mut flags = vec![if dry_run { "--dry-run" } else { "--force" }];
        if like {
            flags.push("--like");
        }
        let timeout = if dry_run { READ_TIMEOUT } else { WRITE_TIMEOUT };
        self.call(
            &["comments", "reply"],
            &flags,
            &[post_id, comment_id, text],
            timeout,
        )
    }
}

fn said(w: &ListWarning) -> String {
    format!("{}: {}", w.code, w.message)
}

fn only_the_newest(limit: u32) -> String {
    format!("more than {limit} posts: only the newest {limit} are read")
}

/// One post's comments, as many as the tool read.
#[derive(Debug, Clone)]
pub struct Comments {
    pub items: Vec<Comment>,
    /// The post has more than these, or the tool warns that it may.
    pub more: bool,
}

/// Which list of people.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    Followers,
    Following,
}

/// One account in a list of followers, or of those followed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FollowRow {
    pub id: String,
    pub name: String,
    /// The follow goes the other way too; null when the platform does not say.
    #[serde(default)]
    pub mutual: Option<bool>,
}

/// `pixoo-community-followers/v1` or `pixoo-community-following/v1`: the
/// people, and whether the list is cut short. Someone without an account id
/// cannot be told from anyone else, so a list with one in it is not whole.
pub fn pixoo_follows(v: &Value, which: Follow) -> Result<(Vec<FollowRow>, bool), String> {
    let (want, list, back) = match which {
        Follow::Followers => ("pixoo-community-followers/v1", "followers", "followed_back"),
        Follow::Following => ("pixoo-community-following/v1", "following", "follows_you"),
    };
    if v.get("schema").and_then(Value::as_str) != Some(want) {
        return Err(format!("expected {want}"));
    }
    let items = v
        .get(list)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("no {list} array"))?;
    let rows: Vec<FollowRow> = items
        .iter()
        .filter_map(|p| {
            Some(FollowRow {
                id: id_string(&p["user_id"])?,
                name: p["name"].as_str().unwrap_or_default().to_string(),
                mutual: p[back].as_bool(),
            })
        })
        .collect();
    if rows.is_empty() && !items.is_empty() {
        return Err(format!("no one in {list} has a user_id"));
    }
    let cut = rows.len() < items.len() || v["truncated"].as_bool() == Some(true);
    Ok((rows, cut))
}

/// A document of the expected schema, read into its type.
pub fn parse<T: DeserializeOwned>(v: &Value, want: &str) -> Result<T, String> {
    pk_cli_social::read(v, want).map_err(|e| e.to_string())
}

fn id_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn count(v: &Value) -> Option<u64> {
    v.as_u64()
}

/// `pixoo-community-posts/v1` as profile posts, and the account counts it
/// reports beside them (under an empty account id: the document has none).
pub fn pixoo_posts(v: &Value, platform: &str) -> Result<PostsRead, String> {
    if v.get("schema").and_then(Value::as_str) != Some("pixoo-community-posts/v1") {
        return Err("expected pixoo-community-posts/v1".into());
    }
    let items = v
        .get("posts")
        .and_then(Value::as_array)
        .ok_or("no posts array")?;
    let mut posts = Vec::with_capacity(items.len());
    for p in items {
        let id = id_string(&p["gallery_id"]).ok_or("a post without gallery_id")?;
        let mut post = Post::new(platform, id);
        post.title = p["title"].as_str().map(str::to_string);
        post.published_at = p["posted"].as_str().map(str::to_string);
        post.kind = Some(kind::ANIMATION.into());
        post.visibility = p["private"]
            .as_bool()
            .map(|private| if private { "private" } else { "public" }.into());
        post.counts.views = count(&p["views"]);
        post.counts.likes = count(&p["likes"]);
        post.counts.comments = count(&p["comments"]);
        posts.push(post);
    }
    let mut account = Account::new(platform, "", "Divoom account");
    account.followers = count(&v["follower_count"]);
    account.following = count(&v["following_count"]);
    account.posts = Some(posts.len() as u64);
    let mut warnings = vec![format!(
        "read through pixoo's own shapes: pixoo predates {PROFILE}"
    )];
    if v["truncated"].as_bool() == Some(true) {
        warnings.push("pixoo cut the post list short".into());
    }
    Ok((posts, vec![account], warnings))
}

/// `pixoo-community-unanswered/v1` as `comment-unanswered/v1`.
pub fn pixoo_unanswered(v: &Value, platform: &str) -> Result<Unanswered, String> {
    if v.get("schema").and_then(Value::as_str) != Some("pixoo-community-unanswered/v1") {
        return Err("expected pixoo-community-unanswered/v1".into());
    }
    let rows = v
        .get("unanswered")
        .and_then(Value::as_array)
        .ok_or("no unanswered array")?;
    let mut out = Unanswered {
        posts_checked: v["posts_checked"].as_u64().unwrap_or(0),
        ..Default::default()
    };
    for r in rows {
        out.unanswered.push(Waiting {
            platform: platform.to_string(),
            post_id: id_string(&r["gallery_id"]).ok_or("a row without gallery_id")?,
            post_url: None,
            post: r["post"].as_str().map(str::to_string),
            comment_id: id_string(&r["comment_id"]).ok_or("a row without comment_id")?,
            author: r["name"].as_str().unwrap_or("").to_string(),
            author_id: id_string(&r["user_id"]),
            text: r["text"].as_str().unwrap_or("").to_string(),
            created_at: r["date"].as_str().map(str::to_string),
            replies_cut: r["replies_cut"].as_bool().unwrap_or(false),
        });
    }
    out.truncated = v["truncated"].as_bool().unwrap_or(false);
    out.cut_posts = v["cut_posts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(id_string)
        .collect();
    out.failed_posts = v["failed_posts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| pk_cli_social::FailedPost {
            post_id: id_string(&f["gallery_id"]).unwrap_or_default(),
            error: f["error"].as_str().unwrap_or("").to_string(),
        })
        .collect();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let p = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn only_a_failure_at_the_platform_or_no_answer_is_a_refusal() {
        let failed = |code| Outcome::Failed {
            code,
            message: "said".into(),
            remedy: None,
        };
        for (o, refusal) in [
            (failed(5), true),
            (Outcome::TimedOut(READ_TIMEOUT), true),
            (failed(1), false),
            (failed(2), false),
            (failed(3), false),
            (failed(4), false),
            (Outcome::BadOutput("said".into()), false),
            (Outcome::Missing("pixoo".into()), false),
        ] {
            let p = Problem::from_outcome("pixoo", &o);
            assert_eq!(p.refusal, refusal, "{}", p.detail);
        }
    }

    #[test]
    fn pixoo_posts_read_as_profile_posts() {
        let (posts, accounts, warnings) =
            pixoo_posts(&fixture("pixoo-community-posts.json"), "divoom").unwrap();
        assert_eq!(posts.len(), 3);
        assert_eq!(posts[0].id, "900003");
        assert_eq!(posts[0].visibility.as_deref(), Some("private"));
        assert_eq!(posts[1].counts.views, Some(120));
        assert_eq!(
            posts[1].counts.shares, None,
            "Divoom reports no shares: null, not 0"
        );
        assert_eq!(accounts[0].followers, Some(7));
        assert_eq!(accounts[0].id, "");
        assert!(warnings[0].contains("predates"));
    }

    #[test]
    fn someone_without_an_id_makes_a_list_not_whole() {
        let (rows, cut) = pixoo_follows(
            &fixture("pixoo-community-followers-odd.json"),
            Follow::Followers,
        )
        .unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!((ids, cut), (vec!["900071", "900073"], true));
        assert_eq!(rows[1].mutual, None, "not said, so not known");
    }

    #[test]
    fn a_list_that_is_not_one_is_refused() {
        let good = fixture("people/followers.json");
        assert!(pixoo_follows(&good, Follow::Followers).is_ok());
        let wrong = pixoo_follows(&good, Follow::Following).unwrap_err();
        assert!(wrong.contains("pixoo-community-following/v1"), "{wrong}");

        let mut none = good.clone();
        none.as_object_mut().unwrap().remove("followers");
        assert_eq!(
            pixoo_follows(&none, Follow::Followers).unwrap_err(),
            "no followers array"
        );

        let mut no_ids = good;
        for p in no_ids["followers"].as_array_mut().unwrap() {
            p.as_object_mut().unwrap().remove("user_id");
        }
        assert!(pixoo_follows(&no_ids, Follow::Followers).is_err());
    }

    #[test]
    fn pixoo_unanswered_reads_as_the_profile_shape() {
        let u = pixoo_unanswered(&fixture("pixoo-community-unanswered.json"), "divoom").unwrap();
        assert_eq!(u.unanswered.len(), 1);
        let w = &u.unanswered[0];
        assert_eq!(
            (w.post_id.as_str(), w.comment_id.as_str(), w.author.as_str()),
            ("900002", "900021", "Commenter A")
        );
        assert_eq!(u.failed_posts[0].post_id, "900001");
    }

    #[test]
    fn a_document_of_another_schema_is_refused() {
        let v = serde_json::json!({"schema": "post/v1", "items": []});
        assert!(parse::<Paged<Post>>(&v, schema::POST_LIST)
            .unwrap_err()
            .contains("expected post-list/v1"));
        let bad = serde_json::json!({"schema": "post-list/v1", "items": [{"id": 1}]});
        assert!(parse::<Paged<Post>>(&bad, schema::POST_LIST).is_err());
    }

    /// The platform `name` as the portal is set up to read it, through a
    /// stand-in for its tool that has `posts` of them, `a_day` a day.
    fn stand_in(dir: &std::path::Path, name: &str, posts: usize, a_day: usize) -> Cli {
        let mut cfg = crate::config::Config::default_platforms()
            .into_iter()
            .find(|p| p.name == name)
            .unwrap();
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fake-meta/cli.sh"
        );
        let tool = dir.join(&cfg.program);
        // Linked, not copied: Linux runs no file another thread's fork may
        // still hold open for writing.
        std::os::unix::fs::symlink(script, &tool).unwrap();
        let newest: jiff::Timestamp = "2026-12-10T23:00:00Z".parse().unwrap();
        let lines: String = (0..posts)
            .map(|n| {
                let back = (n / a_day * 24 * 60 + n % a_day) as i64;
                let at = newest - jiff::SignedDuration::from_mins(back);
                format!("{} {at}\n", 900_000 + n)
            })
            .collect();
        std::fs::write(dir.join("posts"), lines).unwrap();
        cfg.program = tool.display().to_string();
        Cli::probe(&cfg).unwrap()
    }

    /// What the stand-in was asked for: each call of `posts list`.
    fn asked(dir: &std::path::Path) -> Vec<String> {
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
        let lists = calls.lines().filter(|c| c.starts_with("posts list"));
        lists.map(str::to_string).collect()
    }

    #[test]
    fn meta_is_never_asked_for_more_posts_than_it_gives() {
        let default = crate::config::Config::default().post_limit();
        for name in ["instagram", "facebook", "threads"] {
            for (limit, has, calls) in [
                (default, 1, 1),
                (default, 100, 2),
                (default, 130, 2),
                (default, 230, 3),
                (1000, 230, 3),
                (100, 230, 1),
                (40, 230, 1),
            ] {
                let d = tempfile::tempdir().unwrap();
                let cli = stand_in(d.path(), name, has, 3);
                let (posts, _, warnings) = cli.posts(limit).unwrap();
                let case = format!("{name}: {limit} of {has}");

                let want = has.min(limit as usize);
                let ids: Vec<&str> = posts.iter().map(|p| p.id.as_str()).collect();
                let newest: Vec<String> = (0..want).map(|n| (900_000 + n).to_string()).collect();
                assert_eq!(ids, newest, "{case}");
                assert_eq!(warnings.is_empty(), has == want, "{case}: {warnings:?}");

                let asked = asked(d.path());
                assert_eq!(asked.len(), calls, "{case}: {asked:?}");
                let most = limit.min(100);
                let first = format!("posts list --json --platform {name} --limit {most}");
                assert_eq!(asked[0], first, "{case}");
                for next in &asked[1..] {
                    assert!(
                        next.starts_with(&format!("{first} --until 2026-")),
                        "{next}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_day_of_more_posts_than_one_answer_holds_says_so() {
        let d = tempfile::tempdir().unwrap();
        let cli = stand_in(d.path(), "threads", 150, 150);
        let (posts, _, warnings) = cli.posts(200).unwrap();
        assert_eq!(posts.len(), 100);
        assert_eq!(asked(d.path()).len(), 2, "and it does not go round");
        assert_eq!(
            warnings,
            ["more than 100 posts in one day: some older ones are not read"]
        );
    }

    #[test]
    fn a_full_day_that_is_all_there_is_is_not_cut() {
        let d = tempfile::tempdir().unwrap();
        let cli = stand_in(d.path(), "threads", 100, 100);
        let (posts, _, warnings) = cli.posts(200).unwrap();
        assert_eq!((posts.len(), asked(d.path()).len()), (100, 2));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn posts_with_no_time_cannot_be_read_past() {
        let d = tempfile::tempdir().unwrap();
        let cli = stand_in(d.path(), "instagram", 0, 1);
        let lines: String = (0..130).map(|n| format!("{}\n", 900_000 + n)).collect();
        std::fs::write(d.path().join("posts"), lines).unwrap();
        let (posts, _, warnings) = cli.posts(200).unwrap();
        assert_eq!((posts.len(), asked(d.path()).len()), (100, 1));
        assert_eq!(
            warnings,
            ["no time on the posts to read past: only the newest 100 are read"]
        );
    }

    #[test]
    fn a_page_that_fails_leaves_no_part_of_the_list() {
        let d = tempfile::tempdir().unwrap();
        let cli = stand_in(d.path(), "facebook", 230, 3);
        std::fs::write(d.path().join("fail-past-the-first"), "").unwrap();
        let problem = cli.posts(200).unwrap_err();
        assert_eq!(problem.state, "failed");
        assert!(problem.detail.contains("504"), "{}", problem.detail);
        assert_eq!(asked(d.path()).len(), 2, "and it is not tried again");
    }

    #[test]
    fn a_tool_that_takes_any_number_is_asked_once() {
        let d = tempfile::tempdir().unwrap();
        let cli = stand_in(d.path(), "youtube", 230, 3);
        let (posts, _, warnings) = cli.posts(200).unwrap();
        assert_eq!(posts.len(), 200);
        assert_eq!(asked(d.path()), ["posts list --json --limit 200"]);
        assert_eq!(warnings, ["more-posts: more posts than --limit 200"]);
    }
}
