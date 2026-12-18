// The portal's own routes, read with this page's secret. Documents are kept
// until Refresh (or a change) drops them, so moving between views and skins
// reads nothing twice. The inbox is the exception that matters: reading it
// runs every platform's tool, so it is read only when the Inbox is opened.

const meta = (n) => document.querySelector(`meta[name="${n}"]`)?.getAttribute("content") || "";
export const SECRET = meta("portal-secret");
export const WRITES = meta("portal-writes") === "on";
/** True in the phone's read-only copy, whose own api.js (site/core/api.js) stands in for this one. */
export const PHONE = false;
/** The portal on the Mac always has the people it kept. */
export const hasPeople = () => true;

/** Where a design's art and a tune's sound are. */
export const artUrl = (slug, variant = "art") => `/art/${encodeURIComponent(variant)}/${encodeURIComponent(slug)}`;
export const tuneUrl = (id) => `/tune/${encodeURIComponent(id)}`;

export class ApiError extends Error {
  constructor(message, state, status) {
    super(message);
    this.state = state;
    this.status = status;
  }
}

async function call(path, body) {
  const opts = { headers: { "X-Portal-Secret": SECRET }, cache: "no-store", credentials: "same-origin" };
  if (body !== undefined) {
    opts.method = "POST";
    opts.headers["Content-Type"] = "application/json";
    opts.body = JSON.stringify(body);
  }
  const r = await fetch(path, opts);
  let v;
  try {
    v = await r.json();
  } catch {
    throw new ApiError(`${path}: HTTP ${r.status}`, "failed", r.status);
  }
  if (!r.ok) {
    const e = v?.error || { state: "failed", detail: `HTTP ${r.status}` };
    throw new ApiError(e.detail || e.state, e.state, r.status);
  }
  return v;
}

const cache = new Map();
function once(key, load) {
  if (!cache.has(key)) {
    const p = load().catch((e) => {
      cache.delete(key);
      throw e;
    });
    cache.set(key, p);
  }
  return cache.get(key);
}

/** Forget every document read so far (after Refresh or a change). */
export function forget(prefix) {
  for (const k of [...cache.keys()]) if (!prefix || k.startsWith(prefix)) cache.delete(k);
}

const reading = new Map();
const q = (o) =>
  Object.entries(o)
    .filter(([, v]) => v !== undefined && v !== null)
    .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)
    .join("&");

export const api = {
  status: () => once("status", () => call("/api/status")),
  content: () => once("content", () => call("/api/content")),
  art: () => once("art", () => call("/api/art")),
  sparks: (days = 7) => once(`sparks:${days}`, () => call(`/api/sparks?${q({ days })}`)),
  website: (days = 30) => once(`website:${days}`, () => call(`/api/website?${q({ days })}`)),
  /** The background jobs, open stops and warnings: read fresh each time (cheap, no dialogs). */
  health: () => call("/api/health"),
  affiliate: (days = 30) => once(`affiliate:${days}`, () => call(`/api/affiliate?${q({ days })}`)),
  reception: (days = 30) => once(`reception:${days}`, () => call(`/api/reception?${q({ days })}`)),
  calendar: (from, to) => once(`calendar:${from}:${to}`, () => call(`/api/calendar?${q({ from, to })}`)),
  history: (platform, post) => once(`history:${platform}:${post}`, () => call(`/api/history?${q({ platform, post })}`)),
  /** Saved Divoom threads, read once per visit without running a platform tool. */
  conversations: () => call("/api/conversations"),
  /** The account's level and the running contest, as the snapshot last read them; runs no tool. */
  account: () => once("account", () => call("/api/account")),
  playlists: () => once("playlists", () => call("/api/playlists")),
  /** Measure the cuts again; with live, also read the account's lists (signs in: interactive runs only). */
  refreshPlaylists: async (live = false) => {
    const r = await call("/api/playlists/refresh", { live });
    forget("playlists");
    return r;
  },
  /** A post's comments as last read; runs no tool. */
  thread: (platform, post) => call(`/api/thread?${q({ platform, post })}`),
  /** Read a post's comments now with its platform's tool; two asks at once share one reading. */
  readThread: (platform, post_id) => {
    const key = `${platform}:${post_id}`;
    if (!reading.has(key)) {
      const p = call("/api/thread", { platform, post_id }).finally(() => {
        reading.delete(key);
        forget("people");
      });
      reading.set(key, p);
    }
    return reading.get(key);
  },
  people: () => once("people", () => call("/api/people")),
  /** Run a platform's tool for every post's comments, or its followers. what: "comments" or "followers". */
  refreshPeople: (platform, what) => call("/api/people/refresh", { platform, what }).finally(() => forget("people")),
  /** Runs every platform's tool: call only from the Inbox. */
  inbox: () => once("inbox", () => call("/api/inbox")),
  /** True once the inbox has been read in this page (its count can be shown). */
  inboxRead: () => cache.has("inbox"),

  snapshot: async () => {
    const r = await call("/api/snapshot", {});
    forget();
    return r;
  },
  link: async (platform, post_id, design) => {
    const r = await call("/api/link", { platform, post_id, design });
    forget();
    return r;
  },
  linkSuggested: async (items) => {
    const r = await call("/api/link/suggested", { items });
    forget();
    return r;
  },
  replyPreview: (action) => call("/api/reply/preview", action),
  replySend: (token) => call("/api/reply/send", { token }),
};
