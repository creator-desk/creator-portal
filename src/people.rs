//! Who comments, who follows, and each post's comment thread.
//!
//! A post's thread is read fresh with its platform tool's `comments list`,
//! when a person opens the post or asks; followers come from the one tool
//! that lists them (`pixoo community followers` and `following`), when
//! asked. With `phone_people` the hourly snapshot reads both too
//! (`snapshot_read`), and `phone` shapes them for the phone copy. What was read is kept, one file per platform in the data
//! directory, so the people on a platform can be joined across its posts
//! without calling a tool. Every list carries the time it was read, and one
//! a tool cannot give is absent with the reason, never empty.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use pk_cli_core::CliError;
use pk_cli_social::{mark_answered, Comment};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::extra::Pace;
use crate::inbox::LOCK_WAIT;
use crate::kept::{self, Fault};
use crate::platforms::{Cli, Follow, FollowRow, Problem};
use crate::profile::{self, Watch};
use crate::runner::{self, FileLock, PlatformLock};
use crate::store;
use crate::views::PostRow;
use crate::watcher;

const SCHEMA: &str = "creator-portal-people/v1";
/// One refresh of a platform's people at a time; the underscore keeps the
/// name apart from any platform's lock.
const REFRESH_LOCK: &str = "_people-";
/// A refresh stops after this many posts in a row could not be read.
const FAILURES_IN_A_ROW: usize = 3;
/// How much older than the comments read beside it a count of 0 may be and
/// still stand for "no comments": the hourly count, missed once or twice.
const COUNT_STANDS: jiff::SignedDuration = jiff::SignedDuration::from_hours(3);
/// What names a copy that could not be used and was set aside.
const SET_ASIDE: &str = "set-aside-";

/// One post's comments, as the platform's tool last gave them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    pub read_at: String,
    /// The tool read only some of the post's comments.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    pub comments: Vec<Comment>,
    /// The post's count of comments when the snapshot read this thread, so
    /// the next one reads it again only when that count changed. None for a
    /// thread read when a person asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
}

/// A thread the snapshot could not read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Failed {
    /// The post's count of comments then.
    count: Option<u64>,
    /// Snapshots in a row that failed at that count.
    times: u32,
    /// When the last of them was.
    at: String,
}

/// A list of followers, or of those followed, as last read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct FollowList {
    read_at: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    truncated: bool,
    people: Vec<FollowRow>,
}

/// What is kept for one platform.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    schema: String,
    platform: String,
    #[serde(default)]
    threads: BTreeMap<String, Thread>,
    /// The posts whose thread the snapshot last failed to read.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    failed: BTreeMap<String, Failed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    followers: Option<FollowList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    following: Option<FollowList>,
}

fn kept_path(data: &Path, platform: &str) -> PathBuf {
    data.join("people")
        .join(format!("{}.json", runner::safe_name(platform)))
}

fn load(data: &Path, platform: &str) -> Result<Kept, Fault> {
    const AGAIN: &str = "nothing was written over it: read every post's comments, or the followers, again (a People button, or `people refresh`) to begin a new copy and set this one aside";
    let path = kept_path(data, platform);
    match kept::read(&path, "/schema", SCHEMA, AGAIN)? {
        Some(v) => {
            serde_json::from_value(v).map_err(|e| Fault::Unusable(kept::unusable(&path, e, AGAIN)))
        }
        None => Ok(Kept::default()),
    }
}

/// What becomes of a copy this version cannot use (a newer portal's, or a
/// damaged one) when there is something to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unusable {
    /// It stays, and the change is refused before any tool is called.
    Stays,
    /// It is put under another name when the new one is saved.
    SetAside,
}

/// A platform's copy being changed, under the platform's lock from `begin`
/// to `save`, so no other call's reading is lost.
struct Draft {
    kept: Kept,
    /// The file there now must be set aside first.
    replaces: bool,
}

fn begin(data: &Path, platform: &str, unusable: Unusable) -> Result<Draft, Problem> {
    let (kept, replaces) = match load(data, platform) {
        Ok(k) => (k, false),
        Err(Fault::Unusable(_)) if unusable == Unusable::SetAside => (Kept::default(), true),
        Err(e) => return Err(Problem::new("local", e.to_string())),
    };
    Ok(Draft { kept, replaces })
}

/// Save the changed copy. Says where the one it replaces was put, if any.
fn save(data: &Path, platform: &str, draft: Draft) -> Result<Option<String>, Problem> {
    let path = kept_path(data, platform);
    let mut k = draft.kept;
    k.schema = SCHEMA.into();
    k.platform = platform.into();
    let write = || -> Result<Option<String>, CliError> {
        if let Some(dir) = path.parent() {
            crate::paths::ensure_private_dir(dir)?;
        }
        let v = serde_json::to_value(&k).map_err(|e| CliError::Other(e.to_string()))?;
        if !draft.replaces {
            return kept::write(&path, &v).map(|()| None);
        }
        let stamp = store::now().replace([':', '-'], "");
        let name = runner::safe_name(platform);
        let aside = path.with_file_name(format!("{name}.{SET_ASIDE}{stamp}.json"));
        std::fs::rename(&path, &aside)
            .map_err(|e| CliError::Other(format!("{}: {e}", path.display())))?;
        kept::write(&path, &v).inspect_err(|_| {
            let _ = std::fs::rename(&aside, &path);
        })?;
        Ok(Some(aside.display().to_string()))
    };
    write().map_err(|e| Problem::new("local", e.to_string()))
}

/// Drop what is kept of posts the store no longer has.
fn prune(data: &Path, platform: &str, posts: &[&PostRow]) -> Result<(), Problem> {
    let Ok(mut draft) = begin(data, platform, Unusable::Stays) else {
        return Ok(()); // nothing to prune in a copy that cannot be read
    };
    let before = draft.kept.threads.len();
    draft.kept.drop_gone(posts);
    if draft.kept.threads.len() < before {
        save(data, platform, draft)?;
    }
    Ok(())
}

impl Kept {
    /// Drop the threads of posts that are not in the store.
    fn drop_gone(&mut self, posts: &[&PostRow]) {
        let ids: BTreeSet<&str> = posts.iter().map(|p| p.id.as_str()).collect();
        self.threads.retain(|id, _| ids.contains(id.as_str()));
        self.failed.retain(|id, _| ids.contains(id.as_str()));
    }
}

/// The files kept for a platform: its copy, and any set aside.
pub fn kept_files(data: &Path, platform: &str) -> Vec<PathBuf> {
    let path = kept_path(data, platform);
    let aside = format!("{}.{SET_ASIDE}", runner::safe_name(platform));
    let is_aside = |p: &PathBuf| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(&aside))
    };
    let mut files: Vec<PathBuf> = path
        .parent()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.path())
        .filter(|p| *p == path || is_aside(p))
        .collect();
    files.sort();
    files
}

/// What `forget` deletes: the kept people and threads, any copy set aside,
/// and the message threads the snapshot kept for the phone.
pub fn forgettable(data: &Path, platform: &str) -> Vec<PathBuf> {
    let mut files = kept_files(data, platform);
    files.extend(crate::messages::kept_file(data, platform));
    files
}

/// Delete everything kept for a platform: other people's names and words.
/// Nothing on the platform changes.
pub fn forget(data: &Path, platform: &str) -> Result<Vec<PathBuf>, CliError> {
    const WAIT: Duration = Duration::from_secs(1);
    let busy = || {
        CliError::Other(format!(
            "{platform}'s comments or followers are being read; ask again when that is done"
        ))
    };
    let name = format!("{REFRESH_LOCK}{platform}");
    let _one = FileLock::acquire(data, &name, WAIT)?.ok_or_else(busy)?;
    let _lock = PlatformLock::acquire(data, platform, WAIT)?.ok_or_else(busy)?;
    let files = forgettable(data, platform);
    for f in &files {
        std::fs::remove_file(f).map_err(|e| CliError::Other(format!("{}: {e}", f.display())))?;
    }
    Ok(files)
}

fn lock(data: &Path, platform: &str, wait: Duration) -> Result<PlatformLock, Problem> {
    match PlatformLock::acquire(data, platform, wait) {
        Ok(Some(l)) => Ok(l),
        Ok(None) => Err(Problem::new(
            "busy",
            "another of the portal's calls on this platform is running; try again",
        )),
        Err(e) => Err(Problem::new("failed", e.to_string())),
    }
}

fn open(cfg: &Config, platform: &str) -> Result<Cli, Problem> {
    let p = cfg
        .platform(platform)
        .map_err(|e| Problem::new("invalid", e.to_string()))?;
    Cli::probe(&p)
}

// ---- one post's thread -------------------------------------------------------------

/// The thread as last read, without calling a tool.
pub fn kept_thread(data: &Path, platform: &str, post_id: &str) -> Result<Option<Thread>, String> {
    Ok(load(data, platform)?.threads.remove(post_id))
}

/// Read one post's thread now, and keep it.
pub fn read_thread(
    cfg: &Config,
    data: &Path,
    platform: &str,
    post_id: &str,
) -> Result<Thread, Problem> {
    let _lock = lock(data, platform, LOCK_WAIT)?;
    let cli = open(cfg, platform)?;
    profile::check(&cli, data)?;
    let (thread, _) = fetch(&cli, data, platform, post_id, Unusable::Stays, None)?;
    Ok(thread)
}

/// The thread, and where the copy it replaced was set aside, if it was.
fn fetch(
    cli: &Cli,
    data: &Path,
    platform: &str,
    post_id: &str,
    unusable: Unusable,
    count: Option<u64>,
) -> Result<(Thread, Option<String>), Problem> {
    let mut draft = begin(data, platform, unusable)?;
    let got = cli.comments(post_id)?;
    let mut t = Thread {
        read_at: store::now(),
        more: got.more,
        comments: got.items,
        count,
    };
    t.comments.iter_mut().for_each(mark_answered);
    draft.kept.threads.insert(post_id.to_string(), t.clone());
    draft.kept.failed.remove(post_id);
    let aside = save(data, platform, draft)?;
    Ok((t, aside))
}

// ---- the people on every platform -----------------------------------------------------

#[derive(Debug, Serialize)]
pub struct People {
    pub platforms: Vec<PlatformPeople>,
    /// The watcher's follow-backs, newest first, and the platform they are on.
    pub follow_backs: Vec<watcher::Event>,
    pub watcher: bool,
    pub watcher_platform: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct PlatformPeople {
    pub platform: String,
    /// Absent until read; see `no_lists` for a tool that cannot list them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub followers: Option<ListRead>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub following: Option<ListRead>,
    /// Why this platform's followers cannot be listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_lists: Option<String>,
    pub comments: CommentsRead,
    /// Everyone in the lists and the threads, one row each: the newest
    /// commenter first, then everyone else by name.
    pub people: Vec<Person>,
}

#[derive(Debug, Serialize)]
pub struct ListRead {
    pub read_at: String,
    pub count: usize,
    /// The list is cut short: someone missing from it may still be on it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// What the commenters were counted from.
#[derive(Debug, Default, Serialize)]
pub struct CommentsRead {
    /// Posts whose thread was read.
    pub posts: usize,
    /// Posts with comments (or whose platform reports no count) not read yet.
    pub unread: usize,
    /// Posts not read because their last count of comments was 0.
    pub none: usize,
    /// The oldest of those counts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub none_as_of: Option<String>,
    /// The oldest of those readings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oldest: Option<String>,
    /// Posts whose thread the platform or its tool cut short.
    pub cut: usize,
    /// Comments by other people in those threads.
    pub comments: usize,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Person {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Someone else's words, shown as text.
    pub name: String,
    /// Null when the lists read cannot tell.
    pub follows_you: Option<bool>,
    pub you_follow: Option<bool>,
    /// Comments in the threads read; null when none of theirs was found and
    /// not every thread was read whole, so there may be one.
    pub comments: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_comment_at: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub posts: Vec<CommentedPost>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct CommentedPost {
    pub post_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub comments: usize,
}

#[derive(Default)]
struct Row {
    id: Option<String>,
    name: String,
    follows_you: Option<bool>,
    you_follow: Option<bool>,
    comments: usize,
    last: Option<(Option<jiff::Timestamp>, String)>,
    posts: BTreeMap<String, usize>,
}

/// Everyone on one platform, joined by account id, or by name for a comment
/// that carries no id.
fn join(k: &Kept, posts: &[&PostRow], all_read: bool) -> Vec<Person> {
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    let mut listed = |list: &Option<FollowList>, which: Follow| {
        for p in list.iter().flat_map(|l| &l.people) {
            let r = rows.entry(format!("id:{}", p.id)).or_default();
            r.id = Some(p.id.clone());
            r.name = p.name.clone();
            let (mine, theirs) = match which {
                Follow::Followers => (&mut r.follows_you, &mut r.you_follow),
                Follow::Following => (&mut r.you_follow, &mut r.follows_you),
            };
            *mine = Some(true);
            if theirs.is_none() {
                *theirs = p.mutual;
            }
        }
    };
    // Followers first: being in that list outranks the other list's null.
    listed(&k.followers, Follow::Followers);
    listed(&k.following, Follow::Following);

    for (post_id, t) in &k.threads {
        for c in t
            .comments
            .iter()
            .flat_map(|c| std::iter::once(c).chain(&c.replies))
        {
            if c.yours {
                continue;
            }
            let key = match &c.author_id {
                Some(id) => format!("id:{id}"),
                None => format!("name:{}", c.author),
            };
            let r = rows.entry(key).or_default();
            r.id = c.author_id.clone();
            r.comments += 1;
            *r.posts.entry(post_id.clone()).or_default() += 1;
            let at = c
                .created_at
                .as_ref()
                .map(|s| (s.parse::<jiff::Timestamp>().ok(), s.clone()));
            let newest = at > r.last;
            if r.name.is_empty() || (newest && r.follows_you.is_none() && r.you_follow.is_none()) {
                r.name = c.author.clone();
            }
            if newest {
                r.last = at;
            }
        }
    }

    // A whole list that does not hold someone says they are not on it.
    let whole = |l: &Option<FollowList>| l.as_ref().is_some_and(|l| !l.truncated);
    let titles: BTreeMap<&str, Option<&String>> = posts
        .iter()
        .map(|p| (p.id.as_str(), p.title.as_ref()))
        .collect();
    let mut rows: Vec<Row> = rows.into_values().collect();
    rows.sort_by(|a, b| {
        b.last
            .cmp(&a.last)
            .then(b.comments.cmp(&a.comments))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    rows.into_iter()
        .map(|r| {
            let known = r.id.is_some();
            let mut on: Vec<(String, usize)> = r.posts.into_iter().collect();
            on.sort_by_key(|x| std::cmp::Reverse(x.1));
            Person {
                follows_you: r
                    .follows_you
                    .or((known && whole(&k.followers)).then_some(false)),
                you_follow: r
                    .you_follow
                    .or((known && whole(&k.following)).then_some(false)),
                id: r.id,
                name: r.name,
                comments: (r.comments > 0 || all_read).then_some(r.comments),
                last_comment_at: r.last.map(|(_, s)| s),
                posts: on
                    .into_iter()
                    .map(|(post_id, comments)| CommentedPost {
                        title: titles.get(post_id.as_str()).copied().flatten().cloned(),
                        post_id,
                        comments,
                    })
                    .collect(),
            }
        })
        .collect()
}

fn on_platform<'a>(posts: &'a [PostRow], platform: &str) -> Vec<&'a PostRow> {
    posts.iter().filter(|p| p.platform == platform).collect()
}

/// A post whose thread is worth reading: one with comments, or whose
/// platform does not say.
fn has_comments(p: &PostRow) -> bool {
    p.counts.comments != Some(0)
}

/// What `k` holds of the comments on `posts`. Its threads are all theirs.
fn comments_read(k: &Kept, posts: &[&PostRow]) -> CommentsRead {
    let (unread, none): (Vec<&PostRow>, Vec<&PostRow>) = posts
        .iter()
        .filter(|p| !k.threads.contains_key(&p.id))
        .partition(|p| has_comments(p));
    CommentsRead {
        posts: k.threads.len(),
        unread: unread.len(),
        none: none.len(),
        none_as_of: none
            .iter()
            .filter_map(|p| p.as_of.clone())
            .min_by_key(|s| s.parse::<jiff::Timestamp>().ok()),
        oldest: k.threads.values().map(|t| t.read_at.clone()).min(),
        cut: k
            .threads
            .values()
            .filter(|t| t.more || t.comments.iter().any(|c| c.replies_cut))
            .count(),
        comments: k
            .threads
            .values()
            .flat_map(|t| &t.comments)
            .flat_map(|c| std::iter::once(c).chain(&c.replies))
            .filter(|c| !c.yours)
            .count(),
    }
}

impl CommentsRead {
    /// Whether someone with no comment in what was read has none: every
    /// post's thread was read whole, or its count was 0 not long before the
    /// oldest of those readings.
    fn all(&self) -> bool {
        let at = |s: &Option<String>| s.as_ref()?.parse::<jiff::Timestamp>().ok();
        let counts_stand = self.none == 0
            || at(&self.none_as_of)
                .zip(at(&self.oldest))
                .is_some_and(|(counted, read)| read.duration_since(counted) <= COUNT_STANDS);
        self.posts > 0 && self.unread == 0 && self.cut == 0 && counts_stand
    }
}

/// Everyone, from what is kept: calls no tool.
pub fn view(cfg: &Config, posts: &[PostRow], data: &Path) -> People {
    let mut out = People {
        platforms: Vec::new(),
        follow_backs: watcher::follow_backs(cfg),
        watcher: cfg.watcher_log.is_some(),
        watcher_platform: cfg.watcher_platform(),
        problems: Vec::new(),
    };
    for p in cfg.platforms() {
        let mut k = load(data, &p.name).unwrap_or_else(|e| {
            out.problems.push(e.to_string());
            Kept::default()
        });
        let aside = kept_files(data, &p.name).into_iter();
        for f in aside.filter(|f| *f != kept_path(data, &p.name)) {
            out.problems.push(format!(
                "{}: a copy this version could not use, set aside; the portal that wrote it may still read it",
                f.display()
            ));
        }
        let on = on_platform(posts, &p.name);
        k.drop_gone(&on);
        let read = |l: &Option<FollowList>| {
            l.as_ref().map(|l| ListRead {
                read_at: l.read_at.clone(),
                count: l.people.len(),
                truncated: l.truncated,
            })
        };
        let comments = comments_read(&k, &on);
        let all_read = comments.all();
        out.platforms.push(PlatformPeople {
            followers: read(&k.followers),
            following: read(&k.following),
            no_lists: (!Cli::lists_follows(&p))
                .then(|| format!("{} has no command that lists followers", p.program)),
            comments,
            people: join(&k, &on, all_read),
            platform: p.name,
        });
    }
    out
}

// ---- refreshing --------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// Every post's thread.
    Comments,
    /// The followers and those followed.
    Followers,
}

#[derive(Debug, Default, Serialize)]
pub struct Refreshed {
    pub platform: String,
    /// Posts' threads read, of how many.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub posts: Option<(usize, usize)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub followers: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub following: Option<usize>,
    /// Where the copy that could not be used was put, when there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_aside: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

/// Whether the next call would meet the same problem. A call that waits on
/// the Keychain ends as `timeout` or `signin`: another would only raise
/// another dialog, so nothing more is asked.
fn stops(p: &Problem) -> bool {
    !matches!(p.state, "failed" | "unavailable" | "local")
}

/// Read a platform's comments or followers again, because a person asked.
/// The platform's lock is taken for each call, so a reply or the hourly
/// snapshot waits for one call at most.
pub fn refresh(
    cfg: &Config,
    posts: &[PostRow],
    data: &Path,
    platform: &str,
    what: What,
) -> Refreshed {
    let mut r = Refreshed {
        platform: platform.into(),
        ..Refreshed::default()
    };
    let name = format!("{REFRESH_LOCK}{platform}");
    let _one = match FileLock::acquire(data, &name, Duration::from_secs(1)) {
        Ok(Some(l)) => l,
        Ok(None) => {
            r.problems.push(
                "busy: this platform's people are being read already; ask again when that is done"
                    .into(),
            );
            return r;
        }
        Err(e) => {
            r.problems.push(e.to_string());
            return r;
        }
    };
    let opened = lock(data, platform, LOCK_WAIT).and_then(|_lock| {
        let cli = open(cfg, platform)?;
        profile::check(&cli, data)?;
        prune(data, platform, &on_platform(posts, platform))?;
        Ok(cli)
    });
    let cli = match opened {
        Ok(c) => c,
        Err(p) => {
            r.problems.push(p.detail);
            return r;
        }
    };
    match what {
        What::Comments => read_every_thread(&cli, posts, data, Watch::new(&cli), &mut r),
        What::Followers => read_follows(&cli, data, &mut r),
    }
    r
}

/// `account`: the check made as the read began, so it can be made again.
pub(crate) fn read_every_thread(
    cli: &Cli,
    posts: &[PostRow],
    data: &Path,
    mut account: Watch,
    r: &mut Refreshed,
) {
    let platform = r.platform.clone();
    let mut wanted: Vec<&PostRow> = posts
        .iter()
        .filter(|p| p.platform == platform && has_comments(p))
        .collect();
    // Newest first, so a read that stops part-way has the posts people are on now.
    wanted.sort_by(|a, b| b.published_at.cmp(&a.published_at));
    let (mut read, mut in_a_row) = (0, 0);
    for p in &wanted {
        let got = lock(data, &platform, LOCK_WAIT).and_then(|_lock| {
            account.check(data)?;
            fetch(cli, data, &platform, &p.id, Unusable::SetAside, None)
        });
        match got {
            Ok((_, aside)) => {
                r.set_aside = r.set_aside.take().or(aside);
                read += 1;
                in_a_row = 0;
            }
            Err(problem) => {
                in_a_row += 1;
                let what = p.title.as_deref().unwrap_or(&p.id);
                r.problems.push(format!("{what}: {}", problem.detail));
                if stops(&problem) || in_a_row == FAILURES_IN_A_ROW {
                    r.problems
                        .push("stopped there; the rest keep what was read before".into());
                    break;
                }
            }
        }
    }
    r.posts = Some((read, wanted.len()));
}

fn read_follows(cli: &Cli, data: &Path, r: &mut Refreshed) {
    if !Cli::lists_follows(&cli.cfg) {
        r.problems.push(format!(
            "{} has no command that lists followers",
            cli.cfg.program
        ));
        return;
    }
    let platform = r.platform.clone();
    for which in [Follow::Followers, Follow::Following] {
        let got = lock(data, &platform, LOCK_WAIT).and_then(|_lock| {
            profile::check(cli, data)?;
            follow_once(cli, data, &platform, which)
        });
        match got {
            Ok((n, aside)) => {
                r.set_aside = r.set_aside.take().or(aside);
                match which {
                    Follow::Followers => r.followers = Some(n),
                    Follow::Following => r.following = Some(n),
                }
            }
            Err(p) => {
                let stop = stops(&p);
                r.problems.push(p.detail);
                if stop {
                    break;
                }
            }
        }
    }
}

/// One follow list read and kept; the caller holds the platform's lock.
fn follow_once(
    cli: &Cli,
    data: &Path,
    platform: &str,
    which: Follow,
) -> Result<(usize, Option<String>), Problem> {
    let mut draft = begin(data, platform, Unusable::SetAside)?;
    let (people, truncated) = cli.follows(which)?;
    let n = people.len();
    let list = FollowList {
        read_at: store::now(),
        truncated,
        people,
    };
    match which {
        Follow::Followers => draft.kept.followers = Some(list),
        Follow::Following => draft.kept.following = Some(list),
    }
    Ok((n, save(data, platform, draft)?))
}

// ---- the scheduled snapshot --------------------------------------------------------

/// At most this many threads are read again in one snapshot, newest first.
const THREADS_PER_SNAPSHOT: usize = 10;
/// Snapshots in a row that try a thread which cannot be read.
const THREAD_TRIES: u32 = 2;
/// How long a thread that failed that often is left before another try.
const THREAD_REST: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);

/// What the scheduled snapshot reads of a platform's people when the phone
/// copy carries them (`phone_people`), after the platform's posts are
/// stored: both follow lists, and each post's thread whose count of
/// comments is not the one it was read at, newest first, at most
/// `THREADS_PER_SNAPSHOT`. A post whose count is 0 and that has no thread
/// kept is not read; one whose count is not reported always is. `pace`
/// spaces the calls, ends them at the first refusal and keeps a warning for
/// each that fails.
pub fn snapshot_read(cli: &Cli, posts: &[pk_cli_social::Post], data: &Path, pace: &mut Pace) {
    let platform = cli.cfg.name.clone();
    let aside = |pace: &mut Pace, at: Option<String>| {
        if let Some(at) = at {
            pace.warnings.push(format!(
                "people: a copy this version could not use was set aside as {at}"
            ));
        }
    };
    if Cli::lists_follows(&cli.cfg) {
        // `following` reads the followers too, to say who follows back.
        for (which, what, requests) in [
            (Follow::Followers, "people followers", 1),
            (Follow::Following, "people following", 2),
        ] {
            let got = pace.ask(what, requests, || follow_once(cli, data, &platform, which));
            if let Some((_, at)) = got {
                aside(pace, at);
            }
        }
    }
    let kept = match load(data, &platform) {
        Ok(k) => k,
        Err(e) => return pace.warnings.push(format!("people: {e}")),
    };
    for p in due_threads(&kept, posts, &platform) {
        let what = format!("people comments on {}", p.id);
        let count = p.counts.comments;
        let mut times = 0;
        let got = pace.ask(&what, 1, || {
            fetch(cli, data, &platform, &p.id, Unusable::SetAside, count).inspect_err(|e| {
                // Not a sign-in, which says nothing about this post.
                if matches!(e.state, "failed" | "unavailable" | "timeout") {
                    times = note_failed(data, &platform, &p.id, count);
                }
            })
        });
        if let Some((_, at)) = got {
            aside(pace, at);
        }
        if times >= THREAD_TRIES {
            pace.warnings.push(format!(
                "{what}: not read {times} times in a row, so it is left for a day and its kept copy may miss new comments; open the post's comments to read it now"
            ));
        }
    }
}

/// Remember that a thread could not be read, so it does not hold up the
/// others, and answer how often in a row. Best effort: what cannot be kept
/// is tried again.
fn note_failed(data: &Path, platform: &str, post_id: &str, count: Option<u64>) -> u32 {
    let Ok(mut draft) = begin(data, platform, Unusable::Stays) else {
        return 0;
    };
    let was = draft.kept.failed.get(post_id);
    let times = was.filter(|f| f.count == count).map_or(0, |f| f.times) + 1;
    draft.kept.failed.insert(
        post_id.to_string(),
        Failed {
            count,
            times,
            at: store::now(),
        },
    );
    save(data, platform, draft).map_or(0, |_| times)
}

/// The posts whose thread the snapshot reads now, newest first. One that
/// failed last time goes after the others, and one that failed
/// `THREAD_TRIES` times is left for a day, unless its count changes or a
/// person reads it, since the fault is most likely that post's own.
fn due_threads<'a>(
    kept: &Kept,
    posts: &'a [pk_cli_social::Post],
    platform: &str,
) -> Vec<&'a pk_cli_social::Post> {
    let failed = |p: &pk_cli_social::Post| match kept.failed.get(&p.id) {
        Some(f) if f.count == p.counts.comments => f.times,
        _ => 0,
    };
    let resting = |p: &pk_cli_social::Post| {
        failed(p) >= THREAD_TRIES
            && kept.failed[&p.id]
                .at
                .parse::<jiff::Timestamp>()
                .is_ok_and(|at| jiff::Timestamp::now().duration_since(at) < THREAD_REST)
    };
    let mut due: Vec<&pk_cli_social::Post> = posts
        .iter()
        .filter(|p| p.platform == platform)
        .filter(|p| match (kept.threads.get(&p.id), p.counts.comments) {
            (None, Some(0)) => false,
            (None, _) => true,
            (Some(t), now) => now.is_none() || t.count != now,
        })
        .filter(|p| !resting(p))
        .collect();
    due.sort_by(|a, b| {
        let newest = b.published_at.cmp(&a.published_at);
        failed(a).cmp(&failed(b)).then(newest)
    });
    due.truncate(THREADS_PER_SNAPSHOT);
    due
}

// ---- the phone's copy --------------------------------------------------------------

/// One comment as the phone copy holds it: named fields only, no author id,
/// no address, and the comment's id replaced by its place in the thread
/// (`c1`, `c1.2` for a reply), so the page can still point at it.
fn phone_comment(c: &Comment, at: &str) -> serde_json::Value {
    let replies: Vec<_> = c
        .replies
        .iter()
        .enumerate()
        .map(|(i, r)| phone_comment(r, &format!("{at}.{}", i + 1)))
        .collect();
    serde_json::json!({
        "comment_id": at,
        "author": c.author,
        "text": c.text,
        "created_at": c.created_at,
        "likes": c.likes,
        "yours": c.yours,
        "answered": c.answered,
        "we_liked": c.we_liked,
        "held_for_review": c.held_for_review,
        "replies": replies,
        "replies_cut": c.replies_cut,
    })
}

/// A comment and every reply under it, at any depth.
fn every(c: &serde_json::Value) -> Vec<&serde_json::Value> {
    let mut out = vec![c];
    for r in c["replies"].as_array().into_iter().flatten() {
        out.extend(every(r));
    }
    out
}

/// Both pages show the same fields and positional comment ids.
fn shown_threads(k: &Kept) -> serde_json::Map<String, serde_json::Value> {
    k.threads
        .iter()
        .map(|(post, t)| {
            let comments: Vec<_> = t
                .comments
                .iter()
                .enumerate()
                .map(|(i, c)| phone_comment(c, &format!("c{}", i + 1)))
                .collect();
            let thread =
                serde_json::json!({"read_at": t.read_at, "more": t.more, "comments": comments});
            (post.clone(), thread)
        })
        .collect()
}

/// Read the local Divoom copy once, independent of the number of posts.
pub fn conversations(posts: &[PostRow], data: &Path) -> serde_json::Value {
    let Ok(mut k) = load(data, "divoom") else {
        return serde_json::Value::Null;
    };
    k.drop_gone(&on_platform(posts, "divoom"));
    serde_json::Value::Object(shown_threads(&k))
}

/// A platform's people and threads for the phone copy, from what is kept:
/// each person by name with whether they follow and are followed and their
/// comments; each post's thread; and the comments still waiting for an
/// answer, newest first. No id of anyone else, and no path.
pub fn phone(posts: &[PostRow], data: &Path, platform: &str) -> serde_json::Value {
    let Ok(mut k) = load(data, platform) else {
        return serde_json::Value::Null;
    };
    let on = on_platform(posts, platform);
    k.drop_gone(&on);
    let comments = comments_read(&k, &on);
    let all_read = comments.all();
    let people: Vec<_> = join(&k, &on, all_read)
        .into_iter()
        .map(|p| {
            serde_json::json!({
                "name": p.name,
                "follows_you": p.follows_you,
                "you_follow": p.you_follow,
                "comments": p.comments,
                "last_comment_at": p.last_comment_at,
                "posts": p.posts,
            })
        })
        .collect();
    let list = |l: &Option<FollowList>| {
        l.as_ref().map(|l| {
            serde_json::json!({"read_at": l.read_at, "count": l.people.len(), "truncated": l.truncated})
        })
    };
    let titles: BTreeMap<&str, Option<&String>> = on
        .iter()
        .map(|p| (p.id.as_str(), p.title.as_ref()))
        .collect();
    let threads = shown_threads(&k);
    let mut waiting = Vec::new();
    for (post, thread) in &threads {
        for c in thread["comments"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(every)
        {
            if c["yours"] == false && c["answered"] == false {
                waiting.push(serde_json::json!({
                    "post_id": post,
                    "title": titles.get(post.as_str()).copied().flatten(),
                    "comment_id": c["comment_id"],
                    "author": c["author"],
                    "text": c["text"],
                    "created_at": c["created_at"],
                    "read_at": thread["read_at"],
                }));
            }
        }
    }
    waiting.sort_by(|a, b| b["created_at"].as_str().cmp(&a["created_at"].as_str()));
    serde_json::json!({
        "followers": list(&k.followers),
        "following": list(&k.following),
        "comments": comments,
        "people": people,
        "threads": threads,
        "unanswered": waiting,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PlatformCfg;
    use pk_cli_social::PostCounts;

    /// A stand-in `pixoo` answering `body`'s cases, each call kept in `calls`.
    fn fake(dir: &Path, body: &str) -> Cli {
        let p = dir.join("pixoo");
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> {}/calls\ncase \"$*\" in\n  \"info --json\") echo '{{\"schema\":\"cli-info/v1\",\"name\":\"pixoo\",\"version\":\"1.0.0\",\"profiles\":[\"social/v1\"]}}' ;;\n{body}\n  *) exit 2 ;;\nesac\n",
            dir.display()
        );
        std::fs::write(&p, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Cli::probe(&PlatformCfg {
            name: "divoom".into(),
            program: p.display().to_string(),
            prefix: vec!["community".into()],
            args: vec![],
            legacy: None,
            disabled: false,
            profile: None,
        })
        .unwrap()
    }

    fn post(id: &str, comments: Option<u64>, day: u32) -> pk_cli_social::Post {
        let mut p: pk_cli_social::Post = serde_json::from_value(serde_json::json!({
            "platform": "divoom", "id": id, "views": null, "likes": null, "comments": comments,
            "shares": null, "saves": null, "published_at": format!("2026-12-{day:02}T12:00:00Z")
        }))
        .unwrap();
        p.counts.comments = comments;
        p
    }

    fn thread(count: Option<u64>) -> Thread {
        Thread {
            read_at: "2026-12-10T12:00:00Z".into(),
            more: false,
            comments: vec![],
            count,
        }
    }

    #[test]
    fn a_thread_is_due_when_its_count_changed_or_is_not_reported_newest_first_ten_at_most() {
        let mut k = Kept::default();
        k.threads.insert("900001".into(), thread(Some(2)));
        k.threads.insert("900002".into(), thread(Some(2)));
        k.threads.insert("900003".into(), thread(None));
        let mut posts = vec![
            post("900001", Some(2), 1),
            post("900002", Some(3), 2),
            post("900003", None, 3),
            post("900004", Some(0), 4),
        ];
        let ids = |posts: &[pk_cli_social::Post], k: &Kept| -> Vec<String> {
            due_threads(k, posts, "divoom")
                .iter()
                .map(|p| p.id.clone())
                .collect()
        };
        assert_eq!(
            ids(&posts, &k),
            ["900003", "900002"],
            "changed or unknown; no comments and no thread is not read"
        );
        for n in 10..22 {
            posts.push(post(&format!("9000{n}"), Some(1), n));
        }
        let due = ids(&posts, &k);
        assert_eq!(due.len(), THREADS_PER_SNAPSHOT);
        assert_eq!(due[0], "900021", "newest first");
    }

    #[test]
    fn a_thread_that_always_fails_holds_up_no_other_and_is_left_after_two_tries() {
        let d = tempfile::tempdir().unwrap();
        let posts = [post("900001", Some(1), 1), post("900002", Some(1), 2)];
        let due = || -> Vec<String> {
            let k = load(d.path(), "divoom").unwrap();
            let due = due_threads(&k, &posts, "divoom");
            due.iter().map(|p| p.id.clone()).collect()
        };
        assert_eq!(due(), ["900002", "900001"]);
        note_failed(d.path(), "divoom", "900002", Some(1));
        assert_eq!(due(), ["900001", "900002"], "after the others");
        note_failed(d.path(), "divoom", "900002", Some(1));
        assert_eq!(due(), ["900001"], "left until its count changes");
        let k = load(d.path(), "divoom").unwrap();
        let more = [post("900002", Some(2), 2)];
        assert_eq!(due_threads(&k, &more, "divoom").len(), 1);
        let mut k = k;
        k.failed.get_mut("900002").unwrap().at = "2026-01-01T00:00:00Z".into();
        let ids: Vec<_> = due_threads(&k, &posts, "divoom")
            .iter()
            .map(|p| p.id.clone())
            .collect();
        assert_eq!(ids, ["900001", "900002"], "tried again after a day, last");

        // The snapshot says which thread it leaves.
        let cli = fake(d.path(), "  *comments*) echo '{\"error\":{\"code\":\"other\",\"message\":\"unreadable\"}}'; exit 1 ;;\n  \"community follow\"*) exit 1 ;;");
        let crate::extra::Turn::Now(mut pace) =
            Pace::begin(d.path(), "divoom", "2026-12-12T00:00:00Z", false)
        else {
            panic!("the first run's turn");
        };
        snapshot_read(&cli, &more, d.path(), &mut pace);
        snapshot_read(&cli, &more, d.path(), &mut pace);
        let w = pace.finish().0;
        assert!(w.iter().any(|w| w.contains("left for a day")), "{w:?}");
    }

    #[test]
    fn a_sign_in_stops_the_snapshot_s_reads_and_a_set_aside_copy_is_said() {
        let d = tempfile::tempdir().unwrap();
        let fx = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/people");
        let cli = fake(
            d.path(),
            &format!(
                "  \"community followers --json\") cat {fx}/followers.json ;;\n  \"community following --json\") cat {fx}/following.json ;;\n  \"community comments list --json -- \"*) echo '{{\"error\":{{\"code\":\"auth\",\"message\":\"the sign-in was refused\"}}}}'; exit 3 ;;"
            ),
        );
        std::fs::create_dir_all(d.path().join("people")).unwrap();
        std::fs::write(d.path().join("people/divoom.json"), "not json").unwrap();
        let posts = [post("900001", Some(1), 1), post("900002", Some(1), 2)];
        let crate::extra::Turn::Now(mut pace) =
            Pace::begin(d.path(), "divoom", "2026-12-12T00:00:00Z", false)
        else {
            panic!("the first run's turn");
        };
        snapshot_read(&cli, &posts, d.path(), &mut pace);
        let w = pace.finish().0;
        assert!(w.iter().any(|w| w.contains("set aside")), "{w:?}");
        assert!(
            w.iter().any(|w| w.starts_with("people comments on 900002")),
            "{w:?}"
        );
        let calls = std::fs::read_to_string(d.path().join("calls")).unwrap();
        assert_eq!(
            calls.matches("comments list").count(),
            1,
            "nothing asked after a sign-in: {calls}"
        );
        assert!(
            load(d.path(), "divoom").unwrap().failed.is_empty(),
            "a sign-in is not the post's fault"
        );
        assert_eq!(
            load(d.path(), "divoom")
                .unwrap()
                .followers
                .unwrap()
                .people
                .len(),
            2
        );
    }

    #[test]
    fn messages_that_cannot_be_read_keep_the_last_copy_and_forget_removes_them() {
        let d = tempfile::tempdir().unwrap();
        let ok = fake(
            d.path(),
            "  \"community messages --json --limit 10\") echo '{\"schema\":\"pixoo-community-messages/v1\",\"total\":1,\"threads\":[{\"user_id\":900071,\"name\":\"Commenter A\",\"date\":null,\"last_message\":\"Hi\"}]}' ;;",
        );
        let read = |cli: &Cli, hour: &str| {
            let crate::extra::Turn::Now(mut pace) = Pace::begin(d.path(), "divoom", hour, false)
            else {
                panic!("{hour} has its turn");
            };
            crate::messages::read(cli, d.path(), &mut pace);
            pace.finish().0
        };
        assert!(read(&ok, "2026-12-12T00:00:00Z").is_empty());
        for (n, body) in [
            "  \"community messages --json --limit 10\") echo '{\"schema\":\"pixoo-community-messages/v1\"}' ;;",
            "  \"community messages --json --limit 10\") echo '{\"error\":{\"code\":\"upstream\",\"message\":\"no answer\"}}'; exit 5 ;;",
        ]
        .into_iter()
        .enumerate()
        {
            let bad = fake(d.path(), body);
            let hour = format!("2026-12-12T0{}:00:00Z", n + 1);
            assert_eq!(read(&bad, &hour).len(), 1);
            let kept = crate::messages::kept(d.path(), "divoom").unwrap().unwrap();
            assert_eq!(kept["threads"][0]["last_message"], "Hi", "the last copy stays");
        }
        let gone: Vec<_> = forgettable(d.path(), "divoom");
        assert!(gone.iter().any(|f| f.ends_with("messages/divoom.json")));
        forget(d.path(), "divoom").unwrap();
        assert!(crate::messages::kept(d.path(), "divoom").unwrap().is_none());
    }

    #[test]
    fn the_phone_copy_holds_names_and_words_but_no_one_s_id() {
        let d = tempfile::tempdir().unwrap();
        let people = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/kept/people-v1.json"
        );
        std::fs::create_dir_all(d.path().join("people")).unwrap();
        std::fs::copy(people, d.path().join("people/divoom.json")).unwrap();
        let mut waiting = Comment::new(
            "divoom",
            "900001",
            "100000009",
            "Commenter C",
            "Is this for sale?",
        );
        waiting.author_id = Some("900073".into());
        waiting.answered = Some(false);
        waiting.url = Some("https://divoom.example/c/100000009".into());
        let mut k = load(d.path(), "divoom").unwrap();
        k.threads.get_mut("900001").unwrap().comments.push(waiting);
        save(
            d.path(),
            "divoom",
            Draft {
                kept: k,
                replaces: false,
            },
        )
        .unwrap();
        let post = PostRow {
            platform: "divoom".into(),
            id: "900001".into(),
            url: None,
            title: Some("Example Lake".into()),
            caption: None,
            kind: None,
            visibility: None,
            published_at: None,
            scheduled_at: None,
            design: None,
            joined_by: None,
            variant: None,
            series: None,
            suggested: None,
            counts: PostCounts {
                views: None,
                likes: None,
                comments: Some(4),
                shares: None,
                saves: None,
            },
            as_of: None,
            last_seen: "2026-12-10T12:00:00Z".into(),
        };
        let posts = [post];
        let v = phone(&posts, d.path(), "divoom");
        assert_eq!(conversations(&posts, d.path()), v["threads"]);
        assert_eq!(conversations(&[], d.path()), serde_json::json!({}));
        let said = v.to_string();
        assert!(said.contains("Commenter A") && said.contains("Lovely colours"));
        for id in [
            "900070",
            "900071",
            "900072",
            "900073",
            "100000001",
            "100000009",
            "divoom.example",
        ] {
            assert!(!said.contains(id), "{id} in {said}");
        }
        assert_eq!(v["unanswered"].as_array().unwrap().len(), 1);
        assert_eq!(v["unanswered"][0]["author"], "Commenter C");
        assert_eq!(v["unanswered"][0]["comment_id"], "c2");
        assert_eq!(v["unanswered"][0]["title"], "Example Lake");
        assert_eq!(
            v["threads"]["900001"]["comments"][0]["replies"][1]["comment_id"],
            "c1.2"
        );
        assert_eq!(v["followers"]["count"], 1);
    }
}
