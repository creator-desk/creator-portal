// Health: whether the background jobs run, and the stops each source keeps
// open. A pill in every skin's bar says it in a few words; it opens the
// card. The phone has the line and what is not well, as the copy was made.

import { api, PHONE } from "./api.js";
import { h } from "./dom.js";
import { dataTable } from "./charts.js";
import { when } from "./format.js";
import { dialog } from "./ui.js";

const JOB_STATES = {
  ok: ["Healthy", "good"],
  running: ["Running now", "good"],
  overdue: ["Overdue", "critical"],
  stuck: ["Stuck", "critical"],
  down: ["Not running", "critical"],
  unloaded: ["Not loaded", "critical"],
  exit: ["Last run failed", "warning"],
  unknown: ["Cannot tell", "neutral"],
};

const SOURCES = {
  scheduler: "Posting scheduler",
  watcher: "Community watcher",
  portal: "Portal snapshot",
  website: "Website read",
  affiliate: "Affiliate read",
  backup: "Store backup",
};

/** How often the Mac's pill checks again. */
const REREAD_MS = 5 * 60e3;

const badge = (label, tone) => h("span", { class: `cp-state cp-tone-${tone}` }, h("span", { class: "cp-state-dot", "aria-hidden": "true" }), label);

/** Past this, a phone copy's health is an old reading: two uploads missed and more. */
export const PHONE_STALE_MS = 150 * 60e3;

/** The pill's tone and short words for a health answer (the API's or the phone copy's). */
export function summary(v, now = Date.now()) {
  if (!v) return { tone: "neutral", words: "Health unknown" };
  // An old copy says nothing of now: the upload itself may have stopped.
  if (PHONE && now - Date.parse(v.checked_at) > PHONE_STALE_MS) return { tone: "neutral", words: `Health as of ${when(v.checked_at)}`, stale: true };
  if (v.ok && !(v.warnings || []).length) return { tone: "good", words: "Jobs healthy" };
  const red = PHONE ? (v.jobs || []).length : (v.jobs || []).filter((j) => j.bad).length;
  const stops = (v.stops || []).length;
  const warned = (v.warnings || []).length;
  const parts = [];
  if (red) parts.push(`${red} job${red === 1 ? "" : "s"} need${red === 1 ? "s" : ""} attention`);
  if (stops) parts.push(`${stops} stop${stops === 1 ? "" : "s"}`);
  if (warned) parts.push(`${warned} warning${warned === 1 ? "" : "s"}`);
  if (!parts.length && v.partial) return { tone: "neutral", words: "Could not check" };
  return { tone: red ? "critical" : "warning", words: parts.join(", ") || "Not healthy" };
}

const exitWords = (c) => (c == null ? "—" : c < 0 ? `signal ${-c}` : String(c));

/** The card's body for /api/health's answer. */
export function healthCard(v) {
  const body = h("div", { class: "cp-health-card" });
  const s = summary(v);
  body.append(h("p", { class: "cp-health-line" }, badge(v.line, s.stale ? "neutral" : s.tone)), h("p", { class: "cp-muted cp-health-when" }, `Checked ${when(v.checked_at)}${s.stale ? ": an old reading; the upload may have stopped" : ""}`));
  if (PHONE) {
    if (v.jobs?.length) body.append(h("h3", {}, "Jobs"), h("ul", { class: "cp-health-list" }, v.jobs.map((j) => h("li", {}, j))));
    if (v.stops?.length) body.append(h("h3", {}, "Open stops"), h("ul", { class: "cp-health-list" }, v.stops.map((s) => h("li", {}, s))));
    if (v.warnings?.length) body.append(h("h3", {}, "Warnings"), h("ul", { class: "cp-health-list" }, v.warnings.map((s) => h("li", {}, s))));
    body.append(h("p", { class: "cp-muted" }, "As of the last upload. The Mac's portal has the details."));
    return body;
  }
  const rows = (v.jobs || []).map((j) => {
    const [label, tone] = JOB_STATES[j.state] || [j.state, "neutral"];
    return [h("span", { title: j.label }, j.name), badge(label, tone), j.detail, exitWords(j.last_exit)];
  });
  body.append(
    h("h3", {}, "Jobs"),
    rows.length ? dataTable(["Job", "State", "Last run", "Last exit"], rows, { text: [1, 2] }) : h("p", { class: "cp-muted" }, "No launchd job to watch: install the portal's schedule, or set health_jobs."),
  );
  body.append(h("h3", {}, "Open stops"));
  if (!v.stops?.length) body.append(h("p", { class: "cp-muted" }, "None."));
  else body.append(stopList(v.stops));
  if (v.warnings?.length) body.append(h("h3", {}, "Warnings"), stopList(v.warnings, () => "Not told in Slack: nothing is stopped yet."));
  body.append(h("h3", {}, "Backup"), h("p", {}, backupWords(v.backup)));
  if (v.problems?.length) body.append(h("p", { class: "cp-muted" }, `Could not check: ${v.problems.join("; ")}`));
  return body;
}

/** The store's copy off this Mac, as /api/health gives it. */
export function backupWords(b) {
  if (!b) return "The history is kept on this Mac only: backup_drive is not set.";
  if (!b.last_ok) return "No copy off this Mac yet.";
  const size = b.bytes ? `, ${Math.ceil(b.bytes / 1024).toLocaleString("en-US")} KB` : "";
  return `Last good copy on your Drive: ${when(b.last_ok)} (${b.file}${size}).${b.problem ? " The newest upload failed; it is tried again every hour." : ""}`;
}

/** Who tells a stop in Slack. */
const toldWords = (s) => (s.untold ? "Not told in Slack: the alert command is what stopped." : s.told_by ? `Told in Slack by ${s.told_by}.` : "Told in Slack by the health alert.");

/** Stops (or warnings) as the API gives them, each with its remedy and who tells it. */
function stopList(stops, told = toldWords) {
  return h(
    "ul",
    { class: "cp-health-list" },
    stops.map((s) =>
      h(
        "li",
        {},
        h("strong", {}, s.what),
        h("span", { class: "cp-muted" }, ` · ${SOURCES[s.source] || s.source}`),
        h("div", {}, s.why),
        s.remedy ? h("div", {}, "Run by hand: ", h("code", {}, s.remedy)) : null,
        h("div", { class: "cp-muted" }, told(s)),
      ),
    ),
  );
}

/** The pill for a skin's bar: checks on creation and again when opened. */
export function healthPill() {
  const pill = h("button", { type: "button", class: "cp-health cp-state cp-tone-neutral", title: "Background jobs, open stops and warnings" }, h("span", { class: "cp-state-dot", "aria-hidden": "true" }), h("span", { class: "cp-health-words" }, "Checking jobs…"));
  const show = (v) => {
    const s = summary(v);
    pill.className = `cp-health cp-state cp-tone-${s.tone}`;
    pill.lastChild.textContent = s.words;
    pill.title = v?.line || "Background jobs, open stops and warnings";
  };
  let last = null;
  const read = () =>
    api
      .health()
      .then((v) => {
        last = v;
        show(v);
        return v;
      })
      .catch(() => {
        show(null);
        return null;
      });
  read();
  // The Mac's pill reads again every few minutes while it is on the page;
  // the phone's copy changes only with the page.
  if (!PHONE) {
    const timer = setInterval(() => (pill.isConnected ? read() : clearInterval(timer)), REREAD_MS);
  }
  let opening = false;
  pill.addEventListener("click", async () => {
    if (opening) return;
    opening = true;
    try {
      const v = PHONE ? last : await read();
      dialog({ title: "Health", body: v ? healthCard(v) : h("p", {}, "The jobs could not be checked."), cls: "cp-health-dialog" });
    } finally {
      opening = false;
    }
  });
  return pill;
}
