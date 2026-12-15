//! Playlists: the plan's file of playlists and custom pages (their names,
//! descriptions and intended order), each item's post and design with its
//! newest counts, the account's own lists as last read interactively, and
//! how big each cut between neighbours is, from the plan tool's flow
//! document.
//!
//! Two of these are copies kept in the data directory, refreshed only when a
//! person asks (`playlists refresh`, or the page's button):
//! - the account's lists (`--live`), read with the platform tool's sign-in,
//!   which may ask for the Keychain: never from the hourly job;
//! - the flow document, from the configured plan tool, handed a
//!   `pixoo-community-posts/v1` file written from this store so it needs no
//!   sign-in of its own.
//!
//! Every page view reads those copies; none runs a tool.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use pk_cli_core::CliError;
use pk_cli_social::PostCounts;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{self, Config};
use crate::kept;
use crate::platforms::Cli;
use crate::profile::{self, Watch};
use crate::runner::{self, FileLock, Outcome, PlatformLock};
use crate::store::{self, Store};
use crate::views::{self, PostRow, Records};

pub const PLAN_SCHEMA: &str = "pixoo-playlists/v1";
pub const LIBRARY_SCHEMA: &str = "pixoo-design-playlists/v1";
pub const FLOW_SCHEMA: &str = "pixoo-studio-flow/v1";
/// The kept copy of the account's lists.
const LIVE_SCHEMA: &str = "creator-portal-playlists-live/v1";
const LIVE_FILE: &str = "playlists-live.json";
const FLOW_FILE: &str = "playlists-flow.json";
const POSTS_FILE: &str = "playlists-posts.json";
/// One refresh of the kept copies at a time, and one tune rendered at a
/// time. The underscore keeps both apart from any platform's lock.
const REFRESH_LOCK: &str = "_playlists";
const TUNES_LOCK: &str = "_tunes";
const LIVE_TIMEOUT: Duration = Duration::from_secs(90);
const FLOW_TIMEOUT: Duration = Duration::from_secs(600);
const TUNE_TIMEOUT: Duration = Duration::from_secs(60);

// ---- the plan's file and the library's ------------------------------------------

#[derive(Debug, Deserialize)]
struct PlanFile {
    schema: String,
    #[serde(default)]
    playlists: Vec<PlanList>,
    #[serde(default)]
    custom_pages: Vec<PlanPage>,
}

#[derive(Debug, Deserialize)]
struct PlanList {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    hidden: bool,
    /// Gallery ids, or titles of the account's own posts.
    #[serde(default)]
    items: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct PlanPage {
    page: u32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    seconds: Option<u32>,
    #[serde(default)]
    sound: bool,
    #[serde(default)]
    pingpong: bool,
    #[serde(default)]
    about: Option<String>,
    #[serde(default)]
    items: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct Library {
    schema: String,
    #[serde(default)]
    playlists: Vec<LibraryList>,
}

#[derive(Debug, Deserialize)]
struct LibraryList {
    id: String,
    title: String,
    #[serde(default)]
    soundtrack: Option<String>,
}

// ---- what the page gets -----------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct Playlists {
    /// The plan's file, when one is configured and read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// When the account's lists were last read, interactively.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_read_at: Option<String>,
    /// When the flow document was made, and its thresholds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<FlowMeta>,
    pub playlists: Vec<List>,
    pub custom_pages: Vec<Page>,
    /// Why something is missing: unread files, unknown items.
    pub problems: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct FlowMeta {
    pub read_at: String,
    /// The plan tool's exit: 1 when a playlist's members differ from the library's.
    pub exit: i32,
    pub thresholds: Value,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<Value>,
}

#[derive(Debug, Serialize)]
pub struct List {
    pub name: String,
    pub description: String,
    pub hidden: bool,
    /// The library's id and soundtrack (a `pixoo tune` id), matched by title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soundtrack: Option<String>,
    pub items: Vec<Item>,
    #[serde(flatten)]
    pub totals: Totals,
    /// The account's list of this name, as last read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
    /// This playlist's cut sizes from the flow document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub page: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u32>,
    pub sound: bool,
    pub pingpong: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    pub items: Vec<Item>,
    #[serde(flatten)]
    pub totals: Totals,
    /// This page's steps and suggested order from the flow document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<Value>,
}

/// Counts summed over the items that have a stored post: a count no item
/// reports stays null, never 0; `as_of` is the oldest reading among them.
#[derive(Debug, Default, Serialize)]
pub struct Totals {
    pub totals: PostCounts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    /// Items with a stored post.
    pub stored: usize,
}

#[derive(Debug, Serialize)]
pub struct Item {
    /// The post's id on the platform (a Divoom gallery id), when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The design a record joins the post to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub design: Option<String>,
    /// For a post no record joins: the design its title names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<PostCounts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Live {
    pub play_id: i64,
    /// Divoom's own count, which can lag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    pub items: usize,
    /// The tool read only part of this list, so `missing` may be beyond it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// In the plan, not on the account.
    pub missing: Vec<Named>,
    /// On the account, not in the plan.
    pub extra: Vec<Named>,
}

/// An item by its post id, with the title the plan or the account gives it.
#[derive(Debug, Serialize)]
pub struct Named {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

// ---- reading -----------------------------------------------------------------------

fn read_plan(path: &Path) -> Result<PlanFile, String> {
    let v = kept::read_json(path)?;
    let plan: PlanFile =
        serde_json::from_value(v).map_err(|e| format!("{}: {e}", path.display()))?;
    if plan.schema != PLAN_SCHEMA {
        return Err(format!(
            "{}: schema {:?}, expected {PLAN_SCHEMA:?}",
            path.display(),
            plan.schema
        ));
    }
    Ok(plan)
}

fn read_library(path: &Path) -> Result<Library, String> {
    let lib: Library = serde_json::from_value(kept::read_json(path)?)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if lib.schema != LIBRARY_SCHEMA {
        return Err(format!(
            "{}: schema {:?}, expected {LIBRARY_SCHEMA:?}",
            path.display(),
            lib.schema
        ));
    }
    Ok(lib)
}

/// A plan item names a post by gallery id (a number, or digits) or by the
/// exact title of one of the account's own posts.
fn resolve<'a>(
    v: &Value,
    by_id: &HashMap<&str, &'a PostRow>,
    by_title: &HashMap<&str, Vec<&'a PostRow>>,
) -> Result<Option<&'a PostRow>, String> {
    match v {
        Value::Number(n) => Ok(by_id.get(n.to_string().as_str()).copied()),
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            Ok(by_id.get(s.as_str()).copied())
        }
        Value::String(s) => match by_title.get(s.trim()).map(Vec::as_slice) {
            Some([one]) => Ok(Some(one)),
            Some(many) if many.len() > 1 => Err(format!(
                "{} posts are titled {s:?}: name one by its id",
                many.len()
            )),
            _ => Ok(None),
        },
        other => Err(format!("{other} is not a post id or title")),
    }
}

fn item(v: &Value, post: Option<&PostRow>) -> Item {
    match post {
        Some(p) => Item {
            post_id: Some(p.id.clone()),
            title: p.title.clone(),
            design: p.design.clone(),
            suggested: p.suggested.clone(),
            variant: p.variant.clone(),
            counts: Some(p.counts.clone()),
            as_of: p.as_of.clone(),
        },
        None => Item {
            post_id: v.as_i64().map(|n| n.to_string()).or_else(|| {
                v.as_str()
                    .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                    .map(str::to_string)
            }),
            title: v
                .as_str()
                .filter(|s| !s.bytes().all(|b| b.is_ascii_digit()))
                .map(str::to_string),
            design: None,
            suggested: None,
            variant: None,
            counts: None,
            as_of: None,
        },
    }
}

fn add(total: &mut Option<u64>, v: Option<u64>) {
    if let Some(v) = v {
        *total = Some(total.unwrap_or(0) + v);
    }
}

fn totals(items: &[Item]) -> Totals {
    let mut t = Totals::default();
    for i in items {
        let Some(c) = &i.counts else { continue };
        t.stored += 1;
        add(&mut t.totals.views, c.views);
        add(&mut t.totals.likes, c.likes);
        add(&mut t.totals.comments, c.comments);
        add(&mut t.totals.shares, c.shares);
        add(&mut t.totals.saves, c.saves);
        if let Some(a) = &i.as_of {
            if t.as_of.as_ref().is_none_or(|o| a < o) {
                t.as_of = Some(a.clone());
            }
        }
    }
    t
}

/// The account's lists as last read.
#[derive(Debug)]
struct KeptLive {
    read_at: String,
    lists: Vec<Value>,
    /// The account has more lists than the tool read.
    truncated: bool,
}

/// `None` when the account was never read.
fn read_live(data: &Path) -> Result<Option<KeptLive>, String> {
    const AGAIN: &str = "read the account's playlists again";
    let path = data.join(LIVE_FILE);
    let Some(v) = kept::read(&path, "/schema", LIVE_SCHEMA, AGAIN)? else {
        return Ok(None);
    };
    match (v["read_at"].as_str(), v["lists"].as_array()) {
        (Some(at), Some(lists)) => Ok(Some(KeptLive {
            read_at: at.to_string(),
            lists: lists.clone(),
            truncated: v["truncated"] == true,
        })),
        _ => Err(kept::unusable(
            &path,
            "no reading time or lists in it",
            AGAIN,
        )),
    }
}

/// The flow document as last measured.
fn read_flow(data: &Path) -> Result<Option<Value>, String> {
    kept::read(
        &data.join(FLOW_FILE),
        "/doc/schema",
        FLOW_SCHEMA,
        "measure the cuts again",
    )
    .map_err(String::from)
}

/// The playlists view: never runs a tool.
pub fn view(
    cfg: &Config,
    store: &Store,
    rec: &Records,
    data: &Path,
) -> Result<Playlists, CliError> {
    let mut out = Playlists {
        plan: None,
        live_read_at: None,
        flow: None,
        playlists: Vec::new(),
        custom_pages: Vec::new(),
        problems: Vec::new(),
    };
    let Some(plan_path) = config::path(&cfg.playlists) else {
        out.problems
            .push("no playlists file: `creator-portal config set playlists <path>`".into());
        return Ok(out);
    };
    let plan = match read_plan(&plan_path) {
        Ok(p) => p,
        Err(e) => {
            out.problems.push(e);
            return Ok(out);
        }
    };
    out.plan = Some(plan_path.display().to_string());
    let platform = cfg.watcher_platform();
    let posts: Vec<PostRow> = views::content_posts(store, rec)?
        .into_iter()
        .filter(|p| p.platform == platform)
        .collect();
    let by_id: HashMap<&str, &PostRow> = posts.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut by_title: HashMap<&str, Vec<&PostRow>> = HashMap::new();
    for p in &posts {
        if let Some(t) = &p.title {
            by_title.entry(t.trim()).or_default().push(p);
        }
    }
    let mut problems = Vec::new();
    let mut items = |list: &str, vals: &[Value]| -> Vec<Item> {
        vals.iter()
            .map(|v| match resolve(v, &by_id, &by_title) {
                Ok(p) => item(v, p),
                Err(e) => {
                    problems.push(format!("{list}: {e}"));
                    item(v, None)
                }
            })
            .collect()
    };

    let library: BTreeMap<String, (String, Option<String>)> =
        match config::path(&cfg.playlist_library).map(|p| read_library(&p)) {
            Some(Ok(lib)) => lib
                .playlists
                .into_iter()
                .map(|l| (l.title.trim().to_lowercase(), (l.id, l.soundtrack)))
                .collect(),
            Some(Err(e)) => {
                out.problems.push(e);
                BTreeMap::new()
            }
            None => BTreeMap::new(),
        };
    let live = read_live(data).unwrap_or_else(|e| {
        out.problems.push(e);
        None
    });
    let flow = read_flow(data).unwrap_or_else(|e| {
        out.problems.push(e);
        None
    });
    if live.as_ref().is_some_and(|l| l.truncated) {
        out.problems.push(
            "the account has more playlists than were read: one shown as not on it may be".into(),
        );
    }
    if let Some(f) = &flow {
        out.flow = Some(FlowMeta {
            read_at: f["read_at"].as_str().unwrap_or_default().to_string(),
            exit: f["exit"].as_i64().unwrap_or(0) as i32,
            thresholds: f["doc"]["thresholds"].clone(),
            missing: f["doc"]["missing"].as_array().cloned().unwrap_or_default(),
        });
    }
    let flow_list = |name: &str| -> Option<Value> {
        flow.as_ref()?["doc"]["playlists"]
            .as_array()?
            .iter()
            .find(|p| p["name"].as_str().map(str::trim) == Some(name.trim()))
            .cloned()
    };
    let flow_page = |page: u32| -> Option<Value> {
        flow.as_ref()?["doc"]["custom_pages"]
            .as_array()?
            .iter()
            .find(|p| p["page"].as_u64() == Some(u64::from(page)))
            .cloned()
    };

    for pl in &plan.playlists {
        let its = items(&pl.name, &pl.items);
        let lib = library.get(&pl.name.trim().to_lowercase());
        let live_list = live.as_ref().and_then(|l| {
            l.lists
                .iter()
                .find(|l| l["name"].as_str().map(str::trim) == Some(pl.name.trim()))
        });
        let live = live_list.and_then(|l| {
            let on: Vec<Named> = l["items"]
                .as_array()?
                .iter()
                .filter_map(|i| {
                    Some(Named {
                        id: i["gallery_id"].as_i64()?.to_string(),
                        title: i["title"].as_str().map(String::from),
                    })
                })
                .collect();
            let planned: Vec<&str> = its.iter().filter_map(|i| i.post_id.as_deref()).collect();
            Some(Live {
                play_id: l["play_id"].as_i64()?,
                count: l["count"].as_i64(),
                items: on.len(),
                truncated: l["truncated"] == true,
                missing: its
                    .iter()
                    .filter_map(|i| Some((i.post_id.as_deref()?, i)))
                    .filter(|(id, _)| !on.iter().any(|o| o.id == *id))
                    .map(|(id, i)| Named {
                        id: id.to_string(),
                        title: i.title.clone(),
                    })
                    .collect(),
                extra: on
                    .into_iter()
                    .filter(|o| !planned.contains(&o.id.as_str()))
                    .collect(),
            })
        });
        out.playlists.push(List {
            name: pl.name.clone(),
            description: pl.description.clone(),
            hidden: pl.hidden,
            library_id: lib.map(|l| l.0.clone()),
            soundtrack: lib.and_then(|l| l.1.clone()),
            totals: totals(&its),
            items: its,
            live,
            flow: flow_list(&pl.name),
        });
    }
    for pg in &plan.custom_pages {
        let label = pg
            .name
            .clone()
            .unwrap_or_else(|| format!("page {}", pg.page));
        let its = items(&label, &pg.items);
        out.custom_pages.push(Page {
            page: pg.page,
            name: pg.name.clone(),
            seconds: pg.seconds,
            sound: pg.sound,
            pingpong: pg.pingpong,
            about: pg.about.clone(),
            totals: totals(&its),
            items: its,
            flow: flow_page(pg.page),
        });
    }
    out.problems.extend(problems);
    out.live_read_at = live.map(|l| l.read_at);
    Ok(out)
}

// ---- refreshing the kept copies ------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct Refreshed {
    /// The account's lists read (with --live).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<usize>,
    /// The flow document's exit (0, or 1 when membership differs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<i32>,
    pub problems: Vec<String>,
}

fn pixoo(cfg: &Config) -> Result<PathBuf, String> {
    let program = cfg.pixoo.clone().unwrap_or_else(|| "pixoo".into());
    runner::resolve(&program).ok_or_else(|| format!("{program} is not installed"))
}

/// Read the account's lists with the platform tool. It signs in with the
/// Keychain, so this runs only when a person asks, interactively. It holds
/// the platform's lock throughout, as every signed-in call does, so it never
/// overlaps the hourly snapshot or a reply. The tool is given the profile
/// of the platform whose lists these are, also when that platform is
/// disabled, and the very tool that reads them says whose account it is: as
/// it begins, and again as `watch` says while the lists are read.
fn refresh_live(
    cfg: &Config,
    data: &Path,
    wait: Duration,
    watch: fn(&Cli) -> Watch,
) -> Result<usize, String> {
    let pixoo = pixoo(cfg)?;
    let platform = cfg.watcher_platform();
    let Some(_lock) = PlatformLock::acquire(data, &platform, wait).map_err(|e| e.to_string())?
    else {
        return Err(format!(
            "busy: another of the portal's calls to {platform} is running; ask again when it is done"
        ));
    };
    let named = cfg.profile(&platform);
    let mut account = None;
    if let Some(name) = &named {
        let mut listed = cfg.listed().into_iter();
        let mut p = listed.find(|p| p.name == platform).ok_or_else(|| {
            format!("{platform} has the profile `{name}` but is not in the platform list, so whose lists these are cannot be told")
        })?;
        p.program = pixoo.display().to_string();
        let cli = Cli::probe(&p).map_err(|p| p.detail)?;
        profile::check(&cli, data).map_err(|p| p.detail)?;
        account = Some(watch(&cli));
    }
    let call = |args: &[&str]| -> Result<Value, String> {
        let mut args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        args.extend(config::profile_args(named.as_ref()));
        let program = pixoo.display().to_string();
        let what = format!("{program} {}", args.join(" "));
        match runner::run(&pixoo, &args, LIVE_TIMEOUT) {
            Outcome::Ok(v) => Ok(v),
            o if o.refused_profile() => {
                Err(profile::refused(&platform, &program, named.as_ref(), &what, &o).detail)
            }
            o => Err(format!("{what}: {}", o.describe())),
        }
    };
    let list = call(&["playlist", "list", "--json"])?;
    if list["schema"] != "pixoo-playlist-list/v1" {
        return Err(format!("playlist list: schema {}", list["schema"]));
    }
    let mut lists = Vec::new();
    for p in list["playlists"].as_array().into_iter().flatten() {
        let Some(id) = p["play_id"].as_i64() else {
            continue;
        };
        if let Some(a) = &mut account {
            a.check(data).map_err(|p| p.detail)?;
        }
        let show = call(&["playlist", "show", &id.to_string(), "--json"])?;
        lists.push(show);
    }
    let n = lists.len();
    kept::write(
        &data.join(LIVE_FILE),
        &json!({
            "schema": LIVE_SCHEMA,
            "read_at": store::now(),
            "lists": lists,
            "truncated": list["truncated"] == true,
        }),
    )
    .map_err(|e| e.to_string())?;
    Ok(n)
}

/// The store's posts on the watched platform, in the shape `pixoo community
/// posts --json` prints, for the plan tool to find designs by title.
fn posts_file(cfg: &Config, store: &Store, rec: &Records, path: &Path) -> Result<(), CliError> {
    let platform = cfg.watcher_platform();
    let posts: Vec<Value> = views::content_posts(store, rec)?
        .into_iter()
        .filter(|p| p.platform == platform)
        .filter_map(|p| {
            Some(json!({
                "gallery_id": p.id.parse::<i64>().ok()?,
                "title": p.title,
                "likes": p.counts.likes,
                "comments": p.counts.comments,
                "views": p.counts.views,
                "posted": p.published_at,
            }))
        })
        .collect();
    kept::write(
        path,
        &json!({"schema": "pixoo-community-posts/v1", "posts": posts}),
    )
}

/// Run the plan tool's `flow --json --suggest` on the playlists file.
fn refresh_flow(cfg: &Config, store: &Store, rec: &Records, data: &Path) -> Result<i32, String> {
    let Some((program, lead)) = cfg.flow_tool.split_first() else {
        return Err(
            "no flow tool: `creator-portal config set flow_tool <python>,<plan.py>`".into(),
        );
    };
    let plan = config::path(&cfg.playlists).ok_or("no playlists file to measure")?;
    let program = runner::resolve(program).ok_or_else(|| format!("{program} is not installed"))?;
    let posts = data.join(POSTS_FILE);
    posts_file(cfg, store, rec, &posts).map_err(|e| e.to_string())?;
    let mut args: Vec<String> = lead
        .iter()
        .map(|a| crate::paths::expand(a).display().to_string())
        .collect();
    args.extend(
        [
            "flow",
            "--json",
            "--suggest",
            "--file",
            &plan.display().to_string(),
            "--posts",
            &posts.display().to_string(),
        ]
        .map(String::from),
    );
    // Exit 1: a playlist's members differ from the library's; the document
    // is printed all the same. Exit 2: a file could not be read.
    let (exit, doc) = match runner::run_raw(&program, &args, FLOW_TIMEOUT) {
        runner::Raw::Exited {
            code: Some(code @ (0 | 1)),
            stdout,
            ..
        } => match serde_json::from_str::<Value>(stdout.trim()) {
            Ok(v) => (code, v),
            Err(e) => return Err(format!("flow printed no JSON document: {e}")),
        },
        runner::Raw::Exited { code, stderr, .. } => {
            let last = stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            return Err(format!("flow exited {}: {last}", code.unwrap_or(-1)));
        }
        runner::Raw::TimedOut(d) => return Err(format!("flow: no answer in {} s", d.as_secs())),
        runner::Raw::Missing(p) => return Err(format!("{p} is not installed")),
        runner::Raw::CouldNotStart(e) => return Err(format!("flow could not start: {e}")),
    };
    if doc["schema"] != FLOW_SCHEMA {
        return Err(format!(
            "flow: schema {}, expected {FLOW_SCHEMA}",
            doc["schema"]
        ));
    }
    kept::write(
        &data.join(FLOW_FILE),
        &json!({"read_at": store::now(), "exit": exit, "doc": doc}),
    )
    .map_err(|e| e.to_string())?;
    Ok(exit)
}

/// Refresh the kept copies: the flow document always (no sign-in), the
/// account's lists only with `live`. One refresh runs at a time; a second
/// is told so rather than made to wait out a measurement.
pub fn refresh(cfg: &Config, store: &Store, rec: &Records, data: &Path, live: bool) -> Refreshed {
    let mut r = Refreshed {
        live: None,
        flow: None,
        problems: Vec::new(),
    };
    let _lock = match FileLock::acquire(data, REFRESH_LOCK, Duration::from_secs(1)) {
        Ok(Some(l)) => l,
        Ok(None) => {
            r.problems.push(
                "busy: the playlists are being refreshed already; ask again when that is done"
                    .into(),
            );
            return r;
        }
        Err(e) => {
            r.problems.push(e.to_string());
            return r;
        }
    };
    if live {
        match refresh_live(cfg, data, crate::inbox::LOCK_WAIT, Watch::new) {
            Ok(n) => r.live = Some(n),
            Err(e) => r.problems.push(e),
        }
    }
    // Asked only for the account's lists, a missing plan tool is no problem.
    if !(live && cfg.flow_tool.is_empty()) {
        match refresh_flow(cfg, store, rec, data) {
            Ok(x) => r.flow = Some(x),
            Err(e) => r.problems.push(e),
        }
    }
    r
}

// ---- tunes ---------------------------------------------------------------------------

/// A tune id as `pixoo tune` names them: a design's slug, `soundtrack-…`,
/// `radio-…`, `bonus-…`.
pub fn valid_tune(id: &str) -> bool {
    crate::art::valid_slug(id)
}

/// A tune rendered to a WAV in the data directory, rendering it the first
/// time with `pixoo tune render`. That call synthesises the tune offline: it
/// reaches no network, no account and no Keychain, so it takes no platform
/// lock. One renders at a time, so requests for the same tune render it once.
/// `None` when the tune does not exist.
pub fn tune(cfg: &Config, data: &Path, id: &str) -> Result<Option<PathBuf>, String> {
    if !valid_tune(id) {
        return Ok(None);
    }
    let dir = data.join("tunes");
    let wav = dir.join(format!("{id}.wav"));
    if wav.is_file() {
        return Ok(Some(wav));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let pixoo = pixoo(cfg)?;
    let Some(_lock) =
        FileLock::acquire(data, TUNES_LOCK, TUNE_TIMEOUT * 2).map_err(|e| e.to_string())?
    else {
        return Err(format!("pixoo tune render {id}: busy rendering another"));
    };
    if wav.is_file() {
        return Ok(Some(wav)); // rendered while this one waited
    }
    let tmp = dir.join(format!("{id}.part.wav"));
    let args = [
        "tune".to_string(),
        "render".into(),
        "--json".into(),
        "--sample-rate".into(),
        "22050".into(),
        "--output".into(),
        tmp.display().to_string(),
        "--".into(),
        id.to_string(),
    ];
    match runner::run(&pixoo, &args, TUNE_TIMEOUT) {
        Outcome::Ok(_) => {
            std::fs::rename(&tmp, &wav).map_err(|e| format!("{}: {e}", wav.display()))?;
            Ok(Some(wav))
        }
        // An unknown tune is a usage error (exit 2) or not found (exit 4).
        Outcome::Failed { code: 2 | 4, .. } => {
            let _ = std::fs::remove_file(&tmp);
            Ok(None)
        }
        o => {
            let _ = std::fs::remove_file(&tmp);
            Err(format!("pixoo tune render {id}: {}", o.describe()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The profile signed in to another account while the lists are read.
    #[test]
    fn an_account_that_changes_while_the_lists_are_read_keeps_the_last_copy() {
        let d = tempfile::tempdir().unwrap();
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/profiled/cli.sh"
        );
        let tool = d.path().join("pixoo");
        std::os::unix::fs::symlink(script, &tool).unwrap();
        let account = |id: &str| {
            format!(
                r#"case "$1 $2" in
  "community accounts") echo '{{"schema":"account-list/v1","items":[{{"platform":"divoom","id":"{id}","name":"Example Studio","followers":1,"following":null,"posts":1}}]}}' ;;
  "community posts") echo '{{"schema":"post-list/v1","items":[]}}' ;;
  "playlist list") echo '{{"schema":"pixoo-playlist-list/v1","playlists":[{{"play_id":7001}},{{"play_id":7002}}]}}' ;;
  "playlist show") echo '{{"play_id":'$3'}}'; [ ! -f "$0.next" ] || mv "$0.next" "$0" ;;
esac"#
            )
        };
        let work = d.path().join("tool-work");
        std::fs::write(&work, account("dummy1")).unwrap();
        let data = d.path().join("data");
        let mut store = Store::open(&data).unwrap();
        let hour = "2026-12-12T10:00:00Z";
        let stored = pk_cli_social::Account::new("divoom", "dummy1", "Example Studio");
        store.store_accounts(&[stored], hour, hour).unwrap();
        let mut cfg = Config {
            pixoo: Some(tool.display().to_string()),
            ..Config::default()
        };
        cfg.set("profile.divoom", "work").unwrap();
        let refresh = || refresh_live(&cfg, &data, Duration::ZERO, Watch::every_call);
        let kept = || std::fs::read_to_string(data.join(LIVE_FILE)).unwrap();
        let shown = || {
            let calls = std::fs::read_to_string(d.path().join("calls")).unwrap();
            calls.matches("playlist show").count()
        };
        assert_eq!(refresh(), Ok(2));
        let before = kept();
        assert_eq!(shown(), 2);

        std::fs::write(d.path().join("tool-work.next"), account("dummy2")).unwrap();
        let why = refresh().unwrap_err();
        assert!(why.contains("neither the account nor any post"), "{why}");
        assert_eq!(shown(), 3, "stopped before the second list");
        assert_eq!(kept(), before);
    }

    fn row(id: &str, title: &str, design: Option<&str>, views: Option<u64>, at: &str) -> PostRow {
        PostRow {
            platform: "divoom".into(),
            id: id.into(),
            url: None,
            title: Some(title.into()),
            caption: None,
            kind: None,
            visibility: None,
            published_at: None,
            scheduled_at: None,
            design: design.map(str::to_string),
            joined_by: None,
            variant: None,
            series: None,
            suggested: None,
            counts: PostCounts {
                views,
                likes: Some(1),
                comments: None,
                shares: None,
                saves: None,
            },
            as_of: Some(at.into()),
            last_seen: at.into(),
        }
    }

    #[test]
    fn items_resolve_by_id_or_title_and_totals_never_make_up_a_zero() {
        let a = row(
            "900001",
            "Example Lake",
            Some("example-lake"),
            Some(10),
            "2026-12-10T10:00:00Z",
        );
        let b = row("900002", "Example Dune", None, None, "2026-12-10T09:00:00Z");
        let c = row(
            "900003",
            "Example Twin",
            None,
            Some(5),
            "2026-12-10T11:00:00Z",
        );
        let d = row(
            "900004",
            "Example Twin",
            None,
            Some(5),
            "2026-12-10T11:00:00Z",
        );
        let all = [&a, &b, &c, &d];
        let by_id: HashMap<&str, &PostRow> = all.iter().map(|p| (p.id.as_str(), *p)).collect();
        let mut by_title: HashMap<&str, Vec<&PostRow>> = HashMap::new();
        for p in all {
            by_title
                .entry(p.title.as_deref().unwrap())
                .or_default()
                .push(p);
        }
        let r = |v: Value| resolve(&v, &by_id, &by_title);
        assert_eq!(r(json!(900001)).unwrap().unwrap().id, "900001");
        assert_eq!(r(json!("900002")).unwrap().unwrap().id, "900002");
        assert_eq!(r(json!("Example Lake")).unwrap().unwrap().id, "900001");
        assert!(
            r(json!("Example Twin")).is_err(),
            "a shared title names no post"
        );
        assert!(r(json!(900099)).unwrap().is_none());
        assert!(r(json!(true)).is_err());

        let items = vec![
            item(&json!(900001), Some(&a)),
            item(&json!(900002), Some(&b)),
            item(&json!(900099), None),
        ];
        assert_eq!(items[2].post_id.as_deref(), Some("900099"));
        let t = totals(&items);
        assert_eq!(t.stored, 2);
        assert_eq!(t.totals.views, Some(10), "an unreported count adds nothing");
        assert_eq!(t.totals.likes, Some(2));
        assert_eq!(
            t.totals.comments, None,
            "no item reports comments: null, not 0"
        );
        assert_eq!(
            t.as_of.as_deref(),
            Some("2026-12-10T09:00:00Z"),
            "the oldest reading"
        );
    }

    /// A data directory, and settings whose Pixoo tool is the stand-in. It
    /// logs each call beside itself, so it is linked into the directory.
    fn stand_in() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("pixoo.sh");
        let fixture = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/playlists/pixoo.sh"
        );
        std::os::unix::fs::symlink(fixture, &tool).unwrap();
        let cfg = Config {
            pixoo: Some(tool.display().to_string()),
            ..Config::default()
        };
        (dir, cfg)
    }

    fn calls(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_tune_renders_once_however_many_ask_at_once() {
        let (d, cfg) = stand_in();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let wav = tune(&cfg, d.path(), "example-tune").unwrap().unwrap();
                    assert!(std::fs::read(wav).unwrap().starts_with(b"RIFF"));
                });
            }
        });
        assert!(tune(&cfg, d.path(), "example-tune").unwrap().is_some());
        assert_eq!(calls(d.path()), 1, "one render, then the kept copy");
        assert_eq!(files(&d.path().join("tunes")), ["example-tune.wav"]);
    }

    #[test]
    fn a_tune_that_fails_or_is_unknown_keeps_nothing() {
        let (d, cfg) = stand_in();
        let e = tune(&cfg, d.path(), "broken-tune").unwrap_err();
        assert!(e.contains("the render stopped"), "{e}");
        assert_eq!(tune(&cfg, d.path(), "no-such-tune"), Ok(None));
        assert!(files(&d.path().join("tunes")).is_empty(), "no partial file");
        assert!(tune(&cfg, d.path(), "broken-tune").is_err());
        assert_eq!(calls(d.path()), 3, "a failure is not kept: asked again");
    }

    #[test]
    fn a_kept_copy_that_cannot_be_used_is_not_taken_for_never_read() {
        let d = tempfile::tempdir().unwrap();
        assert!(read_live(d.path()).unwrap().is_none());
        assert!(read_flow(d.path()).unwrap().is_none());
        for text in [
            "",
            "{\"read_at\": ",
            "{}",
            r#"{"schema": "creator-portal-playlists-live/v9", "doc": {"schema": "pixoo-studio-flow/v9"}}"#,
        ] {
            std::fs::write(d.path().join(LIVE_FILE), text).unwrap();
            std::fs::write(d.path().join(FLOW_FILE), text).unwrap();
            let e = read_live(d.path()).expect_err(text);
            assert!(e.contains("read the account's playlists again"), "{e}");
            let e = read_flow(d.path()).expect_err(text);
            assert!(e.contains("measure the cuts again"), "{e}");
        }
        kept::write(
            &d.path().join(LIVE_FILE),
            &json!({"schema": LIVE_SCHEMA, "read_at": "2026-12-09T15:05:00Z", "lists": [], "truncated": true}),
        )
        .unwrap();
        let live = read_live(d.path()).unwrap().unwrap();
        assert_eq!(live.read_at, "2026-12-09T15:05:00Z");
        assert!(live.truncated);
    }

    #[test]
    fn a_refresh_waits_for_no_other_and_the_account_read_holds_the_platform() {
        let (d, cfg) = stand_in();
        let store = Store::open(d.path()).unwrap();
        let rec = views::records(&cfg, &store).unwrap();
        {
            let _other = FileLock::acquire(d.path(), REFRESH_LOCK, Duration::ZERO)
                .unwrap()
                .unwrap();
            let r = refresh(&cfg, &store, &rec, d.path(), true);
            assert!(r.problems[0].starts_with("busy"), "{:?}", r.problems);
            assert!(r.live.is_none());
        }
        {
            let _snapshot = PlatformLock::acquire(d.path(), "divoom", Duration::ZERO)
                .unwrap()
                .unwrap();
            let e = refresh_live(&cfg, d.path(), Duration::ZERO, Watch::new).unwrap_err();
            assert!(e.starts_with("busy"), "{e}");
        }
        assert_eq!(calls(d.path()), 0, "neither ran the tool");
    }

    #[test]
    fn a_tune_id_is_a_slug() {
        assert!(valid_tune("hearth") && valid_tune("soundtrack-cozy-nights"));
        assert!(!valid_tune("../x") && !valid_tune("A") && !valid_tune("-x") && !valid_tune(""));
    }
}
