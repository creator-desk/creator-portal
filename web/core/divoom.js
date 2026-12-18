// The Divoom view's body, the same in every skin (each wraps it in its own
// frame and styles the cp-dv-* classes): the account's level, points and
// today's missions, the comments waiting for an answer and the message
// threads when the phone's copy carries them, and the running contest with
// Divoom's announcements, as the hourly snapshot last read them. Names and
// messages are other people's words: text only. Reads
// the account or saved conversations (on the phone, the copy) without running a tool.

import { h } from "./dom.js";
import { api } from "./api.js";
import { num, readAt } from "./ui.js";
import { day, isNum, when, ago, plural } from "./format.js";
import { conversations } from "./conversations.js";
import { href } from "./router.js";

const PLATFORM = "divoom";

function card(title, read, ...body) {
  return h(
    "section",
    { class: "cp-card cp-dv-card" },
    h("div", { class: "cp-card-head" }, h("h3", {}, title), read),
    h("div", { class: "cp-card-body" }, ...body),
  );
}

const notRead = (what) => h("p", { class: "cp-muted" }, `${what} has not been read yet. The hourly snapshot reads it with the Divoom tool.`);

function stat(label, value, note) {
  return h("div", { class: "cp-dv-stat" }, h("span", { class: "cp-dv-label" }, label), h("span", { class: "cp-dv-value" }, value), note ? h("span", { class: "cp-dv-note cp-muted" }, note) : null);
}

function level(r) {
  if (!r) return card("Level", null, notRead("Your level"));
  const next = isNum(r.level) ? `to level ${r.level + 1}` : "to the next level";
  return card(
    "Level",
    readAt(r.read_at),
    h(
      "div",
      { class: "cp-dv-stats" },
      stat("Level", num(r.level), r.tier || null),
      stat("Points", num(r.points)),
      stat("Experience", num(r.experience_to_next_level), next),
    ),
  );
}

function missions(r) {
  if (!r) return null;
  const list = r.missions || [];
  return card(
    "Today's missions",
    readAt(r.read_at),
    list.length
      ? h(
          "ul",
          { class: "cp-dv-missions" },
          list.map((m) =>
            h(
              "li",
              { class: ["cp-dv-mission", m.done ? "cp-dv-done" : ""] },
              h("span", { class: "cp-dv-tick", "aria-label": m.done ? "done" : "not done" }, m.done ? "✓" : "○"),
              h("span", { class: "cp-dv-mission-name" }, m.name || "A mission"),
              h("span", { class: "cp-dv-note cp-muted" }, isNum(m.experience) ? `+${m.experience} exp` : "", isNum(m.per_day) && m.per_day > 1 ? `, up to ${m.per_day} a day` : ""),
            ),
          ),
        )
      : h("p", { class: "cp-muted" }, "Divoom listed no missions."),
  );
}

function contest(c) {
  if (!c) return card("Contest", null, notRead("The contest"));
  const head = c.running
    ? [
        h("div", { class: "cp-dv-stats" }, stat("Contest", c.key || "—"), stat("Entries", num(c.entries)), stat("Artists", num(c.artists))),
        c.entry_title_prefix ? h("p", { class: "cp-small" }, "An entry is drawn in the Divoom app and titled ", h("code", {}, `${c.entry_title_prefix}<name>`), ".") : null,
      ]
    : [h("p", {}, "No contest is running.")];
  const news = c.announcements || [];
  return card(
    "Contest",
    readAt(c.read_at),
    ...head,
    news.length
      ? h(
          "div",
          { class: "cp-dv-news" },
          h("h4", {}, "Divoom's announcements"),
          h(
            "ul",
            {},
            news.map((a) =>
              h(
                "li",
                {},
                h("span", { class: "cp-read" }, /^\d{4}-\d{2}-\d{2}/.test(a.date || "") ? day(`${a.date.slice(0, 10)}T12:00:00`) : "—"),
                " ",
                a.url ? h("a", { href: a.url, target: "_blank", rel: "noopener noreferrer" }, a.title || "An announcement") : h("span", {}, a.title || "An announcement"),
                a.pinned ? h("span", { class: "cp-dv-note cp-muted" }, " pinned") : null,
              ),
            ),
          ),
        )
      : null,
  );
}

/** A time as the comment thread shows it: the moment, and its age on hover. */
const at = (iso) => (iso ? h("time", { class: "cp-read", datetime: iso, title: ago(iso) }, when(iso)) : h("span", { class: "cp-read" }, "no time given"));

function unanswered(list) {
  if (!list) return null;
  return card(
    "Waiting for your answer",
    null,
    list.length
      ? h(
          "ul",
          { class: "cp-dv-list" },
          list.map((c) =>
            h(
              "li",
              {},
              h("div", { class: "cp-dv-line" }, h("bdi", { class: "cp-dv-who" }, c.author || "someone"), at(c.created_at)),
              h("p", { class: "cp-dv-text", dir: "auto" }, c.text),
              h("a", { class: "cp-small", href: href({ view: "post", platform: PLATFORM, id: c.post_id, comment: c.comment_id }) }, `On ${c.title || "a post"}`),
            ),
          ),
        )
      : h("p", { class: "cp-muted" }, "Every comment in the threads read has your answer."),
  );
}

function messages(m) {
  if (!m) return null;
  const list = m.threads || [];
  return card(
    "Messages",
    readAt(m.read_at),
    list.length
      ? h(
          "ul",
          { class: "cp-dv-list" },
          list.map((t) => h("li", {}, h("div", { class: "cp-dv-line" }, h("bdi", { class: "cp-dv-who" }, t.name || "someone whose name was not read"), at(t.date)), h("p", { class: "cp-dv-text", dir: "auto" }, t.last_message))),
        )
      : h("p", { class: "cp-muted" }, "No message threads."),
    h("p", { class: "cp-small cp-muted" }, "Each thread's last message, which may be yours or theirs: Divoom does not say.", m.truncated && isNum(m.total) ? ` The newest ${plural(list.length, "thread")} of ${m.total}.` : ""),
  );
}

// Divoom dates an announcement by its day; read at noon local time, so a
// time zone west of UTC does not show the day before.

/** Fill `container` with the view; returns what to call when it goes away. */
export function divoomView(container, model, route) {
  const tab = (label, active) => h("a", {
    href: href({ view: PLATFORM, conversations: active }),
    "aria-current": active === !!route.conversations ? "page" : null,
  }, label);
  const root = h("div");
  container.replaceChildren(
    h("nav", { class: "cp-dv-tabs", "aria-label": "Divoom" }, tab("Overview", false), tab("Conversations", true)),
    root,
  );
  if (route.conversations) return conversations(root, model);

  let gone = false;
  root.replaceChildren(h("p", { class: "cp-muted" }, "Reading…"));
  api
    .account()
    .then((doc) => {
      if (gone) return;
      const a = doc?.platforms?.[PLATFORM] || {};
      root.replaceChildren(
        h("div", { class: "cp-dv" },
          level(a.rewards),
          missions(a.rewards),
          unanswered(a.unanswered),
          messages(a.messages),
          contest(a.contest),
        ),
      );
    })
    .catch((e) => {
      if (!gone) root.replaceChildren(h("p", { class: "cp-warn" }, String(e.message || e)));
    });
  return () => {
    gone = true;
  };
}
