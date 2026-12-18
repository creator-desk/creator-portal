//! `serve` from outside, over real HTTP on 127.0.0.1: the art routes, the
//! art list, and linking suggestions. Every test has its own data and
//! config, and the only platform tool is a stand-in script.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde_json::Value;

const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";

struct Portal {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

struct Server {
    child: Child,
    port: u16,
    secret: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

fn fake_youtube(dir: &Path) -> PathBuf {
    let p = dir.join("fake-yt");
    std::fs::write(
        &p,
        r#"#!/bin/sh
case "$1 $2" in
  "info --json") echo '{"schema":"cli-info/v1","name":"fake","version":"1.0.0","profiles":["social/v1"]}' ;;
  "accounts list") echo '{"schema":"account-list/v1","items":[{"platform":"youtube","id":"UCdummy","name":"Example Studio","followers":3,"following":null,"posts":1}]}' ;;
  "comments list") echo "$*" >> "$(dirname "$0")/yt-calls"; echo '{"schema":"comment-list/v1","items":[{"platform":"youtube","post_id":"dummyVid001","comment_id":"UgzDummyComment01","author":"Commenter A","text":"<img src=x onerror=alert(1)>","created_at":"2026-12-09T15:00:00Z","likes":null,"yours":false,"replies":[]}]}' ;;
  "posts list") echo '{"schema":"post-list/v1","items":[{"platform":"youtube","id":"dummyVid001","title":"Snowy Harbour","views":7,"likes":1,"comments":0,"shares":null,"saves":null}]}' ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

impl Portal {
    /// A store with one unjoined post, "Snowy Harbour", which the fixture
    /// calendar's design of that title suggests; art for that design.
    fn new() -> Portal {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("gallery")).unwrap();
        std::fs::write(root.join("gallery/snowy-harbour-art.gif"), GIF).unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for f in ["pixoo.sh", "flow.sh", "flow.json"] {
            std::fs::copy(fixtures.join("playlists").join(f), root.join(f)).unwrap();
        }
        let cfg = serde_json::json!({
            "plan_dir": fixtures.display().to_string(),
            "art": [root.join("gallery/{slug}-art.gif").display().to_string()],
            "platforms": [{"name": "youtube", "program": fake_youtube(&root).display().to_string()}],
            "playlists": fixtures.join("playlists/plan.json").display().to_string(),
            "flow_tool": [root.join("flow.sh").display().to_string()],
            "pixoo": root.join("pixoo.sh").display().to_string(),
        });
        std::fs::write(root.join("config.json"), cfg.to_string()).unwrap();
        let p = Portal { _dir: dir, root };
        let out = p.cmd().arg("snapshot").output().unwrap();
        assert!(out.status.success(), "{:?}", out);
        p
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_creator-portal"));
        c.env("CREATOR_PORTAL_DATA", self.root.join("data"))
            .env("CREATOR_PORTAL_CONFIG", self.root.join("config.json"))
            .env("PATH", "/usr/bin:/bin");
        c
    }

    fn serve(&self, writes: bool) -> Server {
        let mut c = self.cmd();
        c.args(["serve", "--port", "0"]);
        if writes {
            c.arg("--writes");
        }
        let mut child = c
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stderr.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port: u16 = line
            .split("http://127.0.0.1:")
            .nth(1)
            .and_then(|r| r.split('/').next())
            .and_then(|p| p.parse().ok())
            .unwrap_or_else(|| panic!("no address in {line:?}"));
        let mut s = Server {
            child,
            port,
            secret: String::new(),
        };
        let page = String::from_utf8(s.get("/", &[]).body).unwrap();
        s.secret = page
            .split("name=\"portal-secret\" content=\"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .unwrap()
            .to_string();
        s
    }
}

impl Server {
    fn request(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let mut tcp = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        // HTTP/1.0: a plain body to the end of the stream, never chunked.
        let mut req = format!(
            "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nContent-Length: {}\r\n",
            self.port,
            body.len()
        );
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        tcp.write_all(req.as_bytes()).unwrap();
        let mut raw = Vec::new();
        tcp.read_to_end(&mut raw).unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        let mut lines = head.lines();
        let status = lines
            .next()
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let headers = lines
            .filter_map(|l| l.split_once(": "))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Reply {
            status,
            headers,
            body: raw[split + 4..].to_vec(),
        }
    }

    fn get(&self, path: &str, headers: &[(&str, &str)]) -> Reply {
        self.request("GET", path, headers, "")
    }

    fn api(&self, path: &str) -> Reply {
        let secret = self.secret.clone();
        self.get(path, &[("X-Portal-Secret", &secret)])
    }

    fn post(&self, path: &str, body: &str) -> Reply {
        let origin = format!("http://127.0.0.1:{}", self.port);
        let secret = self.secret.clone();
        self.request(
            "POST",
            path,
            &[
                ("X-Portal-Secret", &secret),
                ("Origin", &origin),
                ("Content-Type", "application/json"),
            ],
            body,
        )
    }
}

#[test]
fn art_is_an_image_of_a_known_design_for_this_page_only() {
    let p = Portal::new();
    let s = p.serve(false);

    let r = s.get("/art/art/snowy-harbour", &[]);
    assert_eq!(r.status, 200);
    assert_eq!(r.body, GIF);
    assert_eq!(r.header("Content-Type"), Some("image/gif"));
    assert_eq!(
        r.header("Cross-Origin-Resource-Policy"),
        Some("same-origin")
    );
    assert_eq!(r.header("X-Content-Type-Options"), Some("nosniff"));
    assert_eq!(r.header("Cache-Control"), Some("private, max-age=300"));

    for path in [
        "/art/face/snowy-harbour",
        "/art/poster/snowy-harbour",
        "/art/art/example-lantern",
        "/art/art/..%2Fgallery%2Fsnowy-harbour",
        "/art/art/",
    ] {
        assert_eq!(s.get(path, &[]).status, 404, "{path}");
    }
    assert_eq!(
        s.get("/art/art/snowy-harbour", &[("Sec-Fetch-Site", "same-site")])
            .status,
        403
    );

    assert_eq!(
        s.get("/api/art", &[]).status,
        403,
        "the list needs the secret"
    );
    let r = s.api("/api/art");
    assert_eq!(r.status, 200);
    assert_eq!(
        r.json(),
        serde_json::json!({"designs": {"snowy-harbour": ["art"]}})
    );
}

#[test]
fn linking_suggestions_needs_writes_and_skips_what_no_longer_stands() {
    let p = Portal::new();
    let item = r#"{"platform":"youtube","post_id":"dummyVid001","design":"snowy-harbour"}"#;
    let wrong = r#"{"platform":"youtube","post_id":"dummyVid001","design":"example-lantern"}"#;
    {
        let s = p.serve(false);
        let r = s.post("/api/link/suggested", &format!(r#"{{"items":[{item}]}}"#));
        assert_eq!(r.status, 403);
        assert_eq!(r.json()["error"]["state"], "read_only");
    }
    let s = p.serve(true);
    assert_eq!(
        s.post("/api/link/suggested", r#"{"items":"x"}"#).status,
        400
    );
    let r = s.post(
        "/api/link/suggested",
        &format!(r#"{{"items":[{wrong},{item}]}}"#),
    );
    assert_eq!(r.status, 200);
    let v = r.json();
    assert_eq!(v["linked"].as_array().unwrap().len(), 1);
    assert_eq!(v["skipped"][0]["design"], "example-lantern");

    let c = s.api("/api/content").json();
    let harbour = c["designs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["slug"] == "snowy-harbour")
        .unwrap();
    assert_eq!(harbour["posts"][0]["joined_by"], "suggestion");
    assert!(c["unjoined"].as_array().unwrap().is_empty());

    let again = s.post("/api/link/suggested", &format!(r#"{{"items":[{item}]}}"#));
    assert_eq!(
        (
            again.json()["linked"].as_array().unwrap().len(),
            again.json()["skipped"].as_array().unwrap().len()
        ),
        (0, 1),
        "a second click links nothing twice"
    );
}

#[test]
fn conversations_report_an_unusable_local_copy() {
    let p = Portal::new();
    let people = p.root.join("data/people");
    std::fs::create_dir_all(&people).unwrap();
    std::fs::write(people.join("divoom.json"), "{}").unwrap();
    let reply = p.serve(false).api("/api/conversations");
    assert_eq!(reply.status, 500);
    assert!(reply.json()["error"]["detail"]
        .as_str()
        .unwrap()
        .contains("people refresh"));
}

#[test]
fn a_thread_is_read_only_when_posted_for_and_then_kept() {
    let p = Portal::new();
    let s = p.serve(false);
    let calls = || {
        std::fs::read_to_string(p.root.join("yt-calls"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    assert_eq!(s.get("/api/conversations", &[]).status, 403);
    assert_eq!(s.api("/api/conversations").json(), serde_json::json!({}));
    let path = "/api/thread?platform=youtube&post=dummyVid001";
    assert_eq!(s.get(path, &[]).status, 403, "needs the secret");
    assert!(s.api(path).json()["thread"].is_null());
    assert!(s.api("/api/people").json()["platforms"][0]["people"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(calls(), 0, "a GET runs no tool");

    let body = r#"{"platform":"youtube","post_id":"dummyVid001"}"#;
    assert_eq!(
        s.request(
            "POST",
            "/api/thread",
            &[("Content-Type", "application/json")],
            body
        )
        .status,
        403,
        "nothing but this page may ask"
    );
    for (body, status) in [
        (r#"{"platform":"youtube","post_id":"--help"}"#, 404),
        (r#"{"platform":"example","post_id":"dummyVid001"}"#, 404),
        (r#"{"platform":"youtube"}"#, 400),
    ] {
        assert_eq!(s.post("/api/thread", body).status, status, "{body}");
    }
    for (body, status) in [
        (r#"{"platform":"example","what":"comments"}"#, 400),
        (r#"{"platform":"youtube","what":"everything"}"#, 400),
    ] {
        assert_eq!(s.post("/api/people/refresh", body).status, status, "{body}");
    }
    assert_eq!(calls(), 0, "only a post the store holds is asked about");

    // Read-only, and still allowed: it changes nothing on the platform.
    let r = s.post("/api/thread", body);
    assert_eq!(r.status, 200);
    let read = r.json()["thread"].clone();
    assert_eq!(read["comments"][0]["text"], "<img src=x onerror=alert(1)>");
    assert_eq!(calls(), 1);
    assert_eq!(s.api(path).json()["thread"], read);
    let people = s.api("/api/people").json();
    assert_eq!(
        people["platforms"][0]["people"][0]["name"], "Commenter A",
        "{people}"
    );
    assert_eq!(calls(), 1);

    let r = s.post(
        "/api/people/refresh",
        r#"{"platform":"youtube","what":"followers"}"#,
    );
    assert!(r.json()["problems"][0]
        .as_str()
        .unwrap()
        .contains("no command that lists followers"));
}

#[test]
fn tunes_render_once_for_this_page_only_and_playlists_read_no_account() {
    let p = Portal::new();
    let s = p.serve(false);
    let calls = || {
        std::fs::read_to_string(p.root.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };

    let r = s.get("/tune/example-tune", &[]);
    assert_eq!(r.status, 200);
    assert_eq!(r.header("Content-Type"), Some("audio/wav"));
    assert!(r.body.starts_with(b"RIFF"));
    assert_eq!(s.get("/tune/example-tune", &[]).status, 200);
    assert_eq!(
        calls()
            .iter()
            .filter(|c| c.starts_with("tune render"))
            .count(),
        1,
        "rendered once, then kept"
    );
    for path in [
        "/tune/no-such-tune",
        "/tune/..%2Fcalls",
        "/tune/",
        "/tune/Example",
    ] {
        assert_eq!(s.get(path, &[]).status, 404, "{path}");
    }
    assert_eq!(
        s.get("/tune/example-tune", &[("Sec-Fetch-Site", "same-site")])
            .status,
        403
    );

    assert_eq!(s.get("/api/playlists", &[]).status, 403, "needs the secret");
    let v = s.api("/api/playlists").json();
    assert_eq!(v["playlists"][0]["name"], "Example Evenings");
    let r = s.post("/api/playlists/refresh", "{}");
    assert_eq!((r.status, &r.json()["flow"]), (200, &serde_json::json!(0)));
    assert!(
        !calls().iter().any(|c| c.starts_with("playlist")),
        "without live: true the account is not read"
    );
    let r = s.post("/api/playlists/refresh", r#"{"live":true}"#);
    assert_eq!(r.json()["live"], 2);
    assert_eq!(
        s.api("/api/playlists").json()["playlists"][0]["live"]["play_id"],
        7001
    );
}

/// Connect as a browser does: one request, and the connection left open
/// unless the answer says to close it.
fn browse(port: u16, path: &str) -> std::io::Result<(String, Option<TcpStream>)> {
    let mut tcp = TcpStream::connect(("127.0.0.1", port))?;
    tcp.set_read_timeout(Some(std::time::Duration::from_secs(10)))?;
    write!(tcp, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")?;
    let mut raw = Vec::new();
    let mut buf = [0; 4096];
    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
        match tcp.read(&mut buf)? {
            0 => break,
            n => raw.extend_from_slice(&buf[..n]),
        }
    }
    let head = String::from_utf8_lossy(&raw).to_string();
    let open = !head.contains("\r\nConnection: close\r\n");
    Ok((head, open.then_some(tcp)))
}

#[test]
fn no_connection_waits_behind_another() {
    let portal = Portal::new();
    let s = portal.serve(false);
    let port = s.port;
    for path in ["/", "/app.js", "/api/status", "/nowhere"] {
        let (head, open) = browse(port, path).unwrap();
        assert!(head.starts_with("HTTP/1.1 "), "{path}: {head}");
        assert!(open.is_none(), "{path} leaves its connection open");
    }
    for _ in 0..20 {
        let burst: Vec<_> = (0..12)
            .map(|_| std::thread::spawn(move || browse(port, "/app.js")))
            .collect();
        // Connections still open stay so until the whole burst is answered.
        let held: Vec<_> = burst.into_iter().map(|b| b.join().unwrap()).collect();
        for answer in held {
            let (head, _) = answer.expect("answered in time");
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        }
    }
}

/// The whole answer to `request`, head and body as they came.
fn raw_answer(port: u16, request: &str) -> (String, Vec<u8>) {
    let mut tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
    tcp.set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    write!(tcp, "{request}\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
    // No more requests, so the server closes its side after this answer.
    tcp.shutdown(std::net::Shutdown::Write).unwrap();
    let mut raw = Vec::new();
    tcp.read_to_end(&mut raw).unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(raw[..split].to_vec()).unwrap();
    (head, raw[split + 4..].to_vec())
}

/// A chunked body, put together.
fn unchunked(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let line = body.windows(2).position(|w| w == b"\r\n").unwrap();
        let size = std::str::from_utf8(&body[..line]).unwrap();
        let n = usize::from_str_radix(size.trim(), 16).unwrap();
        body = &body[line + 2..];
        out.extend_from_slice(&body[..n]);
        body = &body[n + 2..];
        if n == 0 {
            assert!(body.is_empty(), "nothing after the last chunk");
            return out;
        }
    }
}

#[test]
fn closing_the_connection_changes_nothing_else_in_the_answer() {
    let portal = Portal::new();
    let big = [GIF, vec![7; 100_000].as_slice()].concat();
    std::fs::write(portal.root.join("gallery/example-big-art.gif"), &big).unwrap();
    let s = portal.serve(false);
    let script = include_bytes!("../web/skins/console/skin.js");
    // (request, its status, the body it must carry)
    let asked: [(&str, &str, &[u8]); 6] = [
        ("GET /art/art/snowy-harbour HTTP/1.1", "200", GIF),
        ("GET /art/art/example-big HTTP/1.1", "200", &big),
        ("GET /art/art/example-big HTTP/1.0", "200", &big),
        ("GET /skins/console/skin.js HTTP/1.1", "200", script),
        ("GET /skins/console/skin.js HTTP/1.0", "200", script),
        ("HEAD /skins/console/skin.js HTTP/1.1", "403", b""),
    ];
    let mut chunked = 0;
    for (request, status, body) in asked {
        let (head, sent) = raw_answer(s.port, request);
        let lines: Vec<&str> = head.split("\r\n").collect();
        let version = request.rsplit(' ').next().unwrap();
        assert!(
            lines[0].starts_with(&format!("{version} {status} ")),
            "{request}: {head}"
        );
        assert_eq!(lines[1], "Connection: close", "{request}");
        let named = |name: &str| {
            let is = |l: &&&str| l.to_ascii_lowercase().starts_with(&format!("{name}:"));
            lines.iter().filter(is).count()
        };
        assert_eq!(named("connection"), 1, "{request}: {head}");
        assert_eq!(named("content-security-policy"), 1, "{request}: {head}");
        let pieces = named("transfer-encoding");
        assert_eq!(pieces + named("content-length"), 1, "{request}: {head}");
        chunked += pieces;
        if pieces == 1 {
            assert_eq!(unchunked(&sent), body, "{request}");
        } else {
            assert_eq!(sent, body, "{request}");
        }
    }
    assert!(chunked >= 2, "a long body goes in chunks");
}
