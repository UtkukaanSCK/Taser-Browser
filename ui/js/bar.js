"use strict";
// The bookmarks bar in the strip (Rust decides what is on it and whether it
// is up; see bookmarks/bar.rs). One Tab stop: the arrows, Home and End move
// along it. What does not fit is left to the overflow button. An item is
// dragged along the bar or into a folder of it, and the address bar's page
// icon and links are dropped on it. Names, addresses and whatever a drag
// carries are untrusted: textContent only.
(() => {
  const { $, send } = ui;
  const bar = $("bmbar");
  const box = $("bm-items");
  const empty = $("bm-bar-empty");
  const more = $("bm-bar-more");
  const mark = $("bm-mark");
  const status = $("bm-bar-status");
  const pageIcon = $("site-info");
  /** What our own drags carry, and no address: dropped on a page they give it
   *  nothing. */
  const OWN = "application/x-xb-bar";
  /** The most of what a drag carries that is read, and of a dropped link's
   *  text that is sent (Rust cuts it too). */
  const MAX_READ = 65536;
  const MAX_TEXT = 512;
  /** What of ours is being dragged: an item ({kind: "move", from, gen}) or the
   *  page ({kind: "page"}). */
  let held = null;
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
    b.draggable = true;
    b.addEventListener("dragstart", (e) => pick(e, { kind: "move", from: i, gen }, "move"));
    b.addEventListener("dragend", drop);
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
      b.dataset.folder = "";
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

  // ------------------------------------------------------------ dragging

  function pick(e, what, effect) {
    held = what;
    // Only the type says it is ours: `held` says what it is.
    e.dataTransfer.setData(OWN, "1");
    e.dataTransfer.effectAllowed = effect;
  }

  function unmark() {
    mark.hidden = true;
    for (const b of box.children) b.removeAttribute("data-drop");
  }

  /** A drag of ours ended, wherever and however (Esc included). */
  function drop() {
    held = null;
    unmark();
  }

  /** What a drag carries that the bar takes: "move", "page", "link" or nothing. */
  function carried(e) {
    const types = e.dataTransfer?.types;
    if (!types) return null;
    if (types.includes(OWN)) return held ? held.kind : null;
    return types.includes("text/uri-list") ? "link" : null;
  }

  /** Where the pointer at `x` puts it: Rust's name for the place ("b<n>": in
   *  front of item n, "i<n>": into folder n), and the folder's button or the
   *  mark's edge. */
  function place(x) {
    const shown = [...box.children].filter((b) => !b.hidden);
    for (let i = 0; i < shown.length; i++) {
      const r = shown[i].getBoundingClientRect();
      if (x > r.right) continue;
      const part = (x - r.left) / r.width;
      const into = shown[i].dataset.folder !== undefined && !(held && held.from === i);
      if (into && part > 0.25 && part < 0.75) return { to: `i${i}`, into: shown[i] };
      return part < 0.5 ? { to: `b${i}`, x: r.left - 2 } : { to: `b${i + 1}`, x: r.right + 2 };
    }
    const last = shown[shown.length - 1];
    const end = last ? last.getBoundingClientRect().right + 2 : box.getBoundingClientRect().left;
    return { to: `b${shown.length}`, x: end };
  }

  function showMark(at) {
    unmark();
    if (at.into) {
      at.into.setAttribute("data-drop", "");
      return;
    }
    const x = at.x - bar.getBoundingClientRect().left - bar.clientLeft;
    mark.style.left = `${Math.max(0, x - 1)}px`;
    mark.hidden = false;
  }

  /** The drop effect that the drag's source allows: without one it is refused. */
  const effect = (allowed) => (/^(all|uninitialized|copy)/.test(allowed) ? "copy" : /^link/.test(allowed) ? "link" : "move");

  /** The first address of a dragged list of them. */
  const address = (list) =>
    str(list).slice(0, MAX_READ).split(/\r?\n/).map((l) => l.trim()).find((l) => l && !l.startsWith("#")) || "";

  /** The text of a dragged link: what its page wrote in it. Parsed into a
   *  document of its own, where nothing runs or loads. */
  function linkText(html) {
    if (!html) return "";
    const parsed = new DOMParser().parseFromString(html.slice(0, MAX_READ), "text/html");
    return (parsed.querySelector("a")?.textContent ?? "").trim().slice(0, MAX_TEXT);
  }

  bar.addEventListener("dragover", (e) => {
    if (!carried(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = effect(e.dataTransfer.effectAllowed);
    showMark(place(e.clientX));
  });
  bar.addEventListener("dragleave", (e) => {
    if (!bar.contains(e.relatedTarget)) unmark();
  });
  bar.addEventListener("drop", (e) => {
    const what = carried(e);
    unmark();
    if (!what) return;
    e.preventDefault();
    const { to } = place(e.clientX);
    if (what === "move") {
      if (held.gen === gen) send(`bm-bar-move:${gen}:${held.from}:${to}`);
    } else if (what === "page") {
      send(`bm-bar-page:${gen}:${to}`);
    } else {
      const url = address(e.dataTransfer.getData("text/uri-list"));
      if (url) send(`bm-bar-link:${gen}:${to}:${url}\n${linkText(e.dataTransfer.getData("text/html"))}`);
    }
    held = null;
  });
  // Nothing else on the strip takes a drop but its text field: a link or a file
  // let go there must not navigate it.
  for (const type of ["dragover", "drop"]) {
    document.addEventListener(type, (e) => {
      if (e.defaultPrevented || e.target.closest?.("input, textarea")) return;
      e.preventDefault();
      if (type === "dragover" && e.dataTransfer) e.dataTransfer.dropEffect = "none";
    });
  }
  pageIcon.addEventListener("dragstart", (e) => pick(e, { kind: "page" }, "copy"));
  pageIcon.addEventListener("dragend", drop);

  // ------------------------------------------------------------ from Rust

  function message(what) {
    const name = str(what.name);
    const folder = str(what.folder);
    switch (what.k) {
      case "moved": return xbT("bookmarks.bar.moved", { name, n: what.n, total: what.total });
      case "moved-into": return xbT("bookmarks.bar.moved-into", { name, folder });
      case "added": return xbT("bookmarks.bar.added", { name });
      case "added-into": return xbT("bookmarks.bar.added-into", { name, folder });
      default: return "";
    }
  }

  /** Reads out what a move or a drop did; `at`: the item that gets the keyboard. */
  function said(what, at) {
    const item = Number.isInteger(at) ? box.children[at] : null;
    if (item) {
      // Past the bar's edge it is behind the overflow button.
      const to = item.hidden ? more : item;
      rove(to);
      to.focus();
    }
    // Cleared first: the same words again are read again.
    status.textContent = "";
    setTimeout(() => { status.textContent = message(what || {}); });
  }

  /** The items of the top level; `more`: there are others than these. */
  function show(serial, data) {
    const items = Array.isArray(data && data.items) ? data.items : [];
    // The bar's Tab stop, and whether the keyboard is on the bar: the strip
    // keeps its active element while a page has the keyboard, and a redraw
    // then must not ask for it back.
    const stop = [...box.children].findIndex((b) => b.tabIndex === 0);
    const keyboard = box.contains(document.activeElement) && document.hasFocus();
    gen = serial;
    beyond = !!(data && data.more);
    unmark();
    box.replaceChildren(...items.map((it, i) => item(it || {}, i)));
    // A dragged button that was replaced hears no `dragend`.
    if (held?.kind === "move") held = null;
    box.hidden = items.length === 0;
    empty.hidden = items.length > 0;
    fit();
    // A redraw keeps the Tab stop, and the keyboard, at their place.
    if (stop >= 0) {
      const shown = buttons();
      const to = shown[Math.min(stop, shown.length - 1)];
      if (!to) return;
      rove(to);
      if (keyboard) to.focus();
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

  window.xbBar = Object.freeze({ show, icons, expanded, focus, said });
})();
