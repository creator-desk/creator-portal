// One kept read for the whole gallery. Opening a piece only builds DOM.
// Only an explicit replies array groups comments, even for our own words.
import { h, icon, ICONS } from "./dom.js";
import { api, PHONE } from "./api.js";
import { artImg } from "./art.js";
import { ago, plural, when } from "./format.js";
import { readAt } from "./ui.js";
import { commentList, flat } from "./thread.js";

function timestamp(c) {
  const ms = typeof c?.created_at === "string" ? Date.parse(c.created_at) : NaN;
  return Number.isFinite(ms) ? ms : -Infinity;
}

const newest = (items) => items.reduce((best, c) => timestamp(c) > timestamp(best) ? c : best, null);

/** Sort pieces and top-level discussions by their newest dated comment or
 * reply. Keep ties and undated entries in source order, after dated ones. */
export function pieces(posts, threads) {
  const rows = [];
  for (const post of posts) {
    if (post.platform !== "divoom") continue;
    const thread = threads?.[post.id];
    const saved = Array.isArray(thread?.comments);
    const groups = saved ? thread.comments.map((root) => {
      const items = flat([root]);
      return { root, items, latest: newest(items) };
    }) : [];
    const reported = post.counts?.comments;
    if (!groups.length && !(reported > 0) && !thread?.more) continue;
    groups.sort((a, b) => timestamp(b.latest) - timestamp(a.latest));
    const all = groups.flatMap((g) => g.items);
    rows.push({
      post, reported, saved, read: thread?.read_at, latest: groups[0]?.latest,
      comments: groups.map((g) => g.root), size: all.length,
      partial: !!thread?.more || all.some((c) => c.replies_cut),
      mismatch: saved && Number.isFinite(reported) && reported !== all.length,
    });
  }
  return rows.sort((a, b) => timestamp(b.latest) - timestamp(a.latest));
}

const stamp = (iso, verb) => iso && Number.isFinite(Date.parse(iso))
  ? readAt(iso, { verb })
  : h("span", { class: "cp-read" }, verb + " at an unknown time");

function piece(model, row, first) {
  const { post, reported, saved, read, latest, comments, size, partial, mismatch } = row;
  const art = model.postArt(post);
  const title = post.title || post.designTitle || "Untitled artwork";
  const activity = latest
    ? h("time", { datetime: latest.created_at, title: when(latest.created_at) }, "Latest activity · ", ago(latest.created_at))
    : "Activity time unknown";
  const summary = h("div", { class: "cp-piece-head" },
    artImg(model, art?.slug, { variant: art?.variant, label: "No art" }),
    h("div", { class: "cp-piece-info" },
      h("div", { class: "cp-piece-title" }, h("bdi", {}, title), art?.suggested && art.variant ? h("span", { class: "cp-tag" }, "Suggested art") : null),
      h("div", { class: "cp-piece-activity" }, activity),
      h("div", { class: "cp-piece-count" }, icon(ICONS.comment, { size: 15 }),
        Number.isFinite(reported) ? plural(reported, "comment") : "Comments —",
        saved ? ` · ${size} saved` : " · Thread unavailable"),
      partial || mismatch ? h("span", { class: "cp-small cp-warn" }, partial ? "Partial thread" : "Counts differ") : null,
    ),
    size ? icon(ICONS.right) : null,
  );
  const times = h("div", { class: "cp-piece-times" },
    Number.isFinite(reported) ? stamp(post.as_of, "Counted") : h("span", { class: "cp-read" }, "Count unreported"),
    saved ? stamp(read, "Saved") : null,
  );
  const preview = latest ? h("div", { class: "cp-piece-preview" },
    h("bdi", {}, latest.yours ? "You" : latest.author || "Someone"), " · ", h("bdi", {}, latest.text)) : null;
  const heading = h(size ? "summary" : "div", {}, summary, preview, times);
  const card = h(size ? "details" : "article", { class: "cp-piece", open: first && !!size }, heading);
  if (size) {
    const draw = () => card.append(commentList(post, comments, { saved: true, latest }));
    if (first) draw();
    else card.addEventListener("toggle", draw, { once: true });
  }
  return card;
}

export function conversations(root, model) {
  let gone = false;
  root.className = "cp-conversations";
  const status = h("div", { role: "status" });
  root.replaceChildren(status);
  status.textContent = "Reading saved conversations…";

  async function load() {
    let threads, problem;
    try {
      threads = await api.conversations();
    } catch (e) {
      problem = e.message;
    }
    if (gone) return;
    const rows = pieces(model.posts, threads);
    status.replaceChildren(
      h("div", { class: "cp-piece-intro" },
        h("strong", {}, plural(rows.length, "piece")),
        h("span", { class: "cp-muted" }, "Newest dated activity first · Only known replies are indented"),
      ),
    );
    if (!threads) status.append(h("p", { class: "cp-warn" }, PHONE
      ? "This phone copy has no Divoom threads. Only counts are available."
      : "Saved threads could not be read. Only counts are available. " + (problem || "")));
    if (!rows.length) status.append(h("p", { class: "cp-muted" }, "No artwork with saved comments or a positive comment count in this copy."));
    const first = rows.find((row) => row.size);
    for (const row of rows) root.append(piece(model, row, row === first));
  }
  load();
  return () => { gone = true; };
}
