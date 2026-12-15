//! The portal's settings, in `~/.config/creator-portal/config.json`
//! (pk-cli-config). Everything about one library of content (its plan, its
//! publish ledger, its watcher) comes from here, by path; the code knows
//! only platforms and the `social/v1` profile.

use pk_cli_config::profile::ProfileName;
use pk_cli_config::ConfigStore;
use pk_cli_core::CliError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::paths::{self, APP};

/// How one platform is read: the program, the arguments that come before a
/// profile command (`pixoo community`), and those after it (`--platform
/// instagram`, for a CLI that serves several platforms).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlatformCfg {
    /// The profile's platform name: `divoom`, `instagram`, `facebook`,
    /// `threads`, `tiktok`, `youtube`, or another a CLI reports.
    pub name: String,
    /// The program, by name on `PATH` or by absolute path.
    pub program: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prefix: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Read a CLI that predates `social/v1` through its own shapes. The one
    /// known value is `pixoo-community`; reads only, never replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy: Option<String>,
    /// Leave the platform out of snapshots and the inbox.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    /// The account the tool acts on, given to it as `--profile`. None calls
    /// it without the flag. `Config::profiles` outranks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileName>,
}

impl PlatformCfg {
    /// `--profile <NAME>`, or nothing. A global flag of the family's tools:
    /// it may follow the command, before any `--`.
    pub fn profile_args(&self) -> Vec<String> {
        profile_args(self.profile.as_ref())
    }

    fn new(name: &str, program: &str, prefix: &[&str], args: &[&str]) -> Self {
        PlatformCfg {
            name: name.into(),
            program: program.into(),
            prefix: prefix.iter().map(|s| s.to_string()).collect(),
            args: args.iter().map(|s| s.to_string()).collect(),
            legacy: None,
            disabled: false,
            profile: None,
        }
    }
}

/// `--profile <NAME>` for a tool's command line, or nothing.
pub fn profile_args(profile: Option<&ProfileName>) -> Vec<String> {
    profile
        .map(|p| vec!["--profile".to_string(), p.to_string()])
        .unwrap_or_default()
}

/// A publish ledger: a JSON object keyed by design, whose nested objects
/// carrying `id_key` are posts of that design on `platform`. The key of the
/// object that holds the id names the variant (`art`, `face`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerCfg {
    pub path: String,
    pub platform: String,
    pub id_key: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// The plan directory: `calendar.yaml` (dated entries with design,
    /// series and planned post times per platform).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ledgers: Vec<LedgerCfg>,
    /// The posting scheduler's state file (JSON with `posts`: what it sent,
    /// what failed, and what it has since seen live on each platform). The
    /// calendar reads it as evidence beside the snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduler_state: Option<String>,
    /// The Cloudflare account whose Web Analytics count the brand site
    /// (its account id), and the site's host. Both set turn on the Website
    /// source; the token is a keychain item (`website.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website_account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website_host: Option<String>,
    /// The `amz-assoc` profile whose Amazon Associates figures the
    /// Affiliate section shows; set, it turns the source on. The program
    /// is `amz-assoc` on `PATH` unless `affiliate_program` names another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affiliate_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affiliate_program: Option<String>,
    /// An events log another watcher writes (one line per event), shown
    /// beside the inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watcher_log: Option<String>,
    /// Other launchd jobs the Health card watches beside the portal's own:
    /// each a label, how often it runs (or always on), and a file whose
    /// change time says when it last ran (`health.rs`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub health_jobs: Vec<HealthJob>,
    /// That watcher's state file (JSON with `stopped` and `last_ok`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watcher_state: Option<String>,
    /// That watcher's counts log: JSON lines `{"v": 1, "at", "followers",
    /// "posts": [{"id", "title", "posted", "likes", "comments", "views"}]}`,
    /// imported into the store by each snapshot (history from before the
    /// portal ran, and hours it missed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watcher_stats: Option<String>,
    /// The platform the watcher watches (default `divoom`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watcher_platform: Option<String>,
    /// The port `serve` listens on, on 127.0.0.1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// How many of the newest posts a snapshot reads per platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_limit: Option<u32>,
    /// Replaces the built-in platform list when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platforms: Option<Vec<PlatformCfg>>,
    /// The profile each platform's tool is given, by platform name. Kept
    /// apart from `platforms`, so naming one leaves the built-in list as
    /// it is.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, ProfileName>,
    /// Hours between a platform's reads in every run that does not name
    /// it, by platform name, in place of its default (`every`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub read_every: BTreeMap<String, u32>,
    /// Where each design's drawing is: path templates in which `{slug}`
    /// stands for the design, tried in order. Read only, shown on the page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub art: Vec<String>,
    /// The same for each design's clock-face version.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub art_face: Vec<String>,
    /// The plan's playlists file (`pixoo-playlists/v1`): playlists and
    /// custom pages, each naming posts by gallery id or title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlists: Option<String>,
    /// The design library's playlists (`pixoo-design-playlists/v1`), for
    /// each playlist's soundtrack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_library: Option<String>,
    /// The plan tool that measures each cut (`<program>, <args>…`, given
    /// `flow --json --suggest`), run only by `playlists refresh`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flow_tool: Vec<String>,
    /// The Pixoo tool, for the account's playlists (with its sign-in, only
    /// when asked interactively) and design tunes (offline). Default `pixoo`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixoo: Option<String>,
    /// The program, then its arguments, that a scheduled snapshot runs to
    /// say a platform stopped being read or reads again; the message is
    /// added as the last argument (`alert.rs`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alert_command: Vec<String>,
    /// Also give the alert to that command's standard input as a Slack
    /// Block Kit array, for `slck … --blocks-stdin`: a card per platform.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alert_blocks: bool,
    /// The program, then its arguments, that a scheduled snapshot runs once
    /// a day with each platform's followers; the message is added as the
    /// last argument (`followers.rs`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub followers_command: Vec<String>,
    /// Also give that command the followers as a Slack Block Kit card on
    /// its standard input, for `slck … --blocks-stdin`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub followers_blocks: bool,
    /// The local hour, 0-23, from which the day's followers go: the first
    /// scheduled run at or after it sends them. Default 20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followers_hour: Option<u8>,
    /// The folder on the owner's Google Drive the phone copy goes to
    /// (`gdrive:<profile>/<folder id>`), used only by `publish`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_drive: Option<String>,
    /// The folder on the owner's Google Drive the store's newest daily
    /// backup goes to (`offsite.rs`), by the same hourly job. Off until set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_drive: Option<String>,
    /// Put other people's names and words in the phone copy: who follows
    /// and is followed, and each post's comments, by name and text only.
    /// The snapshot then also reads the follow lists, and each thread whose
    /// count of comments changed. Off unless the owner turns it on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub phone_people: bool,
    /// Also put the direct-message threads in the phone copy (each
    /// thread's name, time and last message), read by the snapshot. Off
    /// unless the owner turns it on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub phone_messages: bool,
}

/// A launchd job the Health card watches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealthJob {
    pub label: String,
    /// Minutes between its runs; none for a job kept running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_minutes: Option<u32>,
    /// A file the job writes on each run: its change time is the last run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heartbeat: Option<String>,
}

impl HealthJob {
    /// One `label=every[@heartbeat]` item of `config set health_jobs`:
    /// `every` is minutes (`3m`), hours (`1h`) or `always`.
    pub fn parse(item: &str) -> Result<Self, CliError> {
        let bad = |why: &str| {
            CliError::Usage(format!(
                "health_jobs is label=every[@heartbeat file], separated by commas, every as 3m, 1h or always; {why}: {item}"
            ))
        };
        let (label, rest) = item.split_once('=').ok_or_else(|| bad("no ="))?;
        let label = label.trim();
        let label_ok = !label.is_empty()
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if !label_ok {
            return Err(bad(
                "a label is letters, digits, dots, dashes and underscores",
            ));
        }
        let (every, heartbeat) = match rest.split_once('@') {
            Some((e, h)) => (e.trim(), Some(h.trim()).filter(|h| !h.is_empty())),
            None => (rest.trim(), None),
        };
        let every_minutes = match every {
            "always" => None,
            e => {
                let minutes = if let Some(n) = e.strip_suffix('m') {
                    n.parse::<u32>().ok()
                } else if let Some(n) = e.strip_suffix('h') {
                    n.parse::<u32>().ok().map(|h| h.saturating_mul(60))
                } else {
                    return Err(bad("every ends in m or h, or is always"));
                };
                let minutes = minutes.ok_or_else(|| bad("not a number of minutes or hours"))?;
                if !(1..=1440).contains(&minutes) {
                    return Err(bad("every is 1 minute to 24 hours"));
                }
                Some(minutes)
            }
        };
        if every_minutes.is_some() && heartbeat.is_none() {
            return Err(bad(
                "a job that runs on a schedule needs its @heartbeat file",
            ));
        }
        Ok(HealthJob {
            label: label.to_string(),
            every_minutes,
            heartbeat: heartbeat.map(String::from),
        })
    }
}

pub const DEFAULT_PORT: u16 = 8765;
pub const DEFAULT_POST_LIMIT: u32 = 200;
/// The most `post_limit` may be set to.
pub const MAX_POST_LIMIT: u32 = 1000;

/// Hours between reads of the platforms read through `meta`, in every
/// run that does not name them. One Meta app reads Instagram, Facebook and
/// Threads, and Meta blocked it after a day of hourly reads of all three.
pub const META_EVERY: u32 = 6;

/// The keys `config set` takes.
pub const KEYS: &str = "plan_dir, scheduler_state, website_account, website_host, affiliate_profile, affiliate_program, watcher_log, watcher_state, watcher_stats, watcher_platform, health_jobs, \
                        port, post_limit, read_every, profile.<platform>, art, art_face, playlists, playlist_library, flow_tool, \
                        pixoo, phone_drive, backup_drive, alert_command, alert_blocks, \
                        followers_command, followers_blocks, followers_hour, \
                        phone_people, phone_messages";

impl Config {
    /// The family's CLIs for each platform, under their installed names.
    pub fn default_platforms() -> Vec<PlatformCfg> {
        let mut divoom = PlatformCfg::new("divoom", "pixoo", &["community"], &[]);
        divoom.legacy = Some("pixoo-community".into());
        vec![
            divoom,
            PlatformCfg::new("instagram", "meta", &[], &["--platform", "instagram"]),
            PlatformCfg::new("facebook", "meta", &[], &["--platform", "facebook"]),
            PlatformCfg::new("threads", "meta", &[], &["--platform", "threads"]),
            PlatformCfg::new("tiktok", "tiktok", &[], &[]),
            PlatformCfg::new("youtube", "youtube", &[], &[]),
        ]
    }

    pub fn platforms(&self) -> Vec<PlatformCfg> {
        let mut on = self.listed();
        on.retain(|p| !p.disabled);
        on
    }

    /// Every platform in the list, the disabled ones too, each with the
    /// profile it is given.
    pub fn listed(&self) -> Vec<PlatformCfg> {
        self.platforms
            .clone()
            .unwrap_or_else(Self::default_platforms)
            .into_iter()
            .map(|p| PlatformCfg {
                profile: self.profiles.get(&p.name).cloned().or(p.profile),
                ..p
            })
            .collect()
    }

    /// The profile set for the platform `name`.
    pub fn profile(&self, name: &str) -> Option<ProfileName> {
        let listed = || {
            let list = self.platforms.iter().flatten();
            list.filter(|p| p.name == name)
                .find_map(|p| p.profile.clone())
        };
        self.profiles.get(name).cloned().or_else(listed)
    }

    /// Set `platform`'s profile, or clear it wherever it was set.
    fn set_profile(&mut self, platform: &str, value: &str) -> Result<(), CliError> {
        if value.is_empty() {
            let listed = self.platforms.iter_mut().flatten();
            let mut known = self.profiles.remove(platform).is_some();
            for p in listed.filter(|p| p.name == platform) {
                p.profile = None;
                known = true;
            }
            if !known {
                self.platform(platform)?;
            }
            return Ok(());
        }
        let name = self.platform(platform)?.name;
        self.profiles.insert(name, ProfileName::parse(value)?);
        Ok(())
    }

    pub fn platform(&self, name: &str) -> Result<PlatformCfg, CliError> {
        self.platforms()
            .into_iter()
            .find(|p| p.name == name)
            .ok_or_else(|| {
                let known: Vec<String> = self.platforms().into_iter().map(|p| p.name).collect();
                CliError::Usage(format!(
                    "unknown platform {name}; configured: {}",
                    known.join(", ")
                ))
            })
    }

    pub fn watcher_platform(&self) -> String {
        self.watcher_platform
            .clone()
            .unwrap_or_else(|| "divoom".into())
    }

    pub fn port(&self) -> u16 {
        self.port.unwrap_or(DEFAULT_PORT)
    }

    pub fn followers_hour(&self) -> u8 {
        self.followers_hour
            .unwrap_or(crate::followers::DEFAULT_HOUR)
    }

    pub fn post_limit(&self) -> u32 {
        self.post_limit.unwrap_or(DEFAULT_POST_LIMIT)
    }

    /// Hours between `p`'s reads (every run that does not name it): `read_every`, else
    /// [`META_EVERY`] for a platform read through `meta`, else every hour.
    pub fn every(&self, p: &PlatformCfg) -> u32 {
        let through_meta =
            std::path::Path::new(&p.program).file_name() == Some(std::ffi::OsStr::new("meta"));
        self.read_every
            .get(&p.name)
            .copied()
            .unwrap_or(if through_meta { META_EVERY } else { 1 })
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), CliError> {
        let text = |v: &str| (!v.is_empty()).then(|| v.to_string());
        let list = |v: &str| -> Result<Vec<String>, CliError> {
            let items: Vec<String> = v
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .collect();
            match items.iter().find(|t| !t.contains("{slug}")) {
                Some(t) => Err(CliError::Usage(format!(
                    "{key} templates name the design as {{slug}}; {t} does not"
                ))),
                None => Ok(items),
            }
        };
        if let Some(platform) = key.strip_prefix("profile.") {
            return self.set_profile(platform, value);
        }
        match key {
            "art" => self.art = list(value)?,
            "art_face" => self.art_face = list(value)?,
            "plan_dir" => self.plan_dir = text(value),
            "playlists" => self.playlists = text(value),
            "playlist_library" => self.playlist_library = text(value),
            "pixoo" => self.pixoo = text(value),
            "phone_drive" | "backup_drive" => {
                if !value.is_empty() {
                    pk_cli_drive::google::DriveSpec::parse(value)?;
                }
                if key == "phone_drive" {
                    self.phone_drive = text(value);
                } else {
                    self.backup_drive = text(value);
                }
            }
            "flow_tool" | "alert_command" | "followers_command" => {
                let items = value
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string)
                    .collect();
                match key {
                    "flow_tool" => self.flow_tool = items,
                    "alert_command" => self.alert_command = items,
                    _ => self.followers_command = items,
                }
            }
            "watcher_log" => self.watcher_log = text(value),
            "scheduler_state" => self.scheduler_state = text(value),
            "website_account" => self.website_account = text(value),
            "website_host" => self.website_host = text(value),
            "affiliate_profile" => self.affiliate_profile = text(value),
            "affiliate_program" => self.affiliate_program = text(value),
            "watcher_state" => self.watcher_state = text(value),
            "health_jobs" => {
                let mut jobs: Vec<HealthJob> = Vec::new();
                for item in value.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    let job = HealthJob::parse(item)?;
                    jobs.retain(|j| j.label != job.label);
                    jobs.push(job);
                }
                self.health_jobs = jobs;
            }
            "watcher_stats" => self.watcher_stats = text(value),
            "watcher_platform" => self.watcher_platform = text(value),
            "port" => {
                self.port =
                    match value {
                        "" => None,
                        v => Some(v.parse().map_err(|_| {
                            CliError::Usage(format!("port must be 1-65535, not {v}"))
                        })?),
                    }
            }
            "read_every" => {
                let mut every = BTreeMap::new();
                for item in value.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    let bad = || {
                        CliError::Usage(format!(
                            "read_every is platform=hours, separated by commas, hours 1-24; not {item}"
                        ))
                    };
                    let (name, hours) = item.split_once('=').ok_or_else(bad)?;
                    let hours: u32 = hours
                        .trim()
                        .parse()
                        .ok()
                        .filter(|n| (1..=24).contains(n))
                        .ok_or_else(bad)?;
                    let name = self.platform(name.trim())?.name;
                    every.insert(name, hours);
                }
                self.read_every = every;
            }
            "alert_blocks" | "followers_blocks" | "phone_people" | "phone_messages" => {
                let on = match value {
                    "on" | "true" | "yes" => true,
                    "off" | "false" | "no" | "" => false,
                    v => return Err(CliError::Usage(format!("{key} is on or off, not {v}"))),
                };
                match key {
                    "alert_blocks" => self.alert_blocks = on,
                    "followers_blocks" => self.followers_blocks = on,
                    "phone_people" => self.phone_people = on,
                    _ => self.phone_messages = on,
                }
            }
            "followers_hour" => {
                self.followers_hour = match value {
                    "" => None,
                    v => Some(v.parse().ok().filter(|h: &u8| *h < 24).ok_or_else(|| {
                        CliError::Usage(format!("followers_hour is a local hour, 0-23, not {v}"))
                    })?),
                }
            }
            "post_limit" => {
                self.post_limit = match value {
                    "" => None,
                    v => Some(
                        v.parse()
                            .ok()
                            .filter(|n: &u32| (1..=MAX_POST_LIMIT).contains(n))
                            .ok_or_else(|| {
                                CliError::Usage(format!(
                                    "post_limit must be 1-{MAX_POST_LIMIT}, not {v}"
                                ))
                            })?,
                    ),
                }
            }
            other => {
                return Err(CliError::Usage(format!(
                    "unknown key {other}; keys: {KEYS}"
                )))
            }
        }
        Ok(())
    }
}

pub fn store(path: Option<&str>) -> ConfigStore {
    ConfigStore::new(APP).with_override(path)
}

pub fn load(path: Option<&str>) -> Result<Config, CliError> {
    store(path).load()
}

/// A configured path, `~/` expanded.
pub fn path(p: &Option<String>) -> Option<std::path::PathBuf> {
    p.as_deref().map(paths::expand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_name_every_platform_once() {
        let names: Vec<String> = Config::default()
            .platforms()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(
            names,
            [
                "divoom",
                "instagram",
                "facebook",
                "threads",
                "tiktok",
                "youtube"
            ]
        );
    }

    #[test]
    fn settings_are_checked() {
        let mut c = Config::default();
        c.set("port", "9000").unwrap();
        assert_eq!(c.port(), 9000);
        assert!(c.set("port", "x").is_err());
        assert!(c.set("post_limit", "0").is_err());
        assert!(c.set("nope", "1").is_err());
        c.set("plan_dir", "").unwrap();
        assert_eq!(c.plan_dir, None);
    }

    #[test]
    fn meta_s_platforms_are_read_every_six_hours_unless_set() {
        let mut c = Config::default();
        let every = |c: &Config| -> Vec<(String, u32)> {
            c.platforms()
                .iter()
                .map(|p| (p.name.clone(), c.every(p)))
                .collect()
        };
        let six: Vec<String> = every(&c)
            .into_iter()
            .filter(|(_, h)| *h == META_EVERY)
            .map(|(n, _)| n)
            .collect();
        assert_eq!(six, ["instagram", "facebook", "threads"]);
        c.set("read_every", "threads=1, divoom=2").unwrap();
        let got = every(&c);
        assert!(got.contains(&("threads".into(), 1)));
        assert!(got.contains(&("divoom".into(), 2)));
        assert!(got.contains(&("instagram".into(), META_EVERY)));
        for bad in [
            "threads",
            "threads=0",
            "threads=25",
            "threads=x",
            "nowhere=2",
        ] {
            assert!(c.set("read_every", bad).is_err(), "{bad}");
        }
        c.set("read_every", "").unwrap();
        assert!(c.read_every.is_empty());
    }

    #[test]
    fn a_profile_is_set_and_cleared_for_one_platform_and_the_list_stays_built_in() {
        let mut c = Config::default();
        c.set("profile.divoom", "work").unwrap();
        c.set("profile.instagram", "home").unwrap();
        assert!(c.platforms.is_none(), "later default changes still arrive");
        let named = |c: &Config, p: &str| c.platform(p).unwrap().profile.map(|n| n.to_string());
        assert_eq!(named(&c, "divoom").as_deref(), Some("work"));
        assert_eq!(named(&c, "instagram").as_deref(), Some("home"));
        assert_eq!(named(&c, "facebook"), None, "each platform has its own");
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);

        for (key, value) in [
            ("profile.divoom", "Work"),
            ("profile.divoom", "a b"),
            ("profile.divoom", "--json"),
            ("profile.nowhere", "work"),
            ("profile.nowhere", ""),
            ("profile.", "work"),
            ("profile", "work"),
        ] {
            assert!(c.set(key, value).is_err(), "{key} {value}");
        }
        assert_eq!(named(&c, "divoom").as_deref(), Some("work"), "unchanged");
        c.set("profile.divoom", "").unwrap();
        c.set("profile.divoom", "").unwrap();
        c.set("profile.instagram", "").unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn a_profile_in_a_platform_list_of_one_s_own_is_outranked_and_cleared() {
        let list =
            r#"{"platforms": [{"name": "youtube", "program": "youtube", "profile": "work"}]}"#;
        let mut c: Config = serde_json::from_str(list).unwrap();
        assert_eq!(c.profile("youtube").unwrap().as_str(), "work");
        c.set("profile.youtube", "home").unwrap();
        assert_eq!(c.profile("youtube").unwrap().as_str(), "home");
        c.set("profile.youtube", "").unwrap();
        assert_eq!(c.profile("youtube"), None);
        assert_eq!(c.platforms()[0].profile, None);
        let bad = list.replace("work", "Not A Name");
        assert!(serde_json::from_str::<Config>(&bad).is_err());
    }

    #[test]
    fn the_followers_card_has_its_own_command_switch_and_hour() {
        let mut c = Config::default();
        assert_eq!(c.followers_hour(), 20);
        c.set("followers_command", "notify, send, community")
            .unwrap();
        assert_eq!(c.followers_command, ["notify", "send", "community"]);
        assert!(c.alert_command.is_empty());
        c.set("followers_blocks", "on").unwrap();
        assert!(c.followers_blocks && !c.alert_blocks);
        c.set("followers_hour", "7").unwrap();
        assert_eq!(c.followers_hour(), 7);
        assert!(c.set("followers_hour", "24").is_err());
        c.set("followers_hour", "").unwrap();
        assert_eq!(c.followers_hour(), 20);
    }

    #[test]
    fn the_phone_s_people_and_messages_are_off_until_turned_on() {
        let mut c = Config::default();
        assert!(!c.phone_people && !c.phone_messages);
        c.set("phone_people", "on").unwrap();
        c.set("phone_messages", "yes").unwrap();
        assert!(c.phone_people && c.phone_messages);
        c.set("phone_messages", "off").unwrap();
        assert!(c.phone_people && !c.phone_messages);
        assert!(c.set("phone_people", "maybe").is_err());
    }

    #[test]
    fn alert_blocks_is_on_or_off() {
        let mut c = Config::default();
        c.set("alert_blocks", "on").unwrap();
        assert!(c.alert_blocks);
        c.set("alert_blocks", "").unwrap();
        assert!(!c.alert_blocks);
        assert!(c.set("alert_blocks", "maybe").is_err());
    }

    #[test]
    fn the_alert_command_is_a_program_then_its_arguments() {
        let mut c = Config::default();
        c.set("alert_command", "notify, send , alerts,").unwrap();
        assert_eq!(c.alert_command, ["notify", "send", "alerts"]);
        assert!(c.flow_tool.is_empty());
        c.set("alert_command", "").unwrap();
        assert!(c.alert_command.is_empty());
    }

    #[test]
    fn art_takes_templates_separated_by_commas() {
        let mut c = Config::default();
        c.set("art", "~/a/{slug}-art.gif, ~/b/{slug}/art/preview.gif")
            .unwrap();
        assert_eq!(c.art, ["~/a/{slug}-art.gif", "~/b/{slug}/art/preview.gif"]);
        assert!(c.set("art_face", "~/a/fixed.gif").is_err());
        c.set("art", "").unwrap();
        assert!(c.art.is_empty());
    }

    #[test]
    fn a_disabled_platform_is_left_out() {
        let mut ps = Config::default_platforms();
        ps[1].disabled = true;
        let c = Config {
            platforms: Some(ps),
            ..Config::default()
        };
        assert!(c.platform("instagram").is_err());
        assert!(c.platform("divoom").is_ok());
    }
}
