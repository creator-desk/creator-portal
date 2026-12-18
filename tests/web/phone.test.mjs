// The phone page: what is published, how it signs in, and what it makes of
// the copy it reads.
import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cpSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, extname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { runInNewContext } from "node:vm";
import { gzipSync, inflateSync } from "node:zlib";
import { core } from "./load.mjs";

globalThis.document ??= { querySelector: () => null, addEventListener() {} };
globalThis.window ??= { addEventListener() {} };

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const CLIENT = "000000000000-exampleexample.apps.googleusercontent.com";
const tmp = mkdtempSync(join(tmpdir(), "cp-site-"));
const site = join(tmp, "site");
const build = (out, id) => execFileSync(process.execPath, [join(repo, "site", "build.mjs"), out], { env: { ...process.env, GOOGLE_WEB_CLIENT_ID: id }, stdio: "pipe" });
build(site, CLIENT);
writeFileSync(join(tmp, "package.json"), '{"type":"module"}');

const files = readdirSync(site, { recursive: true, withFileTypes: true })
  .filter((f) => f.isFile())
  .map((f) => join(f.parentPath ?? f.path, f.name));
const text = (f) => readFileSync(f, "utf8");
const g = await import(pathToFileURL(join(site, "google.js")));
const phone = await import(pathToFileURL(join(site, "core", "api.js")));
const mac = await core("api.js");

test("only fixed files are published, and every page runs under a policy", () => {
  assert.deepEqual([...new Set(files.map(extname))].sort(), [".css", ".html", ".js", ".png", ".svg", ".webmanifest"]);
  for (const f of files.filter((x) => x.endsWith(".html"))) {
    const page = text(f);
    const policy = page.match(/http-equiv="Content-Security-Policy" content="([^"]+)"/)?.[1];
    assert.match(policy || "", /^default-src 'none'; /, f);
    assert.doesNotMatch(policy, /unsafe|\*|accounts\.google|gstatic/, f);
    for (const script of page.split(/<script/i).slice(1)) {
      assert.ok(/^ type="module" src="[a-z]+\.js"><\/script>/.test(script), "a script of the site's own, and none in the page");
    }
    assert.doesNotMatch(page, /<style|\sstyle=|\son[a-z]+=/, f);
    assert.doesNotMatch(page, /(?:src|href)="\//, `${f}: the site is not at the root of its host`);
    assert.doesNotMatch(page, /\{\{/, f);
    assert.match(policy, / manifest-src 'self'; /, f);
    assert.match(page, /<link rel="manifest" href="manifest\.webmanifest">/, f);
    assert.match(page, /<link rel="apple-touch-icon" href="apple-touch-icon\.png">/, f);
    assert.match(page, /<meta name="theme-color" media="\(prefers-color-scheme: dark\)"/, f);
    assert.match(page, /<meta name="apple-mobile-web-app-capable" content="yes">/, f);
  }
  const index = text(join(site, "index.html"));
  assert.match(index, /script-src 'self'; /);
  assert.match(index, /connect-src https:\/\/www\.googleapis\.com; worker-src 'self'; /);
  assert.equal(index.match(/<meta name="google-client" content="([^"]*)">/)?.[1], CLIENT);
});

test("no address in the phone's code is the portal's own", () => {
  // The portal's routes start at the root of its host; the phone has none.
  for (const f of files.filter((x) => /\.(js|css)$/.test(x))) assert.doesNotMatch(text(f), /["'`(]\/(api|art|tune|core|skins|app)\b/, f);
});

test("a wrong client ID, or a folder in use, builds nothing", () => {
  assert.throws(() => build(join(tmp, "bad"), "not-a-client"));
  assert.throws(() => build(site, CLIENT));
  build(join(tmp, "unset"), "");
  assert.match(text(join(tmp, "unset", "index.html")), /name="google-client" content=""/);
});

test("a sw.js whose placeholders the build cannot fill builds nothing", () => {
  for (const [from, to] of [
    ['["{{SHELL}}"]', '[ "{{SHELL}}" ]'],
    ['"{{VERSION}}"', '"{{VERSION}}-x"'],
  ]) {
    const copy = mkdtempSync(join(tmp, "drift-"));
    for (const d of ["site", "web"]) cpSync(join(repo, d), join(copy, d), { recursive: true });
    const sw = join(copy, "site", "sw.js");
    writeFileSync(sw, text(sw).replace(from, to));
    assert.throws(
      () => execFileSync(process.execPath, [join(copy, "site", "build.mjs"), join(copy, "out")], { env: { ...process.env, GOOGLE_WEB_CLIENT_ID: CLIENT }, stdio: "pipe" }),
      /sw\.js/,
      to,
    );
  }
});

test("the phone answers for everything the portal's page asks", () => {
  for (const k of Object.keys(mac)) assert.ok(k in phone, `site/core/api.js exports ${k}`);
  for (const k of Object.keys(mac.api)) assert.equal(typeof phone.api[k], "function", `api.${k}`);
  assert.equal(mac.PHONE, false);
  assert.equal(phone.PHONE, true);
  assert.equal(phone.WRITES, false);
});

test("the copy answers as the portal would, and what it lacks is said", async () => {
  phone.use({
    status: { writes: false, platforms: [] },
    art: { "example-lake": { art: "data:image/gif;base64,R0lGODlh" } },
    sparks: { 7: { hours: ["seven"] }, 30: { hours: ["thirty"] } },
    calendar: { entries: [{ date: "2026-12-01", slots: [{ day: "2026-12-03" }] }, { date: "2026-12-20", slots: [] }] },
    history: { "divoom:900001": { points: [], cut: true } },
    history_days: 7,
    inbox: null,
  });
  assert.equal(phone.artUrl("example-lake"), "data:image/gif;base64,R0lGODlh");
  assert.equal(phone.artUrl("example-none"), "");
  assert.deepEqual(await phone.api.art(), { designs: { "example-lake": ["art"] } });
  assert.deepEqual((await phone.api.sparks(90)).hours, ["thirty"]);
  assert.deepEqual((await phone.api.calendar("2026-12-02", "2026-12-05")).entries.map((e) => e.date), ["2026-12-01"], "a slot's day counts");
  assert.equal((await phone.api.calendar()).entries.length, 2);
  assert.deepEqual(await phone.api.history("divoom", "900001"), { platform: "divoom", post: "900001", days: 7, points: [], cut: true });
  assert.equal(phone.api.waiting(), null, "never counted is not 0");
  await assert.rejects(phone.api.reception(30), /not in this copy/);
  await assert.rejects(phone.api.account(), /not in this copy/, "an older copy has no account");
  phone.use({ account: { divoom: { rewards: { level: 4 } } } });
  assert.equal((await phone.api.account()).platforms.divoom.rewards.level, 4);
  assert.equal(phone.hasPeople(), false);
  assert.equal(await phone.api.conversations(), null);
  await assert.rejects(phone.api.people(), /on your Mac/, "no people unless the copy carries them");

  const c1 = { comment_id: "c1", author: "Commenter A", text: "Lovely", yours: false, answered: false, replies: [] };
  phone.use({
    account: { divoom: { rewards: { level: 4 } } },
    people: { divoom: { followers: { read_at: "2026-12-10T12:00:00Z", count: 1 }, comments: { posts: 1 }, people: [{ name: "Commenter A", follows_you: true }], threads: { 900001: { read_at: "2026-12-10T12:00:00Z", comments: [c1] } }, unanswered: [{ post_id: "900001", comment_id: "c1", author: "Commenter A", text: "Lovely" }] } },
  });
  assert.equal(phone.hasPeople(), true);
  assert.deepEqual((await phone.api.conversations())["900001"].comments, [c1]);
  const people = await phone.api.people();
  assert.deepEqual(people.platforms.map((p) => [p.platform, p.people.length]), [["divoom", 1]]);
  assert.equal((await phone.api.thread("divoom", "900001")).thread.comments[0].author, "Commenter A");
  assert.equal((await phone.api.thread("divoom", "900009")).thread, null, "not read is null, not empty");
  assert.equal((await phone.api.account()).platforms.divoom.unanswered[0].comment_id, "c1");
  await assert.rejects(phone.api.readThread("divoom", "900001"), /on your Mac/, "the phone runs no tool");
  for (const k of ["inbox", "readThread", "refreshPeople", "snapshot", "link", "replySend"]) await assert.rejects(phone.api[k](), /on your Mac/);
});

test("the sign-in asks for the one permission and comes back to this page", () => {
  const at = (o) => new URL(g.signInUrl({ clientId: CLIENT, redirect: "https://example.invalid/creator-portal/", state: "s1", ...o }));
  const u = at({});
  assert.equal(u.origin + u.pathname, "https://accounts.google.com/o/oauth2/v2/auth");
  const want = { client_id: CLIENT, redirect_uri: "https://example.invalid/creator-portal/", response_type: "token", scope: "https://www.googleapis.com/auth/drive.file", state: "s1", prompt: "select_account" };
  assert.deepEqual(Object.fromEntries(u.searchParams), want);
  const quiet = at({ hint: "someone@example.com", quiet: true }).searchParams;
  assert.equal(quiet.get("prompt"), "none");
  assert.equal(quiet.get("login_hint"), "someone@example.com");
  assert.equal(at({ hint: "someone@example.com" }).searchParams.get("prompt"), null);
});

test("an answer from Google is told from an address of the page", () => {
  for (const hash of ["", "#/content", "#/post/divoom/900001", "#state=s1"]) assert.equal(g.answerIn(hash), null);
  const ok = g.answerIn(`#state=s1&access_token=example-token&token_type=Bearer&expires_in=3599&scope=${encodeURIComponent(g.SCOPE)}`);
  assert.deepEqual(ok, { state: "s1", token: "example-token", seconds: 3599, allowed: true, error: null });
  assert.equal(g.answerIn("#state=s1&access_token=example-token&scope=email").allowed, false);
  assert.equal(g.answerIn("#error=interaction_required&state=s1").error, "interaction_required");
});

test("the newest copy of the account's own is read, and each failure is told apart", async () => {
  const doc = { schema: g.SCHEMA, made_at: "2026-12-10T12:00:00Z" };
  const asked = [];
  const drive = (answers) => async (url, opts) => {
    asked.push([new URL(url), opts.headers.Authorization]);
    const [status, body] = answers.shift();
    return new Response(body instanceof Uint8Array ? body : JSON.stringify(body), { status });
  };
  const found = { files: [{ id: "example-file", owners: [{ emailAddress: "someone@example.com" }] }] };
  const got = await g.readCopy("example-token", drive([[200, found], [200, new Uint8Array(gzipSync(JSON.stringify(doc)))]]));
  assert.deepEqual(got, { doc, owner: "someone@example.com" });
  assert.match(asked[0][0].searchParams.get("q"), /^name = 'creator-portal\.json\.gz' and 'me' in owners and trashed = false$/);
  assert.equal(asked[1][0].pathname + asked[1][0].search, "/drive/v3/files/example-file?alt=media");
  assert.ok(asked.every(([u, auth]) => u.origin === "https://www.googleapis.com" && auth === "Bearer example-token"));

  const fails = (answers, kind) => assert.rejects(g.readCopy("example-token", drive(answers)), kind);
  await fails([[401, {}]], g.SignInEnded);
  await fails([[200, { files: [] }]], g.NoCopy);
  await fails([[403, { error: { message: "Drive API is off" } }]], /403: Drive API is off/);
  await fails([[200, found], [200, { schema: "something-else/v1" }]], /not one this page reads/);
  await assert.rejects(g.readCopy("example-token", () => Promise.reject(new TypeError("offline"))), /could not be reached/);
  await fails([[200, found], [200, new Uint8Array([0x1f, 0x8b, 1, 2])]], /not one this page reads/);
});

/** A PNG the build wrote: its size, and the colour at a pixel as [r, g, b, a]. */
function picture(file) {
  const b = readFileSync(file);
  assert.equal(b.subarray(0, 8).toString("hex"), "89504e470d0a1a0a", `${file} is a PNG`);
  const chunks = [];
  for (let o = 8; o < b.length; ) {
    const len = b.readUInt32BE(o);
    chunks.push([b.toString("ascii", o + 4, o + 8), b.subarray(o + 8, o + 8 + len)]);
    o += 12 + len;
  }
  const ihdr = chunks.find(([t]) => t === "IHDR")[1];
  const size = ihdr.readUInt32BE(0);
  assert.equal(ihdr.readUInt32BE(4), size, `${file} is square`);
  assert.deepEqual([ihdr[8], ihdr[9]], [8, 6], `${file} is 8-bit RGBA`);
  const raw = inflateSync(Buffer.concat(chunks.filter(([t]) => t === "IDAT").map(([, d]) => d)));
  const row = size * 4 + 1;
  return { size, at: (x, y) => [...raw.subarray(y * row + 1 + x * 4, y * row + 5 + x * 4)] };
}

test("the page installs: a manifest for its own folder, with icons of the sizes it names", () => {
  const m = JSON.parse(text(join(site, "manifest.webmanifest")));
  assert.deepEqual([m.start_url, m.scope, m.display], ["./", "./", "standalone"]);
  assert.equal(m.id, undefined, "an id resolves from the host's root, not this folder; without one it is start_url");
  assert.match(m.theme_color, /^#[0-9a-f]{6}$/);
  assert.match(m.background_color, /^#[0-9a-f]{6}$/);
  for (const i of m.icons) {
    assert.equal(i.type, "image/png", i.src);
    assert.equal(`${picture(join(site, i.src)).size}x${picture(join(site, i.src)).size}`, i.sizes, i.src);
  }
  assert.ok(m.icons.some((i) => i.purpose === "maskable" && i.sizes === "512x512"));
  assert.ok(m.icons.some((i) => i.purpose === "any" && i.sizes === "192x192"));
  assert.equal(picture(join(site, "apple-touch-icon.png")).size, 180);
});

test("the icons are icon.svg: rounded where the phone does not round them, and a maskable one inside its safe zone", () => {
  const any = picture(join(site, "icon-512.png"));
  const apple = picture(join(site, "apple-touch-icon.png"));
  const mask = picture(join(site, "icon-maskable-512.png"));
  const ground = [0x17, 0x17, 0x1c, 255];
  assert.equal(any.at(0, 0)[3], 0, "the plain icon keeps icon.svg's round corners");
  assert.deepEqual(any.at(256, 256), [0xf7, 0xf3, 0xea, 255], "its middle square");
  assert.deepEqual(apple.at(0, 0), ground, "iOS rounds the corners itself, and blackens what is clear");
  assert.deepEqual(mask.at(0, 0), ground);
  // Outside the circle at 40% of the side from the middle, only the ground.
  for (let y = 0; y < 512; y += 4)
    for (let x = 0; x < 512; x += 4)
      if (Math.hypot(x + 0.5 - 256, y + 0.5 - 256) > 0.4 * 512) assert.deepEqual(mask.at(x, y), ground, `${x},${y}`);
  assert.notDeepEqual(mask.at(256, 256), ground, "its middle square is drawn");
});

/** Run the built sw.js against a stand-in browser at an invented address. */
function worker(swFile) {
  const on = {};
  const stores = new Map([["something-else", new Map()], ["creator-portal-shell-old", new Map()]]);
  const store = (name) => {
    if (!stores.has(name)) stores.set(name, new Map());
    const s = stores.get(name);
    return {
      addAll: async (reqs) => reqs.forEach((r) => s.set(r.url, `fetched ${r.url}`)),
      put: async (key, res) => s.set(String(key), res),
    };
  };
  const net = { answer: null, asked: [] };
  // The worker's wait for a slow network passes at once here; a pending answer stands for one that never comes in time.
  const timers = { setTimeout: (fn, _ms, ...args) => setTimeout(fn, 0, ...args), clearTimeout };
  const self = {
    location: { href: "https://example.invalid/creator-portal/sw.js" },
    addEventListener: (type, fn) => (on[type] = fn),
    skipWaiting: async () => {},
    clients: { claim: async () => {} },
  };
  const caches = {
    open: async (name) => store(name),
    keys: async () => [...stores.keys()],
    delete: async (name) => stores.delete(name),
    match: async (key, { cacheName }) => stores.get(cacheName)?.get(key),
  };
  const fetch = async (r) => {
    net.asked.push(r.url);
    if (net.answer instanceof Error) throw net.answer;
    return net.answer;
  };
  const sandbox = { self, caches, fetch, URL, Request, Response, Set, Promise, ...timers };
  runInNewContext(readFileSync(swFile, "utf8"), sandbox, { filename: swFile });
  const shell = [...runInNewContext("SHELL", sandbox)];
  const cache = runInNewContext("CACHE", sandbox);
  const event = (props) => {
    const e = { waits: [], answered: null, waitUntil: (p) => e.waits.push(p), respondWith: (p) => (e.answered = p), ...props };
    return e;
  };
  /** A request through the worker: what it answered, or null when it let the browser go to the network itself. */
  const ask = async (url, init) => {
    const e = event({ request: new Request(url.split("#")[0], init) });
    Object.defineProperty(e.request, "url", { value: url });
    on.fetch(e);
    asked.last = e;
    return e.answered ? e.answered : null;
  };
  const asked = {};
  return { on, stores, shell, cache, net, event, ask, asked };
}

test("sw.js keeps the page's own files and lets everything else go by", async () => {
  const w = worker(join(site, "sw.js"));
  const built = files.map((f) => f.slice(site.length + 1).split("\\").join("/")).filter((f) => f !== "sw.js").sort();
  assert.deepEqual(w.shell, ["./", ...built]);
  assert.doesNotMatch(text(join(site, "sw.js")), /\{\{/);

  const install = w.event({});
  w.on.install(install);
  await Promise.all(install.waits);
  const kept = w.stores.get(w.cache);
  assert.equal(kept.size, w.shell.length);
  assert.ok([...kept.keys()].every((u) => u.startsWith("https://example.invalid/creator-portal/")));

  const activate = w.event({});
  w.on.activate(activate);
  await Promise.all(activate.waits);
  assert.deepEqual([...w.stores.keys()].sort(), [w.cache, "something-else"], "only its own older copies go");

  const here = "https://example.invalid/creator-portal/";
  for (const url of [
    "https://www.googleapis.com/drive/v3/files?q=x",
    "https://www.googleapis.com/drive/v3/files/example-file?alt=media",
    "https://accounts.google.com/o/oauth2/v2/auth?client_id=x",
    `${here}not-a-file-of-the-site.json`,
    `${here}phone.js?v=2`,
    "https://example.invalid/elsewhere/phone.js",
  ])
    assert.equal(await w.ask(url), null, url);
  assert.equal(await w.ask(`${here}phone.js`, { method: "POST" }), null, "a write");
  assert.deepEqual(w.net.asked, [], "what it lets by, it does not fetch either");

  w.net.answer = new Response("fresh", { status: 200 });
  Object.defineProperty(w.net.answer, "type", { value: "basic" });
  const fresh = await w.ask(`${here}#state=s1&access_token=example-token`);
  assert.equal(await fresh.text(), "fresh", "the network first");
  assert.deepEqual(w.net.asked, [`${here}#state=s1&access_token=example-token`]);
  assert.equal(await kept.get(here).text(), "fresh", "kept under the address without Google's answer");

  w.net.answer = new Response("gone", { status: 404 });
  Object.defineProperty(w.net.answer, "type", { value: "basic" });
  assert.equal((await w.ask(`${here}phone.css`)).status, 404);
  assert.equal(kept.get(`${here}phone.css`), `fetched ${here}phone.css`, "a failed answer replaces nothing");

  w.net.answer = new TypeError("offline");
  assert.equal(await w.ask(`${here}phone.css`), `fetched ${here}phone.css`, "with no network, the kept copy");
  kept.delete(`${here}phone.css`);
  await assert.rejects(w.ask(`${here}phone.css`), /offline/, "and with neither, the network's failure");

  const basic = (body) => {
    const r = new Response(body, { status: 200 });
    Object.defineProperty(r, "type", { value: "basic" });
    return r;
  };
  let arrive;
  w.net.answer = new Promise((done) => (arrive = done));
  assert.equal(await w.ask(`${here}phone.js`), `fetched ${here}phone.js`, "a network that does not answer in time: the kept copy");
  arrive(basic("late"));
  await Promise.all(w.asked.last.waits);
  assert.equal(await kept.get(`${here}phone.js`).text(), "late", "and the late answer is kept for next time");

  kept.delete(`${here}phone.js`);
  w.net.answer = new Promise((done) => (arrive = done));
  const waiting = w.ask(`${here}phone.js`);
  setTimeout(() => arrive(basic("slow but only")), 20);
  assert.equal(await (await waiting).text(), "slow but only", "with nothing kept, it waits for the network");
});

test("each build of different files is a new version, so phones fetch it again", () => {
  const version = (dir) => text(join(dir, "sw.js")).match(/const VERSION = "([0-9a-f]{16})";/)?.[1];
  assert.ok(version(site));
  assert.notEqual(version(site), version(join(tmp, "unset")), "another client ID, another index.html");
});

test("the phone's Health pill shows an old copy's reading as old, never as healthy", async () => {
  const health = await import(pathToFileURL(join(site, "core", "health.js")));
  const at = "2026-12-10T12:00:00Z";
  const ok = { ok: true, line: "All jobs healthy", checked_at: at, jobs: [], stops: [] };
  const now = Date.parse(at);
  assert.deepEqual(health.summary(ok, now + 60e3), { tone: "good", words: "Jobs healthy" });
  const old = health.summary(ok, now + health.PHONE_STALE_MS + 60e3);
  assert.equal(old.tone, "neutral");
  assert.equal(old.stale, true);
  assert.match(old.words, /^Health as of /);
  const bad = { ok: false, line: "x overdue", checked_at: at, jobs: ["x overdue"], stops: ["notify (posting scheduler)"] };
  assert.deepEqual(health.summary(bad, now), { tone: "critical", words: "1 job needs attention, 1 stop" });
  const near = { ok: false, line: "All jobs running; 1 warning (Divoom posts)", checked_at: at, jobs: [], stops: [], warnings: ["Divoom posts (portal snapshot)"] };
  assert.deepEqual(health.summary(near, now), { tone: "warning", words: "1 warning" });
  const blind = { ok: false, partial: true, line: "Could not check everything", checked_at: at, jobs: [], stops: [] };
  assert.deepEqual(health.summary(blind, now), { tone: "neutral", words: "Could not check" });
});
