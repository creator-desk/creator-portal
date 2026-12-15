//! The portal's launchd jobs, in the user's own session: at minute 7
//! `creator-portal snapshot --scheduled`, and at minute 12, once that hour
//! is stored, `creator-portal publish --scheduled` (the phone copy; a job of
//! its own, installed apart). launchd runs a missed hour once when the Mac
//! wakes; a snapshot is idempotent per hour, so a late or doubled run stores
//! nothing twice. The page server is a third, kept running: `serve`,
//! read-only, started at login and again whenever it stops.

use std::path::{Path, PathBuf};
use std::process::Command;

use pk_cli_core::CliError;
use serde::Serialize;

use crate::paths;

/// One hourly job.
pub struct Job {
    pub label: &'static str,
    pub minute: u8,
    /// The portal's command, run with `--scheduled --json`.
    command: &'static str,
}

pub const SNAPSHOT: Job = Job {
    label: "com.piekstra.creator-portal.snapshot",
    minute: 7,
    command: "snapshot",
};

pub const PUBLISH: Job = Job {
    label: "com.piekstra.creator-portal.publish",
    minute: 12,
    command: "publish",
};

#[derive(Debug, Clone, Serialize)]
pub struct ScheduleStatus {
    pub label: String,
    pub plist: String,
    pub installed: bool,
    pub loaded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    pub minute: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_exit: Option<String>,
}

fn plist_path(job: &Job) -> Result<PathBuf, CliError> {
    Ok(paths::home()?
        .join("Library/LaunchAgents")
        .join(format!("{}.plist", job.label)))
}

fn domain() -> String {
    let uid = Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok());
    format!(
        "gui/{}",
        uid.map(|s| s.trim().to_string())
            .unwrap_or_else(|| "501".into())
    )
}

/// The exact inverse of `xml`.
fn unxml(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The job's plist: the binary, a `PATH` that finds the family's CLIs, and
/// a log in the data directory.
pub fn plist(
    job: &Job,
    program: &Path,
    path_env: &str,
    log: &Path,
    config: Option<&str>,
) -> String {
    let mut args = vec![
        program.display().to_string(),
        job.command.into(),
        "--scheduled".into(),
        "--json".into(),
    ];
    if let Some(c) = config {
        args.push("--config".into());
        args.push(c.to_string());
    }
    let args: String = args
        .iter()
        .map(|a| format!("\n    <string>{}</string>", xml(a)))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>{args}
  </array>
  <key>StartCalendarInterval</key>
  <dict>
    <key>Minute</key>
    <integer>{minute}</integer>
  </dict>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>{path}</string>
    <key>NO_COLOR</key>
    <string>1</string>
  </dict>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
  <key>ProcessType</key>
  <string>Background</string>
  <key>LowPriorityIO</key>
  <true/>
</dict>
</plist>
"#,
        label = job.label,
        minute = job.minute,
        path = xml(path_env),
        log = xml(&log.display().to_string()),
    )
}

/// The installed binary when there is one, else this one.
fn program() -> Result<PathBuf, CliError> {
    let installed = paths::home()?.join(".cargo/bin").join(paths::APP);
    if installed.is_file() {
        return Ok(installed);
    }
    std::env::current_exe().map_err(|e| CliError::Other(format!("cannot find this program: {e}")))
}

fn path_env() -> Result<String, CliError> {
    let home = paths::home()?;
    Ok(format!(
        "{}:{}:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
        home.join(".cargo/bin").display(),
        home.join(".local/bin").display()
    ))
}

/// The portal's log folder, made private if new.
fn logs_dir() -> Result<PathBuf, CliError> {
    let logs = paths::logs(&paths::ensure_data_dir()?);
    paths::ensure_private_dir(&logs)?;
    Ok(logs)
}

/// Write a job's plist and load it, replacing a loaded copy.
fn load(label: &str, body: &str) -> Result<(), CliError> {
    let plist_file = paths::home()?
        .join("Library/LaunchAgents")
        .join(format!("{label}.plist"));
    if let Some(dir) = plist_file.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| CliError::Other(format!("cannot create {}: {e}", dir.display())))?;
    }
    std::fs::write(&plist_file, body)
        .map_err(|e| CliError::Other(format!("cannot write {}: {e}", plist_file.display())))?;
    let target = format!("{}/{}", domain(), label);
    let _ = Command::new("launchctl")
        .args(["bootout", &target])
        .output();
    let out = Command::new("launchctl")
        .args(["bootstrap", &domain(), &plist_file.display().to_string()])
        .output()
        .map_err(|e| CliError::Other(format!("cannot run launchctl: {e}")))?;
    if !out.status.success() {
        return Err(CliError::Other(format!(
            "launchctl bootstrap failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

/// Unload a job and remove its plist; nothing to do is not an error.
fn unload(label: &str) -> Result<(), CliError> {
    let target = format!("{}/{}", domain(), label);
    let _ = Command::new("launchctl")
        .args(["bootout", &target])
        .output();
    let plist_file = paths::home()?
        .join("Library/LaunchAgents")
        .join(format!("{label}.plist"));
    match std::fs::remove_file(&plist_file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(CliError::Other(format!(
            "cannot remove {}: {e}",
            plist_file.display()
        ))),
    }
}

pub fn install(job: &Job, config: Option<&str>) -> Result<ScheduleStatus, CliError> {
    if !cfg!(target_os = "macos") {
        return Err(CliError::Usage(format!("the schedule is a launchd job: macOS only. Use cron to run `creator-portal {} --scheduled` hourly", job.command)));
    }
    let logs = logs_dir()?;
    let body = plist(
        job,
        &program()?,
        &path_env()?,
        &logs.join(format!("{}.log", job.command)),
        config,
    );
    load(job.label, &body)?;
    status(job)
}

pub fn remove(job: &Job) -> Result<ScheduleStatus, CliError> {
    unload(job.label)?;
    status(job)
}

pub fn status(job: &Job) -> Result<ScheduleStatus, CliError> {
    let plist_file = plist_path(job)?;
    let installed = plist_file.is_file();
    let program = std::fs::read_to_string(&plist_file).ok().and_then(|t| {
        let i = t.find("<array>")?;
        let rest = &t[i..];
        let s = rest.find("<string>")? + "<string>".len();
        let e = rest[s..].find("</string>")?;
        Some(rest[s..s + e].replace("&amp;", "&"))
    });
    let printed = Command::new("launchctl")
        .args(["print", &format!("{}/{}", domain(), job.label)])
        .output()
        .ok();
    let loaded = printed.as_ref().is_some_and(|o| o.status.success());
    let last_exit = printed.filter(|o| o.status.success()).and_then(|o| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .find(|l| l.trim_start().starts_with("last exit code"))
            .and_then(|l| l.split_once('=').map(|(_, v)| v.trim().to_string()))
    });
    Ok(ScheduleStatus {
        label: job.label.into(),
        plist: plist_file.display().to_string(),
        installed,
        loaded,
        program,
        minute: job.minute,
        last_exit,
    })
}

/// The page server's agent: `serve --port N`, read-only, started at login
/// and again by launchd whenever it stops.
pub const SERVE_LABEL: &str = "com.piekstra.creator-portal.serve";

#[derive(Debug, Clone, Serialize)]
pub struct AgentStatus {
    pub label: String,
    pub plist: String,
    pub installed: bool,
    pub loaded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Whether something answers on 127.0.0.1 at the port. With no pid,
    /// another program holds it: the agent tries again every 10 seconds,
    /// one line in serve.log each time, until it is free.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listening: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_exit: Option<String>,
    /// What `restart` did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restarted: Option<bool>,
}

/// The server's plist. Never `--writes`: replies stay a choice made in an
/// interactive run, for that run.
pub fn serve_plist(
    program: &Path,
    port: u16,
    path_env: &str,
    log: &Path,
    config: Option<&str>,
) -> String {
    let mut args = vec![
        program.display().to_string(),
        "serve".into(),
        "--port".into(),
        port.to_string(),
    ];
    if let Some(c) = config {
        args.push("--config".into());
        args.push(c.to_string());
    }
    let args: String = args
        .iter()
        .map(|a| format!("\n    <string>{}</string>", xml(a)))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>{args}
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ThrottleInterval</key>
  <integer>10</integer>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>{path}</string>
    <key>NO_COLOR</key>
    <string>1</string>
  </dict>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#,
        label = SERVE_LABEL,
        path = xml(path_env),
        log = xml(&log.display().to_string()),
    )
}

pub fn agent_install(port: u16, config: Option<&str>) -> Result<AgentStatus, CliError> {
    if !cfg!(target_os = "macos") {
        return Err(CliError::Usage(
            "the server agent is a launchd job: macOS only".into(),
        ));
    }
    if port == 0 {
        return Err(CliError::Usage(
            "the agent needs a fixed port: pass --port".into(),
        ));
    }
    let logs = logs_dir()?;
    let body = serve_plist(
        &program()?,
        port,
        &path_env()?,
        &logs.join("serve.log"),
        config,
    );
    load(SERVE_LABEL, &body)?;
    agent_status()
}

/// Restart a loaded agent on the installed binary; nothing to do when none
/// is loaded.
pub fn agent_restart() -> Result<AgentStatus, CliError> {
    let before = agent_status()?;
    if !before.loaded {
        return Ok(AgentStatus {
            restarted: Some(false),
            ..before
        });
    }
    let out = Command::new("launchctl")
        .args(["kickstart", "-k", &format!("{}/{}", domain(), SERVE_LABEL)])
        .output()
        .map_err(|e| CliError::Other(format!("cannot run launchctl: {e}")))?;
    if !out.status.success() {
        return Err(CliError::Other(format!(
            "launchctl kickstart failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    // Give it the moment it takes to listen, so the answer is about the new process.
    for _ in 0..20 {
        let s = agent_status()?;
        if s.listening == Some(true) && s.pid.is_some() {
            return Ok(AgentStatus {
                restarted: Some(true),
                ..s
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let s = agent_status()?;
    let log = paths::logs(&paths::data_dir()?).join("serve.log");
    Err(CliError::Other(format!(
        "the agent restarted but nothing answers on port {} after 5 seconds (last exit code {}); see {}",
        s.port.map_or("?".into(), |p| p.to_string()),
        s.last_exit.as_deref().unwrap_or("none"),
        log.display()
    )))
}

pub fn agent_remove() -> Result<AgentStatus, CliError> {
    unload(SERVE_LABEL)?;
    agent_status()
}

/// The `<string>` values of a plist's ProgramArguments.
fn program_arguments(plist: &str) -> Vec<String> {
    let Some(i) = plist.find("<array>") else {
        return vec![];
    };
    let rest = &plist[i..plist[i..].find("</array>").map_or(plist.len(), |e| i + e)];
    rest.split("<string>")
        .skip(1)
        .filter_map(|p| p.split_once("</string>").map(|(v, _)| unxml(v)))
        .collect()
}

pub fn agent_status() -> Result<AgentStatus, CliError> {
    let plist_file = paths::home()?
        .join("Library/LaunchAgents")
        .join(format!("{SERVE_LABEL}.plist"));
    let args = std::fs::read_to_string(&plist_file)
        .map(|t| program_arguments(&t))
        .unwrap_or_default();
    let port = args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1)?.parse().ok());
    let printed = Command::new("launchctl")
        .args(["print", &format!("{}/{}", domain(), SERVE_LABEL)])
        .output()
        .ok()
        .filter(|o| o.status.success());
    let field = |name: &str| {
        printed.as_ref().and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .find(|l| l.trim_start().starts_with(name))
                .and_then(|l| l.split_once('=').map(|(_, v)| v.trim().to_string()))
        })
    };
    Ok(AgentStatus {
        label: SERVE_LABEL.into(),
        plist: plist_file.display().to_string(),
        installed: plist_file.is_file(),
        loaded: printed.is_some(),
        program: args.first().cloned(),
        port,
        pid: field("pid").and_then(|p| p.parse().ok()),
        listening: port.map(|p| {
            std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], p)),
                std::time::Duration::from_millis(500),
            )
            .is_ok()
        }),
        last_exit: field("last exit code"),
        restarted: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plist_runs_a_scheduled_snapshot_hourly_with_a_path_to_the_clis() {
        let p = plist(
            &SNAPSHOT,
            Path::new("/u/.cargo/bin/creator-portal"),
            "/u/.cargo/bin:/usr/bin",
            Path::new("/d/logs/snapshot.log"),
            Some("/c/a&b.json"),
        );
        assert!(p.contains("<string>snapshot</string>\n    <string>--scheduled</string>"));
        assert!(p.contains("<key>Minute</key>\n    <integer>7</integer>"));
        assert!(p.contains("<string>/u/.cargo/bin:/usr/bin</string>"));
        assert!(
            p.contains("<string>/c/a&amp;b.json</string>"),
            "values are escaped"
        );
        assert!(!p.contains("<key>Hour</key>"));
    }

    #[test]
    fn the_phone_copy_is_a_job_of_its_own_after_the_snapshot() {
        let p = plist(
            &PUBLISH,
            Path::new("/u/.cargo/bin/creator-portal"),
            "/usr/bin",
            Path::new("/d/logs/publish.log"),
            None,
        );
        assert!(p.contains("<string>publish</string>\n    <string>--scheduled</string>"));
        assert!(p.contains("<string>com.piekstra.creator-portal.publish</string>"));
        assert!(!p.contains("snapshot"));
        const { assert!(PUBLISH.minute > SNAPSHOT.minute) };
    }

    #[test]
    fn the_server_agent_keeps_a_read_only_server_running() {
        let p = serve_plist(
            Path::new("/u/.cargo/bin/creator-portal"),
            8766,
            "/usr/bin",
            Path::new("/d/logs/serve.log"),
            None,
        );
        assert!(p.contains("<string>com.piekstra.creator-portal.serve</string>"));
        assert!(p.contains(
            "<string>serve</string>\n    <string>--port</string>\n    <string>8766</string>"
        ));
        assert!(p.contains("<key>RunAtLoad</key>\n  <true/>"));
        assert!(p.contains("<key>KeepAlive</key>\n  <true/>"));
        assert!(!p.contains("--writes"), "replies stay off");
        assert!(!p.contains("StartCalendarInterval"));
        assert!(p.contains("<string>/d/logs/serve.log</string>"));
        assert_eq!(
            program_arguments(&p),
            ["/u/.cargo/bin/creator-portal", "serve", "--port", "8766"]
        );
        let odd = serve_plist(
            Path::new("/u/a&b <c>/\"creator-portal\""),
            8766,
            "/usr/bin",
            Path::new("/d/logs/serve.log"),
            Some("/c/x&y<z>\".json"),
        );
        assert_eq!(
            program_arguments(&odd),
            [
                "/u/a&b <c>/\"creator-portal\"",
                "serve",
                "--port",
                "8766",
                "--config",
                "/c/x&y<z>\".json"
            ]
        );
    }
}
