// Numbers, times and names, the same in every skin. The honesty rules live
// here: a count a platform does not report is null and reads "—", never 0;
// every number is shown with the time it was read.

export const PLATFORMS = ["divoom", "instagram", "facebook", "threads", "tiktok", "youtube"];
export const NAMES = {
  divoom: "Divoom",
  instagram: "Instagram",
  facebook: "Facebook",
  threads: "Threads",
  tiktok: "TikTok",
  youtube: "YouTube",
};
export const METRICS = ["views", "likes", "comments", "shares", "saves"];

export const pname = (p) => NAMES[p] || p;
// A platform's colour is a CSS variable each skin's theme defines for light
// and dark; marks wear it, text never does.
export const pcolor = (p) => (PLATFORMS.includes(p) ? `var(--${p})` : "var(--ink-2)");

// [label, tone] for each platform state the server reports.
export const STATES = {
  ok: ["Current", "good"],
  stale: ["Stale", "warning"],
  held: ["Held for you", "warning"],
  busy: ["Busy", "warning"],
  signin: ["Sign-in needs renewing", "serious"],
  profile: ["Profile to set", "serious"],
  account: ["Profile is another account", "serious"],
  blocked: ["App blocked", "serious"],
  missing: ["CLI not installed", "serious"],
  unavailable: ["Not social/v1", "serious"],
  timeout: ["Timed out", "serious"],
  failed: ["Failed", "critical"],
  unchecked: ["Tool not checked yet", "neutral"],
  unverified: ["Tool could not be checked", "serious"],
  never: ["No snapshot yet", "neutral"],
  skipped: ["Stored this hour", "good"],
};
// [label, tone, icon] for a calendar slot, from evidence: Posted once a
// snapshot or the scheduler found the post; Failed only on a failure the
// scheduler recorded with no post found; otherwise Not confirmed yet.
// `missed` is the word of copies made before this.
export const SLOT_STATES = {
  out: ["Posted", "good", "check"],
  planned: ["Planned", "neutral", "clock"],
  due: ["Due now", "warning", "alert"],
  failed: ["Failed", "serious", "x"],
  unconfirmed: ["Not confirmed yet", "warning", "clock"],
  missed: ["Not confirmed yet", "warning", "clock"],
};
export const stateLabel = (s) => (STATES[s] || [s])[0];
export const stateTone = (s) => (STATES[s] || [s, "neutral"])[1];

export const fmt = new Intl.NumberFormat();
export const compact = new Intl.NumberFormat(undefined, { notation: "compact", maximumFractionDigits: 1 });
export const DASH = "—";
export const isNum = (v) => v !== null && v !== undefined && !Number.isNaN(v);
/** A count as text: a dash when the platform does not report it. */
export const count = (v) => (isNum(v) ? fmt.format(v) : DASH);
export const short = (v) => (isNum(v) ? (Math.abs(v) >= 10000 ? compact.format(v) : fmt.format(v)) : DASH);

// The clock the page compares readings with. Tests and screenshots pin it.
let nowOverride = null;
export const now = () => nowOverride ?? Date.now();
export const pinNow = (ms) => {
  nowOverride = ms;
};

// Hours between each platform's scheduled reads, from the status; 1 when it
// does not say. A reading is stale once it is two hours past its pace.
let paces = {};
export const setPaces = (platforms) => {
  paces = Object.fromEntries((platforms || []).map((p) => [p.platform, p.read_every || 1]));
};
export const paceOf = (platform) => paces[platform] || 1;
/** The slowest pace among platform names or posts. */
export const paceOfAll = (items) => Math.max(1, ...(items || []).map((x) => paceOf(typeof x === "string" ? x : x.platform)));
export const isStale = (iso, every = 1) => !iso || now() - new Date(iso).getTime() > (every + 2) * 3600e3;
/** "A", "A and B", "A, B and C". */
export const andList = (xs) => (xs.length < 2 ? xs.join("") : `${xs.slice(0, -1).join(", ")} and ${xs.at(-1)}`);

/** "12 min ago", "3 h ago", "4 days ago"; a time in the future is shown as a date. */
export function ago(iso) {
  if (!iso) return "never";
  const ms = now() - new Date(iso).getTime();
  if (Number.isNaN(ms)) return String(iso);
  if (ms < 0) return when(iso);
  const m = Math.round(ms / 60000);
  if (m < 1) return "just now";
  if (m < 60) return `${m} min ago`;
  const h = Math.round(m / 60);
  if (h < 48) return `${h} h ago`;
  return `${Math.round(h / 24)} days ago`;
}

export function when(iso, opts) {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return String(iso);
  return d.toLocaleString(undefined, opts || { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
}
export const day = (iso) => when(iso, { month: "short", day: "numeric" });
export const hourLabel = (iso, withDay = true) =>
  when(iso, withDay ? { month: "short", day: "numeric", hour: "numeric" } : { hour: "numeric" });

/** "as of 9 AM · 12 min ago": the reading time every number carries. */
export function asOf(iso, verb = "read") {
  if (!iso) return `never ${verb}`;
  return `${verb} ${when(iso, { hour: "numeric", minute: "2-digit" })} · ${ago(iso)}`;
}

export const cap = (s) => (s ? s[0].toUpperCase() + s.slice(1) : s);
export const plural = (n, one, many = `${one}s`) => `${fmt.format(n)} ${n === 1 ? one : many}`;

/** YYYY-MM-DD in local time. */
export function isoDate(d) {
  const z = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${z(d.getMonth() + 1)}-${z(d.getDate())}`;
}
