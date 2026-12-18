// The honesty rules and the pure logic every skin relies on.
import test from "node:test";
import assert from "node:assert/strict";
import { core } from "./load.mjs";

// What the modules touch as they load, for a page with no secret and no writes.
globalThis.document = { querySelector: () => null, addEventListener() {} };
globalThis.window = { addEventListener() {} };
globalThis.addEventListener = () => {};

const f = await core("format.js");
const m = await core("model.js");
const r = await core("router.js");
const c = await core("charts.js");

test("an unreported count is a dash, never 0", () => {
  assert.equal(f.count(null), "—");
  assert.equal(f.count(undefined), "—");
  assert.equal(f.count(0), new Intl.NumberFormat().format(0));
  assert.equal(f.short(null), "—");
  assert.equal(f.isNum(0), true);
  assert.equal(f.isNum(Number.NaN), false);
});

test("a reading over three hours old is stale; times are against the pinned clock", () => {
  f.pinNow(Date.parse("2026-12-10T12:00:00Z"));
  assert.equal(f.isStale("2026-12-10T09:30:00Z"), false);
  assert.equal(f.isStale("2026-12-10T08:59:00Z"), true);
  assert.equal(f.isStale(null), true);
  assert.equal(f.ago("2026-12-10T11:48:00Z"), "12 min ago");
  assert.equal(f.ago("2026-12-10T09:00:00Z"), "3 h ago");
  assert.equal(f.ago(null), "never");
  f.pinNow(null);
});

test("a platform read every few hours is stale two hours past its pace, not three hours", () => {
  f.pinNow(Date.parse("2026-12-10T12:00:00Z"));
  f.setPaces([{ platform: "instagram", read_every: 6 }, { platform: "divoom", read_every: 1 }]);
  assert.equal(f.paceOf("instagram"), 6);
  assert.equal(f.paceOf("tiktok"), 1, "a platform the status does not name is hourly");
  assert.equal(f.paceOfAll([{ platform: "divoom" }, { platform: "instagram" }]), 6);
  assert.equal(f.isStale("2026-12-10T05:30:00Z", 6), false);
  assert.equal(f.isStale("2026-12-10T03:59:00Z", 6), true);
  assert.equal(m.paceNote(["divoom", "instagram"]), "Instagram is read every 6 hours: a line joins one reading to the next.");
  assert.equal(m.paceNote(["divoom"]), "");
  f.setPaces([]);
  f.pinNow(null);
});

test("sums stay null when no post reports the count, and carry the oldest reading", () => {
  const posts = [
    { counts: { views: 10, likes: null, shares: null }, as_of: "2026-12-10T10:00:00Z" },
    { counts: { views: 5, likes: 2, shares: null }, as_of: "2026-12-10T09:00:00Z" },
  ];
  assert.equal(m.sum(posts, "views"), 15);
  assert.equal(m.sum(posts, "likes"), 2);
  assert.equal(m.sum(posts, "shares"), null);
  assert.equal(m.sum([], "views"), null);
  assert.equal(m.oldest(posts), "2026-12-10T09:00:00Z");
  assert.deepEqual(m.latest([1, 2, null]), { value: 2, index: 1 });
  assert.equal(m.latest([null, null]), null);
  assert.equal(m.missingHours([1, null, 3, null]), 2);
});

test("the model joins posts, suggestions and art", () => {
  const doc = {
    status: { writes: true, platforms: [{ platform: "divoom", state: "ok" }] },
    content: {
      designs: [
        { slug: "example-lake", title: "Example Lake", series: "s", series_title: "S", planned: [], posts: [{ platform: "divoom", id: "900001", design: "example-lake", variant: "face", published_at: "2026-12-09T10:00:00Z", counts: {} }] },
        { slug: "example-dune", title: "Example Dune", planned: ["2026-12-20"], posts: [] },
      ],
      unjoined: [
        { platform: "divoom", id: "900002", title: "Example Dune", suggested: "example-dune", counts: {} },
        { platform: "divoom", id: "900003", title: "Example Other", counts: {} },
      ],
    },
    art: { designs: { "example-lake": ["art", "face"], "example-dune": ["art"] } },
  };
  doc.content.starts = { divoom: "2026-11-16", youtube: "2027-02-01" };
  const x = m.model(doc);
  f.pinNow(Date.parse("2026-12-10T12:00:00Z"));
  assert.equal(x.startOf("youtube"), "2027-02-01");
  assert.equal(x.upcoming("youtube"), "2027-02-01", "nothing posted yet, and its start is ahead");
  assert.equal(x.upcoming("divoom"), null, "it has posts");
  assert.equal(x.upcoming("tiktok"), null, "no start in the plan");
  f.pinNow(null);
  assert.equal(x.writes, true);
  assert.equal(x.posts.length, 3);
  assert.equal(x.post("divoom", "900001").designTitle, "Example Lake");
  assert.deepEqual(x.suggested.map((p) => p.id), ["900002"]);
  assert.deepEqual(x.postArt(x.post("divoom", "900001")), { slug: "example-lake", variant: "face", suggested: false });
  assert.deepEqual(x.postArt(x.post("divoom", "900002")), { slug: "example-dune", variant: "art", suggested: true });
  assert.equal(x.postArt(x.post("divoom", "900003")), null);
  assert.equal(x.stateOf("youtube").state, "never");
  assert.deepEqual(x.live.map((d) => d.slug), ["example-lake"]);
  assert.deepEqual(x.active, ["divoom"]);
});

test("every address parses back to itself, and nonsense lands on Content", () => {
  for (const route of [
    { view: "content" },
    { view: "design", slug: "example-lake" },
    { view: "post", platform: "divoom", id: "900001" },
    { view: "calendar", date: "2026-12-21" },
    { view: "calendar", date: null },
    { view: "reception", days: 7 },
    { view: "reception", days: 30 },
    { view: "post", platform: "divoom", id: "900001", comment: "960001" },
    { view: "playlists" },
    { view: "people" },
    { view: "divoom" },
    { view: "divoom", conversations: true },
    { view: "inbox" },
  ]) {
    assert.deepEqual(r.parse(r.href(route)), route);
  }
  assert.deepEqual(r.parse("#/reception/12"), { view: "reception", days: 30 });
  assert.deepEqual(r.parse("#/calendar/not-a-day"), { view: "calendar", date: null });
  assert.deepEqual(r.parse("#/nope"), { view: "content" });
  assert.deepEqual(r.parse("#/post/divoom"), { view: "content" });
  assert.equal(r.parse(r.href({ view: "design", slug: "a/b c" })).slug, "a/b c");
  assert.equal(r.tabOf({ view: "post" }), "content");
  const people = { view: "people" };
  assert.equal(r.under(people), people);
  assert.equal(r.under({ view: "post", platform: "divoom", id: "900001" }), people, "a post goes back to what opened it");
  assert.equal(r.under({ view: "design", slug: "example-lake" }), people);
});

test("a line breaks at a missing hour and nothing is drawn across it", () => {
  const x = (i) => i * 10;
  const y = (v) => v;
  const { d, lone } = c.pathFor([1, 2, null, 4, null, 6, 7], x, y);
  assert.equal((d.match(/M/g) || []).length, 3, "three runs");
  assert.deepEqual(lone, [3], "a run of one is drawn as a point");
  assert.deepEqual(c.gaps(5, [{ values: [1, null, null, 4, null] }, { values: [1, null, 3, 4, null] }]), [[1, 2], [4, 5]]);
  assert.equal(c.niceMax(0), 1);
  assert.equal(c.niceMax(87), 100);
  assert.equal(c.niceMax(1234), 2000);
  // Every tick lands on a round number: 25 splits into fives, 10 into twos.
  for (const [max, n] of [[25, 5], [10, 5], [20, 4], [2000, 4], [50, 5], [1, 5]]) assert.equal(c.axisSteps(max), n, `axisSteps(${max})`);
  assert.equal(c.axisSteps(25, true), 1);
  assert.equal(c.axisSteps(50, true), 2);
});

test("the history note says where stored hours begin, or that there are none", () => {
  const line = (values) => ({ key: "divoom", values });
  assert.equal(m.historyNote({ platform_totals: { views: [line([null, null])] }, followers: [] }), "No history stored yet.");
  assert.match(m.historyNote({ since: "2026-12-03T17:00:00Z", platform_totals: { views: [line([1, 2])] }, followers: [] }), /^From /);
  assert.match(m.historyNote({ since: "2026-12-03T17:00:00Z", history_starts: "2026-12-09T23:00:00Z", platform_totals: {}, followers: [line([16])] }), /^History starts .*nothing is stored before it\.$/);
});

test("a headline total is each post's newest reading, with the oldest of their times", () => {
  const posts = [
    { counts: { views: 10 }, as_of: "2026-12-10T10:00:00Z" },
    { counts: { views: 5 }, as_of: "2026-12-10T09:00:00Z" },
    { counts: { views: null }, as_of: "2026-12-09T09:00:00Z" },
  ];
  assert.deepEqual(m.newestTotal(posts, "views"), { total: 15, at: "2026-12-10T09:00:00Z" });
  assert.deepEqual(m.newestTotal(posts, "likes"), { total: null, at: null });
});

test("an hour that read only some posts is said to be that, not a missing snapshot", () => {
  const hours = ["2026-12-10T09:00:00Z", "2026-12-10T10:00:00Z", "2026-12-10T11:00:00Z"];
  const rec = { partial: { divoom: [hours[1]] } };
  const line = { values: [1000, null, null], partial: m.partialHours(rec, "divoom") };
  assert.deepEqual(hours.map((_, i) => c.said(line, hours, i)), [f.fmt.format(1000), "some posts not read", "no snapshot"]);
  assert.equal(c.said({ values: [null] }, hours, 0), "no snapshot");
  assert.match(m.partialNote(rec), /Divoom, 1 hour\./);
  assert.equal(m.partialNote({}), null);
});

test("a series read every few hours joins its readings, and a longer wait is a gap", () => {
  const values = [1, null, null, 4, null, null, null, null, 9];
  assert.deepEqual(c.covered(values, 3), [true, true, true, true, false, false, false, false, true]);
  const x = (i) => i;
  const y = (v) => v;
  const joined = c.pathFor(values, x, y, 3);
  assert.equal(joined.d, "M0.0,1.0L3.0,4.0M8.0,9.0");
  assert.deepEqual(joined.lone, [8]);
  assert.deepEqual(c.pathFor(values, x, y).lone, [0, 3, 8], "hourly, every reading stands alone");
  assert.deepEqual(c.gaps(9, [{ values, every: 3 }]), [[4, 8]]);
  const hours = values.map((_, i) => `2026-12-10T${String(i).padStart(2, "0")}:00:00Z`);
  const sr = { values, every: 3 };
  assert.equal(c.said(sr, hours, 1), "between readings, every 3 hours");
  assert.equal(c.said(sr, hours, 5), "no snapshot");
});

test("a calendar's slot is on its planned day, or the day its post went out there", () => {
  const post = { platform: "divoom", id: "900001", published_at: "2026-12-12T02:30:00Z" };
  const doc = {
    timezone: "America/New_York",
    entries: [
      { date: "2026-12-01", design: "example-lake", slots: [{ planned_local: "2026-12-20T08:00", day: "2026-12-20" }, { planned_local: "posted before 2026-12-12", day: "2026-12-11", post }, { planned_local: "posted before 2026-12-21" }] },
      { date: "2026-12-11", design: null, unplanned: true, slots: [{ day: "2026-12-11", post }] },
    ],
  };
  assert.deepEqual(
    m.calendarSlots(doc).map((x) => [x.day, x.time]),
    [["2026-12-20", "08:00"], ["2026-12-11", "21:30"], [null, null], ["2026-12-11", "21:30"]],
  );
  assert.deepEqual(m.calendarSlots(null), []);
  assert.deepEqual(doc.entries.map(m.entryRoute), [{ view: "design", slug: "example-lake" }, { view: "post", platform: "divoom", id: "900001" }]);
  assert.deepEqual(doc.entries.map(m.entryKey), ["example-lake", "divoom:900001"]);
});

test("a page plays forwards, or forwards and back without repeating its ends", async () => {
  const p = await core("player.js");
  assert.deepEqual(p.sequence(4, false), [0, 1, 2, 3]);
  assert.deepEqual(p.sequence(4, true), [0, 1, 2, 3, 2, 1]);
  assert.deepEqual(p.sequence(2, true), [0, 1]);
  assert.deepEqual(p.sequence(0, true), []);
});

test("opening a post runs its tool only when that cannot raise a sign-in unasked", async () => {
  const { readsByItself } = await core("thread.js");
  const post = (comments) => ({ counts: { comments } });
  assert.equal(readsByItself("ok", post(3)), true);
  assert.equal(readsByItself("stale", post(null)), true, "an unreported count may be comments");
  assert.equal(readsByItself("ok", post(0)), false, "nothing to read");
  assert.equal(readsByItself("ok", post(0), "960001"), true, "unless the address names one");
  for (const state of ["held", "signin", "blocked", "profile", "account", "never", "failed"]) assert.equal(readsByItself(state, post(3), "960001"), false, state);
});

test("a person whose following is not known is in neither list", async () => {
  const { FILTERS } = await core("people.js");
  const who = (p) => FILTERS.filter((f) => f.on(p)).map((f) => f.id);
  assert.deepEqual(who({ comments: null, follows_you: null, you_follow: null }), ["all"]);
  assert.deepEqual(who({ comments: 0, follows_you: true, you_follow: null }), ["all", "followers"]);
  assert.deepEqual(who({ comments: 2, follows_you: true, you_follow: false }), ["all", "commenters", "followers", "unreturned"]);
  assert.deepEqual(who({ comments: 0, follows_you: false, you_follow: true }), ["all", "oneway"]);
});

test("with join, readings across a gap are joined by a dashed path, and the gap stays without a value", () => {
  const x = (i) => i;
  const y = (v) => v;
  const { d, dashed, ends, lone } = c.pathFor([1, 2, null, null, 5, 6], x, y, 1, { join: true });
  assert.equal(dashed, "M1.0,2.0L4.0,5.0", "the join crosses the gap");
  assert.equal(d, "M0.0,1.0L1.0,2.0M4.0,5.0L5.0,6.0", "the solid line still breaks there");
  assert.deepEqual(ends, [1, 4], "the readings on either side are marked");
  assert.deepEqual(lone, []);
  assert.deepEqual(c.pathFor([3], x, y, 1, { join: true }).lone, [0], "a single reading is still a point");
  const hours = ["2026-12-10T00:00:00Z", "2026-12-10T01:00:00Z", "2026-12-10T02:00:00Z"];
  assert.equal(c.said({ values: [1, null, 3] }, hours, 1), "no snapshot", "the hover layer and table give no number for a joined hour");
});

test("a stack draws each reading, joins across gaps, holds a last reading, and nothing before the first", () => {
  const { drawn, kind, last } = c.stackValues([null, 10, null, null, 40, null, null], 1);
  assert.deepEqual(drawn, [null, 10, 20, 30, 40, 40, 40]);
  assert.deepEqual(kind, [null, "read", "joined", "joined", "read", "between", "held"]);
  assert.equal(last, 4);
  assert.deepEqual(c.stackValues([10, null, null, 40], 3).kind, ["read", "between", "between", "read"], "within its pace, a straight line between readings");
  assert.deepEqual(c.stackValues([null, null], 1).drawn, [null, null]);
});

test("a stack's total sums what each platform draws and says when it is not all readings", () => {
  const a = c.stackValues([100, 100, 100], 1);
  const b = c.stackValues([null, 5, null], 1);
  assert.deepEqual(c.stackTotal([a, b], 3), [
    { value: 100, estimated: false },
    { value: 105, estimated: false },
    { value: 105, estimated: true },
  ]);
  assert.deepEqual(c.stackTotal([c.stackValues([null], 1)], 1), [{ value: null, estimated: false }], "nothing read is no total, not 0");
});

test("the steadiest series is stacked lowest", () => {
  const steady = { key: "divoom", values: [1000, 1001, 1002, 1003] };
  const growing = { key: "tiktok", values: [1, 5, 20, 80] };
  const once = { key: "youtube", values: [null, 3, null, null] };
  assert.deepEqual(c.stackOrder([growing, once, steady]).map((sr) => sr.key), ["divoom", "tiktok", "youtube"]);
});

test("a stack never puts two platforms whose colours clash side by side, when some order avoids it", () => {
  const sr = (key, values) => ({ key, values });
  // Steadiest first would be instagram, threads, facebook, divoom: instagram and threads clash.
  const order = c.stackOrder([sr("divoom", [1, 9]), sr("instagram", [100, 100]), sr("facebook", [100, 103]), sr("threads", [100, 101])]).map((x) => x.key);
  assert.deepEqual(order, ["instagram", "facebook", "threads", "divoom"], "the closest order to steadiest-first with no clash");
  // With no clash-free order (each pair here clashes but divoom), steadiest first.
  assert.deepEqual(c.stackOrder([sr("instagram", [5, 5]), sr("threads", [5, 6]), sr("youtube", [5, 9])]).map((x) => x.key), ["instagram", "threads", "youtube"]);
  // The fixed platform order is clash-free, so all six can always stack.
  const all = ["divoom", "instagram", "facebook", "threads", "tiktok", "youtube"];
  for (let i = 1; i < all.length; i++) assert.ok(!c.CLASH.has(`${all[i - 1]}|${all[i]}`));
});

test("reception's counts are followers then each post count, a series per platform that has a reading", () => {
  const rec = {
    hours: ["2026-12-10T00:00:00Z", "2026-12-10T01:00:00Z"],
    followers: [{ key: "tiktok", values: [5, 6] }, { key: "divoom", values: [100, null] }, { key: "youtube", values: [null, null] }],
    platform_totals: { views: [{ key: "divoom", values: [10, 12] }] },
    partial: { divoom: ["2026-12-10T01:00:00Z"] },
  };
  const ms = m.receptionMetrics(rec);
  assert.deepEqual(ms.map((x) => x.key), ["followers", ...f.METRICS]);
  assert.deepEqual(ms[0].series.map((sr) => sr.key), ["divoom", "tiktok"], "fixed platform order; one with no reading is left out");
  assert.equal(ms[0].series[0].color, "var(--divoom)");
  assert.ok(ms[1].series[0].partial.has("2026-12-10T01:00:00Z"));
  assert.deepEqual(ms[2].series, [], "no platform reports likes");
});

test("a stacked hour that read only some posts says so, and gives no number", () => {
  const hours = ["2026-12-10T00:00:00Z", "2026-12-10T01:00:00Z", "2026-12-10T02:00:00Z"];
  const sr = { key: "divoom", label: "Divoom", values: [10, null, 30], partial: new Set([hours[1]]) };
  const layer = { sr, ...c.stackValues(sr.values) };
  assert.deepEqual(hours.map((_, i) => c.layerSaid(layer, hours, i)), [f.fmt.format(10), "some posts not read", f.fmt.format(30)]);
  const total = c.stackTotal([c.stackValues(sr.values)], 3)[1];
  assert.equal(total.estimated, true, "the total there is not a reading");
});

test("an all-platform total adds each line's newest reading, at the oldest of their hours, and is null with none", () => {
  const hours = ["2026-12-10T00:00:00Z", "2026-12-10T01:00:00Z", "2026-12-10T02:00:00Z"];
  const ls = [{ key: "divoom", values: [10, 12, 15] }, { key: "instagram", values: [5, 6, null] }, { key: "tiktok", values: [null, null, null] }];
  assert.deepEqual(m.latestTotal(ls, hours), { total: 21, at: hours[1] });
  assert.deepEqual(m.latestTotal([{ values: [null] }], hours), { total: null, at: null }, "nothing read is no total, not 0");
  assert.deepEqual(m.sumLine(ls), [15, 18, null], "a sum only where every platform with a reading has one");
  assert.equal(m.sumLine([{ values: [null] }]), null);
});

test("which platforms a total covers is said once, in the fixed order", () => {
  const ls = [{ key: "tiktok", values: [1] }, { key: "divoom", values: [null, 2] }, { key: "youtube", values: [null] }];
  assert.deepEqual(m.platformsWithData(ls), ["divoom", "tiktok"]);
  assert.equal(m.platformsNamed(["tiktok", "divoom"]), "Divoom, TikTok", "in the fixed order, whatever order they come in");
  assert.equal(m.platformsNamed(f.PLATFORMS), "every platform");
  assert.equal(m.platformsNamed([]), "no platform");
});

test("the website's pages, sources and countries read as words", async () => {
  const w = await core("website.js");
  assert.equal(w.pageName({ key: "/d/example-lake/", design: "example-lake" }, { "example-lake": "Example Lake" }), "Example Lake");
  assert.equal(w.pageName({ key: "/d/example-hill/", design: "example-hill" }), "example-hill");
  assert.equal(w.pageName({ key: "/" }), "Home");
  assert.equal(w.pageName({ key: "/about/" }), "/about/");
  assert.equal(w.sourceName("instagram"), "Instagram");
  assert.equal(w.sourceName("direct"), "Direct or not said");
  assert.equal(w.sourceName("site"), "Within the site");
  assert.equal(w.countryName(""), "Not said");
  assert.equal(w.countryName("NL"), new Intl.DisplayNames(undefined, { type: "region" }).of("NL"));
});

test("end labels that would touch are spread apart, in their lines' order, within the plot", () => {
  const at = (ys) => ys.map((y, i) => ({ id: i, at: y }));
  const ys = (out) => out.map((t) => t.y);
  // Three lines ending close together, at 190, 196 and 200 px.
  const out = c.spread(at([200, 196, 190]), 26, 20, 220);
  assert.deepEqual(out.map((t) => t.id), [2, 1, 0], "top to bottom, as the lines are");
  for (let i = 1; i < out.length; i++) assert.ok(out[i].y - out[i - 1].y >= 26, `${ys(out)}`);
  assert.ok(out.at(-1).y <= 220, `${ys(out)}`);
  assert.deepEqual(ys(c.spread(at([40, 120]), 26, 20, 220)), [40, 120], "labels apart stay where their lines end");
  assert.deepEqual(ys(c.spread(at([10]), 26, 20, 220)), [20], "kept inside the plot");
});

test("the Health card says when the last good copy off the Mac was made, or that there is none", async () => {
  const { backupWords } = await core("health.js");
  assert.match(backupWords(undefined), /on this Mac only/);
  assert.equal(backupWords({ problem: "no network" }), "No copy off this Mac yet.");
  const b = { last_ok: "2001-01-01T00:12:00Z", file: "portal-2001-01-01.db.gz", bytes: 2048 };
  assert.match(backupWords(b), /^Last good copy on your Drive: .*\(portal-2001-01-01\.db\.gz, 2 KB\)\.$/);
  assert.match(backupWords({ ...b, problem: "no network" }), /The newest upload failed/);
});

test("conversations use dated replies at any depth, never a post or read time", async () => {
  const { pieces } = await core("conversations.js");
  const posts = ["900001", "900002", "900003"].map((id) => ({ platform: "divoom", id, counts: { comments: 3 } }));
  const early = { created_at: "2026-12-01T11:00:00Z" };
  const late = { created_at: "2026-12-01T08:00:00-05:00", yours: true, replies_cut: true };
  const root = { replies: [{ replies: [late] }] };
  const threads = {
    900001: { read_at: "2026-12-10T12:00:00Z", comments: [{ created_at: "unknown" }] },
    900002: { comments: [early] },
    900003: { comments: [early, root] },
  };
  const rows = pieces(posts, threads);
  assert.deepEqual(rows.map((r) => r.post.id), ["900003", "900002", "900001"]);
  assert.deepEqual(rows[0].comments, [root, early]);
  assert.deepEqual(threads[900003].comments, [early, root], "keep the copy's order intact");
  assert.equal(rows[0].latest, late);
  assert.equal(rows[0].size, 4);
  assert.equal(rows[0].partial, true);
  assert.equal(rows[0].mismatch, true);
  assert.equal(rows[2].latest, null);
});

test("flat comments stay separate and saved and reported counts stay independent", async () => {
  const { pieces } = await core("conversations.js");
  const post = (id, comments) => ({ platform: "divoom", id, counts: { comments } });
  const posts = [post("900001", null), post("900002", 0), post("900003", 4), post("900004", 0),
    post("900005", null), post("900006", 3), { ...post("900001", 5), platform: "youtube" }];
  const comments = [{ author: "Commenter A" }, { yours: true, text: "Thank you!" }];
  const rows = pieces(posts, {
    900001: { comments }, 900002: { comments: [comments[0]] }, 900006: { comments: [], more: true },
    900009: { comments },
  });
  assert.deepEqual(rows.map((r) => r.post.id), ["900001", "900002", "900003", "900006"]);
  assert.deepEqual(rows[0].comments, comments);
  assert.equal(rows[0].reported, null);
  assert.equal(rows[0].mismatch, false);
  assert.equal(rows[1].mismatch, true);
  assert.equal(rows[2].saved, false);
  assert.equal(rows[3].partial, true);
  assert.deepEqual(pieces(posts, null).map((r) => r.post.id), ["900003", "900006"]);
});
