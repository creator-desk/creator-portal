// One reading of the portal's documents, shaped for the views. Every skin
// reads the same model, so a number means the same thing in each.

import { METRICS, PLATFORMS, isNum, isoDate, now, plural, pname, pcolor, paceOf, setPaces, andList } from "./format.js";

export const postKey = (p) => `${p.platform}:${p.id ?? p.post_id}`;

/** The total of one count over posts: null when no post reports it, never 0. */
export function sum(posts, metric) {
  let total = null;
  for (const p of posts) {
    const v = p.counts?.[metric];
    if (isNum(v)) total = (total ?? 0) + v;
  }
  return total;
}

/** Every count summed: {views, likes, ...}, each null when unreported. */
export const sums = (posts) => Object.fromEntries(METRICS.map((m) => [m, sum(posts, m)]));

/** The oldest reading among posts: a total is only as current as its oldest part. */
export function oldest(posts) {
  let o = null;
  for (const p of posts) if (p.as_of && (!o || p.as_of < o)) o = p.as_of;
  return o;
}

/**
 * A headline total of one count: each post's newest reading, and the oldest
 * time among them. Never a line's last hour, which may have read few posts.
 */
export function newestTotal(posts, metric) {
  const counted = posts.filter((p) => isNum(p.counts?.[metric]));
  return { total: sum(counted, metric), at: oldest(counted) };
}

/** The newest stored value of a line and its index, or null. */
export function latest(values) {
  for (let i = (values?.length ?? 0) - 1; i >= 0; i--) if (isNum(values[i])) return { value: values[i], index: i };
  return null;
}

/** The sum of each line's newest stored value, and the oldest of their hours; null when no line has one. */
export function latestTotal(ls, hours) {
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

/** The sum of every platform's line at each hour, a gap wherever one of them has none. */
export function sumLine(ls) {
  const withData = (ls || []).filter((l) => l.values.some(isNum));
  if (!withData.length) return null;
  const n = withData[0].values.length;
  return Array.from({ length: n }, (_, i) => (withData.every((l) => isNum(l.values[i])) ? withData.reduce((a, l) => a + l.values[i], 0) : null));
}

/** The platforms among some lines that have a stored value, in the fixed platform order. */
export const platformsWithData = (ls) => PLATFORMS.filter((p) => (ls || []).some((l) => l.key === p && (l.values || []).some(isNum)));

/** Which platforms a total covers, in words, in the fixed platform order: "every platform" when it is all of them, else their names; "no platform" for none. */
export const platformsNamed = (keys) => (!keys.length ? "no platform" : keys.length >= PLATFORMS.length ? "every platform" : PLATFORMS.filter((p) => keys.includes(p)).map(pname).join(", "));

/** The first stored value of a line and its index, or null. */
export function earliest(values) {
  for (let i = 0; i < (values?.length ?? 0); i++) if (isNum(values[i])) return { value: values[i], index: i };
  return null;
}

/**
 * What a reception document says about where its history begins: the first
 * stored hour when the store starts inside the range, the range's start when
 * the store reaches back past it, or that nothing is stored.
 */
export function historyNote(rec) {
  const lines = [...Object.values(rec?.platform_totals || {}).flat(), ...(rec?.followers || [])];
  if (!lines.some((l) => (l.values || []).some(isNum))) return "No history stored yet.";
  const at = (iso) => new Date(iso).toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
  return rec.history_starts ? `History starts ${at(rec.history_starts)}; nothing is stored before it.` : `From ${at(rec.since)}.`;
}

/** A platform's hours that read only some of its posts, which its totals leave out. */
export const partialHours = (rec, platform) => new Set(rec?.partial?.[platform] || []);

/** Which totals leave hours out, in words, or null. */
export function partialNote(rec) {
  const left = PLATFORMS.map((p) => [p, partialHours(rec, p).size]).filter(([, n]) => n);
  if (!left.length) return null;
  return `Hours that read only some of the posts are left out too: ${left.map(([p, n]) => `${pname(p)}, ${plural(n, "hour")}`).join("; ")}.`;
}

/** The hours in a line that hold no stored value. */
export const missingHours = (values) => (values || []).filter((v) => !isNum(v)).length;

/** A reception line for one platform and count, or null. */
export const lineFor = (rec, metric, platform) => (rec?.platform_totals?.[metric] || []).find((l) => l.key === platform) || null;
export const followersFor = (rec, platform) => (rec?.followers || []).find((l) => l.key === platform) || null;

/** Today's date (yyyy-mm-dd) in a time zone. */
export const localDate = (iso, timeZone) => new Date(iso).toLocaleDateString("en-CA", { timeZone });

/**
 * A calendar's slots, each with its entry and the local day and time it is
 * on: when it is planned, or when its post went out if nothing planned a
 * time. Both are null for one planned only as "posted before …" with no post
 * known: it has no place on a calendar.
 */
export function calendarSlots(doc) {
  return (doc?.entries || []).flatMap((e) =>
    (e.slots || []).map((sl) => {
      const planned = /^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2})/.exec(sl.planned_local || "");
      if (planned) return { e, sl, day: planned[1], time: planned[2] };
      const at = sl.post?.published_at;
      const time = at && new Date(at).toLocaleTimeString("en-GB", { timeZone: doc.timezone, hour: "2-digit", minute: "2-digit" });
      return { e, sl, day: (at && sl.day) || null, time: time || null };
    }),
  );
}

/** Where a calendar entry opens: its design, or the post when no design is known. */
export const entryRoute = (e) => (e.design ? { view: "design", slug: e.design } : { view: "post", platform: e.slots[0].post.platform, id: e.slots[0].post.id });
/** What tells one entry's work from another's: its design, or the one post. */
export const entryKey = (e) => e.design || postKey(e.slots[0].post);

/** A chart note's words for the platforms read less often than hourly; "" when every one is hourly. */
export function paceNote(keys) {
  const by = new Map();
  for (const k of keys) if (paceOf(k) > 1) by.set(paceOf(k), [...(by.get(paceOf(k)) || []), pname(k)]);
  return [...by].map(([n, names]) => `${andList(names)} ${names.length > 1 ? "are" : "is"} read every ${n} hours: a line joins one reading to the next.`).join(" ");
}

/**
 * Reception's counts for platformCard: followers, then each post count,
 * each a series per platform that has a reading, in the fixed platform order.
 */
export function receptionMetrics(rec) {
  const line = (l, partial) => ({ key: l.key, label: pname(l.key), color: pcolor(l.key), values: l.values, every: paceOf(l.key), partial });
  const has = (l) => l.values.some(isNum);
  const order = (ls) => PLATFORMS.map((p) => ls.find((l) => l.key === p)).filter((l) => l && has(l));
  const fol = order(rec?.followers || []);
  return [
    { key: "followers", label: "followers", hours: rec?.hours || [], series: fol.map((l) => line(l)), note: paceNote(fol.map((l) => l.key)) },
    ...METRICS.map((mt) => {
      const ls = order(rec?.platform_totals?.[mt] || []);
      return {
        key: mt,
        label: mt,
        hours: rec?.hours || [],
        series: ls.map((l) => line(l, partialHours(rec, l.key))),
        note: [`Summed over each platform's stored posts.`, partialNote(rec), paceNote(ls.map((l) => l.key))].filter(Boolean).join(" "),
      };
    }),
  ];
}

export function model({ status, content, art }) {
  setPaces(status.platforms);
  const designs = content.designs || [];
  const unjoined = content.unjoined || [];
  const bySlug = new Map(designs.map((d) => [d.slug, d]));
  const posts = [];
  for (const d of designs) for (const p of d.posts) posts.push({ ...p, designTitle: d.title });
  for (const p of unjoined) posts.push({ ...p, design: null, designTitle: null });
  const byKey = new Map(posts.map((p) => [postKey(p), p]));
  const artMap = art?.designs || {};
  const states = new Map((status.platforms || []).map((p) => [p.platform, p]));
  const seriesTitles = new Map();
  for (const d of designs) if (d.series && d.series_title) seriesTitles.set(d.series, d.series_title);

  const m = {
    status,
    writes: !!status.writes,
    platforms: PLATFORMS.map((p) => states.get(p) || { platform: p, state: "never", detail: null }),
    stateOf: (p) => states.get(p) || { platform: p, state: "never", detail: null },
    /** The day the plan starts posting on a platform (YYYY-MM-DD), or null. */
    startOf: (p) => content.starts?.[p] || null,
    designs,
    design: (slug) => bySlug.get(slug) || null,
    titleOf: (slug) => bySlug.get(slug)?.title || slug,
    seriesTitle: (series) => seriesTitles.get(series) || null,
    posts,
    post: (platform, id) => byKey.get(`${platform}:${id}`) || null,
    postsOf: (slug) => bySlug.get(slug)?.posts || [],
    unjoined,
    /** Unjoined posts whose title names a design: the page offers to link them. */
    suggested: unjoined.filter((p) => p.suggested && bySlug.has(p.suggested)),
    /** The variants of a design that have art: ["art"], ["art", "face"], or []. */
    artOf: (slug) => artMap[slug] || [],
    hasArt: (slug, variant = "art") => (artMap[slug] || []).includes(variant),
    /** Designs with at least one post, newest post first. */
    live: designs
      .filter((d) => d.posts.length)
      .sort((a, b) => newest(b.posts).localeCompare(newest(a.posts))),
  };

  /**
   * The art to show for a post: its design's, in the variant it was posted
   * as when there is one, or a suggested design's, marked as a suggestion.
   */
  m.postArt = (p) => {
    const slug = p.design || p.suggested;
    if (!slug) return null;
    const variants = m.artOf(slug);
    const want = p.variant === "face" && variants.includes("face") ? "face" : "art";
    const variant = variants.includes(want) ? want : variants[0];
    return { slug, variant: variant || null, suggested: !p.design };
  };

  /** Platforms with at least one post. */
  m.active = PLATFORMS.filter((pl) => posts.some((p) => p.platform === pl));
  /** A platform with no post yet whose plan starts after today: what it says instead of counts. */
  m.upcoming = (pl) => {
    const start = m.startOf(pl);
    return !m.active.includes(pl) && start && start > isoDate(new Date(now())) ? start : null;
  };
  return m;
}

const newest = (posts) => posts.reduce((a, p) => (p.published_at && p.published_at > a ? p.published_at : a), "");
