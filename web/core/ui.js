// Pieces every skin uses, so a reply, a link or a refresh works the same
// whichever skin is showing. Each piece takes its look from the skin's
// stylesheet through its cp-* classes.

import { h, icon, ICONS } from "./dom.js";
import { api, PHONE, WRITES, ApiError } from "./api.js";
import { SKINS, skinId, setSkinId, THEMES, themeChoice, setTheme } from "./skin.js";
import { METRICS, STATES, stateLabel, stateTone, pname, pcolor, count, isNum, asOf, isStale, when, hourLabel, cap, plural, paceOf, paceOfAll } from "./format.js";
import { chartCard, lines, linesTable, covered } from "./charts.js";
import { oldest } from "./model.js";

export { WRITES };
/** How to reply and link, on a page that does neither. */
export const READ_ONLY = PHONE ? "Reply and link in the portal on your Mac" : "Start with `creator-portal serve --writes` to reply and link";

// ---- switches ------------------------------------------------------------------

/** The skin switch: three buttons; the choice is remembered. */
export function skinSwitch({ label = true } = {}) {
  const cur = skinId();
  return h(
    "div",
    { class: "cp-skins", role: "group", "aria-label": "Look" },
    label ? h("span", { class: "cp-skins-label" }, "Look") : null,
    SKINS.map((s) =>
      h(
        "button",
        {
          type: "button",
          "aria-pressed": String(s.id === cur),
          title: s.note,
          onclick: () => {
            if (s.id === skinId()) return;
            setSkinId(s.id);
            window.dispatchEvent(new CustomEvent("cp:skin", { detail: s.id }));
          },
        },
        s.name,
      ),
    ),
  );
}

const THEME_ICON = { system: ICONS.monitor, light: ICONS.sun, dark: ICONS.moon };
const THEME_WORD = { system: "Theme: system", light: "Theme: light", dark: "Theme: dark" };

/** Scroll a strip of views, one line on a phone, to the one being shown. */
export function showCurrent(strip) {
  const on = strip.querySelector('[aria-current="page"]');
  if (!on || strip.scrollWidth <= strip.clientWidth) return;
  const a = strip.getBoundingClientRect();
  const b = on.getBoundingClientRect();
  strip.scrollLeft += b.left - a.left - (a.width - b.width) / 2;
}

/** One button that steps through system, light and dark. */
export function themeSwitch() {
  const b = h("button", { type: "button", class: "cp-theme" });
  const draw = () => {
    const c = themeChoice();
    b.replaceChildren(icon(THEME_ICON[c]), h("span", { class: "cp-sr" }, THEME_WORD[c]));
    b.title = `${THEME_WORD[c]} (click to change)`;
    b.setAttribute("aria-label", THEME_WORD[c]);
  };
  b.addEventListener("click", () => {
    const next = THEMES[(THEMES.indexOf(themeChoice()) + 1) % THEMES.length];
    setTheme(next);
    draw();
  });
  draw();
  return b;
}

// ---- numbers and states --------------------------------------------------------

/** A platform state: a dot, its words, and the detail on hover. Never colour alone. */
export function stateBadge(state, detail) {
  const tone = stateTone(state);
  return h("span", { class: `cp-state cp-tone-${tone}`, title: detail || undefined }, h("span", { class: "cp-state-dot", "aria-hidden": "true" }), stateLabel(state));
}

/** A count: a dash, explained, when the platform does not report it. */
export function num(v, { cls = "cp-num" } = {}) {
  return isNum(v)
    ? h("span", { class: cls }, count(v))
    : h("span", { class: `${cls} cp-unreported`, title: "Not reported by this platform" }, count(v));
}

/**
 * The time a number was read; marked when it is two hours past its pace:
 * `every`, the hours between its platform's reads (three hours old for an
 * hourly one). verb: what was done then. ages: false for what is only read
 * when asked.
 */
export function readAt(iso, { prefix = "", verb = "read", ages = true, every = 1 } = {}) {
  const t = h("time", { class: ["cp-read", ages && isStale(iso, every) ? "cp-stale" : ""], datetime: iso || undefined, title: iso ? when(iso, { dateStyle: "medium", timeStyle: "short" }) : undefined }, `${prefix}${asOf(iso, verb)}`);
  return t;
}

/** The oldest reading among posts, marked by the slowest pace among their platforms. */
export const readOldest = (posts, opts = {}) => readAt(oldest(posts), { ...opts, every: paceOfAll(posts) });

/** A platform's name with its colour mark beside it (the text stays ink). */
export function platformTag(p, { hollow = false } = {}) {
  const dot = h("span", { class: ["cp-pdot", hollow ? "cp-hollow" : ""], "aria-hidden": "true" });
  dot.style.setProperty("--c", pcolor(p));
  return h("span", { class: "cp-platform" }, dot, pname(p));
}

// ---- notices -------------------------------------------------------------------

let toastBox = null;
/** A short message that leaves by itself; tone: good, warning, serious, critical, neutral. */
export function toast(text, tone = "neutral", ms = 6000) {
  if (!toastBox) {
    toastBox = h("div", { class: "cp-toasts", role: "status", "aria-live": "polite" });
    document.body.append(toastBox);
  }
  const t = h("div", { class: `cp-toast cp-tone-${tone}` }, text);
  toastBox.append(t);
  setTimeout(() => t.remove(), ms);
  return t;
}

/** A modal dialog. actions: [{label, primary, onclick(close)}]. Closes on Escape. */
export function dialog({ title, body, actions = [], cls = "" }) {
  const d = h("dialog", { class: `cp-dialog ${cls}`.trim(), "aria-label": title });
  const close = () => d.close();
  d.append(
    h("div", { class: "cp-dialog-head" }, h("h2", {}, title), h("button", { type: "button", class: "cp-icon-btn", "aria-label": "Close", onclick: close }, icon(ICONS.close))),
    h("div", { class: "cp-dialog-body" }, body),
  );
  // A dialog with nothing to choose has no row of buttons (append would
  // write a null as text).
  if (actions.length)
    d.append(
      h(
        "div",
        { class: "cp-dialog-actions" },
        actions.map((a) => h("button", { type: "button", class: a.primary ? "cp-primary" : "", onclick: () => a.onclick(close, d) }, a.label)),
      ),
    );
  d.addEventListener("close", () => d.remove());
  document.body.append(d);
  d.showModal();
  return d;
}

// ---- refresh -------------------------------------------------------------------

/** Read every platform now and store this hour. reload() re-reads the page's documents. None on the phone. */
export function refreshButton(reload, { label = "Refresh" } = {}) {
  if (PHONE) return null;
  const b = h("button", { type: "button", class: "cp-refresh", title: "Read every platform now and store this hour" }, icon(ICONS.refresh), h("span", {}, label));
  b.addEventListener("click", () => {
    dialog({
      title: "Read every platform now?",
      body: h(
        "div",
        {},
        h("p", {}, "This runs each platform's command-line tool, stores this hour, and takes up to a few minutes."),
        h("p", { class: "cp-muted" }, "A platform held for you runs now, at the screen: its sign-in may ask for your password."),
        h("p", { class: "cp-muted" }, "A platform read every few hours, as Instagram, Facebook and Threads are by default, waits its turn; creator-portal snapshot --platform <name> reads one now."),
      ),
      actions: [
        { label: "Cancel", onclick: (close) => close() },
        {
          label: "Read now",
          primary: true,
          onclick: async (close) => {
            close();
            b.disabled = true;
            b.classList.add("cp-busy");
            const t = toast("Reading every platform; this takes up to a few minutes…", "neutral", 600000);
            let r;
            try {
              r = await api.snapshot();
            } catch (e) {
              toast(`Refresh failed: ${e.message}`, "critical", 12000);
            }
            t.remove();
            b.disabled = false;
            b.classList.remove("cp-busy");
            if (!r) return;
            const bad = r.platforms.filter((p) => !["ok", "skipped"].includes(p.state));
            // A platform read every few hours waits its turn, Refresh or not.
            const turn = r.platforms.filter((p) => p.state === "skipped" && p.next_at);
            const waits = turn.length ? ` Waiting its turn: ${turn.map((p) => `${pname(p.platform)} (next at ${hourLabel(p.next_at)})`).join(", ")}. To read one now: creator-portal snapshot --platform <name>.` : "";
            if (bad.length) toast(`Stored ${when(r.hour)}. Not read: ${bad.map((p) => `${pname(p.platform)} (${stateLabel(p.state)})`).join(", ")}.${waits}`, "warning", 12000);
            else if (turn.length) toast(`Stored ${when(r.hour)}.${waits}`, "good", 9000);
            else toast(`Stored ${when(r.hour)} for every platform.`, "good");
            await reloadOrSay(reload);
          },
        },
      ],
    });
  });
  return b;
}

/** Re-read the page after a change; a failure here is the reading's, not the change's. */
async function reloadOrSay(reload) {
  try {
    await reload();
  } catch (e) {
    toast(`Done, but the page could not read the new data: ${e.message}. Reload the page.`, "warning", 12000);
  }
}

// ---- links ---------------------------------------------------------------------

const readOnlyNote = (what) => h("p", { class: "cp-muted cp-small" }, PHONE ? `Read-only: use the portal on your Mac to ${what}.` : `Read-only: start the portal with \`serve --writes\` to ${what}.`);

/**
 * Join an unjoined post to a design by hand. Offers the suggested design
 * first. Under read-only it says how to allow it.
 */
export function linkForm(m, p, reload) {
  if (!WRITES) return readOnlyNote("link posts to designs");
  const listId = `cp-designs-${Math.random().toString(36).slice(2)}`;
  const input = h("input", { type: "text", list: listId, placeholder: "Design (slug)", "aria-label": `Design for ${p.title || p.id}`, value: p.suggested || "", spellcheck: "false", autocomplete: "off" });
  const list = h("datalist", { id: listId }, m.designs.map((d) => h("option", { value: d.slug }, d.title)));
  const go = h("button", { type: "submit", class: "cp-primary" }, icon(ICONS.link), "Link");
  const out = h("span", { class: "cp-small", role: "status" });
  const form = h("form", { class: "cp-link-form" }, input, list, go, out);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    const slug = input.value.trim();
    if (!m.design(slug)) {
      out.textContent = "Pick a design from the list.";
      return;
    }
    go.disabled = true;
    try {
      await api.link(p.platform, p.id, slug);
    } catch (err) {
      out.textContent = `Not linked: ${err.message}`;
      go.disabled = false;
      return;
    }
    toast(`Linked to ${m.titleOf(slug)}.`, "good");
    await reloadOrSay(reload);
  });
  return form;
}

/**
 * Link every post whose title names a design, after showing the list.
 * Each is linked only if it is still unjoined and still suggests that
 * design; a link made meanwhile is never replaced.
 */
export function linkAllButton(m, reload, { label } = {}) {
  const items = m.suggested.map((p) => ({ platform: p.platform, post_id: p.id, design: p.suggested }));
  const b = h("button", { type: "button", class: "cp-primary cp-link-all", disabled: !items.length || !WRITES || undefined, title: WRITES ? undefined : READ_ONLY }, icon(ICONS.link), label || `Link ${plural(items.length, "suggestion")}`);
  b.addEventListener("click", () => {
    const rows = m.suggested.map((p) =>
      h("tr", {}, h("td", {}, platformTag(p.platform)), h("td", {}, p.title || p.id), h("td", {}, m.titleOf(p.suggested))),
    );
    dialog({
      title: `Link ${plural(items.length, "post")} to their designs?`,
      cls: "cp-dialog-wide",
      body: h(
        "div",
        {},
        h("p", {}, "Each post's title is exactly a design's title (or that plus “Clock Face”). A link made this way ranks below the ledger and the calendar, and never replaces a link."),
        h("div", { class: "cp-table-scroll cp-dialog-list" }, h("table", { class: "cp-data" }, h("thead", {}, h("tr", {}, h("th", {}, "Platform"), h("th", {}, "Post"), h("th", {}, "Design"))), h("tbody", {}, rows))),
      ),
      actions: [
        { label: "Cancel", onclick: (close) => close() },
        {
          label: `Link ${plural(items.length, "post")}`,
          primary: true,
          onclick: async (close) => {
            close();
            b.disabled = true;
            let r;
            try {
              r = await api.linkSuggested(items);
            } catch (e) {
              toast(`Nothing linked: ${e.message}`, "critical", 12000);
              b.disabled = false;
              return;
            }
            toast(r.skipped.length ? `Linked ${r.linked.length}; skipped ${r.skipped.length} (no longer unjoined or no longer suggested).` : `Linked ${plural(r.linked.length, "post")}.`, "good", 9000);
            await reloadOrSay(reload);
          },
        },
      ],
    });
  });
  return b;
}

// ---- replies -------------------------------------------------------------------

const WHY = { answered: "Already answered: ", busy: "Busy: ", signin: "Sign-in needs renewing: ", blocked: "App blocked: ", profile: "", account: "", never: "", expired: "", gone: "", ours: "" };

/**
 * Reply to a comment: write, preview (the platform tool's own dry run, after
 * reading the thread again), then send once. canReply: the platform's tool
 * offers social/v1 replies.
 */
export function replyComposer(c, { canReply }) {
  const box = h("div", { class: "cp-reply" });
  if (!WRITES) {
    box.append(readOnlyNote("reply from here"));
    return box;
  }
  if (!canReply) {
    box.append(h("p", { class: "cp-muted cp-small" }, `Reply in ${pname(c.platform)}'s own app: its tool does not offer social/v1 replies yet.`));
    return box;
  }
  const text = h("textarea", { "aria-label": `Reply to ${c.author}`, maxlength: "2000", rows: "3", placeholder: `Reply to ${c.author}…` });
  const like = h("input", { type: "checkbox" });
  const out = h("div", { class: "cp-reply-out" });
  const preview = h("button", { type: "button", class: "cp-primary" }, "Preview");
  const action = () => ({ platform: c.platform, post_id: c.post_id, comment_id: c.comment_id, text: text.value, like: like.checked });
  const unlock = () => {
    text.disabled = like.disabled = preview.disabled = false;
    out.replaceChildren();
  };
  preview.addEventListener("click", async () => {
    if (!text.value.trim()) {
      text.focus();
      return;
    }
    preview.disabled = true;
    out.replaceChildren(h("p", { class: "cp-muted cp-small" }, "Reading the thread again and asking for a dry run…"));
    try {
      const r = await api.replyPreview(action());
      const p = r.preview;
      text.disabled = like.disabled = true;
      const send = h("button", { type: "button", class: "cp-primary" }, "Send this reply");
      const change = h("button", { type: "button", onclick: unlock }, "Change it");
      send.addEventListener("click", async () => {
        send.disabled = change.disabled = true;
        out.append(h("p", { class: "cp-muted cp-small" }, "Reading the thread once more, then sending once…"));
        try {
          const s = await api.replySend(r.token);
          const words = { sent: "Sent.", unknown: "Not known whether it was sent:", failed: "Not sent:" };
          const st = s.outcome === "sent" ? "ok" : s.outcome === "unknown" ? "held" : "failed";
          out.replaceChildren(h("p", {}, stateBadge(st), " ", words[s.outcome] || s.outcome, " ", s.outcome === "sent" ? "" : s.detail || ""));
          if (s.outcome === "sent") box.classList.add("cp-sent");
        } catch (err) {
          out.replaceChildren(h("p", {}, stateBadge(err.state === "answered" ? "skipped" : "failed"), " Nothing sent: ", err.message));
        }
      });
      out.replaceChildren(
        h(
          "div",
          { class: "cp-preview" },
          h("div", { class: "cp-small cp-muted" }, `${pname(p.dry_run.platform)}'s dry run:`),
          h("div", { class: "cp-preview-text" }, p.dry_run.text),
          like.checked ? h("div", { class: "cp-small" }, p.dry_run.liked === false ? "Its tool says it would not like the comment." : "and like the comment") : null,
          (p.earlier || []).length
            ? h("p", { class: "cp-warn" }, `Earlier attempts on this comment: ${p.earlier.map((e) => `${when(e.at)} ${e.outcome}`).join("; ")}. Look at the thread before sending again.`)
            : null,
          r.writes ? h("div", { class: "cp-row" }, send, change) : readOnlyNote("send"),
        ),
      );
    } catch (err) {
      preview.disabled = false;
      const st = err instanceof ApiError ? err.state : "failed";
      out.replaceChildren(h("p", {}, stateBadge(st === "answered" ? "skipped" : STATES[st] ? st : "failed"), " ", WHY[st] ?? "", err.message));
    }
  });
  box.append(text, h("div", { class: "cp-row" }, h("label", { class: "cp-small" }, like, " Like it as well"), preview), out);
  return box;
}

// ---- the phone's inbox -----------------------------------------------------------

/** How many comments waited on each platform when the Inbox was last read on the Mac. */
export function waitingCounts(m) {
  const seen = api.waiting();
  if (!seen) return h("p", { class: "cp-muted" }, "Not counted yet: the Inbox has not been read on your Mac. Open it there, and its counts are in the next copy.");
  const listed = m.platforms.map((p) => p.platform).filter((p) => seen[p] || m.active.includes(p));
  const row = (p) => {
    const s = seen[p];
    const n = s ? h("span", {}, num(s.waiting), s.more ? " or more" : "") : num(null);
    return h("tr", {}, h("td", {}, platformTag(p)), h("td", { class: "num" }, n), h("td", {}, s ? readAt(s.read_at, { verb: "counted", ages: false }) : "not read yet"));
  };
  return h(
    "div",
    { class: "cp-waiting" },
    h("div", { class: "cp-table-scroll" }, h("table", { class: "cp-data" }, h("thead", {}, h("tr", {}, h("th", {}, "Platform"), h("th", { class: "num" }, "Waiting"), h("th", {}, "When"))), h("tbody", {}, listed.map(row)))),
    h("p", { class: "cp-muted cp-small" }, "Counted when the Inbox was last opened on your Mac. Read and answer them there."),
  );
}

// ---- a post's history ------------------------------------------------------------

/**
 * A post's hourly counts as small multiples: one chart per count the
 * platform reports (one axis each), each with its table. Hours with no
 * snapshot are shaded, and a dashed stretch joins the readings either side.
 */
export async function historyCharts(parent, p, { compactAxis = false, height = 180 } = {}) {
  const wrap = h("div", { class: "cp-history" }, h("p", { class: "cp-muted cp-small" }, "Reading the stored hours…"));
  parent.append(wrap);
  let doc;
  try {
    doc = await api.history(p.platform, p.id);
  } catch (e) {
    wrap.replaceChildren(h("p", { class: "cp-warn" }, `History not read: ${e.message}`));
    return;
  }
  const pts = doc.points || [];
  wrap.replaceChildren();
  if (!pts.length) {
    wrap.append(h("p", { class: "cp-muted" }, doc.cut ? `No stored hours in the last ${plural(doc.days, "day")}; the hours before are on your Mac.` : "No stored hours yet: the next hourly snapshot starts this post's history."));
    return;
  }
  const hours = pts.map((x) => x.hour);
  const metrics = METRICS.filter((mt) => pts.some((x) => isNum(x[mt])));
  if (!metrics.length) {
    wrap.append(h("p", { class: "cp-muted" }, `${pname(p.platform)} reports none of this post's counts.`));
    return;
  }
  if (doc.cut) wrap.append(h("p", { class: "cp-muted cp-small" }, `The last ${plural(doc.days, "day")}; the hours before are on your Mac.`));
  const every = paceOf(p.platform);
  const missing = covered(pts.map((x) => (x.stored ? 0 : null)), every).filter((c) => !c).length;
  const pace = every > 1 ? `${pname(p.platform)} is read every ${every} hours: the line joins one reading to the next.` : "";
  for (const mt of metrics) {
    const values = pts.map((x) => (x.stored ? x[mt] : null));
    const series = [{ label: cap(mt), color: pcolor(p.platform), values, every }];
    const { body, table } = chartCard(wrap, {
      title: `${cap(mt)}, hourly`,
      note: [missing ? `${plural(missing, "hour")} with no snapshot shaded; a dashed line joins the readings either side, with no value of its own.` : "", pace].filter(Boolean).join(" ") || null,
      cls: "cp-history-card",
    });
    lines(body, { hours, series, height, compactAxis, endLabels: true, ariaLabel: `${cap(mt)} of this post, hourly` });
    table.append(linesTable(hours, series));
  }
}

/** A post's counts as label/value pairs: every count, a dash when unreported. */
export function countsList(p, { metrics = METRICS } = {}) {
  return h(
    "dl",
    { class: "cp-counts" },
    metrics.map((mt) => h("div", { class: "cp-count" }, h("dt", {}, cap(mt)), h("dd", {}, num(p.counts?.[mt])))),
  );
}
