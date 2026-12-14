// Panel: the portal as the Pixoo 64 shows the work. Every design sits in a
// device bezel; numbers are LED read-outs, each with the time it was read;
// other people's words are only ever text.

import { websiteSection } from "../../core/website.js";
import { affiliateSection } from "../../core/affiliate.js";
import { healthPill } from "../../core/health.js";
import { h, append, reducedMotion } from "../../core/dom.js";
import { api, forget, artUrl, PHONE } from "../../core/api.js";
import { PLATFORMS, METRICS, SLOT_STATES, pname, pcolor, fmt, compact, count, isNum, isStale, DASH, ago, when, hourLabel, cap, plural, now, paceOf, paceOfAll } from "../../core/format.js";
import { sum, sums, oldest, newestTotal, latest, lineFor, followersFor, localDate, postKey, historyNote, partialHours, partialNote, paceNote, calendarSlots, entryRoute, receptionMetrics } from "../../core/model.js";
import { href, go, under, VIEWS, RANGES } from "../../core/router.js";
import { chartCard, hbars, columns, sparkline, dataTable, showTip, hideTip, platformCard } from "../../core/charts.js";
import { artImg } from "../../core/art.js";
import { skinSwitch, showCurrent, themeSwitch, refreshButton, stateBadge, readAt, readOldest, platformTag, linkForm, linkAllButton, replyComposer, historyCharts, waitingCounts, READ_ONLY, WRITES } from "../../core/ui.js";
import { led, logo } from "./led.js";
import { playlistsView } from "../../core/playlists.js";
import { peopleView } from "../../core/people.js";
import { divoomView } from "../../core/divoom.js";
import { threadSection, threadLink } from "../../core/thread.js";

// The browser's append prints a null child as the word "null"; these skip it.
const add = (el, ...kids) => append(el, kids);
const fill = (el, ...kids) => {
  el.replaceChildren();
  return append(el, kids);
};


// A calendar slot's state, in words and a tone.
const SLOT = SLOT_STATES;
/** A slot's state in words, and whether the plan had it. */
const stateWords = (x) => `${(SLOT[x.state] || [x.state])[0]}${x.e.unplanned ? ", not on the plan" : ""}`;
const JOINED = { hand: "a link you made", ledger: "the publish ledger", calendar: "the calendar", suggestion: "a suggestion you confirmed" };
const SERIES = "var(--series)";
const DAY_MS = 864e5;

let M = null;
let CTX = null;
let plan = null; // a broad calendar window: start dates, coming up, channel rows
let planReq = null;
let starts = {}; // platform -> the plan's start, for platforms with no posts yet and a start ahead
let seq = 0; // render generation: async work draws only if it is still current
let stageTimer = null;
let stageIndex = 0;
let stagePlaying = !reducedMotion();
let recMetric = "views";
let showAllUnjoined = false;
let inboxDoc = null;
let lastKey = null;

// ---- small pieces ---------------------------------------------------------------

const ymd = (d) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
const dateOf = (s) => new Date(`${s}T12:00:00`);
const addDays = (s, n) => ymd(new Date(dateOf(s).getTime() + n * DAY_MS));
const mondayOf = (s) => addDays(s, -((dateOf(s).getDay() + 6) % 7));
const dayLabel = (s, o = { month: "short", day: "numeric" }) => dateOf(s).toLocaleDateString(undefined, o);
const today = () => localDate(new Date(now()).toISOString(), plan?.timezone);
const time12 = (local) => {
  const [hh, mm] = local.slice(11, 16).split(":").map(Number);
  return `${((hh + 11) % 12) + 1}:${String(mm).padStart(2, "0")} ${hh < 12 ? "AM" : "PM"}`;
};
/** A slot's local time, when it has one: library slots can read "posted before …". */
const isLocal = (t) => /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}/.test(t || "");
const ledText = (v) => (!isNum(v) ? DASH : Math.abs(v) >= 100000 ? compact.format(v).toUpperCase() : fmt.format(v));

/** A short reading time for tight spots: "read 8 h ago", the full time on hover, marked when stale. */
function readShort(iso, every = 1) {
  return h("time", { class: ["cp-read", isStale(iso, every) ? "cp-stale" : ""], datetime: iso || undefined, title: iso ? `Read ${when(iso, { dateStyle: "medium", timeStyle: "short" })}` : undefined }, iso ? `read ${ago(iso)}` : "never read");
}

function platDot(p, hollow = false) {
  const d = h("span", { class: ["pn-pdot", hollow ? "hollow" : ""], "aria-hidden": "true" });
  d.style.setProperty("--c", pcolor(p));
  return d;
}

function toneDot(tone) {
  return h("span", { class: `pn-led-dot ${tone}`, "aria-hidden": "true" });
}

/** A design on the device: a bezel, a 64x64 screen, pixels kept square. */
function bezel({ slug, variant = "art", size = "m", grid = false, suggested = false, alt = "", offLabel = "Not drawn yet", offNode = null, eager = false }) {
  const has = !!slug && M.artOf(slug).length > 0;
  const screen = h("div", { class: ["pn-screen", grid && has ? "grid" : ""] });
  if (has) add(screen, artImg(M, slug, { variant, alt, cls: "pn-screen-art", eager, label: offLabel }));
  else add(screen, h("span", { class: ["pn-screen-off", offNode ? "with-node" : ""] }, offNode || offLabel));
  const b = h("div", { class: ["pn-bezel", `pn-bezel-${size}`, suggested ? "suggested" : "", has ? "" : "is-off"] }, screen);
  if (suggested && has) add(b, h("span", { class: "pn-tag-suggested" }, "Suggested"));
  return b;
}

/** An LED read-out: the figure, the word under it; the exact number for screen readers. */
function readOut(label, value, { dot = 5 } = {}) {
  return h(
    "div",
    { class: "pn-readout" },
    led(ledText(value), { dot, label: isNum(value) ? `${fmt.format(value)} ${label}` : `${label}: not reported` }),
    h("span", { class: "pn-readout-label" }, label),
  );
}

/** Every count of a post, a dash (explained) where the platform does not report it. */
function tiles(p) {
  return h(
    "dl",
    { class: "pn-tiles" },
    METRICS.map((mt) => {
      const v = p.counts?.[mt];
      return h("div", { class: ["pn-tile", isNum(v) ? "" : "unreported"], title: isNum(v) ? undefined : `${pname(p.platform)} does not report ${mt}` }, h("dt", {}, cap(mt)), h("dd", {}, count(v)));
    }),
  );
}

/** Hourly values of posts summed; an hour is a gap unless every post with data has it. */
function sparkSum(doc, posts, metric = "views") {
  if (!doc) return null;
  const rows = posts.map((p) => doc.posts[postKey(p)]?.[metric]).filter((v) => v && v.some(isNum));
  if (!rows.length) return null;
  return doc.hours.map((_, i) => (rows.every((r) => isNum(r[i])) ? rows.reduce((a, r) => a + r[i], 0) : null));
}

function sparkSlot(posts, color = SERIES) {
  const el = h("span", { class: "pn-spark", title: "Views at each stored hour over 7 days; dashed across hours with no snapshot" });
  el._fill = (doc) => {
    el._fill = null;
    const vals = sparkSum(doc, posts);
    if (vals) add(el, sparkline(vals, { color, width: 96, height: 22, wash: true, every: paceOfAll(posts) }));
    else el.remove();
  };
  return el;
}

function fillSparks(root, gen) {
  const slots = [...root.querySelectorAll(".pn-spark")];
  if (!slots.length) return;
  api
    .sparks(7)
    .then((doc) => {
      if (gen !== seq) return;
      for (const el of slots) el._fill?.(doc);
    })
    .catch(() => slots.forEach((el) => el.remove()));
}

/** "the other 5 start posting <day>", grouped by start date. */
function restLabel(rest) {
  const by = new Map();
  for (const p of rest) {
    const k = starts[p] || "";
    if (!by.has(k)) by.set(k, []);
    by.get(k).push(p);
  }
  return [...by.entries()]
    .map(([k, ps]) => {
      const who = ps.length === rest.length ? `the other ${ps.length}` : ps.map(pname).join(", ");
      return k ? `${who} start posting ${dayLabel(k, { month: "short", day: "numeric", year: "numeric" })}` : `${who}: nothing planned yet`;
    })
    .join("; ");
}

function startLabel(pl) {
  return starts[pl] ? `posts start ${dayLabel(starts[pl], { month: "short", day: "numeric", year: "numeric" })}` : "nothing planned yet";
}

function loadPlan() {
  if (!planReq) {
    const t = new Date(now());
    const from = ymd(new Date(t.getTime() - 45 * DAY_MS));
    const to = ymd(new Date(t.getTime() + 150 * DAY_MS));
    planReq = api
      .calendar(from, to)
      .then((doc) => {
        plan = doc;
        return doc;
      })
      .catch(() => {
        planReq = null;
        return null;
      });
  }
  return planReq;
}

const slotsOf = (slug) => (plan?.entries || []).filter((e) => e.design === slug).flatMap((e) => e.slots);

function empty(text) {
  return h("p", { class: "pn-empty" }, text);
}

function viewHead(title, sub, controls) {
  return h("header", { class: "pn-view-head" }, h("div", {}, h("h1", {}, title), sub ? h("p", { class: "cp-muted" }, sub) : null), controls ? h("div", { class: "pn-controls" }, controls) : null);
}

function seg(label, options, value, on) {
  return h(
    "div",
    { class: "pn-seg", role: "group", "aria-label": label },
    options.map(([v, text]) => h("button", { type: "button", "aria-pressed": String(v === value), onclick: () => on(v) }, text)),
  );
}

// ---- channels strip ---------------------------------------------------------------

function drawChannels(box) {
  fill(box, 
    ...M.platforms.map((p) => {
      const hasPosts = M.posts.some((x) => x.platform === p.platform);
      let sub;
      if (!hasPosts && starts[p.platform]) sub = startLabel(p.platform);
      else if (["ok", "stale", "skipped"].includes(p.state)) sub = readAt(p.last_ok, { every: p.read_every || 1 });
      else if (p.state === "held") sub = hasPosts ? "runs once at the screen" : startLabel(p.platform);
      else sub = p.last_ok ? readAt(p.last_ok, { prefix: "last ", every: p.read_every || 1 }) : "no reading yet";
      return h("div", { class: "pn-channel", title: p.detail || undefined }, platDot(p.platform), h("span", { class: "pn-ch-name" }, pname(p.platform)), h("span", { class: "pn-ch-state" }, stateBadge(p.state)), h("span", { class: "pn-ch-sub" }, sub));
    }),
  );
}

// ---- content ----------------------------------------------------------------------

function stage(root) {
  const items = M.live
    .filter((d) => M.artOf(d.slug).length)
    .map((d) => ({ d, p: d.posts.find((x) => x.variant === "art") || d.posts[0] }));
  if (!items.length) return;
  stageIndex = Math.min(stageIndex, items.length - 1);

  const glowBox = h("div", { class: "pn-stage-glow", "aria-hidden": "true" });
  const device = h("div", { class: "pn-stage-device" });
  const info = h("div", { class: "pn-stage-info", "aria-live": "polite" });
  const playBtn = h("button", { type: "button", class: "pn-icon-btn" });
  const strip = h("div", { class: "pn-playlist", role: "list", "aria-label": "In rotation" });
  const thumbs = items.map((it, k) => {
    const b = h("button", { type: "button", class: "pn-thumb", role: "listitem", "aria-label": `Show ${it.d.title}`, title: it.d.title, onclick: () => { show(k); setPlaying(false); } }, bezel({ slug: it.d.slug, size: "xs" }));
    add(strip, b);
    return b;
  });

  function draw() {
    const { d, p } = items[stageIndex];
    if (!reducedMotion()) fill(glowBox, h("img", { src: artUrl(d.slug, M.artOf(d.slug).includes("art") ? "art" : M.artOf(d.slug)[0]), alt: "" }));
    fill(device, bezel({ slug: d.slug, size: "xl", grid: true, alt: `${d.title}, animated`, eager: true }));
    const t = sums(d.posts);
    const unreported = METRICS.filter((mt) => !isNum(t[mt]));
    const others = d.posts.filter((x) => x !== p);
    fill(info, 
      h("p", { class: "pn-kicker" }, h("span", { class: "pn-on-air" }, toneDot("good"), "Now showing"), ` · ${stageIndex + 1} of ${items.length}`),
      h("h1", { class: "pn-stage-title" }, d.title),
      h("p", { class: "pn-stage-meta" }, platDot(p.platform), ` ${pname(p.platform)} · ${d.series_title || "No series"} · published ${when(p.published_at)}`),
      h("div", { class: "pn-readouts" }, readOut("views", t.views, { dot: 7 }), readOut("likes", t.likes, { dot: 7 }), readOut("comments", t.comments, { dot: 7 }), sparkSlot(d.posts)),
      h(
        "p",
        { class: "pn-stage-read" },
        d.posts.length > 1 ? `Every post of it together (${d.posts.length}), ` : "",
        readOldest(d.posts),
        unreported.length ? h("span", { class: "cp-muted" }, ` · ${unreported.join(" and ")} not reported`) : null,
      ),
      others.length
        ? h("p", { class: "pn-stage-face cp-muted" }, others.map((x) => `${pname(x.platform)} ${x.variant === "face" ? "clock face" : x.variant || "post"}: ${count(x.counts.views)} views, ${count(x.counts.likes)} likes`).join(" · "))
        : null,
      h(
        "div",
        { class: "pn-stage-actions" },
        h("button", { type: "button", class: "pn-icon-btn", "aria-label": "Previous design", onclick: () => { show(stageIndex - 1); setPlaying(false); } }, "◀"),
        playBtn,
        h("button", { type: "button", class: "pn-icon-btn", "aria-label": "Next design", onclick: () => { show(stageIndex + 1); setPlaying(false); } }, "▶"),
        h("a", { class: "pn-btn primary", href: href({ view: "design", slug: d.slug }) }, "Open design"),
      ),
    );
    fillSparks(info, seq);
    thumbs.forEach((b, k) => b.setAttribute("aria-current", String(k === stageIndex)));
  }
  function show(k) {
    stageIndex = (k + items.length) % items.length;
    draw();
  }
  function setPlaying(on) {
    stagePlaying = on && !reducedMotion();
    playBtn.textContent = stagePlaying ? "❚❚" : "▶︎";
    playBtn.setAttribute("aria-label", stagePlaying ? "Pause the rotation" : "Play the rotation");
    clearInterval(stageTimer);
    if (stagePlaying) stageTimer = setInterval(() => show(stageIndex + 1), 8000);
  }
  playBtn.addEventListener("click", () => setPlaying(!stagePlaying));

  const el = h(
    "section",
    { class: "pn-stage", "aria-label": "Now showing" },
    h("div", { class: "pn-stage-left" }, glowBox, device, h("div", { class: "pn-stand", "aria-hidden": "true" })),
    h("div", { class: "pn-stage-right" }, info, h("p", { class: "pn-playlist-label" }, "In rotation: designs with posts, newest first"), strip),
  );
  // Hovering or focusing the stage holds the rotation on the design you are reading.
  el.addEventListener("pointerenter", () => clearInterval(stageTimer));
  el.addEventListener("focusin", () => clearInterval(stageTimer));
  el.addEventListener("pointerleave", () => setPlaying(stagePlaying));
  add(root, el);
  draw();
  setPlaying(stagePlaying);
}

function shelf(root, { id, title, sub, cards, note, tools }) {
  const row = h("div", { class: "pn-shelf-row", role: "list" }, cards);
  const scroll = (dir) => row.scrollBy({ left: dir * row.clientWidth * 0.8, behavior: reducedMotion() ? "auto" : "smooth" });
  const sec = h(
    "section",
    { class: "pn-shelf", "aria-labelledby": id },
    h(
      "header",
      { class: "pn-shelf-head" },
      h("div", {}, h("h2", { id }, title), sub ? h("p", { class: "pn-shelf-sub" }, sub) : null),
      h(
        "div",
        { class: "pn-shelf-nav" },
        tools || null,
        h("button", { type: "button", class: "pn-icon-btn", "aria-label": `Scroll ${title} back`, onclick: () => scroll(-1) }, "◀"),
        h("button", { type: "button", class: "pn-icon-btn", "aria-label": `Scroll ${title} on`, onclick: () => scroll(1) }, "▶"),
      ),
    ),
    note ? h("p", { class: "pn-shelf-note" }, note) : null,
    row,
  );
  add(root, sec);
  requestAnimationFrame(() => {
    const nav = sec.querySelector(".pn-shelf-nav");
    const fits = row.scrollWidth <= row.clientWidth + 4;
    for (const b of nav.querySelectorAll(".pn-icon-btn")) b.hidden = fits;
  });
  return sec;
}

function designCard(d) {
  const t = sums(d.posts);
  const on = new Set(d.posts.map((p) => p.platform));
  return h(
    "a",
    { class: "pn-card-link", href: href({ view: "design", slug: d.slug }), role: "listitem" },
    bezel({ slug: d.slug }),
    h("span", { class: "pn-card-title" }, d.title),
    h("span", { class: "pn-card-nums" }, h("strong", {}, count(t.views)), " views · ", h("strong", {}, count(t.likes)), " likes"),
    sparkSlot(d.posts),
    h(
      "span",
      { class: "pn-card-foot" },
      h("span", { class: "pn-dots", role: "img", "aria-label": `Posted on ${[...on].map(pname).join(", ")}` }, PLATFORMS.map((p) => platDot(p, !on.has(p)))),
      readShort(oldest(d.posts), paceOfAll(d.posts)),
    ),
  );
}

function upcomingCard(e) {
  const timed = e.slots.filter((x) => isLocal(x.planned_local));
  const slot = timed.find((x) => x.platform === "divoom") || timed[0];
  const d = dateOf(e.date);
  const offNode = h(
    "span",
    { class: "pn-screen-date" },
    led(String(d.getDate()), { dot: 9, unlit: false, label: "", cls: "pn-screen-led" }),
    h("span", { class: "pn-screen-month" }, d.toLocaleDateString(undefined, { month: "short" }).toUpperCase()),
    h("span", { class: "pn-screen-note" }, "not drawn yet"),
  );
  return h(
    "a",
    { class: "pn-card-link upcoming", href: href({ view: "design", slug: e.design }), role: "listitem" },
    bezel({ slug: e.design, offNode }),
    h("span", { class: "pn-card-date" }, dayLabel(e.date, { weekday: "short", month: "short", day: "numeric" })),
    h("span", { class: "pn-card-title" }, e.title || e.design),
    h("span", { class: "pn-card-foot" }, h("span", { class: "cp-muted cp-small" }, slot ? `${pname(slot.platform)} ${time12(slot.planned_local)}` : "No post planned"), h("span", { class: "cp-muted cp-small" }, e.series_title || "")),
  );
}

function unjoinedCard(p) {
  const slug = p.suggested && M.design(p.suggested) ? p.suggested : null;
  const to = href({ view: "post", platform: p.platform, id: p.id });
  return h(
    "article",
    { class: "pn-unjoined", role: "listitem" },
    h("a", { href: to, class: "pn-unjoined-art", "aria-label": `Open ${p.title || p.id}` }, slug ? bezel({ slug, size: "s", suggested: true }) : bezel({ size: "s", offLabel: "No design" })),
    h(
      "div",
      { class: "pn-unjoined-body" },
      h("a", { href: to, class: "pn-card-title" }, p.title || p.id),
      h("p", { class: "pn-card-nums" }, platDot(p.platform), ` ${pname(p.platform)} · `, h("strong", {}, count(p.counts?.views)), " views · ", h("strong", {}, count(p.counts?.likes)), " likes"),
      h("p", { class: "cp-small" }, readAt(p.as_of, { every: paceOf(p.platform) })),
      h("p", { class: "cp-small cp-muted" }, slug ? `Suggests ${M.titleOf(slug)}` : "No design has this title"),
      WRITES ? linkForm(M, p, CTX.reload) : null,
    ),
  );
}

function viewContent(main, route, gen) {
  stage(main);
  const groups = new Map();
  for (const d of M.live) {
    const k = d.series_title || "No series";
    if (!groups.has(k)) groups.set(k, []);
    groups.get(k).push(d);
  }
  const views = (list) => sum(list.flatMap((d) => d.posts), "views") ?? -1;
  [...groups.entries()]
    .sort((a, b) => views(b[1]) - views(a[1]))
    .forEach(([title, list], k) => {
      const all = list.flatMap((d) => d.posts);
      const t = sums(all);
      list.sort((a, b) => (sum(b.posts, "views") ?? -1) - (sum(a.posts, "views") ?? -1));
      shelf(main, {
        id: `pn-shelf-${k}`,
        title,
        sub: [`${plural(list.length, "design")} · ${count(t.views)} views · ${count(t.likes)} likes · `, readOldest(all)],
        cards: list.map(designCard),
      });
    });
  if (!M.live.length) add(main, empty("No design has a post yet: the first post joined to a design appears here."));

  const comingUp = h("div", { class: "pn-coming" });
  add(main, comingUp);
  loadPlan().then((doc) => {
    if (gen !== seq || !doc) return;
    const t0 = today();
    const up = doc.entries.filter((e) => e.date >= t0 && !e.unplanned).sort((a, b) => a.date.localeCompare(b.date)).slice(0, 16);
    if (up.length) shelf(comingUp, { id: "pn-shelf-up", title: "Coming up", sub: `The next ${plural(up.length, "design")} on the calendar; a dark screen is a design not drawn yet`, cards: up.map(upcomingCard) });
  });

  const un = [...M.unjoined].sort((a, b) => (b.published_at || "").localeCompare(a.published_at || ""));
  if (un.length) {
    const sec = h("section", { class: "pn-shelf", "aria-labelledby": "pn-shelf-un" });
    const shown = showAllUnjoined ? un : un.slice(0, 12);
    add(sec, 
      h(
        "header",
        { class: "pn-shelf-head" },
        h("div", {}, h("h2", { id: "pn-shelf-un" }, "Not linked to a design"), h("p", { class: "pn-shelf-sub" }, `${plural(un.length, "post")} · ${M.suggested.length} with a suggested design`)),
        h("div", { class: "pn-shelf-nav" }, linkAllButton(M, CTX.reload)),
      ),
      h(
        "p",
        { class: "pn-shelf-note" },
        "Neither a ledger nor the calendar names these posts. A suggestion is a design whose title matches exactly; it joins only when you link it.",
        WRITES ? null : ` ${READ_ONLY}.`,
      ),
      h("div", { class: "pn-unjoined-grid", role: "list" }, shown.map(unjoinedCard)),
      un.length > shown.length ? h("button", { type: "button", class: "pn-btn pn-more", onclick: () => { showAllUnjoined = true; render(mainEl, current); } }, `Show all ${un.length}`) : null,
    );
    add(main, sec);
  }
  fillSparks(main, gen);
}

// ---- design and post ----------------------------------------------------------------

function channelRows(slug, posts) {
  const slots = slotsOf(slug);
  return h(
    "ul",
    { class: "pn-rows" },
    PLATFORMS.map((pl) => {
      const ps = posts.filter((p) => p.platform === pl);
      const sl = slots.filter((x) => x.platform === pl && x.state !== "out" && x.planned_at).sort((a, b) => a.planned_at.localeCompare(b.planned_at));
      let text;
      if (ps.length) text = [`${plural(ps.length, "post")} · ${count(sum(ps, "views"))} views · `, readOldest(ps)];
      else if (sl.length) text = `Planned ${when(sl[0].planned_at, { year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })}`;
      else if (starts[pl]) text = `Not planned · ${startLabel(pl)}`;
      else text = "No post";
      return h("li", { class: ps.length ? "" : "quiet" }, platDot(pl, !ps.length), h("span", { class: "pn-row-name" }, pname(pl)), h("span", { class: "pn-row-text" }, text));
    }),
  );
}

function postRow(parent, p) {
  const variant = p.variant === "face" ? "Clock face" : p.variant === "art" ? "Art" : null;
  const card = h(
    "article",
    { class: "pn-card pn-post" },
    h(
      "header",
      { class: "pn-post-head" },
      h(
        "div",
        {},
        h("p", { class: "pn-kicker" }, platformTag(p.platform), variant ? h("span", { class: "pn-tag" }, variant) : null),
        h("h3", {}, h("a", { href: href({ view: "post", platform: p.platform, id: p.id }) }, p.title || p.id)),
        h("p", { class: "cp-muted cp-small" }, `Published ${p.published_at ? when(p.published_at) : DASH}`, p.joined_by ? ` · joined by ${JOINED[p.joined_by] || p.joined_by}` : " · not joined to a design"),
      ),
      h("p", { class: "pn-asof" }, readAt(p.as_of, { every: paceOf(p.platform) })),
    ),
    tiles(p),
  );
  const hist = h("div", { class: "pn-post-history" });
  add(parent, h("div", { class: "pn-post-row" }, card, hist));
  historyCharts(hist, p, { height: 150, compactAxis: true });
}

function backLink(route) {
  const from = under(route);
  return h("a", { class: "pn-back", href: href(from) }, `◀ ${cap(from.view)}`);
}

function viewDesign(main, route) {
  const d = M.design(route.slug);
  add(main, backLink(route));
  if (!d) {
    add(main, empty("No such design in the plan."));
    return;
  }
  const variants = M.artOf(d.slug);
  const t = sums(d.posts);
  const info = h(
    "div",
    { class: "pn-detail-info" },
    h("p", { class: "pn-kicker" }, d.series_title || "No series", h("span", { class: "cp-muted" }, ` · ${d.slug}`)),
    h("h1", {}, d.title),
    d.posts.length
      ? [
          h("div", { class: "pn-readouts" }, readOut("views", t.views, { dot: 6 }), readOut("likes", t.likes, { dot: 6 }), readOut("comments", t.comments, { dot: 6 })),
          h("p", { class: "cp-small" }, `Every post of it together (${d.posts.length}), `, readOldest(d.posts)),
        ]
      : h("p", { class: "pn-lede" }, "Not posted yet."),
    h("p", { class: "cp-muted cp-small" }, `On the calendar: ${d.planned?.length ? d.planned.map((x) => dayLabel(x, { month: "short", day: "numeric", year: "numeric" })).join(", ") : "not planned"}.`),
    h("h2", { class: "pn-sub-h" }, "Channels"),
  );
  const rows = h("div", {}, channelRows(d.slug, d.posts));
  add(info, rows);
  add(main, 
    h(
      "section",
      { class: "pn-detail-hero" },
      h(
        "div",
        { class: "pn-variants" },
        h("figure", {}, bezel({ slug: d.slug, variant: "art", size: "l", grid: true, alt: `${d.title}, the drawing`, eager: true }), h("figcaption", {}, variants.includes("art") ? "Art" : variants.length ? "Clock face" : "No art yet")),
        variants.includes("face") && variants.includes("art") ? h("figure", {}, bezel({ slug: d.slug, variant: "face", size: "m", grid: true, alt: `${d.title}, the clock face` }), h("figcaption", {}, "Clock face")) : null,
      ),
      info,
    ),
  );
  // Channel rows gain planned slots and start dates once the calendar is read.
  loadPlan().then(() => rows.isConnected && fill(rows, channelRows(d.slug, d.posts)));
  if (!d.posts.length) return;
  const list = h("section", { class: "pn-post-list", "aria-label": "Posts" });
  add(main, h("h2", { class: "pn-section-h" }, `Every post of it (${d.posts.length})`), list);
  for (const p of [...d.posts].sort((x, y) => (y.counts.views ?? -1) - (x.counts.views ?? -1))) postRow(list, p);
}

function viewPost(main, route) {
  const p = M.post(route.platform, route.id);
  add(main, backLink(route));
  if (!p) {
    add(main, empty("No such post in the store."));
    return;
  }
  const joined = !!p.design;
  const slug = joined ? p.design : p.suggested && M.design(p.suggested) ? p.suggested : null;
  const art = M.postArt(p);
  add(main, 
    h(
      "section",
      { class: "pn-detail-hero" },
      h(
        "div",
        { class: "pn-variants" },
        h(
          "figure",
          {},
          slug ? bezel({ slug, variant: art?.variant || "art", size: "l", suggested: !joined, grid: true, alt: "", eager: true }) : bezel({ size: "l", offLabel: "No design" }),
          h("figcaption", {}, joined ? M.titleOf(slug) : slug ? `Suggested: ${M.titleOf(slug)}` : "Not linked"),
        ),
      ),
      h(
        "div",
        { class: "pn-detail-info" },
        h("p", { class: "pn-kicker" }, platDot(p.platform), ` ${pname(p.platform)}`, joined ? ` · joined by ${JOINED[p.joined_by] || p.joined_by}` : " · not linked to a design"),
        h("h1", {}, p.title || p.id),
        h("div", { class: "pn-readouts" }, readOut("views", p.counts?.views, { dot: 6 }), readOut("likes", p.counts?.likes, { dot: 6 }), readOut("comments", p.counts?.comments, { dot: 6 })),
        h("p", { class: "cp-small" }, readAt(p.as_of, { every: paceOf(p.platform) })),
        joined
          ? h("p", { class: "pn-link-row" }, h("a", { class: "pn-btn", href: href({ view: "design", slug }) }, `Open ${M.titleOf(slug)}`))
          : [
              h("p", { class: "pn-lede" }, slug ? `Its title matches the design ${M.titleOf(slug)} exactly. That is a suggestion: the post joins the design only when you link it.` : "No design has this title. Link it by its design's name."),
              h("div", { class: "pn-link-row" }, linkForm(M, p, CTX.reload)),
            ],
      ),
    ),
  );
  const list = h("section", { class: "pn-post-list" });
  add(main, h("section", { class: "pn-card pn-thread" }, threadSection(M, p, { comment: route.comment })), list);
  postRow(list, p);
}

// ---- calendar -----------------------------------------------------------------------

function viewCalendar(main, route, gen) {
  const t0 = today();
  const start = mondayOf(route.date || t0);
  const days = 14;
  const end = addDays(start, days - 1);
  const nav = (date) => go({ view: "calendar", date });
  const monthStep = (n) => {
    const d = dateOf(start);
    d.setMonth(d.getMonth() + n);
    return ymd(d);
  };
  const head = viewHead("Broadcast schedule", `${dayLabel(start)} to ${dayLabel(end, { month: "short", day: "numeric", year: "numeric" })} · quiet days folded`, [
      h("button", { type: "button", class: "pn-btn", onclick: () => nav(monthStep(-1)) }, "◀ Month"),
      h("button", { type: "button", class: "pn-btn", onclick: () => nav(addDays(start, -7)) }, "◀ Week"),
      h("button", { type: "button", class: "pn-btn", onclick: () => nav(null) }, "This week"),
      h("button", { type: "button", class: "pn-btn", onclick: () => nav(addDays(start, 7)) }, "Week ▶"),
      h("button", { type: "button", class: "pn-btn", onclick: () => nav(monthStep(1)) }, "Month ▶"),
    ]);
  add(main, head);
  const body = h("div", {}, h("p", { class: "cp-muted" }, "Reading the calendar…"));
  add(main, body);
  // The calendar is read by entry date, and an entry's slots can fall months
  // away from it (a library design posts on Divoom now, elsewhere later).
  Promise.all([api.calendar(addDays(start, -150), addDays(end, 150)), loadPlan()])
    .then(([cal]) => {
      if (gen !== seq) return;
      // The first day a platform still to come posts: a jump there, when it is outside this window.
      const launch = Object.values(starts).sort()[0] || null;
      if (launch && (launch < start || launch > end)) head.querySelector(".pn-controls").append(h("button", { type: "button", class: "pn-btn", onclick: () => nav(launch) }, `Jump to ${dayLabel(launch)}`));
      drawSchedule(body, cal, start, end);
    })
    .catch((e) => gen === seq && fill(body, h("p", { class: "cp-warn" }, `Calendar not read: ${e.message}`)));
}

function drawSchedule(body, cal, start, end) {
  const t0 = today();
  const day = new Map();
  const ensure = (k) => {
    if (!day.has(k)) day.set(k, { entries: [], slots: Object.fromEntries(PLATFORMS.map((p) => [p, []])) });
    return day.get(k);
  };
  for (const e of cal.entries) if (!e.unplanned && e.date >= start && e.date <= end) ensure(e.date).entries.push(e);
  for (const { e, sl, day: k, time } of calendarSlots(cal)) if (k >= start && k <= end && ensure(k).slots[sl.platform]) ensure(k).slots[sl.platform].push({ ...sl, e, time, at: time ? time12(`${k}T${time}`) : "" });
  for (const v of day.values()) for (const list of Object.values(v.slots)) list.sort((a, b) => Number(M.artOf(b.e.design).length > 0) - Number(M.artOf(a.e.design).length > 0) || (a.time || "").localeCompare(b.time || ""));
  const cols = [];
  for (let k = start; k <= end; k = addDays(k, 1)) {
    const busy = day.has(k) || k === t0;
    const last = cols[cols.length - 1];
    if (busy) cols.push({ kind: "day", date: k });
    else if (last && last.kind === "quiet") last.to = k;
    else cols.push({ kind: "quiet", from: k, to: k });
  }
  for (let c = 0; c < cols.length; c++) if (cols[c].kind === "quiet" && cols[c].from === cols[c].to) cols[c] = { kind: "day", date: cols[c].from };

  const grid = h("div", { class: "pn-sched", role: "table", "aria-label": "Broadcast schedule" });
  grid.style.gridTemplateColumns = `minmax(150px, 168px) ${cols.map((c) => (c.kind === "quiet" ? "64px" : "minmax(112px, 1fr)")).join(" ")}`;
  add(grid, h("div", { class: "pn-sched-corner", role: "columnheader" }, h("span", { class: "cp-muted cp-small" }, `Times in ${cal.timezone || "local time"}`)));
  for (const c of cols) {
    if (c.kind === "quiet") {
      add(grid, h("div", { class: "pn-sched-head quiet", role: "columnheader" }, h("span", {}, dayLabel(c.from)), h("span", { class: "cp-muted" }, "to"), h("span", {}, dayLabel(c.to))));
    } else {
      add(grid, 
        h(
          "div",
          { class: ["pn-sched-head", c.date === t0 ? "today" : "", c.date < t0 ? "past" : ""], role: "columnheader" },
          h("span", { class: "dow" }, c.date === t0 ? "Today" : dayLabel(c.date, { weekday: "short" })),
          h("span", { class: "dom" }, dayLabel(c.date)),
        ),
      );
    }
  }
  add(grid, h("div", { class: "pn-lane-label feature", role: "rowheader" }, h("span", { class: "pn-lane-name" }, "On the calendar"), h("span", { class: "cp-muted cp-small" }, "the day's design")));
  for (const c of cols) {
    if (c.kind === "quiet") {
      add(grid, h("div", { class: "pn-cell quiet", role: "cell" }, h("span", { class: "pn-quiet-text" }, "Nothing scheduled")));
      continue;
    }
    const es = day.get(c.date)?.entries || [];
    const cell = h("div", { class: ["pn-cell", "feature", c.date === t0 ? "today" : ""], role: "cell" });
    if (es.length === 1) {
      const e = es[0];
      add(cell, h("a", { class: "pn-feat", href: href({ view: "design", slug: e.design }) }, bezel({ slug: e.design, size: "s", offLabel: "Not drawn" }), h("span", { class: "pn-feat-title" }, e.title || e.design)));
    } else if (es.length > 1) {
      add(cell, 
        h("div", { class: "pn-feat-multi" }, es.slice(0, 2).map((e) => bezel({ slug: e.design, size: "xs", offLabel: "" }))),
        h("ul", { class: "pn-feat-list" }, es.slice(0, 3).map((e) => h("li", {}, h("a", { href: href({ view: "design", slug: e.design }) }, e.title || e.design)))),
        es.length > 3 ? h("span", { class: "cp-muted cp-small" }, `+${es.length - 3} more`) : null,
      );
    }
    add(grid, cell);
  }
  for (const pl of PLATFORMS) {
    const st = M.stateOf(pl);
    const hasPosts = M.posts.some((p) => p.platform === pl);
    add(grid, 
      h(
        "div",
        { class: "pn-lane-label", role: "rowheader" },
        h("span", { class: "pn-lane-name" }, platDot(pl), pname(pl)),
        h("span", { class: "cp-small" }, hasPosts || !starts[pl] ? stateBadge(st.state, st.detail) : h("span", { class: "cp-muted" }, `from ${dayLabel(starts[pl])}`)),
      ),
    );
    for (const c of cols) {
      if (c.kind === "quiet") {
        add(grid, h("div", { class: "pn-cell quiet", role: "cell" }));
        continue;
      }
      const sl = day.get(c.date)?.slots[pl] || [];
      const offAir = !hasPosts && (!starts[pl] || c.date < starts[pl]);
      const cell = h("div", { class: ["pn-cell", offAir ? "off-air" : "", c.date === t0 ? "today" : ""], role: "cell" });
      if (sl.length > 2) {
        const tally = {};
        for (const x of sl) tally[x.state] = (tally[x.state] || 0) + 1;
        const rows = sl.slice(0, 14).map((x) => ({ label: [x.e.title, x.at].filter(Boolean).join(" · "), value: stateWords(x) }));
        const box = h(
          "div",
          { class: "pn-slot-group", tabindex: "0", "aria-label": `${pname(pl)}, ${dayLabel(c.date)}: ${sl.length} slots` },
          h("div", { class: "pn-mini-grid" }, sl.slice(0, 9).map((x) => bezel({ slug: x.e.design, size: "xxs", offLabel: "" }))),
          h("span", { class: "pn-slot-sum" }, Object.entries(tally).map(([k, n]) => h("span", { class: "pn-slot-state" }, toneDot((SLOT[k] || [k, "neutral"])[1]), `${n} ${(SLOT[k] || [k])[0].toLowerCase()}`))),
        );
        const tip = (at) => showTip(at, `${pname(pl)} · ${dayLabel(c.date)}`, rows);
        box.addEventListener("pointermove", tip);
        box.addEventListener("focus", () => tip(box));
        box.addEventListener("pointerleave", hideTip);
        box.addEventListener("blur", hideTip);
        add(cell, box);
      } else {
        for (const x of sl) {
          const [lab, tone] = SLOT[x.state] || [x.state, "neutral"];
          const slot = h(
            "a",
            { class: `pn-slot st-${tone}`, href: x.post ? href({ view: "post", platform: x.post.platform, id: x.post.id }) : x.state === "out" && x.url ? x.url : href(entryRoute(x.e)), ...(!x.post && x.state === "out" && x.url ? { target: "_blank", rel: "noopener" } : {}) },
            bezel({ slug: x.e.design, size: "xxs", offLabel: "" }),
            h("span", { class: "pn-slot-text" }, h("span", { class: "pn-slot-time" }, x.at), h("span", { class: "pn-slot-state" }, toneDot(tone), lab)),
          );
          const rows = [
            { label: "Design", value: x.e.title || x.e.design },
            { label: "State", value: stateWords(x) },
          ];
          if (x.post) rows.push({ label: `views, read ${ago(x.post.as_of)}`, value: count(x.post.counts.views) });
          if (x.state === "out" && x.seen_at) rows.push({ label: x.seen_by === "scheduler" ? "found by the scheduler" : "found", value: ago(x.seen_at) });
          if (x.reason) rows.push({ label: "Why", value: x.reason });
          if (x.error) rows.push({ label: "The scheduler said", value: x.error });
          if (isNum(x.off_by_minutes) && Math.abs(x.off_by_minutes) >= 5) rows.push({ label: x.off_by_minutes > 0 ? "late" : "early", value: `${Math.abs(x.off_by_minutes)} min` });
          const tip = (at) => showTip(at, `${pname(pl)} · ${dayLabel(c.date)} ${x.at}`, rows);
          slot.addEventListener("pointermove", tip);
          slot.addEventListener("focus", () => tip(slot));
          slot.addEventListener("pointerleave", hideTip);
          slot.addEventListener("blur", hideTip);
          add(cell, slot);
        }
      }
      add(grid, cell);
    }
  }

  const rows = [];
  for (const [k, v] of [...day.entries()].sort((a, b) => a[0].localeCompare(b[0])))
    for (const pl of PLATFORMS)
      for (const x of v.slots[pl])
        rows.push([`${dayLabel(k, { weekday: "short", month: "short", day: "numeric" })} ${x.at}`, pname(pl), x.e.title || x.e.design, stateWords(x), x.post ? `${count(x.post.counts.views)} views, read ${ago(x.post.as_of)}` : DASH]);
  const table = h("div", { class: "pn-card cp-table-scroll pn-text-table", hidden: true }, rows.length ? dataTable(["When", "Platform", "Design", "State", "Post"], rows) : empty("No post in these two weeks, planned or out."));
  const scroller = h("div", { class: "pn-sched-scroll" }, grid);
  const bSched = h("button", { type: "button", "aria-pressed": "true" }, "Schedule");
  const bTable = h("button", { type: "button", "aria-pressed": "false" }, "Table");
  const set = (t) => {
    bSched.setAttribute("aria-pressed", String(!t));
    bTable.setAttribute("aria-pressed", String(t));
    scroller.hidden = t;
    table.hidden = !t;
  };
  bSched.addEventListener("click", () => set(false));
  bTable.addEventListener("click", () => set(true));
  const tally = {};
  for (const v of day.values()) for (const pl of PLATFORMS) for (const x of v.slots[pl]) tally[x.state] = (tally[x.state] || 0) + 1;
  const offAirNames = PLATFORMS.filter((pl) => !M.posts.some((p) => p.platform === pl)).map(pname);
  fill(body, 
    h(
      "div",
      { class: "pn-legend-row" },
      Object.entries(SLOT).map(([k, [lab, tone]]) => h("span", { class: "pn-legend-item" }, toneDot(tone), `${lab} `, h("strong", {}, String(tally[k] || 0)))),
      offAirNames.length ? h("span", { class: "pn-legend-item cp-muted" }, h("span", { class: "pn-swatch-offair", "aria-hidden": "true" }), `Off air until their first post: ${offAirNames.join(", ")}`) : null,
      h("span", { class: "pn-legend-spacer" }),
      h("div", { class: "pn-seg", role: "group", "aria-label": "Schedule or table" }, bSched, bTable),
    ),
    scroller,
    table,
  );
}

// ---- reception -----------------------------------------------------------------------

function viewReception(main, route, gen) {
  const days = route.days || 30;
  const head = viewHead("Reception", "Reading the stored hours…", [
    seg("Range", RANGES.map((d) => [d, `${d} days`]), days, (d) => go({ view: "reception", days: d })),
    seg("Measure", METRICS.map((x) => [x, cap(x)]), recMetric, (v) => {
      recMetric = v;
      render(main, route);
    }),
  ]);
  add(main, head);
  const body = h("div", {});
  add(main, body);
  api
    .reception(days)
    .then((r) => {
      if (gen !== seq) return;
      head.querySelector("p").textContent = `${historyNote(r)} Times in ${r.timezone}.`;
      drawReception(body, r);
      websiteSection(body, days, () => gen === seq);
      affiliateSection(body, days, () => gen === seq);
    })
    .catch((e) => gen === seq && fill(body, h("p", { class: "cp-warn" }, `Reception not read: ${e.message}`)));
}

function drawReception(body, r) {
  const m = recMetric;
  const lineList = (r.platform_totals[m] || []).filter((l) => l.values.some(isNum));
  const { total, at } = newestTotal(M.posts, m);
  const counted = PLATFORMS.filter((pl) => M.posts.some((p) => p.platform === pl && isNum(p.counts?.[m])));
  const fol = PLATFORMS.map((pl) => followersFor(r, pl)).filter((l) => l && l.values.some(isNum));
  const folLatest = fol.map((l) => ({ l, last: latest(l.values) }));
  const folTotal = folLatest.length ? folLatest.reduce((a, x) => a + x.last.value, 0) : null;
  const folHour = folLatest.length ? r.hours[Math.min(...folLatest.map((x) => x.last.index))] : null;
  const reportingKeys = new Set([...fol.map((l) => l.key), ...lineList.map((l) => l.key)]);

  const hero = h(
    "section",
    { class: "pn-hero pn-card" },
    h(
      "div",
      { class: "pn-hero-main" },
      h("p", { class: "pn-kicker" }, `Total ${m} on every post`),
      h("div", { class: "pn-hero-led" }, led(ledText(total), { dot: 11, label: isNum(total) ? `${fmt.format(total)} ${m}` : `${m}: no platform reports it` })),
      h(
        "p",
        { class: "pn-hero-note" },
        isNum(total)
          ? ["Each post's newest reading, the oldest ", h("strong", {}, readAt(at, { every: paceOfAll(counted) })), ` · ${counted.length < PLATFORMS.length ? `${counted.map(pname).join(", ")} only` : "every platform"}`]
          : `No platform reports ${m}.`,
      ),
    ),
    h(
      "div",
      { class: "pn-hero-side" },
      h("div", { class: "pn-stat" }, h("span", { class: "pn-stat-label" }, "Followers"), h("span", { class: "pn-stat-value" }, count(folTotal)), h("span", { class: "cp-muted cp-small" }, folHour ? `${fol.map((l) => pname(l.key)).join(", ")} · at ${hourLabel(folHour)}` : "none reported")),
      h("div", { class: "pn-stat" }, h("span", { class: "pn-stat-label" }, "Posts stored"), h("span", { class: "pn-stat-value" }, fmt.format(M.posts.length)), h("span", { class: "cp-muted cp-small" }, `${M.live.length} designs with posts, ${M.unjoined.length} not linked`)),
      h("div", { class: "pn-stat" }, h("span", { class: "pn-stat-label" }, "Platforms reporting"), h("span", { class: "pn-stat-value" }, `${reportingKeys.size} of 6`), h("span", { class: "cp-muted cp-small" }, reportingKeys.size < 6 ? restLabel(PLATFORMS.filter((p) => !reportingKeys.has(p))) : "every platform")),
    ),
  );
  const grid = h("div", { class: "pn-rec-grid" });
  fill(body, hero, grid);

  // Every platform's followers and counts over time: one card, stacked or lines.
  platformCard(grid, { id: "panel", metrics: receptionMetrics(r), cls: "pn-wide" });

  // By series.
  const sc = chartCard(grid, { title: `${cap(m)} by series`, note: "The newest counts of every post joined to a design in the series." });
  const items = r.series
    .map((x) => ({ label: x.title, value: x.totals[m], tip: [{ label: "posts", value: String(x.posts) }, ...Object.entries(x.by_platform).map(([p, t]) => ({ label: pname(p), color: pcolor(p), value: count(t[m]) }))] }))
    .sort((a, b) => (b.value ?? -1) - (a.value ?? -1));
  if (items.some((x) => isNum(x.value))) hbars(sc.body, { items, color: SERIES, ariaLabel: `${cap(m)} by series` });
  else add(sc.body, empty(r.series.length ? `No platform reports ${m}.` : "No post is joined to a design in a series yet."));
  add(sc.table, dataTable(["Series", "Posts", cap(m)], r.series.map((x) => [x.title, String(x.posts), count(x.totals[m])])));

  // Median by posting hour.
  const hc = chartCard(grid, { title: `Median ${m} by posting hour`, note: `Hour published, ${r.timezone}. Each post's newest count: older posts have had longer to collect.` });
  const cols = r.posting_hour.map((b) => {
    const v = b.median[m];
    const hh = `${String(b.hour).padStart(2, "0")}:00`;
    return { label: String(b.hour), title: hh, value: isNum(v) ? v : null, tip: [{ label: `median ${m}`, value: isNum(v) ? fmt.format(v) : b.posts ? "not reported" : "no posts" }, { label: "posts", value: String(b.posts) }] };
  });
  if (cols.some((x) => isNum(x.value))) columns(hc.body, { items: cols, color: SERIES, ariaLabel: `Median ${m} by posting hour` });
  else add(hc.body, empty(`No post has a ${m} count yet.`));
  add(hc.table, dataTable(["Hour", "Posts", `Median ${m}`], r.posting_hour.map((b) => [`${String(b.hour).padStart(2, "0")}:00`, String(b.posts), isNum(b.median[m]) ? fmt.format(b.median[m]) : b.posts ? "not reported" : "no posts"])));
}

// ---- inbox ----------------------------------------------------------------------------

function viewInbox(main, route, gen) {
  if (PHONE) {
    add(main, viewHead("Inbox", "Unanswered comments on your posts"), h("section", { class: "pn-card" }, waitingCounts(M)));
    return;
  }
  if (api.inboxRead()) {
    api.inbox().then((doc) => gen === seq && drawInbox(main, doc, gen));
    return;
  }
  const ask = h("button", { type: "button", class: "pn-btn primary" }, "Read every platform's comments");
  const out = h("p", { class: "cp-small", role: "status" });
  ask.addEventListener("click", async () => {
    ask.disabled = true;
    out.textContent = "Asking each platform for unanswered comments; this can take a minute…";
    try {
      const doc = await api.inbox();
      if (gen !== seq) return;
      fill(main);
      drawInbox(main, doc, gen);
    } catch (e) {
      ask.disabled = false;
      out.textContent = `Not read: ${e.message}`;
    }
  });
  add(main, 
    viewHead("Inbox", "Unanswered comments on your posts"),
    h(
      "section",
      { class: "pn-card pn-ask" },
      h("span", { class: "pn-empty-screen", "aria-hidden": "true" }),
      h(
        "div",
        {},
        h("h2", {}, "Read the inbox?"),
        h("p", {}, "Reading the inbox runs every platform's command-line tool to fetch each post's comments. It runs when you ask, not on every visit."),
        h("p", { class: "cp-muted cp-small" }, "That includes platforms held for you: a sign-in may ask for your password, so read it while you are at the screen."),
        h("div", { class: "pn-link-row" }, ask),
        out,
      ),
    ),
  );
}

function drawInbox(main, doc, gen) {
  inboxDoc = doc;
  updateBadge();
  const i = doc.inbox;
  const w = doc.watcher || {};
  const canReply = Object.fromEntries((i.platforms || []).map((p) => [p.platform, p.can_reply]));
  const again = h("button", { type: "button", class: "pn-btn" }, "Read again");
  again.addEventListener("click", async () => {
    again.disabled = true;
    forget("inbox");
    try {
      const d = await api.inbox();
      if (gen !== seq) return;
      fill(main);
      drawInbox(main, d, gen);
    } catch (e) {
      again.disabled = false;
      again.textContent = `Read again (failed: ${e.message})`;
    }
  });
  const events = w.events || [];
  let ticker = null;
  if (w.configured) {
    const evNode = (e) => h("span", { class: "pn-tick-item" }, h("span", { class: "pn-tick-kind" }, e.kind.replace(/_/g, " ").toLowerCase()), ` ${e.detail} `, h("span", { class: "pn-tick-at" }, e.at.slice(11)));
    const recent = events.slice(0, 8);
    ticker = h(
      "section",
      { class: "pn-ticker", "aria-label": "Community watcher" },
      h("span", { class: "pn-ticker-label" }, toneDot(w.stopped ? "warning" : "good"), w.stopped ? "Watcher stopped" : "Watcher running"),
      h("div", { class: "pn-ticker-window" }, h("div", { class: "pn-ticker-track" }, recent.map(evNode), h("span", { class: "pn-ticker-copy", "aria-hidden": "true" }, recent.map(evNode)))),
    );
  }

  const list = h("div", { class: "pn-msgs" });
  for (const c of i.unanswered || []) {
    const p = M.post(c.platform, c.post_id);
    const art = p ? M.postArt(p) : null;
    const to = p ? (p.design ? href({ view: "design", slug: p.design }) : href({ view: "post", platform: p.platform, id: p.id })) : null;
    const bz = bezel({ slug: art?.slug || null, variant: art?.variant || "art", size: "s", suggested: !!art?.suggested, offLabel: "No art" });
    add(list, 
      h(
        "article",
        { class: "pn-msg" },
        to ? h("a", { class: "pn-msg-art", href: to, "aria-label": `Open ${c.post || c.post_id}` }, bz) : h("div", { class: "pn-msg-art" }, bz),
        h(
          "div",
          { class: "pn-msg-body" },
          h("p", { class: "pn-msg-head" }, h("strong", {}, c.author || "someone"), h("span", { class: "cp-muted" }, " on "), c.post || c.post_id, h("span", { class: "cp-muted" }, ` · ${when(c.created_at)}`), h("span", { class: "pn-msg-plat" }, platDot(c.platform), pname(c.platform))),
          h("p", { class: "pn-bubble" }, c.text),
          threadLink(M, href, c.platform, c.post_id, c.comment_id),
          c.replies_cut ? h("p", { class: "pn-warn-note" }, toneDot("warning"), " The platform cut this thread short: check it there before answering.") : null,
          replyComposer(c, { canReply: !!canReply[c.platform] }),
        ),
      ),
    );
  }
  if (!(i.unanswered || []).length) add(list, empty("Nothing is waiting for an answer."));

  const plats = h(
    "ul",
    { class: "pn-rows states" },
    (i.platforms || []).map((p) => {
      let detail = "";
      if (p.state === "ok") detail = `${p.posts_checked ?? DASH} posts checked${p.truncated ? ", newest only" : ""}${p.failed_posts?.length ? `, ${p.failed_posts.length} not read` : ""}`;
      else if (p.state === "held" && starts[p.platform]) detail = `Held · ${startLabel(p.platform)}`;
      else detail = p.detail || "";
      return h("li", { title: p.detail || undefined }, platDot(p.platform), h("span", { class: "pn-row-name" }, pname(p.platform)), h("span", {}, stateBadge(p.state)), h("span", { class: "pn-row-text cp-muted cp-small" }, detail));
    }),
  );
  const replies = doc.replies || [];
  const replyLog = replies.length
    ? h("div", { class: "cp-table-scroll pn-text-table" }, dataTable(["When", "Platform", "Reply", "Outcome"], replies.map((x) => [when(x.at), pname(x.platform), x.text, x.outcome + (x.detail ? `: ${x.detail}` : "")])))
    : h("p", { class: "cp-muted cp-small" }, "No reply sent from here yet.");
  const watchLog = events.length
    ? h("table", { class: "cp-data pn-log" }, h("tbody", {}, events.map((e) => h("tr", {}, h("td", { class: "pn-log-at" }, e.at.slice(5)), h("td", {}, h("span", { class: "pn-tag" }, e.kind.replace(/_/g, " ").toLowerCase())), h("td", {}, e.detail, e.post_id ? [" ", threadLink(M, href, w.platform, e.post_id, e.comment_id)] : null)))))
    : h("p", { class: "cp-muted cp-small" }, "No watcher events.");

  add(main, 
    viewHead("Inbox", [`${plural((i.unanswered || []).length, "comment")} waiting · `, readAt(i.read_at), " · shown as written, as plain text"], [again]),
    ticker,
    h(
      "div",
      { class: "pn-inbox-grid" },
      h("section", { "aria-label": "Waiting for an answer" }, list),
      h(
        "aside",
        { class: "pn-inbox-side" },
        h("article", { class: "pn-card" }, h("h3", {}, "Platforms"), plats),
        h("article", { class: "pn-card" }, h("h3", {}, "Replies from here"), replyLog),
        h(
          "article",
          { class: "pn-card" },
          h("h3", {}, "Community watcher"),
          h("p", { class: "cp-muted cp-small" }, !w.configured ? "Not configured." : w.stopped ? `Stopped: ${w.stopped}` : ["Running · last good pass ", readAt(w.last_ok)]),
          (w.problems || []).length ? h("ul", { class: "pn-problems" }, w.problems.map((x) => h("li", { class: "cp-warn" }, typeof x === "string" ? x : JSON.stringify(x)))) : null,
          watchLog,
        ),
      ),
    ),
  );
}

let badgeEl = null;
function updateBadge() {
  if (!badgeEl) return;
  const n = api.inboxRead() && inboxDoc ? (inboxDoc.inbox.unanswered || []).length : null;
  badgeEl.textContent = isNum(n) && n > 0 ? String(n) : "";
  badgeEl.title = isNum(n) ? `${plural(n, "comment")} waiting, read ${ago(inboxDoc.inbox.read_at)}` : "";
}

// ---- the skin ---------------------------------------------------------------------------

function viewPlaylists(main) {
  add(main, viewHead("Playlists", "Each playlist and custom page played the way the panel plays it, with what its posts have gathered and how big each cut between designs is.", []));
  const body = h("div", { class: "pn-pl" });
  add(main, body);
  return playlistsView(body, M);
}

function viewDivoom(main) {
  add(main, viewHead("Divoom", "Comments waiting for your answer and your messages when this copy carries them, your level, points and today's missions, and the gallery's running contest, as the hourly snapshot last read them.", []));
  const body = h("div", { class: "pn-dv" });
  add(main, body);
  return divoomView(body);
}

function viewPeople(main) {
  add(main, viewHead("People", "Who comments on your posts and who follows you, one line a person, as each was last read.", []));
  const body = h("div", { class: "pn-people" });
  add(main, body);
  return peopleView(body, M);
}

const VIEW_FNS = { content: viewContent, design: viewDesign, post: viewPost, calendar: viewCalendar, reception: viewReception, playlists: viewPlaylists, people: viewPeople, divoom: viewDivoom, inbox: viewInbox };
let mainEl = null;
let channelsEl = null;
let tabsEls = [];
let modeEl = null;
let current = null;

/** A view may return what to call when it goes away. */
let leaveView = null;
function leave() {
  if (typeof leaveView === "function") leaveView();
  leaveView = null;
}

function render(main, route) {
  hideTip();
  leave();
  clearInterval(stageTimer);
  const gen = ++seq;
  fill(main);
  leaveView = (VIEW_FNS[route.view] || viewContent)(main, route, gen);
}

export function mount(root, ctx) {
  CTX = ctx;
  seq++;
  lastKey = null;
  badgeEl = h("span", { class: "pn-count" });
  tabsEls = VIEWS.map((v) => h("a", { href: href({ view: v }), "data-view": v }, cap(v), v === "inbox" ? badgeEl : null));
  modeEl = h("span", { class: "pn-mode" });
  mainEl = h("main", { id: "pn-main", class: "pn-main", tabindex: "-1" });
  channelsEl = h("section", { class: "pn-channels", "aria-label": "Platforms" });
  const skip = h("a", { class: "pn-skip", href: "#pn-main", onclick: (e) => { e.preventDefault(); mainEl.focus(); } }, "Skip to the view");
  const top = h(
    "header",
    { class: "pn-top" },
    h("a", { class: "pn-brand", href: href({ view: "content" }) }, h("span", { class: "pn-logo" }, logo()), h("span", { class: "pn-brand-name" }, "Creator portal")),
    h("nav", { class: "pn-tabs", "aria-label": "Views" }, tabsEls),
    h("div", { class: "pn-actions" }, healthPill(), modeEl, skinSwitch({ label: false }), themeSwitch(), refreshButton(ctx.reload)),
  );
  add(root, h("div", { class: "pn" }, skip, top, channelsEl, mainEl));

  let resizeT = null;
  let lastW = window.innerWidth;
  const onResize = () => {
    clearTimeout(resizeT);
    resizeT = setTimeout(() => {
      if (Math.abs(window.innerWidth - lastW) < 40) return;
      lastW = window.innerWidth;
      if (current && ["reception", "design", "post"].includes(current.view)) render(mainEl, current);
    }, 250);
  };
  window.addEventListener("resize", onResize);

  return {
    render(route, m) {
      if (m !== M) {
        M = m;
        plan = null;
        planReq = null;
        starts = Object.fromEntries(PLATFORMS.map((pl) => [pl, m.upcoming(pl)]).filter(([, d]) => d));
      }
      current = route;
      modeEl.textContent = M.writes ? "Writes on" : "Read-only";
      modeEl.title = M.writes ? "Replies and links can be sent from this page" : READ_ONLY;
      modeEl.classList.toggle("writes", M.writes);
      const tab = under(route).view;
      for (const t of tabsEls) {
        if (t.dataset.view === tab) t.setAttribute("aria-current", "page");
        else t.removeAttribute("aria-current");
      }
      showCurrent(tabsEls[0].parentElement);
      updateBadge();
      drawChannels(channelsEl);
      loadPlan().then(() => M === m && channelsEl.isConnected && drawChannels(channelsEl));
      const key = JSON.stringify(route);
      const moved = lastKey !== null && key !== lastKey;
      lastKey = key;
      render(mainEl, route);
      if (moved) {
        window.scrollTo(0, 0);
        mainEl.focus({ preventScroll: true });
      }
    },
    unmount() {
      seq++;
      leave();
      clearInterval(stageTimer);
      clearTimeout(resizeT);
      window.removeEventListener("resize", onResize);
      hideTip();
      M = null;
    },
  };
}
