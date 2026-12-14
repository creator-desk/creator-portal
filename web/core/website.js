// The brand site's visits, from Cloudflare Web Analytics: one section every
// skin puts under Reception. Counts over all visitors only.

import { api, PHONE } from "./api.js";
import { h, append } from "./dom.js";
import { chartCard, columns, dataTable, hbars } from "./charts.js";
import { fmt, isNum, pname, plural, DASH, PLATFORMS } from "./format.js";
import { readAt } from "./ui.js";

const SOURCES = { direct: "Direct or not said", site: "Within the site", other: "Other sites" };
/** Where a visit came from, in words: a platform's name, or one of SOURCES. */
export const sourceName = (s) => (PLATFORMS.includes(s) ? pname(s) : SOURCES[s] || s);

let regions = null;
/** A country's name from Cloudflare's two-letter code. */
export function countryName(code) {
  if (!code) return "Not said";
  try {
    regions ||= new Intl.DisplayNames(undefined, { type: "region" });
    return regions.of(code) || code;
  } catch {
    return code;
  }
}

/** A page in words: a design's title for /d/<design>/, "Home" for /. */
export function pageName(e, titles = {}) {
  if (e.design) return titles[e.design] || e.design;
  if (e.key === "/" || e.key === "") return "Home";
  return e.key;
}

const STATE_WORDS = {
  token: "No token, or Cloudflare refused it",
  allow: "The keychain asks before reading the token",
  failed: "The last read failed",
};

const dayLabel = (ymd) => new Date(`${ymd}T12:00:00Z`).toLocaleDateString(undefined, { month: "short", day: "numeric", timeZone: "UTC" });

/** The section's numbers drawn into `root`. `w` is /api/website's answer. */
export function drawWebsite(root, w, titles = {}) {
  const r = w.read || {};
  const head = h(
    "div",
    { class: "cp-site-head" },
    h("h2", { class: "cp-site-title" }, "Website"),
    h("p", { class: "cp-site-sub cp-muted" }, w.host || "", r.last_ok ? [" · ", readAt(r.last_ok)] : " · never read"),
  );
  root.append(head);
  if (r.state && !["ok", "waiting"].includes(r.state)) {
    const why = STATE_WORDS[r.state] || `Not read (${r.state})`;
    const fix = r.state === "allow" || r.state === "token" ? (PHONE ? " Read it on your Mac." : " Run `creator-portal website read` at the screen.") : "";
    const badge = h("span", { class: "cp-state cp-tone-serious" }, h("span", { class: "cp-state-dot", "aria-hidden": "true" }), why);
    head.append(h("p", { class: "cp-site-state" }, badge, PHONE || !r.problem ? null : ` ${r.problem}.`, fix));
  }

  const read = w.days.filter((d) => isNum(d.visits));
  const tiles = h(
    "div",
    { class: "cp-site-tiles" },
    tile("Visits", read.length ? w.visits : null),
    tile("Page views", read.length ? w.views : null),
    tile("Days read", `${w.days_read} of ${w.days.length}`),
  );
  root.append(tiles);
  if (!read.length) {
    root.append(h("p", { class: "cp-muted" }, r.last_ok ? "No visits counted in these days." : "No day has been read yet."));
    return;
  }

  if (r.partial) root.append(h("p", { class: "cp-muted cp-site-more" }, "Cloudflare cut the last read's lists short: the smallest pages, sites and countries may be missing. The daily totals are whole."));
  const grid = h("div", { class: "cp-site-grid" });
  root.append(grid);

  const per = chartCard(grid, {
    title: "Visits per day",
    note: "Cloudflare's days, in UTC. A day no read covered has no column.",
    cls: "cp-site-wide",
  });
  const every = w.days.length > 45 ? 14 : w.days.length > 14 ? 7 : 1;
  columns(per.body, {
    ariaLabel: `Visits per day over ${w.days.length} days`,
    every,
    height: 180,
    items: w.days.map((d) => ({
      label: dayLabel(d.day),
      title: dayLabel(d.day),
      value: d.visits,
      tip: isNum(d.visits)
        ? [
            { label: "Visits", value: fmt.format(d.visits) },
            { label: "Page views", value: fmt.format(d.views) },
          ]
        : [{ label: "Not read", value: DASH }],
    })),
  });
  per.table.append(dataTable(["Day", "Visits", "Page views"], w.days.map((d) => [dayLabel(d.day), isNum(d.visits) ? fmt.format(d.visits) : DASH, isNum(d.views) ? fmt.format(d.views) : DASH])));

  ranked(grid, {
    title: "Pages",
    note: "The pages opened; a design's own page is named by its title.",
    list: w.pages,
    more: w.pages_more,
    name: (e) => pageName(e, titles),
    head: ["Page", "Visits", "Page views"],
    first: (e) => (e.design ? `${pageName(e, titles)} (${e.key})` : e.key || "/"),
  });
  ranked(grid, {
    title: "Where visits come from",
    note: "By the referring site. Apps often send none, so some visits from a platform count as direct.",
    list: w.sources,
    more: 0,
    name: (e) => sourceName(e.source),
    head: ["From", "Visits", "Page views"],
    extra: w.referrers.length
      ? dataTable(
          ["Referring site", "Counts as", "Visits"],
          w.referrers.map((e) => [e.key || "(none said)", sourceName(e.source), fmt.format(e.visits)]),
          { text: [1] },
        )
      : null,
  });
  ranked(grid, {
    title: "Countries",
    list: w.countries,
    more: w.countries_more,
    name: (e) => countryName(e.key),
    head: ["Country", "Visits", "Page views"],
  });
}

function tile(label, value) {
  return h("div", { class: "cp-site-tile" }, h("p", { class: "cp-site-tile-label" }, label), h("p", { class: "cp-site-tile-n" }, typeof value === "string" ? value : isNum(value) ? fmt.format(value) : DASH));
}

function ranked(grid, { title, note, list, more, name, head, first = name, extra = null }) {
  const c = chartCard(grid, { title, note });
  if (!list.length) {
    c.body.append(h("p", { class: "cp-muted" }, "None in these days."));
    c.table.append(h("p", { class: "cp-muted" }, "None in these days."));
    return;
  }
  hbars(c.body, {
    ariaLabel: `${title}, by visits`,
    labelWidth: 140,
    items: list.map((e) => ({ label: name(e), value: e.visits, tip: [{ label: "Visits", value: fmt.format(e.visits) }, { label: "Page views", value: fmt.format(e.views) }] })),
  });
  if (more) c.body.append(h("p", { class: "cp-muted cp-site-more" }, `and ${plural(more, "more")}`));
  append(c.table, [dataTable(head, list.map((e) => [first(e), fmt.format(e.visits), fmt.format(e.views)]), { text: [] }), extra]);
}

/**
 * The Website section under Reception: appended now, filled when it is read.
 * Nothing is shown when the site is not set up. `live()` says whether the
 * view is still the one that asked.
 */
export function websiteSection(parent, days, live = () => true) {
  const root = h("section", { class: "cp-site", "aria-label": "Website" });
  parent.append(root);
  Promise.all([api.website(days), api.content().catch(() => null)])
    .then(([w, content]) => {
      if (!live()) return;
      if (!w || !w.configured) return root.remove();
      const titles = Object.fromEntries((content?.designs || []).map((d) => [d.slug, d.title]));
      drawWebsite(root, w, titles);
    })
    .catch((e) => {
      if (!live()) return;
      if (e?.state === "missing") return root.remove();
      root.replaceChildren(h("p", { class: "cp-warn" }, `The website's visits were not read: ${e.message}`));
    });
  return root;
}
