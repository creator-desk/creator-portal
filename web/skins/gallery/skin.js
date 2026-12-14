// Gallery: the pixel art leads. Designs are tiles of their animated art with
// the numbers beneath; a design or a post opens in a sheet over the grid.
// Every number keeps its reading time, an unreported count is a dash, and
// other people's words are only ever text.

import { websiteSection } from "../../core/website.js";
import { affiliateSection } from "../../core/affiliate.js";
import { healthPill } from "../../core/health.js";
import { h, append, icon as drawIcon, ICONS } from "../../core/dom.js";
import { api, forget, PHONE } from "../../core/api.js";
import { href, go, tabOf, VIEWS } from "../../core/router.js";
import { PLATFORMS, METRICS, SLOT_STATES, pname, pcolor, stateLabel, fmt, count, isNum, ago, when, hourLabel, cap, plural, isoDate, DASH, now, paceOf, paceOfAll } from "../../core/format.js";
import { sum, oldest, newestTotal, latest, latestTotal, sumLine, platformsWithData, platformsNamed, earliest, lineFor, followersFor, historyNote, partialHours, partialNote, paceNote, calendarSlots, entryRoute, entryKey, receptionMetrics } from "../../core/model.js";
import { chartCard, hbars, columns, sparkline, dataTable, platformCard } from "../../core/charts.js";
import { artImg } from "../../core/art.js";
import { skinSwitch, themeSwitch, refreshButton, stateBadge, num, readAt, readOldest, platformTag, linkForm, linkAllButton, replyComposer, historyCharts, waitingCounts, READ_ONLY } from "../../core/ui.js";
import { playlistsView } from "../../core/playlists.js";
import { peopleView } from "../../core/people.js";
import { divoomView } from "../../core/divoom.js";
import { threadSection, threadLink } from "../../core/thread.js";

// ---- icons: the core set plus Gallery's own ---------------------------------------

const MORE = {
  lock: ["M5 11h14v10H5z", "M8 11V7a4 4 0 0 1 8 0v4"],
  sparkle: ["M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8z"],
  up: ["M12 19V5", "M5 12l7-7 7 7"],
  down: ["M12 5v14", "M5 12l7 7 7-7"],
  minus: ["M5 12h14"],
};
const icon = (name, size = 16) => drawIcon(MORE[name] || ICONS[name], { size });

const NAV = [
  ["content", "Content", "grid"],
  ["calendar", "Calendar", "calendar"],
  ["reception", "Reception", "chart"],
  ["divoom", "Divoom", "star"],
  ["playlists", "Playlists", "list"],
  ["people", "People", "users"],
  ["inbox", "Inbox", "inbox"],
].filter(([id]) => VIEWS.includes(id));
const SLOT = SLOT_STATES;
const KIND = { FOLLOWED_BACK: "Followed back", STOPPED: "Stopped", RESUMED: "Resumed", REPLIED: "Replied", LIKED: "Liked", NEW_FOLLOWER: "New follower", DM: "Message" };

// ---- small helpers -------------------------------------------------------------

const todayYmd = () => isoDate(new Date(now()));
const addDays = (ymd, n) => {
  const d = new Date(`${ymd}T12:00:00`);
  d.setDate(d.getDate() + n);
  return isoDate(d);
};
const shortDate = (ymd) =>
  new Date(`${ymd}T12:00:00`).toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    year: ymd.slice(0, 4) !== todayYmd().slice(0, 4) ? "numeric" : undefined,
  });
const localTime = (local) => new Date(`${local}:00`).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });

function dot(p, hollow = false) {
  const d = h("span", { class: ["cp-pdot", hollow ? "cp-hollow" : ""], "aria-hidden": "true" });
  d.style.setProperty("--c", pcolor(p));
  return d;
}

function pageHead(title, lede, extra) {
  return h("header", { class: "g-page-head" }, h("div", {}, h("h1", {}, title), lede ? h("p", { class: "g-lede" }, lede) : null), extra || null);
}

function stat(iconName, v, title) {
  return h("span", { class: "g-stat", title }, icon(iconName, 14), num(v));
}

/** A design's hourly values summed over its posts. An hour where a post that
 *  had already been read has no value is a gap for the whole: nothing is
 *  filled in, and a post not yet published adds nothing. */
function sumSeries(arrays) {
  const n = Math.max(0, ...arrays.map((a) => a.length));
  const started = arrays.map(() => false);
  const out = [];
  for (let i = 0; i < n; i++) {
    let total = null;
    let gap = false;
    arrays.forEach((a, k) => {
      const v = a[i];
      if (isNum(v)) {
        started[k] = true;
        total = (total ?? 0) + v;
      } else if (started[k]) gap = true;
    });
    out.push(gap ? null : total);
  }
  return out;
}

/** The whole plan; a month is cut from it by each slot's own day. */
const wholePlan = () => api.calendar();

/** Each platform with nothing yet and its planned start, from the plan (a promise, as its callers expect). */
const firstPlanned = (model) => Promise.resolve(new Map(PLATFORMS.map((p) => [p, model.upcoming(p)]).filter(([, d]) => d)));
const startsText = (first, p) => (first.get(p) ? `first post planned ${shortDate(first.get(p))}` : "not in the plan yet");

function failed(where, e) {
  return h("div", { class: "g-failed", role: "alert" }, icon("alert", 16), h("span", {}, `${where} not read: ${e.message || e}`));
}

// ---- the skin ------------------------------------------------------------------

export function mount(root, ctx) {
  let m = null;
  let route = { view: "content" };
  let tab = null;
  let gen = 0; // bumped when the documents are read again
  let baseRoute = null; // the last address that was not a sheet
  let sparksDoc = null;
  let view = null; // {update(route)?, leave()?}
  let token = 0;
  const state = {
    q: "",
    series: "",
    sort: "views",
    plannedAll: false,
    unjoinedAll: false,
    inboxAgain: false,
    unjoined: "suggested",
    metric: "views",
  };

  // chrome
  const navLinks = new Map();
  const nav = h(
    "nav",
    { class: "g-nav", "aria-label": "Views" },
    NAV.map(([id, label, ic]) => {
      const a = h("a", { href: href({ view: id }), "data-view": id }, icon(ic, 16), h("span", { class: "g-nav-label" }, label));
      navLinks.set(id, a);
      return a;
    }),
  );
  const mode = h("span", { class: "g-mode" });
  const strip = h("div", { class: "g-strip", "aria-label": "Platforms" });
  const main = h("main", { id: "g-main", class: "g-main", tabindex: "-1" });
  const sheetRoot = h("div", { class: "g-sheet-root" });
  const skip = h("a", { class: "g-skip", href: "#g-main", onclick: (e) => (e.preventDefault(), main.focus()) }, "Skip to content");
  const bar = h(
      "header",
      { class: "g-bar" },
      h(
        "div",
        { class: "g-bar-inner" },
        h(
          "a",
          { class: "g-brand", href: href({ view: "content" }), "aria-label": "Creator portal, Content" },
          h("span", { class: "g-logo", "aria-hidden": "true" }, Array.from({ length: 9 }, () => h("i"))),
          h("span", { class: "g-brand-name" }, "Creator portal"),
        ),
        nav,
        h("div", { class: "g-bar-end" }, healthPill(), mode, refreshButton(ctx.reload), skinSwitch({ label: false }), themeSwitch()),
      ),
      strip,
    );
  root.append(skip, bar, main, sheetRoot);
  // While a sheet is open the page behind it takes no focus or clicks.
  const behind = (on) => {
    for (const el of [skip, bar, main]) el.inert = on;
  };

  function drawChrome() {
    for (const [id, a] of navLinks) a.setAttribute("aria-current", id === tabOf(route) ? "page" : "false");
    mode.textContent = m.writes ? "Writes on" : "Read-only";
    mode.classList.toggle("g-mode-on", m.writes);
    mode.title = m.writes ? "Started with --writes: replies and links can be sent from here" : READ_ONLY;
    drawStrip();
  }

  function inboxBadge() {
    const a = navLinks.get("inbox");
    a.querySelector(".g-badge")?.remove();
    if (!api.inboxRead()) return;
    api.inbox().then((doc) => {
      const n = doc.inbox?.unanswered?.length || 0;
      a.querySelector(".g-badge")?.remove();
      if (n) a.append(h("span", { class: "g-badge", "aria-label": `${n} waiting` }, String(n)));
    });
  }

  // The strip: a table of the platforms that have been read, one row each,
  // most views first, and one column per count, so each count lines up with
  // the same count on every other platform; the total of all of them last. The others follow with
  // their state and when they start.
  function drawStrip() {
    const my = m;
    const live = m.platforms.filter((p) => m.active.includes(p.platform));
    const others = m.platforms.filter((p) => !m.active.includes(p.platform));
    const liveBox = h("div", { class: "g-strip-live" });
    const soon = h("div", { class: "g-strip-soon" });
    strip.replaceChildren(h("div", { class: "g-strip-inner" }, liveBox, soon));
    if (live.length) liveBox.append(stripGrid(live, my));
    if (!others.length) return;
    firstPlanned(m).then((first) => {
      if (my !== m) return;
      soon.append(
        h("span", { class: "g-strip-soon-label" }, "Not read yet"),
        ...others.map((p) =>
          h(
            "span",
            { class: "g-soon", title: `${pname(p.platform)}: ${stateLabel(p.state)}${p.detail ? `. ${p.detail}` : ""}` },
            dot(p.platform, true),
            pname(p.platform),
          ),
        ),
        h("span", { class: "g-soon-note" }, summarizeStarts(first, others)),
      );
    });
  }

  const STRIP_COUNTS = ["views", "likes", "comments"];

  /** The strip's rows, most views first; a platform reporting none after those that do, in their own order. */
  const byViews = (rows) =>
    rows
      .map((r, i) => ({ r, i, v: newestTotal(r.posts, "views").total }))
      .sort((a, b) => (isNum(b.v) ? b.v : -1) - (isNum(a.v) ? a.v : -1) || a.i - b.i)
      .map((x) => x.r);

  /** The strip's table: names and blank counts at once, the counts when reception answers. */
  function stripGrid(live, my) {
    const td = (cls, ...kids) => h("td", { class: cls }, ...kids);
    const nameCell = (label, mark, badge, read) => h("th", { scope: "row", class: "g-ptable-name" }, h("span", { class: "g-strip-name" }, mark, label), badge, h("span", { class: "g-ptable-read-under" }, read));
    const rowFor = (key, label, mark, badge, posts) => {
      const read = () => (posts.length ? readOldest(posts) : DASH);
      const cells = [...STRIP_COUNTS, "followers"].map(() => td("g-ptable-n", DASH));
      const tr = h("tr", { class: key === "all" ? "g-ptable-total" : "" }, nameCell(label, mark, badge, read()), ...cells, td("g-ptable-read", read()));
      return { key, tr, cells, posts };
    };
    const rows = byViews(
      live.map((p) =>
        rowFor(p.platform, pname(p.platform), dot(p.platform), p.state === "ok" ? null : stateBadge(p.state, p.detail), m.posts.filter((x) => x.platform === p.platform)),
      ),
    );
    const total = live.length > 1 ? rowFor("all", "All platforms", null, null, m.posts.filter((x) => live.some((p) => p.platform === x.platform))) : null;
    const head = h("tr", {}, h("th", { scope: "col", class: "g-ptable-name" }, h("span", { class: "cp-sr" }, "Platform")), ...[...STRIP_COUNTS, "followers"].map((c) => h("th", { scope: "col", class: "g-ptable-n" }, cap(c))), h("th", { scope: "col", class: "g-ptable-read" }, "Read"));
    // One time for every row says it once, under the table, instead of on each.
    const times = new Set(rows.map((r) => oldest(r.posts)));
    const same = times.size === 1 && !times.has(null);
    const table = h(
      "table",
      { class: ["g-ptable", same ? "g-ptable-same" : ""] },
      h("caption", { class: "cp-sr" }, "Newest counts on each platform; each post's newest reading, the oldest of them under Read"),
      h("thead", {}, head),
      h("tbody", {}, ...rows.map((r) => r.tr)),
      total ? h("tfoot", {}, total.tr) : null,
    );
    api
      .reception(30)
      .then((r) => {
        if (my !== m) return;
        const fill = (row, fol) => {
          STRIP_COUNTS.forEach((mt, k) => row.cells[k].replaceChildren(count(newestTotal(row.posts, mt).total)));
          const f = row.cells[STRIP_COUNTS.length];
          f.replaceChildren(count(fol?.value));
          if (fol?.at) f.title = `The ${hourLabel(fol.at)} snapshot`;
        };
        for (const row of rows) {
          const x = latest(followersFor(r, row.key)?.values);
          fill(row, x ? { value: x.value, at: r.hours[x.index] } : null);
        }
        if (total) {
          const t = latestTotal(live.map((p) => followersFor(r, p.platform)).filter(Boolean), r.hours);
          fill(total, isNum(t.total) ? { value: t.total, at: t.at } : null);
        }
      })
      .catch(() => {});
    const allPosts = rows.flatMap((r) => r.posts);
    return h("div", { class: "g-ptable-wrap", role: "region", "aria-label": "Counts on each platform", tabindex: "0" }, table, same ? h("p", { class: "g-ptable-note" }, readOldest(allPosts), live.length > 1 ? ", every platform above" : "") : null);
  }

  function summarizeStarts(first, others) {
    const days = [...new Set(others.map((p) => first.get(p.platform)).filter(Boolean))];
    const states = [...new Set(others.map((p) => stateLabel(p.state).toLowerCase()))];
    const s = states.join(", ");
    const who = `${plural(others.length, "platform")} ${s}`;
    if (days.length === 1 && others.every((p) => first.has(p.platform))) return `${who} · first posts planned ${shortDate(days[0])}`;
    return who;
  }

  // ---- render -------------------------------------------------------------------

  function render(r, model) {
    const dataChanged = model !== m;
    if (dataChanged) {
      gen++;
      sparksDoc = null;
    }
    m = model;
    route = r;
    const isSheet = r.view === "design" || r.view === "post";
    if (!isSheet) baseRoute = r;
    // A design or a post opens over the view it was opened from.
    const t = isSheet ? tab || tabOf(r) : r.view;
    drawChromeIfNeeded(dataChanged);
    if (t !== tab || dataChanged || !view?.update) {
      const scroll = t === tab ? window.scrollY : 0;
      tab = t;
      token++;
      view?.leave?.();
      view = null;
      const v = h("div", { class: "g-view", "data-view": t });
      main.replaceChildren(v);
      view = ({ content, calendar, reception, divoom, playlists, people, inbox })[t](v, isSheet ? baseRoute || { view: t } : r, token) || null;
      window.scrollTo({ top: scroll });
    } else if (!isSheet) {
      view.update(r);
    }
    for (const [id, a] of navLinks) a.setAttribute("aria-current", id === t ? "page" : "false");
    if (r.view === "design") openDesign(r.slug);
    else if (r.view === "post") openPost(r.platform, r.id, r.comment);
    else closeSheet();
  }

  let chromeFor = null;
  function drawChromeIfNeeded(changed) {
    if (changed || chromeFor !== m) {
      chromeFor = m;
      drawChrome();
    }
    inboxBadge();
  }

  // ---- Playlists -------------------------------------------------------------------

  function playlists(v) {
    v.append(pageHead("Playlists", "Each playlist and custom page played the way the panel plays it, with what its posts have gathered and how big each cut between designs is."));
    const body = h("div", { class: "g-pl" });
    v.append(body);
    return { leave: playlistsView(body, m) };
  }

  // ---- Divoom ----------------------------------------------------------------------

  function divoom(v) {
    v.append(pageHead("Divoom", "Comments waiting for your answer and your messages when this copy carries them, your level, points and today's missions, and the gallery's running contest, as the hourly snapshot last read them."));
    const body = h("div", { class: "g-dv" });
    v.append(body);
    return { leave: divoomView(body) };
  }

  // ---- People ----------------------------------------------------------------------

  function people(v) {
    v.append(pageHead("People", "Who comments on your posts and who follows you, one line a person, as each was last read."));
    const body = h("div", { class: "g-people" });
    v.append(body);
    return { leave: peopleView(body, m) };
  }

  // ---- Content ---------------------------------------------------------------------

  function content(v, r, my) {
    const posted = m.live;
    const today = todayYmd();
    const planned = m.designs
      .filter((d) => !d.posts.length && (d.planned || []).some((x) => x >= today))
      .map((d) => ({ d, next: d.planned.filter((x) => x >= today).sort()[0] }))
      .sort((a, b) => a.next.localeCompare(b.next) || a.d.title.localeCompare(b.d.title));
    const platformsUsed = m.active.length;
    v.append(
      pageHead(
        "Content",
        [
          `${plural(posted.length, "design")} with posts on ${plural(platformsUsed, "platform")}`,
          planned.length ? `${planned.length} more planned` : null,
          m.designs.length - posted.length - planned.length ? `${m.designs.length - posted.length - planned.length} drawn and not planned` : null,
        ]
          .filter(Boolean)
          .join(", ") + ". Every number shows when it was read.",
      ),
    );

    const seriesList = [...new Map(posted.filter((d) => d.series).map((d) => [d.series, d.series_title || d.series])).entries()];
    const search = h("input", { type: "search", placeholder: "Search every design", "aria-label": "Search designs", value: state.q });
    const sort = h(
      "select",
      { "aria-label": "Sort posted designs" },
      [
        ["views", "Most viewed"],
        ["likes", "Most liked"],
        ["newest", "Newest"],
        ["title", "A to Z"],
      ].map(([val, t]) => h("option", { value: val, selected: val === state.sort || undefined }, t)),
    );
    const chips = h("div", { class: "g-chips", role: "group", "aria-label": "Series" });
    const chip = (id, label) =>
      h(
        "button",
        {
          type: "button",
          class: "g-chip",
          "aria-pressed": String(state.series === id),
          onclick: (e) => {
            state.series = id;
            for (const c of chips.children) c.setAttribute("aria-pressed", String(c === e.currentTarget));
            draw();
          },
        },
        label,
      );
    chips.append(chip("", "All series"), ...seriesList.map(([id, t]) => chip(id, t)));
    v.append(h("div", { class: "g-toolbar" }, h("div", { class: "g-search" }, icon("search", 16), search), chips, h("div", { class: "g-toolbar-end" }, sort)));

    const postedHead = h("h2", { class: "g-section-title" });
    const postedGrid = h("div", { class: "g-grid" });
    const empty = h("p", { class: "g-empty", hidden: true });
    const plannedSec = h("section", { class: "g-section", "aria-label": "Planned" });
    v.append(h("section", { class: "g-section", "aria-label": "Posted" }, postedHead, postedGrid, empty), plannedSec);

    let sparks = sparksDoc;
    const draw = () => {
      const q = state.q.trim().toLowerCase();
      const match = (d) => !q || [d.title, d.slug, d.series_title || ""].some((x) => x.toLowerCase().includes(q));
      let list;
      if (q) {
        list = m.designs.filter(match).sort((a, b) => (b.posts.length > 0) - (a.posts.length > 0) || a.title.localeCompare(b.title));
        postedHead.replaceChildren(`Designs matching “${state.q.trim()}”`, h("span", { class: "g-count" }, String(list.length)));
        list = list.slice(0, 120);
        plannedSec.hidden = true;
      } else {
        list = posted.filter((d) => !state.series || d.series === state.series);
        const key = {
          views: (d) => sum(d.posts, "views") ?? -1,
          likes: (d) => sum(d.posts, "likes") ?? -1,
          newest: (d) => Math.max(0, ...d.posts.map((p) => +new Date(p.published_at || 0))),
        }[state.sort];
        list.sort((a, b) => (key ? key(b) - key(a) : 0) || a.title.localeCompare(b.title));
        postedHead.replaceChildren("Posted", h("span", { class: "g-count" }, String(list.length)));
        plannedSec.hidden = false;
      }
      postedGrid.replaceChildren(...list.map((d) => tile(d, sparks)));
      empty.hidden = list.length > 0;
      empty.textContent = q ? "No design matches." : "No posts stored yet. Press Refresh, or wait for the hourly snapshot.";
    };
    search.addEventListener("input", () => {
      state.q = search.value;
      draw();
    });
    sort.addEventListener("change", () => {
      state.sort = sort.value;
      draw();
    });

    const drawPlanned = () => {
      const shown = state.plannedAll ? planned : planned.slice(0, 12);
      const more =
        planned.length > 12
          ? h(
              "button",
              {
                type: "button",
                class: "g-btn",
                onclick: () => {
                  state.plannedAll = !state.plannedAll;
                  drawPlanned();
                },
              },
              state.plannedAll ? "Show the next 12" : `Show all ${planned.length}`,
            )
          : null;
      plannedSec.replaceChildren(
        h(
          "div",
          { class: "g-section-head" },
          h("div", {}, h("h2", { class: "g-section-title" }, "Coming up", h("span", { class: "g-count" }, String(planned.length))), h("p", { class: "g-lede g-small" }, "Designs the calendar plans and no post has carried yet, soonest first.")),
          more,
        ),
        planned.length ? h("div", { class: "g-grid g-grid-small" }, shown.map(({ d, next }) => plannedTile(d, next))) : h("p", { class: "g-empty" }, "Nothing is planned from today on."),
      );
    };
    draw();
    drawPlanned();
    unjoinedSection(v);

    if (!sparks)
      api
        .sparks(7)
        .then((s) => {
          if (my !== token) return;
          sparks = sparksDoc = s;
          draw();
          v.querySelectorAll("[data-spark-post]").forEach((slot) => fillPostSpark(slot, s));
        })
        .catch(() => {});
    return { update() {} };
  }

  function tile(d, sparks) {
    const plats = [...new Set(d.posts.map((p) => p.platform))];
    const hasFace = m.artOf(d.slug).includes("face") && m.artOf(d.slug).includes("art");
    const frame = h(
      "div",
      { class: "g-art" },
      artImg(m, d.slug, { alt: "", hoverFace: true }),
      h("span", { class: "g-pill g-pill-top" }, plural(d.posts.length, "post")),
      hasFace ? h("span", { class: "g-pill g-pill-flag" }, icon("clock", 12), "Clock face") : null,
    );
    const views = sum(d.posts, "views");
    const meta = h(
      "div",
      { class: "g-tile-meta" },
      h("div", { class: "g-tile-title" }, h("h3", {}, d.title), h("span", { class: "g-dots", title: plats.map(pname).join(", ") }, plats.map((p) => dot(p)))),
      h("p", { class: "g-tile-series" }, d.series_title || "No series"),
      h(
        "div",
        { class: "g-nums" },
        stat("eye", views, "views, every post of it"),
        stat("heart", sum(d.posts, "likes"), "likes, every post of it"),
        stat("comment", sum(d.posts, "comments"), "comments, every post of it"),
      ),
      h("div", { class: "g-tile-foot" }, readOldest(d.posts), designSpark(d, sparks)),
    );
    return h("a", { class: "g-tile", href: href({ view: "design", slug: d.slug }), "aria-label": `${d.title}: ${plural(d.posts.length, "post")}, ${count(views)} views` }, frame, meta);
  }

  function designSpark(d, sparks) {
    if (!sparks) return h("span", { class: "g-spark-slot" });
    const arrays = d.posts.map((p) => sparks.posts?.[`${p.platform}:${p.id}`]?.views || []);
    const values = sumSeries(arrays);
    if (!values.some(isNum)) return h("span", { class: "g-spark-slot" });
    return h("span", { class: "g-spark-slot", title: "Views at each stored hour, last 7 days; dashed across hours with no snapshot" }, sparkline(values, { color: pcolor(d.posts[0].platform), width: 72, height: 20, every: paceOfAll(d.posts) }));
  }

  function postSpark(p) {
    const slot = h("span", { class: "g-spark-slot", "data-spark-post": `${p.platform}|${p.id}` });
    if (sparksDoc) fillPostSpark(slot, sparksDoc);
    return slot;
  }

  function fillPostSpark(slot, sparks) {
    const [platform, id] = slot.dataset.sparkPost.split("|");
    const values = sparks.posts?.[`${platform}:${id}`]?.views || [];
    slot.replaceChildren();
    if (values.some(isNum)) {
      slot.title = "Views at each stored hour, last 7 days; dashed across hours with no snapshot";
      slot.append(sparkline(values, { color: pcolor(platform), width: 72, height: 20, every: paceOf(platform) }));
    }
  }

  function plannedTile(d, next) {
    return h(
      "a",
      { class: "g-tile g-tile-planned", href: href({ view: "design", slug: d.slug }), "aria-label": `${d.title}: planned ${shortDate(next)}` },
      h("div", { class: "g-art" }, artImg(m, d.slug, { alt: "", hoverFace: true }), h("span", { class: "g-pill g-pill-top g-pill-soft" }, `Planned ${shortDate(next)}`)),
      h("div", { class: "g-tile-meta" }, h("div", { class: "g-tile-title" }, h("h3", {}, d.title)), h("p", { class: "g-tile-series" }, d.series_title || "No series")),
    );
  }

  function unjoinedSection(v) {
    const un = m.unjoined;
    if (!un.length) return;
    const sug = m.suggested;
    const sec = h("section", { class: "g-section g-unjoined", "aria-labelledby": "g-unjoined-h" });
    const opts = [
      ["suggested", `Suggested ${sug.length}`],
      ["none", `No match ${un.length - sug.length}`],
      ["all", `All ${un.length}`],
    ];
    if (!sug.length && state.unjoined === "suggested") state.unjoined = "all";
    const seg = h("div", { class: "g-seg", role: "group", "aria-label": "Show" });
    const grid = h("div", { class: "g-grid g-grid-small" });
    const more = h("div", { class: "g-more-row" });
    const draw = () => {
      const isSug = (p) => sug.includes(p);
      const list = un
        .filter((p) => state.unjoined === "all" || (state.unjoined === "suggested") === isSug(p))
        .sort((a, b) => (b.published_at || "").localeCompare(a.published_at || ""));
      const shown = state.unjoinedAll ? list : list.slice(0, 20);
      grid.replaceChildren(...shown.map(unjoinedCard));
      more.replaceChildren();
      if (list.length > 20)
        more.append(
          h(
            "button",
            {
              type: "button",
              class: "g-btn",
              onclick: () => {
                state.unjoinedAll = !state.unjoinedAll;
                draw();
              },
            },
            state.unjoinedAll ? "Show the newest 20" : `Show all ${list.length}`,
          ),
        );
    };
    for (const [id, label] of opts) {
      seg.append(
        h(
          "button",
          {
            type: "button",
            "aria-pressed": String(state.unjoined === id),
            onclick: (e) => {
              state.unjoined = id;
              for (const x of seg.children) x.setAttribute("aria-pressed", String(x === e.currentTarget));
              draw();
            },
          },
          label,
        ),
      );
    }
    append(sec, [
      h(
        "div",
        { class: "g-section-head" },
        h(
          "div",
          {},
          h("h2", { class: "g-section-title", id: "g-unjoined-h" }, "Not linked to a design", h("span", { class: "g-count" }, String(un.length))),
          h(
            "p",
            { class: "g-lede g-small" },
            `No ledger, calendar or link names these posts, so their numbers count under no design. ${sug.length} have a title that is exactly a design's: the portal suggests it, and you confirm.`,
          ),
        ),
        h("div", { class: "g-section-tools" }, seg, sug.length && m.writes ? linkAllButton(m, ctx.reload) : null),
      ),
      m.writes ? null : h("div", { class: "g-note" }, icon("lock", 15), h("span", {}, READ_ONLY)),
      grid,
      more,
    ]);
    v.append(sec);
    draw();
  }

  function unjoinedCard(p) {
    const a = m.postArt(p);
    const frame = h(
      "a",
      { class: ["g-art", a?.suggested ? "g-art-suggested" : ""], href: href({ view: "post", platform: p.platform, id: p.id }), "aria-label": `${p.title || p.id}: open the post` },
      artImg(m, a?.slug, { variant: a?.variant || "art", alt: "", label: "No design" }),
      a?.suggested ? h("span", { class: "g-pill g-pill-flag g-on" }, icon("sparkle", 12), "Suggested") : null,
    );
    return h(
      "article",
      { class: "g-tile g-tile-mini" },
      frame,
      h(
        "div",
        { class: "g-tile-meta" },
        h("div", { class: "g-tile-title" }, h("h3", {}, h("a", { href: href({ view: "post", platform: p.platform, id: p.id }) }, p.title || p.id)), h("span", { class: "g-dots", title: pname(p.platform) }, dot(p.platform))),
        h("p", { class: "g-tile-series" }, p.published_at ? `Published ${when(p.published_at)}` : "Not published"),
        h("div", { class: "g-nums" }, stat("eye", p.counts?.views, "views"), stat("heart", p.counts?.likes, "likes"), stat("comment", p.counts?.comments, "comments")),
        h("div", { class: "g-tile-foot" }, readAt(p.as_of, { every: paceOf(p.platform) }), postSpark(p)),
        h(
          "div",
          { class: "g-suggest" },
          p.suggested && m.design(p.suggested)
            ? h("span", { class: "g-suggest-text" }, h("span", { class: "g-muted" }, "Suggests "), h("a", { href: href({ view: "design", slug: p.suggested }) }, m.titleOf(p.suggested)))
            : h("span", { class: "g-muted" }, "No design has this title"),
        ),
        m.writes ? linkForm(m, p, ctx.reload) : null,
      ),
    );
  }

  // ---- the sheet: a design or a post over the page ------------------------------------

  let sheetKey = null;
  let lastFocus = null;
  const back = () => go(baseRoute || { view: "content" });

  function closeSheet() {
    if (!sheetKey) return;
    sheetKey = null;
    sheetRoot.classList.remove("g-open");
    document.documentElement.classList.remove("g-locked");
    behind(false);
    setTimeout(() => {
      if (!sheetKey) sheetRoot.replaceChildren();
    }, 260);
    if (lastFocus?.isConnected) lastFocus.focus({ preventScroll: true });
    lastFocus = null;
  }

  function sheetShell(key, { eyebrow, title }, body) {
    if (!sheetKey) lastFocus = document.activeElement;
    sheetKey = key;
    const close = h("button", { type: "button", class: "g-btn g-icon-only g-ghost", "aria-label": "Close", onclick: back }, icon("x", 18));
    const panel = h(
      "div",
      { class: "g-sheet", role: "dialog", "aria-modal": "true", "aria-labelledby": "g-sheet-title" },
      h("header", { class: "g-sheet-head" }, h("div", {}, h("p", { class: "g-eyebrow" }, eyebrow), h("h2", { id: "g-sheet-title" }, title)), close),
      h("div", { class: "g-sheet-scroll" }, body),
    );
    sheetRoot.replaceChildren(h("div", { class: "g-sheet-backdrop", onclick: back }), panel);
    document.documentElement.classList.add("g-locked");
    behind(true);
    requestAnimationFrame(() => {
      sheetRoot.classList.add("g-open");
      close.focus({ preventScroll: true });
    });
    return panel;
  }

  function openDesign(slug, focus, comment) {
    const key = `design:${slug}:${focus || ""}:${comment || ""}:${gen}`;
    if (sheetKey === key) return;
    const d = m.design(slug);
    if (!d) {
      sheetShell(key, { eyebrow: "Design", title: slug }, h("p", { class: "g-empty" }, "No design has this name in the plan or the ledger."));
      return;
    }
    const variants = m.artOf(slug);
    const big = h("figure", { class: "g-sheet-big" }, artImg(m, slug, { alt: `${d.title}, the drawing`, eager: true, label: "No art yet" }));
    const pick = h("div", { class: "g-variants", role: "group", "aria-label": "Preview" });
    for (const [k, label] of [
      ["art", "Art"],
      ["face", "Clock face"],
    ]) {
      if (!variants.includes(k)) continue;
      pick.append(
        h(
          "button",
          {
            type: "button",
            class: "g-variant",
            "aria-pressed": String(k === (variants.includes("art") ? "art" : variants[0])),
            onclick: (e) => {
              big.replaceChildren(artImg(m, slug, { variant: k, alt: `${d.title}, ${label.toLowerCase()}`, eager: true }));
              for (const x of pick.children) x.setAttribute("aria-pressed", String(x === e.currentTarget));
            },
          },
          artImg(m, slug, { variant: k, alt: "" }),
          h("span", {}, label),
        ),
      );
    }
    const posts = [...d.posts].sort((x, y) => (x.published_at || "").localeCompare(y.published_at || ""));
    const totals = posts.length
      ? h(
          "div",
          { class: "g-totals" },
          ["views", "likes", "comments"].map((mt) => h("div", { class: "g-total" }, h("span", { class: "g-total-label" }, `${cap(mt)}, every post`), h("span", { class: "g-total-n" }, num(sum(posts, mt))))),
          h("div", { class: "g-total-read" }, readOldest(posts, { prefix: "oldest " })),
        )
      : null;
    const facts = h(
      "dl",
      { class: "g-facts" },
      h("div", {}, h("dt", {}, "Series"), h("dd", {}, d.series_title || "None")),
      h("div", {}, h("dt", {}, "Planned"), h("dd", {}, d.planned?.length ? d.planned.map(shortDate).join(", ") : "Not in the calendar")),
      h("div", {}, h("dt", {}, "Posts"), h("dd", {}, String(d.posts.length))),
      h("div", {}, h("dt", {}, "Slug"), h("dd", {}, h("code", {}, d.slug))),
    );
    const blocks = posts.map((p) => postBlock(p, focus && `${p.platform}:${p.id}` === focus, comment));
    const panel = sheetShell(
      key,
      { eyebrow: d.series_title || "Design", title: d.title },
      h(
        "div",
        {},
        h("div", { class: "g-sheet-top" }, big, h("div", { class: "g-sheet-side" }, facts, pick.childElementCount > 1 ? pick : null, totals)),
        h("h3", { class: "g-sheet-h" }, posts.length ? "Every post of it" : "No post of it yet"),
        posts.length ? null : h("p", { class: "g-muted" }, d.planned?.length ? `Planned for ${d.planned.map(shortDate).join(", ")}.` : "It is drawn and not in the calendar."),
        blocks,
      ),
    );
    const focused = panel.querySelector(".g-post-focus");
    if (focused) requestAnimationFrame(() => focused.scrollIntoView({ block: "start" }));
  }

  function openPost(platform, id, comment) {
    const p = m.post(platform, id);
    if (p?.design) return openDesign(p.design, `${platform}:${id}`, comment);
    const key = `post:${platform}:${id}:${comment || ""}:${gen}`;
    if (sheetKey === key) return;
    if (!p) {
      sheetShell(key, { eyebrow: pname(platform), title: id }, h("p", { class: "g-empty" }, "No stored post has this id. It may not have been read yet."));
      return;
    }
    const a = m.postArt(p);
    sheetShell(
      key,
      { eyebrow: `${pname(platform)} · not linked to a design`, title: p.title || p.id },
      h(
        "div",
        {},
        h(
          "div",
          { class: "g-sheet-top" },
          h("figure", { class: ["g-sheet-big", a?.suggested ? "g-art-suggested" : ""] }, artImg(m, a?.slug, { variant: a?.variant || "art", alt: a ? `${m.titleOf(a.slug)}, the suggested design` : "", eager: true, label: "No design" })),
          h(
            "div",
            { class: "g-sheet-side" },
            a?.suggested
              ? h("p", { class: "g-suggest-big" }, icon("sparkle", 14), "Its title is exactly the design ", h("a", { href: href({ view: "design", slug: a.slug }) }, m.titleOf(a.slug)), ". The art shown is that design's; the post is not linked until you confirm.")
              : h("p", { class: "g-muted" }, "No design has this title, and no ledger, calendar or link names this post."),
            m.writes ? linkForm(m, p, ctx.reload) : h("div", { class: "g-note" }, icon("lock", 15), h("span", {}, READ_ONLY)),
          ),
        ),
        h("h3", { class: "g-sheet-h" }, "The post"),
        postBlock(p, true, comment),
      ),
    );
  }

  /** focus: the post the address names, whose comments are shown; the others link to theirs. */
  function postBlock(p, focus, comment) {
    const charts = h("div", { class: "g-post-charts" });
    const block = h(
      "article",
      { class: ["g-post", focus ? "g-post-focus" : ""] },
      h(
        "header",
        { class: "g-post-head" },
        platformTag(p.platform),
        p.variant ? h("span", { class: "g-tag" }, p.variant === "face" ? "Clock face" : "Art") : null,
        p.joined_by ? h("span", { class: "g-tag g-tag-soft", title: "What joins this post to its design" }, `joined by ${p.joined_by}`) : null,
        h("span", { class: "g-post-when" }, p.published_at ? `Published ${when(p.published_at)}` : "Not published"),
        p.title ? h("span", { class: "g-post-title" }, p.title) : null,
      ),
      h(
        "div",
        { class: "g-metrics" },
        METRICS.map((mt) =>
          h(
            "div",
            { class: ["g-metric", isNum(p.counts?.[mt]) ? "" : "g-metric-none"] },
            h("span", { class: "g-metric-label" }, cap(mt)),
            h("span", { class: "g-metric-value" }, num(p.counts?.[mt])),
            isNum(p.counts?.[mt]) ? null : h("span", { class: "g-metric-note" }, "not reported"),
          ),
        ),
      ),
      h("p", { class: "g-post-read" }, readAt(p.as_of, { every: paceOf(p.platform) })),
      focus ? threadSection(m, p, { comment }) : h("p", { class: "g-post-read" }, threadLink(m, href, p.platform, p.id, null, "Comments on this post")),
      charts,
    );
    requestAnimationFrame(() => historyCharts(charts, p, { compactAxis: true, height: 160 }));
    return block;
  }

  // ---- Calendar --------------------------------------------------------------------

  function calendar(v, r, my) {
    const cal = { day: r.date || todayYmd() };
    v.append(pageHead("Calendar", "Each planned post against what went out."));
    const title = h("h2", { class: "g-month-title", "aria-live": "polite" });
    const monthOf = (ymd) => `${ymd.slice(0, 7)}-01`;
    const prev = h("button", { type: "button", class: "g-btn g-icon-only", "aria-label": "Previous month", onclick: () => go({ view: "calendar", date: addMonths(monthOf(cal.day), -1) }) }, icon("left", 18));
    const next = h("button", { type: "button", class: "g-btn g-icon-only", "aria-label": "Next month", onclick: () => go({ view: "calendar", date: addMonths(monthOf(cal.day), 1) }) }, icon("right", 18));
    const todayBtn = h("button", { type: "button", class: "g-btn", onclick: () => go({ view: "calendar", date: todayYmd() }) }, "Today");
    const keys = h(
      "div",
      { class: "g-legend" },
      Object.values(SLOT).map(([label, tone, ic]) => h("span", { class: `g-key g-tone-${tone}` }, icon(ic, 13), label)),
    );
    const notice = h("p", { class: "g-cal-notice" });
    v.append(h("div", { class: "g-toolbar g-cal-bar" }, h("div", { class: "g-cal-nav" }, prev, title, next, todayBtn), keys), notice);
    const grid = h("div", { class: "g-cal-grid", role: "grid", "aria-label": "Month" });
    const side = h("aside", { class: "g-day-panel", "aria-live": "polite" });
    v.append(h("div", { class: "g-cal-wrap" }, h("div", { class: "g-cal-main" }, grid), side));

    let loaded = null; // {byDay, tz}
    async function draw() {
      const month = monthOf(cal.day);
      const first = new Date(`${month}T12:00:00`);
      title.textContent = first.toLocaleDateString(undefined, { month: "long", year: "numeric" });
      const start = addDays(month, -first.getDay());
      const end = new Date(first.getFullYear(), first.getMonth() + 1, 0);
      const weeks = Math.ceil((end.getDate() + first.getDay()) / 7);
      if (!loaded) {
        grid.replaceChildren(h("p", { class: "g-muted" }, "Reading the plan…"));
        let doc;
        try {
          doc = await wholePlan();
        } catch (e) {
          grid.replaceChildren(failed("The calendar", e));
          return;
        }
        if (my !== token) return;
        const byDay = new Map();
        for (const x of calendarSlots(doc)) {
          if (!x.day) continue;
          if (!byDay.has(x.day)) byDay.set(x.day, []);
          byDay.get(x.day).push(x);
        }
        for (const list of byDay.values()) list.sort((a, b) => (a.time || "").localeCompare(b.time || ""));
        loaded = { byDay, tz: doc.timezone, checked: doc.checked || {}, schedulerChecked: doc.scheduler_checked };
        firstPlanned(m).then((fp) => {
          if (my !== token) return;
          const waiting = m.platforms.filter((p) => !m.active.includes(p.platform));
          notice.replaceChildren();
          append(notice, [
            h("span", {}, `Times in ${(doc.timezone || "local time").replace(/_/g, " ")}. `),
            waiting.length ? h("span", {}, `${waiting.map((p) => pname(p.platform)).join(", ")}: not read yet; ${summarizeFirst(fp, waiting)}.`) : null,
          ]);
        });
      }
      drawMonth(start, weeks, month);
      drawDay();
    }
    const summarizeFirst = (fp, ps) => {
      const days = [...new Set(ps.map((p) => fp.get(p.platform)).filter(Boolean))];
      if (days.length === 1 && ps.every((p) => fp.has(p.platform))) return `the plan starts them on ${shortDate(days[0])}`;
      return ps.map((p) => `${pname(p.platform)} ${startsText(fp, p.platform)}`).join("; ");
    };
    function drawMonth(start, weeks, month) {
      const { byDay } = loaded;
      const today = todayYmd();
      const head = [];
      for (let i = 0; i < 7; i++) head.push(h("div", { class: "g-wd", role: "columnheader" }, new Date(`${addDays(start, i)}T12:00:00`).toLocaleDateString(undefined, { weekday: "short" })));
      const rows = [];
      for (let w = 0; w < weeks; w++) {
        const cells = [];
        for (let i = 0; i < 7; i++) {
          const k = addDays(start, w * 7 + i);
          const d = new Date(`${k}T12:00:00`);
          const items = byDay.get(k) || [];
          const cell = h("button", {
            type: "button",
            role: "gridcell",
            class: ["g-day", k.slice(0, 7) === month.slice(0, 7) ? "" : "g-day-out", k === today ? "g-today" : "", k === cal.day ? "g-sel" : "", items.length ? "g-has" : ""],
            "aria-label": `${d.toLocaleDateString(undefined, { weekday: "long", month: "long", day: "numeric" })}: ${items.length ? plural(items.length, "post") : "nothing planned"}`,
            "aria-pressed": String(k === cal.day),
            onclick: () => go({ view: "calendar", date: k }),
          });
          cell.append(h("span", { class: "g-day-n" }, String(d.getDate())));
          if (items.length) {
            // Drawn ones first: two blank squares would stand for the day.
            const drawn = (slug) => Number(m.artOf(slug).length > 0);
            const designs = [...new Map(items.map((x) => [entryKey(x.e), x.e.design])).values()].sort((a, b) => drawn(b) - drawn(a));
            const tally = {};
            for (const x of items) tally[x.sl.state] = (tally[x.sl.state] || 0) + 1;
            cell.append(
              h(
                "div",
                { class: "g-day-art" },
                designs.slice(0, 2).map((slug) => artImg(m, slug, { alt: "", label: "" })),
                designs.length > 2 ? h("span", { class: "g-more" }, `+${designs.length - 2}`) : null,
              ),
              h(
                "div",
                { class: "g-day-foot" },
                h("span", { class: "g-day-dots" }, items.slice(0, 10).map((x) => dot(x.sl.platform, x.sl.state !== "out"))),
                h(
                  "span",
                  { class: ["g-day-tally", tally.failed ? "g-tone-serious" : tally.unconfirmed || tally.missed || tally.due ? "g-tone-warning" : ""] },
                  Object.entries(tally)
                    .map(([st, n]) => `${n} ${(SLOT[st] || [st])[0].toLowerCase()}`)
                    .join(" · "),
                ),
              ),
            );
          }
          cells.push(cell);
        }
        rows.push(h("div", { class: "g-cal-row", role: "row" }, cells));
      }
      grid.replaceChildren(h("div", { class: "g-cal-head", role: "row" }, head), ...rows);
    }
    function drawDay() {
      const k = cal.day;
      const items = loaded.byDay.get(k) || [];
      const d = new Date(`${k}T12:00:00`);
      side.replaceChildren(
        h("p", { class: "g-eyebrow" }, d.toLocaleDateString(undefined, { weekday: "long" })),
        h("h2", { class: "g-day-title" }, d.toLocaleDateString(undefined, { month: "long", day: "numeric", year: "numeric" })),
        checkedLine(loaded),
      );
      if (!items.length) {
        side.append(h("p", { class: "g-muted" }, "No post on this day, planned or out."));
        const nextDay = [...loaded.byDay.keys()].sort().find((x) => x > k);
        if (nextDay) side.append(h("button", { type: "button", class: "g-btn", onclick: () => go({ view: "calendar", date: nextDay }) }, `Next: ${shortDate(nextDay)}`, icon("right", 15)));
        return;
      }
      const groups = new Map();
      for (const x of items) {
        const key = entryKey(x.e);
        if (!groups.has(key)) groups.set(key, { e: x.e, slots: [] });
        groups.get(key).slots.push(x);
      }
      for (const { e, slots } of groups.values()) {
        side.append(
          h(
            "article",
            { class: "g-day-entry" },
            h(
              "a",
              { class: "g-day-entry-head", href: href(entryRoute(e)) },
              h("span", { class: "g-day-entry-art" }, artImg(m, e.design, { alt: "", label: "" })),
              h("span", {}, h("strong", {}, e.title), h("span", { class: "g-muted g-small g-block" }, e.series_title || (e.design ? "No series" : "Not linked to a design"))),
            ),
            h(
              "ul",
              { class: "g-slots" },
              slots.map(({ e: from, sl, day, time }) => {
                const [label, tone, ic] = SLOT[sl.state] || [sl.state, "neutral", "clock"];
                const off = sl.off_by_minutes;
                return h(
                  "li",
                  { class: "g-slot" },
                  h("span", { class: "g-slot-time" }, time ? localTime(`${day}T${time}`) : ""),
                  h("span", { class: "g-slot-plat" }, dot(sl.platform, sl.state !== "out"), pname(sl.platform)),
                  h("span", { class: `g-state g-tone-${tone}` }, icon(ic, 13), label),
                  sl.post
                    ? h(
                        "span",
                        { class: "g-slot-post" },
                        from.unplanned ? "Not on the plan · " : "",
                        isNum(off) && Math.abs(off) >= 5 ? `${Math.abs(off)} min ${off > 0 ? "late" : "early"} · ` : "",
                        icon("eye", 13),
                        num(sl.post.counts?.views),
                        " views ",
                        readAt(sl.post.as_of, { every: paceOf(sl.post.platform) }),
                      )
                    : null,
                  sl.state === "out" && sl.url ? h("span", { class: "g-slot-seen" }, h("a", { href: sl.url, target: "_blank", rel: "noopener" }, `Open on ${pname(sl.platform)}`), sl.seen_at && !sl.post ? ` · found ${when(sl.seen_at)}${sl.seen_by === "scheduler" ? " by the scheduler" : ""}` : "") : null,
                  sl.state === "out" && !sl.url && sl.seen_at ? h("span", { class: "g-slot-seen" }, `Found ${when(sl.seen_at)}`) : null,
                  sl.reason ? h("span", { class: "g-slot-reason" }, sl.reason) : null,
                  sl.error ? h("span", { class: "g-slot-reason" }, `The scheduler said: ${sl.error}`) : null,
                  sl.perhaps ? h("span", { class: "g-slot-post" }, `Perhaps “${sl.perhaps.title || sl.perhaps.id}”, published ${when(sl.perhaps.published_at)}`) : null,
                  sl.caption ? h("span", { class: "g-slot-caption" }, sl.caption) : null,
                );
              }),
            ),
          ),
        );
      }
    }
    draw();
    return {
      update(r2) {
        cal.day = r2.date || todayYmd();
        draw();
      },
    };
  }
  // When each source last looked for posts, so a day's ticks can be trusted
  // or waited on: each platform's newest snapshot, and the scheduler's records.
  function checkedLine(l) {
    // Platforms read at the same time share one time.
    const byTime = new Map();
    for (const p of PLATFORMS.filter((x) => l.checked?.[x])) {
      const t = when(l.checked[p]);
      byTime.set(t, [...(byTime.get(t) || []), pname(p)]);
    }
    const parts = [...byTime].map(([t, names]) => `${names.join(", ")} ${t}`);
    if (l.schedulerChecked) parts.push(`the scheduler ${when(l.schedulerChecked)}`);
    return parts.length ? h("p", { class: "g-cal-checked" }, `Last checked: ${parts.join(" · ")}`) : null;
  }
  const addMonths = (ymd, n) => {
    const d = new Date(`${ymd}T12:00:00`);
    return isoDate(new Date(d.getFullYear(), d.getMonth() + n, 1, 12));
  };

  // ---- Reception -------------------------------------------------------------------

  function reception(v, r, my) {
    const days = r.days || 30;
    const metric = state.metric;
    const seg = (label, opts, cur, onPick) =>
      h(
        "div",
        { class: "g-seg", role: "group", "aria-label": label },
        opts.map(([val, t]) => h("button", { type: "button", "aria-pressed": String(cur === val), onclick: () => onPick(val) }, t)),
      );
    v.append(pageHead("Reception", "How posts are received over time, from the hourly snapshots. A missing hour stays missing."));
    const note = h("p", { class: "g-filter-note" });
    v.append(
      h(
        "div",
        { class: "g-toolbar g-filters" },
        h(
          "div",
          { class: "g-filter" },
          h("span", { class: "g-filter-label" }, "Range"),
          seg(
            "Range",
            [
              [7, "7 days"],
              [30, "30 days"],
              [90, "90 days"],
            ],
            days,
            (d) => go({ view: "reception", days: d }),
          ),
        ),
        h(
          "div",
          { class: "g-filter" },
          h("span", { class: "g-filter-label" }, "Measure"),
          seg(
            "Measure",
            METRICS.map((mt) => [mt, cap(mt)]),
            metric,
            (mt) => {
              state.metric = mt;
              rebuild();
            },
          ),
        ),
        note,
      ),
    );
    const body = h("div", { class: "g-rec" }, h("p", { class: "g-muted" }, "Reading the stored hours…"));
    v.append(body);
    Promise.all([api.reception(days), firstPlanned(m)])
      .then(([rec, fp]) => {
        if (my !== token) return;
        body.replaceChildren();
        note.replaceChildren(icon("clock", 13), historyNote(rec));
        drawReception(body, rec, metric, fp);
        websiteSection(body, days, () => my === token);
        affiliateSection(body, days, () => my === token);
      })
      .catch((e) => my === token && body.replaceChildren(failed("Reception", e)));
    return {
      update(r2) {
        if ((r2.days || 30) !== days) rebuild();
      },
    };
  }

  function drawReception(root, r, metric, fp) {
    const withData = PLATFORMS.filter((p) => (lineFor(r, metric, p)?.values || []).some(isNum));
    const statusOf = (p) => (r.status || []).find((x) => x.platform === p) || m.stateOf(p);
    // The headline and its tiles add up every platform, each post's newest
    // reading; the strip above and the chart below show each platform.
    const named = platformsNamed;
    const counted = (mt) => [...new Set(m.posts.filter((p) => isNum(p.counts?.[mt])).map((p) => p.platform))];
    const newest = newestTotal(m.posts, metric);
    const heroKeys = counted(metric);
    const heroLine = sumLine(r.platform_totals?.[metric]);
    const lv = heroLine ? latest(heroLine) : null;
    const fv = heroLine ? earliest(heroLine) : null;
    const hero = h("section", { class: "g-hero" });
    if (isNum(newest.total)) {
      const delta = lv ? lv.value - fv.value : 0;
      append(hero, [
        h("p", { class: "g-eyebrow" }, `Total ${metric}, all platforms`),
        h("p", { class: "g-hero-n" }, fmt.format(newest.total)),
        h("p", { class: "g-hero-sub" }, "Each post's newest reading, the oldest ", readAt(newest.at, { every: paceOfAll(heroKeys) }), ` · ${named(heroKeys)}.`),
        lv && fv.index !== lv.index ? h("p", { class: "g-hero-delta" }, icon(delta > 0 ? "up" : delta < 0 ? "down" : "minus", 14), `${delta > 0 ? "+" : ""}${fmt.format(delta)} from ${hourLabel(r.hours[fv.index])} to ${hourLabel(r.hours[lv.index])}`) : null,
      ]);
    } else {
      hero.append(h("p", { class: "g-eyebrow" }, `Total ${metric}, all platforms`), h("p", { class: "g-hero-n g-none" }, DASH), h("p", { class: "g-hero-sub" }, `No platform that has been read reports ${metric}.`));
    }
    const tiles = h("div", { class: "g-stat-tiles" });
    const tileFor = (label, keys, line, value, at) => {
      const t = h("div", { class: "g-stat-tile", title: isNum(value) ? `${label}: ${named(keys)}` : undefined }, h("p", { class: "g-stat-label" }, label), h("p", { class: "g-stat-n" }, count(value)), h("p", { class: "g-stat-sub" }, isNum(value) ? [readAt(at, { every: paceOfAll(keys) }), h("span", { class: "cp-sr" }, `, ${named(keys)}`)] : "not reported"));
      if (line?.some(isNum)) t.append(sparkline(line, { color: "var(--accent)", width: 200, height: 40, cls: "cp-spark g-stat-spark", wash: true, every: paceOfAll(keys) }));
      tiles.append(t);
    };
    const fol = latestTotal(r.followers, r.hours);
    tileFor("Followers", platformsWithData(r.followers), sumLine(r.followers), fol.total, fol.at);
    for (const mt of ["views", "likes", "comments"].filter((x) => x !== metric).slice(0, 2)) {
      const x = newestTotal(m.posts, mt);
      tileFor(cap(mt), counted(mt), sumLine(r.platform_totals?.[mt]), x.total, x.at);
    }
    root.append(h("div", { class: "g-hero-row" }, hero, tiles));

    const cards = h("div", { class: "g-cards" });
    root.append(cards);

    // Every platform's followers and counts over time: one card, stacked or lines.
    {
      const card = platformCard(cards, { id: "gallery", metrics: receptionMetrics(r), cls: "g-wide" });
      const none = h("ul", { class: "g-fol-empty" });
      for (const pl of PLATFORMS) {
        if (latest(followersFor(r, pl)?.values)) continue;
        const st = statusOf(pl);
        none.append(h("li", {}, h("span", { class: "g-fol-name" }, platformTag(pl, { hollow: true }), h("span", { class: "g-muted g-small g-block" }, startsText(fp, pl))), stateBadge(st.state, st.detail)));
      }
      if (none.children.length) card.append(h("div", { class: "g-fol-side" }, h("p", { class: "g-fol-side-title" }, "No follower count yet"), none));
    }

    // By series.
    {
      const items = (r.series || [])
        .map((sr) => ({
          label: sr.title,
          value: sr.totals?.[metric] ?? null,
          tip: [{ label: "posts", value: String(sr.posts) }, ...Object.entries(sr.by_platform || {}).map(([p, t]) => ({ label: pname(p), value: count(t[metric]), color: pcolor(p) }))],
          row: [sr.title, String(sr.posts), count(sr.totals?.[metric])],
        }))
        .sort((a, b) => (b.value ?? -1) - (a.value ?? -1));
      const { body, table } = chartCard(cards, { title: `${cap(metric)} by series`, note: "The newest counts of every post joined to a design in the series." });
      if (!items.length || !items.some((i) => isNum(i.value))) body.append(h("p", { class: "g-chart-empty" }, items.length ? `Not reported for ${metric}.` : "No post is joined to a series yet."));
      else hbars(body, { items, color: "var(--accent)", ariaLabel: `${metric} by series`, labelWidth: 130 });
      table.append(dataTable(["Series", "Posts", cap(metric)], items.map((i) => i.row)));
    }

    // Median by posting hour.
    {
      const ph = (r.posting_hour || []).map((b) => {
        const med = b.median?.[metric] ?? null;
        const label = String(b.hour).padStart(2, "0");
        const word = isNum(med) ? fmt.format(med) : b.posts ? "not reported" : "no posts";
        return { label, title: `${label}:00`, value: med, tip: [{ label: `median ${metric}`, value: word }, { label: "posts", value: String(b.posts) }], row: [`${label}:00`, String(b.posts), word] };
      });
      const { body, table } = chartCard(cards, {
        title: `Median ${metric} by posting hour`,
        note: `Each post's newest count, grouped by the hour it went out (${(r.timezone || "local").replace(/_/g, " ")}). Older posts have had longer to collect.`,
      });
      if (!ph.some((x) => isNum(x.value))) body.append(h("p", { class: "g-chart-empty" }, `Not reported for ${metric}.`));
      else columns(body, { items: ph, color: "var(--accent)", height: 220, ariaLabel: `Median ${metric} by posting hour` });
      table.append(dataTable(["Hour", "Posts", `Median ${metric}`], ph.map((x) => x.row)));
    }
  }

  // ---- Inbox -------------------------------------------------------------------------

  function inbox(v, r, my) {
    if (PHONE) {
      v.append(pageHead("Inbox", "Comments that wait for an answer."), waitingCounts(m));
      return { update() {} };
    }
    const head = h("div");
    const body = h("div");
    v.append(head, body);
    const start = () => {
      head.replaceChildren(pageHead("Inbox", "Reading every platform's comments…"));
      body.replaceChildren(h("p", { class: "g-muted" }, "Each platform's tool is asked for the comments on its posts; this takes up to a minute."));
      api
        .inbox()
        .then((doc) => {
          if (my !== token) return;
          inboxBadge();
          drawInbox(head, body, doc);
        })
        .catch((e) => my === token && body.replaceChildren(failed("The inbox", e)));
    };
    if (api.inboxRead() || state.inboxAgain) {
      state.inboxAgain = false;
      start();
    }
    else {
      head.replaceChildren(pageHead("Inbox", "Comments that wait for an answer, from every platform."));
      body.replaceChildren(
        h(
          "div",
          { class: "g-ask" },
          icon("inbox", 22),
          h("h2", {}, "Read the comments now?"),
          h("p", {}, "The inbox is read when you ask: each platform's command-line tool is run to list the comments on your posts. That includes a platform held for you: its sign-in may ask for your password, so read it at the screen."),
          h("button", { type: "button", class: "g-btn cp-primary", onclick: start }, "Read the comments"),
        ),
      );
    }
    return { update() {} };
  }

  function drawInbox(head, body, doc) {
    const i = doc.inbox || { platforms: [], unanswered: [] };
    const watcher = doc.watcher;
    const replies = doc.replies || [];
    const again = h(
      "button",
      {
        type: "button",
        class: "g-btn",
        onclick: () => {
          forget("inbox");
          state.inboxAgain = true;
          rebuild();
        },
      },
      icon("refresh", 15),
      "Read again",
    );
    head.replaceChildren(pageHead("Inbox", `${plural(i.unanswered.length, "comment")} waiting for an answer, read from each platform ${ago(i.read_at)}. Comments are shown as written, as plain text.`, again));
    const list = h("div", { class: "g-threads" });
    const side = h("aside", { class: "g-inbox-side" });
    body.replaceChildren(h("div", { class: "g-inbox-wrap" }, list, side));
    const canReply = Object.fromEntries((i.platforms || []).map((p) => [p.platform, p.can_reply]));

    if (!i.unanswered.length) list.append(h("div", { class: "g-empty-state" }, icon("check", 22), h("p", {}, "Nothing is waiting for an answer.")));
    for (const w of i.unanswered) {
      const p = m.post(w.platform, w.post_id);
      const a = p ? m.postArt(p) : null;
      list.append(
        h(
          "article",
          { class: "g-thread" },
          h("a", { class: "g-thread-art", href: href({ view: "post", platform: w.platform, id: w.post_id }), "aria-label": `Open the post ${w.post || w.post_id}` }, artImg(m, a?.slug, { variant: a?.variant || "art", alt: "", label: "No art" })),
          h(
            "div",
            { class: "g-thread-body" },
            h(
              "header",
              { class: "g-thread-head" },
              h("span", { class: "g-avatar", "aria-hidden": "true" }, (w.author || "?").slice(0, 1).toUpperCase()),
              h("span", { class: "g-thread-who" }, h("strong", {}, w.author || "someone"), h("span", { class: "g-muted" }, " on "), w.post || w.post_id),
              h("span", { class: "g-thread-meta" }, dot(w.platform), pname(w.platform), w.created_at ? ` · ${ago(w.created_at)}` : ""),
            ),
            h("p", { class: "g-bubble" }, w.text),
            threadLink(m, href, w.platform, w.post_id, w.comment_id),
            w.replies_cut ? h("p", { class: "g-warn" }, icon("alert", 14), `${pname(w.platform)} cut this thread short: look at it there before answering.`) : null,
            replyComposer(w, { canReply: !!canReply[w.platform] }),
            a?.suggested ? h("p", { class: "g-muted g-small" }, "The art shown is the suggested design: this post is not linked yet.") : null,
          ),
        ),
      );
    }

    firstPlanned(m).then((fp) => {
      side.prepend(
        h(
          "section",
          { class: "g-side-card" },
          h("h3", {}, "Platforms"),
          h(
            "ul",
            { class: "g-plat-list" },
            (i.platforms || []).map((p) =>
              h(
                "li",
                {},
                platformTag(p.platform, { hollow: p.state !== "ok" }),
                stateBadge(p.state, p.detail),
                h("span", { class: "g-plat-note" }, p.state === "ok" ? `${isNum(p.posts_checked) ? plural(p.posts_checked, "post") : "Posts"} checked${p.truncated ? ", newest only" : ""}${p.failed_posts?.length ? `; ${p.failed_posts.length} not read` : ""}` : startsText(fp, p.platform)),
              ),
            ),
          ),
        ),
      );
    });

    if (watcher?.configured) {
      const evs = watcher.events || [];
      side.append(
        h(
          "section",
          { class: "g-side-card" },
          h("h3", {}, "Community watcher"),
          watcher.stopped
            ? h("p", { class: "g-warn" }, icon("alert", 14), `Stopped: ${watcher.stopped}`)
            : h("p", { class: "g-muted g-small" }, h("span", { class: "g-live-dot", "aria-hidden": "true" }), `Running · last good pass ${ago(watcher.last_ok)}`),
          ...(watcher.problems || []).map((x) => h("p", { class: "g-warn" }, icon("alert", 14), x)),
          evs.length
            ? h(
                "ol",
                { class: "g-timeline" },
                evs.map((e) =>
                  h(
                    "li",
                    { class: `g-ev g-ev-${String(e.kind).toLowerCase()}` },
                    h("span", { class: "g-ev-time" }, watcherTime(e.at)),
                    h("span", { class: "g-ev-kind" }, KIND[e.kind] || String(e.kind).replace(/_/g, " ").toLowerCase()),
                    h("span", { class: "g-ev-detail" }, e.detail, e.post_id ? [" ", threadLink(m, href, watcher.platform, e.post_id, e.comment_id)] : null),
                  ),
                ),
              )
            : h("p", { class: "g-muted g-small" }, "No events yet."),
        ),
      );
    }
    side.append(
      h(
        "section",
        { class: "g-side-card" },
        h("h3", {}, "Replies sent from here"),
        replies.length
          ? h(
              "ul",
              { class: "g-replies" },
              replies.map((x) =>
                h(
                  "li",
                  {},
                  h("span", { class: "g-reply-head" }, platformTag(x.platform), stateBadge(x.outcome === "sent" ? "ok" : x.outcome === "unknown" ? "held" : "failed", x.detail), h("span", { class: "g-muted g-small" }, when(x.at))),
                  h("span", { class: "g-reply-text" }, x.text),
                  x.outcome !== "sent" && x.detail ? h("span", { class: "g-muted g-small" }, x.detail) : null,
                ),
              ),
            )
          : h("p", { class: "g-muted g-small" }, "None yet."),
      ),
    );
  }

  const watcherTime = (at) => {
    const d = new Date(String(at).replace(" ", "T"));
    return Number.isNaN(d.getTime()) ? String(at) : d.toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
  };

  // ---- wiring ------------------------------------------------------------------------

  /** Build the view again where it stands (a new measure, range or reading). */
  function rebuild() {
    const y = window.scrollY;
    tab = null;
    render(route, m);
    window.scrollTo({ top: y });
  }

  let lastWidth = window.innerWidth;
  let resizeTimer = null;
  const onResize = () => {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => {
      if (Math.abs(window.innerWidth - lastWidth) < 40) return;
      lastWidth = window.innerWidth;
      if (tab === "reception") rebuild();
    }, 200);
  };
  const onKey = (e) => {
    if (e.key === "Escape" && sheetKey && !document.querySelector("dialog[open]")) back();
  };
  window.addEventListener("resize", onResize);
  window.addEventListener("keydown", onKey);

  return {
    render,
    unmount() {
      view?.leave?.();
      window.removeEventListener("resize", onResize);
      window.removeEventListener("keydown", onKey);
      clearTimeout(resizeTimer);
      document.documentElement.classList.remove("g-locked");
      behind(false);
      root.replaceChildren();
    },
  };
}
