// Charts for every skin: SVG drawn from the data with code. One axis per
// chart, from zero. Readings further apart than a platform's pace are joined
// by a dashed or faded stretch across the hours between, which are shaded:
// those hours have no reading, and the hover layer and the table say so
// rather than give a number. A series read every few hours (`every`) draws a
// line from one reading to the next. Every chart has a hover layer that also
// answers the keyboard, and a table twin (chartCard). Colours come from CSS
// variables each skin defines for light and dark; text never wears them.

import { h, s } from "./dom.js";
import { fmt, compact, hourLabel, isNum, cap, DASH } from "./format.js";

// ---- tooltip -----------------------------------------------------------------

let tipEl = null;
function tip() {
  if (!tipEl) {
    tipEl = h("div", { class: "cp-tooltip", role: "tooltip", hidden: true });
    document.body.append(tipEl);
  }
  return tipEl;
}

/** rows: [{label, value, color?}]; values lead, labels follow. */
export function showTip(at, title, rows) {
  const t = tip();
  t.replaceChildren();
  if (title) t.append(h("div", { class: "cp-tt-title" }, title));
  for (const r of rows || []) {
    const key = h("span", { class: "cp-tt-key" });
    if (r.color) key.style.background = r.color;
    t.append(h("div", { class: "cp-tt-row" }, r.color ? key : null, h("strong", {}, r.value), h("span", {}, r.label)));
  }
  t.hidden = false;
  let cx, cy;
  if (at instanceof Element) {
    const b = at.getBoundingClientRect();
    cx = b.left + b.width / 2;
    cy = b.top;
  } else {
    cx = at.clientX;
    cy = at.clientY;
  }
  const x = Math.min(cx + 14, window.innerWidth - t.offsetWidth - 8);
  const y = Math.min(cy + 14, window.innerHeight - t.offsetHeight - 8);
  t.style.left = `${Math.max(8, x)}px`;
  t.style.top = `${Math.max(8, y)}px`;
}
export const hideTip = () => {
  if (tipEl) tipEl.hidden = true;
};

// ---- helpers -----------------------------------------------------------------

export function niceMax(max) {
  if (!(max > 0)) return 1;
  const pow = Math.pow(10, Math.floor(Math.log10(max)));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * pow >= max) return m * pow;
  return 10 * pow;
}
/**
 * How many equal steps split 0..max so every tick is a round number
 * (25 in 5 steps of 5, never 4 of 6.25). Compact axes take 2 or 1.
 */
export function axisSteps(max, compact = false) {
  const round = (st) => {
    const p = Math.pow(10, Math.floor(Math.log10(st)));
    return (compact ? [1, 2, 2.5, 5, 10] : [1, 2, 5, 10]).some((x) => Math.abs(st / p - x) < 1e-9);
  };
  const options = compact ? [2, 1] : [4, 5];
  return options.find((n) => max > 0 && round(max / n)) ?? options[0];
}
const tick = (v, max) => (max >= 10000 ? compact.format(v) : fmt.format(v));
const widthOf = (parent, fallback = 760) => Math.max(240, Math.round(parent.getBoundingClientRect().width) || fallback);

/** For each hour, whether it has a reading or lies between two readings at most `every` hours apart. */
export function covered(values, every = 1) {
  const out = values.map(isNum);
  let last = -1;
  values.forEach((v, i) => {
    if (!isNum(v)) return;
    if (last >= 0 && i - last <= every) out.fill(true, last + 1, i);
    last = i;
  });
  return out;
}
const coveredOf = (sr) => (sr._covered ??= covered(sr.values, sr.every || 1));

/**
 * The path of one series and the lone points. Readings more than `every`
 * hours apart break the line, or with `join` are joined by a second path,
 * `dashed`, which the chart draws fainter: the hours it crosses have no
 * reading, and `ends` holds the readings on either side of each join.
 */
export function pathFor(values, x, y, every = 1, { join = false } = {}) {
  let d = "";
  let dashed = "";
  let run = 0;
  let last = -1;
  const lone = [];
  const ends = [];
  values.forEach((v, i) => {
    if (!isNum(v)) return;
    const at = `${x(i).toFixed(1)},${y(v).toFixed(1)}`;
    if (last >= 0 && i - last > every) {
      if (join) {
        dashed += `M${x(last).toFixed(1)},${y(values[last]).toFixed(1)}L${at}`;
        ends.push(last, i);
        d += `M${at}`;
        run++;
        last = i;
        return;
      }
      if (run === 1) lone.push(last);
      run = 0;
    }
    d += `${run ? "L" : "M"}${at}`;
    run++;
    last = i;
  });
  if (run === 1) lone.push(last);
  return { d, lone, dashed, ends: [...new Set(ends)] };
}

/** A series' value at an hour in words. `partial` holds the hours whose snapshot read only some posts. */
export const said = (sr, hours, i) =>
  isNum(sr.values[i]) ? fmt.format(sr.values[i]) : sr.partial?.has(hours[i]) ? "some posts not read" : coveredOf(sr)[i] ? `between readings, every ${sr.every} hours` : "no snapshot";

/** [start, end) index ranges where no series has a reading or lies between two: the shaded gaps. */
export function gaps(n, series) {
  const out = [];
  let start = -1;
  for (let i = 0; i <= n; i++) {
    const empty = i < n && series.every((sr) => !coveredOf(sr)[i]);
    if (empty && start < 0) start = i;
    if (!empty && start >= 0) {
      out.push([start, i]);
      start = -1;
    }
  }
  return out;
}

/** Shaded gaps, the y grid from zero and the hour ticks of a chart over hours. */
function hourAxes(root, { m, iw, H, x, y, ymax, hours, compactAxis }) {
  const n = hours.length;
  const steps = axisSteps(ymax, compactAxis);
  for (let k = 0; k <= steps; k++) {
    const v = (ymax * k) / steps;
    s("line", { class: k ? "cp-grid" : "cp-axis", x1: m.l, x2: m.l + iw, y1: y(v), y2: y(v) }, root);
    s("text", { x: m.l - 6, y: y(v) + 4, "text-anchor": "end" }, root).textContent = tick(v, ymax);
  }
  const ticks = Math.min(n, compactAxis ? 2 : Math.max(2, Math.min(5, Math.floor(iw / 105))));
  const span = n ? new Date(hours[n - 1]) - new Date(hours[0]) : 0;
  for (let k = 0; k < ticks; k++) {
    const i = ticks === 1 ? 0 : Math.round((k * (n - 1)) / (ticks - 1));
    const anchor = k === 0 ? "start" : k === ticks - 1 ? "end" : "middle";
    const withDay = span > 20 * 3600e3 || k === 0;
    s("text", { x: x(i), y: H - 7, "text-anchor": anchor }, root).textContent = hourLabel(hours[i], withDay);
  }
}

/** Arrow keys step through `count` positions; Escape or blur hides. */
function keyboard(root, count, show, hide) {
  root.setAttribute("tabindex", "0");
  let at = -1;
  root.addEventListener("keydown", (e) => {
    if (!count) return;
    if (e.key === "ArrowRight" || e.key === "ArrowDown") at = Math.min(count - 1, at + 1);
    else if (e.key === "ArrowLeft" || e.key === "ArrowUp") at = at < 0 ? count - 1 : Math.max(0, at - 1);
    else if (e.key === "Home") at = 0;
    else if (e.key === "End") at = count - 1;
    else if (e.key === "Escape") {
      at = -1;
      hide();
      return;
    } else return;
    e.preventDefault();
    show(at);
  });
  root.addEventListener("focus", () => {
    if (at < 0) at = count - 1;
    if (count) show(at);
  });
  root.addEventListener("blur", hide);
}

// ---- sparkline ---------------------------------------------------------------

/** One series on its own scale, gaps joined by a dashed stretch, no axes: the number it belongs to is printed beside it. */
export function sparkline(values, { color = "var(--accent)", width = 88, height = 24, cls = "cp-spark", wash = false, zero = false, every = 1 } = {}) {
  const root = s("svg", { class: cls, viewBox: `0 0 ${width} ${height}`, preserveAspectRatio: "none", "aria-hidden": "true" });
  const vals = (values || []).filter(isNum);
  if (!vals.length) return root;
  const lo = zero ? 0 : Math.min(...vals);
  const hi = Math.max(...vals);
  const pad = 2;
  const n = values.length;
  const x = (i) => (n <= 1 ? width / 2 : (i * (width - 2 * pad)) / (n - 1) + pad);
  const y = (v) => (hi === lo ? height / 2 : height - pad - ((v - lo) / (hi - lo)) * (height - 2 * pad));
  if (wash) {
    let run = [];
    const flush = () => {
      if (run.length > 1) {
        const a = run.map((i) => `${x(i).toFixed(1)},${y(values[i]).toFixed(1)}`).join("L");
        const p = s("path", { d: `M${x(run[0])},${height}L${a}L${x(run.at(-1))},${height}Z`, class: "cp-wash" }, root);
        p.style.fill = color;
      }
      run = [];
    };
    const joined = covered(values, every);
    values.forEach((v, i) => (isNum(v) ? run.push(i) : joined[i] ? null : flush()));
    flush();
  }
  const { d, lone, dashed } = pathFor(values, x, y, every, { join: true });
  const p = s("path", { d, fill: "none", "stroke-width": 1.5, "stroke-linejoin": "round", "stroke-linecap": "round", "vector-effect": "non-scaling-stroke" }, root);
  p.style.stroke = color;
  if (dashed) s("path", { d: dashed, fill: "none", class: "cp-joined", "stroke-width": 1.5, "vector-effect": "non-scaling-stroke" }, root).style.stroke = color;
  for (const i of lone) s("circle", { cx: x(i), cy: y(values[i]), r: 1.6 }, root).style.fill = color;
  return root;
}

// ---- card with a table twin ---------------------------------------------------

/**
 * A chart card: title, note, optional controls, and a Chart/Table switch.
 * Returns {card, body, table}; draw the chart into body and the table into table.
 */
export function chartCard(parent, { title, note, controls = [], cls = "" }) {
  const c = h("section", { class: `cp-card ${cls}`.trim() });
  const bChart = h("button", { type: "button", "aria-pressed": "true" }, "Chart");
  const bTable = h("button", { type: "button", "aria-pressed": "false" }, "Table");
  const sw = h("div", { class: "cp-seg", role: "group", "aria-label": `${title}: chart or table` }, bChart, bTable);
  const body = h("div", { class: "cp-card-body" });
  const table = h("div", { class: "cp-card-body cp-table-scroll", hidden: true });
  const set = (t) => {
    bChart.setAttribute("aria-pressed", String(!t));
    bTable.setAttribute("aria-pressed", String(t));
    body.hidden = t;
    table.hidden = !t;
  };
  bChart.addEventListener("click", () => set(false));
  bTable.addEventListener("click", () => set(true));
  c.append(h("div", { class: "cp-card-head" }, h("h3", {}, title), h("div", { class: "cp-card-tools" }, ...controls, sw)));
  if (note) c.append(h("p", { class: "cp-card-note" }, note));
  c.append(body, table);
  parent.append(c);
  return { card: c, body, table };
}

/** A table twin for a chart. The first column heads each row; the others
 * align right as numbers, except the columns named in `text`. */
export function dataTable(head, rows, { cls = "cp-data", text = [] } = {}) {
  const num = head.map((_, i) => i > 0 && !text.includes(i));
  return h(
    "table",
    { class: cls },
    h("thead", {}, h("tr", {}, head.map((x, i) => h("th", { class: num[i] ? "num" : "", scope: "col" }, x)))),
    h("tbody", {}, rows.map((r) => h("tr", {}, r.map((v, i) => h(i ? "td" : "th", { class: num[i] ? "num" : "", scope: i ? undefined : "row" }, v))))),
  );
}

/** A legend: a key that mirrors the mark (line or rect) beside each name. */
export function legend(series, { mark = "line" } = {}) {
  return h(
    "div",
    { class: "cp-legend" },
    series.map((sr) => {
      const key = h("span", { class: mark === "line" ? "cp-key-line" : "cp-key-rect" });
      key.style.background = sr.color;
      return h("span", { class: "cp-legend-item" }, key, sr.label);
    }),
  );
}

// ---- lines over hours ---------------------------------------------------------

/** The height of an end label: its value and its name. */
const TAG_H = 26;

/**
 * Places labels wanted at `at` (each a y) so that none is nearer than `gap`
 * to the next, keeping their order and each as near its wish as the others
 * allow, within [top, bottom] when they fit. Returns them with `y` set.
 */
export function spread(tags, gap, top, bottom) {
  const out = [...tags].sort((a, b) => a.at - b.at).map((t) => ({ ...t, y: t.at }));
  for (let i = 0; i < out.length; i++) out[i].y = Math.max(out[i].y, top + i * gap, i ? out[i - 1].y + gap : -Infinity);
  for (let i = out.length - 1; i >= 0; i--) {
    const room = bottom - (out.length - 1 - i) * gap;
    out[i].y = Math.max(Math.min(out[i].y, room, i < out.length - 1 ? out[i + 1].y - gap : Infinity), top + i * gap);
  }
  return out;
}

/**
 * series: [{label, color, values, every}] with values aligned to hours, null
 * for "no snapshot"; `every`, the hours between the series' readings. One y axis from zero. End labels name each series at its last
 * value when there are at most four; a legend is added for two or more.
 */
export function lines(parent, { hours, series, width, height = 240, compactAxis = false, endLabels = series.length <= 4, ariaLabel = "chart", legendFor = series.length > 1 && !endLabels, join = true }) {
  width = width || widthOf(parent);
  if (legendFor) parent.append(legend(series));
  const m = { t: 14, r: endLabels ? 96 : 14, b: 26, l: compactAxis ? 34 : 48 };
  const W = width;
  const H = height;
  const iw = W - m.l - m.r;
  const ih = H - m.t - m.b;
  const n = hours.length;
  let max = 0;
  for (const sr of series) for (const v of sr.values) if (isNum(v) && v > max) max = v;
  const ymax = niceMax(max);
  const x = (i) => m.l + (n <= 1 ? iw / 2 : (i * iw) / (n - 1));
  const y = (v) => m.t + ih - (v / ymax) * ih;
  const root = s("svg", { class: "cp-chart", viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": ariaLabel });

  for (const [a, b] of gaps(n, series)) {
    const x0 = a === 0 ? m.l : (x(a - 1) + x(a)) / 2;
    const x1 = b === n ? m.l + iw : (x(b - 1) + x(b)) / 2;
    s("rect", { class: "cp-gap", x: x0, y: m.t, width: Math.max(1, x1 - x0), height: ih }, root);
  }
  hourAxes(root, { m, iw, H, x, y, ymax, hours, compactAxis });
  const tags = [];
  for (const sr of series) {
    const { d, lone, dashed, ends } = pathFor(sr.values, x, y, sr.every || 1, { join });
    const p = s("path", { d, fill: "none", class: "cp-line", "stroke-width": 2, "stroke-linejoin": "round", "stroke-linecap": "round" }, root);
    p.style.stroke = sr.color;
    if (dashed) s("path", { d: dashed, fill: "none", class: "cp-line cp-joined", "stroke-width": 2, "stroke-linecap": "round" }, root).style.stroke = sr.color;
    for (const i of [...lone, ...ends]) {
      const c = s("circle", { cx: x(i), cy: y(sr.values[i]), r: 4, "stroke-width": 2, class: "cp-dot" }, root);
      c.style.fill = sr.color;
    }
    if (endLabels) {
      const last = sr.values.reduce((a, v, i) => (isNum(v) ? i : a), -1);
      if (last >= 0) {
        const c = s("circle", { cx: x(last), cy: y(sr.values[last]), r: 4, "stroke-width": 2, class: "cp-dot" }, root);
        c.style.fill = sr.color;
        tags.push({ sr, last, at: y(sr.values[last]) });
      }
    }
  }
  // Each end label is two lines (value, then name) around its line's last
  // value; labels that would touch are spread apart, in their lines' order.
  for (const t of spread(tags, TAG_H, m.t + 10, H - m.b - 12)) {
    s("text", { class: "cp-label", x: x(t.last) + 9, y: t.y - 2 }, root).textContent = fmt.format(t.sr.values[t.last]);
    s("text", { x: x(t.last) + 9, y: t.y + 11 }, root).textContent = t.sr.label;
  }
  const cross = s("line", { class: "cp-cross", y1: m.t, y2: m.t + ih }, root);
  cross.style.display = "none";
  const dots = series.map((sr) => {
    const c = s("circle", { r: 4, "stroke-width": 2, class: "cp-dot" }, root);
    c.style.fill = sr.color;
    c.style.display = "none";
    return c;
  });
  const showAt = (i, at) => {
    cross.setAttribute("x1", x(i));
    cross.setAttribute("x2", x(i));
    cross.style.display = "";
    series.forEach((sr, k) => {
      const v = sr.values[i];
      dots[k].style.display = isNum(v) ? "" : "none";
      if (isNum(v)) {
        dots[k].setAttribute("cx", x(i));
        dots[k].setAttribute("cy", y(v));
      }
    });
    showTip(
      at,
      hourLabel(hours[i]),
      series
        .map((sr) => ({ color: sr.color, label: sr.label, v: sr.values[i], said: said(sr, hours, i) }))
        .sort((a, b) => (b.v ?? -1) - (a.v ?? -1))
        .map((r) => ({ color: r.color, label: r.label, value: r.said })),
    );
  };
  const hide = () => {
    cross.style.display = "none";
    dots.forEach((d) => (d.style.display = "none"));
    hideTip();
  };
  const hit = s("rect", { class: "cp-hit", x: m.l, y: m.t, width: Math.max(0, iw), height: Math.max(0, ih) }, root);
  hit.addEventListener("pointermove", (evt) => {
    if (!n) return;
    const box = root.getBoundingClientRect();
    const px = ((evt.clientX - box.left) / box.width) * W;
    showAt(Math.max(0, Math.min(n - 1, Math.round(((px - m.l) / iw) * (n - 1)))), evt);
  });
  hit.addEventListener("pointerleave", hide);
  keyboard(root, n, (i) => showAt(i, cross), hide);
  parent.append(root);
  return root;
}

/** The table twin of `lines`: every hour, and why where there is no number. */
export function linesTable(hours, series) {
  return dataTable(
    ["Hour", ...series.map((sr) => sr.label)],
    hours.map((hr, i) => [hourLabel(hr), ...series.map((sr) => said(sr, hours, i))]),
  );
}

// ---- stacked areas over hours ---------------------------------------------------

/**
 * What one series draws at each hour of a stack, and why: "read", its
 * reading; "between", on the straight line between two readings at most
 * `every` hours apart, or within `every` hours after the last one; "joined",
 * on that line across a longer gap, where no snapshot read it; "held", its
 * last reading carried on past that. Before its first reading it draws
 * nothing (null).
 */
export function stackValues(values, every = 1) {
  const n = values.length;
  const drawn = new Array(n).fill(null);
  const kind = new Array(n).fill(null);
  let last = -1;
  values.forEach((v, i) => {
    if (!isNum(v)) return;
    if (last >= 0)
      for (let j = last + 1; j < i; j++) {
        drawn[j] = values[last] + ((v - values[last]) * (j - last)) / (i - last);
        kind[j] = i - last <= every ? "between" : "joined";
      }
    drawn[i] = v;
    kind[i] = "read";
    last = i;
  });
  if (last >= 0)
    for (let j = last + 1; j < n; j++) {
      drawn[j] = values[last];
      kind[j] = j - last <= every ? "between" : "held";
    }
  return { drawn, kind, last };
}

/**
 * Platforms whose colours must not touch in a stack: the dataviz palette
 * validator fails these pairs in light or dark (colour-vision separation or
 * the normal-vision floor). Any other pair passes in both.
 */
export const CLASH = new Set(["instagram|threads", "instagram|tiktok", "instagram|youtube", "facebook|tiktok", "facebook|youtube", "threads|youtube"]);
const clash = (a, b) => CLASH.has(`${a}|${b}`) || CLASH.has(`${b}|${a}`);

/**
 * The series in stacking order, bottom first: the steadiest (least spread
 * around its mean) lowest, unless that puts two clashing colours side by
 * side; then the first order, closest to it, where none touch. When no
 * order avoids a clash, the steadiest-first one.
 */
export function stackOrder(series) {
  const spread = (sr) => {
    const v = sr.values.filter(isNum);
    const mean = v.reduce((a, b) => a + b, 0) / (v.length || 1);
    if (v.length < 2 || !(mean > 0)) return Infinity;
    return Math.sqrt(v.reduce((a, b) => a + (b - mean) ** 2, 0) / v.length) / mean;
  };
  const steady = series
    .map((sr, i) => ({ sr, i, k: spread(sr) }))
    .sort((a, b) => (a.k === b.k ? a.i - b.i : a.k < b.k ? -1 : 1))
    .map((x) => x.sr);
  // Depth-first in steadiness order, so the first order found is the closest to it.
  const walk = (done, left) => {
    if (!left.length) return done;
    for (const sr of left) {
      if (done.length && clash(done.at(-1).key, sr.key)) continue;
      const found = walk([...done, sr], left.filter((x) => x !== sr));
      if (found) return found;
    }
    return null;
  };
  return walk([], steady) || steady;
}

/**
 * The stack's total at each hour: the sum of what every series draws, null
 * where none draws, and `estimated` where any part of it is not a reading.
 */
export function stackTotal(layers, n) {
  return Array.from({ length: n }, (_, i) => {
    const on = layers.filter((l) => l.drawn[i] !== null);
    if (!on.length) return { value: null, estimated: false };
    return { value: on.reduce((a, l) => a + l.drawn[i], 0), estimated: on.some((l) => l.kind[i] !== "read") };
  });
}

const faint = (k) => k === "joined" || k === "held";

/** A layer's value at an hour in words, for the hover layer and the table. */
export function layerSaid(l, hours, i) {
  const k = l.kind[i];
  if (k === "read") return fmt.format(l.drawn[i]);
  if (l.sr.partial?.has(hours[i])) return "some posts not read";
  if (k === null) return "not read yet";
  if (k === "held") return `${fmt.format(l.drawn[l.last])}, read ${hourLabel(hours[l.last])}`;
  return k === "joined" ? "no snapshot" : "between readings";
}
const totalSaid = (t) => (isNum(t.value) ? `${t.estimated ? "about " : ""}${fmt.format(Math.round(t.value))}` : DASH);

/**
 * Areas stacked bottom to top, steadiest lowest, on one axis from zero; the
 * top edge is their sum. Stretches with no reading (joined across a gap, or
 * a last reading held) are drawn faded. Tapping a band calls onPick with its
 * series.
 */
export function stacked(parent, { hours, series, width, height = 260, ariaLabel = "chart", totalLabel = "all platforms", onPick }) {
  width = width || widthOf(parent);
  const n = hours.length;
  const layers = stackOrder(series).map((sr) => ({ sr, ...stackValues(sr.values, sr.every || 1) }));
  const base = new Array(n).fill(0);
  for (const l of layers) {
    l.lo = [...base];
    l.drawn.forEach((v, i) => v !== null && (base[i] += v));
    l.hi = [...base];
  }
  const totals = stackTotal(layers, n);
  const m = { t: 34, r: 14, b: 26, l: 48 };
  const W = width;
  const H = height;
  const iw = W - m.l - m.r;
  const ih = H - m.t - m.b;
  const ymax = niceMax(Math.max(0, ...base));
  const x = (i) => m.l + (n <= 1 ? iw / 2 : (i * iw) / (n - 1));
  const y = (v) => m.t + ih - (v / ymax) * ih;
  const root = s("svg", { class: "cp-chart cp-stacked", viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": ariaLabel });
  for (const [a, b] of gaps(n, series)) {
    const x0 = a === 0 ? m.l : (x(a - 1) + x(a)) / 2;
    const x1 = b === n ? m.l + iw : (x(b - 1) + x(b)) / 2;
    s("rect", { class: "cp-gap", x: x0, y: m.t, width: Math.max(1, x1 - x0), height: ih }, root);
  }
  hourAxes(root, { m, iw, H, x, y, ymax, hours });
  const pt = (i, v) => `${x(i).toFixed(1)},${y(v).toFixed(1)}`;
  for (const l of layers) {
    // Runs of hours it draws, cut where a stretch turns faded or back.
    let run = [];
    const flush = () => {
      if (run.length > 1) {
        const top = run.map((i) => pt(i, l.hi[i])).join("L");
        const bottom = [...run].reverse().map((i) => pt(i, l.lo[i])).join("L");
        const band = s("path", { class: `cp-band${run.faint ? " cp-band-faint" : ""}`, d: `M${top}L${bottom}Z` }, root);
        band.style.fill = l.sr.color;
        s("path", { class: "cp-band-edge", d: `M${top}`, fill: "none" }, root);
      }
      run = [];
    };
    for (let i = 0; i < n; i++) {
      if (l.drawn[i] === null) {
        flush();
        continue;
      }
      const seg = i + 1 < n && l.drawn[i + 1] !== null ? faint(l.kind[i]) || faint(l.kind[i + 1]) : null;
      if (!run.length) run.faint = seg;
      run.push(i);
      if (seg !== null && seg !== run.faint) {
        flush();
        run.faint = seg;
        run.push(i);
      }
    }
    flush();
  }
  const lastAt = totals.reduce((a, t, i) => (isNum(t.value) ? i : a), -1);
  if (lastAt >= 0) {
    const t = totals[lastAt];
    s("circle", { cx: x(lastAt), cy: y(t.value), r: 4, "stroke-width": 2, class: "cp-dot cp-dot-total" }, root);
    // The newest total, named above the plot, where a phone has room for it.
    const head = s("text", { x: m.l, y: 14 }, root);
    s("tspan", { class: "cp-label" }, head).textContent = totalSaid(t);
    s("tspan", {}, head).textContent = ` ${totalLabel}, ${hourLabel(hours[lastAt])}`;
  }
  const cross = s("line", { class: "cp-cross", y1: m.t, y2: m.t + ih }, root);
  cross.style.display = "none";
  const showAt = (i, at) => {
    cross.setAttribute("x1", x(i));
    cross.setAttribute("x2", x(i));
    cross.style.display = "";
    showTip(at, hourLabel(hours[i]), [
      { label: totalLabel, value: totalSaid(totals[i]) },
      ...[...layers].reverse().map((l) => ({ color: l.sr.color, label: l.sr.label, value: layerSaid(l, hours, i) })),
    ]);
  };
  const hide = () => {
    cross.style.display = "none";
    hideTip();
  };
  const at = (evt) => {
    const box = root.getBoundingClientRect();
    const px = ((evt.clientX - box.left) / box.width) * W;
    const py = ((evt.clientY - box.top) / box.height) * H;
    const i = Math.max(0, Math.min(n - 1, Math.round(((px - m.l) / iw) * (n - 1))));
    const v = ((m.t + ih - py) / ih) * ymax;
    return { i, layer: layers.find((l) => l.drawn[i] !== null && v >= l.lo[i] && v <= l.hi[i]) };
  };
  const hit = s("rect", { class: "cp-hit", x: m.l, y: m.t, width: Math.max(0, iw), height: Math.max(0, ih) }, root);
  hit.addEventListener("pointermove", (evt) => n && showAt(at(evt).i, evt));
  hit.addEventListener("pointerleave", hide);
  if (onPick)
    hit.addEventListener("click", (evt) => {
      const { layer } = at(evt);
      if (layer) {
        hide();
        onPick(layer.sr);
      }
    });
  keyboard(root, n, (i) => showAt(i, cross), hide);
  parent.append(root);
  return { root, layers, totals };
}

/** The table twin of `stacked`: every hour, the total and each series, and why where there is no number. */
export function stackedTable(hours, series, totalLabel = "All platforms") {
  const layers = series.map((sr) => ({ sr, ...stackValues(sr.values, sr.every || 1) }));
  const totals = stackTotal(layers, hours.length);
  return dataTable(
    ["Hour", totalLabel, ...series.map((sr) => sr.label)],
    hours.map((hr, i) => [hourLabel(hr), totalSaid(totals[i]), ...layers.map((l) => layerSaid(l, hours, i))]),
  );
}

// ---- one card for every platform's count ----------------------------------------

const remembered = new Map();

/**
 * One card for a count across platforms, with a pick of count, a Stacked or
 * Lines switch, and a legend whose names (or a band) show one platform alone
 * on its own axis. metrics: [{key, label, series, note}], series as for
 * `lines`. Its choices last while the page is open, under `id`.
 */
export function platformCard(parent, { id = "platforms", metrics, metric, notes = [], cls = "" }) {
  const shown = metrics.filter((mt) => mt.series.length);
  const st = remembered.get(id) || { metric: metric || shown[0]?.key, mode: "stacked", focus: null };
  remembered.set(id, st);
  if (!shown.some((mt) => mt.key === st.metric)) st.metric = shown[0]?.key;
  const pickMetric = h("div", { class: "cp-seg cp-seg-wrap", role: "group", "aria-label": "Count" });
  const pickMode = h("div", { class: "cp-seg", role: "group", "aria-label": "Stacked or lines" });
  const { card, body, table } = chartCard(parent, { title: "", note: " ", controls: [pickMetric, pickMode], cls: `cp-platforms ${cls}`.trim() });
  const head = card.querySelector("h3");
  const note = card.querySelector(".cp-card-note");
  // Says what the card now shows to a screen reader, after each choice.
  const said = h("p", { class: "cp-sr", role: "status", "aria-live": "polite" });
  card.append(said);
  // The control a choice was made with, focused again once the card is redrawn.
  let again = null;
  const choose = (pick, change) => {
    change();
    again = pick;
    draw();
  };
  const seg = (box, group, items, on, set) =>
    box.replaceChildren(
      ...items.map(([k, label]) => {
        const b = h("button", { type: "button", "aria-pressed": String(k === on), "data-pick": `${group}:${k}` }, label);
        b.addEventListener("click", () => choose(`${group}:${k}`, () => set(k)));
        return b;
      }),
    );
  const draw = () => {
    hideTip();
    paint();
    if (again) card.querySelector(`[data-pick="${again}"]`)?.focus();
    if (again) said.textContent = `Showing ${head.textContent}.`;
    again = null;
  };
  const paint = () => {
    const mt = shown.find((x) => x.key === st.metric);
    // A new count clears the platform shown alone, which may not report it; the
    // style keeps it, for when every platform is shown again.
    seg(pickMetric, "count", shown.map((x) => [x.key, cap(x.label)]), st.metric, (k) => ((st.metric = k), (st.focus = null)));
    seg(pickMode, "style", [["stacked", "Stacked"], ["lines", "Lines"]], st.mode, (k) => (st.mode = k));
    body.replaceChildren();
    table.replaceChildren();
    if (!mt) {
      head.textContent = "Counts per platform";
      note.textContent = "No platform reports a count yet.";
      return;
    }
    const focus = mt.series.find((sr) => sr.key === st.focus);
    const series = focus ? [focus] : mt.series;
    const keys = h(
      "div",
      { class: "cp-legend cp-legend-pick", role: "group", "aria-label": "Show one platform" },
      mt.series.map((sr) => {
        const key = h("span", { class: st.mode === "stacked" && !focus ? "cp-key-rect" : "cp-key-line" });
        key.style.background = sr.color;
        const b = h("button", { type: "button", class: "cp-legend-item", "aria-pressed": String(sr === focus), "data-pick": `platform:${sr.key}` }, key, sr.label);
        b.addEventListener("click", () => choose(`platform:${sr.key}`, () => (st.focus = sr === focus ? null : sr.key)));
        return b;
      }),
    );
    body.append(keys);
    const joinedNote = "Dashed: no reading in those hours (shaded where no snapshot ran).";
    if (focus) {
      head.textContent = `${cap(mt.label)}, ${focus.label}`;
      note.textContent = [`${focus.label} alone, on its own axis. Tap its name again for every platform.`, joinedNote, ...notes, mt.note].filter(Boolean).join(" ");
      lines(body, { hours: mt.hours, series, height: 240, endLabels: true, legendFor: false, join: true, ariaLabel: `${cap(mt.label)}, ${focus.label}, hourly` });
      table.append(linesTable(mt.hours, series));
    } else if (st.mode === "stacked") {
      head.textContent = `${cap(mt.label)}, all platforms`;
      note.textContent = [
        "The top edge sums every platform, so someone on two counts twice. Tap a band or a name for one platform alone.",
        "Faded: no reading in those hours (shaded where no snapshot ran).",
        ...notes,
        mt.note,
      ]
        .filter(Boolean)
        .join(" ");
      stacked(body, { hours: mt.hours, series, ariaLabel: `${cap(mt.label)}, all platforms, stacked by platform, hourly`, totalLabel: `${mt.label}, all platforms`, onPick: (sr) => choose(`platform:${sr.key}`, () => (st.focus = sr.key)) });
      table.append(stackedTable(mt.hours, series, `${cap(mt.label)}, all platforms`));
    } else {
      head.textContent = `${cap(mt.label)} per platform`;
      note.textContent = ["Every platform on one axis. Tap a name for one alone.", joinedNote, ...notes, mt.note].filter(Boolean).join(" ");
      lines(body, { hours: mt.hours, series, height: 260, legendFor: false, join: true, ariaLabel: `${cap(mt.label)} per platform, hourly` });
      table.append(linesTable(mt.hours, series));
    }
  };
  draw();
  return card;
}

// ---- bars ---------------------------------------------------------------------

/** Horizontal bars, value at each bar's end. items: [{label, value, tip:[{label,value}]}]; null reads "not reported". */
export function hbars(parent, { items, color = "var(--accent)", ariaLabel = "bars", labelWidth = 150 }) {
  const rowH = 30;
  const W = widthOf(parent);
  const m = { t: 4, r: 96, b: 4, l: labelWidth };
  const H = m.t + m.b + rowH * Math.max(1, items.length);
  const iw = W - m.l - m.r;
  const max = Math.max(1, ...items.map((i) => i.value ?? 0));
  const root = s("svg", { class: "cp-chart", viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": ariaLabel });
  s("line", { class: "cp-axis", x1: m.l, x2: m.l, y1: m.t, y2: H - m.b }, root);
  const bars = [];
  items.forEach((it, i) => {
    const cy = m.t + rowH * i + rowH / 2;
    const name = it.label.length > 24 ? `${it.label.slice(0, 23)}…` : it.label;
    s("text", { class: "cp-label", x: m.l - 10, y: cy + 4, "text-anchor": "end" }, root).textContent = name;
    const w = it.value ? (it.value / max) * iw : 0;
    let bar = null;
    if (w > 0) {
      const bh = 16;
      const r = Math.min(4, w / 2);
      const y0 = cy - bh / 2;
      const x1 = m.l + w;
      bar = s("path", { class: "cp-bar", d: `M${m.l},${y0}H${x1 - r}Q${x1},${y0} ${x1},${y0 + r}V${y0 + bh - r}Q${x1},${y0 + bh} ${x1 - r},${y0 + bh}H${m.l}Z` }, root);
      bar.style.fill = color;
    }
    s("text", { class: "cp-label", x: m.l + w + 7, y: cy + 4 }, root).textContent = isNum(it.value) ? fmt.format(it.value) : "not reported";
    const hit = s("rect", { class: "cp-hit", x: 0, y: cy - rowH / 2, width: W, height: rowH }, root);
    hit.addEventListener("pointermove", (evt) => {
      bar?.classList.add("on");
      showTip(evt, it.label, it.tip);
    });
    hit.addEventListener("pointerleave", () => {
      bar?.classList.remove("on");
      hideTip();
    });
    bars.push({ hit, bar, it });
  });
  keyboard(
    root,
    items.length,
    (i) => {
      bars.forEach((b, k) => b.bar?.classList.toggle("on", k === i));
      showTip(bars[i].hit, bars[i].it.label, bars[i].it.tip);
    },
    () => {
      bars.forEach((b) => b.bar?.classList.remove("on"));
      hideTip();
    },
  );
  parent.append(root);
  return root;
}

/** Columns over categories (posting hour). items: [{label, title, value, tip}]; null draws no column. */
export function columns(parent, { items, color = "var(--accent)", ariaLabel = "columns", height = 200, every = 3, rule = null }) {
  const W = widthOf(parent);
  const ruled = rule && isNum(rule.value);
  const key = ruled ? 16 : 0; // a line above the plot for what the threshold is
  const H = height + key;
  const m = { t: 12 + key, r: 8, b: 24, l: 40 };
  const iw = W - m.l - m.r;
  const ih = H - m.t - m.b;
  const max = niceMax(Math.max(0, rule?.value ?? 0, ...items.map((i) => i.value ?? 0)));
  const y = (v) => m.t + ih - (v / max) * ih;
  const root = s("svg", { class: "cp-chart", viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": ariaLabel });
  const steps = axisSteps(max);
  for (let k = 0; k <= steps; k++) {
    const v = (max * k) / steps;
    s("line", { class: k ? "cp-grid" : "cp-axis", x1: m.l, x2: m.l + iw, y1: y(v), y2: y(v) }, root);
    s("text", { x: m.l - 6, y: y(v) + 4, "text-anchor": "end" }, root).textContent = fmt.format(v);
  }
  if (ruled) {
    s("line", { class: "cp-rule", x1: m.l, x2: m.l + iw, y1: y(rule.value), y2: y(rule.value) }, root);
    s("line", { class: "cp-rule", x1: m.l, x2: m.l + 18, y1: 9, y2: 9 }, root);
    s("text", { x: m.l + 24, y: 13 }, root).textContent = rule.label;
  }
  const slot = iw / Math.max(1, items.length);
  const bw = Math.min(20, slot - 2);
  const cols = [];
  items.forEach((it, i) => {
    const cx = m.l + slot * i + slot / 2;
    if (i % every === 0) s("text", { x: cx, y: H - 7, "text-anchor": "middle" }, root).textContent = it.label;
    let bar = null;
    if (isNum(it.value) && it.value > 0) {
      const top = y(it.value);
      const base = y(0);
      const r = Math.min(4, (base - top) / 2, bw / 2);
      const x0 = cx - bw / 2;
      const x1 = cx + bw / 2;
      bar = s("path", { class: "cp-bar", d: `M${x0},${base}V${top + r}Q${x0},${top} ${x0 + r},${top}H${x1 - r}Q${x1},${top} ${x1},${top + r}V${base}Z` }, root);
      bar.style.fill = color;
    }
    const hit = s("rect", { class: "cp-hit", x: m.l + slot * i, y: m.t, width: slot, height: ih }, root);
    hit.addEventListener("pointermove", (evt) => {
      bar?.classList.add("on");
      showTip(evt, it.title || it.label, it.tip);
    });
    hit.addEventListener("pointerleave", () => {
      bar?.classList.remove("on");
      hideTip();
    });
    cols.push({ hit, bar, it });
  });
  keyboard(
    root,
    items.length,
    (i) => {
      cols.forEach((c, k) => c.bar?.classList.toggle("on", k === i));
      showTip(cols[i].hit, cols[i].it.title || cols[i].it.label, cols[i].it.tip);
    },
    () => {
      cols.forEach((c) => c.bar?.classList.remove("on"));
      hideTip();
    },
  );
  parent.append(root);
  return root;
}
