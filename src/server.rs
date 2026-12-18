//! `serve`: the portal's page and its JSON routes, on 127.0.0.1 only.
//!
//! Any page open in the owner's browser can send requests to a localhost
//! port, so every request is checked before it is read:
//!
//! - the `Host` header must name this listener (`127.0.0.1:<port>` or
//!   `localhost:<port>`), which defeats DNS rebinding;
//! - every `/api/` route needs the `X-Portal-Secret` header, a value made at
//!   each launch and written only into the page this server serves, which no
//!   other origin can read; a cross-site `<img>` or form cannot set a header;
//! - a request that changes anything is a `POST` with JSON, an `Origin` of
//!   this listener and the secret; replies need `serve --writes` on top;
//! - the page runs under a strict Content-Security-Policy, and renders
//!   comment text (other people's words) as text, never as markup.
//!
//! A reply is sent only for an action the person previewed: the preview
//! returns a single-use token bound to the exact platform, post, comment,
//! text and like, and the send needs it.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pk_cli_core::CliError;
use serde::Deserialize;
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server};

use crate::config::Config;
use crate::inbox::{self, Action};
use crate::snapshot;
use crate::store::Store;
use crate::views;

const INDEX: &str = include_str!("../web/index.html");

/// Every file under web/ but the page itself, built into the binary. A test
/// keeps this list and the folder in step.
macro_rules! assets {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../web", $path)))),*]
    };
}
const ASSETS: &[(&str, &str)] = assets![
    "/app.js",
    "/core/affiliate.js",
    "/core/api.js",
    "/core/art.js",
    "/core/charts.js",
    "/core/conversations.js",
    "/core/core.css",
    "/core/divoom.js",
    "/core/dom.js",
    "/core/format.js",
    "/core/health.js",
    "/core/model.js",
    "/core/people.js",
    "/core/player.js",
    "/core/playlists.js",
    "/core/router.js",
    "/core/skin.js",
    "/core/thread.js",
    "/core/ui.js",
    "/core/website.js",
    "/skins/console/skin.css",
    "/skins/console/skin.js",
    "/skins/gallery/skin.css",
    "/skins/gallery/skin.js",
    "/skins/panel/led.js",
    "/skins/panel/skin.css",
    "/skins/panel/skin.js",
];

fn asset(path: &str) -> Option<(&'static str, &'static str)> {
    let body = ASSETS.iter().find(|(p, _)| *p == path)?.1;
    let ct = if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else {
        "text/javascript; charset=utf-8"
    };
    Some((ct, body))
}

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
                   media-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; \
                   frame-ancestors 'none'";

/// How long a previewed reply may wait for its send.
const CONFIRM_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_BODY: u64 = 64 * 1024;

pub struct Options {
    pub port: u16,
    pub writes: bool,
    pub config_path: Option<String>,
}

struct State {
    secret: String,
    port: u16,
    writes: bool,
    config_path: Option<String>,
    data: std::path::PathBuf,
    /// Previewed replies waiting for the person's confirmation.
    pending: Mutex<HashMap<String, (Action, Instant)>>,
}

pub fn random_hex(bytes: usize) -> Result<String, CliError> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf)
        .map_err(|e| CliError::Other(format!("no randomness from the OS: {e}")))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// Bind, print the address, and serve until stopped.
pub fn serve(opts: Options, on_ready: impl FnOnce(&str)) -> Result<(), CliError> {
    let data = crate::paths::ensure_data_dir()?;
    Store::open(&data)?;
    let server = Server::http(("127.0.0.1", opts.port))
        .map_err(|e| CliError::Other(format!("cannot listen on 127.0.0.1:{}: {e}", opts.port)))?;
    let port = server
        .server_addr()
        .to_ip()
        .map(|a| a.port())
        .unwrap_or(opts.port);
    let state = Arc::new(State {
        secret: random_hex(32)?,
        port,
        writes: opts.writes,
        config_path: opts.config_path,
        data,
        pending: Mutex::new(HashMap::new()),
    });
    on_ready(&format!("http://127.0.0.1:{port}/"));
    for req in server.incoming_requests() {
        let state = Arc::clone(&state);
        std::thread::spawn(move || handle(&state, req));
    }
    Ok(())
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("static header")
}

/// Answer, and have the client close the connection after it.
///
/// tiny_http gives each connection a thread for as long as it is open, and
/// can leave a new one in line behind others that are all still open (its
/// pool counts a thread as free until it has woken to take its work). A
/// browser keeps its connections open, so a page could wait forever. A
/// connection that carries one request is in nobody's way.
///
/// This is `Request::respond` with one header more, which tiny_http would
/// drop from the response. Cargo.toml holds tiny_http at the version this
/// was written against; use `respond` again once its pool is fixed.
fn send<R: Read>(req: Request, resp: Response<R>) {
    let version = req.http_version().clone();
    let asked = req.headers().to_vec();
    let head_only = *req.method() == Method::Head;
    let mut to = Closing {
        to: req.into_writer(),
        told: false,
    };
    // A client that left before its answer is nothing to act on.
    let _ = resp
        .raw_print(&mut to, version, &asked, head_only, None)
        .and_then(|()| to.flush());
}

/// Passes a response through, with `Connection: close` after its first line.
struct Closing<W> {
    to: W,
    told: bool,
}

impl<W: Write> Write for Closing<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.told {
            return self.to.write(buf);
        }
        let Some(end) = buf.iter().position(|b| *b == b'\n') else {
            return self.to.write(buf);
        };
        let (line, rest) = buf.split_at(end + 1);
        self.to.write_all(line)?;
        self.to.write_all(b"Connection: close\r\n")?;
        self.told = true;
        self.to.write_all(rest)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}

fn respond(req: Request, status: u16, content_type: &str, body: String) {
    let resp = Response::from_string(body)
        .with_status_code(status)
        .with_header(header("Content-Type", content_type))
        .with_header(header("Content-Security-Policy", CSP))
        .with_header(header("X-Content-Type-Options", "nosniff"))
        .with_header(header("Referrer-Policy", "no-referrer"))
        .with_header(header("X-Frame-Options", "DENY"))
        .with_header(header("Cross-Origin-Resource-Policy", "same-origin"))
        .with_header(header("Cache-Control", "no-store"));
    send(req, resp);
}

/// An image from the owner's own art folders. It may be kept for a while:
/// a design's preview changes rarely, and the grid shows dozens.
fn respond_file(req: Request, path: &std::path::Path, content_type: &str) {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return refuse(req, 404, "not_found", "no such file")
        }
        Err(e) => return refuse(req, 500, "failed", &format!("cannot read it: {e}")),
    };
    let resp = Response::from_file(file)
        .with_header(header("Content-Type", content_type))
        .with_header(header("Content-Security-Policy", CSP))
        .with_header(header("X-Content-Type-Options", "nosniff"))
        .with_header(header("Referrer-Policy", "no-referrer"))
        .with_header(header("Cross-Origin-Resource-Policy", "same-origin"))
        .with_header(header("Cache-Control", "private, max-age=300"));
    send(req, resp);
}

fn json_reply(req: Request, status: u16, v: &Value) {
    respond(
        req,
        status,
        "application/json; charset=utf-8",
        v.to_string(),
    );
}

fn refuse(req: Request, status: u16, state: &str, detail: &str) {
    json_reply(
        req,
        status,
        &json!({"error": {"state": state, "detail": detail}}),
    );
}

fn get_header<'a>(req: &'a Request, name: &'static str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}

/// Constant-time comparison, so the secret cannot be guessed byte by byte.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// The parts of a request [`gate`] looks at.
#[derive(Debug, Clone, Copy)]
pub struct Incoming<'a> {
    pub method: &'a Method,
    pub path: &'a str,
    pub host: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub secret: Option<&'a str>,
    pub fetch_site: Option<&'a str>,
}

/// The request names this listener, and (for the API) carries the secret,
/// and (for a change) comes from this origin. `None` when it passes.
pub fn gate(r: &Incoming, port: u16, expected_secret: &str) -> Option<(u16, &'static str)> {
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !r.host.is_some_and(|h| hosts.iter().any(|ok| ok == h)) {
        return Some((421, "this listener answers only to 127.0.0.1 and localhost"));
    }
    if r.fetch_site.is_some_and(|s| s == "cross-site") {
        return Some((403, "cross-site requests are refused"));
    }
    // Art and tunes carry no secret, so only this page (or a typed address)
    // may ask for them: not a page on another local port, which is "same-site".
    if (r.path.starts_with("/art/") || r.path.starts_with("/tune/"))
        && r.fetch_site
            .is_some_and(|s| s != "same-origin" && s != "none")
    {
        return Some((403, "art and tunes are served to this page only"));
    }
    if r.path.starts_with("/api/") && !r.secret.is_some_and(|s| same(s, expected_secret)) {
        return Some((403, "missing or wrong portal secret"));
    }
    if *r.method != Method::Get {
        let origins = [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
        ];
        if !r.origin.is_some_and(|o| origins.iter().any(|ok| ok == o)) {
            return Some((403, "a change needs this page's own Origin"));
        }
    }
    None
}

fn handle(state: &State, mut req: Request) {
    let method = req.method().clone();
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
    let path = path.to_string();
    let incoming = Incoming {
        method: &method,
        path: &path,
        host: get_header(&req, "Host"),
        origin: get_header(&req, "Origin"),
        secret: get_header(&req, "X-Portal-Secret"),
        fetch_site: get_header(&req, "Sec-Fetch-Site"),
    };
    if let Some((status, why)) = gate(&incoming, state.port, &state.secret) {
        return refuse(req, status, "refused", why);
    }
    let q = parse_query(query);
    match (method, path.as_str()) {
        (Method::Get, "/") => {
            let page = INDEX
                .replace("{{SECRET}}", &state.secret)
                .replace("{{WRITES}}", if state.writes { "on" } else { "off" });
            respond(req, 200, "text/html; charset=utf-8", page)
        }
        (Method::Get, p) if asset(p).is_some() => {
            let (ct, body) = asset(p).unwrap_or_default();
            respond(req, 200, ct, body.into())
        }
        (Method::Get, p) if p.starts_with("/art/") => {
            let cfg = match config(state) {
                Ok(c) => c,
                Err(e) => return refuse(req, 500, "failed", &e.to_string()),
            };
            let found = p
                .strip_prefix("/art/")
                .and_then(|rest| rest.split_once('/'))
                .and_then(|(v, slug)| Some((crate::art::Variant::parse(v)?, slug)))
                .and_then(|(v, slug)| crate::art::find(&cfg, slug, v));
            match found {
                Some((path, ct)) => respond_file(req, &path, ct),
                None => refuse(req, 404, "not_found", "no such art"),
            }
        }
        (Method::Get, p) if p.starts_with("/tune/") => {
            let cfg = match config(state) {
                Ok(c) => c,
                Err(e) => return refuse(req, 500, "failed", &e.to_string()),
            };
            let id = p.strip_prefix("/tune/").unwrap_or_default();
            match crate::playlists::tune(&cfg, &state.data, id) {
                Ok(Some(path)) => respond_file(req, &path, "audio/wav"),
                Ok(None) => refuse(req, 404, "not_found", "no such tune"),
                Err(e) => refuse(req, 502, "failed", &e),
            }
        }
        (Method::Get, p) if p.starts_with("/api/") => {
            let result = get_api(state, p, &q);
            match result {
                Ok(v) => json_reply(req, 200, &v),
                Err(e) => refuse(req, 500, "failed", &e.to_string()),
            }
        }
        (Method::Post, p) if p.starts_with("/api/") => {
            let is_json =
                get_header(&req, "Content-Type").is_some_and(|c| c.starts_with("application/json"));
            if !is_json {
                return refuse(req, 415, "refused", "a change is sent as application/json");
            }
            let mut body = String::new();
            if req
                .as_reader()
                .take(MAX_BODY)
                .read_to_string(&mut body)
                .is_err()
            {
                return refuse(req, 400, "refused", "the body is not UTF-8 text");
            }
            let body: Value = match serde_json::from_str(&body) {
                Ok(v) => v,
                Err(_) => return refuse(req, 400, "refused", "the body is not JSON"),
            };
            let (status, v) = post_api(state, p, body);
            json_reply(req, status, &v)
        }
        _ => refuse(req, 404, "not_found", "no such page"),
    }
}

fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect()
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn config(state: &State) -> Result<Config, CliError> {
    crate::config::load(state.config_path.as_deref())
}

fn get_api(state: &State, path: &str, q: &HashMap<String, String>) -> Result<Value, CliError> {
    let cfg = config(state)?;
    let store = Store::open(&state.data)?;
    let v = match path {
        "/api/status" => json!({
            "writes": state.writes,
            "data_dir": state.data.display().to_string(),
            "platforms": views::status(&cfg, &store)?,
        }),
        "/api/content" => {
            serde_json::to_value(views::content(&store, &views::records(&cfg, &store)?)?).unwrap()
        }
        "/api/reception" => {
            let days = q.get("days").and_then(|d| d.parse().ok()).unwrap_or(30);
            serde_json::to_value(views::reception(
                &cfg,
                &store,
                &views::records(&cfg, &store)?,
                days,
            )?)
            .unwrap()
        }
        "/api/history" => {
            let (Some(p), Some(id)) = (q.get("platform"), q.get("post")) else {
                return Err(CliError::Usage("history needs platform and post".into()));
            };
            json!({"platform": p, "post": id, "points": views::history(&store, p, id)?})
        }
        "/api/calendar" => {
            let from = q
                .get("from")
                .cloned()
                .unwrap_or_else(|| "0000-01-01".into());
            let to = q.get("to").cloned().unwrap_or_else(|| "9999-12-31".into());
            serde_json::to_value(views::calendar(
                &store,
                &views::records(&cfg, &store)?,
                &from,
                &to,
            )?)
            .unwrap()
        }
        "/api/website" => {
            let days = q
                .get("days")
                .and_then(|d| d.parse::<i64>().ok())
                .unwrap_or(30)
                .clamp(1, crate::website::KEEP_DAYS);
            serde_json::to_value(crate::website::view(&cfg, &store, days)?).unwrap()
        }
        "/api/affiliate" => {
            let days = q
                .get("days")
                .and_then(|d| d.parse::<i64>().ok())
                .unwrap_or(30)
                .clamp(1, crate::affiliate::KEEP_DAYS);
            serde_json::to_value(crate::affiliate::view(&cfg, &store, days)?).unwrap()
        }
        "/api/health" => crate::health::view(&cfg, &store)?,
        "/api/sparks" => {
            let days = q.get("days").and_then(|d| d.parse().ok()).unwrap_or(7);
            serde_json::to_value(views::sparks(&store, days)?).unwrap()
        }
        "/api/conversations" => {
            let posts = views::posts(&store, &views::records(&cfg, &store)?)?;
            crate::people::conversations(&posts, &state.data).map_err(CliError::Other)?
        }
        "/api/account" => {
            let names: Vec<String> = cfg.platforms().into_iter().map(|p| p.name).collect();
            let mut all = crate::account::all(&state.data, &names);
            for name in &names {
                if let Ok(Some(m)) = crate::messages::kept(&state.data, name) {
                    let a = all.entry(name.clone()).or_insert_with(|| json!({}));
                    a["messages"] = m;
                }
            }
            json!({"platforms": all})
        }
        "/api/playlists" => serde_json::to_value(crate::playlists::view(
            &cfg,
            &store,
            &views::records(&cfg, &store)?,
            &state.data,
        )?)
        .unwrap(),
        "/api/art" => {
            let content = views::content(&store, &views::records(&cfg, &store)?)?;
            json!({"designs": crate::art::available(
                &cfg,
                content.designs.iter().map(|d| d.slug.as_str()),
            )})
        }
        // What is kept; the POST of the same name reads it again.
        "/api/thread" => {
            let (Some(p), Some(id)) = (q.get("platform"), q.get("post")) else {
                return Err(CliError::Usage("a thread needs platform and post".into()));
            };
            match crate::people::kept_thread(&state.data, p, id) {
                Ok(t) => json!({"platform": p, "post": id, "thread": t}),
                Err(e) => json!({"platform": p, "post": id, "thread": null, "problem": e}),
            }
        }
        "/api/people" => serde_json::to_value(crate::people::view(
            &cfg,
            &views::content_posts(&store, &views::records(&cfg, &store)?)?,
            &state.data,
        ))
        .unwrap(),
        "/api/inbox" => {
            drop(store);
            let inbox = inbox::read(&cfg, &state.data, &[]);
            // For the phone copy alone; the reading stands without it.
            let _ = inbox::keep_seen(&state.data, &inbox);
            let store = Store::open(&state.data)?;
            json!({
                "inbox": inbox,
                "replies": store.reply_log(50)?,
                "watcher": crate::watcher::read(&cfg),
            })
        }
        _ => return Err(CliError::NotFound(path.to_string())),
    };
    Ok(v)
}

#[derive(Deserialize)]
struct Confirm {
    token: String,
}

#[derive(Deserialize)]
struct ThreadBody {
    platform: String,
    post_id: String,
}

#[derive(Deserialize)]
struct PeopleBody {
    platform: String,
    what: crate::people::What,
}

#[derive(Deserialize)]
struct LinkSuggested {
    items: Vec<views::Suggestion>,
}

#[derive(Deserialize)]
struct LinkBody {
    platform: String,
    post_id: String,
    design: Option<String>,
}

fn post_api(state: &State, path: &str, body: Value) -> (u16, Value) {
    let err =
        |status: u16, st: &str, d: String| (status, json!({"error": {"state": st, "detail": d}}));
    let cfg = match config(state) {
        Ok(c) => c,
        Err(e) => return err(500, "failed", e.to_string()),
    };
    let mut store = match Store::open(&state.data) {
        Ok(s) => s,
        Err(e) => return err(500, "failed", e.to_string()),
    };
    match path {
        "/api/snapshot" => {
            let opts = snapshot::Options {
                scheduled: false,
                again: true,
                only: vec![],
            };
            match snapshot::run(&cfg, &mut store, &opts) {
                Ok(r) => (200, serde_json::to_value(r).unwrap()),
                Err(e) => err(500, "failed", e.to_string()),
            }
        }
        "/api/reply/preview" => {
            let a: Action = match serde_json::from_value(body) {
                Ok(a) => a,
                Err(e) => return err(400, "invalid", e.to_string()),
            };
            match inbox::preview(&cfg, &store, &a) {
                Ok(p) => {
                    let token = match random_hex(16) {
                        Ok(t) => t,
                        Err(e) => return err(500, "failed", e.to_string()),
                    };
                    let mut pending = state.pending.lock().unwrap();
                    pending.retain(|_, (_, at)| at.elapsed() < CONFIRM_TTL);
                    pending.insert(token.clone(), (a, Instant::now()));
                    (
                        200,
                        json!({"preview": p, "token": token, "writes": state.writes}),
                    )
                }
                Err(r) => (409, json!({"error": r})),
            }
        }
        "/api/reply/send" => {
            if !state.writes {
                return err(403, "read_only", "the portal is read-only: start it with `creator-portal serve --writes` to reply".into());
            }
            let c: Confirm = match serde_json::from_value(body) {
                Ok(c) => c,
                Err(e) => return err(400, "invalid", e.to_string()),
            };
            let taken = state.pending.lock().unwrap().remove(&c.token);
            let Some((a, at)) = taken else {
                return err(
                    409,
                    "expired",
                    "preview the reply again: this confirmation is unknown or already used".into(),
                );
            };
            if at.elapsed() >= CONFIRM_TTL {
                return err(
                    409,
                    "expired",
                    "the preview is over ten minutes old: preview it again".into(),
                );
            }
            match inbox::send(&cfg, &store, &a) {
                Ok(s) => (200, serde_json::to_value(s).unwrap()),
                Err(r) => (409, json!({"error": r})),
            }
        }
        "/api/playlists/refresh" => {
            // Reading the account's lists signs in with the Pixoo tool,
            // which may ask for the Keychain: only when the page asks, at
            // the screen, and only with {"live": true}.
            let live = body.get("live").and_then(Value::as_bool).unwrap_or(false);
            let rec = match views::records(&cfg, &store) {
                Ok(r) => r,
                Err(e) => return err(500, "failed", e.to_string()),
            };
            let r = crate::playlists::refresh(&cfg, &store, &rec, &state.data, live);
            (200, serde_json::to_value(r).unwrap())
        }
        // Both run a platform's tool, which may ask for the Keychain: only
        // when the page asks, interactively. Neither changes anything there.
        "/api/thread" => {
            let t: ThreadBody = match serde_json::from_value(body) {
                Ok(t) => t,
                Err(e) => return err(400, "invalid", e.to_string()),
            };
            let known = views::records(&cfg, &store).and_then(|r| views::posts(&store, &r));
            match known {
                Ok(posts)
                    if posts
                        .iter()
                        .any(|p| p.platform == t.platform && p.id == t.post_id) => {}
                Ok(_) => return err(404, "not_found", "no stored post has this id".into()),
                Err(e) => return err(500, "failed", e.to_string()),
            }
            match crate::people::read_thread(&cfg, &state.data, &t.platform, &t.post_id) {
                Ok(thread) => (
                    200,
                    json!({"platform": t.platform, "post": t.post_id, "thread": thread}),
                ),
                Err(p) => (409, json!({"error": p})),
            }
        }
        "/api/people/refresh" => {
            let r: PeopleBody = match serde_json::from_value(body) {
                Ok(r) => r,
                Err(e) => return err(400, "invalid", e.to_string()),
            };
            if let Err(e) = cfg.platform(&r.platform) {
                return err(400, "invalid", e.to_string());
            }
            let posts =
                match views::records(&cfg, &store).and_then(|rec| views::posts(&store, &rec)) {
                    Ok(p) => p,
                    Err(e) => return err(500, "failed", e.to_string()),
                };
            let done = crate::people::refresh(&cfg, &posts, &state.data, &r.platform, r.what);
            (200, serde_json::to_value(done).unwrap())
        }
        "/api/link" => {
            if !state.writes {
                return err(
                    403,
                    "read_only",
                    "the portal is read-only: start it with `serve --writes` to link posts".into(),
                );
            }
            let l: LinkBody = match serde_json::from_value(body) {
                Ok(l) => l,
                Err(e) => return err(400, "invalid", e.to_string()),
            };
            match store.link(
                &l.platform,
                &l.post_id,
                l.design.as_deref().filter(|d| !d.is_empty()),
            ) {
                Ok(()) => (200, json!({"linked": l.design})),
                Err(e) => err(500, "failed", e.to_string()),
            }
        }
        "/api/link/suggested" => {
            if !state.writes {
                return err(
                    403,
                    "read_only",
                    "the portal is read-only: start it with `serve --writes` to link posts".into(),
                );
            }
            let l: LinkSuggested = match serde_json::from_value(body) {
                Ok(l) => l,
                Err(e) => return err(400, "invalid", e.to_string()),
            };
            let linked = views::records(&cfg, &store)
                .and_then(|rec| views::link_suggested(&store, &rec, &l.items));
            match linked {
                Ok((ok, skipped)) => (200, json!({"linked": ok, "skipped": skipped})),
                Err(e) => err(500, "failed", e.to_string()),
            }
        }
        _ => err(404, "not_found", "no such route".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "s3cret";

    fn req<'a>(
        m: &'a Method,
        path: &'a str,
        host: Option<&'a str>,
        origin: Option<&'a str>,
        secret: Option<&'a str>,
    ) -> Incoming<'a> {
        Incoming {
            method: m,
            path,
            host,
            origin,
            secret,
            fetch_site: None,
        }
    }

    fn g(
        m: Method,
        path: &str,
        host: &str,
        origin: Option<&str>,
        secret: Option<&str>,
    ) -> Option<u16> {
        gate(&req(&m, path, Some(host), origin, secret), 8765, S).map(|(s, _)| s)
    }

    #[test]
    fn only_this_listener_s_host_is_answered() {
        assert_eq!(g(Method::Get, "/", "127.0.0.1:8765", None, None), None);
        assert_eq!(g(Method::Get, "/", "localhost:8765", None, None), None);
        assert_eq!(
            g(Method::Get, "/", "evil.example:8765", None, None),
            Some(421)
        );
        assert_eq!(g(Method::Get, "/", "127.0.0.1:9999", None, None), Some(421));
        assert_eq!(
            gate(&req(&Method::Get, "/", None, None, None), 8765, S).map(|x| x.0),
            Some(421)
        );
    }

    #[test]
    fn the_api_needs_the_secret_and_a_change_needs_this_origin() {
        let local = "127.0.0.1:8765";
        assert_eq!(g(Method::Get, "/api/status", local, None, None), Some(403));
        assert_eq!(
            g(Method::Get, "/api/status", local, None, Some("guess")),
            Some(403)
        );
        assert_eq!(g(Method::Get, "/api/status", local, None, Some(S)), None);
        assert_eq!(
            g(Method::Post, "/api/snapshot", local, None, Some(S)),
            Some(403)
        );
        assert_eq!(
            g(
                Method::Post,
                "/api/snapshot",
                local,
                Some("https://evil.example"),
                Some(S)
            ),
            Some(403)
        );
        assert_eq!(
            g(
                Method::Post,
                "/api/snapshot",
                local,
                Some("http://127.0.0.1:8765"),
                Some(S)
            ),
            None
        );
        let cross = Incoming {
            fetch_site: Some("cross-site"),
            ..req(&Method::Get, "/api/status", Some(local), None, Some(S))
        };
        assert_eq!(gate(&cross, 8765, S).map(|x| x.0), Some(403));
    }

    /// An `<img>` cannot send the secret, so art is served without it, but
    /// only to this listener's own pages.
    /// Every file under web/ is built in and served, and nothing listed is
    /// missing; every module a script imports is one of them; every skin
    /// the switch offers has its module and stylesheet.
    #[test]
    fn every_web_file_is_served_and_every_import_resolves() {
        let web = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
        let mut on_disk = Vec::new();
        let mut stack = vec![web.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    let rel = p
                        .strip_prefix(&web)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    if rel != "index.html" && !rel.ends_with(".md") {
                        on_disk.push(format!("/{rel}"));
                    }
                }
            }
        }
        on_disk.sort();
        let listed: Vec<String> = ASSETS.iter().map(|(p, _)| p.to_string()).collect();
        assert_eq!(
            on_disk, listed,
            "ASSETS and web/ differ (keep ASSETS sorted)"
        );
        for (path, body) in ASSETS {
            let disk = std::fs::read_to_string(web.join(&path[1..])).unwrap();
            assert_eq!(&disk, body, "{path}");
            if !path.ends_with(".js") {
                continue;
            }
            let dir = &path[..path.rfind('/').unwrap() + 1];
            for piece in body.split(" from \"").skip(1) {
                let target = &piece[..piece.find('"').unwrap()];
                let mut parts: Vec<&str> = dir.split('/').filter(|x| !x.is_empty()).collect();
                for seg in target.split('/') {
                    match seg {
                        "." => {}
                        ".." => {
                            parts.pop();
                        }
                        s => parts.push(s),
                    }
                }
                let resolved = format!("/{}", parts.join("/"));
                assert!(
                    asset(&resolved).is_some(),
                    "{path} imports {target}, which is not served"
                );
            }
        }
        let skins = asset("/core/skin.js").unwrap().1;
        let ids: Vec<&str> = skins
            .split("{ id: \"")
            .skip(1)
            .map(|x| &x[..x.find('"').unwrap()])
            .collect();
        assert_eq!(ids, ["gallery", "console", "panel"]);
        for id in ids {
            for f in ["skin.js", "skin.css"] {
                assert!(asset(&format!("/skins/{id}/{f}")).is_some(), "{id}/{f}");
            }
        }
        assert!(INDEX.contains("src=\"/app.js\"") && INDEX.contains("href=\"/core/core.css\""));
    }

    #[test]
    fn art_needs_no_secret_but_stays_on_this_listener() {
        let local = "127.0.0.1:8765";
        assert_eq!(g(Method::Get, "/art/art/lake", local, None, None), None);
        assert_eq!(
            g(Method::Get, "/art/art/lake", "evil.example", None, None),
            Some(421)
        );
        for (site, want) in [
            ("cross-site", Some(403)),
            ("same-site", Some(403)),
            ("same-origin", None),
            ("none", None),
        ] {
            let r = Incoming {
                fetch_site: Some(site),
                ..req(&Method::Get, "/art/art/lake", Some(local), None, None)
            };
            assert_eq!(gate(&r, 8765, S).map(|x| x.0), want, "{site}");
        }
        assert_eq!(g(Method::Get, "/api/art", local, None, None), Some(403));
    }

    #[test]
    fn query_values_decode() {
        let q = parse_query("platform=divoom&post=12%2034&x=a+b&bad=%zz&odd=%e9%&wide=%é");
        assert_eq!(q["post"], "12 34");
        assert_eq!(q["x"], "a b");
        assert_eq!(q["bad"], "%zz");
        assert_eq!(
            q["odd"], "\u{fffd}%",
            "a byte that is not UTF-8 is replaced, a lone % kept"
        );
        assert_eq!(
            q["wide"], "%\u{e9}",
            "a % before a multi-byte character does not split it"
        );
    }
}
