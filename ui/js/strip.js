"use strict";
// The tab list: one element per tab, and a chip before each tab group's
// tabs, kept in state order, with a roving tabindex keyboard model. It runs
// along the top or, with the tab column (ui.side), down the left; "before"
// and "after" below are along that axis. Tabs that do not fit scroll (wheel
// and dragging; along the top also the arrows); a tab can be dragged to a new
// place (pinned tabs among themselves), into a group or out of one, and a
// chip takes its whole group along. Right
// click, Shift+F10 or the Menu key ask Rust for the menu of a tab or a chip.
// A collapsed group's tabs are hidden, and its chip says when one of them
// plays sound. Loaded after core.js.
(() => {
  const { $, send } = ui;

  const zone = $("tabs");
  const tabsEl = $("tablist");
  const left = $("tab-left");
  const right = $("tab-right");
  const tpl = $("tab-tpl").content.firstElementChild;

  /** id -> { el, title, icon, audio, close, iconUrl } */
  const nodes = new Map();
  /** Tab group id -> { el, name } */
  const chips = new Map();

  const label = (t) => t.title || t.url || xbT("strip.new-tab");

  // The only icon shape Rust sends (native/favicon.rs): a base64 PNG. Anything
  // else is dropped, so the <img> can never load from the network.
  const ICON = /^data:image\/png;base64,[A-Za-z0-9+/]+={0,2}$/;

  // The names along the axis the list runs on. `feet`: the room the active
  // tab's feet take at each side (the column's rows have none).
  const ROW = { offset: "offsetLeft", size: "offsetWidth", extent: "scrollWidth", view: "clientWidth", scroll: "scrollLeft", pointer: "clientX", start: "left", end: "right", feet: 6 };
  const COLUMN = { offset: "offsetTop", size: "offsetHeight", extent: "scrollHeight", view: "clientHeight", scroll: "scrollTop", pointer: "clientY", start: "top", end: "bottom", feet: 0 };
  const axis = () => (ui.side ? COLUMN : ROW);

  /** Drag in progress: { el, id, group, from, was, at, now, grab, pointer,
      moved, past }; `el` is the tab `id` or the chip of the whole group
      `group`, `from` the place of the (first) tab as the drag began, `was` the
      tab's group and `at` where the pointer was then, `now` where it is, `grab`
      how far into `el` it took hold, `past` whether it has since been dragged
      out of the tab's own end. */
  let drag = null;
  /** The last press became a drag: its release is no click on a chip. */
  let dragged = false;
  const DRAG_START = 5;

  // What the title and accessible name add for a tab's sound state, so it
  // is told even where the tab is too narrow for its sound button.
  const soundNote = (t) =>
    t.audio ? (t.muted ? xbT("strip.tab-playing-muted") : xbT("strip.tab-playing")) : t.muted ? xbT("strip.tab-muted") : "";

  // A pinned tab shows only its icon: the name says it is pinned.
  const pinNote = (t) => (t.pinned ? xbT("strip.tab-pinned") : "");
  const pinned = (el) => el.hasAttribute("data-pinned");

  const isTab = (el) => el.getAttribute("role") === "tab";
  /** The tabs and chips on screen, in strip order. */
  const items = () => [...tabsEl.children].filter((el) => !el.hidden);
  /** A tab's place among all tabs, hidden ones too: what Rust counts. */
  const tabIndex = (el) => [...tabsEl.children].filter(isTab).indexOf(el);
  const shownBefore = (el) => {
    let at = el.previousElementSibling;
    while (at && at.hidden) at = at.previousElementSibling;
    return at;
  };
  const shownAfter = (el) => {
    let at = el.nextElementSibling;
    while (at && at.hidden) at = at.nextElementSibling;
    return at;
  };

  function tabNode(id) {
    const el = tpl.cloneNode(true);
    el.dataset.id = id;
    const node = {
      el,
      title: el.querySelector(".title"),
      icon: el.querySelector(".icon"),
      audio: el.querySelector(".audio"),
      close: el.querySelector(".close"),
      mark: el.querySelector(".ctn-mark"),
      markName: el.querySelector(".ctn-name"),
      markLetter: el.querySelector(".ctn-letter"),
      iconUrl: null,
    };
    el.addEventListener("mousedown", (e) => {
      if (e.button === 0 && !e.target.closest("button")) send("activate:" + id);
    });
    el.addEventListener("keydown", (e) => tabKey(e, el, id));
    el.addEventListener("auxclick", (e) => {
      // A pinned tab is unpinned before it can be closed (Rust refuses too).
      if (e.button === 1 && !pinned(el)) send("close:" + id);
    });
    // Right click: the tab's menu at the pointer (or by the tab when the
    // event has no pointer inside it). Shift+F10 and the Menu key are
    // handled in tabKey.
    el.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      openMenu(id, ...menuAt(e, el));
    });
    node.close.addEventListener("click", (e) => {
      e.stopPropagation();
      send("close:" + id);
    });
    node.audio.addEventListener("click", (e) => {
      e.stopPropagation();
      send("mute:" + id);
    });
    nodes.set(id, node);
    return node;
  }

  function setIcon(n, url) {
    const ok = typeof url === "string" && ICON.test(url);
    n.iconUrl = ok ? url : null;
    if (ok) n.icon.src = url;
    else n.icon.removeAttribute("src");
    n.el.toggleAttribute("data-icon", ok);
  }

  // The mark of a container tab: its name, or its first letter where the tab
  // is narrow, on its colour.
  function setContainer(n, c) {
    n.mark.hidden = !c;
    if (!c) return;
    const [name, color] = c;
    n.mark.dataset.color = color;
    if (n.markName.textContent !== name) n.markName.textContent = name;
    // As the name has it: the case of a text is never changed.
    const letter = Array.from(name)[0] || "";
    if (n.markLetter.textContent !== letter) n.markLetter.textContent = letter;
  }

  function chipNode(id) {
    const el = document.createElement("button");
    el.type = "button";
    el.className = "chip data-[dragging]:z-10";
    el.tabIndex = -1;
    el.dataset.group = id;
    const name = document.createElement("span");
    name.className = "truncate";
    // The tab's two speaker icons; input.css shows one, by data-audio and
    // data-muted.
    el.append(name, tpl.querySelector(".sound").cloneNode(true), tpl.querySelector(".silent").cloneNode(true));
    el.addEventListener("click", () => send("group-toggle:" + id));
    el.addEventListener("keydown", (e) => chipKey(e, el, id));
    el.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      openGroupMenu(id, ...menuAt(e, el));
    });
    const node = { el, name };
    chips.set(id, node);
    return node;
  }

  /** The chip of group `g`, which has `count` tabs. `playing` is what they
      play ("on", "muted" or undefined), told while the group hides them. */
  function drawChip(g, count, playing) {
    const c = chips.get(g.id) || chipNode(g.id);
    // Never empty: Rust names an unnamed group by its colour.
    const name = g.name;
    if (c.name.textContent !== name) c.name.textContent = name;
    // The tooltip says whether it is collapsed; the accessible name leaves
    // that to aria-expanded, so it is not said twice.
    const sound = g.collapsed ? playing : undefined;
    let note = "";
    if (sound === "on") note = " " + xbT("strip.group-playing");
    else if (sound === "muted") note = " " + xbT("strip.group-playing-muted");
    const tip = g.collapsed
      ? xbT.plural("strip.group-collapsed", count, { name })
      : xbT.plural("strip.group-expanded", count, { name });
    c.el.title = tip + note;
    c.el.setAttribute("aria-label", xbT.plural("strip.group-label", count, { name }) + note);
    c.el.toggleAttribute("data-audio", !!sound);
    c.el.toggleAttribute("data-muted", sound === "muted");
    c.el.setAttribute("aria-expanded", g.collapsed ? "false" : "true");
    c.el.dataset.color = g.color;
    return c.el;
  }

  // Focus without letting the browser scroll anything but the tab list.
  function focusTab(el) {
    el.focus({ preventScroll: true });
    reveal(el);
  }

  // Tab keyboard model: roving tabindex (the selected tab is the tab stop),
  // arrows/Home/End move focus over tabs and chips, Enter/Space activate,
  // Delete closes.
  function openMenu(id, x, y) {
    send(`tab-menu:${id}:${menuPlace(x, y)}`);
  }

  function openGroupMenu(id, x, y) {
    send(`group-menu:${id}:${menuPlace(x, y)}`);
  }

  // A menu along the top always opens under the tab row, so only the column
  // says how far down the window its menu goes.
  function menuPlace(x, y) {
    const px = (v) => Math.max(0, Math.round(v));
    return ui.side ? `${px(x)}:${px(y)}` : String(px(x));
  }

  // Where a right click's menu opens: at the pointer, or under the element's
  // left end when the event has no pointer inside it.
  function menuAt(e, el) {
    const r = el.getBoundingClientRect();
    const inside = e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom;
    return inside ? [e.clientX, e.clientY] : [r.left, r.bottom];
  }

  const ownKey = (e, el) => e.target === el && !e.isComposing && !e.ctrlKey && !e.altKey && !e.metaKey;

  /** Arrows (left and right, in the column up and down), Home and End move
      along the list. False for any other key. */
  function moveFocus(e, el) {
    const all = items();
    const i = all.indexOf(el);
    let to;
    switch (e.key) {
      case ui.side ? "ArrowDown" : "ArrowRight":
        to = all[(i + 1) % all.length];
        break;
      case ui.side ? "ArrowUp" : "ArrowLeft":
        to = all[(i - 1 + all.length) % all.length];
        break;
      case "Home":
        to = all[0];
        break;
      case "End":
        to = all[all.length - 1];
        break;
      default:
        return false;
    }
    e.preventDefault();
    focusTab(to);
    return true;
  }

  /** Shift+F10 or the Menu key: opens the menu under `el`'s left end. */
  function menuKey(e, el, open) {
    if (e.key !== "ContextMenu" && !(e.key === "F10" && e.shiftKey)) return false;
    e.preventDefault();
    if (e.repeat) return true;
    const r = el.getBoundingClientRect();
    open(r.left, r.bottom);
    return true;
  }

  function tabKey(e, el, id) {
    if (!ownKey(e, el) || moveFocus(e, el) || menuKey(e, el, (x, y) => openMenu(id, x, y))) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      if (!e.repeat) send("activate:" + id);
    } else if (e.key === "Delete") {
      e.preventDefault();
      // A held key auto-repeats on the neighbour focused below: one press, one close.
      // A pinned tab is unpinned first.
      if (e.repeat || pinned(el)) return;
      // Closing an inactive tab leaves focus on its neighbour. Closing the active
      // tab makes Rust move focus on to the new page (or the address field of a
      // blank tab) once the state arrives. Closing the last tab quits the app.
      const all = items();
      const i = all.indexOf(el);
      const near = [...all.slice(i + 1), ...all.slice(0, i).reverse()].filter(isTab);
      // Within its group while that has another, as Rust does (Tabs::take).
      const next = near.find((of) => el.dataset.group && of.dataset.group === el.dataset.group) || near[0];
      if (next) focusTab(next);
      send("close:" + id);
    }
  }

  // A chip is a button: Enter and Space click it. A held key clicks once.
  function chipKey(e, el, id) {
    if (!ownKey(e, el) || moveFocus(e, el) || menuKey(e, el, (x, y) => openGroupMenu(id, x, y))) return;
    if (e.repeat && (e.key === "Enter" || e.key === " ")) e.preventDefault();
  }

  ui.focusTab = (id) => {
    const n = nodes.get(id);
    if (!n) return;
    // A tab in a collapsed group is not on screen: its chip takes the keyboard.
    if (n.el.hidden) ui.focusGroup(Number(n.el.dataset.group));
    else focusTab(n.el);
  };

  ui.focusGroup = (id) => {
    const c = chips.get(id);
    if (c) focusTab(c.el);
  };

  // Scrolls the list just enough to show `el` whole, with the active tab's
  // feet (6px each side) in view too.
  function reveal(el) {
    const a = axis();
    const from = Math.max(0, el[a.offset] - a.feet);
    const to = Math.min(tabsEl[a.extent], el[a.offset] + el[a.size] + a.feet);
    if (from < tabsEl[a.scroll]) tabsEl[a.scroll] = from;
    else if (to > tabsEl[a.scroll] + tabsEl[a.view]) tabsEl[a.scroll] = to - tabsEl[a.view];
  }

  // Overflow mode: the arrows show while the tabs (at their minimum width) do
  // not fit. Leaving it is measured as if the arrows were gone, so showing them
  // can never be what makes the tabs fit again (no flip-flopping).
  // The column has no arrows: it scrolls.
  function fit() {
    if (ui.side) {
      zone.removeAttribute("data-overflow");
      return;
    }
    const on = zone.hasAttribute("data-overflow");
    const spare = on ? left.offsetWidth + right.offsetWidth : 0;
    const over = tabsEl.scrollWidth > tabsEl.clientWidth + spare + 1;
    if (over !== on) zone.toggleAttribute("data-overflow", over);
    arrows();
  }

  function arrows() {
    const max = tabsEl.scrollWidth - tabsEl.clientWidth;
    left.disabled = tabsEl.scrollLeft <= 0;
    right.disabled = tabsEl.scrollLeft >= max - 1;
  }

  // One click moves by a page of tabs, at least one tab.
  function page(dir) {
    const first = tabsEl.querySelector('[role="tab"]:not([hidden])');
    const tab = first ? first.offsetWidth : 36;
    const step = Math.max(tab, Math.floor(tabsEl.clientWidth / tab) * tab);
    tabsEl.scrollLeft += dir * step;
    arrows();
  }

  left.addEventListener("click", () => page(-1));
  right.addEventListener("click", () => page(1));
  tabsEl.addEventListener("scroll", arrows, { passive: true });
  // A vertical wheel scrolls the tabs sideways (horizontal wheels and
  // touchpads already do). The column never has data-overflow, so its wheel
  // scrolls as any list's does.
  tabsEl.addEventListener(
    "wheel",
    (e) => {
      if (!zone.hasAttribute("data-overflow") || e.ctrlKey) return;
      const d = Math.abs(e.deltaY) > Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
      if (!d) return;
      e.preventDefault();
      tabsEl.scrollLeft += e.deltaMode === 1 ? d * 16 : d;
    },
    { passive: false },
  );
  // Where the list and what is in it lie along the axis, in the window. Taken
  // from the layout, not from what is painted: a tab that is still sliding, or
  // held by the pointer, is painted away from its place.
  const listStart = () => tabsEl.getBoundingClientRect()[axis().start] - tabsEl[axis().scroll];
  const placeOf = (el) => listStart() + el[axis().offset];

  // Tabs that change places slide there. `painted()` before the change says
  // where each one is seen, `slide()` after it takes them from there to their
  // new places. Nothing slides for who asked for less motion, or unseen.
  const SLIDE = { duration: 180, easing: "cubic-bezier(0.2, 0, 0, 1)" };
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  /** Element -> its slide under way. */
  const slides = new WeakMap();
  const along = (px) => (ui.side ? `0 ${px}px` : `${px}px 0`);
  function painted() {
    const { start } = axis();
    return new Map(items().map((el) => [el, el.getBoundingClientRect()[start]]));
  }
  function slide(before) {
    const still = calm.matches || document.hidden;
    // All measured first: the slides started below would not change a place,
    // but each read after one would lay the list out again.
    const origin = listStart();
    const { offset } = axis();
    const moves = items().map((el) => [el, before.has(el) ? before.get(el) - origin - el[offset] : 0]);
    for (const [el, by] of moves) {
      // What is held is where the pointer has it.
      if (drag?.moved && held().includes(el)) continue;
      slides.get(el)?.cancel();
      if (!still && Math.abs(by) >= 1) slides.set(el, el.animate({ translate: [along(by), along(0)] }, SLIDE));
    }
  }

  function refit() {
    fit();
    const sel = tabsEl.querySelector('[aria-selected="true"]');
    if (sel) reveal(sel);
  }
  new ResizeObserver(refit).observe(tabsEl);
  // The list went from one axis to the other: a drag under way has no
  // meaning any more.
  ui.turned = () => {
    if (drag) stopDrag(false);
    refit();
  };

  /** What the drag holds, in strip order: the tab, or the chip and every tab
      of its group, hidden ones too. */
  const held = () => (drag.group ? ofGroup(drag.group) : [drag.el]);
  const ofGroup = (group) => [...tabsEl.children].filter((el) => el.dataset.group === group);
  /** The place of the held tab, or of the held group's first one. */
  const heldIndex = () => tabIndex(drag.group ? held().find(isTab) : drag.el);

  // Dragging a tab, or a group by its chip: past a few pixels it follows the
  // pointer and the other tabs slide to make room (the elements change places
  // in the DOM, and what is held is painted where the pointer holds it); on
  // release it slides into place and the new position (a tab's group too) goes
  // to Rust, whose next state confirms or undoes it. Escape, a cancelled
  // pointer or lost capture put the old order back.
  tabsEl.addEventListener("pointerdown", (e) => {
    dragged = false;
    if (e.button !== 0) return;
    const chip = e.target.closest(".chip");
    const el = chip || e.target.closest('[role="tab"]');
    if (!el || (!chip && e.target.closest("button"))) return;
    // A drag whose release never arrived is stale: this press replaces it.
    if (drag) stopDrag(false);
    const was = el.dataset.group || null;
    const at = e[axis().pointer];
    const group = chip ? was : null;
    drag = { el, id: el.dataset.id, group, from: 0, was, at, now: at, grab: at - placeOf(el), pointer: e.pointerId, moved: false, past: false };
    drag.from = heldIndex();
  });
  // A chip that was dragged is not clicked too: its group stays as it was. A
  // click from the keyboard (detail 0) is always one.
  tabsEl.addEventListener(
    "click",
    (e) => {
      if (!dragged || !e.detail || !e.target.closest(".chip")) return;
      e.preventDefault();
      e.stopPropagation();
    },
    true,
  );
  tabsEl.addEventListener("pointermove", (e) => {
    if (!drag || e.pointerId !== drag.pointer) return;
    const a = axis();
    const at = e[a.pointer];
    drag.now = at;
    if (!drag.moved) {
      if (Math.abs(at - drag.at) < DRAG_START) return;
      drag.moved = dragged = true;
      for (const el of held()) slides.get(el)?.cancel();
      tabsEl.setPointerCapture(e.pointerId);
    }
    track();
    // Near an edge, scroll toward it.
    const r = tabsEl.getBoundingClientRect();
    if (at < r[a.start] + 16) tabsEl[a.scroll] -= 8;
    else if (at > r[a.end] - 16) tabsEl[a.scroll] += 8;
    hold();
  });
  // The list can scroll under a pointer that holds still (the wheel): the tab
  // it holds changes places as it would under a moving one.
  tabsEl.addEventListener(
    "scroll",
    () => {
      if (!drag?.moved || !items().includes(drag.el)) return;
      track();
      hold();
    },
    { passive: true },
  );
  // Gives the dragged tab or group the place, and the tab the group, it has
  // under the pointer.
  function track() {
    const { size } = axis();
    const at = drag.now;
    const focused = document.activeElement;
    // A moved element loses keyboard focus; give it back.
    if ((drag.group ? followGroup() : follow(at)) && focused && focused !== document.activeElement && focused.isConnected) {
      focused.focus({ preventScroll: true });
    }
    if (drag.group) return;
    // Beyond the tab's own end, and more than half its length away from the
    // press: a small slip from a press near that edge leaves no group.
    const length = drag.el[size];
    drag.past = at > placeOf(drag.el) + length && at - drag.at > length / 2;
    // Leaving a group can take no swap, so this is done on every move.
    paintDragged();
  }
  // Paints what is dragged where the pointer has it, no further than the first
  // and the last place it could be dropped at.
  function hold() {
    if (!drag?.moved || !drag.el.isConnected) return;
    const { el } = drag;
    const { offset } = axis();
    const reach = items().filter((of) => pinned(of) === pinned(el));
    // A tab whose group was just collapsed is not on screen.
    if (!reach.includes(el)) return;
    const all = held();
    const min = reach[0][offset] - el[offset];
    const max = endOf(reach) - endOf(all);
    const by = drag.now - drag.grab - placeOf(el);
    const to = along(Math.max(min, Math.min(max, by)));
    for (const of of all) {
      of.setAttribute("data-dragging", "");
      of.style.translate = to;
    }
  }
  /** Where the last one on screen of `els` ends, in the list. */
  function endOf(els) {
    const { offset, size } = axis();
    const last = els.filter((el) => !el.hidden).pop();
    return last[offset] + last[size];
  }
  // Swaps the dragged tab with a neighbour once the pointer passes its middle:
  // the tab or chip shown at that side, measured each time, since chips and
  // tabs differ in size. A collapsed group goes by its chip, its hidden tabs
  // with it, and no tab crosses the pinned tabs' end. True if it moved.
  function follow(pointer) {
    const el = drag.el;
    const a = axis();
    const middle = (of) => placeOf(of) + of[a.size] / 2;
    const stays = (of) => !of || pinned(of) !== pinned(el);
    let before = null;
    for (let at = shownBefore(el); !stays(at) && pointer < middle(at); at = shownBefore(el)) {
      before ??= painted();
      tabsEl.insertBefore(el, at);
    }
    for (let at = shownAfter(el); !stays(at) && pointer > middle(at); at = shownAfter(el)) {
      // After it and what it hides.
      before ??= painted();
      tabsEl.insertBefore(el, shownAfter(at));
    }
    if (before) slide(before);
    return before !== null;
  }
  // `follow` for a whole group. It passes what stands beside it once its own
  // edge, not the pointer, is past the middle of that: the pointer is at the
  // chip, the group's start. Another group or a split view pair is passed
  // whole, as the group can land in neither. The neighbours are moved around
  // it, so its chip keeps the keyboard.
  function followGroup() {
    if (!drag.el.isConnected) return false;
    const middle = (els) => listStart() + (els.find((el) => !el.hidden)[axis().offset] + endOf(els)) / 2;
    const start = drag.now - drag.grab;
    const length = endOf(held()) - drag.el[axis().offset];
    let before = null;
    for (let els = beside(shownBefore(drag.el)); els && start < middle(els); els = beside(shownBefore(drag.el))) {
      before ??= painted();
      held().pop().after(...els);
    }
    const after = () => beside(shownAfter(held().filter((el) => !el.hidden).pop()));
    for (let els = after(); els && start + length > middle(els); els = after()) {
      before ??= painted();
      drag.el.before(...els);
    }
    if (before) slide(before);
    return before !== null;
  }
  /** What a dragged group passes as one where `el` stands: the whole group or
      pair it is of, hidden tabs too, or `el` alone. Null for none or a pinned tab. */
  function beside(el) {
    if (!el || pinned(el)) return null;
    if (el.dataset.group) return ofGroup(el.dataset.group);
    const { split } = el.dataset;
    if (split === "left" && el.nextElementSibling) return [el, el.nextElementSibling];
    if (split === "right" && el.previousElementSibling) return [el.previousElementSibling, el];
    return [el];
  }
  // The group the dragged tab is meant to be in where it stands: right after
  // an open group's chip or between two of a group's tabs. At its own group's
  // end it stays in until dragged out past the tab itself (drag.past), so a
  // group at the list's end can be left too. Rust checks it against its order
  // (Tabs::dropped_into).
  function dropGroup() {
    const before = shownBefore(drag.el);
    if (!before) return null;
    const chip = !isTab(before);
    if (chip && before.getAttribute("aria-expanded") !== "true") return null;
    const group = before.dataset.group;
    if (!group) return null;
    const after = shownAfter(drag.el);
    if (after && isTab(after) && after.dataset.group === group) return group;
    if (group === drag.was) return drag.past ? null : group;
    return chip ? group : null;
  }
  // The dragged tab wears the colour of the group it would land in.
  function paintDragged() {
    if (drag.group) return;
    const chip = chips.get(Number(dropGroup()));
    if (chip) drag.el.dataset.color = chip.el.dataset.color;
    else delete drag.el.dataset.color;
  }
  // Ends the drag. `drop`: the user let go, so the new place goes to Rust;
  // otherwise it is cancelled. Either way the DOM keeps the dragged order
  // only while Rust's answer is on its way (Rust answers every move,
  // refused ones too, with a fresh state); with no move sent the state's
  // order comes back right away, so a dropped tab never snaps back first.
  function stopDrag(drop) {
    const d = drag;
    if (!d.moved) {
      drag = null;
      return;
    }
    const to = heldIndex();
    const group = d.group ? d.was : dropGroup();
    const before = painted();
    drag = null;
    for (const el of tabsEl.querySelectorAll("[data-dragging]")) {
      el.removeAttribute("data-dragging");
      el.style.translate = "";
    }
    if (!drop || to < 0 || (to === d.from && group === d.was)) ui.renderTabs();
    else if (d.group) send(`group-move:${d.group}:${to}`);
    else send(`move:${d.id}:${to}` + (group ? ":" + group : ""));
    slide(before);
    if (tabsEl.hasPointerCapture(d.pointer)) tabsEl.releasePointerCapture(d.pointer);
  }
  const endDrag = (e, drop) => {
    if (drag && e.pointerId === drag.pointer) stopDrag(drop);
  };
  tabsEl.addEventListener("pointerup", (e) => endDrag(e, true));
  tabsEl.addEventListener("pointercancel", (e) => endDrag(e, false));
  // Capture taken away (focus change, another window) is no drop. Capture
  // is only taken once a drag moves; a fresh press is not ended by the late
  // notice of an earlier capture.
  tabsEl.addEventListener("lostpointercapture", (e) => {
    if (drag && drag.moved) endDrag(e, false);
  });
  // Escape cancels only while the UI has keyboard focus: pressing an inactive
  // web tab activates it and Rust moves focus into its page (known limit).
  document.addEventListener(
    "keydown",
    (e) => {
      if (e.key !== "Escape" || !drag || !drag.moved) return;
      e.preventDefault();
      e.stopPropagation();
      stopDrag(false);
    },
    true,
  );

  let shown = { active: null, count: 0 };

  ui.renderTabs = function renderTabs() {
    const state = ui.state;
    const seen = new Set(state.tabs.map((t) => t.id));
    const groups = new Map((state.groups || []).map((g) => [g.id, g]));
    const counts = new Map();
    // "on" while a tab of the group plays aloud, "muted" while all of its
    // playing tabs are muted.
    const playing = new Map();
    for (const t of state.tabs) {
      counts.set(t.group, (counts.get(t.group) || 0) + 1);
      if (t.audio && playing.get(t.group) !== "on") playing.set(t.group, t.muted ? "muted" : "on");
    }
    // Closed tabs go first: a stale node left in place would make the ordering
    // below move every tab after it, and a moved element loses keyboard focus.
    for (const [id, n] of nodes) {
      if (!seen.has(id)) {
        n.el.remove();
        nodes.delete(id);
      }
    }
    for (const [id, c] of chips) {
      if (!groups.has(id)) {
        c.el.remove();
        chips.delete(id);
      }
    }
    const focused = tabsEl.contains(document.activeElement) ? document.activeElement : null;
    // The one tab stop: the active tab (or the first tab while none is active).
    const stop = seen.has(state.active) ? state.active : state.tabs[0]?.id;
    let prev = null;
    let before = null;
    // Keep DOM order equal to state order without touching nodes already in
    // place. While a tab is being dragged the user's order stands.
    const place = (el) => {
      const want = prev ? prev.nextSibling : tabsEl.firstChild;
      if (want !== el && (!drag || !drag.moved || !el.isConnected)) {
        // A tab moved by a key or the menu slides too; new ones just appear.
        if (el.isConnected) before ??= painted();
        tabsEl.insertBefore(el, want);
      }
      prev = el;
    };
    let last;
    for (const t of state.tabs) {
      const group = groups.get(t.group);
      if (group && t.group !== last) place(drawChip(group, counts.get(t.group), playing.get(t.group)));
      last = t.group;
      const n = nodes.get(t.id) || tabNode(t.id);
      const text = label(t);
      if (n.title.textContent !== text) n.title.textContent = text;
      // The title is the accessible name; the buttons' own labels stay out of
      // it. The sound state is part of it: narrow tabs show no sound button.
      // So is being pinned (a pinned tab shows its icon only), and the group.
      const container = ui.containerOf(t);
      setContainer(n, container);
      const inContainer = container ? xbT("strip.tab-container", { name: container[0] }) : "";
      const groupNote = group ? xbT("strip.tab-in-group", { name: group.name }) : "";
      const half = t.split === "left" || t.split === "right" ? t.split : "";
      let splitNote = "";
      if (half === "left") splitNote = xbT("strip.tab-split-left");
      else if (half === "right") splitNote = xbT("strip.tab-split-right");
      const name = [text, inContainer, pinNote(t), splitNote, groupNote, soundNote(t)].filter(Boolean).join(" ");
      n.el.toggleAttribute("data-pinned", !!t.pinned);
      // The bracket over a pair (input.css).
      if (half) n.el.dataset.split = half;
      else delete n.el.dataset.split;
      if (group) {
        n.el.dataset.group = group.id;
        n.el.dataset.color = group.color;
      } else {
        delete n.el.dataset.group;
        delete n.el.dataset.color;
      }
      n.el.hidden = !!group && group.collapsed;
      // A page of Taser's own (settings) wears its gear, not a site icon.
      n.el.toggleAttribute("data-settings", t.kind === "settings");
      if (t.pinned) n.el.setAttribute("aria-roledescription", xbT("strip.tab-role-pinned"));
      else n.el.removeAttribute("aria-roledescription");
      n.el.title = name;
      n.el.setAttribute("aria-label", name);
      n.el.setAttribute("aria-selected", t.id === state.active ? "true" : "false");
      n.el.tabIndex = t.id === stop ? 0 : -1;
      n.el.toggleAttribute("data-loading", t.loading);
      // `icon` comes only when it changed: absent = keep, null = none.
      if (t.icon !== undefined) setIcon(n, t.icon);
      n.el.toggleAttribute("data-audio", !!t.audio);
      n.el.toggleAttribute("data-muted", !!t.muted);
      const sound = t.muted ? xbT("strip.tab-unmute") : xbT("strip.tab-mute");
      if (n.audio.title !== sound) {
        n.audio.title = sound;
        n.audio.setAttribute("aria-label", sound);
      }
      place(n.el);
    }
    // The loop painted the dragged tab by the state, not by where it is held.
    if (drag?.moved) paintDragged();
    // The keyboard stays where it was: a moved element loses it, and a tab
    // that was just collapsed away hands it to its group's chip.
    if (focused && focused.isConnected) {
      const to = focused.hidden ? chips.get(Number(focused.dataset.group))?.el : focused;
      if (to && to !== document.activeElement) to.focus({ preventScroll: true });
    }
    fit();
    if (before) slide(before);
    hold();
    // Bring the active tab into view when it changes or tabs come and go.
    if (state.active !== shown.active || state.tabs.length !== shown.count) {
      const sel = nodes.get(state.active);
      if (sel && !drag) reveal(sel.el);
      shown = { active: state.active, count: state.tabs.length };
      arrows();
    }
  };
})();
