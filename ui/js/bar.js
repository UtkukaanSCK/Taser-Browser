"use strict";
// The bookmarks bar in the strip (Rust decides what is on it and whether it
// is up; see bookmarks/bar.rs). One Tab stop: the arrows, Home and End move
// along it. What does not fit is left to the overflow button. Names and
// addresses are untrusted: textContent only.
(() => {
  const { $, send } = ui;
  const bar = $("bmbar");
  const box = $("bm-items");
  const empty = $("bm-bar-empty");
  const more = $("bm-bar-more");
  /** The items' generation (Rust ignores commands naming another one). */
  let gen = 0;
  /** Rust has more items than it sent. */
  let beyond = false;
  /** How many items are on the bar. */
  let fitting = 0;

  const str = (v) => (typeof v === "string" ? v : "");
  /** A button's left edge: Rust places its popup there. */
  const left = (b) => Math.max(0, Math.round(b.getBoundingClientRect().left));
  const buttons = () => [...box.children, more].filter((b) => !b.hidden);

  /** Makes `to` the bar's one Tab stop. */
  function rove(to) {
    for (const b of [...box.children, more]) b.tabIndex = b === to ? 0 : -1;
  }

  /** Hides the items past the bar's edge and shows the overflow button. */
  function fit() {
    if (bar.hidden) return;
    const all = [...box.children];
    for (const b of all) b.hidden = false;
    more.hidden = !beyond;
    const cut = () => {
      const edge = box.getBoundingClientRect().right + 0.5;
      return all.findIndex((b) => b.getBoundingClientRect().right > edge);
    };
    let at = cut();
    // The overflow button takes room of its own: measured again with it.
    if (at >= 0 && more.hidden) {
      more.hidden = false;
      at = cut();
    }
    fitting = at < 0 ? all.length : at;
    for (const b of all.slice(fitting)) b.hidden = true;
    const shown = buttons();
    if (shown.length && !shown.some((b) => b.tabIndex === 0)) rove(shown[0]);
  }

  function icon(data, folder) {
    if (str(data).startsWith("data:image/png;base64,")) {
      const img = document.createElement("img");
      // Never the target of a press: the icon can change between a press
      // and its release, and the button must get the click.
      img.className = "pointer-events-none size-4 shrink-0";
      img.alt = "";
      img.draggable = false;
      img.src = data;
      return img;
    }
    return $(folder ? "bm-folder-glyph" : "bm-page-glyph").content.firstElementChild.cloneNode(true);
  }

  /** The button of one item: a folder ({f}) or a bookmark ({u, t, i}). */
  function item(it, i) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "bar-item";
    b.tabIndex = -1;
    const folder = typeof it.f === "string";
    const url = str(it.u);
    const name = folder ? it.f || xbT("bookmarks.folder.unnamed") : str(it.t);
    const label = document.createElement("span");
    label.className = "truncate";
    label.textContent = name || url;
    b.append(icon(it.i, folder), label);
    b.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      send(`bm-bar-menu:${gen}:${i}:${left(b)}`);
    });
    if (folder) {
      b.setAttribute("aria-label", xbT("bookmarks.bar.folder", { name }));
      b.setAttribute("aria-haspopup", "dialog");
      b.setAttribute("aria-expanded", "false");
      b.title = name;
      // A press while its list is open closes it (the list loses the focus
      // before the click lands): Rust needs to know the two belong together.
      b.addEventListener("pointerdown", (e) => {
        if (e.button === 0) send(`bm-bar-press:${i}`);
      });
      b.addEventListener("click", () => send(`bm-bar-folder:${gen}:${i}:${left(b)}`));
      return b;
    }
    b.title = name ? `${name}\n${url}` : url;
    const open = (tab) => send(`bm-bar-open:${gen}:${i}:${tab ? "t" : "s"}`);
    b.addEventListener("click", (e) => open(e.ctrlKey));
    b.addEventListener("auxclick", (e) => {
      if (e.button !== 1) return;
      e.preventDefault();
      open(true);
    });
    b.addEventListener("keydown", (e) => {
      if (e.key !== "Enter" || !e.ctrlKey) return;
      e.preventDefault();
      open(true);
    });
    return b;
  }

  /** The items of the top level; `more`: there are others than these. */
  function show(serial, data) {
    const items = Array.isArray(data && data.items) ? data.items : [];
    // The bar's Tab stop, and whether the keyboard is on the bar: the strip
    // keeps its active element while a page has the keyboard, and a redraw
    // then must not ask for it back.
    const stop = [...box.children].findIndex((b) => b.tabIndex === 0);
    const held = box.contains(document.activeElement) && document.hasFocus();
    gen = serial;
    beyond = !!(data && data.more);
    box.replaceChildren(...items.map((it, i) => item(it || {}, i)));
    box.hidden = items.length === 0;
    empty.hidden = items.length > 0;
    fit();
    // A redraw keeps the Tab stop, and the keyboard, at their place.
    if (stop >= 0) {
      const shown = buttons();
      const to = shown[Math.min(stop, shown.length - 1)];
      if (!to) return;
      rove(to);
      if (held) to.focus();
    }
  }

  /** New icons for buttons that stay: [[i, data or null], ...]. */
  function icons(serial, changes) {
    if (serial !== gen || !Array.isArray(changes)) return;
    for (const [i, data] of changes) {
      const old = box.children[i]?.firstElementChild;
      if (old) old.replaceWith(icon(data, false));
    }
  }

  /** The button whose list is open: an item's place, "more" or none. */
  function expanded(at) {
    const open = at === "more" ? more : box.children[at];
    for (const b of [...box.children, more]) {
      if (b.hasAttribute("aria-haspopup")) b.setAttribute("aria-expanded", String(b === open));
    }
  }

  /** Back to the item the keyboard was on (a popup of the bar closed). */
  function focus() {
    const shown = buttons();
    const to = shown.find((b) => b.tabIndex === 0) || shown[0];
    if (to && !bar.hidden) to.focus();
  }

  more.addEventListener("pointerdown", (e) => {
    if (e.button === 0) send("bm-bar-press");
  });
  more.addEventListener("click", () => send(`bm-bar-more:${gen}:${fitting}:${left(more)}`));
  more.addEventListener("contextmenu", (e) => e.preventDefault());
  bar.addEventListener("contextmenu", (e) => e.preventDefault());
  bar.addEventListener("focusin", (e) => {
    if (e.target instanceof HTMLButtonElement) rove(e.target);
  });
  bar.addEventListener("keydown", (e) => {
    if (e.ctrlKey || e.altKey || e.metaKey || e.shiftKey || e.isComposing) return;
    const all = buttons();
    const at = all.indexOf(e.target);
    if (at < 0) return;
    const n = all.length;
    const to = { ArrowRight: (at + 1) % n, ArrowLeft: (at + n - 1) % n, Home: 0, End: n - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    all[to].focus();
  });
  // Also when the bar comes up: its size was none until then.
  new ResizeObserver(fit).observe(bar);

  window.xbBar = Object.freeze({ show, icons, expanded, focus });
})();
