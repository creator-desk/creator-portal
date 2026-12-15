//! The snapshot store: SQLite in the data directory, WAL mode, a schema
//! version in `user_version` and forward-only migrations, each made on a
//! copy of the file taken first. It is the only history there is: the
//! platforms report current counts only.
//!
//! One snapshot per post per hour (the primary key), so running a snapshot
//! twice in an hour stores nothing new. A failed hour has no row, and the
//! `runs` table says why, so a chart shows a gap rather than a line drawn
//! across it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use pk_cli_core::CliError;
use pk_cli_social::{Account, Post};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::paths;
use crate::runner::Build;

/// Each entry takes the schema from its index to the next. Never edit one
/// that has shipped; add the next.
const MIGRATIONS: &[&str] = &[
    // 0 -> 1
    r#"
    CREATE TABLE runs (
        id INTEGER PRIMARY KEY,
        platform TEXT NOT NULL,
        hour TEXT NOT NULL,
        started_at TEXT NOT NULL,
        finished_at TEXT NOT NULL,
        state TEXT NOT NULL,
        detail TEXT,
        cli_version TEXT,
        mode TEXT,
        posts INTEGER,
        scheduled INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX runs_by_platform_hour ON runs(platform, hour);
    CREATE TABLE posts (
        platform TEXT NOT NULL,
        id TEXT NOT NULL,
        url TEXT,
        published_at TEXT,
        scheduled_at TEXT,
        kind TEXT,
        title TEXT,
        caption TEXT,
        visibility TEXT,
        labels TEXT,
        first_seen TEXT NOT NULL,
        last_seen TEXT NOT NULL,
        PRIMARY KEY (platform, id)
    );
    CREATE TABLE counts (
        platform TEXT NOT NULL,
        post_id TEXT NOT NULL,
        hour TEXT NOT NULL,
        at TEXT NOT NULL,
        views INTEGER,
        likes INTEGER,
        comments INTEGER,
        shares INTEGER,
        saves INTEGER,
        PRIMARY KEY (platform, post_id, hour)
    );
    CREATE TABLE accounts (
        platform TEXT NOT NULL,
        id TEXT NOT NULL,
        name TEXT NOT NULL,
        handle TEXT,
        url TEXT,
        last_seen TEXT NOT NULL,
        PRIMARY KEY (platform, id)
    );
    CREATE TABLE account_counts (
        platform TEXT NOT NULL,
        account_id TEXT NOT NULL,
        hour TEXT NOT NULL,
        at TEXT NOT NULL,
        followers INTEGER,
        following INTEGER,
        posts INTEGER,
        PRIMARY KEY (platform, account_id, hour)
    );
    CREATE TABLE replies (
        id INTEGER PRIMARY KEY,
        at TEXT NOT NULL,
        platform TEXT NOT NULL,
        post_id TEXT NOT NULL,
        comment_id TEXT NOT NULL,
        text TEXT NOT NULL,
        like_it INTEGER NOT NULL,
        outcome TEXT NOT NULL,
        reply_id TEXT,
        detail TEXT,
        finished_at TEXT
    );
    CREATE INDEX replies_by_comment ON replies(platform, comment_id);
    CREATE TABLE links (
        platform TEXT NOT NULL,
        post_id TEXT NOT NULL,
        design TEXT NOT NULL,
        at TEXT NOT NULL,
        PRIMARY KEY (platform, post_id)
    );
    CREATE TABLE binaries (
        platform TEXT PRIMARY KEY,
        path TEXT NOT NULL,
        cdhash TEXT,
        accepted_at TEXT NOT NULL
    );
    CREATE TABLE holds (
        platform TEXT PRIMARY KEY,
        reason TEXT NOT NULL,
        since TEXT NOT NULL
    );
    "#,
    // 1 -> 2: how far each counts log has been imported.
    r#"
    CREATE TABLE imports (
        path TEXT PRIMARY KEY,
        offset INTEGER NOT NULL,
        size INTEGER NOT NULL,
        at TEXT NOT NULL
    );
    "#,
    // 2 -> 3: where a link came from. `hand` outranks every record;
    // `suggested` (a confirmed title match) is outranked by all of them.
    r#"
    ALTER TABLE links ADD COLUMN source TEXT NOT NULL DEFAULT 'hand';
    "#,
    // 3 -> 4: the brand site's visits (Cloudflare Web Analytics), by UTC
    // day: the day's total (kind `total`, key ''), and by page, referrer
    // and country. `website_days` names the days a read covered, so a day
    // with no visits reads 0 and a day never read stays missing;
    // `website_source` the account and host they were read for.
    r#"
    CREATE TABLE website_days (
        day TEXT PRIMARY KEY,
        read_at TEXT NOT NULL
    );
    CREATE TABLE website_source (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        source TEXT NOT NULL
    );
    CREATE TABLE website (
        day TEXT NOT NULL,
        kind TEXT NOT NULL,
        key TEXT NOT NULL,
        visits INTEGER NOT NULL,
        views INTEGER NOT NULL,
        PRIMARY KEY (day, kind, key)
    );
    "#,
    // 4 -> 5: the Amazon Associates figures by local day, as `amz-assoc
    // report daily` gives them (every day of a read is present, zeros
    // included, so a day never read is missing); amounts in cents.
    // `affiliate_source` the store id and currency they were read for.
    r#"
    CREATE TABLE affiliate_source (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        source TEXT NOT NULL
    );
    CREATE TABLE affiliate_days (
        day TEXT PRIMARY KEY,
        clicks INTEGER NOT NULL,
        ordered INTEGER NOT NULL,
        shipped INTEGER NOT NULL,
        returns INTEGER NOT NULL,
        revenue_cents INTEGER NOT NULL,
        earnings_cents INTEGER NOT NULL,
        read_at TEXT NOT NULL
    );
    "#,
    // 5 -> 6: each platform's last recheck (`recheck.rs`). `tried_at` is
    // when its tool was last called for one; `state` what stands in place
    // of the runs up to id `run`, none until a recheck has ended.
    r#"
    CREATE TABLE rechecks (
        platform TEXT PRIMARY KEY,
        program TEXT NOT NULL,
        tried_at TEXT,
        at TEXT,
        state TEXT,
        detail TEXT,
        run INTEGER
    );
    "#,
    // 6 -> 7: the accepted binary's file (`runner::Build`), to know it by
    // when its signature cannot be read.
    r#"
    ALTER TABLE binaries ADD COLUMN file TEXT;
    "#,
];

pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

/// How many daily backups are kept.
const KEEP_BACKUPS: usize = 14;

/// Whether a program is the build accepted for a platform.
#[derive(Debug, Clone, PartialEq)]
pub enum Known {
    Same,
    /// Another build, another way of calling it, or none accepted yet.
    Changed,
    /// Its signature could not be read, and its file is not the one kept.
    Unread(String),
}

pub struct Store {
    pub conn: Connection,
    pub dir: PathBuf,
}

/// The current time, RFC 3339 in UTC to the second.
pub fn now() -> String {
    stamp(jiff::Timestamp::now())
}

pub fn stamp(t: jiff::Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// The hour a time falls in, as the store keys it: `2026-12-09T14:00:00Z`.
pub fn hour_of(t: jiff::Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:00:00Z").to_string()
}

/// The daily backup's file name for the (UTC) day of `t`.
pub fn daily_name(t: jiff::Timestamp) -> String {
    t.strftime("portal-%Y-%m-%d.db").to_string()
}

/// Whether a file name is a daily backup's: `portal-YYYY-MM-DD.db`.
pub fn is_daily(name: &str) -> bool {
    name.strip_prefix("portal-")
        .and_then(|n| n.strip_suffix(".db"))
        .is_some_and(|d| d.len() == 10 && d.parse::<jiff::civil::Date>().is_ok())
}

/// The daily backups in `data`, the oldest first.
pub fn daily_backups(data: &Path) -> Vec<PathBuf> {
    let mut daily: Vec<PathBuf> = std::fs::read_dir(paths::backups(data))
        .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    daily.retain(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(is_daily));
    daily.sort();
    daily
}

/// How many of each other kind of copy stay: those made by hand, and those
/// a restore makes of what it replaces.
const KEEP_OTHERS: usize = 5;

/// The name a copy of `kind` made now gets; it sorts by time.
pub fn label(kind: &str) -> String {
    format!("{kind}-{}", now().replace(':', ""))
}

/// Remove all but the newest [`KEEP_OTHERS`] of `portal-<kind>-<time>.db`.
pub fn prune(data: &Path, kind: &str) {
    let start = format!("portal-{kind}-");
    let mut all: Vec<PathBuf> = std::fs::read_dir(paths::backups(data))
        .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    all.retain(|p| {
        let name = p.file_name().and_then(|n| n.to_str());
        name.is_some_and(|n| n.starts_with(&start) && n.ends_with(".db"))
    });
    all.sort();
    let extra = all.len().saturating_sub(KEEP_OTHERS);
    for p in all.into_iter().take(extra) {
        let _ = std::fs::remove_file(p);
    }
}

impl Store {
    /// Open (and create or migrate) the store in `dir`.
    pub fn open(dir: &Path) -> Result<Self, CliError> {
        paths::ensure_private_dir(dir)?;
        let db = paths::database(dir);
        let conn = Connection::open(&db).map_err(|e| db_err(&db, e))?;
        conn.busy_timeout(std::time::Duration::from_secs(10))
            .map_err(|e| db_err(&db, e))?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| db_err(&db, e))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| db_err(&db, e))?;
        let mut s = Store {
            conn,
            dir: dir.to_path_buf(),
        };
        s.migrate()?;
        Ok(s)
    }

    fn version(&self) -> Result<i64, CliError> {
        self.conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(sql)
    }

    fn migrate(&mut self) -> Result<(), CliError> {
        let mut v = self.version()?;
        if v > SCHEMA_VERSION {
            return Err(CliError::Other(format!(
                "the database is at schema {v}, newer than this creator-portal knows ({SCHEMA_VERSION}); \
                 use the build that wrote it"
            )));
        }
        while v < SCHEMA_VERSION {
            if v > 0 {
                self.copy_to(&format!("pre-v{}-{}", v + 1, now().replace(':', "")))?;
            }
            let tx = self.conn.transaction().map_err(sql)?;
            tx.execute_batch(MIGRATIONS[v as usize]).map_err(sql)?;
            tx.pragma_update(None, "user_version", v + 1).map_err(sql)?;
            tx.commit().map_err(sql)?;
            v += 1;
        }
        Ok(())
    }

    /// A consistent copy of the database as `backups/portal-<label>.db`.
    pub fn copy_to(&self, label: &str) -> Result<PathBuf, CliError> {
        let dir = paths::backups(&self.dir);
        paths::ensure_private_dir(&dir)?;
        let path = dir.join(format!("portal-{label}.db"));
        if path.exists() {
            return Ok(path);
        }
        self.conn
            .execute("VACUUM INTO ?1", params![path.to_string_lossy()])
            .map_err(|e| CliError::Other(format!("backup to {} failed: {e}", path.display())))?;
        Ok(path)
    }

    /// Today's backup when there is none yet, keeping the newest
    /// [`KEEP_BACKUPS`] daily ones. `None` when today's already exists.
    pub fn daily_backup(&self) -> Result<Option<PathBuf>, CliError> {
        let now = jiff::Timestamp::now();
        if paths::backups(&self.dir).join(daily_name(now)).exists() {
            return Ok(None);
        }
        let made = self.copy_to(&now.strftime("%Y-%m-%d").to_string())?;
        let mut daily = daily_backups(&self.dir);
        while daily.len() > KEEP_BACKUPS {
            let _ = std::fs::remove_file(daily.remove(0));
        }
        Ok(Some(made))
    }

    pub fn record_run(&self, r: &RunRecord) -> Result<(), CliError> {
        self.conn
            .execute(
                "INSERT INTO runs (platform, hour, started_at, finished_at, state, detail, cli_version, mode, posts, scheduled)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    r.platform, r.hour, r.started_at, r.finished_at, r.state, r.detail, r.cli_version, r.mode,
                    r.posts, r.scheduled
                ],
            )
            .map_err(sql)?;
        Ok(())
    }

    /// The latest hour at which a run called `platform`'s tool, whatever it
    /// answered. A run that was held, skipped, busy or found no tool did not
    /// reach the platform, nor did one that could not tell which build its tool is, or whose tool refused its profile, nor one that imported a watcher's counts.
    pub fn last_call_hour(&self, platform: &str) -> Result<Option<String>, CliError> {
        self.conn
            .query_row(
                "SELECT hour FROM runs WHERE platform = ?1
                 AND state NOT IN ('skipped', 'held', 'busy', 'missing', 'profile', 'unchecked', 'unverified')
                 AND (mode IS NULL OR mode != 'watcher')
                 ORDER BY hour DESC LIMIT 1",
                params![platform],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)
    }

    /// When `platform`'s last good run ended.
    pub fn last_ok(&self, platform: &str) -> Result<Option<String>, CliError> {
        self.conn
            .query_row(
                "SELECT finished_at FROM runs WHERE platform = ?1 AND state = 'ok' ORDER BY id DESC LIMIT 1",
                params![platform],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)
    }

    /// The ids of the accounts stored for `platform`; not the empty one a
    /// tool that names none is stored under.
    pub fn account_ids(&self, platform: &str) -> Result<HashSet<String>, CliError> {
        self.ids(
            "SELECT id FROM accounts WHERE platform = ?1 AND id != ''",
            platform,
        )
    }

    /// The ids of every post stored for `platform`.
    pub fn post_ids(&self, platform: &str) -> Result<HashSet<String>, CliError> {
        self.ids("SELECT id FROM posts WHERE platform = ?1", platform)
    }

    fn ids(&self, query: &str, platform: &str) -> Result<HashSet<String>, CliError> {
        let mut st = self.conn.prepare(query).map_err(sql)?;
        let rows = st.query_map(params![platform], |r| r.get(0)).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    /// Whether this platform's snapshot for `hour` already worked.
    pub fn hour_done(&self, platform: &str, hour: &str) -> Result<bool, CliError> {
        self.conn
            .query_row(
                "SELECT 1 FROM runs WHERE platform = ?1 AND hour = ?2 AND state = 'ok' LIMIT 1",
                params![platform, hour],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
            .map_err(sql)
    }

    /// Store one platform's posts and their counts for `hour`. Counts already
    /// stored for that post and hour stay as they are.
    pub fn store_posts(&mut self, posts: &[Post], hour: &str, at: &str) -> Result<usize, CliError> {
        let tx = self.conn.transaction().map_err(sql)?;
        let mut stored = 0;
        for p in posts {
            let labels = (!p.labels.is_empty())
                .then(|| serde_json::to_string(&p.labels).unwrap_or_default());
            tx.execute(
                "INSERT INTO posts (platform, id, url, published_at, scheduled_at, kind, title, caption, visibility, labels, first_seen, last_seen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)
                 ON CONFLICT (platform, id) DO UPDATE SET
                   url = excluded.url, published_at = excluded.published_at, scheduled_at = excluded.scheduled_at,
                   kind = excluded.kind, title = excluded.title, caption = excluded.caption,
                   visibility = excluded.visibility, labels = excluded.labels, last_seen = excluded.last_seen",
                params![
                    p.platform, p.id, p.url, p.published_at, p.scheduled_at, p.kind, p.title, p.caption,
                    p.visibility, labels, at
                ],
            )
            .map_err(sql)?;
            let c = &p.counts;
            stored += tx
                .execute(
                    "INSERT OR IGNORE INTO counts (platform, post_id, hour, at, views, likes, comments, shares, saves)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        p.platform,
                        p.id,
                        hour,
                        at,
                        c.views.map(|n| n as i64),
                        c.likes.map(|n| n as i64),
                        c.comments.map(|n| n as i64),
                        c.shares.map(|n| n as i64),
                        c.saves.map(|n| n as i64)
                    ],
                )
                .map_err(sql)?;
        }
        tx.commit().map_err(sql)?;
        Ok(stored)
    }

    /// Store a platform's accounts and their counts for `hour`. A platform
    /// first read before it reported its account id kept its history under
    /// an empty id; with one account known, that history moves to it.
    pub fn store_accounts(
        &mut self,
        accounts: &[Account],
        hour: &str,
        at: &str,
    ) -> Result<(), CliError> {
        let tx = self.conn.transaction().map_err(sql)?;
        for a in accounts {
            tx.execute(
                "INSERT INTO accounts (platform, id, name, handle, url, last_seen) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (platform, id) DO UPDATE SET name = excluded.name, handle = excluded.handle,
                   url = excluded.url, last_seen = excluded.last_seen",
                params![a.platform, a.id, a.name, a.handle, a.url, at],
            )
            .map_err(sql)?;
            tx.execute(
                "INSERT OR IGNORE INTO account_counts (platform, account_id, hour, at, followers, following, posts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    a.platform,
                    a.id,
                    hour,
                    at,
                    a.followers.map(|n| n as i64),
                    a.following.map(|n| n as i64),
                    a.posts.map(|n| n as i64)
                ],
            )
            .map_err(sql)?;
        }
        if let [only] = accounts {
            if !only.id.is_empty() {
                tx.execute(
                    "UPDATE OR IGNORE account_counts SET account_id = ?2 WHERE platform = ?1 AND account_id = ''",
                    params![only.platform, only.id],
                )
                .map_err(sql)?;
                tx.execute(
                    "DELETE FROM accounts WHERE platform = ?1 AND id = ''",
                    params![only.platform],
                )
                .map_err(sql)?;
            }
        }
        tx.commit().map_err(sql)?;
        Ok(())
    }

    // Holds: a platform a scheduled run must not call until a person clears it.

    pub fn hold(&self, platform: &str) -> Result<Option<Hold>, CliError> {
        self.conn
            .query_row(
                "SELECT reason, since FROM holds WHERE platform = ?1",
                params![platform],
                |r| {
                    Ok(Hold {
                        reason: r.get(0)?,
                        since: r.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(sql)
    }

    pub fn set_hold(&self, platform: &str, reason: &str) -> Result<(), CliError> {
        self.conn
            .execute(
                "INSERT INTO holds (platform, reason, since) VALUES (?1, ?2, ?3)
                 ON CONFLICT (platform) DO UPDATE SET reason = excluded.reason",
                params![platform, reason, now()],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn clear_hold(&self, platform: &str) -> Result<bool, CliError> {
        Ok(self
            .conn
            .execute("DELETE FROM holds WHERE platform = ?1", params![platform])
            .map_err(sql)?
            > 0)
    }

    /// Claim a recheck of `platform` through `program` at `t`. When one
    /// through that program began less than `apart` ago, its time, and
    /// nothing is claimed. A time still to come (the clock was set back)
    /// does not count.
    pub fn begin_recheck(
        &self,
        platform: &str,
        program: &str,
        t: jiff::Timestamp,
        apart: jiff::SignedDuration,
    ) -> Result<Option<jiff::Timestamp>, CliError> {
        // One statement, so two rechecks at once cannot both claim it.
        let claimed = self
            .conn
            .execute(
                "INSERT INTO rechecks (platform, program, tried_at)
                 SELECT ?1, ?2, ?3 WHERE NOT EXISTS
                   (SELECT 1 FROM rechecks WHERE program = ?2 AND tried_at > ?4 AND tried_at <= ?3)
                 ON CONFLICT (platform) DO UPDATE SET program = excluded.program, tried_at = excluded.tried_at",
                params![platform, program, stamp(t), stamp(t - apart)],
            )
            .map_err(sql)?;
        if claimed > 0 {
            return Ok(None);
        }
        let last: Option<String> = self
            .conn
            .query_row(
                "SELECT MAX(tried_at) FROM rechecks WHERE program = ?1 AND tried_at <= ?2",
                params![program, stamp(t)],
                |r| r.get(0),
            )
            .map_err(sql)?;
        let last = last.unwrap_or_default();
        last.parse().map(Some).map_err(|e| {
            CliError::Other(format!(
                "the last recheck's time `{last}` cannot be read: {e}"
            ))
        })
    }

    /// The id of `platform`'s latest run, 0 with none.
    pub fn last_run(&self, platform: &str) -> Result<i64, CliError> {
        self.conn
            .query_row(
                "SELECT COALESCE(MAX(id), 0) FROM runs WHERE platform = ?1",
                params![platform],
                |r| r.get(0),
            )
            .map_err(sql)
    }

    /// Keep what a recheck found for `platform`, in place of its runs up to
    /// the id `run`: the latest when the recheck looked, so one recorded
    /// since outranks it.
    pub fn finish_recheck(
        &self,
        platform: &str,
        program: &str,
        run: i64,
        state: &str,
        detail: Option<&str>,
    ) -> Result<(), CliError> {
        self.conn
            .execute(
                "INSERT INTO rechecks (platform, program, at, state, detail, run)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (platform) DO UPDATE SET program = excluded.program, at = excluded.at,
                   state = excluded.state, detail = excluded.detail, run = excluded.run",
                params![platform, program, now(), state, detail, run],
            )
            .map_err(sql)?;
        Ok(())
    }

    /// The hour of the first scheduled run in `platform`'s latest unbroken
    /// run of `state`: when the stop it is in began. Runs that found it
    /// busy do not break it; none when its latest scheduled run is another.
    pub fn stopped_since(&self, platform: &str, state: &str) -> Result<Option<String>, CliError> {
        self.conn
            .query_row(
                "SELECT MIN(hour) FROM runs WHERE platform = ?1 AND scheduled = 1 AND state = ?2
                 AND id > COALESCE((SELECT MAX(id) FROM runs WHERE platform = ?1 AND scheduled = 1
                                    AND state NOT IN (?2, 'busy', 'unchecked')), 0)",
                params![platform, state],
                |r| r.get(0),
            )
            .map_err(sql)
    }

    /// Forget the binary allowed under `platform`, so a scheduled run calls
    /// it only after a person has run it interactively again.
    pub fn forget_binary(&self, platform: &str) -> Result<(), CliError> {
        self.conn
            .execute(
                "DELETE FROM binaries WHERE platform = ?1",
                params![platform],
            )
            .map_err(sql)?;
        Ok(())
    }

    /// Whether `build`, called as `path`, is the one accepted for this
    /// platform. Its hash decides; only when that could not be read does
    /// the file itself, unchanged since its hash was last read.
    pub fn known(&self, platform: &str, path: &str, build: &Build) -> Result<Known, CliError> {
        let row: Option<(String, Option<String>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT path, cdhash, file FROM binaries WHERE platform = ?1",
                params![platform],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(sql)?;
        let row = row.filter(|(p, ..)| p == path);
        Ok(match (&build.hash, row) {
            (Ok(hash), Some((_, kept, file))) if *hash == kept => {
                if file != build.file {
                    self.conn
                        .execute(
                            "UPDATE binaries SET file = ?2 WHERE platform = ?1",
                            params![platform, build.file],
                        )
                        .map_err(sql)?;
                }
                Known::Same
            }
            (Ok(_), _) => Known::Changed,
            (Err(_), Some((.., file))) if file.is_some() && file == build.file => Known::Same,
            (Err(why), _) => Known::Unread(why.clone()),
        })
    }

    /// Accept `build`, called as `path`, for this platform. One whose hash
    /// could not be read is not taken, and what was accepted stays.
    pub fn accept_build(&self, platform: &str, path: &str, build: &Build) -> Result<(), CliError> {
        let Ok(hash) = &build.hash else {
            return Ok(());
        };
        self.conn
            .execute(
                "INSERT INTO binaries (platform, path, cdhash, file, accepted_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (platform) DO UPDATE SET path = excluded.path, cdhash = excluded.cdhash,
                   file = excluded.file, accepted_at = excluded.accepted_at",
                params![platform, path, hash, build.file, now()],
            )
            .map_err(sql)?;
        Ok(())
    }

    /// How many scheduled runs in a row, the latest first, could not tell
    /// which build `platform`'s tool is. Busy runs and skips do not count.
    pub fn unchecked_runs(&self, platform: &str) -> Result<u32, CliError> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM runs WHERE platform = ?1 AND scheduled = 1
                 AND state IN ('unchecked', 'unverified')
                 AND id > COALESCE((SELECT MAX(id) FROM runs WHERE platform = ?1
                   AND state NOT IN ('unchecked', 'unverified', 'busy', 'skipped')), 0)",
                params![platform],
                |r| r.get(0),
            )
            .map_err(sql)
    }

    // Links: a post joined to a design by hand.

    pub fn link(
        &self,
        platform: &str,
        post_id: &str,
        design: Option<&str>,
    ) -> Result<(), CliError> {
        match design {
            Some(d) => self
                .conn
                .execute(
                    "INSERT INTO links (platform, post_id, design, at, source) VALUES (?1, ?2, ?3, ?4, 'hand')
                     ON CONFLICT (platform, post_id) DO UPDATE SET design = excluded.design, at = excluded.at, source = 'hand'",
                    params![platform, post_id, d, now()],
                )
                .map_err(sql)?,
            None => self
                .conn
                .execute("DELETE FROM links WHERE platform = ?1 AND post_id = ?2", params![platform, post_id])
                .map_err(sql)?,
        };
        Ok(())
    }

    /// Links made by hand, as `(platform, post, design)`.
    pub fn links(&self) -> Result<Vec<(String, String, String)>, CliError> {
        self.links_from("hand")
    }

    /// Links made by confirming a suggestion.
    pub fn suggested_links(&self) -> Result<Vec<(String, String, String)>, CliError> {
        self.links_from("suggested")
    }

    fn links_from(&self, source: &str) -> Result<Vec<(String, String, String)>, CliError> {
        let mut st = self
            .conn
            .prepare("SELECT platform, post_id, design FROM links WHERE source = ?1")
            .map_err(sql)?;
        let rows = st
            .query_map(params![source], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    /// Store confirmed suggestions in one transaction. A post that already
    /// has a link of either kind keeps it: such an item comes back unlinked,
    /// so a suggestion never replaces a link.
    pub fn link_suggestions<'a>(
        &self,
        items: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    ) -> Result<Vec<bool>, CliError> {
        let tx = self.conn.unchecked_transaction().map_err(sql)?;
        let at = now();
        let mut done = Vec::new();
        for (platform, post_id, design) in items {
            let n = tx
                .execute(
                    "INSERT INTO links (platform, post_id, design, at, source)
                     VALUES (?1, ?2, ?3, ?4, 'suggested')
                     ON CONFLICT (platform, post_id) DO NOTHING",
                    params![platform, post_id, design, at],
                )
                .map_err(sql)?;
            done.push(n == 1);
        }
        tx.commit().map_err(sql)?;
        Ok(done)
    }

    // Replies: every attempt, with the comment it answers.

    pub fn reply_started(&self, a: &ReplyAttempt) -> Result<i64, CliError> {
        self.conn
            .execute(
                "INSERT INTO replies (at, platform, post_id, comment_id, text, like_it, outcome)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'sending')",
                params![now(), a.platform, a.post_id, a.comment_id, a.text, a.like],
            )
            .map_err(sql)?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn reply_finished(
        &self,
        id: i64,
        outcome: &str,
        reply_id: Option<&str>,
        detail: &str,
    ) -> Result<(), CliError> {
        self.conn
            .execute(
                "UPDATE replies SET outcome = ?2, reply_id = ?3, detail = ?4, finished_at = ?5 WHERE id = ?1",
                params![id, outcome, reply_id, detail, now()],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn reply_log(&self, limit: u32) -> Result<Vec<ReplyRow>, CliError> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id, at, platform, post_id, comment_id, text, like_it, outcome, reply_id, detail
                 FROM replies ORDER BY id DESC LIMIT ?1",
            )
            .map_err(sql)?;
        let rows = st
            .query_map(params![limit], |r| {
                Ok(ReplyRow {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    platform: r.get(2)?,
                    post_id: r.get(3)?,
                    comment_id: r.get(4)?,
                    text: r.get(5)?,
                    like: r.get::<_, i64>(6)? != 0,
                    outcome: r.get(7)?,
                    reply_id: r.get(8)?,
                    detail: r.get(9)?,
                })
            })
            .map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    /// Earlier attempts on this comment that sent, or may have sent, a reply.
    pub fn earlier_attempts(
        &self,
        platform: &str,
        comment_id: &str,
    ) -> Result<Vec<ReplyRow>, CliError> {
        Ok(self
            .reply_log(1000)?
            .into_iter()
            .filter(|r| r.platform == platform && r.comment_id == comment_id)
            .filter(|r| matches!(r.outcome.as_str(), "sent" | "unknown" | "sending"))
            .collect())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Hold {
    pub reason: String,
    pub since: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunRecord {
    pub platform: String,
    pub hour: String,
    pub started_at: String,
    pub finished_at: String,
    /// `ok`, `signin` (the sign-in needs renewing), `blocked` (the platform
    /// has blocked the app), `held` (waits for a person), `unavailable` (no `social/v1`, or output that does not
    /// match), `missing` (not installed), `busy`, `failed`, `unchecked` or
    /// `unverified` (`snapshot.rs`).
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub posts: Option<i64>,
    pub scheduled: bool,
}

#[derive(Debug, Clone)]
pub struct ReplyAttempt {
    pub platform: String,
    pub post_id: String,
    pub comment_id: String,
    pub text: String,
    pub like: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReplyRow {
    pub id: i64,
    pub at: String,
    pub platform: String,
    pub post_id: String,
    pub comment_id: String,
    pub text: String,
    pub like: bool,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

pub fn sql(e: rusqlite::Error) -> CliError {
    CliError::Other(format!("database: {e}"))
}

fn db_err(path: &Path, e: rusqlite::Error) -> CliError {
    CliError::Other(format!("cannot open {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pk_cli_social::platform;

    fn post(id: &str, views: Option<u64>) -> Post {
        let mut p = Post::new(platform::DIVOOM, id);
        p.counts.views = views;
        p
    }

    #[test]
    fn a_new_store_is_at_the_current_schema_in_wal_mode() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        assert_eq!(s.version().unwrap(), SCHEMA_VERSION);
        let mode: String = s
            .conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        drop(s);
        Store::open(d.path()).unwrap();
    }

    #[test]
    fn a_newer_schema_is_refused_not_rewritten() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        s.conn
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        drop(s);
        assert!(Store::open(d.path()).is_err());
    }

    #[test]
    fn a_schema_5_store_gains_the_rechecks_and_keeps_its_runs() {
        let d = tempfile::tempdir().unwrap();
        let conn = Connection::open(paths::database(d.path())).unwrap();
        for m in &MIGRATIONS[..5] {
            conn.execute_batch(m).unwrap();
        }
        conn.pragma_update(None, "user_version", 5).unwrap();
        conn.execute(
            "INSERT INTO runs (platform, hour, started_at, finished_at, state)
             VALUES ('threads', 'h', 'a', 'b', 'blocked')",
            [],
        )
        .unwrap();
        drop(conn);
        let s = Store::open(d.path()).unwrap();
        assert_eq!(s.version().unwrap(), SCHEMA_VERSION);
        let run = s.last_run("threads").unwrap();
        assert_eq!((run, s.last_run("facebook").unwrap()), (1, 0));
        s.finish_recheck("threads", "meta", run, "ok", None)
            .unwrap();
    }

    #[test]
    fn a_build_is_known_by_its_hash_and_by_its_file_only_when_that_cannot_be_read() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let build = |hash: Result<Option<&str>, &str>, file: Option<&str>| Build {
            hash: hash.map(|h| h.map(String::from)).map_err(String::from),
            file: file.map(String::from),
        };
        let known = |b: &Build| s.known("threads", "/bin/meta", b).unwrap();
        let unread = Known::Unread("slow".into());
        let a = build(Ok(Some("aaa")), Some("1"));
        let slow = build(Err("slow"), Some("1"));
        assert_eq!(known(&a), Known::Changed, "none accepted yet");
        assert_eq!(known(&slow), unread);

        // One whose hash was not read is never accepted.
        s.accept_build("threads", "/bin/meta", &slow).unwrap();
        assert_eq!(known(&slow), unread);

        s.accept_build("threads", "/bin/meta", &a).unwrap();
        assert_eq!(known(&a), Known::Same);
        assert_eq!(known(&slow), Known::Same, "the same file");
        assert_eq!(known(&build(Err("slow"), Some("2"))), unread);
        assert_eq!(known(&build(Err("slow"), None)), unread);
        // A hash that was read decides, whatever the file says.
        assert_eq!(known(&build(Ok(Some("bbb")), Some("1"))), Known::Changed);
        assert_eq!(known(&build(Ok(None), Some("1"))), Known::Changed);
        assert_eq!(
            s.known("threads", "/bin/meta --profile x", &slow).unwrap(),
            unread,
            "called another way"
        );

        // The same build in a new file (or a row from before files were
        // kept): its hash says so once, and the file is known from then on.
        assert_eq!(known(&build(Ok(Some("aaa")), Some("3"))), Known::Same);
        assert_eq!(known(&build(Err("slow"), Some("3"))), Known::Same);
        assert_eq!(known(&slow), unread);
        s.accept_build("threads", "/bin/meta", &build(Err("slow"), Some("9")))
            .unwrap();
        assert_eq!(known(&a), Known::Same, "what was accepted stays");
    }

    #[test]
    fn a_recheck_is_claimed_once_in_a_while_per_program() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let t: jiff::Timestamp = "2001-01-01T12:00:00Z".parse().unwrap();
        let min = jiff::SignedDuration::from_mins;
        let claim = |platform, program, at| s.begin_recheck(platform, program, at, min(5)).unwrap();
        assert_eq!(claim("threads", "meta", t), None);
        assert_eq!(claim("threads", "meta", t + min(4)), Some(t));
        assert_eq!(claim("facebook", "meta", t + min(4)), Some(t));
        assert_eq!(claim("youtube", "youtube", t + min(4)), None);
        assert_eq!(claim("facebook", "meta", t + min(5)), None);
        // The clock was set back: a time still to come holds nothing up.
        assert_eq!(claim("threads", "meta", t - min(60)), None);
    }

    #[test]
    fn one_snapshot_per_post_and_hour() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Store::open(d.path()).unwrap();
        let h = "2026-12-09T14:00:00Z";
        assert_eq!(
            s.store_posts(
                &[post("1", Some(5)), post("2", None)],
                h,
                "2026-12-09T14:07:00Z"
            )
            .unwrap(),
            2
        );
        assert_eq!(
            s.store_posts(&[post("1", Some(9))], h, "2026-12-09T14:40:00Z")
                .unwrap(),
            0
        );
        let (v, n): (Option<i64>, i64) = s
            .conn
            .query_row(
                "SELECT views, (SELECT COUNT(*) FROM counts) FROM counts WHERE post_id = '1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((v, n), (Some(5), 2));
        let unreported: Option<i64> = s
            .conn
            .query_row("SELECT views FROM counts WHERE post_id = '2'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(unreported, None, "not reported stays null, never 0");
    }

    #[test]
    fn follower_history_kept_before_the_id_was_known_joins_the_account() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Store::open(d.path()).unwrap();
        let mut anon = Account::new(platform::DIVOOM, "", "Divoom");
        anon.followers = Some(10);
        s.store_accounts(&[anon], "2026-12-09T14:00:00Z", "t")
            .unwrap();
        let mut known = Account::new(platform::DIVOOM, "42", "Studio");
        known.followers = Some(11);
        s.store_accounts(&[known], "2026-12-09T15:00:00Z", "t")
            .unwrap();
        let ids: Vec<String> = s
            .conn
            .prepare("SELECT DISTINCT account_id FROM account_counts")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(ids, ["42"]);
    }

    #[test]
    fn the_newest_few_copies_of_a_kind_stay() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        for n in 1..=7 {
            s.copy_to(&format!("manual-{n}")).unwrap();
        }
        s.copy_to("before-restore-1").unwrap();
        s.daily_backup().unwrap();
        prune(d.path(), "manual");
        let there = |n: &str| paths::backups(d.path()).join(n).exists();
        assert!(!there("portal-manual-2.db") && there("portal-manual-3.db"));
        assert!(there("portal-before-restore-1.db"));
        assert_eq!(daily_backups(d.path()).len(), 1);
    }

    #[test]
    fn backups_are_daily_copies() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let first = s.daily_backup().unwrap();
        assert!(first.as_ref().is_some_and(|p| p.exists()));
        assert!(s.daily_backup().unwrap().is_none(), "one a day");
    }

    #[test]
    fn a_stop_began_with_the_first_scheduled_run_since_another_state() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let run = |hour: &str, state: &str, scheduled: bool| {
            s.record_run(&RunRecord {
                platform: "youtube".into(),
                hour: hour.into(),
                started_at: hour.into(),
                finished_at: hour.into(),
                state: state.into(),
                detail: None,
                cli_version: None,
                mode: None,
                posts: None,
                scheduled,
            })
            .unwrap()
        };
        run("2026-01-01T00:00:00Z", "failed", true);
        run("2026-01-01T01:00:00Z", "ok", true);
        run("2026-01-01T02:00:00Z", "failed", true);
        run("2026-01-01T03:00:00Z", "ok", false);
        run("2026-01-01T03:00:00Z", "busy", true);
        run("2026-01-01T04:00:00Z", "failed", true);
        assert_eq!(
            s.stopped_since("youtube", "failed").unwrap().as_deref(),
            Some("2026-01-01T02:00:00Z"),
            "an interactive run or a busy one does not break it"
        );
        assert_eq!(s.stopped_since("youtube", "blocked").unwrap(), None);
    }

    #[test]
    fn holds_and_links_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        s.set_hold("tiktok", "new build").unwrap();
        assert_eq!(s.hold("tiktok").unwrap().unwrap().reason, "new build");
        assert!(s.clear_hold("tiktok").unwrap());
        assert!(s.hold("tiktok").unwrap().is_none());
        s.link("youtube", "v1", Some("snow-globe")).unwrap();
        assert_eq!(
            s.links().unwrap(),
            [("youtube".into(), "v1".into(), "snow-globe".into())]
        );
        s.link("youtube", "v1", None).unwrap();
        assert!(s.links().unwrap().is_empty());
    }
}
