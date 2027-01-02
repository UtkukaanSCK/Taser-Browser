"use strict";
// Taser UI strip. Holds no state of its own: Rust pushes the full state
// with xb.render(), and every user action is sent back as a short IPC command.
// Page titles and URLs are untrusted, so they only ever go through
// textContent / value / title, never innerHTML.
//
// Scripts (deferred, in this order): core.js (address bar, toolbar, window
// chrome, xb API), strip.js (the tab list). Classic scripts share their
// top-level lexical scope, which is how they share `ui`.
const ui = {
  $: (id) => document.getElementById(id),
  send: (msg) => window.ipc.postMessage(msg),
  /** The last state pushed by Rust: { active, tabs: [...], groups: [...],
      space: name } (`groups` and `space` only while there are some). */
  state: { active: null, tabs: [] },
  /** True while the tabs are a column down the left (xb.side). */
  side: false,
  /** The list went to the other axis; set by strip.js. */
  turned: () => {},
  /** The containers, as { id: [name, colour] }, pushed with the state. */
  containers: {},
  /** [name, colour] of the container tab `t` is in, or undefined. */
  containerOf: (t) => (t && t.container !== undefined ? ui.containers[t.container] : undefined),
  /** Draws ui.state.tabs; set by strip.js. */
  renderTabs: () => {},
  /** Puts the keyboard on tab `id`; set by strip.js. */
  focusTab: () => {},
  /** Puts the keyboard on tab group `id`'s chip; set by strip.js. */
  focusGroup: () => {},
  /** The keys in use, as { action id: "Ctrl+T" }, pushed by Rust (xb.keys). */
  keys: {},
  /** `label` as `el`'s tooltip, with the keys of its data-shortcut behind it. */
  setTip(el, label) {
    el.dataset.tip = label;
    const keys = ui.keys[el.dataset.shortcut];
    const title = keys && label ? xbT("common.tip-keys", { label, keys }) : label;
    if (el.title !== title) el.title = title;
  },
};

(() => {
  const { $, send } = ui;

  const newTab = $("new-tab");
  const addr = $("address");
  const addrBox = $("address-box");
  const back = $("back");
  const fwd = $("forward");
  const reload = $("reload");
  const maxBtn = $("max");
  const resizer = $("resizer");
  const loadbar = $("loadbar");
  const zoomBtn = $("zoom");
  const zoomLevel = $("zoom-level");
  const downloadsBtn = $("downloads-btn");
  const customizeBtn = $("customize-btn");
  const menuBtn = $("menu-btn");
  const containerChip = $("container-chip");
  const containerName = $("container-name");
  const spacesBtn = $("spaces-btn");
  const spacesName = $("spaces-name");
  const blockedStatus = $("blocked-status");
  const notice = $("fs-notice");
  const noticeSite = $("fs-notice-site");
  const noticeText = $("fs-notice-text");
  const strip = $("strip");
  const sideTitle = $("side-title");
  const sideToggle = $("side-toggle");
  const grip = $("side-grip");
  const root = document.documentElement;
  const wallImg = $("wall-img");
  // The picture shows once it can be drawn, and not at all if it cannot.
  wallImg.addEventListener("load", () => root.setAttribute("data-wall", ""));
  wallImg.addEventListener("error", () => root.removeAttribute("data-wall"));
  /** The buttons Settings > Appearance can move, by their names there. */
  const movable = new Map([
    ["home", $("home")],
    ["extensions", $("ext-btn")],
    ["downloads", downloadsBtn],
  ]);

  /** The user is working in the address bar (focused it, or typed into it). */
  let editing = false;
  let blockedTimer = 0;
  // What the last blur took out of the address bar and the tab it was typed
  // for, for `resume`; then a draft it could not put back yet, which the
  // field's next focus does.
  let lost = null;
  let owed = null;

  const activeTab = () => ui.state.tabs.find((t) => t.id === ui.state.active);
  const urlOf = (state, id) => state.tabs.find((t) => t.id === id)?.url;

  // The menu's tooltip has its keys inside the sentence about an update.
  function menuTip() {
    const label = xbT("strip.menu");
    const menu = ui.keys.menu ? xbT("common.tip-keys", { label, keys: ui.keys.menu }) : label;
    menuBtn.title = menuBtn.hasAttribute("data-update") ? xbT("strip.menu.tip-update", { menu }) : menu;
  }
  let keysText = "";

  // The page's URL never replaces what the user is editing; only leaving the
  // field (blur, Escape) or switching tabs does.
  function syncAddress(force) {
    // Both checks: Escape clears `editing` while the field keeps focus, and a
    // stale `editing` must never freeze a field that has lost focus.
    if (!force && editing && document.activeElement === addr) return;
    const t = activeTab();
    const url = t ? t.url : "";
    if (addr.value !== url) addr.value = url;
  }

  // The address bar names the shown tab's container, beside its colour, and
  // describes what the tab is without (the chip's tooltip is out of reach of a
  // keyboard).
  function showContainer(c) {
    containerChip.hidden = !c;
    addr.setAttribute("aria-label", c ? xbT("strip.address-in", { name: c[0] }) : xbT("strip.address"));
    if (c) addr.setAttribute("aria-description", xbT("containers.no-extensions"));
    else addr.removeAttribute("aria-description");
    if (!c) return;
    const [name, color] = c;
    containerChip.dataset.color = color;
    containerName.textContent = name;
    containerChip.title = xbT("strip.container.tip", { name });
  }

  /** The shown workspace's name on its button; none without workspaces. */
  function showSpace(name) {
    spacesBtn.hidden = typeof name !== "string";
    if (spacesBtn.hidden || spacesName.textContent === name) return;
    spacesName.textContent = name;
    spacesBtn.title = xbT("strip.workspace", { name });
    spacesBtn.setAttribute("aria-label", spacesBtn.title);
  }

  function render(next, maximized, defaultZoom, containers) {
    const switched = next.active !== ui.state.active;
    // What is still owed to the field was typed over an address that has gone.
    if (owed && urlOf(ui.state, owed.tab) !== urlOf(next, owed.tab)) owed = null;
    ui.state = next;
    ui.containers = containers || {};
    ui.renderTabs();
    const t = activeTab();
    // Shown in the tabs' row while they are in the column.
    sideTitle.textContent = t ? t.title || t.url || xbT("strip.new-tab") : "";
    showContainer(ui.containerOf(t));
    showSpace(next.space);
    back.disabled = !(t && t.back);
    fwd.disabled = !(t && t.fwd);
    const loading = !!(t && t.loading);
    reload.toggleAttribute("data-loading", loading);
    // While a page loads the button stops it, which is not the reload keys.
    if (loading) reload.removeAttribute("data-shortcut");
    else reload.dataset.shortcut = "reload";
    ui.setTip(reload, loading ? xbT("strip.stop") : xbT("strip.reload"));
    reload.setAttribute("aria-label", loading ? xbT("strip.stop") : xbT("strip.reload"));
    loadbar.toggleAttribute("data-on", loading);
    maxBtn.toggleAttribute("data-max", maximized);
    const maxText = maximized ? xbT("strip.restore") : xbT("strip.maximize");
    maxBtn.title = maxText;
    maxBtn.setAttribute("aria-label", maxText);
    resizer.hidden = maximized;
    const zoom = t && Number.isInteger(t.zoom) ? t.zoom : 100;
    // Nothing to reset at the default zoom, nor on Taser's own pages.
    const usual = !t || t.kind === "settings" || zoom === (Number.isInteger(defaultZoom) ? defaultZoom : 100);
    zoomBtn.hidden = usual;
    if (!usual) {
      zoomLevel.textContent = xbT("common.percent", { n: zoom });
      ui.setTip(zoomBtn, xbT("strip.zoom.tip", { zoom }));
      zoomBtn.setAttribute("aria-label", xbT("strip.zoom", { zoom }));
    }
    syncAddress(switched);
  }

  // Address bar.
  const SEARCH_MARK = "? ";
  /** Opens what the box holds: Enter, and the edit menu's "Paste and go";
      with `newTab` (Alt+Enter), in a new tab. */
  function go(newTab) {
    const text = addr.value.trim();
    if (!text) return;
    // The text stays while the field has focus: if Rust refuses it (xb.blocked())
    // the user can fix it. A started navigation moves focus to the page, and
    // the resulting blur shows the page's URL.
    send((newTab ? "navigate-tab:" : "navigate:") + text);
  }
  addr.addEventListener("focus", () => {
    editing = true;
    // What Ctrl+K left stays, with the caret after it.
    if (addr.value === SEARCH_MARK) addr.setSelectionRange(SEARCH_MARK.length, SEARCH_MARK.length);
    else addr.select();
    restore(owed);
    owed = null;
  });
  /** Puts a draft back, if its tab is still the one shown. */
  function restore(draft) {
    if (!draft || draft.tab !== ui.state.active) return;
    addr.value = draft.value;
    addr.setSelectionRange(draft.start, draft.end, draft.direction);
    editing = true;
  }
  // Whether the box was edited since its menu opened: "Paste and go" opens
  // nothing when its paste brought nothing.
  let editedByMenu = false;
  addr.addEventListener("contextmenu", () => {
    editedByMenu = false;
  });
  addr.addEventListener("input", () => {
    editing = true;
    editedByMenu = true;
  });
  addr.addEventListener("blur", () => {
    const { value, selectionStart: start, selectionEnd: end, selectionDirection: direction } = addr;
    lost = editing ? { tab: ui.state.active, value, start, end, direction } : null;
    editing = false;
    editedByMenu = false;
    syncAddress(true);
  });
  /** The whole text is selected (or there is none): what a paste replaces. */
  const allSelected = () => addr.selectionStart === 0 && addr.selectionEnd === addr.value.length;
  // A paste over the whole address that brings no text (a picture or nothing
  // on the clipboard) does not happen: it would only empty the bar.
  addr.addEventListener("paste", (e) => {
    if (allSelected() && !e.clipboardData.getData("text/plain").trim()) e.preventDefault();
  });
  addr.addEventListener("keydown", (e) => {
    if (e.isComposing) return;
    if (e.key === "Enter") {
      e.preventDefault();
      // AltGr is Ctrl+Alt: not a new tab.
      go(e.altKey && !e.ctrlKey);
    } else if (e.key === "Escape") {
      e.preventDefault();
      editing = false;
      syncAddress(true);
      send("focus-content");
    }
  });
  // Find and print are the page's own keys (WebView2 answers them in a
  // page); typed in the strip they would act on the strip, so ask for them.
  document.addEventListener("keydown", (e) => {
    if (e.isComposing || !e.ctrlKey || e.altKey || e.shiftKey) return;
    const k = e.key.toLowerCase();
    if (k === "f" || k === "p") {
      e.preventDefault();
      send(k === "f" ? "menu-pick:find" : "menu-pick:print");
    }
  });

  /** Puts the named buttons, in this order, just before `next`. */
  function placeBefore(names, next) {
    for (let i = names.length - 1; i >= 0; i--) {
      const el = movable.get(names[i]);
      if (!el) continue;
      if (el.nextElementSibling !== next) next.before(el);
      next = el;
    }
  }

  // Toolbar.
  back.addEventListener("click", () => send("back"));
  fwd.addEventListener("click", () => send("forward"));
  reload.addEventListener("click", () => send(reload.hasAttribute("data-loading") ? "stop" : "reload"));
  newTab.addEventListener("click", () => send("new"));
  // Right click, Shift+F10 or the Menu key: a new tab in a container. The
  // list opens under the button along the top, beside it in the column.
  newTab.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    const box = newTab.getBoundingClientRect();
    const px = (n) => Math.max(0, Math.round(n));
    send("menu-containers:" + (ui.side ? `${px(box.right)}:${px(box.top)}` : px(box.left)));
  });
  // The same on Back and Forward: the tab's pages on that side (nav_list.rs).
  for (const [button, command] of [[back, "menu-back:"], [fwd, "menu-forward:"]]) {
    button.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      send(command + Math.max(0, Math.round(button.getBoundingClientRect().left)));
    });
  }
  spacesBtn.addEventListener("click", () => {
    send("space-menu:" + Math.max(0, Math.round(spacesBtn.getBoundingClientRect().left)));
  });
  $("home").addEventListener("click", () => send("home"));
  menuBtn.addEventListener("click", () => send("menu-toggle"));
  customizeBtn.addEventListener("click", () => send("cz-toggle"));
  downloadsBtn.addEventListener("click", () => send("menu-pick:downloads"));
  zoomBtn.addEventListener("click", () => {
    if (ui.state.active != null) send("zoom-reset:" + ui.state.active);
  });

  // Window chrome. Empty tab bar and toolbar space drags the window;
  // double-click maximizes. The tab column does neither.
  const tabArea = [$("tabs"), $("tablist")];
  for (const el of [...tabArea, sideTitle, $("tabbar"), $("toolbar"), strip]) {
    el.addEventListener("mousedown", (e) => {
      if (e.button !== 0 || e.target !== el || (ui.side && tabArea.includes(el))) return;
      e.preventDefault();
      send(e.detail === 2 ? "max" : "drag");
    });
  }
  for (const el of resizer.children) {
    el.addEventListener("mousedown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      send("resize:" + el.dataset.resize);
    });
  }
  $("min").addEventListener("click", () => send("min"));
  maxBtn.addEventListener("click", () => send("max"));
  $("close").addEventListener("click", () => send("quit"));

  // The tab column: its button folds it, and its grip sets the width, by
  // dragging or with the arrows. Rust clamps and keeps it, and answers with
  // xb.side; the grip's aria-value* are the last answer.
  sideToggle.addEventListener("click", () => send("side-collapse"));
  const gripValue = (name) => Number(grip.getAttribute("aria-value" + name));
  const inRange = (width) => Math.round(Math.min(gripValue("max"), Math.max(gripValue("min"), width)));
  /** The drag under way: { pointer, from, at, to, sent, frame }, or null. */
  let sizing = null;
  // At most one width a frame.
  function sendSizing() {
    sizing.frame = 0;
    if (sizing.to === sizing.sent) return;
    sizing.sent = sizing.to;
    send("side-width:" + sizing.to);
  }
  grip.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    if (sizing) cancelAnimationFrame(sizing.frame);
    const from = gripValue("now");
    sizing = { pointer: e.pointerId, from, at: e.clientX, to: from, sent: from, frame: 0 };
    grip.setPointerCapture(e.pointerId);
  });
  grip.addEventListener("pointermove", (e) => {
    if (!sizing || e.pointerId !== sizing.pointer) return;
    sizing.to = inRange(sizing.from + e.clientX - sizing.at);
    if (!sizing.frame) sizing.frame = requestAnimationFrame(sendSizing);
  });
  function endSizing(e) {
    if (!sizing || e.pointerId !== sizing.pointer) return;
    cancelAnimationFrame(sizing.frame);
    sendSizing();
    sizing = null;
  }
  for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) grip.addEventListener(type, endSizing);
  grip.addEventListener("keydown", (e) => {
    const step = e.key === "ArrowLeft" ? -10 : e.key === "ArrowRight" ? 10 : 0;
    if (!step || e.ctrlKey || e.altKey || e.metaKey) return;
    e.preventDefault();
    const want = inRange(gripValue("now") + step);
    if (want !== gripValue("now")) send("side-width:" + want);
  });

  // Split view: the divider between the panes, moved by dragging, with the
  // arrows, or back to half and half with two clicks. Rust bounds it, lays
  // the pages out and answers with xb.split.
  const splitEl = $("split");
  const divider = $("divider");
  const panes = [$("pane-a"), $("pane-b")];
  /** What xb.split drew last, or null. */
  let drawn = null;
  const inSplit = (permille) => Math.round(Math.min(drawn.max, Math.max(drawn.min, permille)));
  const sendRatio = (permille) => send("split-ratio:" + permille);
  /** The drag under way: { pointer, grab, to, sent, frame }, or null. */
  let parting = null;
  // At most one place a frame.
  function sendParting() {
    parting.frame = 0;
    if (parting.to === parting.sent) return;
    parting.sent = parting.to;
    sendRatio(parting.to);
  }
  divider.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || !drawn) return;
    e.preventDefault();
    if (parting) cancelAnimationFrame(parting.frame);
    // Where in the divider it was taken hold of, from its middle.
    const grab = e.clientX - (drawn.x + drawn.left + drawn.gap / 2);
    parting = { pointer: e.pointerId, grab, to: drawn.now, sent: drawn.now, frame: 0 };
    divider.setPointerCapture(e.pointerId);
  });
  divider.addEventListener("pointermove", (e) => {
    if (!parting || !drawn || e.pointerId !== parting.pointer) return;
    const left = e.clientX - parting.grab - drawn.x - drawn.gap / 2;
    parting.to = inSplit((left * 1000) / Math.max(1, drawn.left + drawn.right));
    if (!parting.frame) parting.frame = requestAnimationFrame(sendParting);
  });
  function endParting(e) {
    if (!parting || e.pointerId !== parting.pointer) return;
    cancelAnimationFrame(parting.frame);
    sendParting();
    parting = null;
  }
  for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) divider.addEventListener(type, endParting);
  divider.addEventListener("dblclick", () => sendRatio(500));
  divider.addEventListener("keydown", (e) => {
    if (!drawn || e.ctrlKey || e.altKey || e.metaKey) return;
    const step = e.shiftKey ? 100 : 20;
    let to = null;
    if (e.key === "ArrowLeft") to = drawn.now - step;
    else if (e.key === "ArrowRight") to = drawn.now + step;
    else if (e.key === "Home") to = drawn.min;
    else if (e.key === "End") to = drawn.max;
    if (to === null) return;
    e.preventDefault();
    to = inSplit(to);
    if (to !== drawn.now) sendRatio(to);
  });

  // Middle-click autoscroll and text-selection drags have no place in the strip.
  document.addEventListener("mousedown", (e) => {
    if (e.button === 1) e.preventDefault();
  });

  window.xb = Object.freeze({
    render,
    /** The keys in use: every tooltip that names keys is written again. */
    keys(next) {
      const text = JSON.stringify(next);
      if (text === keysText) return;
      keysText = text;
      ui.keys = next;
      // The tab template too, so that a new tab's close button is right.
      for (const root of [document, $("tab-tpl").content]) {
        for (const el of root.querySelectorAll("[data-shortcut]")) ui.setTip(el, el.dataset.tip ?? el.title);
      }
      menuTip();
    },
    /** The tab column: its `width` in CSS px, 0 for none (the tabs along the
     *  top), whether it is folded to the icons, and the `widest` this window
     *  has room for. Sent before the state drawn with it, which measures the
     *  tabs. */
    side(width, collapsed, widest) {
      const on = Number.isFinite(width) && width > 0;
      const folded = on && collapsed === true;
      const turned = on !== ui.side;
      ui.side = on;
      strip.toggleAttribute("data-side", on);
      strip.toggleAttribute("data-collapsed", folded);
      if (on) root.style.setProperty("--side", width + "px");
      const label = folded ? xbT("strip.side-expand") : xbT("strip.side-collapse");
      sideToggle.hidden = !on;
      sideToggle.title = label;
      sideToggle.setAttribute("aria-label", label);
      grip.hidden = !on || folded;
      if (on && !folded) {
        grip.setAttribute("aria-valuenow", width);
        grip.setAttribute("aria-valuemax", widest);
      }
      const list = $("tablist");
      if (on) list.setAttribute("aria-orientation", "vertical");
      else list.removeAttribute("aria-orientation");
      if (turned) ui.turned();
    },
    /** Split view: `null` for none, else the panes' frames and the divider
     *  between them in CSS px (`x`, `y`, `height`, the widths `left`, `gap`,
     *  `right`), which pane is `active` (0 or 1), and the divider's place
     *  `now` with its `min` and `max`, in thousandths. */
    split(next) {
      const sizes = ["x", "y", "height", "left", "gap", "right"];
      const on = !!next && [...sizes, "now", "min", "max"].every((key) => Number.isFinite(next[key]));
      drawn = on ? next : null;
      splitEl.hidden = !on;
      root.toggleAttribute("data-split", on);
      if (!on) return;
      for (const key of sizes) root.style.setProperty("--split-" + key, next[key] + "px");
      panes.forEach((pane, i) => pane.toggleAttribute("data-active", next.active === i));
      // Told in per cent, the left pane's share.
      for (const key of ["min", "max", "now"]) {
        divider.setAttribute("aria-value" + key, Math.round(next[key] / 10));
      }
    },
    /** The heights of the rows along the top (TopRows), which the page and
     *  the popups are placed from, and whether they are the compact ones. */
    rows(tabs, toolbar, bar, compact) {
      if (!Number.isFinite(tabs) || !Number.isFinite(toolbar) || !Number.isFinite(bar)) return;
      root.style.setProperty("--tabs-h", tabs + "px");
      root.style.setProperty("--toolbar-h", toolbar + "px");
      root.style.setProperty("--bar-h", bar + "px");
      root.toggleAttribute("data-compact", compact === true);
      // The bookmarks bar (bar.js fills it).
      root.toggleAttribute("data-bmbar", bar > 0);
      $("bmbar").hidden = !(bar > 0);
    },
    /** The picture behind the tabs and toolbar (Settings > Appearance): `src`
     *  is its address on xb.ui, null for none, and `height` the window's,
     *  which it is laid over so that the new tab page's continues it. */
    wall(src, height) {
      if (typeof src !== "string" || !src.startsWith("/wall/") || !Number.isFinite(height)) {
        root.removeAttribute("data-wall");
        wallImg.removeAttribute("src");
        return;
      }
      root.style.setProperty("--wall-h", height + "px");
      if (wallImg.getAttribute("src") !== src) wallImg.src = src;
    },
    /** The toolbar as chosen in Settings: `order` names the buttons that move
     *  and the address field ("address"), `home` whether Home is there. The
     *  buttons themselves move, so Tab and a screen reader follow what is
     *  seen; the field stays where it is, with its caret and selection. */
    toolbar(order, home) {
      if (!Array.isArray(order)) return;
      const at = order.indexOf("address");
      if (at < 0) return;
      $("home").hidden = home !== true;
      placeBefore(order.slice(0, at), addrBox);
      placeBefore(order.slice(at + 1), menuBtn);
      // The field may have moved without changing size (bookmarks.js).
      window.dispatchEvent(new Event("xb-toolbar"));
    },
    /** A tab's context menu closed: the keyboard goes back to that tab. */
    focusTab(id) {
      ui.focusTab(id);
    },
    /** A tab group's menu closed with Esc: the keyboard goes back to its chip. */
    focusGroup(id) {
      ui.focusGroup(id);
    },
    /** An overlay page opened from one of the strip's buttons closed with Esc: the
     *  keyboard goes back to that button. `which` is one of nine names Rust
     *  sends; anything else does nothing. */
    focusButton(which) {
      if (which === "bar") return xbBar.focus();
      const id = { menu: "menu-btn", extensions: "ext-btn", site: "site-info", "new-tab": "new-tab", back: "back", forward: "forward", customize: "customize-btn", workspaces: "spaces-btn" }[which];
      const el = id ? document.getElementById(id) : null;
      if (el && !el.hidden) el.focus();
    },
    /** The keyboard was taken by a page nobody pressed and is back here: what
     *  was being typed, and the caret, come back with it. */
    resume() {
      const draft = lost;
      lost = null;
      if (!draft || document.activeElement !== addr) return;
      // Without the keyboard yet, the field's focus handler, which selects
      // all, is still to run: it puts the draft back after that.
      if (document.hasFocus()) restore(draft);
      else owed = draft;
    },
    /** The strip takes the keyboard because it could not be given back:
     *  nothing that reads text or Enter keeps the focus, or what is being
     *  typed goes there. */
    park() {
      document.activeElement?.blur();
      lost = owed = null;
    },
    focusAddress() {
      editing = true;
      owed = null;
      addr.focus();
      addr.select();
    },
    /** Ctrl+K and Ctrl+E: only the "?" that makes what follows a search. */
    focusSearch() {
      editing = true;
      owed = null;
      addr.value = SEARCH_MARK;
      addr.focus();
      addr.setSelectionRange(SEARCH_MARK.length, SEARCH_MARK.length);
    },
    /** "Paste and go" (`native/edit_menu.rs`), after its paste.
     *  Nothing pasted (`editedByMenu`): nothing to open. */
    go() {
      if (document.activeElement === addr && editedByMenu) go();
    },
    blocked() {
      addrBox.setAttribute("data-blocked", "");
      clearTimeout(blockedTimer);
      // The red border is for the eyes; the status line says it to a screen reader.
      // (Written only when it differs, so a second refusal is not read twice.)
      const say = xbT("strip.blocked");
      if (blockedStatus.textContent !== say) blockedStatus.textContent = say;
      blockedTimer = setTimeout(() => {
        addrBox.removeAttribute("data-blocked");
        if (blockedStatus.textContent) blockedStatus.textContent = "";
      }, 900);
    },
    /** The downloads button: shown once there was a download; `busy`: one is running. */
    downloads(show, busy) {
      // Turned off in Settings, it goes when the last download ends: the
      // keyboard does not go with it.
      const held = show !== true && document.activeElement === downloadsBtn;
      downloadsBtn.hidden = show !== true;
      if (held) menuBtn.focus();
      downloadsBtn.toggleAttribute("data-busy", busy === true);
      ui.setTip(downloadsBtn, busy === true ? xbT("strip.downloads.tip-busy") : xbT("strip.downloads"));
      downloadsBtn.setAttribute("aria-label", busy === true ? xbT("strip.downloads-busy") : xbT("strip.downloads"));
    },
    /** The "Customize" button: there beside a new tab page only; `open`: its
     *  panel is up. */
    customize(shown, open) {
      // The keyboard does not go away with it.
      const held = shown !== true && document.activeElement === customizeBtn;
      customizeBtn.hidden = shown !== true;
      if (held) menuBtn.focus();
      customizeBtn.setAttribute("aria-expanded", String(open === true));
    },
    /** A private window's mark at the start of the tab bar (a normal window never sets it). */
    private(on) {
      $("private-badge").hidden = on !== true;
    },
    /** The menu button's dot: `on` while a newer version of Taser is out. */
    update(on) {
      const dot = on === true;
      menuBtn.toggleAttribute("data-update", dot);
      menuTip();
      menuBtn.setAttribute("aria-label", dot ? xbT("strip.menu-update") : xbT("strip.menu"));
    },
    /** Fullscreen notice: `site` (or null) and `text`; `notice(null)` hides it.
        With `bar` it is a message line under the strip, which stays usable. */
    notice(site, text, bar) {
      const on = typeof text === "string";
      noticeSite.textContent = on && typeof site === "string" ? site : "";
      noticeText.textContent = on ? text : "";
      notice.hidden = !on;
      notice.toggleAttribute("data-bar", on && bar === true);
      strip.inert = on && bar !== true;
      // With the column a message line lies where the title is (input.css).
      if (on && bar === true && ui.side) {
        const box = sideTitle.getBoundingClientRect();
        root.style.setProperty("--title-left", box.left + "px");
        root.style.setProperty("--title-right", window.innerWidth - box.right + "px");
      }
    },
  });

  // After every deferred script has run, so strip.js is in place before the
  // first state arrives.
  document.addEventListener("DOMContentLoaded", () => send("ready"));
})();
