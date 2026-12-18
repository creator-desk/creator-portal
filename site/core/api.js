// The phone's copy of web/core/api.js: the same names, answered from the one
// document the Mac uploaded (creator-portal-phone/v1). It asks nothing of any
// server and changes nothing. `make site` puts this file over the portal's.

export const SECRET = "";
export const WRITES = false;
export const PHONE = true;

export class ApiError extends Error {
  constructor(message, state, status) {
    super(message);
    this.state = state;
    this.status = status;
  }
}

let doc = null;
/** The document every view reads. */
export function use(d) {
  doc = d;
}

export const artUrl = (slug, variant = "art") => doc?.art?.[slug]?.[variant] || "";
export const tuneUrl = () => "";
/** Whether this copy carries other people's names and comments. */
export const hasPeople = () => !!doc?.people;

/** Nothing to forget: the one document is the page's only reading. */
export function forget() {}

const given = (what, v) => (v ? Promise.resolve(v) : Promise.reject(new ApiError(`${what} is not in this copy`, "missing")));
const onTheMac = async () => {
  throw new ApiError("This is on your Mac: open the portal there.", "missing");
};

/** The plan between two dates: an entry is in when its date or a slot's day is, as the portal's own answer has it. */
function between(cal, from, to) {
  if (!cal) return cal;
  const inside = (d) => !!d && (!from || d >= from) && (!to || d <= to);
  return { ...cal, entries: cal.entries.filter((e) => inside(e.date) || e.slots.some((s) => inside(s.day))) };
}

export const api = {
  status: () => given("The platforms' state", doc.status),
  content: () => given("Content", doc.content),
  art: () => given("The art", { designs: Object.fromEntries(Object.entries(doc.art || {}).map(([slug, v]) => [slug, Object.keys(v)])) }),
  sparks: (days = 7) => given("The hourly counts", doc.sparks?.[days <= 7 ? 7 : 30]),
  reception: (days = 30) => given("Reception", doc.reception?.[days]),
  /** The site's counts; null in a copy made before the Website source or with it off. */
  website: (days = 30) => Promise.resolve(doc.website?.[days] || null),
  /** The Health line as of the upload; null in a copy made before it. */
  health: () => Promise.resolve(doc.health || null),
  /** The Associates totals; null in a copy made before the Affiliate source or with it off. */
  affiliate: (days = 30) => Promise.resolve(doc.affiliate?.[days] || null),
  calendar: (from, to) => given("The calendar", between(doc.calendar, from, to)),
  history: (platform, post) =>
    given("This post's history", doc.history?.[`${platform}:${post}`]).then((h) => ({ platform, post, days: doc.history_days, ...h })),
  /** How many comments waited on each platform when the Mac last read them; null when it never has. */
  waiting: () => doc.inbox || null,
  conversations: () => Promise.resolve(doc.people?.divoom?.threads ?? null),
  account: () =>
    given(
      "The account",
      doc.account && {
        platforms: Object.fromEntries(
          Object.entries(doc.account).map(([p, v]) => [p, doc.people?.[p] ? { ...v, unanswered: doc.people[p].unanswered || [] } : v]),
        ),
      },
    ),

  inboxRead: () => false,
  inbox: onTheMac,
  playlists: onTheMac,
  refreshPlaylists: onTheMac,
  /** A post's thread as the Mac last read it, when the copy carries people (phone_people). */
  thread: (platform, post) => (doc.people?.[platform] ? Promise.resolve({ platform, post, thread: doc.people[platform].threads?.[post] || null }) : onTheMac()),
  readThread: onTheMac,
  /**
   * Who follows and comments, in the shape of the portal's /api/people, when
   * the copy carries them. The watcher's follow-backs are left out on
   * purpose: they stay on the Mac, and the People view says so.
   */
  people: () =>
    doc.people
      ? Promise.resolve({
          platforms: Object.entries(doc.people).map(([platform, v]) => ({ platform, followers: v.followers || undefined, following: v.following || undefined, comments: v.comments, people: v.people || [] })),
          watcher: false,
        })
      : onTheMac(),
  refreshPeople: onTheMac,
  snapshot: onTheMac,
  link: onTheMac,
  linkSuggested: onTheMac,
  replyPreview: onTheMac,
  replySend: onTheMac,
};
