// The brand's Amazon Associates figures, from `amz-assoc`: one section every
// skin puts under Reception, after the Website. Read at most once a day, so
// the figures are labelled with when they were read; a sign-in Amazon asks
// for keeps the last good figures and shows the owner's command.

import { api, PHONE } from "./api.js";
import { h, append } from "./dom.js";
import { chartCard, columns, dataTable, hbars } from "./charts.js";
import { fmt, isNum, plural, DASH } from "./format.js";
import { readAt } from "./ui.js";

const STATE_WORDS = {
  signin: "Amazon asks for a sign-in again",
  later: "Amazon's page did not read; tried again at the next run",
  endpoint: "Amazon's report address changed; waiting for a new amz-assoc",
  window: "Chrome could not open its minimized window",
  missing: "amz-assoc is not installed",
  failed: "The last read failed",
};

const NOTICE_WORDS = {
  tax_info_missing: "Tax information",
  payment_info_missing: "Payment information",
  sales_deadline: "Qualifying sales deadline",
  account_review: "Account review",
  other: "Notice",
};

/** An amount (a decimal string) in the account's currency. */
export function money(amount, currency = "USD") {
  const n = Number(amount);
  if (amount == null || amount === "" || !Number.isFinite(n)) return DASH;
  try {
    return new Intl.NumberFormat(undefined, { style: "currency", currency }).format(n);
  } catch {
    return `${n.toFixed(2)} ${currency}`;
  }
}

/** A percent string from amz-assoc ("14.29"), or a dash with no clicks. */
export const percent = (p) => (p == null || p === "" ? DASH : `${Number(p).toFixed(2)}%`);

const dayLabel = (ymd) => new Date(`${ymd}T12:00:00Z`).toLocaleDateString(undefined, { month: "short", day: "numeric", timeZone: "UTC" });

/** The section's figures drawn into `root`. `a` is /api/affiliate's answer, or the phone copy's totals. */
export function drawAffiliate(root, a) {
  const r = a.read || {};
  const cur = a.currency || "USD";
  const head = h(
    "div",
    { class: "cp-site-head" },
    h("h2", { class: "cp-site-title" }, "Affiliate"),
    h("p", { class: "cp-site-sub cp-muted" }, "Amazon Associates", a.store_id ? ` · ${a.store_id}` : "", r.last_ok ? [" · figures ", readAt(r.last_ok)] : " · never read"),
  );
  root.append(head);
  if (STATE_WORDS[r.state]) {
    const badge = h("span", { class: "cp-state cp-tone-serious" }, h("span", { class: "cp-state-dot", "aria-hidden": "true" }), STATE_WORDS[r.state]);
    const fix =
      r.state === "signin"
        ? PHONE
          ? " Sign in on your Mac."
          : [" The owner runs ", h("code", {}, r.remedy || "amz-assoc auth login --profile <name>"), ", then ", h("code", {}, "creator-portal affiliate read"), " or waits for tomorrow's read."]
        : null;
    head.append(h("p", { class: "cp-site-state" }, badge, PHONE || !r.problem || r.state === "signin" ? null : ` ${r.problem}.`, fix));
    if (r.last_ok) head.append(h("p", { class: "cp-site-sub cp-muted" }, "The figures below are from the last good read."));
  }

  const t = a.totals || {};
  const any = (a.days_read || 0) > 0;
  const count = a.days ? a.days.length : a.days_count || 0;
  root.append(
    h(
      "div",
      { class: "cp-site-tiles" },
      tile("Clicks", any ? fmt.format(t.clicks) : DASH),
      tile("Items ordered", any ? fmt.format(t.items_ordered) : DASH),
      tile("Earnings", any ? money(t.earnings, cur) : DASH),
      tile("Conversion", any ? percent(t.conversion_pct) : DASH),
      tile("Days read", `${a.days_read || 0} of ${count}`),
    ),
  );
  if (!PHONE && a.notices?.length) {
    root.append(
      h(
        "ul",
        { class: "cp-aff-notices", "aria-label": "Amazon's notices" },
        a.notices.map((n) => h("li", {}, h("strong", {}, `${NOTICE_WORDS[n.kind] || NOTICE_WORDS.other}: `), n.text)),
      ),
    );
  }
  if (!any) {
    root.append(h("p", { class: "cp-muted" }, r.last_ok ? "No day in this range has been read." : "No day has been read yet."));
    return;
  }
  if (!a.days) return; // The phone copy carries the totals only.
  if (r.state === "ok" && r.problem) root.append(h("p", { class: "cp-muted cp-site-more" }, `Partly read: ${r.problem}.`));

  const grid = h("div", { class: "cp-site-grid" });
  root.append(grid);
  const every = a.days.length > 45 ? 14 : a.days.length > 14 ? 7 : 1;
  // Both cards exist before either is drawn: a chart takes its width from
  // its card as it is drawn, and a lone card fills the row.
  const perDay = [
    ["Clicks per day", "clicks", (v) => fmt.format(v), "A day no read covered has no column."],
    ["Earnings per day", "earnings", (v) => money(v, cur), "Amazon's figures change as orders ship or return; each read replaces the last 90 days."],
  ].map(([title, field, show, note]) => ({ title, field, show, c: chartCard(grid, { title, note }) }));
  for (const { title, field, show, c } of perDay) {
    columns(c.body, {
      ariaLabel: `${title} over ${a.days.length} days`,
      every,
      height: 160,
      items: a.days.map((d) => ({
        label: dayLabel(d.day),
        title: dayLabel(d.day),
        value: d[field] == null ? null : Number(d[field]),
        tip: isNum(d.clicks)
          ? [
              { label: "Clicks", value: fmt.format(d.clicks) },
              { label: "Items ordered", value: fmt.format(d.items_ordered) },
              { label: "Earnings", value: money(d.earnings, cur) },
            ]
          : [{ label: "Not read", value: DASH }],
      })),
    });
    c.table.append(dataTable(["Day", title], a.days.map((d) => [dayLabel(d.day), d[field] == null ? DASH : show(d[field])])));
  }

  const items = a.items;
  const c = chartCard(grid, {
    title: "Products",
    note: items ? `${dayLabel(items.from)} to ${dayLabel(items.to)}, as last read; the range above does not apply.` : "Not read yet.",
    cls: "cp-site-wide",
  });
  if (!items || !items.list.length) {
    const none = h("p", { class: "cp-muted" }, items ? "No product had a click in these days." : "Products are read with the daily figures.");
    c.body.append(none);
    c.table.append(none.cloneNode(true));
  } else {
    hbars(c.body, {
      ariaLabel: "Products, by clicks",
      labelWidth: 220,
      items: items.list.map((p) => ({
        label: p.title || p.asin,
        value: p.clicks,
        tip: [
          { label: "Clicks", value: fmt.format(p.clicks) },
          { label: "Items ordered", value: fmt.format(p.items_ordered) },
          { label: "Earnings", value: money(p.earnings, cur) },
        ],
      })),
    });
    if (items.more) c.body.append(h("p", { class: "cp-muted cp-site-more" }, `and ${plural(items.more, "more")}`));
    c.table.append(
      dataTable(
        ["Product", "ASIN", "Clicks", "Ordered", "Shipped", "Returns", "Earnings"],
        items.list.map((p) => [p.title, p.asin, fmt.format(p.clicks), fmt.format(p.items_ordered), fmt.format(p.items_shipped), fmt.format(p.returns), money(p.earnings, cur)]),
        { text: [1] },
      ),
    );
  }

  if (a.runs?.length) {
    root.append(
      h(
        "details",
        { class: "cp-aff-runs" },
        h("summary", {}, "Recent reads"),
        dataTable(
          ["When", "Report", "Exit", "Reason", "Seconds"],
          a.runs.map((x) => [new Date(x.at).toLocaleString(), x.command, x.code == null ? "stopped" : String(x.code), x.reason || "", String(x.seconds)]),
          { text: [1, 3] },
        ),
      ),
    );
  }
}

function tile(label, text) {
  return h("div", { class: "cp-site-tile" }, h("p", { class: "cp-site-tile-label" }, label), h("p", { class: "cp-site-tile-n" }, text));
}

/**
 * The Affiliate section under Reception: appended now, filled when it is
 * read. Nothing is shown when the source is not set up. `live()` says
 * whether the view is still the one that asked.
 */
export function affiliateSection(parent, days, live = () => true) {
  const root = h("section", { class: "cp-site cp-aff", "aria-label": "Affiliate" });
  parent.append(root);
  api
    .affiliate(days)
    .then((a) => {
      if (!live()) return;
      if (!a || !a.configured) return root.remove();
      drawAffiliate(root, a);
    })
    .catch((e) => {
      if (!live()) return;
      if (e?.state === "missing") return root.remove();
      append(root, [h("p", { class: "cp-warn" }, `The affiliate figures were not read: ${e.message}`)]);
    });
  return root;
}
