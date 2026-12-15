//! creator-portal: a local web portal for a creator's posts across social
//! platforms, read through each platform's command-line tool.

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use pk_cli_core::info::{AuthInfo, CliInfo};
use pk_cli_core::{confirm, output, CliError, CommonArgs};
use serde::Serialize;
use serde_json::{json, Value};

mod account;
mod affiliate;
mod alert;
mod art;
mod config;
mod extra;
mod followers;
mod health;
mod import;
mod inbox;
mod kept;
mod messages;
mod notice;
mod offsite;
mod paths;
mod people;
mod phone;
mod plan;
mod platforms;
mod playlists;
mod profile;
mod publish;
mod recheck;
mod runner;
mod schedule;
mod sent;
mod server;
mod snapshot;
mod store;
mod thumb;
mod views;
mod watcher;
mod website;

use config::{Config, LedgerCfg};
use store::Store;

const BIN: &str = "creator-portal";
const REPO: &str = "creator-desk/creator-portal";

/// A local web portal for a creator's posts, comments and followers across
/// Divoom, Instagram, Facebook, Threads, TikTok and YouTube, read through
/// each platform's own command-line tool. It holds no platform credentials.
#[derive(Parser, Debug)]
#[command(name = BIN, version, long_version = pk_cli_core::version!(), about, long_about = None)]
struct Cli {
    #[command(flatten)]
    common: CommonArgs,

    /// Read settings from this file instead of the default.
    #[arg(
        long,
        global = true,
        env = "CREATOR_PORTAL_CONFIG",
        value_name = "PATH"
    )]
    config: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Serve the portal on 127.0.0.1, read-only unless --writes.
    Serve(ServeArgs),
    /// Read every platform now and store this hour's counts.
    Snapshot(SnapshotArgs),
    /// Each platform's state: last snapshot, its age, holds, sign-in.
    Status,
    /// Each design with every post of it and its newest counts.
    Designs,
    /// Every stored post with its newest counts.
    Posts {
        /// Only this platform.
        #[arg(long)]
        platform: Option<String>,
        /// Only posts no record joins to a design.
        #[arg(long)]
        unjoined: bool,
    },
    /// One post's counts at every hour, with gaps where none was stored.
    History { platform: String, post: String },
    /// Totals over time per platform, followers, series and posting hour.
    Reception {
        /// How many days back (1-800).
        #[arg(long, default_value_t = 30)]
        days: i64,
    },
    /// The plan's calendar against what went out.
    Calendar {
        /// First date, YYYY-MM-DD.
        #[arg(long, value_parser = date)]
        from: Option<String>,
        /// Last date, YYYY-MM-DD.
        #[arg(long, value_parser = date)]
        to: Option<String>,
    },
    /// Comments waiting for an answer, read fresh from each platform.
    Inbox {
        /// Only this platform (repeatable).
        #[arg(long = "platform")]
        platforms: Vec<String>,
    },
    /// One post's comments and the replies under each, read fresh from its
    /// platform (or with --kept, as last read).
    Comments {
        platform: String,
        post: String,
        /// Show the copy last read, and call no tool.
        #[arg(long)]
        kept: bool,
    },
    /// Who comments and who follows on each platform, as last read.
    People {
        #[command(subcommand)]
        cmd: Option<PeopleCmd>,
    },
    /// Reply to a comment: re-reads its thread, shows the platform tool's
    /// dry run, and sends once confirmed (--force when not interactive).
    Reply(ReplyArgs),
    /// Join a post to a design by hand (or --remove the join), or with
    /// --suggested every unjoined post whose title is exactly a design's.
    Link {
        #[arg(required_unless_present = "suggested")]
        platform: Option<String>,
        #[arg(required_unless_present = "suggested")]
        post: Option<String>,
        /// The design's slug.
        design: Option<String>,
        /// Remove the hand-made join.
        #[arg(long, conflicts_with = "design")]
        remove: bool,
        /// Link every standing suggestion (`posts --unjoined` lists them).
        #[arg(long, conflicts_with_all = ["platform", "post", "design", "remove"])]
        suggested: bool,
        /// With --suggested: list what would be linked, and link nothing.
        #[arg(long, requires = "suggested", conflicts_with = "force")]
        dry_run: bool,
        /// With --suggested: link without asking.
        #[arg(long, requires = "suggested")]
        force: bool,
    },
    /// The plan's playlists and custom pages, each item's post and counts,
    /// the account's lists as last read, and each cut's size.
    Playlists {
        #[command(subcommand)]
        cmd: Option<PlaylistsCmd>,
    },
    /// Lift a platform's hold so scheduled snapshots call it again.
    Release { platform: String },
    /// Ask a stopped platform whether it answers again, with one accounts
    /// list, and clear its stop if it does. Leaves the snapshot's pace as it
    /// is. Not again within 5 minutes (exit 1, not asked). While it is still
    /// stopped, exits 5, 3 for a sign-in or 2 for a profile to put right.
    /// Its tool's first keychain read may ask.
    Recheck { platform: String },
    /// Allow scheduled runs to send their alerts through `alert_command`:
    /// this build of the program, with these arguments. Has the program
    /// read its key (`auth key`; the keychain may ask) and posts nothing.
    /// Run it again after changing any argument or updating the program.
    Alert {
        /// Post this message instead: to see it arrive in a new channel, or
        /// for a program with no `auth key`, which is allowed this way only.
        text: Option<String>,
    },
    /// Each platform's followers at its latest reading, and the change over
    /// a day and over seven days, as the daily card gives them.
    Followers {
        /// Send the card through `followers_command` now, interactively, and
        /// allow scheduled snapshots to run that exact command (this build
        /// of the program, with these arguments: its first keychain read may
        /// ask). Run it again after changing any argument.
        #[arg(long)]
        send: bool,
    },
    /// Copy the snapshot store to the backups folder now; the copy on your
    /// Drive; putting one back.
    Backup(BackupArgs),
    /// The hourly snapshot job (launchd).
    #[command(subcommand)]
    Schedule(ScheduleCmd),
    /// Make the read-only copy a phone shows and upload it to your Drive;
    /// with `backup_drive` set, the store's newest daily backup too (its
    /// failure is a warning, and Health's to tell).
    Publish(PublishArgs),
    /// The Google sign-in and folder the phone copy is uploaded with.
    Drive(pk_cli_drive::google::DriveArgs),
    /// Non-secret settings.
    #[command(subcommand)]
    Config(ConfigCmd),
    /// Publish ledgers: files naming which post is which design.
    #[command(subcommand)]
    Ledger(LedgerCmd),
    /// The brand site's visits (Cloudflare Web Analytics): per day, by
    /// page, by referrer and by country.
    Website(WebsiteArgs),
    /// The brand's Amazon Associates figures (`amz-assoc`): clicks, items
    /// ordered and earnings per day, and items by product.
    Affiliate(AffiliateArgs),
    /// Whether the background jobs run, and the stops each source keeps
    /// open. Read-only: one `launchctl list`, one `ps`, and small files.
    Health,
    /// Print a shell completion script.
    Completions { shell: Shell },
    /// Machine-readable capability discovery (cli-info/v1).
    Info,
}

#[derive(Subcommand, Debug)]
enum PlaylistsCmd {
    /// Measure each cut again with the plan tool (`flow_tool`; no sign-in),
    /// and with --live read the account's own lists, which signs in with
    /// the Pixoo tool and may ask for the Keychain: run it interactively.
    Refresh {
        /// Also read the account's own lists with the Pixoo tool (its
        /// sign-in may ask for the Keychain).
        #[arg(long)]
        live: bool,
    },
}

#[derive(Subcommand, Debug)]
enum PeopleCmd {
    /// Read a platform's people again with its tool, whose sign-in may ask
    /// for the Keychain: run it interactively.
    Refresh {
        platform: String,
        /// Read every post's comments; a few seconds a post.
        #[arg(long, required_unless_present = "followers")]
        comments: bool,
        /// Read who follows you and who you follow (Divoom only).
        #[arg(long)]
        followers: bool,
    },
    /// Delete the comments and follower lists kept on this computer for a
    /// platform. Nothing on the platform changes.
    Forget {
        platform: String,
        /// Say what would be deleted, and delete nothing.
        #[arg(long)]
        dry_run: bool,
        /// Delete without asking.
        #[arg(long)]
        force: bool,
    },
}

#[derive(clap::Args, Debug)]
struct ServeArgs {
    /// Port on 127.0.0.1 (default from the config, else 8765; 0 picks one).
    #[arg(long)]
    port: Option<u16>,
    /// Allow replies and links from the page.
    #[arg(long)]
    writes: bool,
    /// Open the page in the default browser.
    #[arg(long)]
    open: bool,
    #[command(subcommand)]
    cmd: Option<ServeCmd>,
}

#[derive(Subcommand, Debug)]
enum ServeCmd {
    /// The launchd agent that keeps a read-only server running.
    #[command(subcommand)]
    Agent(AgentCmd),
}

#[derive(Subcommand, Debug)]
enum AgentCmd {
    /// Install and start the agent (`serve --port N`, read-only), replacing
    /// a loaded one.
    Install {
        /// Port on 127.0.0.1 (default from the config, else 8765).
        #[arg(long)]
        port: Option<u16>,
    },
    /// Stop the agent and remove it.
    Remove,
    /// Whether the agent is installed and running, on which port.
    Status,
    /// Restart a loaded agent on the installed binary (`make install` does
    /// this); nothing to do when none is loaded.
    Restart,
}

#[derive(clap::Args, Debug)]
struct SnapshotArgs {
    /// Run as the scheduled job: never call a platform held for a person,
    /// and call a CLI build that has not run interactively only after it
    /// reports (`auth key --no-dialog`) that its key reads with no dialog.
    #[arg(long)]
    scheduled: bool,
    /// Read again even when this hour is already stored (counts already
    /// stored for the hour are kept). A platform read every few hours
    /// still waits its turn unless named with --platform.
    #[arg(long)]
    again: bool,
    /// Only this platform (repeatable); `website` names the site's read,
    /// `affiliate` the Amazon Associates read. A platform named here is
    /// read even before its `read_every` turn; otherwise every run waits
    /// for it, the page's Refresh included.
    #[arg(long = "platform")]
    platforms: Vec<String>,
}

#[derive(clap::Args, Debug)]
struct ReplyArgs {
    platform: String,
    post: String,
    comment: String,
    text: String,
    /// Like the comment as well.
    #[arg(long)]
    like: bool,
    /// Show the platform tool's dry run and stop.
    #[arg(long, conflicts_with = "force")]
    dry_run: bool,
    /// Send without asking (required when not interactive).
    #[arg(long)]
    force: bool,
}

#[derive(clap::Args, Debug)]
struct BackupArgs {
    #[command(subcommand)]
    cmd: Option<BackupCmd>,
}

#[derive(Subcommand, Debug)]
enum BackupCmd {
    /// The newest daily backup here, and the last good copy on your Drive.
    Status,
    /// Upload the newest daily backup to `backup_drive` now, unless it is
    /// there. The hourly upload (`publish schedule install`) does the same.
    Upload {
        /// Go on in a folder that holds copies this store did not make. The
        /// oldest of them go as new ones come.
        #[arg(long)]
        adopt: bool,
    },
    /// Put a backup in place of the store. The store as it was is kept in
    /// the backups folder first.
    #[command(group(clap::ArgGroup::new("from").required(true)))]
    Restore {
        /// A backup on this computer, gzipped or not.
        #[arg(group = "from")]
        file: Option<std::path::PathBuf>,
        /// The newest copy in `backup_drive`.
        #[arg(long, group = "from")]
        drive: bool,
        /// With --drive, the copy of this day (UTC) instead.
        #[arg(long, value_name = "YYYY-MM-DD", requires = "drive")]
        day: Option<jiff::civil::Date>,
        /// Fetch and check it, say what it holds, and change nothing.
        #[arg(long)]
        dry_run: bool,
        /// Do not ask.
        #[arg(long)]
        force: bool,
    },
}

#[derive(clap::Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
struct PublishArgs {
    #[command(subcommand)]
    cmd: Option<PublishCmd>,
    /// Write the copy to this file, and upload nothing.
    #[arg(long, value_name = "FILE", conflicts_with = "scheduled")]
    out: Option<std::path::PathBuf>,
    /// The hourly job's run: anything that would raise a dialog is an
    /// error, and no dialog is raised.
    #[arg(long)]
    scheduled: bool,
}

#[derive(clap::Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
struct WebsiteArgs {
    #[command(subcommand)]
    cmd: Option<WebsiteCmd>,
    /// The last N days (UTC), today included.
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(i64).range(1..=184))]
    days: i64,
}

#[derive(clap::Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
struct AffiliateArgs {
    #[command(subcommand)]
    cmd: Option<AffiliateCmd>,
    /// The last N days (local), today included.
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(i64).range(1..=366))]
    days: i64,
}

#[derive(Subcommand, Debug)]
enum AffiliateCmd {
    /// Read now, whatever the once-a-day rule says: `report daily` for the
    /// last 90 days, `report items` for 30, then `status`. Opens a
    /// minimized Chrome window for about 6 s a call. Never signs in.
    Read,
}

#[derive(Subcommand, Debug)]
enum WebsiteCmd {
    /// Read the site's last 30 days now. Run by hand: a new build's first
    /// read of the token may ask the keychain, once.
    Read,
}

#[derive(Subcommand, Debug)]
enum PublishCmd {
    /// When the copy was last uploaded, and the hourly job.
    Status,
    /// The hourly upload (launchd), five minutes after the snapshot.
    #[command(subcommand)]
    Schedule(ScheduleCmd),
}

#[derive(Subcommand, Debug)]
enum ScheduleCmd {
    /// Install and load the hourly job.
    Install,
    /// Unload and remove the job.
    Remove,
    /// Whether the job is installed and loaded.
    Status,
}

#[derive(Subcommand, Debug)]
enum ConfigCmd {
    /// Print the settings, defaults filled in.
    Show,
    /// Print the settings file's path.
    Path,
    /// Set a key (an empty value clears it). `profile.<platform>` takes the
    /// account's profile in that platform's tool, passed to it as
    /// `--profile`. `art`, `art_face` and
    /// `flow_tool` take comma-separated values: path templates with
    /// `{slug}` for the first two, a program then its arguments for the last.
    Set { key: String, value: String },
}

#[derive(Subcommand, Debug)]
enum LedgerCmd {
    /// List the configured ledgers.
    List,
    /// Add a ledger: a JSON file whose top-level keys are design slugs.
    Add {
        path: String,
        /// The platform its ids are on.
        #[arg(long)]
        platform: String,
        /// The key holding a post id, at any depth under a design.
        #[arg(long)]
        id_key: String,
    },
    /// Remove a ledger.
    Remove { path: String },
}

fn date(s: &str) -> Result<String, String> {
    s.parse::<jiff::civil::Date>()
        .map(|d| d.to_string())
        .map_err(|_| format!("{s} is not a YYYY-MM-DD date"))
}

fn main() {
    let cli = Cli::parse();
    // Output piped into `head` ends quietly instead of panicking in
    // println!. Not for `serve`: there an ignored SIGPIPE is what turns a
    // browser closing its socket mid-response into an error, not an exit.
    #[cfg(unix)]
    if !matches!(cli.command, Command::Serve(_)) {
        // SAFETY: called before any thread starts; it only resets the
        // disposition Rust's runtime set for SIGPIPE back to the default.
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        }
    }
    if let Err(e) = run(&cli) {
        std::process::exit(output::fail(&e, cli.common.json));
    }
}

fn to_value<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("the portal's documents serialize")
}

fn open_store() -> Result<Store, CliError> {
    Store::open(&paths::ensure_data_dir()?)
}

fn run(cli: &Cli) -> Result<(), CliError> {
    let json_mode = cli.common.json;
    let cfg_path = cli.config.as_deref();
    match &cli.command {
        Command::Serve(ServeArgs {
            cmd: Some(ServeCmd::Agent(cmd)),
            port,
            writes,
            open,
        }) => {
            let refused = if *writes {
                Some("--writes can't be used with `serve agent`: the agent is always read-only")
            } else if *open {
                Some("--open can't be used with `serve agent`: the agent opens no page")
            } else if port.is_some() {
                Some("--port goes after the subcommand: `serve agent install --port N`")
            } else {
                None
            };
            if let Some(why) = refused {
                return Err(CliError::Usage(why.into()));
            }
            let s = match cmd {
                AgentCmd::Install { port } => {
                    let cfg = config::load(cfg_path)?;
                    schedule::agent_install(port.unwrap_or(cfg.port()), cfg_path)?
                }
                AgentCmd::Remove => schedule::agent_remove()?,
                AgentCmd::Status => schedule::agent_status()?,
                AgentCmd::Restart => schedule::agent_restart()?,
            };
            output::emit(json_mode, "creator-portal-serve-agent", to_value(&s), |v| {
                output::kv(v, 0)
            });
            Ok(())
        }
        Command::Serve(a) => {
            let cfg = config::load(cfg_path)?;
            let opts = server::Options {
                port: a.port.unwrap_or(cfg.port()),
                writes: a.writes,
                config_path: cli.config.clone(),
            };
            let (open, writes) = (a.open, a.writes);
            server::serve(opts, |url| {
                if json_mode {
                    output::json(&output::tagged(
                        "creator-portal-serve",
                        json!({"url": url, "writes": writes}),
                    ));
                } else {
                    eprintln!(
                        "creator-portal on {url} ({}); Ctrl-C stops it",
                        if writes { "writes on" } else { "read-only" }
                    );
                }
                if open {
                    let _ = std::process::Command::new("open").arg(url).status();
                }
            })
        }
        Command::Snapshot(a) => {
            let cfg = config::load(cfg_path)?;
            // `website` and `affiliate` name the reads beside the platforms.
            for p in a
                .platforms
                .iter()
                .filter(|p| *p != "website" && *p != "affiliate")
            {
                cfg.platform(p)?;
            }
            let mut store = open_store()?;
            let opts = snapshot::Options {
                scheduled: a.scheduled,
                again: a.again,
                only: a.platforms.clone(),
            };
            let r = snapshot::run(&cfg, &mut store, &opts)?;
            output::emit(json_mode, "creator-portal-snapshot", to_value(&r), |_| {
                println!("hour {}", r.hour);
                let rows: Vec<Value> = r
                    .platforms
                    .iter()
                    .map(|p| {
                        json!({"platform": p.platform, "state": p.state, "posts": p.posts,
                               "detail": p.detail.clone().unwrap_or_else(|| p.warnings.join("; "))})
                    })
                    .collect();
                output::table(&rows);
                if let Some(i) = &r.imported {
                    if i.lines > 0 {
                        println!(
                            "imported {} lines of {} ({} hourly counts)",
                            i.lines, i.path, i.counts
                        );
                    }
                }
                if let Some(w) = &r.website {
                    match &w.problem {
                        Some(why) if w.state != "ok" => println!("website: {} ({why})", w.state),
                        _ => println!("website: {}", w.state),
                    }
                }
                if let Some(w) = &r.affiliate {
                    match &w.problem {
                        Some(why) if w.state != "ok" && w.state != "waiting" => {
                            println!("affiliate: {} ({why})", w.state)
                        }
                        _ => println!("affiliate: {}", w.state),
                    }
                }
                if let Some(e) = &r.import_error {
                    eprintln!("warning: counts log not imported: {e}");
                }
                if let Some(a) = &r.alert {
                    if a.sent {
                        println!("alert sent: {} platform(s)", a.events.len());
                    }
                    if let Some(e) = &a.error {
                        let again = if a.sent || a.events.is_empty() {
                            ""
                        } else {
                            "; the next scheduled run tells it again"
                        };
                        eprintln!("warning: alert: {e}{again}");
                    }
                }
                if let Some(s) = &r.health {
                    if s.sent {
                        println!("health alert sent: {} incident(s)", s.events.len());
                    }
                    if let Some(e) = &s.error {
                        eprintln!("warning: health alert: {e}");
                    }
                }
                if let Some(f) = &r.followers {
                    if f.sent {
                        println!("followers card sent for {}", f.day);
                    }
                    if let Some(e) = &f.error {
                        let again = if f.sent || f.unchanged {
                            ""
                        } else {
                            "; the next scheduled run today tries again"
                        };
                        eprintln!("warning: followers card: {e}{again}");
                    }
                }
                if let Some(b) = &r.backup {
                    println!("backup: {b}");
                }
            });
            Ok(())
        }
        Command::Status => {
            let cfg = config::load(cfg_path)?;
            let store = open_store()?;
            let st = views::status(&cfg, &store)?;
            let sched = schedule::status(&schedule::SNAPSHOT).ok();
            let alerts = alert::status(&cfg, &store);
            let card = followers::status(&cfg, &store);
            let this_hour = store::hour_of(jiff::Timestamp::now());
            let extra: serde_json::Map<String, Value> = cfg
                .platforms()
                .iter()
                .filter(|p| platforms::Cli::lists_follows(p))
                .map(|p| {
                    (
                        p.name.clone(),
                        extra::status(&store.dir, &p.name, &this_hour),
                    )
                })
                .filter(|(_, v)| !v.is_null())
                .collect();
            let doc = json!({"extra_reads": extra, "data_dir": store.dir.display().to_string(), "schedule": sched, "alerts": alerts, "followers_card": card, "platforms": st});
            output::emit(json_mode, "creator-portal-status", doc, |_| {
                println!("data: {}", store.dir.display());
                if let Some(s) = &sched {
                    let state = if s.loaded {
                        "loaded, hourly"
                    } else if s.installed {
                        "installed, not loaded"
                    } else {
                        "not installed"
                    };
                    println!("schedule: {state}");
                }
                for (name, e) in &extra {
                    if let Some(why) = e["error"].as_str() {
                        println!("extra reads: {name}: {why}");
                        continue;
                    }
                    let day = &e["last_24_hours"];
                    println!(
                        "extra reads: {name}: every {} h, next {}; last 24 h: {} runs, {} calls, at least {} requests, {} refused",
                        e["every_hours"], e["next"].as_str().unwrap_or(""),
                        day["runs"], day["calls"], day["requests"], day["refused"]
                    );
                }
                if let Some(a) = &alerts {
                    match a["detail"].as_str() {
                        None => println!("alerts: through {}", a["program"].as_str().unwrap_or("")),
                        Some(why) => println!("alerts: not sent: {why}"),
                    }
                    if let Some(told) = a["told_stopped"].as_object().filter(|t| !t.is_empty()) {
                        let list: Vec<String> = told
                            .iter()
                            .map(|(p, st)| format!("{p} ({})", st.as_str().unwrap_or("")))
                            .collect();
                        println!("alerts: last told stopped: {}", list.join(", "));
                    }
                    if let Some(last) = a["last"].as_object() {
                        let hour = last["hour"].as_str().unwrap_or("");
                        let names: Vec<&str> = last["platforms"]
                            .as_array()
                            .map(|v| v.iter().filter_map(|p| p.as_str()).collect())
                            .unwrap_or_default();
                        if last["sent"] == true {
                            println!(
                                "alerts: last sent for the run of {hour}: {}",
                                names.join(", ")
                            );
                        } else {
                            println!(
                                "alerts: not sent for the run of {hour} ({}): {}",
                                names.join(", "),
                                last["error"].as_str().unwrap_or("")
                            );
                        }
                    }
                    if let Some(e) = a["told_error"].as_str() {
                        println!("alerts: {e}");
                    }
                }
                if let Some(f) = &card {
                    let hour = f["hour"].as_u64().unwrap_or_default();
                    match f["detail"].as_str() {
                        None => println!(
                            "followers card: daily from {hour}:00 through {}",
                            f["program"].as_str().unwrap_or("")
                        ),
                        Some(why) => println!("followers card: not sent: {why}"),
                    }
                    if let Some(last) = f["last"].as_object() {
                        let error = last
                            .get("error")
                            .and_then(Value::as_str)
                            .map(|e| format!(": {e}"))
                            .unwrap_or_default();
                        println!(
                            "followers card: {} on {}{error}",
                            last["outcome"].as_str().unwrap_or(""),
                            last["day"].as_str().unwrap_or("")
                        );
                    }
                    if let Some(e) = f["kept_error"].as_str() {
                        println!("followers card: {e}");
                    }
                }
                let rows: Vec<Value> = st
                    .iter()
                    .map(|p| json!({"platform": p.platform, "profile": p.profile.as_deref().unwrap_or("-"), "read_every": format!("{} h", p.read_every), "state": p.state, "last_ok": p.last_ok, "detail": p.detail}))
                    .collect();
                output::table(&rows);
            });
            Ok(())
        }
        Command::Designs => {
            let cfg = config::load(cfg_path)?;
            let store = open_store()?;
            let c = views::content(&store, &views::records(&cfg, &store)?)?;
            output::emit(json_mode, "creator-portal-designs", to_value(&c), |_| {
                for w in &c.warnings {
                    eprintln!("warning: {w}");
                }
                for d in &c.designs {
                    let series = d
                        .series_title
                        .as_deref()
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default();
                    println!("{}{series}", d.title);
                    for p in &d.posts {
                        println!("  {}", post_line(p));
                    }
                }
                if !c.unjoined.is_empty() {
                    println!(
                        "not joined to a design: {} posts (`creator-portal posts --unjoined`)",
                        c.unjoined.len()
                    );
                }
            });
            Ok(())
        }
        Command::Posts { platform, unjoined } => {
            let cfg = config::load(cfg_path)?;
            if let Some(p) = platform {
                cfg.platform(p)?;
            }
            let store = open_store()?;
            let rec = views::records(&cfg, &store)?;
            // The unjoined come from the content view, which suggests designs.
            let all = if *unjoined {
                views::content(&store, &rec)?.unjoined
            } else {
                views::posts(&store, &rec)?
            };
            let posts: Vec<views::PostRow> = all
                .into_iter()
                .filter(|p| platform.as_ref().is_none_or(|x| *x == p.platform))
                .collect();
            output::emit(
                json_mode,
                "creator-portal-posts",
                json!({"items": posts}),
                |_| {
                    for p in &posts {
                        println!("{}", post_line(p));
                    }
                },
            );
            Ok(())
        }
        Command::History { platform, post } => {
            let store = open_store()?;
            let points = views::history(&store, platform, post)?;
            if points.is_empty() {
                return Err(CliError::NotFound(format!(
                    "no stored counts for {platform} post {post}"
                )));
            }
            let doc = json!({"platform": platform, "post": post, "points": points});
            output::emit(json_mode, "creator-portal-history", doc, |_| {
                let rows: Vec<Value> = points
                    .iter()
                    .map(|p| {
                        let c = &p.counts;
                        json!({"hour": p.hour, "views": c.views, "likes": c.likes, "comments": c.comments,
                               "shares": c.shares, "saves": c.saves, "stored": p.stored})
                    })
                    .collect();
                output::table(&rows);
            });
            Ok(())
        }
        Command::Reception { days } => {
            if !(1..=800).contains(days) {
                return Err(CliError::Usage("--days must be 1-800".into()));
            }
            let cfg = config::load(cfg_path)?;
            let store = open_store()?;
            let r = views::reception(&cfg, &store, &views::records(&cfg, &store)?, *days)?;
            output::emit(json_mode, "creator-portal-reception", to_value(&r), |_| {
                println!("since {} ({} hours)", r.since, r.hours.len());
                let last = |l: &views::Line| l.values.iter().rev().find_map(|v| *v);
                let rows: Vec<Value> = r
                    .followers
                    .iter()
                    .map(|l| {
                        let views = r.platform_totals["views"]
                            .iter()
                            .find(|x| x.key == l.key)
                            .and_then(last);
                        json!({"platform": l.key, "followers": last(l), "views": views})
                    })
                    .collect();
                output::table(&rows);
                for s in &r.series {
                    let views = s.totals["views"].map_or("not reported".into(), |v| v.to_string());
                    println!("{}: {} posts, {views} views", s.title, s.posts);
                }
            });
            Ok(())
        }
        Command::Playlists { cmd } => {
            let cfg = config::load(cfg_path)?;
            let data = paths::ensure_data_dir()?;
            let store = Store::open(&data)?;
            let rec = views::records(&cfg, &store)?;
            if let Some(PlaylistsCmd::Refresh { live }) = cmd {
                let r = playlists::refresh(&cfg, &store, &rec, &data, *live);
                let failed = !r.problems.is_empty();
                output::emit(
                    json_mode,
                    "creator-portal-playlists-refresh",
                    to_value(&r),
                    |_| {
                        if let Some(n) = r.live {
                            println!("read {n} of the account's playlists");
                        }
                        match r.flow {
                        Some(0) => println!("measured every cut"),
                        Some(_) => println!("measured every cut; a playlist's members differ from the library's"),
                        None => {}
                    }
                        for p in &r.problems {
                            eprintln!("problem: {p}");
                        }
                    },
                );
                if failed {
                    exit_after_document();
                }
                return Ok(());
            }
            let v = playlists::view(&cfg, &store, &rec, &data)?;
            output::emit(json_mode, "creator-portal-playlists", to_value(&v), |_| {
                for p in &v.problems {
                    eprintln!("warning: {p}");
                }
                for l in &v.playlists {
                    println!(
                        "{}  {} items, {} stored, views {}",
                        l.name,
                        l.items.len(),
                        l.totals.stored,
                        l.totals.totals.views.map_or("—".into(), |n| n.to_string())
                    );
                }
                for pg in &v.custom_pages {
                    println!(
                        "page {}  {}  {} items",
                        pg.page,
                        pg.name.as_deref().unwrap_or(""),
                        pg.items.len()
                    );
                }
            });
            Ok(())
        }
        Command::Calendar { from, to } => {
            let from = from.clone().unwrap_or_else(|| "0000-01-01".into());
            let to = to.clone().unwrap_or_else(|| "9999-12-31".into());
            if from > to {
                return Err(CliError::Usage("--from is after --to".into()));
            }
            let cfg = config::load(cfg_path)?;
            let store = open_store()?;
            let v = views::calendar(&store, &views::records(&cfg, &store)?, &from, &to)?;
            output::emit(json_mode, "creator-portal-calendar", to_value(&v), |_| {
                for w in &v.warnings {
                    eprintln!("warning: {w}");
                }
                for e in &v.entries {
                    println!("{}  {}", e.date, e.title);
                    for s in &e.slots {
                        // One line per slot, its last column an address or
                        // nothing; why, and who found it, on lines of their own.
                        let what = match (&s.post, &s.url, &s.perhaps) {
                            (Some(p), _, _) => {
                                format!("out: {}", p.url.clone().unwrap_or_else(|| p.id.clone()))
                            }
                            (None, Some(u), _) if s.state == "out" => format!("out: {u}"),
                            (None, _, Some(p)) => format!("perhaps {} (link it)", p.id),
                            _ => String::new(),
                        };
                        let planned = s.planned_local.as_deref().unwrap_or("not planned");
                        println!("  {:<10} {planned:<16} {:<8} {what}", s.platform, s.state);
                        if s.post.is_none() && s.seen_by == Some("scheduler") {
                            println!("      found by the scheduler");
                        }
                        for line in s.reason.iter().chain(&s.error) {
                            println!("      {line}");
                        }
                    }
                }
            });
            Ok(())
        }
        Command::Inbox { platforms } => {
            let cfg = config::load(cfg_path)?;
            for p in platforms {
                cfg.platform(p)?;
            }
            let data = paths::ensure_data_dir()?;
            Store::open(&data)?;
            let i = inbox::read(&cfg, &data, platforms);
            let _ = inbox::keep_seen(&data, &i);
            output::emit(json_mode, "creator-portal-inbox", to_value(&i), |_| {
                for p in i.platforms.iter().filter(|p| p.state != "ok") {
                    eprintln!(
                        "{}: {}: {}",
                        p.platform,
                        p.state,
                        p.detail.as_deref().unwrap_or("")
                    );
                }
                for w in &i.unanswered {
                    println!(
                        "{} {} on {} by {}: {}",
                        w.platform,
                        w.comment_id,
                        w.post.as_deref().unwrap_or(&w.post_id),
                        pk_cli_social::one_line(&w.author, 40),
                        pk_cli_social::one_line(&w.text, 100)
                    );
                }
                if i.unanswered.is_empty() {
                    println!("nothing waiting");
                }
            });
            Ok(())
        }
        Command::Comments {
            platform,
            post,
            kept,
        } => comments(cli, platform, post, *kept),
        Command::People { cmd } => people_cmd(cli, cmd.as_ref()),
        Command::Reply(a) => reply(cli, a),
        Command::Link {
            suggested: true,
            dry_run,
            force,
            ..
        } => link_suggested(cli, *dry_run, *force),
        Command::Link {
            platform,
            post,
            design,
            remove,
            ..
        } => {
            let (Some(platform), Some(post)) = (platform, post) else {
                return Err(CliError::Usage("name the platform and the post".into()));
            };
            if design.is_none() && !remove {
                return Err(CliError::Usage("name the design, or pass --remove".into()));
            }
            let cfg = config::load(cfg_path)?;
            cfg.platform(platform)?;
            let store = open_store()?;
            store.link(platform, post, design.as_deref())?;
            let doc = json!({"platform": platform, "post": post, "design": design});
            output::emit(json_mode, "creator-portal-link", doc, |_| match design {
                Some(d) => println!("{platform} {post} is {d}"),
                None => println!("{platform} {post}: hand-made join removed"),
            });
            Ok(())
        }
        Command::Release { platform } => {
            let cfg = config::load(cfg_path)?;
            cfg.platform(platform)?;
            let store = open_store()?;
            let held = store.clear_hold(platform)?;
            output::emit(
                json_mode,
                "creator-portal-release",
                json!({"platform": platform, "was_held": held}),
                |_| {
                    println!(
                        "{platform}: {}",
                        if held { "hold lifted" } else { "was not held" }
                    );
                },
            );
            Ok(())
        }
        Command::Recheck { platform } => {
            let cfg = config::load(cfg_path)?;
            let store = open_store()?;
            let r = recheck::run(&cfg, &store, platform)?;
            output::emit(json_mode, "creator-portal-recheck", to_value(&r), |_| {
                let detail = r.detail.as_deref().unwrap_or("");
                println!("{platform}: {} ({detail})", r.state);
                if !r.cleared.is_empty() {
                    println!("cleared: {}", r.cleared.join(", "));
                }
            });
            match r.exit_code() {
                0 => Ok(()),
                code => std::process::exit(code),
            }
        }
        Command::Followers { send } => {
            let cfg = config::load(cfg_path)?;
            let store = open_store()?;
            let rows = followers::report(&cfg, &store)?;
            let mut sent = None;
            if *send {
                let now = jiff::Zoned::now();
                sent = Some(followers::send_now(&cfg, &store, &rows, &now)?);
            }
            let program = sent.as_ref().map(|(p, _)| p.display().to_string());
            let note = sent.as_ref().and_then(|(_, n)| n.clone());
            output::emit(
                json_mode,
                "creator-portal-followers",
                json!({"platforms": rows, "changed": followers::changed(&rows),
                       "text": followers::text(&rows), "blocks": followers::blocks(&rows),
                       "sent": program.is_some(), "program": program, "note": note}),
                |_| {
                    println!("{}", followers::table(&rows));
                    for r in &rows {
                        if let Some(at) = &r.at {
                            println!("{}: read {at}", r.platform);
                        }
                    }
                    if let Some(p) = &program {
                        println!(
                            "sent through {p}; scheduled snapshots send the day's card through it"
                        );
                    }
                    if let Some(n) = &note {
                        eprintln!("warning: {n}");
                    }
                },
            );
            Ok(())
        }
        Command::Alert { text } => {
            let cfg = config::load(cfg_path)?;
            let store = open_store()?;
            let (path, skipped) = match text {
                Some(t) => alert::send_now(&cfg, &store, t)?,
                None => (alert::allow(&cfg, &store)?, None),
            };
            // `sent`: a message was posted. `allowed`: scheduled runs may.
            let sent = text.is_some();
            output::emit(
                json_mode,
                "creator-portal-alert",
                json!({"sent": sent, "allowed": true, "program": path.display().to_string(), "note": skipped}),
                |_| {
                    println!(
                        "{} {}; scheduled runs send their alerts through it",
                        if sent {
                            "sent through"
                        } else {
                            "nothing posted; allowed"
                        },
                        path.display()
                    );
                    if let Some(n) = &skipped {
                        eprintln!("warning: {n}");
                    }
                },
            );
            Ok(())
        }
        Command::Backup(BackupArgs { cmd: Some(cmd) }) => backup_cmd(cli, cmd),
        Command::Backup(BackupArgs { cmd: None }) => {
            let store = open_store()?;
            // Named by the second: an older one is never taken for it.
            let p = store.copy_to(&store::label("manual"))?;
            store::prune(&store.dir, "manual");
            output::emit(
                json_mode,
                "creator-portal-backup",
                json!({"path": p.display().to_string()}),
                |_| {
                    println!("{}", p.display());
                },
            );
            Ok(())
        }
        Command::Schedule(cmd) => schedule_cmd(cli, &schedule::SNAPSHOT, cmd),
        Command::Publish(a) => publish_cmd(cli, a),
        Command::Drive(a) => publish::drive()?.run(
            &a.command,
            publish::profile(a.profile.as_deref()),
            json_mode,
            cli.common.interactive(),
        ),
        Command::Config(cmd) => config_cmd(cli, cmd),
        Command::Ledger(cmd) => ledger_cmd(cli, cmd),
        Command::Completions { shell } => {
            clap_complete::generate(*shell, &mut Cli::command(), BIN, &mut std::io::stdout());
            Ok(())
        }
        Command::Website(a) => {
            let cfg = config::load(cfg_path)?;
            let store = open_store()?;
            if let Some(WebsiteCmd::Read) = a.cmd {
                if website::configured(&cfg).is_none() {
                    return Err(CliError::Usage("the Website source is not set up".into()).with_remedy(
                        "`creator-portal config set website_account <Cloudflare account id>` and `creator-portal config set website_host <host>`",
                    ));
                }
                let r = website::read(&cfg, &store, false)?;
                output::emit(
                    json_mode,
                    "creator-portal-website-read",
                    to_value(&r),
                    |_| {
                        match (&r.state[..], &r.from, &r.to) {
                            ("ok", Some(f), Some(t)) => println!("read {f} to {t} (UTC days)"),
                            _ => println!(
                                "not read ({}): {}",
                                r.state,
                                r.problem.as_deref().unwrap_or("")
                            ),
                        }
                        if r.partial {
                            println!("some breakdowns reached Cloudflare's limit: their smallest entries are missing");
                        }
                    },
                );
                return if r.state == "ok" {
                    Ok(())
                } else {
                    std::process::exit(if r.state == "token" || r.state == "allow" {
                        3
                    } else {
                        5
                    })
                };
            }
            let v = website::view(&cfg, &store, a.days)?;
            output::emit(json_mode, "creator-portal-website", to_value(&v), |_| {
                if !v.configured {
                    println!("not set up: config set website_account and website_host");
                    return;
                }
                println!(
                    "{}: {} visits, {} page views over {} days ({} read); last read {}",
                    v.host.as_deref().unwrap_or(""),
                    v.visits,
                    v.views,
                    v.days.len(),
                    v.days_read,
                    v.read.last_ok.as_deref().unwrap_or("never")
                );
                if let Some(p) = &v.read.problem {
                    println!("last try ({}): {p}", v.read.state);
                }
                for (title, list) in [
                    ("pages", &v.pages),
                    ("from", &v.sources),
                    ("countries", &v.countries),
                ] {
                    if list.is_empty() {
                        continue;
                    }
                    println!("{title}:");
                    for e in list {
                        let k = if e.key.is_empty() {
                            "(none said)"
                        } else {
                            &e.key
                        };
                        println!("  {:<40} {:>7} visits {:>7} views", k, e.visits, e.views);
                    }
                }
            });
            Ok(())
        }
        Command::Health => {
            let cfg = config::load(cfg_path)?;
            let store = open_store()?;
            let h = health::check(&cfg, &store);
            let mut v = to_value(&h);
            v["schema"] = json!(health::SCHEMA);
            output::emit(json_mode, health::SCHEMA, v, |_| {
                println!("{}", h.line);
                let rows: Vec<Value> = h
                    .jobs
                    .iter()
                    .map(|j| {
                        json!({"name": j.name, "label": j.label, "state": j.state,
                               "last_run": j.last_run, "last_exit": j.last_exit, "detail": j.detail})
                    })
                    .collect();
                output::table(&rows);
                let all = h.stops.iter().map(|s| ("stop", s));
                for (kind, s) in all.chain(h.warnings.iter().map(|s| ("warning", s))) {
                    let told = match (&s.told_by, s.untold) {
                        (_, true) => "not told: the alert command is what stopped".to_string(),
                        (Some(t), _) => format!("told by {t}"),
                        _ if s.warning => "not told: nothing is stopped yet".to_string(),
                        (None, _) => "told by these alerts".to_string(),
                    };
                    let remedy = s
                        .remedy
                        .as_deref()
                        .map(|r| format!(". Run by hand: `{r}`"))
                        .unwrap_or_default();
                    println!(
                        "{kind}: {} ({}): {}{remedy} [{told}]",
                        s.what, s.source, s.why
                    );
                }
                if let Some((at, f)) = h
                    .backup
                    .as_ref()
                    .and_then(|b| b.last_ok.as_ref().zip(b.file.as_ref()))
                {
                    println!("copy off this Mac: {f}, checked at {at}");
                }
                for p in &h.problems {
                    eprintln!("could not check: {p}");
                }
            });
            Ok(())
        }
        Command::Affiliate(a) => {
            let cfg = config::load(cfg_path)?;
            let store = open_store()?;
            if let Some(AffiliateCmd::Read) = a.cmd {
                if affiliate::configured(&cfg).is_none() {
                    return Err(CliError::Usage("the Affiliate source is not set up".into())
                        .with_remedy(
                            "`creator-portal config set affiliate_profile <amz-assoc profile>`",
                        ));
                }
                let r = affiliate::read(&cfg, &store, false)?;
                output::emit(
                    json_mode,
                    "creator-portal-affiliate-read",
                    to_value(&r),
                    |_| {
                        match (&r.state[..], &r.from, &r.to) {
                            ("ok", Some(f), Some(t)) => println!("read {f} to {t}"),
                            _ => println!(
                                "not read ({}): {}",
                                r.state,
                                r.problem.as_deref().unwrap_or("")
                            ),
                        }
                        if r.state == "ok" {
                            if let Some(p) = &r.problem {
                                println!("partly: {p}");
                            }
                        }
                        if let Some(fix) = &r.remedy {
                            println!("to fix: {fix}");
                        }
                    },
                );
                return if r.state == "ok" {
                    Ok(())
                } else {
                    std::process::exit(if r.state == "signin" { 3 } else { 5 })
                };
            }
            let v = affiliate::view(&cfg, &store, a.days)?;
            output::emit(json_mode, "creator-portal-affiliate", to_value(&v), |_| {
                if !v.configured {
                    println!("not set up: config set affiliate_profile");
                    return;
                }
                let t = &v.totals;
                println!(
                    "{}: {} clicks, {} items ordered, {} {} earned over {} days ({} read); last read {}",
                    v.store_id.as_deref().unwrap_or("(never read)"),
                    t.clicks,
                    t.items_ordered,
                    t.earnings,
                    v.currency.as_deref().unwrap_or(""),
                    v.days.len(),
                    v.days_read,
                    v.read.last_ok.as_deref().unwrap_or("never")
                );
                if let Some(p) = &v.read.problem {
                    println!("last try ({}): {p}", v.read.state);
                }
                if let Some(fix) = &v.read.remedy {
                    println!("to fix: {fix}");
                }
                for n in &v.notices {
                    println!("Amazon says ({}): {}", n.kind, n.text);
                }
                if let Some(i) = &v.items {
                    println!("products, {} to {}:", i.from, i.to);
                    for p in &i.list {
                        println!(
                            "  {:<50} {:>5} clicks {:>4} ordered {:>9} earned",
                            p.title, p.clicks, p.items_ordered, p.earnings
                        );
                    }
                }
            });
            Ok(())
        }
        Command::Info => {
            let info = CliInfo::new(
                BIN,
                env!("CARGO_PKG_VERSION"),
                &format!("https://github.com/{REPO}"),
                AuthInfo {
                    required: false,
                    method: "none".into(),
                    login_hint: None,
                },
                &[
                    "serve",
                    "snapshot",
                    "status",
                    "designs",
                    "posts",
                    "history",
                    "reception",
                    "calendar",
                    "inbox",
                    "reply",
                    "link",
                    "release",
                    "recheck",
                    "backup",
                    "schedule",
                    "publish",
                    "drive",
                    "ledger",
                    "website",
                    "affiliate",
                    "health",
                ],
            )
            .with_build(pk_cli_core::build_info!());
            output::json(&to_value(&info));
            Ok(())
        }
    }
}

fn post_line(p: &views::PostRow) -> String {
    let n = |v: Option<u64>| v.map_or("-".to_string(), |x| x.to_string());
    let c = &p.counts;
    format!(
        "{:<10} {:<14} {:<11} views {:>6}  likes {:>5}  comments {:>4}  {}  (as of {})",
        p.platform,
        p.id,
        p.published_at
            .as_deref()
            .map(|t| &t[..t.len().min(10)])
            .unwrap_or("unpublished"),
        n(c.views),
        n(c.likes),
        n(c.comments),
        pk_cli_social::one_line(
            p.title.as_deref().or(p.caption.as_deref()).unwrap_or(""),
            40
        ),
        p.as_of.as_deref().unwrap_or("never"),
    )
}

fn comments(cli: &Cli, platform: &str, post: &str, kept: bool) -> Result<(), CliError> {
    let cfg = config::load(cli.config.as_deref())?;
    cfg.platform(platform)?;
    let data = paths::ensure_data_dir()?;
    let thread = if kept {
        people::kept_thread(&data, platform, post)
            .map_err(CliError::Other)?
            .ok_or_else(|| CliError::NotFound(format!("{platform} post {post} was never read")))?
    } else {
        people::read_thread(&cfg, &data, platform, post).map_err(|p| {
            refusal(inbox::Refusal {
                state: p.state.into(),
                detail: p.detail,
            })
        })?
    };
    let doc = json!({"platform": platform, "post": post, "thread": to_value(&thread)});
    output::emit(cli.common.json, "creator-portal-comments", doc, |_| {
        let line = |c: &pk_cli_social::Comment, under: &str| {
            println!(
                "{under}{} {} {}: {}",
                c.comment_id,
                c.created_at.as_deref().unwrap_or("-"),
                if c.yours {
                    "you".into()
                } else {
                    pk_cli_social::one_line(&c.author, 40)
                },
                pk_cli_social::one_line(&c.text, 200)
            );
        };
        for c in &thread.comments {
            line(c, "");
            c.replies.iter().for_each(|r| line(r, "  "));
        }
        println!(
            "{} read at {}{}",
            thread.comments.len(),
            thread.read_at,
            if thread.more {
                "; the post has more"
            } else {
                ""
            }
        );
    });
    Ok(())
}

fn schedule_cmd(cli: &Cli, job: &schedule::Job, cmd: &ScheduleCmd) -> Result<(), CliError> {
    let s = match cmd {
        ScheduleCmd::Install => schedule::install(job, cli.config.as_deref())?,
        ScheduleCmd::Remove => schedule::remove(job)?,
        ScheduleCmd::Status => schedule::status(job)?,
    };
    output::emit(
        cli.common.json,
        "creator-portal-schedule",
        to_value(&s),
        |v| output::kv(v, 0),
    );
    Ok(())
}

fn backup_cmd(cli: &Cli, cmd: &BackupCmd) -> Result<(), CliError> {
    let cfg = config::load(cli.config.as_deref())?;
    let data = paths::ensure_data_dir()?;
    let said = |schema: &str, c: &offsite::Copied| {
        let here = store::daily_backups(&data).pop();
        let mut doc = to_value(c);
        doc["backup_drive"] = json!(cfg.backup_drive);
        doc["newest_here"] = json!(here.as_ref().map(|p| p.display().to_string()));
        output::emit(cli.common.json, schema, doc, |_| {
            match &here {
                Some(p) => println!("newest daily backup here: {}", p.display()),
                None => println!("no daily backup here yet"),
            }
            match (&cfg.backup_drive, &c.file, &c.last_ok) {
                (None, ..) => println!("no copy off this computer: backup_drive is not set"),
                (_, Some(f), Some(at)) => println!(
                    "on Drive: {f}, {} KB, its md5 checked at {at}",
                    c.bytes.unwrap_or(0).div_ceil(1024)
                ),
                _ => println!("no copy on Drive yet"),
            }
            if let (Some(why), Some(at)) = (&c.problem, &c.last_try) {
                println!("not uploaded at {at}: {why}");
            }
        })
    };
    match cmd {
        BackupCmd::Status => {
            said("creator-portal-backup-status", &offsite::status(&data));
            Ok(())
        }
        BackupCmd::Upload { adopt } => {
            // Bringing the store up makes today's backup when there is none.
            Store::open(&data)?.daily_backup()?;
            let done = offsite::upload(&cfg, &data, *adopt, publish::drive)?;
            said("creator-portal-backup-upload", &done);
            Ok(())
        }
        BackupCmd::Restore {
            file,
            day,
            dry_run,
            force,
            ..
        } => {
            if !dry_run {
                confirm::require_confirmable(
                    *force,
                    cli.common.interactive(),
                    "restoring a backup",
                )?;
            }
            let day = day.map(|d| d.to_string());
            let from = match file {
                Some(f) => offsite::From::File(f),
                None => offsite::From::Drive(day.as_deref()),
            };
            let ready = offsite::fetch(&cfg, &from, publish::drive)?;
            let h = &ready.holds;
            let holds = format!(
                "{}: {} posts, {} readings, {} to {}",
                ready.name,
                h.posts,
                h.counts,
                h.first_hour.as_deref().unwrap_or("-"),
                h.last_hour.as_deref().unwrap_or("-")
            );
            let emit = |restored: Option<&offsite::Restored>| {
                let doc = json!({"from": ready.name, "holds": h, "restored": restored.is_some(),
                                 "before": restored.and_then(|r| r.before.clone())});
                output::emit(
                    cli.common.json,
                    "creator-portal-backup-restore",
                    doc,
                    |_| match restored {
                        None => println!("whole, and not put back: {holds}"),
                        Some(r) => {
                            println!("restored {holds}");
                            if let Some(b) = &r.before {
                                println!("the store as it was: {b}");
                            }
                        }
                    },
                )
            };
            if *dry_run {
                emit(None);
                return Ok(());
            }
            confirm::gate(
                &cli.common,
                *force,
                &format!("Replace the store in {} with {holds}?", data.display()),
            )?;
            emit(Some(&offsite::restore(&data, &ready)?));
            Ok(())
        }
    }
}

fn publish_cmd(cli: &Cli, a: &PublishArgs) -> Result<(), CliError> {
    let cfg = config::load(cli.config.as_deref())?;
    let data = paths::ensure_data_dir()?;
    let said = |p: &publish::Published| {
        output::emit(
            cli.common.json,
            "creator-portal-publish",
            to_value(p),
            |_| {
                match (&p.last_ok, p.bytes) {
                    (Some(at), Some(n)) => println!("uploaded at {at}: {} KB", n.div_ceil(1024)),
                    _ => println!("never uploaded"),
                }
                if let (Some(why), Some(at)) = (&p.problem, &p.last_try) {
                    println!("not uploaded at {at}: {why}");
                }
            },
        )
    };
    match (&a.cmd, &a.out) {
        (Some(PublishCmd::Schedule(cmd)), _) => schedule_cmd(cli, &schedule::PUBLISH, cmd),
        (Some(PublishCmd::Status), _) => {
            said(&publish::status(&data));
            Ok(())
        }
        (None, Some(file)) => {
            let store = Store::open(&data)?;
            let bytes = phone::packed(&phone::document(&cfg, &store, &data)?)?;
            std::fs::write(file, &bytes)
                .map_err(|e| CliError::Other(format!("{}: {e}", file.display())))?;
            let doc = json!({"path": file.display().to_string(), "bytes": bytes.len()});
            output::emit(cli.common.json, "creator-portal-publish-out", doc, |_| {
                println!("{}: {} KB", file.display(), bytes.len().div_ceil(1024))
            });
            Ok(())
        }
        (None, None) => {
            let store = Store::open(&data)?;
            // With only `backup_drive` set, there is no phone copy to make.
            let published = if cfg.phone_drive.is_none() && cfg.backup_drive.is_some() {
                Ok(publish::status(&data))
            } else {
                publish::publish(&cfg, &store, &data, a.scheduled)
            };
            // The store's backup goes by the same job, whatever became of
            // the phone copy. Its failure is for the Health card, which
            // gives it a day, not for this command's exit code.
            if cfg.backup_drive.is_some() {
                let connect = if a.scheduled {
                    publish::unwatched
                } else {
                    publish::drive
                };
                if let Err(e) = offsite::upload(&cfg, &data, false, connect) {
                    eprintln!("warning: the store's backup was not uploaded: {e}");
                }
            }
            // The other hourly job checks the jobs too, so a stopped
            // snapshot is still told. Its words go to the job's log.
            if a.scheduled {
                if let Some(s) = health::after_run(&cfg, &store) {
                    if s.sent {
                        eprintln!("health alert sent: {} incident(s)", s.events.len());
                    }
                    if let Some(e) = &s.error {
                        eprintln!("warning: health alert: {e}");
                    }
                }
            }
            said(&published?);
            Ok(())
        }
    }
}

fn people_forget(cli: &Cli, platform: &str, dry_run: bool, force: bool) -> Result<(), CliError> {
    let data = paths::ensure_data_dir()?;
    let names = |files: &[std::path::PathBuf]| -> Vec<String> {
        files.iter().map(|f| f.display().to_string()).collect()
    };
    let standing = names(&people::forgettable(&data, platform));
    let emit = |deleted: &[String]| {
        output::emit(
            cli.common.json,
            "creator-portal-people-forget",
            json!({"platform": platform, "dry_run": dry_run, "would_delete": standing, "deleted": deleted}),
            |_| match (standing.as_slice(), dry_run) {
                ([], _) => println!("nothing is kept for {platform}"),
                (files, true) => files.iter().for_each(|f| println!("would delete {f}")),
                _ => deleted.iter().for_each(|f| println!("deleted {f}")),
            },
        );
    };
    if dry_run || standing.is_empty() {
        emit(&[]);
        return Ok(());
    }
    confirm::gate(
        &cli.common,
        force,
        &format!("Delete the comments and follower lists kept for {platform}?"),
    )?;
    emit(&names(&people::forget(&data, platform)?));
    Ok(())
}

fn people_cmd(cli: &Cli, cmd: Option<&PeopleCmd>) -> Result<(), CliError> {
    if let Some(PeopleCmd::Forget {
        platform,
        dry_run,
        force,
    }) = cmd
    {
        return people_forget(cli, platform, *dry_run, *force);
    }
    let cfg = config::load(cli.config.as_deref())?;
    let data = paths::ensure_data_dir()?;
    let store = Store::open(&data)?;
    let posts = views::posts(&store, &views::records(&cfg, &store)?)?;
    if let Some(PeopleCmd::Refresh {
        platform,
        comments,
        followers,
    }) = cmd
    {
        cfg.platform(platform)?;
        let asked = [
            (*comments, people::What::Comments),
            (*followers, people::What::Followers),
        ];
        let mut done = Vec::new();
        for (_, what) in asked.into_iter().filter(|(on, _)| *on) {
            done.push(people::refresh(&cfg, &posts, &data, platform, what));
            // A sign-in that failed once would fail, and ask, again.
            if !done.last().unwrap().problems.is_empty() {
                break;
            }
        }
        let problems: Vec<String> = done.iter().flat_map(|r| r.problems.clone()).collect();
        output::emit(
            cli.common.json,
            "creator-portal-people-refresh",
            json!({"done": to_value(&done)}),
            |_| {
                for r in &done {
                    if let Some(f) = &r.set_aside {
                        println!("set aside a copy that could not be used: {f}");
                    }
                    if let Some((read, of)) = r.posts {
                        println!("read the comments on {read} of {of} posts");
                    }
                    for (n, what) in [(r.followers, "followers"), (r.following, "followed")] {
                        if let Some(n) = n {
                            println!("read {n} {what}");
                        }
                    }
                }
                for p in &problems {
                    eprintln!("problem: {p}");
                }
            },
        );
        if !problems.is_empty() {
            exit_after_document();
        }
        return Ok(());
    }
    let v = people::view(&cfg, &posts, &data);
    output::emit(
        cli.common.json,
        "creator-portal-people",
        to_value(&v),
        |_| {
            for p in &v.platforms {
                println!(
                    "{}: {} comments on {} posts read, {} posts not read; followers {}",
                    p.platform,
                    p.comments.comments,
                    p.comments.posts,
                    p.comments.unread,
                    match (&p.followers, &p.no_lists) {
                        (Some(l), _) => format!("{} at {}", l.count, l.read_at),
                        (None, Some(why)) => format!("- ({why})"),
                        (None, None) => "not read yet".into(),
                    }
                );
                for x in &p.people {
                    println!(
                        "  {}: {} comments{}",
                        pk_cli_social::one_line(&x.name, 40),
                        x.comments.map_or("-".into(), |n| n.to_string()),
                        x.last_comment_at
                            .as_deref()
                            .map(|t| format!(", last {t}"))
                            .unwrap_or_default()
                    );
                }
            }
            for p in &v.problems {
                eprintln!("problem: {p}");
            }
        },
    );
    Ok(())
}

/// Exit as an upstream failure when the document already printed says what
/// failed: an error returned from here would print a second one.
fn exit_after_document() -> ! {
    std::process::exit(5)
}

fn refusal(r: inbox::Refusal) -> CliError {
    let msg = format!("{}: {}", r.state, r.detail);
    match r.state.as_str() {
        "invalid" | "profile" | "account" | "never" => CliError::Usage(msg),
        "signin" => CliError::Auth(msg),
        "gone" => CliError::NotFound(msg),
        "blocked" | "unavailable" | "failed" | "timeout" => CliError::Upstream(msg),
        _ => CliError::Other(msg),
    }
}

fn link_suggested(cli: &Cli, dry_run: bool, force: bool) -> Result<(), CliError> {
    let cfg = config::load(cli.config.as_deref())?;
    let store = open_store()?;
    let standing = views::suggestions(&store, &views::records(&cfg, &store)?)?;
    let lines = |items: &[views::Suggestion]| {
        for s in items {
            println!("{} {} -> {}", s.platform, s.post_id, s.design);
        }
    };
    let emit = |would: &[views::Suggestion],
                linked: &[views::Suggestion],
                skipped: &[views::Suggestion]| {
        output::emit(
            cli.common.json,
            "creator-portal-link-suggested",
            json!({"dry_run": dry_run, "would_link": would, "linked": linked, "skipped": skipped}),
            |_| {
                if dry_run {
                    lines(would);
                }
                if would.is_empty() {
                    println!("no suggestion stands");
                } else if !dry_run {
                    println!("linked {} posts", linked.len());
                    if !skipped.is_empty() {
                        println!(
                            "skipped {} (no longer unjoined, or no longer suggested):",
                            skipped.len()
                        );
                        lines(skipped);
                    }
                }
            },
        );
    };
    if dry_run || standing.is_empty() {
        emit(&standing, &[], &[]);
        return Ok(());
    }
    // A run that cannot ask stops here (exit 6), only when there is something to link.
    confirm::require_confirmable(force, cli.common.interactive(), "linking suggested posts")?;
    if !cli.common.json {
        lines(&standing);
    }
    confirm::gate(
        &cli.common,
        force,
        &format!("Link these {} posts to their designs?", standing.len()),
    )?;
    // The records again: a ledger or a link may have changed while it asked.
    let rec = views::records(&cfg, &store)?;
    let (linked, skipped) = views::link_suggested(&store, &rec, &standing)?;
    emit(&standing, &linked, &skipped);
    Ok(())
}

fn reply(cli: &Cli, a: &ReplyArgs) -> Result<(), CliError> {
    let json_mode = cli.common.json;
    let action = inbox::Action {
        platform: a.platform.clone(),
        post_id: a.post.clone(),
        comment_id: a.comment.clone(),
        text: a.text.clone(),
        like: a.like,
    };
    action.check().map_err(CliError::Usage)?;
    let cfg = config::load(cli.config.as_deref())?;
    cfg.platform(&a.platform)?;
    if !a.dry_run {
        // A run that cannot ask stops before any call (exit 6).
        confirm::require_confirmable(a.force, cli.common.interactive(), "sending a reply")?;
    }
    let store = open_store()?;
    let preview = inbox::preview(&cfg, &store, &action).map_err(refusal)?;
    if a.dry_run {
        output::emit(
            json_mode,
            "creator-portal-reply-preview",
            to_value(&preview),
            |_| print_preview(&preview),
        );
        return Ok(());
    }
    if !json_mode {
        print_preview(&preview);
    }
    confirm::gate(&cli.common, a.force, "Send this reply?")?;
    let sent = inbox::send(&cfg, &store, &action).map_err(refusal)?;
    output::emit(json_mode, "creator-portal-reply", to_value(&sent), |_| {
        println!("{}: {}", sent.outcome, sent.detail);
    });
    if sent.outcome != "sent" {
        exit_after_document();
    }
    Ok(())
}

fn print_preview(p: &inbox::Preview) {
    println!(
        "{} post {} comment {}: reply {:?}{}",
        p.action.platform,
        p.action.post_id,
        p.action.comment_id,
        p.action.text,
        if p.action.like { ", and like it" } else { "" }
    );
    println!(
        "{} dry run: would reply {:?}{}",
        p.dry_run.platform,
        p.dry_run.text,
        if p.dry_run.liked == Some(true) {
            " and like the comment"
        } else {
            ""
        }
    );
    for e in &p.earlier {
        println!(
            "earlier attempt {} at {}: {} {}",
            e.id,
            e.at,
            e.outcome,
            e.detail.as_deref().unwrap_or("")
        );
    }
}

fn config_cmd(cli: &Cli, cmd: &ConfigCmd) -> Result<(), CliError> {
    let store = config::store(cli.config.as_deref());
    match cmd {
        ConfigCmd::Show => {
            let cfg: Config = store.load()?;
            let mut v = to_value(&cfg);
            v["platforms"] = to_value(&cfg.platforms());
            v["port"] = json!(cfg.port());
            v["post_limit"] = json!(cfg.post_limit());
            v["data_dir"] = json!(paths::data_dir()?.display().to_string());
            output::emit(cli.common.json, "creator-portal-config", v, |v| {
                output::kv(v, 0)
            });
        }
        ConfigCmd::Path => {
            let p = store.path()?;
            output::emit(
                cli.common.json,
                "creator-portal-config-path",
                json!({"path": p.display().to_string()}),
                |_| println!("{}", p.display()),
            );
        }
        ConfigCmd::Set { key, value } => {
            let mut cfg: Config = store.load()?;
            cfg.set(key, value)?;
            store.save(&cfg)?;
            output::emit(
                cli.common.json,
                "creator-portal-config",
                to_value(&cfg),
                |_| println!("{key} set"),
            );
        }
    }
    Ok(())
}

fn ledger_cmd(cli: &Cli, cmd: &LedgerCmd) -> Result<(), CliError> {
    let store = config::store(cli.config.as_deref());
    let mut cfg: Config = store.load()?;
    match cmd {
        LedgerCmd::List => {}
        LedgerCmd::Add {
            path,
            platform,
            id_key,
        } => {
            cfg.platform(platform)?;
            if id_key.is_empty() {
                return Err(CliError::Usage("--id-key is empty".into()));
            }
            cfg.ledgers.retain(|l| l.path != *path);
            cfg.ledgers.push(LedgerCfg {
                path: path.clone(),
                platform: platform.clone(),
                id_key: id_key.clone(),
            });
            store.save(&cfg)?;
        }
        LedgerCmd::Remove { path } => {
            let before = cfg.ledgers.len();
            cfg.ledgers.retain(|l| l.path != *path);
            if cfg.ledgers.len() == before {
                return Err(CliError::NotFound(format!("no ledger {path}")));
            }
            store.save(&cfg)?;
        }
    }
    output::emit(
        cli.common.json,
        "creator-portal-ledgers",
        json!({"items": cfg.ledgers}),
        |_| {
            for l in &cfg.ledgers {
                println!("{}  ({} ids under {:?})", l.path, l.platform, l.id_key);
            }
        },
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_owner_sets_or_runs_first_is_a_usage_exit() {
        let code = |state: &str| {
            refusal(inbox::Refusal {
                state: state.into(),
                detail: "x".into(),
            })
            .exit_code()
        };
        for state in ["invalid", "profile", "account", "never"] {
            assert_eq!(code(state), 2, "{state}");
        }
        assert_eq!(code("unavailable"), 5);
    }
}
