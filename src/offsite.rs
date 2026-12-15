//! A copy of the store off this computer, and the way back. The hourly
//! upload sends the newest daily backup, gzipped, to a folder on the
//! owner's Drive (`backup_drive`) once it is new, checks the md5 Drive
//! holds, and keeps the newest [`KEEP`]. `backup restore` puts one back.
//!
//! The history of counts exists nowhere else, so nothing here may trade a
//! good copy for a worse one: a damaged backup is not uploaded, the oldest
//! copies go only after the new one is checked, and a folder that holds
//! copies this store did not make is left alone until a person says so (a
//! new computer's empty store would otherwise push the history out).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use pk_cli_core::CliError;
use pk_cli_drive::google::{md5_file, Drive, DriveCli, DriveSpec};
use pk_cli_drive::{private_temp_dir, RemoteStore};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::Config;
use crate::kept;
use crate::paths;
use crate::runner::FileLock;
use crate::store::{self, Store, SCHEMA_VERSION};

/// How many copies stay on Drive. Older ones go to its trash, which keeps
/// them 30 days more.
pub const KEEP: usize = 7;
const SCHEMA: &str = "creator-portal-offsite/v1";
/// Uploads that fail this long are a stop; before, the next hour may do.
const FAILING: SignedDuration = SignedDuration::from_hours(24);
/// A newest daily backup this many days old means none is being made.
const OLD_DAYS: i32 = 2;
/// Makes a copy by hand, and says why none is made.
pub const UPLOAD: &str = "creator-portal backup upload";

/// The last good copy and the last try.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Copied {
    /// The folder this store's copies go to (`backup_drive` as it was).
    pub folder: Option<String>,
    /// The last good copy's name on Drive, its size and md5 there, and when
    /// that was checked.
    pub file: Option<String>,
    pub bytes: Option<u64>,
    pub md5: Option<String>,
    pub last_ok: Option<String>,
    /// The md5 of the backup it was made of.
    source: Option<String>,
    pub last_try: Option<String>,
    /// The folder the last failed try was for.
    pub tried: Option<String>,
    /// Why the last try failed, and since when every try has.
    pub problem: Option<String>,
    pub failing_since: Option<String>,
}

impl Copied {
    /// Whether it says what became of the copies in `folder`. A first try
    /// that failed names it in `tried` alone, and has made no copy there.
    fn is_of(&self, folder: &str) -> bool {
        self.folder.as_deref().or(self.tried.as_deref()) == Some(folder)
    }
}

fn record(data: &Path) -> PathBuf {
    data.join("offsite.json")
}

pub fn status(data: &Path) -> Copied {
    kept::read(&record(data), "/schema", SCHEMA, "upload again")
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v["last"].clone()).ok())
        .unwrap_or_default()
}

fn keep(data: &Path, last: &Copied) -> Result<(), CliError> {
    kept::write(&record(data), &json!({"schema": SCHEMA, "last": last}))
}

/// What the Health card shows.
#[derive(Debug, Clone, Serialize)]
pub struct Shown {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_ok: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Every upload has failed for a day.
    #[serde(skip)]
    pub stopped: bool,
}

/// The copy's standing; none when `backup_drive` is not set.
pub fn shown(cfg: &Config, data: &Path, now: Timestamp) -> Option<Shown> {
    let folder = cfg.backup_drive.as_ref()?;
    let last = status(data);
    // Copies in a folder no longer used are not this one's.
    let last = Some(last).filter(|l| l.is_of(folder)).unwrap_or_default();
    let since = last.failing_since.as_deref().and_then(|t| t.parse().ok());
    Some(Shown {
        stopped: since.is_some_and(|t: Timestamp| now.duration_since(t) >= FAILING),
        last_ok: last.last_ok,
        file: last.file,
        bytes: last.bytes,
        problem: last.problem,
    })
}

/// A copy's name on Drive for a daily backup's, and whether a name is one.
/// Nothing else in the folder is ever touched.
fn remote_name(local: &Path) -> Option<String> {
    Some(format!("{}.gz", local.file_name()?.to_str()?))
}

fn is_copy(name: &str) -> bool {
    name.strip_suffix(".gz").is_some_and(store::is_daily)
}

fn other(what: &Path, e: impl std::fmt::Display) -> CliError {
    CliError::Other(format!("{}: {e}", what.display()))
}

/// What a backup holds, after checking that it is whole and this version's
/// to read.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Holds {
    pub schema: i64,
    pub posts: i64,
    pub counts: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_hour: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_hour: Option<String>,
}

pub fn inspect(db: &Path) -> Result<Holds, CliError> {
    let bad = |e: rusqlite::Error| other(db, format!("not a whole copy of the store: {e}"));
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(bad)?;
    let check: String = conn
        .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
        .map_err(bad)?;
    if check != "ok" {
        return Err(other(db, format!("damaged: {check}")));
    }
    let schema: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(bad)?;
    if schema > SCHEMA_VERSION {
        return Err(other(
            db,
            format!("at schema {schema}, newer than this creator-portal knows ({SCHEMA_VERSION}); install the newest one"),
        ));
    }
    if schema < 1 {
        return Err(other(db, "not a creator-portal store"));
    }
    conn.query_row(
        "SELECT (SELECT COUNT(*) FROM posts), COUNT(*), MIN(hour), MAX(hour) FROM counts",
        [],
        |r| {
            Ok(Holds {
                schema,
                posts: r.get(0)?,
                counts: r.get(1)?,
                first_hour: r.get(2)?,
                last_hour: r.get(3)?,
            })
        },
    )
    .map_err(bad)
}

fn not_set() -> CliError {
    CliError::Usage("no Drive folder is set for the store's backups".into()).with_remedy(
        "make one with `creator-portal drive folder create \"Creator portal backups\"`, then `creator-portal config set backup_drive <the gdrive: address it prints>`",
    )
}

/// The folder, once it is sure that only its owner can open it.
fn private_folder(drive: &Drive) -> Result<(), CliError> {
    let sharing = drive
        .permissions("")?
        .ok_or_else(|| CliError::NotFound("the Drive folder for backups is not there".into()))?;
    if sharing.permissions.iter().any(|p| p.role != "owner") {
        return Err(CliError::Usage(
            "the Drive folder for backups is shared, and the store is private: nothing was uploaded".into(),
        )
        .with_remedy("stop sharing it in Google Drive, or set backup_drive to another folder"));
    }
    Ok(())
}

/// Upload the newest daily backup, unless Drive already has it. `adopt`: go
/// on in a folder that holds copies this store did not make.
pub fn upload(
    cfg: &Config,
    data: &Path,
    adopt: bool,
    connect: impl FnOnce() -> Result<DriveCli, CliError>,
) -> Result<Copied, CliError> {
    let folder = cfg.backup_drive.clone().ok_or_else(not_set)?;
    let spec = DriveSpec::parse(&folder)?;
    let _one = lock(data)?;
    // What became of another folder says nothing of this one.
    let before = Some(status(data))
        .filter(|b| b.is_of(&folder))
        .unwrap_or_default();
    let now = store::now();
    let done = send(&spec, &folder, data, &before, adopt, connect);
    let last = match &done {
        Ok(None) => return Ok(before),
        Ok(Some(copied)) => Copied {
            last_ok: Some(now.clone()),
            last_try: Some(now),
            ..copied.clone()
        },
        Err(e) => Copied {
            last_try: Some(now.clone()),
            problem: Some(e.to_string()),
            failing_since: before.failing_since.clone().or(Some(now)),
            tried: Some(folder),
            ..before
        },
    };
    let noted = keep(data, &last);
    done.and(noted).map(|()| last)
}

fn lock(data: &Path) -> Result<FileLock, CliError> {
    FileLock::acquire(data, "_offsite", Duration::from_secs(1))?.ok_or_else(|| {
        CliError::Other("another run is copying or restoring the store; try again later".into())
    })
}

/// `None`: Drive has the newest one already.
fn send(
    spec: &DriveSpec,
    folder: &str,
    data: &Path,
    before: &Copied,
    adopt: bool,
    connect: impl FnOnce() -> Result<DriveCli, CliError>,
) -> Result<Option<Copied>, CliError> {
    let newest = store::daily_backups(data)
        .pop()
        .ok_or_else(|| CliError::NotFound("no daily backup yet; a snapshot makes one".into()))?;
    let name = remote_name(&newest).expect("daily_backups gives only names that are UTF-8");
    let oldest_fine = (Timestamp::now() - SignedDuration::from_hours(24 * i64::from(OLD_DAYS)))
        .strftime("portal-%Y-%m-%d.db.gz")
        .to_string();
    if name < oldest_fine {
        return Err(CliError::Other(format!(
            "the newest daily backup is {}: no newer one is being made",
            newest.display()
        )));
    }
    let source = md5_file(&newest)?;
    let ours = before.folder.as_deref() == Some(folder);
    if ours
        && before.problem.is_none()
        && before.file.as_ref() == Some(&name)
        && before.source.as_ref() == Some(&source)
    {
        return Ok(None);
    }
    inspect(&newest)?;

    let drive = connect()?.drive(spec)?;
    private_folder(&drive)?;
    let there = drive.list_here("")?;
    if !ours && !adopt && there.iter().any(|f| is_copy(&f.rel)) {
        return Err(CliError::Usage(
            "the Drive folder holds copies this store did not make, and they would be replaced: nothing was uploaded".into(),
        )
        .with_remedy(format!(
            "put the newest back with `creator-portal backup restore --drive`, or, to go on with this computer's store, `{UPLOAD} --adopt`"
        )));
    }

    let dir = private_temp_dir("creator-portal-offsite")?;
    let packed = dir.path().join(&name);
    pack(&newest, &packed)?;
    let md5 = md5_file(&packed)?;
    let bytes = std::fs::metadata(&packed)
        .map_err(|e| other(&packed, e))?
        .len();
    drive.copy_in(&packed, &name)?;

    let mut copies = drive.list_here("")?;
    copies.retain(|f| is_copy(&f.rel));
    let held = copies.iter().find(|f| f.rel == name);
    if held.and_then(|f| f.md5.as_ref()) != Some(&md5) {
        return Err(CliError::Upstream(format!(
            "{name} on Drive is not what was uploaded (its md5 differs); no older copy was removed"
        )));
    }
    // Sorted by name, so by day: the oldest first.
    let extra = copies.len().saturating_sub(KEEP);
    for f in copies.iter().take(extra).filter(|f| f.rel != name) {
        // The new copy is good whatever comes of this; the next one tries
        // again.
        if let Err(e) = drive.delete_file(&f.rel) {
            eprintln!("warning: the old backup {} stays on Drive: {e}", f.rel);
        }
    }
    Ok(Some(Copied {
        folder: Some(folder.to_string()),
        file: Some(name),
        bytes: Some(bytes),
        md5: Some(md5),
        source: Some(source),
        ..Copied::default()
    }))
}

fn pack(from: &Path, to: &Path) -> Result<(), CliError> {
    let mut input = std::fs::File::open(from).map_err(|e| other(from, e))?;
    let out = std::fs::File::create(to).map_err(|e| other(to, e))?;
    let mut gz = flate2::write::GzEncoder::new(out, flate2::Compression::default());
    std::io::copy(&mut input, &mut gz)
        .and_then(|_| gz.finish())
        .map(|_| ())
        .map_err(|e| other(to, e))
}

/// `from`, gunzipped if it is gzip, as `to`.
fn unpack(from: &Path, to: &Path) -> Result<(), CliError> {
    let mut input = std::fs::File::open(from).map_err(|e| other(from, e))?;
    let mut magic = Vec::new();
    input
        .by_ref()
        .take(2)
        .read_to_end(&mut magic)
        .map_err(|e| other(from, e))?;
    let whole = std::io::Cursor::new(magic.clone()).chain(input);
    let mut read: Box<dyn Read> = if magic == [0x1f, 0x8b] {
        Box::new(flate2::read::GzDecoder::new(whole))
    } else {
        Box::new(whole)
    };
    let mut out = std::fs::File::create(to).map_err(|e| other(to, e))?;
    std::io::copy(&mut read, &mut out)
        .map(|_| ())
        .map_err(|e| other(from, e))
}

/// Where a restore comes from.
pub enum From<'a> {
    /// A backup on this computer, gzipped or not.
    File(&'a Path),
    /// The copy of that day (`YYYY-MM-DD`) on Drive, or the newest.
    Drive(Option<&'a str>),
}

/// A backup fetched, checked and ready to be put back.
pub struct Ready {
    dir: pk_cli_drive::TempDir,
    pub name: String,
    pub holds: Holds,
    /// The Drive folder it came from.
    folder: Option<String>,
}

pub fn fetch(
    cfg: &Config,
    from: &From,
    connect: impl FnOnce() -> Result<DriveCli, CliError>,
) -> Result<Ready, CliError> {
    let dir = private_temp_dir("creator-portal-restore")?;
    let db = paths::database(dir.path());
    let (name, folder) = match from {
        From::File(p) => {
            unpack(p, &db)?;
            (p.display().to_string(), None)
        }
        From::Drive(day) => {
            let folder = cfg.backup_drive.clone().ok_or_else(not_set)?;
            let drive = connect()?.drive(&DriveSpec::parse(&folder)?)?;
            let mut copies = drive.list_here("")?;
            copies.retain(|f| is_copy(&f.rel));
            let found = match day {
                Some(d) => copies
                    .into_iter()
                    .find(|f| f.rel == format!("portal-{d}.db.gz")),
                None => copies.pop(),
            };
            let copy = found.ok_or_else(|| {
                CliError::NotFound(match day {
                    Some(d) => format!("no copy of {d} in {folder}"),
                    None => format!("no copy of the store in {folder}"),
                })
            })?;
            let packed = dir.path().join("copy.gz");
            drive.copy_out(&copy.rel, &packed)?;
            if copy.md5.as_deref() != Some(md5_file(&packed)?.as_str()) {
                return Err(CliError::Upstream(format!(
                    "{} did not arrive as Drive holds it (its md5 differs); try again",
                    copy.rel
                )));
            }
            unpack(&packed, &db)?;
            (copy.rel, Some(folder))
        }
    };
    let holds = inspect(&db)?;
    Ok(Ready {
        dir,
        name,
        holds,
        folder,
    })
}

#[derive(Debug, Serialize)]
pub struct Restored {
    pub from: String,
    pub holds: Holds,
    /// The store as it was, or its damaged file set aside.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

/// Put a fetched backup in place of the store. What was there is kept
/// first. Other processes with the store open (the page's server) see the
/// restored one at once: it is written through SQLite, in one transaction.
pub fn restore(data: &Path, ready: &Ready) -> Result<Restored, CliError> {
    paths::ensure_private_dir(data)?;
    let _one = lock(data)?;
    let at = store::now().replace(':', "");
    let live = paths::database(data);
    let mut before = None;
    if live.exists() && damaged(&live)? {
        let aside = data.join(format!("portal-damaged-{at}.db"));
        for end in ["", "-wal", "-shm"] {
            let part = |p: &Path| PathBuf::from(format!("{}{end}", p.display()));
            if part(&live).exists() {
                std::fs::rename(part(&live), part(&aside)).map_err(|e| other(&live, e))?;
            }
        }
        before = Some(aside);
    }
    let had = live.exists();
    let mut store = Store::open(data)?;
    if had {
        before = Some(store.copy_to(&format!("before-restore-{at}"))?);
    }

    // Opened as a store of its own, the copy is brought to this schema
    // there. Which builds may run unattended and which platforms wait for a
    // person are this computer's, never the copy's: on another one, the
    // Keychain would ask. Every reply tried here stays on record too, or
    // one sent since the copy was made could be sent again.
    let copy = Store::open(ready.dir.path())?;
    copy.conn
        .execute("ATTACH ?1 AS here", [live.to_string_lossy()])
        .and_then(|_| {
            copy.conn.execute_batch(
                "BEGIN;
                 DELETE FROM main.binaries;
                 INSERT INTO main.binaries (platform, path, cdhash, accepted_at, file)
                   SELECT platform, path, cdhash, accepted_at, file FROM here.binaries;
                 DELETE FROM main.holds;
                 INSERT INTO main.holds (platform, reason, since)
                   SELECT platform, reason, since FROM here.holds;
                 DELETE FROM main.replies WHERE EXISTS
                   (SELECT 1 FROM here.replies h WHERE h.at = main.replies.at
                    AND h.platform = main.replies.platform AND h.comment_id = main.replies.comment_id);
                 INSERT INTO main.replies (at, platform, post_id, comment_id, text, like_it, outcome, reply_id, detail, finished_at)
                   SELECT at, platform, post_id, comment_id, text, like_it, outcome, reply_id, detail, finished_at
                   FROM here.replies ORDER BY id;
                 COMMIT; DETACH here;",
            )
        })
        .map_err(|e| other(&live, e))?;
    write_over(&copy.conn, &mut store.conn).map_err(|e| other(&live, e))?;

    // Today's backup is of the store just replaced: one of the restored
    // store takes its place, for the next upload.
    let today = paths::backups(data).join(store::daily_name(Timestamp::now()));
    if today.exists() {
        let aside = today.with_file_name(format!("portal-replaced-{at}.db"));
        std::fs::rename(&today, aside).map_err(|e| other(&today, e))?;
    }
    // Not the `before-restore` ones: after several restores in a row, the
    // first alone holds the newest readings.
    store::prune(data, "replaced");
    store.daily_backup()?;
    // The folder's copies are this store's now.
    if let Some(folder) = &ready.folder {
        let last = Copied {
            folder: Some(folder.clone()),
            ..Copied::default()
        };
        keep(data, &last)?;
    }
    Ok(Restored {
        from: ready.name.clone(),
        holds: ready.holds.clone(),
        before: before.map(|p| p.display().to_string()),
    })
}

/// Whether the store's file is one SQLite cannot use. Any other trouble
/// (a lock, no permission) is an error: the file may be good.
fn damaged(db: &Path) -> Result<bool, CliError> {
    let look = || -> rusqlite::Result<String> {
        let conn = Connection::open(db)?;
        conn.busy_timeout(Duration::from_secs(10))?;
        conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
    };
    match look() {
        Ok(said) => Ok(said != "ok"),
        Err(e) => match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => Ok(true),
            _ => Err(other(db, e)),
        },
    }
}

/// Every page of `from` over `to`, waiting up to 20 s for a writer to end.
fn write_over(from: &Connection, to: &mut Connection) -> rusqlite::Result<()> {
    use rusqlite::backup::{Backup, StepResult};
    let b = Backup::new(from, to)?;
    for _ in 0..200 {
        match b.step(-1)? {
            StepResult::Done => return Ok(()),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    Err(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
        Some("another program kept the store busy; nothing was changed".into()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::publish::tests::Fake;
    use pk_cli_drive::google::fake::{When, ROOT_ID};

    struct Mac {
        dir: tempfile::TempDir,
        cfg: Config,
    }

    /// A data directory whose Drive folder is the fake's root.
    fn mac() -> Mac {
        let mut cfg = Config::default();
        let spec = format!("gdrive:{}/{ROOT_ID}", crate::publish::PROFILE);
        cfg.set("backup_drive", &spec).unwrap();
        Mac {
            dir: tempfile::tempdir().unwrap(),
            cfg,
        }
    }

    impl Mac {
        fn data(&self) -> &Path {
            self.dir.path()
        }

        fn store(&self) -> Store {
            Store::open(self.data()).unwrap()
        }

        fn count(&self, hour: &str, views: i64) {
            self.store()
                .conn
                .execute(
                    "INSERT INTO counts (platform, post_id, hour, at, views) VALUES ('youtube', 'v', ?1, ?1, ?2)",
                    rusqlite::params![hour, views],
                )
                .unwrap();
        }

        fn views(&self) -> Vec<i64> {
            let s = self.store();
            let mut q = s
                .conn
                .prepare("SELECT views FROM counts ORDER BY hour")
                .unwrap();
            let rows = q.query_map([], |r| r.get(0)).unwrap();
            rows.map(Result::unwrap).collect()
        }

        fn upload(&self, f: &Fake) -> Result<Copied, CliError> {
            upload(&self.cfg, self.data(), false, || Ok(f.cli()))
        }

        fn restore(&self, f: &Fake, day: Option<&str>) -> Result<Restored, CliError> {
            let ready = fetch(&self.cfg, &From::Drive(day), || Ok(f.cli()))?;
            restore(self.data(), &ready)
        }
    }

    fn today() -> String {
        format!("{}.gz", store::daily_name(Timestamp::now()))
    }

    #[test]
    fn a_new_computer_gets_the_history_back_and_goes_on_from_it() {
        let f = Fake::signed_in();
        let old = mac();
        old.count("2001-01-01T00:00:00Z", 10);
        old.count("2001-01-01T01:00:00Z", 20);
        let build = crate::runner::Build {
            hash: Ok(Some("aaa".into())),
            file: None,
        };
        old.store()
            .accept_build("youtube", "/bin/yt", &build)
            .unwrap();
        old.store().daily_backup().unwrap();
        let sent = old.upload(&f).unwrap();
        assert_eq!(sent.file, Some(today()));
        assert!(sent.last_ok.is_some() && sent.problem.is_none());
        f.drive.clear_requests();
        assert_eq!(old.upload(&f).unwrap(), sent);
        assert!(f.drive.requests().is_empty(), "nothing new, nothing asked");

        // The new one's own store, a day old and nearly empty, never
        // replaces the history.
        let new = mac();
        new.count("2001-02-01T00:00:00Z", 1);
        new.store().daily_backup().unwrap();
        let e = new.upload(&f).unwrap_err();
        assert!(e.to_string().contains("did not make"), "{e}");
        let held = f.drive.content(&today()).unwrap();

        // With a server's connection open on it all the while.
        let open = new.store();
        let r = new.restore(&f, None).unwrap();
        assert_eq!((r.holds.counts, r.holds.schema), (2, SCHEMA_VERSION));
        let seen: i64 = open
            .conn
            .query_row("SELECT COUNT(*) FROM counts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(seen, 2);
        assert_eq!(new.views(), [10, 20]);
        assert_eq!(inspect(Path::new(&r.before.unwrap())).unwrap().counts, 1);
        assert_eq!(
            new.store().known("youtube", "/bin/yt", &build).unwrap(),
            store::Known::Changed,
            "the other computer's builds are not allowed here"
        );

        new.count("2001-01-01T02:00:00Z", 30);
        new.upload(&f).unwrap();
        assert_ne!(
            f.drive.content(&today()).unwrap(),
            held,
            "its own copy goes up from then on"
        );
        assert_eq!(old.views(), [10, 20]);
        let again = mac();
        again.restore(&f, None).unwrap();
        assert_eq!(
            again.views(),
            [10, 20],
            "today's backup was made at the restore"
        );
    }

    #[test]
    fn a_week_of_copies_stays_and_nothing_else_is_touched() {
        let f = Fake::signed_in();
        let m = mac();
        m.store().daily_backup().unwrap();
        for d in 1..=9 {
            let name = format!("portal-2001-01-0{d}.db.gz");
            f.drive.add_file(ROOT_ID, &name, b"old");
        }
        f.drive.add_file(ROOT_ID, "holiday.jpg", b"theirs");
        assert!(m.upload(&f).is_err(), "copies it did not make");
        upload(&m.cfg, m.data(), true, || Ok(f.cli())).unwrap();
        let there = |n: &str| f.drive.count("", n);
        assert_eq!(there("portal-2001-01-03.db.gz"), 0);
        assert_eq!(there("portal-2001-01-04.db.gz"), 1);
        assert_eq!(there(&today()) + there("holiday.jpg"), 2);
    }

    #[test]
    fn a_shared_folder_and_a_damaged_backup_get_no_upload() {
        let f = Fake::signed_in();
        let m = mac();
        m.store().daily_backup().unwrap();
        f.drive.share(ROOT_ID, "anyone", "reader", "");
        let e = m.upload(&f).unwrap_err();
        assert!(e.to_string().contains("is shared"), "{e}");
        assert_eq!(f.drive.count("", &today()), 0);

        let f = Fake::signed_in();
        let backup = store::daily_backups(m.data()).pop().unwrap();
        std::fs::write(&backup, b"not a database, whatever its name says").unwrap();
        assert!(m.upload(&f).is_err());
        assert_eq!(f.drive.count("", &today()), 0);
    }

    #[test]
    fn a_copy_drive_does_not_hold_whole_removes_none_and_is_not_restored() {
        let f = Fake::signed_in();
        let m = mac();
        m.store().daily_backup().unwrap();
        for d in 1..=9 {
            f.drive
                .add_file(ROOT_ID, &format!("portal-2001-01-0{d}.db.gz"), b"old");
        }
        f.drive.corrupt_md5_next(50);
        let e = upload(&m.cfg, m.data(), true, || Ok(f.cli())).unwrap_err();
        // The library's own check, before this module's.
        assert!(e.to_string().contains("after the upload"), "{e}");
        let s = status(m.data());
        assert!(s.last_ok.is_none() && s.problem.is_some() && s.failing_since.is_some());
        assert_eq!(f.drive.count("", "portal-2001-01-01.db.gz"), 1);

        let f = Fake::signed_in();
        m.upload(&f).unwrap();
        m.count("2001-01-01T00:00:00Z", 10);
        f.drive
            .damage_next_download(&f.drive.find(&today()).unwrap());
        let e = m.restore(&f, None).unwrap_err();
        assert!(e.to_string().contains("md5"), "{e}");
        assert_eq!(m.views(), [10], "nothing was put in place");
    }

    #[test]
    fn a_day_can_be_named_and_an_old_copy_that_will_not_go_fails_nothing() {
        let f = Fake::signed_in();
        let m = mac();
        m.count("2001-01-01T00:00:00Z", 10);
        let file = m.store().daily_backup().unwrap().unwrap();
        let packed = m.data().join("x.gz");
        pack(&file, &packed).unwrap();
        let packed = std::fs::read(packed).unwrap();
        for d in 1..=7 {
            f.drive
                .add_file(ROOT_ID, &format!("portal-2001-01-0{d}.db.gz"), &packed);
        }
        let oldest = f.drive.find("portal-2001-01-01.db.gz").unwrap();
        f.drive
            .fail_next(&oldest, 403, "insufficientFilePermissions", 9, When::Before);
        let sent = upload(&m.cfg, m.data(), true, || Ok(f.cli())).unwrap();
        assert!(sent.problem.is_none());
        assert_eq!(f.drive.count("", "portal-2001-01-01.db.gz"), 1);

        m.count("2001-01-01T01:00:00Z", 20);
        let r = m.restore(&f, Some("2001-01-03")).unwrap();
        assert_eq!(r.from, "portal-2001-01-03.db.gz");
        assert_eq!(m.views(), [10]);
        let e = m.restore(&f, Some("2001-03-01")).unwrap_err();
        assert!(e.to_string().contains("no copy of 2001-03-01"), "{e}");
    }

    #[test]
    fn a_new_folder_s_failures_are_its_own() {
        let f = Fake::signed_in();
        let mut m = mac();
        m.store().daily_backup().unwrap();
        m.upload(&f).unwrap();
        m.cfg
            .set("backup_drive", "gdrive:portal/0AnotherFolderId0000")
            .unwrap();
        assert!(m.upload(&f).is_err());
        let s = shown(
            &m.cfg,
            m.data(),
            Timestamp::now() + SignedDuration::from_hours(25),
        )
        .unwrap();
        assert!(s.stopped && s.problem.is_some());
        assert!(s.last_ok.is_none() && s.file.is_none());
    }

    #[test]
    fn an_older_schema_comes_up_to_date_and_replies_tried_since_stay_known() {
        let m = mac();
        let reply = |at: &str, outcome: &str| {
            m.store()
                .conn
                .execute(
                    "INSERT INTO replies (at, platform, post_id, comment_id, text, like_it, outcome)
                     VALUES (?1, 'youtube', 'v', 'c', 'thanks', 0, ?2)",
                    [at, outcome],
                )
                .unwrap();
        };
        m.count("2001-01-01T00:00:00Z", 10);
        reply("2001-01-01T00:00:00Z", "unknown");
        let old = m.store().copy_to("manual-1").unwrap();
        let c = Connection::open(&old).unwrap();
        // As schema 6 had it.
        c.execute_batch("ALTER TABLE binaries DROP COLUMN file; PRAGMA user_version = 6;")
            .unwrap();
        drop(c);
        m.store()
            .conn
            .execute("UPDATE replies SET outcome = 'sent'", [])
            .unwrap();
        reply("2001-01-02T00:00:00Z", "unknown");
        m.store().set_hold("youtube", "a dialog").unwrap();

        let ready = fetch(&m.cfg, &From::File(&old), || panic!("asked Drive")).unwrap();
        assert_eq!(ready.holds.schema, 6);
        restore(m.data(), &ready).unwrap();
        assert_eq!(
            inspect(&paths::database(m.data())).unwrap().schema,
            SCHEMA_VERSION
        );
        assert_eq!(m.views(), [10]);
        let s = m.store();
        assert!(s.hold("youtube").unwrap().is_some());
        let mut q = s
            .conn
            .prepare("SELECT outcome FROM replies ORDER BY id")
            .unwrap();
        let told: Vec<String> = q
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(told, ["sent", "unknown"]);
    }

    #[test]
    fn failing_for_a_day_is_a_stop_and_one_good_copy_ends_it() {
        let f = Fake::signed_in();
        let m = mac();
        m.store().daily_backup().unwrap();
        let at = |h| {
            shown(
                &m.cfg,
                m.data(),
                Timestamp::now() + SignedDuration::from_hours(h),
            )
        };
        assert!(at(0).unwrap().last_ok.is_none());
        for _ in 0..2 {
            f.drive.fail_next(
                "/drive/v3/files",
                403,
                "insufficientFilePermissions",
                9,
                When::Before,
            );
            assert!(m.upload(&f).is_err());
        }
        assert!(!at(1).unwrap().stopped && at(25).unwrap().stopped);
        let f = Fake::signed_in();
        m.upload(&f).unwrap();
        let s = at(25).unwrap();
        assert!(!s.stopped && s.problem.is_none() && s.last_ok.is_some());
        assert!(shown(&Config::default(), m.data(), Timestamp::now()).is_none());
    }

    #[test]
    fn a_damaged_store_is_set_aside_and_a_file_on_this_computer_is_put_back() {
        let m = mac();
        m.count("2001-01-01T00:00:00Z", 10);
        let file = m.store().daily_backup().unwrap().unwrap();
        let live = paths::database(m.data());
        for end in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{end}", live.display()));
        }
        std::fs::write(&live, vec![7u8; 8192]).unwrap();
        let ready = || fetch(&m.cfg, &From::File(&file), || panic!("asked Drive"));
        let r = restore(m.data(), &ready().unwrap()).unwrap();
        assert!(r.before.unwrap().contains("portal-damaged-"));
        assert_eq!(m.views(), [10]);

        // What is no store of ours is refused before anything changes.
        let no = m.data().join("no.db");
        std::fs::write(&no, b"hello").unwrap();
        assert!(fetch(&m.cfg, &From::File(&no), || panic!()).is_err());
        let newer = m.data().join("newer.db");
        std::fs::copy(&live, &newer).unwrap();
        let c = Connection::open(&newer).unwrap();
        c.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        drop(c);
        let e = fetch(&m.cfg, &From::File(&newer), || panic!()).err();
        assert!(e.unwrap().to_string().contains("newer than this"));
        assert_eq!(m.views(), [10]);
    }
}
