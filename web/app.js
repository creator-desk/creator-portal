// The page: reads the portal's documents once, mounts the chosen skin, and
// hands it each address. Switching skins keeps the address and the data;
// only the stylesheet and the skin's module change.
//
// A skin is a module at /skins/<id>/skin.js exporting
//   mount(root, ctx) -> { render(route, model), unmount() }
// where ctx.model() is the current model, ctx.reload() re-reads every
// document (after Refresh or a change) and renders again.

import { api, forget } from "./core/api.js";
import { model } from "./core/model.js";
import { parse } from "./core/router.js";
import { SKINS, skinId, applyTheme } from "./core/skin.js";
import { h } from "./core/dom.js";
import { hideTip } from "./core/charts.js";

applyTheme();
const root = document.getElementById("app");
let m = null;
let skin = null;
let mounting = Promise.resolve();

async function load() {
  const [status, content, art] = await Promise.all([api.status(), api.content(), api.art()]);
  m = model({ status, content, art });
}

function render() {
  if (!skin || !m) return;
  hideTip();
  // Each skin replaces the Divoom navigation when its address changes.
  const inTabs = document.activeElement?.closest(".cp-dv-tabs");
  skin.render(parse(), m);
  if (inTabs) root.querySelector('.cp-dv-tabs [aria-current="page"]')?.focus({ preventScroll: true });
}

/** Swap the skin's stylesheet, waiting for the new one so nothing flashes unstyled. */
function useStylesheet(id) {
  const want = `./skins/${id}/skin.css`;
  const old = document.getElementById("skin-css");
  if (old && old.getAttribute("href") === want) return Promise.resolve();
  const link = h("link", { rel: "stylesheet", href: want });
  return new Promise((done) => {
    link.addEventListener("load", done, { once: true });
    link.addEventListener("error", done, { once: true });
    document.head.append(link);
  }).then(() => {
    old?.remove();
    link.id = "skin-css";
  });
}

const ctx = {
  model: () => m,
  reload: async () => {
    forget();
    await load();
    render();
  },
};

function mount(id) {
  mounting = mounting.then(async () => {
    const mod = await import(`./skins/${id}/skin.js`);
    await useStylesheet(id);
    skin?.unmount?.();
    root.replaceChildren();
    document.documentElement.dataset.skin = id;
    document.title = `Creator portal · ${SKINS.find((s) => s.id === id)?.name || id}`;
    skin = mod.mount(root, ctx);
    render();
  });
  return mounting;
}

window.addEventListener("hashchange", render);
window.addEventListener("cp:skin", (e) => mount(e.detail));

(async () => {
  try {
    await load();
    await mount(skinId());
  } catch (e) {
    root.replaceChildren(
      h(
        "div",
        { class: "cp-failed" },
        h("h1", {}, "The portal could not read its data"),
        h("p", {}, String(e.message || e)),
        h("p", {}, "Reload the page; if it stays, run `creator-portal status` in a terminal."),
      ),
    );
  }
})();
