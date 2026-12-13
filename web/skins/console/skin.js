// Console: the portal as a dense analytics workspace. A sidebar of views and
// platform states, a sortable table of every post with hourly sparklines,
// drawers for one design or one post, and a ⌘K palette to jump anywhere.
// Everything from a platform (titles, names, comment text) is set as text,
// never markup; a count a platform does not report reads "—", never 0.

import { h, icon, ICONS } from "../../core/dom.js";
import { api, forget, PHONE } from "../../core/api.js";
import { href, go, under, VIEWS as SHOWN } from "../../core/router.js";
import { PLATFORMS, METRICS, pname, pcolor, fmt, isNum, DASH, ago, when, hourLabel, isStale, cap, plural, now, isoDate, stateLabel, paceOf, paceOfAll } from "../../core/format.js";
import { sum, sums, oldest, newestTotal, latest, historyNote, partialHours, partialNote, paceNote, calendarSlots, entryRoute, entryKey, receptionMetrics } from "../../core/model.js";
import { chartCard, hbars, columns, sparkline, dataTable, hideTip, platformCard } from "../../core/charts.js";
import { artImg } from "../../core/art.js";
import { skinSwitch, showCurrent, themeSwitch, refreshButton, stateBadge, num, readAt, readOldest, platformTag, linkForm, linkAllButton, replyComposer, historyCharts, toast, dialog, waitingCounts, READ_ONLY } from "../../core/ui.js";
import { playlistsView } from "../../core/playlists.js";
import { peopleView } from "../../core/people.js";
import { divoomView } from "../../core/divoom.js";
import { threadSection, threadLink } from "../../core/thread.js";

// A platform with nothing yet says when the plan starts it, instead of zeros.
const startLabel = (d) => new Date(`${d}T12:00:00`).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
/** The earliest planned start still ahead among these platforms, or null. */
const nextStart = (platforms) => platforms.map((p) => M.upcoming(p)).filter(Boolean).sort()[0] || null;

const VIEWS = [
  ["content", "Content", ICONS.grid],
  ["calendar", "Calendar", ICONS.calendar],
  ["reception", "Reception", ICONS.chart],
  ["divoom", "Divoom", ICONS.star],
  ["playlists", "Playlists", ICONS.list],
  ["people", "People", ICONS.users],
  ["inbox", "Inbox", ICONS.inbox],
].filter(([id]) => SHOWN.includes(id));

// What the person chose, kept across renders and across skin switches.
const st = {
  range: 7,
  tab: "designs",
  q: "",
  platform: "all",
  sort: { key: "views", dir: -1 },
  expanded: new Set(),
  seeded: false,
  metric: "views",
  calSpan: "soon",
  calPlatform: "all",
  inboxSel: 0,
  designPost: new Map(),
};

let M = null; // the model
let CTX = null;
let R = null; // the route
let el = {};
let shownKey = null;
let shownModel = null;
let inboxDoc = null;
let token = 0;

// ---- small pieces --------------------------------------------------------------

function swatch(p) {
  const e = h("span", { class: "swatch", "aria-hidden": "true" });
  e.style.background = pcolor(p);
  return e;
}

/** The art of a post: its design's, or a suggested design's (dashed, marked). */
function thumb(p, cls = "thumb") {
  const a = M.postArt(p);
  if (!a) return h("span", { class: `${cls} empty`, title: "Not linked to a design" });
  const img = artImg(M, a.slug, { variant: a.variant || "art", cls, label: "" });
  if (!a.suggested) return img;
  return h("span", { class: "thumb-wrap suggested", title: `Suggested design: ${M.titleOf(a.slug)} (not linked)` }, img);
}
const designThumb = (slug, cls = "thumb") => artImg(M, slug, { cls, label: "" });

function notice(...kids) {
  return h("div", { class: "notice" }, h("span", { class: "ico", "aria-hidden": "true" }, "i"), h("div", {}, ...kids));
}

/** The sum of every platform's line at each hour, a gap wherever one of them has none. */
function sumLine(ls) {
  const withData = (ls || []).filter((l) => l.values.some(isNum));
  if (!withData.length) return null;
  const n = withData[0].values.length;
  return Array.from({ length: n }, (_, i) => (withData.every((l) => isNum(l.values[i])) ? withData.reduce((a, l) => a + l.values[i], 0) : null));
}

/** The newest value of each platform's line, summed, with the oldest of their hours. */
function latestTotal(ls, hours) {
  let total = null;
  let at = null;
  for (const l of ls || []) {
    const x = latest(l.values);
    if (!x) continue;
    total = (total ?? 0) + x.value;
    const hr = hours[x.index];
    if (!at || hr < at) at = hr;
  }
  return { total, at };
}

const segButtons = (label, options, current, onpick) =>
  h(
    "div",
    { class: "seg", role: "group", "aria-label": label },
    options.map(([value, text, extra]) =>
      h("button", { type: "button", "aria-pressed": String(value === current), onclick: () => onpick(value) }, text, extra ?? null),
    ),
  );

/** Fewer axis labels where a chart is narrow, so hour labels never collide. */
const narrow = (node) => (node.getBoundingClientRect().width || window.innerWidth) < 520;

const newestSnapshot = () => M.platforms.map((p) => p.last_ok).filter(Boolean).sort().at(-1) || null;

// ---- the shell -----------------------------------------------------------------

function drawNav() {
  const base = under(R).view;
  el.nav.replaceChildren(
    ...VIEWS.map(([k, label, paths]) =>
      h(
        "a",
        { href: href({ view: k }), "aria-current": base === k ? "page" : undefined },
        icon(paths),
        label,
        k === "inbox" && inboxDoc?.inbox?.unanswered?.length
          ? h("span", { class: "badge", title: "comments waiting for an answer" }, fmt.format(inboxDoc.inbox.unanswered.length))
          : null,
      ),
    ),
  );
  showCurrent(el.nav);
  el.platforms.replaceChildren(
    ...M.platforms.map((p) =>
      h(
        "li",
        { title: [p.detail, p.last_ok && `last good read ${when(p.last_ok)}`, p.mode && `mode: ${p.mode}`, p.profile && `profile: ${p.profile}`].filter(Boolean).join("\n") || undefined },
        swatch(p.platform),
        h("span", { class: "pname" }, pname(p.platform)),
        h("span", { class: "pstate" }, stateBadge(p.state, p.detail)),
      ),
    ),
  );
  const held = M.platforms.filter((p) => p.state === "held");
  if (held.length) {
    const ahead = nextStart(held.map((p) => p.platform));
    el.platforms.append(
      h("li", { class: "hint" }, h("span", { class: "muted" }, `${plural(held.length, "platform")} held until a run at the screen.${ahead ? ` Posting there starts ${startLabel(ahead)}.` : ""}`)),
    );
  }
}

const TITLES = {
  content: () => ["Content", `${plural(M.posts.length, "post")} · ${plural(M.live.length, "design")} with posts`],
  calendar: () => ["Calendar", "The plan against what went out"],
  reception: () => ["Reception", "How posts are received over time"],
  playlists: () => ["Playlists", "What the panel plays, and how each list is received"],
  people: () => ["People", "Who comments and who follows, as last read"],
  divoom: () => ["Divoom", "Your level, missions and the running contest"],
  inbox: () => ["Inbox", "Comments waiting for an answer"],
};

function drawTop() {
  const base = under(R).view;
  const [t, sub] = TITLES[base]();
  el.crumbs.replaceChildren(h("h1", {}, t), h("span", { class: "sub" }, sub));
  if (base === "reception") {
    el.range.replaceChildren(segButtons("Range", [7, 30, 90].map((d) => [d, `${d} d`]), under(R).days, (d) => go({ view: "reception", days: d })));
    el.range.hidden = false;
  } else if (base === "content") {
    el.range.replaceChildren(
      segButtons("Sparkline range", [7, 30, 90].map((d) => [d, `${d} d`]), st.range, (d) => {
        st.range = d;
        drawTop();
        drawView(true);
      }),
    );
    el.range.hidden = false;
  } else {
    el.range.replaceChildren();
    el.range.hidden = true;
  }
  el.mode.className = `pill ${M.writes ? "writes" : "readonly"}`;
  el.mode.textContent = M.writes ? "Writes on" : "Read-only";
  el.mode.title = M.writes ? "Replies and links can be made from this page" : READ_ONLY;
  el.asof.replaceChildren(readAt(newestSnapshot(), { prefix: "Snapshot " }));
}

// ---- content -------------------------------------------------------------------

function tiles(root) {
  const box = h("div", { class: "tiles" });
  root.append(box);
  const tile = (label, value, iso, meta, note, every = 1) => {
    const t = h("div", { class: "tile" }, h("div", { class: "label" }, label));
    if (isNum(value)) t.append(h("div", { class: "value" }, fmt.format(value)), h("div", { class: "meta" }, readAt(iso, { every }), meta ? h("span", {}, ` · ${meta}`) : null));
    else t.append(h("div", { class: "value unreported" }, "Not reported"), h("div", { class: "meta" }, note || "No platform reports it: — everywhere, never 0."));
    const spark = h("div", { class: "tile-spark" });
    t.append(spark);
    box.append(t);
    return spark;
  };
  const sparks = {};
  for (const mt of ["views", "likes", "comments"]) {
    const rep = M.posts.filter((p) => isNum(p.counts?.[mt]));
    sparks[mt] = tile(cap(mt), sum(M.posts, mt), oldest(rep), `${plural(rep.length, "post")}`, undefined, paceOfAll(rep));
  }
  const fTile = h("div", { class: "tile" }, h("div", { class: "label" }, "Followers"), h("div", { class: "value unreported" }, "Reading…"));
  box.append(fTile);
  const ss = sums(M.posts);
  if (isNum(ss.shares) || isNum(ss.saves)) {
    const rep = M.posts.filter((p) => isNum(p.counts?.shares) || isNum(p.counts?.saves));
    tile("Shares · Saves", (ss.shares ?? 0) + (ss.saves ?? 0), oldest(rep), "shares and saves together", undefined, paceOfAll(rep));
  } else {
    tile("Shares · Saves", null, null, null, "No platform reports them yet: — in every table, never 0.");
  }
  const my = token;
  api
    .reception(st.range)
    .then((r) => {
      if (my !== token) return;
      for (const mt of ["views", "likes", "comments"]) {
        const line = sumLine(r.platform_totals[mt]);
        if (line) {
          sparks[mt].append(sparkline(line, { color: "var(--accent)", width: 200, height: 34, cls: "spark", wash: true, every: paceOfAll(r.platform_totals[mt].map((l) => l.key)) }));
          sparks[mt].title = `Total ${mt} at each stored hour over ${st.range} days; dashed across hours where any platform has no snapshot, or one that missed posts`;
        }
      }
      const f = latestTotal(r.followers, r.hours);
      const fl = sumLine(r.followers);
      fTile.replaceChildren(h("div", { class: "label" }, "Followers"));
      if (isNum(f.total)) {
        const who = r.followers.filter((l) => l.values.some(isNum)).map((l) => pname(l.key));
        const every = paceOfAll(r.followers.map((l) => l.key));
        fTile.append(h("div", { class: "value" }, fmt.format(f.total)), h("div", { class: "meta" }, readAt(f.at, { every }), ` · ${who.join(", ")}`));
        if (fl) fTile.append(h("div", { class: "tile-spark", title: "Followers at each stored hour" }, sparkline(fl, { color: "var(--accent)", width: 200, height: 34, cls: "spark", wash: true, every })));
      } else {
        fTile.append(h("div", { class: "value unreported" }, "Not reported"), h("div", { class: "meta" }, "No follower count stored yet."));
      }
    })
    .catch((e) => {
      if (my !== token) return;
      fTile.replaceChildren(h("div", { class: "label" }, "Followers"), h("div", { class: "value unreported" }, DASH), h("div", { class: "meta" }, `Not read: ${e.message}`));
    });
}

const SORTS = {
  title: (p) => (p.title || p.id).toLowerCase(),
  published: (p) => p.published_at || "",
  as_of: (p) => p.as_of || "",
  ...Object.fromEntries(METRICS.map((mt) => [mt, (p) => p.counts?.[mt]])),
};
function cmp(a, b) {
  const { key, dir } = st.sort;
  const va = SORTS[key](a);
  const vb = SORTS[key](b);
  const na = va === null || va === undefined;
  const nb = vb === null || vb === undefined;
  if (na || nb) return na === nb ? 0 : na ? 1 : -1; // unreported sorts last either way
  return va < vb ? -dir : va > vb ? dir : 0;
}

function matches(p) {
  if (st.platform !== "all" && p.platform !== st.platform) return false;
  const q = st.q.trim().toLowerCase();
  if (!q) return true;
  return [p.title, p.id, p.designTitle, p.design, p.series && M.seriesTitle(p.series), p.suggested && M.titleOf(p.suggested)].some((x) => x && String(x).toLowerCase().includes(q));
}

function openLink(p) {
  let d = null;
  const form = linkForm(M, p, async () => {
    d?.close();
    await CTX.reload();
  });
  d = dialog({
    title: `Link “${p.title || p.id}” to a design`,
    body: h(
      "div",
      { class: "link-dialog" },
      h("p", { class: "cp-muted cp-small" }, p.suggested ? `Its title matches ${M.titleOf(p.suggested)}, so the field starts there. A link you make ranks above the ledger and the calendar.` : "Pick the design this post shows."),
      form,
    ),
  });
  d.querySelector("input")?.focus();
}

/** A row click opens what the row's link opens, unless the click was on a control inside it. */
const rowClick = (action) => (e) => {
  if (e.target.closest("a, button, input, select, textarea, label")) return;
  action();
};

function postRow(p, { indent = false, linkCol = false, sparkCells }) {
  const sub = p.design
    ? h("div", { class: "s" }, `${p.designTitle || M.titleOf(p.design)} · joined by ${p.joined_by || "a record"}`)
    : p.suggested && M.design(p.suggested)
      ? h("div", { class: "s sugg" }, `Suggested: ${M.titleOf(p.suggested)} (same title)`)
      : h("div", { class: "s" }, "Not linked to a design");
  const open = () => go({ view: "post", platform: p.platform, id: p.id });
  const sel = R.view === "post" && R.platform === p.platform && R.id === p.id;
  const spark = h("td", { class: "spark-cell" });
  sparkCells.push([spark, p]);
  const old = isStale(p.as_of, paceOf(p.platform));
  return h(
    "tr",
    {
      class: ["row", sel ? "selected" : ""],
      onclick: rowClick(open),
    },
    h(
      "td",
      { class: "title" },
      h(
        "div",
        { class: "post-cell" },
        indent ? h("span", { class: "chev" }) : null,
        thumb(p),
        h(
          "div",
          { class: "post-text" },
          h(
            "div",
            { class: "t" },
            h("a", { class: "row-link", href: href({ view: "post", platform: p.platform, id: p.id }) }, p.title || p.id),
            p.variant ? h("span", { class: "variant" }, p.variant === "face" ? "clock face" : p.variant) : null,
            p.visibility && p.visibility !== "public" ? h("span", { class: "variant" }, p.visibility) : null,
          ),
          sub,
        ),
      ),
    ),
    h("td", { class: "col-series" }, p.series ? M.seriesTitle(p.series) || "" : ""),
    h("td", {}, platformTag(p.platform)),
    h("td", { title: p.published_at || undefined }, p.published_at ? when(p.published_at) : h("span", { class: "muted" }, "not published")),
    ...METRICS.map((mt) => h("td", { class: "num" }, num(p.counts?.[mt]))),
    spark,
    h("td", { class: ["asof-cell", old ? "stale" : ""], title: p.as_of ? `Read ${when(p.as_of)}${old ? `: older than ${paceOf(p.platform) + 2} hours` : ""}` : "Never read" }, ago(p.as_of)),
    linkCol
      ? h(
          "td",
          {},
          h(
            "button",
            {
              type: "button",
              class: "btn small",
              disabled: !M.writes || undefined,
              title: M.writes ? `Link ${p.title || p.id} to a design` : READ_ONLY,
              onclick: (e) => {
                e.stopPropagation();
                openLink(p);
              },
              onkeydown: (e) => e.stopPropagation(),
            },
            "Link…",
          ),
        )
      : null,
  );
}

function groupRow(d, posts, redraw) {
  const open = st.expanded.has(d.slug);
  const platforms = [...new Set(posts.map((p) => p.platform))];
  const toggle = () => {
    if (open) st.expanded.delete(d.slug);
    else st.expanded.add(d.slug);
    redraw();
  };
  const first = posts.map((p) => p.published_at).filter(Boolean).sort()[0];
  const read = oldest(posts);
  const tr = h(
    "tr",
    {
      class: ["group", open ? "open" : ""],
      onclick: rowClick(toggle),
    },
    h(
      "td",
      { class: "title" },
      h(
        "div",
        { class: "post-cell" },
        h(
          "button",
          {
            type: "button",
            class: "chev-btn",
            id: `g-${d.slug}`,
            "aria-expanded": String(open),
            "aria-label": `${d.title}: ${open ? "hide" : "show"} its ${plural(posts.length, "post")}`,
            onclick: (e) => {
              e.stopPropagation();
              toggle();
              document.getElementById(`g-${d.slug}`)?.focus();
            },
          },
          h("span", { class: "chev", "aria-hidden": "true" }, "›"),
        ),
        designThumb(d.slug, "thumb lg"),
        h(
          "div",
          { class: "post-text" },
          h("div", { class: "t" }, h("a", { href: href({ view: "design", slug: d.slug }), title: "Open this design" }, d.title)),
          h("div", { class: "s" }, `${plural(posts.length, "post")} · ${d.slug}`),
        ),
      ),
    ),
    h("td", { class: "col-series" }, d.series_title || ""),
    h("td", {}, platforms.length === 1 ? platformTag(platforms[0]) : h("span", { class: "swatches" }, platforms.map((p) => h("span", { title: pname(p) }, swatch(p))))),
    h("td", {}, first ? when(first) : ""),
    ...METRICS.map((mt) => h("td", { class: "num", title: "the sum of this design's posts" }, num(sum(posts, mt)))),
    h("td", {}),
    h("td", { class: ["asof-cell", isStale(read, paceOfAll(posts)) ? "stale" : ""], title: read ? `The oldest of its posts' readings: ${when(read)}` : undefined }, ago(read)),
  );
  return tr;
}

function sortHead(key, label, numeric = false) {
  const on = st.sort.key === key;
  return h(
    "th",
    { class: numeric ? "num" : "", "aria-sort": on ? (st.sort.dir < 0 ? "descending" : "ascending") : undefined, scope: "col" },
    h(
      "button",
      {
        type: "button",
        onclick: () => {
          st.sort = on ? { key, dir: -st.sort.dir } : { key, dir: key === "title" ? 1 : -1 };
          drawTable();
        },
      },
      label,
      on ? h("span", { class: "arrow", "aria-hidden": "true" }, st.sort.dir < 0 ? "▼" : "▲") : null,
    ),
  );
}

let drawTable = () => {};

function contentView(root) {
  if (!st.seeded) {
    st.seeded = true;
    const views = (d) => sum(d.posts, "views") ?? -1;
    [...M.live].sort((a, b) => views(b) - views(a)).slice(0, 2).forEach((d) => st.expanded.add(d.slug));
  }
  const posts = M.posts;
  const unjoined = posts.filter((p) => !p.design);
  tiles(root);

  const tabs = segButtons(
    "Show",
    [
      ["designs", "By design", h("span", { class: "count" }, fmt.format(M.live.length))],
      ["all", "All posts", h("span", { class: "count" }, fmt.format(posts.length))],
      ["unlinked", "Unlinked", h("span", { class: "count" }, fmt.format(unjoined.length))],
    ],
    st.tab,
    (v) => {
      st.tab = v;
      drawView(true);
    },
  );
  const search = h("input", { class: "input", type: "search", placeholder: "Filter by title, design or series", value: st.q, "aria-label": "Filter posts" });
  search.addEventListener("input", () => {
    st.q = search.value;
    drawTable();
  });
  const plat = h(
    "select",
    { class: "input", "aria-label": "Platform" },
    h("option", { value: "all" }, "All platforms"),
    PLATFORMS.map((p) => h("option", { value: p, selected: st.platform === p || undefined }, `${pname(p)} (${posts.filter((x) => x.platform === p).length})`)),
  );
  plat.addEventListener("change", () => {
    st.platform = plat.value;
    drawTable();
  });
  root.append(h("div", { class: "toolbar" }, tabs, h("span", { class: "grow" }), search, plat));

  if (st.tab === "unlinked") {
    root.append(
      M.suggested.length
        ? notice(
            h("strong", {}, `${plural(unjoined.length, "post")} not joined to a design.`),
            ` ${fmt.format(M.suggested.length)} carry exactly a design's title (or that plus “Clock Face”); their row shows that design as a suggestion, dashed. The portal never joins by title on its own: confirm them here.`,
            h("div", { class: "notice-actions" }, linkAllButton(M, () => CTX.reload())),
          )
        : notice(
            h("strong", {}, `${plural(unjoined.length, "post")} not joined to a design.`),
            " None of them carries a design's title, so there is nothing to suggest. Link each by hand, or let the publish ledger name them once it records their gallery ids.",
          ),
    );
  } else if (M.suggested.length) {
    root.append(
      h(
        "p",
        { class: "hint-line" },
        `${plural(M.suggested.length, "unlinked post")} match a design by title. `,
        h(
          "button",
          {
            type: "button",
            class: "linkish",
            onclick: () => {
              st.tab = "unlinked";
              drawView(true);
            },
          },
          "Review the suggestions",
        ),
      ),
    );
  }

  const holder = h("div", { class: "table-wrap" });
  root.append(holder);
  drawTable = () => {
    const sparkCells = [];
    const head = h(
      "tr",
      {},
      sortHead("title", "Post"),
      h("th", { scope: "col", class: "col-series" }, "Series"),
      h("th", { scope: "col" }, "Platform"),
      sortHead("published", "Published"),
      ...METRICS.map((mt) => sortHead(mt, cap(mt), true)),
      h("th", { scope: "col" }, `Views, ${st.range} d`),
      sortHead("as_of", "Read"),
      st.tab === "unlinked" ? h("th", { scope: "col" }, h("span", { class: "cp-sr" }, "Link")) : null,
    );
    const body = h("tbody");
    let shown = 0;
    if (st.tab === "designs") {
      const q = st.q.trim().toLowerCase();
      const groups = M.live
        .map((d) => ({ d, posts: d.posts.map((p) => M.post(p.platform, p.id)).filter(Boolean).filter(matches) }))
        .filter((g) => g.posts.length || (q && g.d.title.toLowerCase().includes(q)));
      const agg = (g) => {
        const vals = g.posts.map(SORTS[st.sort.key]).filter((v) => v !== null && v !== undefined);
        if (!vals.length) return null;
        return typeof vals[0] === "number" ? vals.reduce((a, b) => a + b, 0) : vals.sort()[0];
      };
      groups.sort((a, b) => {
        if (st.sort.key === "title") return a.d.title.localeCompare(b.d.title) * st.sort.dir;
        const va = agg(a);
        const vb = agg(b);
        if (va === null || vb === null) return va === vb ? 0 : va === null ? 1 : -1;
        return va < vb ? -st.sort.dir : va > vb ? st.sort.dir : 0;
      });
      for (const g of groups) {
        body.append(groupRow(g.d, g.posts, drawTable));
        if (st.expanded.has(g.d.slug)) for (const p of [...g.posts].sort(cmp)) body.append(postRow(p, { indent: true, sparkCells }));
        shown += g.posts.length;
      }
    } else {
      const list = (st.tab === "unlinked" ? unjoined : posts).filter(matches).sort(cmp);
      for (const p of list) body.append(postRow(p, { linkCol: st.tab === "unlinked", sparkCells }));
      shown = list.length;
    }
    const staleN = posts.filter((p) => isStale(p.as_of, paceOf(p.platform))).length;
    holder.replaceChildren(
      h("div", { class: "table-scroll-x" }, h("table", { class: "grid" }, h("thead", {}, head), body)),
      h(
        "div",
        { class: "table-foot" },
        h("span", {}, `${plural(shown, "post")} shown`),
        h("span", {}, `${plural(staleN, "post")} read more than two hours past their platform's pace (marked) · — means the platform does not report it`),
      ),
    );
    if (!shown) holder.prepend(h("div", { class: "empty-row" }, "No post matches."));
    const my = token;
    api
      .sparks(st.range)
      .then((sp) => {
        if (my !== token) return;
        for (const [td, p] of sparkCells) {
          const vals = sp.posts?.[`${p.platform}:${p.id}`]?.views || [];
          if (vals.some(isNum)) {
            td.replaceChildren(sparkline(vals, { color: pcolor(p.platform), every: paceOf(p.platform) }));
            td.title = `Views at each stored hour over ${st.range} days; dashed across hours with no snapshot`;
          } else {
            td.replaceChildren(h("span", { class: "dash", title: "No stored views in this range" }, DASH));
          }
        }
      })
      .catch(() => {
        for (const [td] of sparkCells) td.replaceChildren(h("span", { class: "dash", title: "Sparklines not read" }, DASH));
      });
  };
  drawTable();
}

// ---- drawers: one design, one post --------------------------------------------------

function artBlock(slug, want, { suggested = false } = {}) {
  const have = M.artOf(slug);
  const box = h("div", { class: "hero-art" });
  const holder = h("div");
  const set = (v) =>
    holder.replaceChildren(
      artImg(M, slug, { variant: v, cls: `art${suggested ? " suggested" : ""}`, alt: `${v === "face" ? "Clock face" : "Art"} of ${M.titleOf(slug)}`, label: "No art in the art folders", eager: true }),
    );
  const first = have.includes(want) ? want : have[0] || "art";
  set(first);
  box.append(holder);
  if (have.includes("art") && have.includes("face")) {
    const sw = h("div", { class: "seg art-switch", role: "group", "aria-label": "Show" });
    const mk = (v, label) =>
      h(
        "button",
        {
          type: "button",
          "aria-pressed": String(v === first),
          onclick: (e) => {
            sw.querySelectorAll("button").forEach((b) => b.setAttribute("aria-pressed", "false"));
            e.currentTarget.setAttribute("aria-pressed", "true");
            set(v);
          },
        },
        label,
      );
    sw.append(mk("art", "Art"), mk("face", "Clock face"));
    box.append(sw);
  }
  if (suggested) box.append(h("div", { class: "sugg" }, "Suggested by title: not linked"));
  return box;
}

function metricStrip(counts, iso, label = "Newest counts", every = 1) {
  return h(
    "div",
    {},
    h("div", { class: "section-title" }, label, h("span", { class: "right" }, readAt(iso, { every }))),
    h(
      "div",
      { class: "metric-strip" },
      METRICS.map((mt) => h("div", {}, h("div", { class: "l" }, cap(mt)), h("div", { class: ["v", isNum(counts?.[mt]) ? "" : "dash"] }, num(counts?.[mt])))),
    ),
  );
}

function drawerHead(...lead) {
  return h(
    "div",
    { class: "drawer-head" },
    ...lead,
    h("div", { class: "right" }, h("button", { type: "button", class: "btn small ghost close", "aria-label": "Close", onclick: closeDrawer }, icon(ICONS.close))),
  );
}

function postDrawer(platform, id, comment) {
  const p = M.post(platform, id);
  if (!p) {
    return [drawerHead(platformTag(platform), h("span", { class: "id mono" }, id)), h("div", { class: "drawer-body" }, notice("No post with this id is stored. It may not have been read yet, or the address is wrong."))];
  }
  const a = M.postArt(p);
  const d = p.design ? M.design(p.design) : null;
  const url = p.url && /^https:\/\//.test(p.url) ? p.url : null;
  const charts = h("div", { class: "stack" });
  const body = h(
    "div",
    { class: "drawer-body" },
    h(
      "div",
      { class: "hero" },
      a ? artBlock(a.slug, p.variant === "face" ? "face" : "art", { suggested: a.suggested }) : h("div", { class: "hero-art" }, h("div", { class: "art empty" }, "No design linked")),
      h(
        "div",
        {},
        h("h2", {}, p.title || p.id),
        p.caption ? h("p", { class: "desc" }, p.caption) : null,
        h(
          "dl",
          { class: "kv" },
          h("dt", {}, "Design"),
          h("dd", {}, d ? h("a", { href: href({ view: "design", slug: d.slug }) }, d.title) : p.suggested ? h("span", { class: "sugg" }, `Suggested: ${M.titleOf(p.suggested)} · not linked`) : h("span", { class: "muted" }, "Not linked")),
          h("dt", {}, "Series"),
          h("dd", {}, (d?.series_title || (p.series && M.seriesTitle(p.series))) ?? h("span", { class: "muted" }, DASH)),
          h("dt", {}, "Published"),
          h("dd", {}, p.published_at ? when(p.published_at) : "not published"),
          h("dt", {}, "Joined by"),
          h("dd", {}, p.joined_by || h("span", { class: "muted" }, "nothing yet")),
          h("dt", {}, "Counts read"),
          h("dd", {}, readAt(p.as_of, { every: paceOf(p.platform) })),
        ),
      ),
    ),
    !p.design
      ? h(
          "div",
          { class: "link-box" },
          h("div", { class: "section-title" }, "Link to a design"),
          linkForm(M, p, () => CTX.reload()),
        )
      : null,
    metricStrip(p.counts, p.as_of, undefined, paceOf(p.platform)),
    threadSection(M, p, { comment }),
    charts,
  );
  return [
    drawerHead(platformTag(p.platform), h("span", { class: "id mono" }, p.id), url ? h("a", { class: "btn small", href: url, target: "_blank", rel: "noopener noreferrer" }, `Open on ${pname(p.platform)} ↗`) : null),
    body,
    () => historyCharts(charts, p, { height: 160, compactAxis: narrow(charts) }),
  ];
}

function designDrawer(slug) {
  const d = M.design(slug);
  if (!d) return [drawerHead(h("span", { class: "id mono" }, slug)), h("div", { class: "drawer-body" }, notice("No design with this slug is in the plan or the ledger."))];
  const posts = M.postsOf(slug).map((p) => M.post(p.platform, p.id) || p);
  const most = [...posts].sort((a, b) => (b.counts?.views ?? -1) - (a.counts?.views ?? -1))[0];
  const chosen = posts.find((p) => `${p.platform}:${p.id}` === st.designPost.get(slug)) || most;
  const charts = h("div", { class: "stack" });
  const planned = (d.planned || []).filter(Boolean);
  const postTable = posts.length
    ? h(
        "div",
        { class: "table-wrap" },
        h(
          "div",
          { class: "table-scroll-x" },
          h(
            "table",
            { class: "grid compact" },
            h("thead", {}, h("tr", {}, h("th", { scope: "col" }, "Post"), h("th", { scope: "col" }, "Platform"), ...["views", "likes", "comments"].map((mt) => h("th", { class: "num", scope: "col" }, cap(mt))), h("th", { scope: "col" }, "Read"))),
            h(
              "tbody",
              {},
              posts.map((p) => {
                const open = () => go({ view: "post", platform: p.platform, id: p.id });
                return h(
                  "tr",
                  { class: "row", onclick: rowClick(open) },
                  h("td", { class: "title" }, h("a", { class: "row-link", href: href({ view: "post", platform: p.platform, id: p.id }) }, p.title || p.id), p.variant ? h("span", { class: "variant" }, p.variant === "face" ? "clock face" : p.variant) : null),
                  h("td", {}, platformTag(p.platform)),
                  ...["views", "likes", "comments"].map((mt) => h("td", { class: "num" }, num(p.counts?.[mt]))),
                  h("td", { class: ["asof-cell", isStale(p.as_of, paceOf(p.platform)) ? "stale" : ""], title: p.as_of ? when(p.as_of) : undefined }, ago(p.as_of)),
                );
              }),
            ),
          ),
        ),
      )
    : notice(planned.length ? `Not posted yet. Planned for ${planned.map((x) => new Date(`${x}T12:00:00`).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" })).join(", ")}.` : "Not posted yet, and no date is planned.");
  const pick =
    posts.length > 1
      ? segButtons(
          "History of",
          posts.map((p) => [`${p.platform}:${p.id}`, `${pname(p.platform)}${p.variant ? ` · ${p.variant === "face" ? "clock face" : p.variant}` : ""}`]),
          `${chosen.platform}:${chosen.id}`,
          (k) => {
            st.designPost.set(slug, k);
            openDrawer(R, true);
          },
        )
      : null;
  const body = h(
    "div",
    { class: "drawer-body" },
    h(
      "div",
      { class: "hero" },
      artBlock(slug, "art"),
      h(
        "div",
        {},
        h("h2", {}, d.title),
        h(
          "dl",
          { class: "kv" },
          h("dt", {}, "Series"),
          h("dd", {}, d.series_title || h("span", { class: "muted" }, DASH)),
          h("dt", {}, "Planned"),
          h("dd", {}, planned.length ? planned.map((x) => new Date(`${x}T12:00:00`).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" })).join(", ") : h("span", { class: "muted" }, "no date")),
          h("dt", {}, "Posts"),
          h("dd", {}, posts.length ? `${plural(posts.length, "post")} on ${[...new Set(posts.map((p) => pname(p.platform)))].join(", ")}` : "none yet"),
          h("dt", {}, "Art"),
          h("dd", {}, M.artOf(slug).length ? M.artOf(slug).map((v) => (v === "face" ? "clock face" : v)).join(", ") : h("span", { class: "muted" }, "none in the art folders")),
        ),
      ),
    ),
    posts.length ? metricStrip(sums(posts), oldest(posts), "Totals of its posts", paceOfAll(posts)) : null,
    postTable,
    posts.length ? h("div", { class: "section-title" }, "Hourly history", pick ? h("span", { class: "right" }, pick) : null) : null,
    charts,
  );
  return [drawerHead(h("span", { class: "kind" }, "Design"), h("span", { class: "id mono" }, slug)), body, chosen ? () => historyCharts(charts, chosen, { height: 150, compactAxis: narrow(charts) }) : null];
}

let drawerKey = null;
function openDrawer(r, force = false) {
  const key = r.view === "post" ? `post:${r.platform}:${r.id}:${r.comment || ""}` : `design:${r.slug}`;
  if (!force && key === drawerKey && !el.drawer.hidden) return;
  drawerKey = key;
  el.drawer.hidden = false;
  el.scrim.hidden = false;
  el.drawer.setAttribute("aria-label", r.view === "post" ? "Post" : "Design");
  const [head, body, after] = r.view === "post" ? postDrawer(r.platform, r.id, r.comment) : designDrawer(r.slug);
  el.drawer.replaceChildren(head, body);
  if (!force) el.drawer.querySelector(".close")?.focus();
  after?.();
  el.view.querySelectorAll("tr.row.selected").forEach((x) => x.classList.remove("selected"));
}
function hideDrawer() {
  drawerKey = null;
  if (el.drawer) {
    el.drawer.hidden = true;
    el.scrim.hidden = true;
    el.drawer.replaceChildren();
  }
  hideTip();
}
function closeDrawer() {
  go(under(R));
}

// ---- calendar ------------------------------------------------------------------

const SLOT = { out: ["Went out", "good"], planned: ["Planned", "neutral"], due: ["Due now", "warning"], missed: ["Not out", "serious"] };
const parseDay = (x) => {
  const [y, mo, d] = x.split("-").map(Number);
  return new Date(y, mo - 1, d);
};
const addDays = (d, n) => {
  const x = new Date(d);
  x.setDate(x.getDate() + n);
  return x;
};
const monday = (d) => {
  const x = new Date(d);
  x.setDate(x.getDate() - ((x.getDay() + 6) % 7));
  x.setHours(0, 0, 0, 0);
  return x;
};
const dayLabel = (d, o = { month: "short", day: "numeric" }) => d.toLocaleDateString(undefined, o);

function confirmPerhaps(sl, e) {
  const p = sl.perhaps;
  dialog({
    title: "Link this post to the plan's design?",
    body: h(
      "div",
      {},
      h("p", {}, `${pname(p.platform)} post “${p.title || p.id}” went out ${p.published_at ? when(p.published_at) : "near the planned time"}; the plan had “${e.title}” then.`),
      h("p", { class: "cp-muted cp-small" }, "A link you make ranks above the ledger and the calendar."),
    ),
    actions: [
      { label: "Cancel", onclick: (close) => close() },
      {
        label: `Link to ${e.title}`,
        primary: true,
        onclick: async (close) => {
          close();
          try {
            await api.link(p.platform, p.id, e.design);
            toast(`Linked to ${e.title}.`, "good");
            await CTX.reload();
          } catch (err) {
            toast(`Not linked: ${err.message}`, "critical", 12000);
          }
        },
      },
    ],
  });
}

function slotPill({ sl, e, day, time: t }) {
  const [label, tone] = SLOT[sl.state] || [sl.state, "neutral"];
  const time = t ? new Date(`${day}T${t}`).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }) : "";
  const other = day && day !== e.date ? `${dayLabel(parseDay(day))}${time ? ", " : ""}` : "";
  const off = sl.off_by_minutes;
  const views = sl.post?.counts?.views;
  const tip = [sl.caption, sl.post && `${sl.post.title || sl.post.id}: views ${isNum(views) ? fmt.format(views) : DASH}, read ${ago(sl.post.as_of)}`].filter(Boolean).join("\n");
  const dot = h("span", { class: `dot ${tone}`, "aria-hidden": "true" });
  const pill = h(
    "span",
    { class: `slot ${sl.state}`, title: tip || undefined },
    swatch(sl.platform),
    pname(sl.platform),
    h("span", { class: "time" }, other + time),
    h("span", { class: "st" }, dot, label),
    e.unplanned ? h("span", { class: "off" }, "not on the plan") : null,
    isNum(off) && Math.abs(off) >= 5 ? h("span", { class: "off" }, `${fmt.format(Math.abs(off))} min ${off > 0 ? "late" : "early"}`) : null,
    sl.post && isNum(views) ? h("span", { class: "views" }, `${fmt.format(views)} views`) : null,
  );
  if (sl.post) {
    pill.classList.add("has-post");
    pill.tabIndex = 0;
    const open = () => go({ view: "post", platform: sl.post.platform, id: sl.post.id });
    pill.addEventListener("click", open);
    pill.addEventListener("keydown", (ev) => {
      if (ev.key !== "Enter" || ev.target !== pill) return;
      ev.preventDefault();
      open();
    });
  }
  if (sl.perhaps) {
    pill.append(
      h("span", { class: "sugg" }, `perhaps ${sl.perhaps.title || sl.perhaps.id}`),
      h(
        "button",
        {
          type: "button",
          class: "btn small",
          disabled: !M.writes || undefined,
          title: M.writes ? "Link that post to this design" : READ_ONLY,
          onclick: (ev) => {
            ev.stopPropagation();
            confirmPerhaps(sl, e);
          },
        },
        "It is this one",
      ),
    );
  }
  return pill;
}

function calendarView(root) {
  const today = new Date(now());
  const todayIso = isoDate(today);
  const { date } = under(R);
  const anchor = date ? parseDay(date) : today;
  const start = monday(anchor);
  const end5 = addDays(start, 35);
  const last = addDays(start, 126);
  const shift = (n) => go({ view: "calendar", date: isoDate(addDays(start, n)) });

  const plat = h(
    "select",
    { class: "input", "aria-label": "Platform" },
    h("option", { value: "all" }, "All platforms"),
    PLATFORMS.map((p) => h("option", { value: p, selected: st.calPlatform === p || undefined }, pname(p))),
  );
  plat.addEventListener("change", () => {
    st.calPlatform = plat.value;
    drawView(true);
  });
  const chips = h("span", { class: "chips-inline" });
  root.append(
    h(
      "div",
      { class: "toolbar" },
      h(
        "div",
        { class: "seg", role: "group", "aria-label": "Move" },
        h("button", { type: "button", onclick: () => shift(-35), "aria-label": "Five weeks earlier" }, icon(ICONS.left)),
        h("button", { type: "button", onclick: () => go({ view: "calendar" }), "aria-pressed": String(!date || isoDate(monday(today)) === isoDate(start)) }, "This week"),
        h("button", { type: "button", onclick: () => shift(35), "aria-label": "Five weeks later" }, icon(ICONS.right)),
      ),
      segButtons(
        "Range",
        [
          ["soon", "5 weeks"],
          ["all", "18 weeks"],
        ],
        st.calSpan,
        (v) => {
          st.calSpan = v;
          drawView(true);
        },
      ),
      plat,
      h("span", { class: "grow" }),
      chips,
    ),
  );
  if (st.calPlatform !== "all" && !M.active.includes(st.calPlatform)) {
    const s = M.stateOf(st.calPlatform);
    root.append(
      notice(
        h("strong", {}, `${pname(st.calPlatform)} is not connected yet.`),
        M.upcoming(st.calPlatform) ? ` The plan starts it on ${startLabel(M.upcoming(st.calPlatform))}; its slots below are planned, and nothing is counted until its first snapshot.` : ` ${stateLabel(s.state)}: no post is stored from it.`,
      ),
    );
  }
  const holder = h("div", {}, h("p", { class: "muted" }, "Reading the plan…"));
  root.append(holder);
  const my = token;
  api
    .calendar(isoDate(start), isoDate(last))
    .then((cal) => {
      if (my !== token) return;
      el.crumbs.querySelector(".sub").textContent = `The plan against what went out · ${cal.timezone}`;
      const onPlat = (sl) => st.calPlatform === "all" || sl.platform === st.calPlatform;
      const entries = cal.entries.filter((e) => e.slots.some(onPlat) || (st.calPlatform === "all" && !e.slots.length));
      const inRange = entries.filter((e) => st.calSpan === "all" || parseDay(e.date) < end5);
      // Count slots by the day each goes out, over the days on show, as the strip places them.
      const spanEnd = isoDate(st.calSpan === "all" ? last : end5);
      const from = isoDate(start);
      const placed = calendarSlots(cal).filter((x) => onPlat(x.sl));
      const slots = placed.filter((x) => x.day >= from && x.day < spanEnd).map((x) => x.sl);
      chips.title = `Posts from ${dayLabel(start)} to ${dayLabel(addDays(parseDay(spanEnd), -1))}, by the day each is planned for, or went out when nothing planned it`;
      chips.replaceChildren(
        ...Object.entries(SLOT).map(([k, [label, tone]]) =>
          h("span", { class: "chip" }, h("span", { class: `dot ${tone}`, "aria-hidden": "true" }), label, h("span", { class: "w" }, fmt.format(slots.filter((x) => x.state === k).length))),
        ),
      );
      holder.replaceChildren();

      // Five weeks from the anchor's Monday. Each day shows its posts, one
      // mark per post in its platform's colour, and the designs' art.
      const byDay = new Map();
      for (const x of placed) {
        if (!x.day) continue;
        if (!byDay.has(x.day)) byDay.set(x.day, []);
        byDay.get(x.day).push(x);
      }
      const strip = h("div", { class: "strip", role: "group", "aria-label": "Five weeks" });
      for (const dn of ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]) strip.append(h("div", { class: "dow", "aria-hidden": "true" }, dn));
      for (let i = 0; i < 35; i++) {
        const d = addDays(start, i);
        const iso = isoDate(d);
        const xs = byDay.get(iso) || [];
        const ds = [...new Map(xs.map((x) => [entryKey(x.e), x.e])).values()];
        const target = entries.find((e) => e.date === iso) || ds[0];
        const cell = h(
          "button",
          {
            type: "button",
            class: ["day", iso === todayIso ? "today" : "", iso < todayIso ? "past" : "", xs.length ? "" : "none"],
            title: xs.length ? xs.map((x) => `${pname(x.sl.platform)}: ${x.e.title} (${SLOT[x.sl.state]?.[0] || x.sl.state})`).join("\n") : "Nothing planned",
            "aria-label": `${dayLabel(d, { weekday: "long", month: "long", day: "numeric" })}: ${xs.length ? plural(xs.length, "post") : "nothing planned"}`,
            onclick: () => {
              if (!target) return;
              if (st.calSpan !== "all" && parseDay(target.date) >= end5) {
                st.calSpan = "all";
                drawView(true);
              }
              el.view.querySelector(`#e-${target.date}`)?.scrollIntoView({ block: "center" });
            },
          },
          h("div", { class: "dn" }, h("span", {}, d.getDate() === 1 || i === 0 ? dayLabel(d) : String(d.getDate())), xs.length ? h("span", {}, plural(xs.length, "post")) : null),
          h("div", { class: "arts" }, ds.filter((e) => M.artOf(e.design).length).slice(0, 3).map((e) => artImg(M, e.design, { cls: "mini", label: "" }))),
          xs.length
            ? h(
                "div",
                { class: "pdots", "aria-hidden": "true" },
                xs.slice(0, 12).map((x) => {
                  const sp = h("span", { class: `pd ${x.sl.state}` });
                  sp.style.background = pcolor(x.sl.platform);
                  return sp;
                }),
                xs.length > 12 ? h("span", { class: "more" }, `+${xs.length - 12}`) : null,
              )
            : null,
        );
        strip.append(cell);
      }
      holder.append(strip);

      const weeks = new Map();
      for (const e of inRange) {
        const k = isoDate(monday(parseDay(e.date)));
        if (!weeks.has(k)) weeks.set(k, []);
        weeks.get(k).push(e);
      }
      if (!weeks.size) holder.append(notice("No calendar entries in this range."));
      for (const [wk, es] of weeks) {
        const n = es.filter((e) => !e.unplanned).reduce((a, e) => a + e.slots.filter(onPlat).length, 0);
        const designs = new Set(es.map((e) => e.design).filter(Boolean)).size;
        const out = es.reduce((a, e) => a + e.slots.filter((x) => onPlat(x) && x.state === "out").length, 0);
        holder.append(
          h(
            "section",
            { class: "week" },
            h("div", { class: "week-head" }, h("h3", {}, `Week of ${dayLabel(parseDay(wk), { month: "long", day: "numeric" })}`), h("span", { class: "muted" }, [plural(designs, "design"), n || !out ? `${plural(n, "post")} planned` : null, out ? `${fmt.format(out)} went out` : null].filter(Boolean).join(" · "))),
            h(
              "div",
              { class: "list" },
              es.map((e) => {
                const d = parseDay(e.date);
                const mine = placed.filter((x) => x.e === e);
                return h(
                  "div",
                  { class: "entry", id: `e-${e.date}` },
                  h("div", { class: "date" }, h("div", { class: "w" }, dayLabel(d, { weekday: "short" })), h("div", { class: "d" }, dayLabel(d))),
                  h("a", { href: href(entryRoute(e)), class: "entry-art", "aria-label": `Open ${e.title}` }, designThumb(e.design, "thumb lg")),
                  h(
                    "div",
                    { class: "entry-name" },
                    h("div", { class: "name" }, h("a", { href: href(entryRoute(e)) }, e.title), e.status === "library" ? h("span", { class: "tagline" }, "library") : null),
                    h("div", { class: "series" }, e.series_title || ""),
                  ),
                  h("div", { class: "slots" }, mine.length ? mine.map(slotPill) : h("span", { class: "muted" }, "No post planned.")),
                );
              }),
            ),
          ),
        );
      }
    })
    .catch((e) => {
      if (my !== token) return;
      holder.replaceChildren(notice(`The calendar was not read: ${e.message}`));
    });
}

// ---- reception -----------------------------------------------------------------

function receptionView(root) {
  const mt = st.metric;
  root.append(
    h(
      "div",
      { class: "toolbar" },
      segButtons(
        "Measure",
        METRICS.map((k) => [k, cap(k)]),
        mt,
        (k) => {
          st.metric = k;
          drawView(true);
        },
      ),
      h("span", { class: "grow" }),
      h("span", { class: "muted reception-note" }),
    ),
  );
  const holder = h("div", {}, h("p", { class: "muted" }, "Reading the stored hours…"));
  root.append(holder);
  const my = token;
  api
    .reception(under(R).days)
    .then((r) => {
      if (my !== token) return;
      root.querySelector(".reception-note").textContent = `${historyNote(r)} Times in ${r.timezone}.`;
      holder.replaceChildren();
      drawReception(holder, r, mt);
    })
    .catch((e) => {
      if (my !== token) return;
      holder.replaceChildren(notice(`Reception was not read: ${e.message}`));
    });
}

function countGaps(r) {
  let n = 0;
  r.hours.forEach((_, i) => {
    const any = Object.values(r.platform_totals).some((ls) => ls.some((l) => isNum(l.values[i]))) || r.followers.some((l) => isNum(l.values[i]));
    if (!any) n++;
  });
  return n;
}

function drawReception(root, r, mt) {
  const status = r.status || M.platforms;
  const ls = (r.platform_totals[mt] || []).filter((l) => l.values.some(isNum));
  const fol = r.followers.filter((l) => l.values.some(isNum));
  const withData = new Set([...Object.values(r.platform_totals).flatMap((x) => x.filter((l) => l.values.some(isNum)).map((l) => l.key)), ...fol.map((l) => l.key)]);
  const without = status.filter((x) => !withData.has(x.platform));
  const gaps = countGaps(r);

  const kp = h("div", { class: "tiles" });
  const tot = newestTotal(M.posts, mt);
  const fl = latestTotal(fol, r.hours);
  const reporting = M.posts.filter((p) => isNum(p.counts?.[mt]));
  kp.append(
    h(
      "div",
      { class: "tile" },
      h("div", { class: "label" }, `Total ${mt}`),
      isNum(tot.total) ? h("div", { class: "value" }, fmt.format(tot.total)) : h("div", { class: "value unreported" }, "Not reported"),
      h("div", { class: "meta" }, isNum(tot.total) ? ["each post's newest, the oldest ", readAt(tot.at, { every: paceOfAll(reporting) }), ` · ${PLATFORMS.filter((p) => reporting.some((x) => x.platform === p)).map(pname).join(", ")}`] : `No platform reports ${mt}.`),
    ),
    h(
      "div",
      { class: "tile" },
      h("div", { class: "label" }, "Followers"),
      isNum(fl.total) ? h("div", { class: "value" }, fmt.format(fl.total)) : h("div", { class: "value unreported" }, DASH),
      h("div", { class: "meta" }, isNum(fl.total) ? [readAt(fl.at, { every: paceOfAll(fol.map((l) => l.key)) }), ` · ${fol.map((l) => pname(l.key)).join(", ")}`] : "No follower count stored."),
    ),
    h("div", { class: "tile" }, h("div", { class: "label" }, `Posts reporting ${mt}`), h("div", { class: "value" }, fmt.format(reporting.length)), h("div", { class: "meta" }, `of ${plural(M.posts.length, "stored post")} · `, readOldest(reporting))),
    h("div", { class: "tile" }, h("div", { class: "label" }, "Platforms with counts"), h("div", { class: "value" }, `${withData.size} of ${status.length}`), h("div", { class: "meta" }, without.length ? `${without.length} not yet${nextStart(without.map((x) => x.platform)) ? `; posting starts ${startLabel(nextStart(without.map((x) => x.platform)))}` : ""}` : "every platform")),
    h("div", { class: "tile" }, h("div", { class: "label" }, "Stored hours"), h("div", { class: "value" }, `${fmt.format(r.hours.length - gaps)} of ${fmt.format(r.hours.length)}`), h("div", { class: "meta" }, `${plural(gaps, "hour")} with no snapshot, shaded in the charts`)),
  );
  root.append(kp);

  const stack = h("div", { class: "stack" });
  root.append(stack);
  // Every platform's followers and counts over time: one card, stacked or lines; platforms with none named.
  const card = platformCard(stack, { id: "console", metrics: receptionMetrics(r), metric: "followers" });
  const empties = status.filter((x) => !fol.some((l) => l.key === x.platform));
  if (empties.length) {
    card.append(
      h("div", { class: "empties-label" }, "No followers stored yet"),
      h(
        "div",
        { class: "empties" },
        empties.map((x) =>
          h(
            "div",
            { class: "mult empty", title: x.detail || undefined },
            h("div", { class: "mult-head" }, swatch(x.platform), pname(x.platform), h("span", { class: "v dash" }, DASH)),
            h("div", { class: "why" }, stateBadge(x.state, x.detail), M.upcoming(x.platform) ? ` · starts ${startLabel(M.upcoming(x.platform))}` : ""),
          ),
        ),
      ),
    );
  }

  const two = h("div", { class: "grid-2" });
  stack.append(two);
  const items = [...r.series]
    .map((x) => ({
      label: x.title,
      value: x.totals[mt],
      tip: [{ label: "posts", value: fmt.format(x.posts) }, ...Object.entries(x.by_platform).map(([p, tt]) => ({ color: pcolor(p), label: pname(p), value: isNum(tt[mt]) ? fmt.format(tt[mt]) : "not reported" }))],
    }))
    .sort((a, b) => (b.value ?? -1) - (a.value ?? -1));
  const sc = chartCard(two, { title: `${cap(mt)} by series`, note: "The newest counts of every post joined to a design in the series. Unlinked posts are not counted." });
  if (items.some((x) => isNum(x.value))) hbars(sc.body, { items, color: "var(--accent)", ariaLabel: `${cap(mt)} by series` });
  else sc.body.append(notice(`No platform reports ${mt}.`));
  sc.table.append(dataTable(["Series", "Posts", cap(mt)], r.series.map((x) => [x.title, fmt.format(x.posts), isNum(x.totals[mt]) ? fmt.format(x.totals[mt]) : DASH])));

  const ph = chartCard(two, { title: `Median ${mt} by posting hour`, note: `Each post's newest count, by the hour it went out (${r.timezone}). Older posts have had longer to collect.` });
  const hrs = r.posting_hour.map((b) => ({
    label: String(b.hour),
    title: `${String(b.hour).padStart(2, "0")}:00`,
    value: isNum(b.median[mt]) ? Math.round(b.median[mt]) : null,
    tip: [
      { label: "posts", value: fmt.format(b.posts) },
      { label: `median ${mt}`, value: isNum(b.median[mt]) ? fmt.format(b.median[mt]) : b.posts ? "not reported" : "no posts" },
    ],
  }));
  if (hrs.some((x) => isNum(x.value))) columns(ph.body, { items: hrs, color: "var(--accent)", ariaLabel: `Median ${mt} by posting hour`, height: 200 });
  else ph.body.append(notice(`No platform reports ${mt}.`));
  ph.table.append(dataTable(["Hour", "Posts", `Median ${mt}`], r.posting_hour.map((b) => [`${String(b.hour).padStart(2, "0")}:00`, fmt.format(b.posts), isNum(b.median[mt]) ? fmt.format(b.median[mt]) : b.posts ? DASH : "no posts"])));
}

// ---- inbox ---------------------------------------------------------------------

function inboxView(root) {
  if (PHONE) {
    root.append(h("section", { class: "gate" }, h("h2", {}, "Waiting for an answer"), waitingCounts(M)));
    return;
  }
  if (!api.inboxRead()) {
    root.append(
      h(
        "section",
        { class: "gate" },
        h("h2", {}, "Read the inbox?"),
        h("p", {}, "The inbox asks every platform's command-line tool for comments waiting for an answer. That takes up to a minute or so."),
        h("p", { class: "muted" }, "A platform held for you runs now, at the screen: its sign-in may ask for your password. Nothing is sent."),
        h(
          "div",
          { class: "row" },
          h(
            "button",
            {
              type: "button",
              class: "btn primary",
              onclick: (e) => {
                e.currentTarget.disabled = true;
                readInbox(root);
              },
            },
            "Read the inbox",
          ),
        ),
      ),
    );
    return;
  }
  readInbox(root);
}

function readInbox(root) {
  const my = token;
  root.replaceChildren(h("p", { class: "muted" }, "Reading every platform's comments…"));
  api
    .inbox()
    .then((v) => {
      if (my !== token) return;
      inboxDoc = v;
      drawNav();
      root.replaceChildren();
      drawInbox(root, v);
    })
    .catch((e) => {
      if (my !== token) return;
      root.replaceChildren(
        notice(`The inbox was not read: ${e.message}`, h("div", { class: "notice-actions" }, h("button", { type: "button", class: "btn", onclick: () => readInbox(root) }, "Try again"))),
      );
    });
}

function drawInbox(root, v) {
  const i = v.inbox;
  const again = h(
    "button",
    {
      type: "button",
      class: "btn small",
      onclick: () => {
        forget("inbox");
        readInbox(root);
      },
    },
    "Read again",
  );
  root.append(
    h(
      "div",
      { class: "toolbar" },
      h(
        "div",
        { class: "chips" },
        i.platforms.map((p) =>
          h(
            "span",
            { class: "chip", title: p.detail || undefined },
            swatch(p.platform),
            pname(p.platform),
            stateBadge(p.state, p.detail),
            p.state === "ok" ? h("span", { class: "w" }, `${plural(p.posts_checked, "post")}${p.truncated ? ", newest only" : ""}`) : null,
          ),
        ),
      ),
      h("span", { class: "grow" }),
      readAt(i.read_at),
      again,
    ),
  );
  const canReply = Object.fromEntries(i.platforms.map((p) => [p.platform, p.can_reply]));
  const list = h("div", { class: "mail-list", role: "listbox", "aria-label": "Comments waiting for an answer" }, h("div", { class: "lh" }, h("span", {}, `${fmt.format(i.unanswered.length)} waiting`), readAt(i.read_at)));
  const thread = h("div", { class: "thread" });
  const postFor = (w) => M.post(w.platform, w.post_id) || { platform: w.platform, id: w.post_id, title: w.post, counts: {} };
  const select = (k, focus = false) => {
    st.inboxSel = k;
    const opts = [...list.querySelectorAll(".msg")];
    opts.forEach((b, j) => {
      b.setAttribute("aria-selected", String(j === k));
      b.tabIndex = j === k ? 0 : -1;
    });
    if (focus) opts[k]?.focus();
    const w = i.unanswered[k];
    if (!w) {
      thread.replaceChildren(h("div", { class: "thread-body" }, h("p", { class: "muted" }, "Nothing is waiting for an answer.")));
      return;
    }
    const p = postFor(w);
    thread.replaceChildren(
      h(
        "div",
        { class: "thread-head" },
        thumb(p, "thumb lg"),
        h(
          "div",
          {},
          h("div", { class: "t" }, M.post(w.platform, w.post_id) ? h("a", { href: href({ view: "post", platform: w.platform, id: w.post_id }) }, w.post || w.post_id) : w.post || w.post_id),
          h("div", { class: "muted" }, platformTag(w.platform), ` · post ${w.post_id} `, threadLink(M, href, w.platform, w.post_id, w.comment_id)),
        ),
      ),
      h(
        "div",
        { class: "thread-body" },
        h(
          "div",
          { class: "bubble" },
          h("div", { class: "avatar", "aria-hidden": "true" }, (w.author || "?").slice(0, 1)),
          h("div", {}, h("div", { class: "who" }, h("strong", {}, w.author || "someone"), ` · ${when(w.created_at)} (${ago(w.created_at)})`), h("div", { class: "b" }, h("div", { class: "text" }, w.text))),
        ),
        w.replies_cut ? h("div", { class: "warn" }, h("span", { class: "dot warning", "aria-hidden": "true" }), "The platform cut this thread short: check it there before answering.") : null,
      ),
      h(
        "div",
        { class: "composer" },
        replyComposer(w, { canReply: !!canReply[w.platform] }),
        M.writes && canReply[w.platform]
          ? h("div", { class: "steps" }, h("span", {}, h("b", {}, "1"), "Preview reads the thread again and runs the tool's dry run"), h("span", {}, h("b", {}, "2"), "Send goes once, exactly as previewed, within ten minutes"))
          : null,
      ),
    );
  };
  i.unanswered.forEach((w, k) => {
    const p = postFor(w);
    list.append(
      h(
        "button",
        {
          type: "button",
          class: "msg",
          role: "option",
          "aria-selected": "false",
          onclick: () => select(k),
          onkeydown: (e) => {
            if (e.key === "ArrowDown") {
              e.preventDefault();
              select(Math.min(i.unanswered.length - 1, k + 1), true);
            } else if (e.key === "ArrowUp") {
              e.preventDefault();
              select(Math.max(0, k - 1), true);
            }
          },
        },
        thumb(p),
        h("div", {}, h("div", { class: "top" }, h("span", { class: "who" }, w.author || "someone"), h("span", { class: "ago" }, ago(w.created_at))), h("div", { class: "ex" }, w.text), h("div", { class: "on" }, `on ${w.post || w.post_id}`)),
      ),
    );
  });
  root.append(h("div", { class: "mail" }, list, thread));
  select(Math.max(0, Math.min(st.inboxSel, i.unanswered.length - 1)));

  const failed = i.platforms.flatMap((p) => (p.failed_posts || []).map((x) => [p.platform, x]));
  if (failed.length) root.append(notice(`${plural(failed.length, "post")} could not be read for comments: ${failed.map(([p, x]) => `${pname(p)} ${typeof x === "string" ? x : x.post_id || x.id || ""}`).join(", ")}.`));

  const replies = v.replies || [];
  const rc = h("section", { class: "card log-card" }, h("div", { class: "card-head" }, h("h3", {}, "Replies sent from here"), h("span", { class: "right muted" }, replies.length ? `newest ${plural(replies.length, "attempt")}` : "")));
  if (replies.length) {
    rc.append(
      h(
        "div",
        { class: "card-body table-scroll-x" },
        h(
          "table",
          { class: "log" },
          h("thead", {}, h("tr", {}, h("th", {}, "When"), h("th", {}, "Platform"), h("th", {}, "Post"), h("th", {}, "Reply"), h("th", {}, "Outcome"))),
          h(
            "tbody",
            {},
            replies.map((x) =>
              h(
                "tr",
                {},
                h("td", { class: "muted", title: x.at }, when(x.at)),
                h("td", {}, platformTag(x.platform)),
                h("td", { class: "mono" }, x.post_id),
                h("td", { class: "detail" }, x.text, x.like ? h("span", { class: "variant" }, "liked") : null),
                h("td", { title: x.detail || undefined }, h("span", { class: `k ${x.outcome === "sent" ? "ok" : x.outcome === "failed" ? "stop" : ""}` }, x.outcome)),
              ),
            ),
          ),
        ),
      ),
    );
  } else {
    rc.append(h("p", { class: "card-note pad" }, "No reply has been sent from this page yet."));
  }
  root.append(rc);

  const wt = v.watcher;
  if (wt && wt.configured) {
    const kind = (k) => (/STOP|FAIL/.test(k) ? "stop" : /RESUMED|OK/.test(k) ? "ok" : "");
    root.append(
      h(
        "section",
        { class: "card log-card", id: "watcher" },
        h(
          "div",
          { class: "card-head" },
          h("h3", {}, "Community watcher"),
          h("span", { class: "chip" }, h("span", { class: `dot ${wt.stopped ? "warning" : "good"}`, "aria-hidden": "true" }), wt.stopped ? `Stopped: ${wt.stopped}` : `Running · last good pass ${ago(wt.last_ok)}`),
        ),
        h("p", { class: "card-note" }, "Its recent events, newest first, read from its log."),
        (wt.problems || []).length ? h("div", { class: "card-body" }, wt.problems.map((x) => h("div", { class: "warn" }, h("span", { class: "dot warning", "aria-hidden": "true" }), x))) : null,
        h(
          "div",
          { class: "card-body table-scroll-x" },
          h(
            "table",
            { class: "log" },
            h(
              "tbody",
              {},
              wt.events.map((e) => h("tr", {}, h("td", { class: "muted" }, e.at), h("td", {}, h("span", { class: `k ${kind(e.kind)}` }, e.kind)), h("td", { class: "detail" }, e.detail, e.post_id ? [" ", threadLink(M, href, wt.platform, e.post_id, e.comment_id)] : null))),
            ),
          ),
        ),
      ),
    );
  }
}

// ---- command palette ---------------------------------------------------------------

let palSel = 0;
let palShown = [];
function paletteItems() {
  const views = VIEWS.map(([k, label, paths]) => ({ group: "Views", label, hint: "view", paths, go: () => go({ view: k }) }));
  const ds = M.designs
    .filter((d) => d.posts.length || M.artOf(d.slug).length || (d.planned || []).length)
    .map((d) => ({ group: "Designs", label: d.title, hint: d.posts.length ? plural(d.posts.length, "post") : "no post yet", slug: d.slug, go: () => go({ view: "design", slug: d.slug }) }));
  const ps = M.posts.map((p) => ({ group: "Posts", label: p.title || p.id, hint: `${pname(p.platform)} · ${p.id}`, post: p, go: () => go({ view: "post", platform: p.platform, id: p.id }) }));
  return [...views, ...ds, ...ps];
}
// A native modal dialog: the page behind it is inert, Escape closes it, and
// focus goes back to whatever opened it.
let palReturn = null;
function openPalette() {
  if (el.palette.open) return;
  palReturn = document.activeElement;
  el.palInput.value = "";
  palSel = 0;
  drawPalette();
  el.palette.showModal();
  el.palInput.focus();
}
function closePalette() {
  if (el.palette?.open) el.palette.close();
}
function drawPalette() {
  const q = el.palInput.value.trim().toLowerCase();
  const all = paletteItems().filter((x) => !q || x.label.toLowerCase().includes(q) || (x.hint || "").toLowerCase().includes(q));
  const byGroup = {};
  for (const x of all) (byGroup[x.group] ||= []).push(x);
  palShown = [];
  el.palList.replaceChildren();
  for (const [g, xs] of Object.entries(byGroup)) {
    el.palList.append(h("li", { class: "group", role: "presentation" }, g));
    for (const x of xs.slice(0, g === "Views" ? 4 : 7)) {
      const k = palShown.length;
      palShown.push(x);
      const lead = x.paths ? h("span", { class: "gl" }, icon(x.paths)) : x.slug ? designThumb(x.slug, "thumb") : thumb(x.post);
      el.palList.append(
        h(
          "li",
          {
            role: "option",
            id: `pal-${k}`,
            "aria-selected": String(k === palSel),
            onclick: () => {
              closePalette();
              x.go();
            },
            onpointermove: () => {
              if (palSel !== k) {
                palSel = k;
                markPal();
              }
            },
          },
          lead,
          h("span", { class: "pl" }, x.label),
          h("span", { class: "k" }, x.hint),
        ),
      );
    }
  }
  if (!palShown.length) el.palList.append(h("li", { class: "group", role: "presentation" }, "Nothing matches."));
  el.palInput.setAttribute("aria-expanded", String(palShown.length > 0));
  markPal();
}
function markPal() {
  const opts = [...el.palList.querySelectorAll("li[role=option]")];
  opts.forEach((o, i) => o.setAttribute("aria-selected", String(i === palSel)));
  if (opts[palSel]) {
    el.palInput.setAttribute("aria-activedescendant", opts[palSel].id);
    opts[palSel].scrollIntoView({ block: "nearest" });
  } else {
    el.palInput.removeAttribute("aria-activedescendant");
  }
}

function onKey(e) {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    if (el.palette.open) closePalette();
    else openPalette();
    return;
  }
  const pal = el.palette.open;
  if (e.key === "Escape") {
    if (document.querySelector("dialog[open]")) return;
    if (pal) closePalette();
    else if (!el.drawer.hidden) closeDrawer();
    return;
  }
  if (!pal) return;
  if (e.key === "ArrowDown") {
    e.preventDefault();
    palSel = Math.min(palShown.length - 1, palSel + 1);
    markPal();
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    palSel = Math.max(0, palSel - 1);
    markPal();
  } else if (e.key === "Enter") {
    e.preventDefault();
    const x = palShown[palSel];
    if (x) {
      closePalette();
      x.go();
    }
  }
}

// ---- views and the skin's contract --------------------------------------------------

function playlistsPage(root) {
  const box = h("div", { class: "pl-wrap" });
  root.append(box);
  return playlistsView(box, M);
}

function divoomPage(root) {
  const box = h("div", { class: "pl-wrap" });
  root.append(box);
  return divoomView(box);
}

function peoplePage(root) {
  const box = h("div", { class: "pl-wrap" });
  root.append(box);
  return peopleView(box, M);
}

const VIEW_FNS = { content: contentView, calendar: calendarView, reception: receptionView, playlists: playlistsPage, people: peoplePage, divoom: divoomPage, inbox: inboxView };

/** A view may return what to call when it goes away. */
let leaveView = null;
function leave() {
  if (typeof leaveView === "function") leaveView();
  leaveView = null;
}

function drawView(keepScroll = false) {
  token++;
  leave();
  hideTip();
  const base = under(R).view;
  const keep = keepScroll ? el.view.scrollTop : 0;
  el.view.replaceChildren();
  el.view.dataset.view = base;
  leaveView = VIEW_FNS[base](el.view);
  el.view.scrollTop = keep;
  if (!keepScroll) window.scrollTo(0, 0);
}

export function mount(root, ctx) {
  CTX = ctx;
  shownKey = null;
  shownModel = null;
  drawerKey = null;
  el = {};
  el.nav = h("nav", { class: "nav", "aria-label": "Views" });
  el.platforms = h("ul", { class: "platform-list" });
  el.crumbs = h("div", { class: "crumbs" });
  el.range = h("div", { class: "range" });
  el.mode = h("span", { class: "pill" });
  el.asof = h("span", { class: "asof" });
  el.view = h("main", { class: "view", tabindex: "-1" });
  el.scrim = h("div", { class: "scrim", hidden: true, onclick: closeDrawer });
  el.drawer = h("aside", { class: "drawer", hidden: true, "aria-label": "Detail" });
  el.palInput = h("input", { type: "text", placeholder: "Search designs, posts and views", autocomplete: "off", "aria-label": "Jump to", role: "combobox", "aria-expanded": "false", "aria-controls": "cs-pal-list", "aria-autocomplete": "list" });
  el.palInput.addEventListener("input", () => {
    palSel = 0;
    drawPalette();
  });
  el.palList = h("ul", { role: "listbox", id: "cs-pal-list", "aria-label": "Results" });
  el.palette = h(
    "dialog",
    {
      class: "palette-wrap",
      "aria-label": "Jump to",
      onclick: (e) => {
        if (e.target === el.palette) closePalette();
      },
      onclose: () => {
        if (palReturn?.isConnected) palReturn.focus();
        palReturn = null;
      },
    },
    h(
      "div",
      { class: "palette" },
      el.palInput,
      el.palList,
      h("div", { class: "palette-foot" }, h("span", {}, h("kbd", {}, "↑"), h("kbd", {}, "↓"), " move"), h("span", {}, h("kbd", {}, "↵"), " open"), h("span", {}, h("kbd", {}, "esc"), " close")),
    ),
  );
  const isMac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
  const sidebar = h(
    "aside",
    { class: "sidebar", "aria-label": "Portal" },
    h("div", { class: "brand" }, h("span", { class: "brand-mark", "aria-hidden": "true" }), h("span", { class: "brand-name" }, "Creator portal")),
    h("button", { type: "button", class: "search-trigger", onclick: openPalette }, icon(ICONS.search, { size: 14 }), h("span", { class: "st-label" }, "Jump to…"), h("kbd", {}, isMac ? "⌘K" : "Ctrl K")),
    el.nav,
    h("div", { class: "side-section platforms" }, h("div", { class: "side-label" }, "Platforms"), el.platforms),
    h("div", { class: "side-foot" }, h("div", { class: "side-label" }, "Look"), skinSwitch({ label: false }), h("div", { class: "foot-row" }, themeSwitch(), el.mode)),
  );
  const main = h(
    "div",
    { class: "main" },
    h("header", { class: "topbar" }, el.crumbs, h("div", { class: "topbar-right" }, el.range, el.asof, refreshButton(() => CTX.reload()))),
    el.view,
  );
  root.append(h("div", { class: "cs-app" }, sidebar, main), el.scrim, el.drawer, el.palette);
  document.addEventListener("keydown", onKey);
  return {
    render(route, model) {
      const changed = model !== shownModel;
      shownModel = model;
      M = model;
      R = route;
      if (changed) {
        inboxDoc = null;
        if (api.inboxRead()) api.inbox().then((v) => {
          inboxDoc = v;
          if (M === model) drawNav();
        }, () => {});
      }
      const back = under(route);
      const base = back.view;
      const key = base === "reception" ? `reception:${back.days}` : base === "calendar" ? `calendar:${back.date || ""}` : base;
      drawNav();
      drawTop();
      if (changed || key !== shownKey) {
        const sameBase = shownKey && shownKey.split(":")[0] === base;
        shownKey = key;
        drawView(changed && sameBase);
      }
      if (route.view === "design" || route.view === "post") openDrawer(route, changed);
      else hideDrawer();
    },
    unmount() {
      leave();
      document.removeEventListener("keydown", onKey);
      hideDrawer();
      closePalette();
      hideTip();
      token++;
    },
  };
}
