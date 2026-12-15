//! Running a platform CLI: one call, bounded in time, read as one JSON
//! document. The portal holds no platform credential; each CLI signs in and
//! renews its own tokens (under its own refresh lock, cli-common §1.7).
//!
//! Every call the portal makes to a platform goes through [`PlatformLock`],
//! one lock file per platform, so the portal's own snapshots and replies on
//! one platform run one at a time, and a reply waits for at most that one
//! platform's call. The wait is bounded and ends in a "busy" the views show.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pk_cli_core::CliError;
use serde_json::Value;

use crate::config::PlatformCfg;
use crate::paths;

/// What one CLI call came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Exit 0 with one JSON document on stdout.
    Ok(Value),
    /// A nonzero exit: the code, and the message from the CLI's `--json`
    /// error document or the last line of stderr.
    Failed {
        code: i32,
        message: String,
        remedy: Option<String>,
    },
    /// No answer within the time allowed; the process was stopped.
    TimedOut(Duration),
    /// The program is not installed (or not on `PATH`).
    Missing(String),
    /// Exit 0, but stdout was not one JSON document.
    BadOutput(String),
}

impl Outcome {
    /// Exit 3: the platform's sign-in needs renewing, by a person.
    pub fn needs_signin(&self) -> bool {
        matches!(self, Outcome::Failed { code: 3, .. })
    }

    /// Exit 2 over the profile: `--profile` is missing, or names one the
    /// tool does not have (pk-cli-config's words), or the tool predates the
    /// flag (clap's). The tool asked the platform nothing.
    pub fn refused_profile(&self) -> bool {
        const SAID: [&str; 4] = [
            "needs `--profile",
            "no profile `",
            "is not a profile name",
            "unexpected argument '--profile'",
        ];
        matches!(self, Outcome::Failed { code: 2, message, .. } if SAID.iter().any(|s| message.contains(s)))
    }

    pub fn describe(&self) -> String {
        match self {
            Outcome::Ok(_) => "ok".into(),
            Outcome::Failed {
                code,
                message,
                remedy,
            } => match remedy {
                Some(r) => format!("exit {code}: {message} ({r})"),
                None => format!("exit {code}: {message}"),
            },
            Outcome::TimedOut(d) => format!("no answer in {} s; stopped", d.as_secs()),
            Outcome::Missing(p) => format!("{p} is not installed"),
            Outcome::BadOutput(m) => format!("output was not a JSON document: {m}"),
        }
    }
}

/// Find `program` the way a shell would: as given when it has a slash,
/// otherwise in `PATH` and nowhere else, so a narrowed `PATH` (a test, the
/// smoke run) keeps the real tools out of reach. The launchd job sets a
/// `PATH` that includes `~/.cargo/bin`, where the family's tools install.
pub fn resolve(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let p = paths::expand(program);
        return p.is_file().then_some(p);
    }
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.into_iter()
        .map(|d| d.join(program))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// The arguments for one profile command on `platform`: the prefix, the
/// command, `--json`, the profile, the platform's own arguments, then `--` and the
/// positionals, so a comment that starts with `-` is never read as a flag.
pub fn argv(
    platform: &PlatformCfg,
    command: &[&str],
    flags: &[&str],
    positionals: &[&str],
) -> Vec<String> {
    let mut a: Vec<String> = platform.prefix.clone();
    a.extend(command.iter().map(|s| s.to_string()));
    a.push("--json".into());
    a.extend(platform.profile_args());
    a.extend(platform.args.iter().cloned());
    a.extend(flags.iter().map(|s| s.to_string()));
    if !positionals.is_empty() {
        a.push("--".into());
        a.extend(positionals.iter().map(|s| s.to_string()));
    }
    a
}

/// How a run ended before its output is read as a profile document.
pub enum Raw {
    Exited {
        code: Option<i32>,
        stdout: String,
        stderr: String,
    },
    TimedOut(Duration),
    Missing(String),
    CouldNotStart(String),
}

/// Run `program args`, waiting at most `timeout`. Stdin is closed, so a CLI
/// that would prompt sees no terminal and refuses (exit 6) instead of
/// waiting for an answer nobody gives.
pub fn run_raw(program: &Path, args: &[String], timeout: Duration) -> Raw {
    run_raw_from(program, args, Stdio::null(), timeout)
}

/// [`run_raw`] with `stdin` as the program's standard input. Give it a
/// file, not a pipe the portal writes: a write to a program that has
/// already exited would end the portal with SIGPIPE.
pub fn run_raw_from(program: &Path, args: &[String], stdin: Stdio, timeout: Duration) -> Raw {
    let mut child = match Command::new(program)
        .args(args)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("NO_COLOR", "1")
        .spawn()
    {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Raw::Missing(program.display().to_string())
        }
        Err(e) => return Raw::CouldNotStart(e.to_string()),
    };
    let out = child.stdout.take().map(drain);
    let err = child.stderr.take().map(drain);
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break None,
        }
    };
    let stdout = out.and_then(|h| h.join().ok()).unwrap_or_default();
    let stderr = err.and_then(|h| h.join().ok()).unwrap_or_default();
    match status {
        Some(s) => Raw::Exited {
            code: s.code(),
            stdout,
            stderr,
        },
        None => Raw::TimedOut(timeout),
    }
}

/// Run `program args` (see [`run_raw`]) and read its one JSON document.
pub fn run(program: &Path, args: &[String], timeout: Duration) -> Outcome {
    let (code, stdout, stderr) = match run_raw(program, args, timeout) {
        Raw::Exited {
            code,
            stdout,
            stderr,
        } => (code, stdout, stderr),
        Raw::TimedOut(d) => return Outcome::TimedOut(d),
        Raw::Missing(p) => return Outcome::Missing(p),
        Raw::CouldNotStart(e) => {
            return Outcome::Failed {
                code: -1,
                message: format!("could not start: {e}"),
                remedy: None,
            }
        }
    };
    outcome(code, &stdout, &stderr)
}

/// What an exit came to: the JSON document, or the tool's own error.
pub fn outcome(code: Option<i32>, stdout: &str, stderr: &str) -> Outcome {
    let doc: Option<Value> = serde_json::from_str(stdout.trim()).ok();
    match code {
        Some(0) => match doc {
            Some(v) => Outcome::Ok(v),
            None => Outcome::BadOutput(first_line(stdout)),
        },
        code => {
            let err = doc.as_ref().and_then(|d| d.get("error"));
            let message = err
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| last_line(stderr));
            let remedy = err
                .and_then(|e| e.get("remedy"))
                .and_then(Value::as_str)
                .map(str::to_string);
            Outcome::Failed {
                code: code.unwrap_or(-1),
                message,
                remedy,
            }
        }
    }
}

fn drain<R: Read + Send + 'static>(mut r: R) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    })
}

fn first_line(s: &str) -> String {
    s.lines()
        .next()
        .unwrap_or("(empty)")
        .chars()
        .take(200)
        .collect()
}

/// The last line, or the one that says the tool takes no `--profile`: clap
/// ends with how to get help.
fn last_line(s: &str) -> String {
    s.lines()
        .find(|l| l.contains("unexpected argument '--profile'"))
        .or_else(|| s.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("no message")
        .chars()
        .take(300)
        .collect()
}

/// An exclusive advisory lock on `<data>/locks/<name>.lock`, across threads
/// and processes, released when dropped.
pub struct FileLock {
    file: File,
}

impl Drop for FileLock {
    /// Unlock before the descriptor closes. A child another thread was
    /// starting may hold a copy of it until it execs, and closing ours alone
    /// would leave the lock held by that copy; an unlock releases it for
    /// every copy.
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

impl FileLock {
    /// Wait up to `wait` for the lock; `Ok(None)` when it stayed taken.
    pub fn acquire(data: &Path, name: &str, wait: Duration) -> Result<Option<Self>, CliError> {
        let dir = paths::locks(data);
        paths::ensure_private_dir(&dir)?;
        let path = dir.join(format!("{}.lock", safe_name(name)));
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| CliError::Other(format!("cannot open {}: {e}", path.display())))?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(FileLock { file })),
                Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < wait => {
                    std::thread::sleep(Duration::from_millis(100))
                }
                Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
                Err(std::fs::TryLockError::Error(e)) => {
                    return Err(CliError::Other(format!(
                        "cannot lock {}: {e}",
                        path.display()
                    )))
                }
            }
        }
    }
}

/// The portal's lock on one platform's calls.
pub struct PlatformLock {
    _lock: FileLock,
}

impl PlatformLock {
    /// Wait up to `wait` for the lock; `Ok(None)` when it stayed taken.
    pub fn acquire(data: &Path, platform: &str, wait: Duration) -> Result<Option<Self>, CliError> {
        Ok(FileLock::acquire(data, platform, wait)?.map(|l| PlatformLock { _lock: l }))
    }
}

/// A platform name as a file name: letters, digits, `-` and `_` only.
pub fn safe_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Which build a program is, so a scheduled run can tell a new one, whose
/// first keychain read raises a dialog, from the one a person already
/// allowed (`Store::known`).
#[derive(Debug, Clone)]
pub struct Build {
    /// Its code-signing hash (macOS): `None` for a program with none, an
    /// error when the read did not finish, which says nothing about it.
    pub hash: Result<Option<String>, String>,
    /// Its file ([`file_id`]), as it was before the hash was read: a file
    /// replaced meanwhile never passes for the one the hash is of.
    pub file: Option<String>,
}

/// Read which build `program` is.
pub fn build(program: &Path) -> Build {
    let file = file_id(program);
    Build {
        hash: read_cdhash(program),
        file,
    }
}

/// A file as the disk knows it: its device, inode, size, and modification
/// and change times. The system sets the change time on every write, rename
/// and change of the times themselves, so a file copied over another or
/// signed again is never the same, whatever modification time it was given.
#[cfg(unix)]
fn file_id(p: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(p).ok()?;
    Some(format!(
        "{}:{}:{}:{}.{}:{}.{}",
        m.dev(),
        m.ino(),
        m.size(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    ))
}

#[cfg(not(unix))]
fn file_id(_: &Path) -> Option<String> {
    None
}

/// How long `codesign` may take to read a binary's signature.
pub const CDHASH_TIMEOUT: Duration = Duration::from_secs(5);

/// A binary's code-signing hash, telling "no signature" (`Ok(None)`) from a
/// read that did not finish (a stalled volume, a Mac with too much to do) or could not start: `Err`, never a wait past
/// [`CDHASH_TIMEOUT`].
fn read_cdhash(program: &Path) -> Result<Option<String>, String> {
    // A test's stand-in for a `codesign` that gives no answer.
    #[cfg(test)]
    if program.with_extension("no-answer").exists() {
        return Err("codesign gave no answer".into());
    }
    if !cfg!(target_os = "macos") {
        return Ok(None);
    }
    let args = vec!["-dvvv".to_string(), program.display().to_string()];
    match run_raw(Path::new("/usr/bin/codesign"), &args, CDHASH_TIMEOUT) {
        Raw::Exited { stderr, .. } => Ok(stderr
            .lines()
            .find_map(|l| l.strip_prefix("CDHash=").map(str::to_string))),
        Raw::TimedOut(d) => Err(format!(
            "codesign gave no answer about {} in {} s",
            program.display(),
            d.as_secs()
        )),
        Raw::Missing(p) => Err(format!("{p} is not installed")),
        Raw::CouldNotStart(e) => Err(format!("codesign could not start: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    #[test]
    fn positionals_follow_a_double_dash() {
        let p = PlatformCfg {
            name: "instagram".into(),
            program: "meta".into(),
            prefix: vec![],
            args: vec!["--platform".into(), "instagram".into()],
            legacy: None,
            disabled: false,
            profile: None,
        };
        let a = argv(
            &p,
            &["comments", "reply"],
            &["--dry-run"],
            &["1", "2", "-- hi"],
        );
        assert_eq!(
            a,
            [
                "comments",
                "reply",
                "--json",
                "--platform",
                "instagram",
                "--dry-run",
                "--",
                "1",
                "2",
                "-- hi"
            ]
        );
    }

    #[test]
    fn a_profile_goes_before_the_double_dash_and_only_when_set() {
        let mut p = crate::config::Config::default().platform("divoom").unwrap();
        let reply = |p: &PlatformCfg| argv(p, &["comments", "reply"], &["--force"], &["1", "hi"]);
        assert!(!reply(&p).contains(&"--profile".to_string()));
        p.profile = Some(pk_cli_config::profile::ProfileName::parse("work").unwrap());
        assert_eq!(
            reply(&p),
            [
                "community",
                "comments",
                "reply",
                "--json",
                "--profile",
                "work",
                "--force",
                "--",
                "1",
                "hi"
            ]
        );
    }

    #[test]
    fn a_tool_without_the_flag_says_so_and_not_how_to_get_help() {
        let said = "error: unexpected argument '--profile' found\n\nUsage: pixoo [OPTIONS] <COMMAND>\n\nFor more information, try '--help'.\n";
        let o = outcome(Some(2), "", said);
        assert!(o.refused_profile(), "{}", o.describe());
        assert!(!outcome(Some(2), "", &said.replace("--profile", "--colour")).refused_profile());
    }

    #[test]
    fn a_call_reads_one_document_or_says_why_not() {
        let d = tempfile::tempdir().unwrap();
        let ok = script(d.path(), "ok", r#"echo '{"schema":"x/v1"}'"#);
        assert_eq!(
            run(&ok, &[], Duration::from_secs(5)),
            Outcome::Ok(serde_json::json!({"schema": "x/v1"}))
        );
        let auth = script(
            d.path(),
            "auth",
            r#"echo '{"error":{"code":"auth","message":"signed out","remedy":"run x auth login"}}'; exit 3"#,
        );
        let o = run(&auth, &[], Duration::from_secs(5));
        assert!(o.needs_signin());
        assert_eq!(o.describe(), "exit 3: signed out (run x auth login)");
        let noise = script(d.path(), "noise", "echo hello");
        assert!(matches!(
            run(&noise, &[], Duration::from_secs(5)),
            Outcome::BadOutput(_)
        ));
        let slow = script(d.path(), "slow", "sleep 5");
        assert!(matches!(
            run(&slow, &[], Duration::from_millis(200)),
            Outcome::TimedOut(_)
        ));
        assert!(matches!(
            run(&d.path().join("absent"), &[], Duration::from_secs(1)),
            Outcome::Missing(_)
        ));
    }

    #[test]
    fn the_lock_is_one_at_a_time_and_waits_a_bounded_time() {
        let d = tempfile::tempdir().unwrap();
        let held = PlatformLock::acquire(d.path(), "divoom", Duration::ZERO).unwrap();
        assert!(held.is_some());
        let start = Instant::now();
        assert!(
            PlatformLock::acquire(d.path(), "divoom", Duration::from_millis(300))
                .unwrap()
                .is_none()
        );
        assert!(start.elapsed() >= Duration::from_millis(300));
        assert!(PlatformLock::acquire(d.path(), "tiktok", Duration::ZERO)
            .unwrap()
            .is_some());
        drop(held);
        // A child another test forks at this moment can hold a copy of the
        // descriptor until it execs, so the lock may outlive the drop briefly.
        assert!(
            PlatformLock::acquire(d.path(), "divoom", Duration::from_secs(5))
                .unwrap()
                .is_some()
        );
    }
}
