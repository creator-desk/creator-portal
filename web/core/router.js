// The page's addresses, the same in every skin, so switching skins keeps
// your place and a link copied from one opens in another.
//
//   #/content                    the designs and their posts
//   #/design/<slug>              one design
//   #/post/<platform>/<id>       one post and its comments; /<comment id> after it shows that one
//   #/calendar[/<yyyy-mm-dd>]    the plan, around a day
//   #/reception[/<days>]         how the work was received, over 7, 30 or 90 days
//   #/playlists                  each playlist and custom page, played as the panel plays it
//   #/people                     who comments and who follows
//   #/divoom[/conversations]     account overview or saved comments by artwork
//   #/inbox                      unanswered comments (reads every platform)
//
// The phone's copy has no playlists: that address opens Content there. Its
// People view says so when the copy carries no one (phone_people off).

import { PHONE } from "./api.js";

export const VIEWS = PHONE ? ["content", "calendar", "reception", "divoom", "people", "inbox"] : ["content", "calendar", "reception", "divoom", "playlists", "people", "inbox"];
export const RANGES = [7, 30, 90];

const DAY = /^\d{4}-\d{2}-\d{2}$/;

export function parse(hash = location.hash) {
  const parts = hash
    .replace(/^#\/?/, "")
    .split("/")
    .filter(Boolean)
    .map((x) => {
      try {
        return decodeURIComponent(x);
      } catch {
        return x;
      }
    });
  const [view, a, b, c] = parts;
  if (PHONE && view === "playlists") return { view: "content" };
  switch (view) {
    case "design":
      return a ? { view: "design", slug: a } : { view: "content" };
    case "post":
      return a && b ? { view: "post", platform: a, id: b, ...(c ? { comment: c } : {}) } : { view: "content" };
    case "calendar":
      return { view: "calendar", date: DAY.test(a || "") ? a : null };
    case "reception": {
      const days = Number(a);
      return { view: "reception", days: RANGES.includes(days) ? days : 30 };
    }
    case "playlists":
      return { view: "playlists" };
    case "people":
      return { view: "people" };
    case "divoom":
      return a === "conversations" ? { view, conversations: true } : { view };
    case "inbox":
      return { view: "inbox" };
    default:
      return { view: "content" };
  }
}

export function href(r) {
  const e = encodeURIComponent;
  switch (r.view) {
    case "design":
      return `#/design/${e(r.slug)}`;
    case "post":
      return `#/post/${e(r.platform)}/${e(r.id)}${r.comment ? `/${e(r.comment)}` : ""}`;
    case "calendar":
      return r.date ? `#/calendar/${r.date}` : "#/calendar";
    case "reception":
      return r.days && r.days !== 30 ? `#/reception/${r.days}` : "#/reception";
    case "playlists":
      return "#/playlists";
    case "people":
      return "#/people";
    case "divoom":
      return r.conversations ? "#/divoom/conversations" : "#/divoom";
    case "inbox":
      return "#/inbox";
    default:
      return "#/content";
  }
}

/** The tab a route belongs to: a design or post lives under Content. */
export const tabOf = (r) => (r.view === "design" || r.view === "post" ? "content" : r.view);

let view = { view: "content" };
/** The view this address is, or the one the design or post it names was opened from. */
export function under(r) {
  if (r.view !== "design" && r.view !== "post") view = r;
  return view;
}

export function go(r, { replace = false } = {}) {
  const to = typeof r === "string" ? r : href(r);
  if (replace) history.replaceState(null, "", to);
  else if (location.hash !== to) {
    location.hash = to; // the browser fires hashchange itself
    return;
  }
  // replaceState fires nothing, and the same address fires nothing: render once.
  window.dispatchEvent(new HashChangeEvent("hashchange"));
}
