// One post's comments: every thread on it, with who wrote each, when, how
// many liked it, and our replies beneath. The copy last read shows at once;
// opening the post reads it again with the platform's tool, unless that
// tool is held for a person or the last snapshot counted no comments, when
// it waits for the button. Names and comments are other people's words.

import { h, icon, ICONS } from "./dom.js";
import { api, PHONE, WRITES, hasPeople } from "./api.js";
import { pname, ago, when, isNum, count, plural, paceOf } from "./format.js";
import { num, readAt, replyComposer } from "./ui.js";

/** A post read this recently in this page is not read again by itself. */
const RECENT_MS = 60e3;
const lastRead = new Map();

/** Every comment in a list of threads, replies included. */
export const flat = (comments) => comments.flatMap((c) => [c, ...flat(c.replies || [])]);

/** Whether opening a post may run its platform's tool without being asked. */
export function readsByItself(state, post, comment) {
  if (!["ok", "stale", "busy"].includes(state)) return false; // held, or a sign-in to renew: at the button only
  return post.counts?.comments !== 0 || !!comment;
}

function likes(c) {
  return h("span", { class: "cp-comment-likes", title: isNum(c.likes) ? undefined : "Not reported by this platform" }, icon(ICONS.heart, { size: 13 }), num(c.likes), h("span", { class: "cp-sr" }, " likes"));
}

export function commentList(p, comments, options = {}) {
  return h("ol", { class: "cp-comments" }, comments.map((c) => commentItem(p, c, options)));
}

function commentItem(p, c, options) {
  const { focus, saved, latest } = options;
  const tags = [
    c.yours ? h("span", { class: "cp-tag cp-tag-you" }, "You") : null,
    c.held_for_review ? h("span", { class: "cp-tag" }, "Held for your review") : null,
    c.we_liked ? h("span", { class: "cp-tag" }, "You liked it") : null,
    latest === c ? h("span", { class: "cp-tag cp-latest" }, "Latest") : null,
    !saved && !c.yours && c.answered === false ? h("span", { class: "cp-tag cp-tag-wait" }, "Waiting for your answer") : null,
  ];
  const li = h(
    "li",
    { class: ["cp-comment", c.yours ? "cp-yours" : "", focus && c.comment_id === focus ? "cp-focus" : ""] },
    h(
      "div",
      { class: "cp-comment-head" },
      h("bdi", { class: "cp-comment-who" }, c.author || "someone"),
      tags,
      c.created_at ? h("time", { class: "cp-comment-when", datetime: c.created_at, title: ago(c.created_at) }, when(c.created_at)) : h("span", { class: "cp-comment-when" }, "no time given"),
      likes(c),
    ),
    h("p", { class: "cp-comment-text", dir: "auto" }, c.text ?? "Comment text unavailable"),
  );
  if (!saved && WRITES && !c.yours && c.answered === false) {
    const slot = h("div", { class: "cp-comment-reply" });
    const open = h("button", { type: "button", class: "cp-link-btn" }, "Reply");
    open.addEventListener("click", () => {
      slot.replaceChildren(replyComposer({ ...c, platform: p.platform, post_id: p.id }, { canReply: true }));
      slot.querySelector("textarea")?.focus();
    });
    slot.append(open);
    li.append(slot);
  }
  if (c.replies?.length) li.append(h("ol", { class: "cp-comments cp-replies" }, c.replies.map((r) => commentItem(p, r, options))));
  if (c.replies_cut) li.append(h("p", { class: "cp-warn cp-small" }, `${pname(p.platform)} counts more replies than it sent.`));
  return li;
}

/**
 * A post's comments, as a section to append. comment: the id of one to show
 * and mark, when the address names it.
 */
export function threadSection(m, p, { comment = null } = {}) {
  if (PHONE && !hasPeople()) return h("section", { class: "cp-thread", "aria-label": "Comments" }, h("h3", {}, "Comments"), h("p", { class: "cp-muted" }, "They stay on your Mac: open this post in the portal there to read them."));
  const key = `${p.platform}:${p.id}`;
  const said = h("p", { class: "cp-small cp-muted", role: "status" });
  const again = h("button", { type: "button", class: "cp-refresh" }, icon(ICONS.refresh), h("span", {}, "Read the comments"));
  const body = h("div", { class: "cp-thread-body" });
  const el = h("section", { class: "cp-thread", "aria-label": "Comments" }, h("div", { class: "cp-thread-head" }, h("div", {}, h("h3", {}, "Comments"), said), PHONE ? null : again), body);
  let busy = false;
  let shown = null;
  let placed = false;

  const draw = (t) => {
    shown = t;
    body.replaceChildren();
    again.lastChild.textContent = t ? "Read again" : "Read the comments";
    if (!t) {
      said.replaceChildren("Not read yet.");
      return;
    }
    const all = flat(t.comments);
    said.replaceChildren(`${plural(all.length, "comment")}, `, readAt(t.read_at, { ages: false }));
    if (t.comments.length) body.append(commentList(p, t.comments, { focus: comment }));
    else body.append(h("p", { class: "cp-muted" }, "No comments on this post when it was read."));
    const counted = p.counts?.comments;
    if (t.more) body.append(h("p", { class: "cp-warn cp-small" }, `${pname(p.platform)} has more comments on this post than its tool read.`));
    else if (isNum(counted) && counted > all.length) body.append(h("p", { class: "cp-warn cp-small" }, `${pname(p.platform)} counted ${count(counted)} at the last snapshot (`, readAt(p.as_of, { every: paceOf(p.platform) }), ")."));
    if (comment && !placed) {
      const at = body.querySelector(".cp-focus");
      if (at) {
        placed = true;
        requestAnimationFrame(() => at.scrollIntoView({ block: "center" }));
      } else if (!busy) body.prepend(h("p", { class: "cp-warn cp-small" }, "The comment this address names is not in what was read."));
    }
  };

  async function read() {
    if (busy) return;
    busy = true;
    again.setAttribute("aria-disabled", "true");
    said.replaceChildren(shown ? `Reading ${pname(p.platform)} again; until then, ` : `Reading ${pname(p.platform)}'s comments…`, shown ? readAt(shown.read_at, { ages: false }) : "");
    let problem = null;
    try {
      const doc = await api.readThread(p.platform, p.id);
      lastRead.set(key, Date.now());
      shown = doc.thread;
    } catch (e) {
      problem = e;
    }
    busy = false;
    again.removeAttribute("aria-disabled");
    if (!el.isConnected) return;
    draw(shown);
    if (problem) body.prepend(h("p", { class: "cp-warn", role: "alert" }, `Not read: ${problem.message}`));
  }
  again.addEventListener("click", read);

  (async () => {
    said.textContent = "…";
    const state = m.stateOf(p.platform).state;
    const byItself = !PHONE && readsByItself(state, p, comment) && !(Date.now() - (lastRead.get(key) || 0) < RECENT_MS);
    busy = byItself; // so a missing comment is not called missing before the fresh read
    let kept = null;
    let problem = null;
    try {
      const doc = await api.thread(p.platform, p.id);
      kept = doc.thread;
      problem = doc.problem || null;
    } catch (e) {
      problem = e.message;
    }
    busy = false;
    if (!el.isConnected) return;
    busy = byItself;
    draw(kept);
    busy = false;
    if (problem) body.prepend(h("p", { class: "cp-warn cp-small" }, problem));
    if (byItself) read();
    else if (!kept && p.counts?.comments === 0) said.replaceChildren("None, ", readAt(p.as_of, { every: paceOf(p.platform) }), ".");
    else if (!kept && PHONE) said.replaceChildren("Not read yet: the Mac reads a post's comments once its count changes.");
    else if (!kept) said.replaceChildren(`Not read yet. Reading runs ${pname(p.platform)}'s tool, whose sign-in may ask for your password.`);
  })();
  return el;
}

/** A link to one comment's place in its post's thread, or null when no stored post has that id. */
export function threadLink(m, href, platform, post, comment, label = "Open the thread") {
  if ((PHONE && !hasPeople()) || !platform || !post || !m.post(platform, post)) return null;
  return h("a", { class: "cp-thread-link", href: href({ view: "post", platform, id: post, comment }) }, label);
}
