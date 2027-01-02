"use strict";
// The main menu, a tab's context menu, a tab group's menu and the Back and
// Forward lists in the overlay webview. Rust decides when one is shown and where (xbm.show, xbm.tab,
// xbg.show); this page draws it, moves the highlight with the keys and reports
// the choice. Esc is the overlay's own (overlay.js: "ov-esc").
(() => {
  const send = (msg) => window.ipc.postMessage(msg);
  const menu = document.getElementById("menu");
  const zoom = document.getElementById("m-zoom");
  const pin = document.getElementById("m-pin");
  const updateItem = document.getElementById("m-update");
  const extensionsItem = document.getElementById("m-extensions");
  const homeItem = document.getElementById("m-home");
  const popupsItem = document.getElementById("m-ext-popups");
  const readerItem = document.getElementById("m-reader");
  const containersItem = document.getElementById("m-containers");
  // The keyboard stops, in order: the update row is one only while it shows,
  // and a greyed row is none.
  const stops = () => [...menu.querySelectorAll("[data-stop]")].filter((b) => !b.hidden && !b.disabled);
  const navMenu = document.getElementById("nav-menu");
  const tabMenu = document.getElementById("tab-menu");
  const tabPin = document.getElementById("t-pin");
  const tabClose = document.getElementById("t-close");
  const tabMute = document.getElementById("t-mute");
  const tabWindow = document.getElementById("t-window");
  const tabWindowAdd = document.getElementById("t-window-add");
  const tabSpaceNew = document.getElementById("t-space-new");
  const tabSpaceAdd = document.getElementById("t-space-add");
  const tabReload = document.getElementById("t-reload");
  const tabDuplicate = document.getElementById("t-duplicate");
  const tabRead = document.getElementById("t-read");
  const tabSplit = document.getElementById("t-split");
  const tabSeparate = document.getElementById("t-separate");
  const tabSwap = document.getElementById("t-swap");
  const tabCloseOthers = document.getElementById("t-close-others");
  const tabCloseRight = document.getElementById("t-close-right");
  const tabGroupNew = document.getElementById("t-group-new");
  const tabGroupAdd = document.getElementById("t-group-add");
  const tabGroupRemove = document.getElementById("t-group-remove");
  const groupMenu = document.getElementById("group-menu");
  const groupName = document.getElementById("g-name");
  const groupColors = document.getElementById("g-colors");
  const swatches = [...groupColors.querySelectorAll("button")];
  const isId = (v) => Number.isSafeInteger(v) && v >= 0;
  const containerMenu = document.getElementById("container-menu");
  const containerList = document.getElementById("c-list");
  const containerEmpty = document.getElementById("c-empty");
  const containerManage = document.getElementById("c-manage");

  const visible = () => !menu.hidden;

  const pinText = (pinned) => (pinned ? xbT("menu.unpin") : xbT("menu.pin"));

  // `pinned`: whether the active tab is pinned (the pin item's wording).
  // `update`: the newer version Rust knows of, or "" for none (no first row).
  // `inPrivate`: a private window's menu has no Extensions row and no
  // container row (it has neither).
  // `reader`: "on" while the tab has a reader view (the row leaves it), "off"
  // where one can be opened, else the row is greyed.
  /** `home` and `popups`: the rows that stand in for toolbar buttons turned
   *  off in Settings. */
  function show(percent, pinned, update, inPrivate, reader, home, popups) {
    menu.hidden = false;
    homeItem.hidden = home !== true;
    popupsItem.hidden = popups !== true;
    extensionsItem.hidden = inPrivate === true;
    containersItem.hidden = inPrivate === true;
    readerItem.disabled = reader !== "on" && reader !== "off";
    // (The row's first child is its text; the shortcut stays after it.)
    readerItem.firstChild.textContent = reader === "on" ? xbT("reader.back") : xbT("menu.reader");
    setZoom(percent);
    pin.textContent = pinText(pinned === true);
    const version = typeof update === "string" ? update : "";
    updateItem.hidden = version === "";
    updateItem.textContent = version ? xbT("menu.update", { version }) : "";
    // The first regular row, so Alt+F then Enter still opens a new tab; the
    // update row is one press of the up arrow (or Home) away.
    stops().find((b) => b !== updateItem).focus();
  }

  function setZoom(percent) {
    const p = Number.isSafeInteger(percent) && percent > 0 ? percent : 100;
    zoom.textContent = xbT("common.percent", { n: p });
    zoom.setAttribute("aria-label", xbT("menu.zoom-reset", { percent: p }));
  }

  function hide() {
    menu.hidden = true;
  }

  // The rows' keys and the zoom buttons' tooltips, as the user has them
  // (`inUse` is { action id: "Ctrl+T" }, keymap.rs). Rust sends it before
  // every menu it shows.
  function keys(inUse) {
    for (const el of document.querySelectorAll("[data-shortcut]")) {
      const now = inUse[el.dataset.shortcut] || "";
      if (el.tagName === "KBD") {
        el.textContent = now;
        el.hidden = !now;
      } else {
        el.dataset.tip ??= el.title;
        el.title = now ? xbT("common.tip-keys", { label: el.dataset.tip, keys: now }) : el.dataset.tip;
      }
    }
  }

  function move(delta) {
    const list = stops();
    const at = list.indexOf(document.activeElement);
    const next = at < 0 ? (delta > 0 ? 0 : list.length - 1) : (at + delta + list.length) % list.length;
    list[next].focus();
  }

  for (const b of menu.querySelectorAll("button[data-item]")) {
    b.addEventListener("click", () => send("menu-pick:" + b.dataset.item));
  }

  document.addEventListener("keydown", (e) => {
    if (!visible() || e.isComposing) return;
    const plain = !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
    let handled = true;
    if (plain && e.key === "ArrowDown") move(1);
    else if (plain && e.key === "ArrowUp") move(-1);
    else if (plain && e.key === "Home") stops()[0].focus();
    else if (plain && e.key === "End") stops().at(-1).focus();
    else if (e.key === "Tab" && !e.ctrlKey && !e.altKey) move(e.shiftKey ? -1 : 1);
    else if (plain && document.activeElement === zoom && e.key === "ArrowLeft") send("menu-pick:zoom-out");
    else if (plain && document.activeElement === zoom && e.key === "ArrowRight") send("menu-pick:zoom-in");
    // Ctrl+F and Ctrl+P: WebView2 would answer them in this page.
    else if (e.ctrlKey && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "f") send("menu-pick:find");
    else if (e.ctrlKey && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "p") send("menu-pick:print");
    else handled = false;
    if (handled) e.preventDefault();
  });

  // The tab menu: `view` is { id, pinned, muted, mutable, reloadable,
  // duplicable, movable, windows: [{ id, name }], others, right, groups, spaces } from
  // Rust (strip.rs). Its items name the tab Rust drew it for; Rust checks the
  // ids again. `groups` is { new, leave, add: [{ id, name, color }] }, `spaces`
  // { new, to: [{ id, name }] }.
  let tabId = null;

  /** A row for one of what there is now (a group, a window, a workspace): a click
      sends `command:<tab>:<id>`. */
  function rowItem(label, command, id) {
    const b = document.createElement("button");
    b.type = "button";
    b.setAttribute("role", "menuitem");
    b.className = "mi";
    const text = document.createElement("span");
    text.className = "min-w-0 truncate";
    // Names are the user's and the pages': text only. Never empty: Rust names
    // an unnamed group by its colour and a window without a title "New tab".
    text.textContent = label;
    b.title = label;
    b.append(text);
    b.addEventListener("click", () => {
      if (tabId !== null) send(`${command}:${tabId}:${id}`);
    });
    return b;
  }

  const rows = (list, label, command) =>
    (Array.isArray(list) ? list : [])
      .filter((r) => r && isId(r.id))
      .map((r) => rowItem(label(r.name), command, r.id));
  // Each names its key in the call itself: i18n.rs checks the places there.
  const addTo = (name) => xbT("menu.tab-add-to", { name });
  const moveTo = (name) => xbT("menu.tab-move-to", { name });
  const sendTo = (name) => xbT("menu.tab-to-workspace", { name });

  function tab(view) {
    if (!view || !Number.isSafeInteger(view.id) || view.id < 0) return;
    tabId = view.id;
    tabPin.textContent = pinText(view.pinned === true);
    tabMute.textContent = view.muted === true ? xbT("strip.tab-unmute") : xbT("strip.tab-mute");
    tabMute.hidden = view.mutable !== true;
    tabWindow.hidden = view.movable !== true;
    tabClose.hidden = view.pinned === true;
    tabReload.hidden = view.reloadable !== true;
    tabDuplicate.hidden = view.duplicable !== true;
    tabRead.hidden = view.readable !== true;
    tabSplit.hidden = view.join !== true;
    tabSeparate.hidden = tabSwap.hidden = view.split !== true;
    tabCloseOthers.hidden = view.others !== true;
    tabCloseRight.hidden = view.right !== true;
    const groups = view.groups || {};
    tabGroupNew.hidden = groups.new !== true;
    tabGroupRemove.hidden = groups.leave !== true;
    tabGroupAdd.replaceChildren(...rows(groups.add, addTo, "group-add"));
    tabWindowAdd.replaceChildren(...rows(view.windows, moveTo, "tab-to-window"));
    const spaces = view.spaces || {};
    tabSpaceNew.hidden = spaces.new !== true;
    tabSpaceAdd.replaceChildren(...rows(spaces.to, sendTo, "space-move"));
    tabMenu.hidden = false;
    tabPin.focus();
  }

  // In the order they are shown, the group and window rows among them.
  const tabItems = () => [...tabMenu.querySelectorAll("button")].filter((b) => !b.hidden);

  tabPin.addEventListener("click", () => {
    if (tabId !== null) send("pin:" + tabId);
  });
  tabMute.addEventListener("click", () => {
    if (tabId !== null) send("mute:" + tabId);
  });
  tabWindow.addEventListener("click", () => {
    if (tabId !== null) send("tab-window:" + tabId);
  });
  tabSpaceNew.addEventListener("click", () => {
    if (tabId !== null) send("space-move-new:" + tabId);
  });
  tabClose.addEventListener("click", () => {
    if (tabId !== null) send("tab-close:" + tabId);
  });
  tabReload.addEventListener("click", () => {
    if (tabId !== null) send("tab-reload:" + tabId);
  });
  tabDuplicate.addEventListener("click", () => {
    if (tabId !== null) send("tab-duplicate:" + tabId);
  });
  for (const [button, command] of [[tabRead, "rl-tab:"], [tabSplit, "split-open:"], [tabSeparate, "split-separate:"], [tabSwap, "split-swap:"]]) {
    button.addEventListener("click", () => {
      if (tabId !== null) send(command + tabId);
    });
  }
  tabCloseOthers.addEventListener("click", () => {
    if (tabId !== null) send("tab-close-others:" + tabId);
  });
  tabCloseRight.addEventListener("click", () => {
    if (tabId !== null) send("tab-close-right:" + tabId);
  });
  tabGroupNew.addEventListener("click", () => {
    if (tabId !== null) send("group-new:" + tabId);
  });
  tabGroupRemove.addEventListener("click", () => {
    if (tabId !== null) send("group-remove:" + tabId);
  });
  // The arrows, Tab, Home and End move through a small menu's items.
  const walk = (el, itemsOf) =>
    el.addEventListener("keydown", (e) => {
      if (e.isComposing) return;
      const items = itemsOf();
      const at = items.indexOf(document.activeElement);
      const plain = !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
      let to = null;
      if (plain && (e.key === "ArrowDown" || e.key === "ArrowUp")) to = at + (e.key === "ArrowDown" ? 1 : -1);
      else if (e.key === "Tab" && !e.ctrlKey && !e.altKey) to = at + (e.shiftKey ? -1 : 1);
      else if (plain && e.key === "Home") to = 0;
      else if (plain && e.key === "End") to = items.length - 1;
      if (to === null) return;
      e.preventDefault();
      items[(to + items.length) % items.length].focus();
    });
  walk(tabMenu, tabItems);

  // The list of containers to open a new tab in: `list` is
  // { id: [name, colour] } from Rust. Names are the user's: text only.
  function containers(list) {
    const rows = Object.entries(list || {}).map(([id, [name, color]]) => {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "mi";
      row.setAttribute("role", "menuitem");
      const mark = document.createElement("span");
      mark.className = "ctn-mark size-3 shrink-0 rounded-sm";
      mark.dataset.color = color;
      mark.setAttribute("aria-hidden", "true");
      const text = document.createElement("span");
      text.className = "truncate";
      text.textContent = name;
      row.append(mark, text);
      row.addEventListener("click", () => send("menu-container:" + id));
      return row;
    });
    containerList.replaceChildren(...rows);
    containerEmpty.hidden = rows.length > 0;
    hide();
    containerMenu.hidden = false;
    containerItems()[0].focus();
  }

  const containerItems = () => [...containerMenu.querySelectorAll("button")];

  containerManage.addEventListener("click", () => send("menu-pick:manage-containers"));

  walk(containerMenu, containerItems);

  // The Back (`back`) or Forward button's list: `list` is [{ t: title, u: address }]
  // from Rust, nearest page first (nav_list.rs). Both are the sites': text only.
  // A row is picked by its number.
  function nav(back, list) {
    const rows = (Array.isArray(list) ? list : []).map(({ t, u }, i) => {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "mi";
      row.setAttribute("role", "menuitem");
      row.title = u && u !== t ? t + "\n" + u : t;
      const text = document.createElement("span");
      text.className = "min-w-0 truncate";
      text.textContent = t;
      row.append(text);
      row.addEventListener("click", () => send("menu-nav:" + i));
      return row;
    });
    if (rows.length === 0) return;
    navMenu.replaceChildren(...rows);
    navMenu.setAttribute("aria-label", back ? xbT("menu.back-list") : xbT("menu.forward-list"));
    hide();
    navMenu.hidden = false;
    rows[0].focus();
  }

  walk(navMenu, () => [...navMenu.querySelectorAll("button")]);

  // A tab group's menu: `view` is { id, name, color } from Rust
  // (tab_groups.rs). Each change goes to Rust as it is made.
  let groupId = null;

  /** Marks `name`'s swatch; it is the radio group's one Tab stop. */
  function checkColor(name) {
    const chosen = swatches.find((b) => b.dataset.color === name) || swatches[0];
    for (const b of swatches) {
      b.setAttribute("aria-checked", b === chosen ? "true" : "false");
      b.tabIndex = b === chosen ? 0 : -1;
    }
  }

  function pickColor(b) {
    checkColor(b.dataset.color);
    b.focus();
    if (groupId !== null) send(`group-color:${groupId}:${b.dataset.color}`);
  }

  function showGroup(view) {
    if (!view || !isId(view.id)) return;
    groupId = view.id;
    groupName.value = typeof view.name === "string" ? view.name : "";
    checkColor(view.color);
    groupMenu.hidden = false;
    groupName.focus();
    groupName.select();
  }

  groupName.addEventListener("input", () => {
    // Rust refuses a name with a control character (a pasted tab).
    if (groupId !== null) send(`group-name:${groupId}:` + groupName.value.replace(/\p{Cc}/gu, " "));
  });
  groupName.addEventListener("keydown", (e) => {
    // The name is already kept: Enter is done, as Esc is.
    if (e.key === "Enter" && !e.isComposing) {
      e.preventDefault();
      send("ov-esc");
    }
  });
  for (const b of swatches) b.addEventListener("click", () => pickColor(b));
  // A radio group: the arrows move and choose.
  groupColors.addEventListener("keydown", (e) => {
    const at = swatches.indexOf(e.target);
    if (at < 0 || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
    const by = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -4, ArrowDown: 4 }[e.key];
    if (by === undefined) return;
    e.preventDefault();
    pickColor(swatches[(at + by + swatches.length) % swatches.length]);
  });
  for (const [id, command] of [
    ["g-new", "group-newtab:"],
    ["g-ungroup", "group-ungroup:"],
    ["g-close", "group-close:"],
  ]) {
    document.getElementById(id).addEventListener("click", () => {
      if (groupId !== null) send(command + groupId);
    });
  }

  // Focus moved elsewhere (the strip, the page): the menu closes.
  window.addEventListener("blur", () => {
    if (visible() || !tabMenu.hidden || !containerMenu.hidden || !navMenu.hidden || !groupMenu.hidden) send("ov-close");
  });
  document.addEventListener("xb-clear", () => {
    hide();
    tabMenu.hidden = true;
    containerMenu.hidden = true;
    navMenu.hidden = true;
    navMenu.replaceChildren();
    tabId = null;
    groupMenu.hidden = true;
    groupId = null;
  });

  window.xbm = Object.freeze({ show, zoom: setZoom, tab, containers, nav, keys });
  window.xbg = Object.freeze({ show: showGroup, color: checkColor });
})();
