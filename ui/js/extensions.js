"use strict";
// The Extensions page and the strip's extensions button's list, in the
// overlay webview. Rust sends the rows (xbx.show) and does every operation
// (ext-* commands, src/ext_ui.rs); this page only draws them, asks before a
// removal and keeps the keyboard focus where the user was. Everything an
// extension names (its name, its version) is text: never markup.
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);

  const page = $("extensions");
  const title = $("xp-title");
  const list = $("x-list");
  const empty = $("x-empty");
  const status = $("x-status");
  const check = $("x-check");
  const error = $("x-error");
  const menu = $("ext-actions");

  const ID = /^[a-p]{32}$/;
  // Rust sends only small PNGs read from the extension's own folder.
  const ICON = "data:image/png;base64,";
  const STATES = {
    pending: xbT("extensions.state.pending"),
    error: xbT("extensions.state.error"),
    timeout: xbT("extensions.state.timeout"),
  };
  const NOTES = {
    removed: (n) => xbT("extensions.note.removed", { name: n }),
    "remove-failed": (n) => xbT("extensions.note.remove-failed", { name: n }),
    "store-busy": (n) => xbT("extensions.note.store-busy", { name: n }),
    "up-to-date": () => xbT("extensions.note.up-to-date"),
    // Found by the check; they go in one at a time after it.
    found: (n) => (/^[1-9][0-9]{0,3}$/.test(n) ? xbT.plural("extensions.note.found", Number(n)) : ""),
    "check-failed": () => xbT("extensions.note.check-failed"),
    "nothing-to-check": () => xbT("extensions.note.nothing-to-check"),
  };
  const CHECKING = xbT("extensions.checking");
  // Why an import left an extension off.
  const HELD = {
    proxy: xbT("extensions.held.proxy"),
    blocker: xbT("extensions.held.blocker"),
  };

  const str = (v) => (typeof v === "string" ? v : "");
  const visible = () => !page.hidden;
  const menuVisible = () => !menu.hidden;

  // The extension whose removal is being asked about.
  let confirming = null;
  // The last install error nobody saw: { id, message }, or null.
  let lastError = null;
  // The control the user last had: { id, ctl }. A redraw puts the focus
  // back there (or as near as is left).
  let want = null;

  function el(tag, cls, text) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function puzzle() {
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    const path = document.createElementNS(ns, "path");
    path.setAttribute("d", "M3 5.5h2.5a1.5 1.5 0 1 1 3 0H11v2.5a1.5 1.5 0 1 1 0 3V13.5H8.5a1.5 1.5 0 1 0-3 0H3v-2.5a1.5 1.5 0 1 0 0-3z");
    svg.append(path);
    return svg;
  }

  /** The extension's icon, or a puzzle piece. Decorative: the name says it. */
  // `tile`: the puzzle piece sits on a soft square (the page's large icons).
  function icon(src, size, tile) {
    const s = str(src);
    if (s.startsWith(ICON)) {
      const img = el("img", `${size} shrink-0 object-contain`);
      img.alt = "";
      img.draggable = false;
      img.src = s;
      return img;
    }
    const ph = el("span", `flex ${size} shrink-0 items-center justify-center ${tile ? "rounded-lg bg-hover" : "rounded-sm"} text-muted`);
    ph.setAttribute("aria-hidden", "true");
    ph.append(puzzle());
    return ph;
  }

  function button(text, ctl, cls) {
    const b = el("button", cls || "btn btn-secondary", text);
    b.type = "button";
    b.dataset.ctl = ctl;
    return b;
  }

  /** `was`: the row this one replaces, if any: what it already told stays quiet. */
  function row(x, was) {
    const busy = x.state === "pending";
    // The failures this row says, kept on the row (data-told): a failure is an
    // alert only the first time it is on the row, not when the row is drawn
    // again with the same text (a switch turned, a question backed out of).
    const told = [];
    let before = [];
    try {
      before = was ? JSON.parse(was.dataset.told || "[]") : [];
    } catch {
      before = [];
    }
    const alert = (p, text) => {
      told.push(text);
      if (!before.includes(text)) p.setAttribute("role", "alert");
    };
    const li = el("li", "flex flex-col gap-3 border-b border-line px-4 py-3.5 outline-none last:border-b-0");
    li.dataset.id = x.id;
    li.tabIndex = -1;
    li.setAttribute("aria-label", x.name);
    if (busy) li.setAttribute("aria-busy", "true");

    const top = el("div", "flex items-center gap-3");
    top.append(icon(x.icon, "size-8", true));
    const text = el("div", "flex min-w-0 flex-1 flex-col gap-1");
    text.append(el("span", "truncate font-semibold leading-snug", x.name));
    const facts = [];
    if (x.version) facts.push(xbT("extensions.version", { version: x.version }));
    if (x.unknown) facts.push(xbT("extensions.unknown"));
    const sub = el("span", "text-[12px] text-muted", facts.join(" · "));
    text.append(sub);
    top.append(text);

    const label = el("label", "flex shrink-0 items-center gap-2 text-muted");
    const word = x.enabled ? xbT("extensions.on") : xbT("extensions.off");
    const sw = document.createElement("input");
    sw.type = "checkbox";
    sw.className = "switch";
    sw.setAttribute("role", "switch");
    // The name starts with the word on screen, then says whose switch it is.
    sw.setAttribute("aria-label", xbT("extensions.switch", { state: word, name: x.name }));
    sw.dataset.ctl = "switch";
    sw.checked = x.enabled;
    sw.disabled = busy;
    sw.addEventListener("change", () => send(`ext-enable:${x.id}:${sw.checked ? "1" : "0"}`));
    label.append(el("span", "", word), sw);
    top.append(label);
    li.append(top);
    if (HELD[x.held]) {
      const why = el("p", "pl-11 leading-snug text-muted", HELD[x.held]);
      why.id = "xh-" + x.id;
      // Read with the switch that turns it on.
      sw.setAttribute("aria-describedby", why.id);
      li.append(why);
    }

    const actions = el("div", "flex flex-wrap items-center gap-2 pl-11");
    const options = button(xbT("extensions.options"), "options");
    const canOpen = x.options && x.enabled && x.installed;
    options.disabled = busy || !canOpen;
    if (!x.options) options.title = xbT("extensions.options.none");
    else if (!x.enabled) options.title = xbT("extensions.options.off");
    options.addEventListener("click", () => send("ext-options:" + x.id));
    const remove = button(xbT("common.remove"), "remove");
    remove.disabled = busy;
    remove.addEventListener("click", () => {
      confirming = x.id;
      want = { id: x.id, ctl: "no" };
      redraw();
    });
    actions.append(options, remove);
    // A row is drawn again only when it changed (see `rows`): a new failure
    // is an alert, work under way a status.
    if (STATES[x.state]) {
      const state = el("p", "ml-auto leading-snug " + (busy ? "text-muted" : "text-danger"), STATES[x.state]);
      if (busy) state.setAttribute("role", "status");
      else alert(state, "state:" + x.state);
      actions.append(state);
    }
    li.append(actions);

    if (lastError && lastError.id === x.id) {
      const last = el("p", "pl-11 leading-snug text-danger", xbT("extensions.last-error", { message: lastError.message }));
      alert(last, "last:" + lastError.message);
      li.append(last);
    }

    if (confirming === x.id && !busy) {
      actions.hidden = true;
      const ask = el("div", "flex flex-wrap items-center gap-2 pl-11");
      ask.setAttribute("role", "group");
      ask.setAttribute("aria-label", xbT("extensions.confirm", { name: x.name }));
      // The question is what the two buttons are read with when one is focused.
      const question = el("span", "mr-auto leading-snug", xbT("extensions.confirm.text", { name: x.name }));
      question.id = "xq-" + x.id;
      ask.append(question);
      const yes = button(xbT("common.remove"), "yes", "btn btn-danger");
      yes.setAttribute("aria-describedby", question.id);
      yes.addEventListener("click", () => {
        confirming = null;
        want = { id: x.id, ctl: "remove" };
        send("ext-remove:" + x.id);
        redraw();
      });
      const no = button(xbT("common.cancel"), "no");
      no.setAttribute("aria-describedby", question.id);
      no.addEventListener("click", () => {
        confirming = null;
        want = { id: x.id, ctl: "remove" };
        redraw();
      });
      ask.append(yes, no);
      li.append(ask);
    }
    li.dataset.told = JSON.stringify(told);
    return li;
  }

  let items = [];

  function clean(data) {
    const d = data && typeof data === "object" ? data : {};
    const out = [];
    for (const x of Array.isArray(d.items) ? d.items : []) {
      if (!x || !ID.test(str(x.id))) continue;
      out.push({
        id: x.id,
        name: str(x.name) || x.id,
        version: str(x.version),
        enabled: x.enabled === true,
        installed: x.installed === true,
        options: x.options === true,
        unknown: x.unknown === true,
        held: str(x.held),
        icon: str(x.icon),
        state: str(x.state),
      });
    }
    return out;
  }

  /** Puts the focus on `want`, or as near to it as the rows allow. */
  function refocus(before) {
    if (!want) return;
    const rows = [...list.children];
    const at = rows.findIndex((r) => r.dataset.id === want.id);
    if (at >= 0) {
      const c = rows[at].querySelector(`[data-ctl="${want.ctl}"]`);
      if (c && !c.disabled && c.offsetParent !== null) c.focus();
      else rows[at].focus();
      return;
    }
    // The row is gone (removed): the one now in its place, else the title.
    const i = Math.min(before, rows.length - 1);
    want = null;
    if (i >= 0) {
      const sw = rows[i].querySelector('[data-ctl="switch"]');
      (sw && !sw.disabled ? sw : rows[i]).focus();
    } else {
      title.focus();
    }
  }

  // A row keeps what it was drawn from (data-sig), to tell a changed row from
  // one that is the same: the same one stays as it is (its focus, and the
  // alert it already gave), only a changed one is drawn again.

  function rows() {
    const old = new Map([...list.children].map((li) => [li.dataset.id, li]));
    return items.map((x) => {
      const mine = lastError && lastError.id === x.id ? lastError.message : null;
      const sig = JSON.stringify([x, confirming === x.id, mine]);
      const was = old.get(x.id);
      if (was && was.dataset.sig === sig) {
        // A switch pressed and refused is back as Rust has it.
        const sw = was.querySelector('[data-ctl="switch"]');
        if (sw && sw.checked !== x.enabled) sw.checked = x.enabled;
        return was;
      }
      const li = row(x, was);
      li.dataset.sig = sig;
      return li;
    });
  }

  /** Makes the list these rows, moving or removing only what differs. */
  function place(next) {
    const keep = new Set(next);
    for (const li of [...list.children]) if (!keep.has(li)) li.remove();
    let at = list.firstElementChild;
    for (const li of next) {
      if (li === at) at = at.nextElementSibling;
      else list.insertBefore(li, at);
    }
  }

  function redraw() {
    const before = want ? [...list.children].findIndex((r) => r.dataset.id === want.id) : -1;
    const inside = page.contains(document.activeElement) && document.activeElement !== title;
    if (confirming && !items.some((x) => x.id === confirming && x.state !== "pending")) confirming = null;
    place(rows());
    list.hidden = items.length === 0;
    empty.hidden = items.length > 0;
    if (inside || (want && before >= 0)) refocus(Math.max(before, 0));
  }

  /** The error as sent: a valid id and some text (Rust cleaned it). */
  function cleanError(e) {
    if (!e || typeof e !== "object" || !ID.test(str(e.id))) return null;
    const message = str(e.message).trim();
    return message ? { id: e.id, message } : null;
  }

  /** `keep`: an update of the open page (the focus stays where it is). */
  function show(data, keep) {
    items = clean(data);
    const d = data && typeof data === "object" ? data : {};
    lastError = cleanError(d.error);
    // Its id not in the list: on top of the page.
    const onTop = lastError && !items.some((x) => x.id === lastError.id);
    // Its alert (in overlay.html) is always there; the text comes into it, and
    // only when it is another one.
    const told = onTop ? xbT("extensions.last-error-id", { id: lastError.id, message: lastError.message }) : "";
    if (error.textContent !== told) error.textContent = told;
    error.hidden = !onTop;
    menu.hidden = true;
    page.hidden = false;
    if (!keep) {
      confirming = null;
      want = null;
    }
    redraw();
    const note = d.note && typeof d.note === "object" ? d.note : null;
    const say = note && NOTES[str(note.code)];
    const checking = d.checking === true;
    // The button waits while a check runs; the focus on it goes to the title.
    if (checking && document.activeElement === check) title.focus();
    check.disabled = checking;
    const said = checking ? CHECKING : say ? say(str(note.name)) : "";
    if (status.textContent !== said) status.textContent = said;
    if (!keep) {
      const first = list.querySelector('[data-ctl="switch"]');
      (first || title).focus();
    }
  }

  function hide() {
    page.hidden = true;
    menu.hidden = true;
    confirming = null;
    want = null;
    items = [];
    list.replaceChildren();
    menu.replaceChildren();
    status.textContent = "";
    lastError = null;
    error.textContent = "";
    error.hidden = true;
    check.disabled = false;
  }

  check.addEventListener("click", () => send("ext-check-updates"));
  // The store opens in a new tab of the browser, never in the overlay.
  document.getElementById("x-store").addEventListener("click", (e) => {
    e.preventDefault();
    send("ext-open-store");
  });

  page.addEventListener("focusin", (e) => {
    const c = e.target.closest("[data-ctl]");
    const li = e.target.closest("li[data-id]");
    if (c && li) want = { id: li.dataset.id, ctl: c.dataset.ctl };
  });

  // ---------------------------------------------------------------- list
  // The button's list: one row per enabled extension with a popup.

  function actions(rows) {
    page.hidden = true;
    menu.replaceChildren();
    for (const r of Array.isArray(rows) ? rows : []) {
      if (!r || !ID.test(str(r.id))) continue;
      const b = el("button", "mi h-9");
      b.type = "button";
      b.setAttribute("role", "menuitem");
      b.dataset.id = r.id;
      b.append(icon(r.icon, "size-4"), el("span", "truncate", str(r.name) || r.id));
      b.addEventListener("click", () => send("ext-popup:" + r.id));
      menu.append(b);
    }
    menu.hidden = false;
    const first = menu.querySelector("button");
    if (first) first.focus();
  }

  function move(delta) {
    const stops = [...menu.querySelectorAll("button")];
    if (!stops.length) return;
    const at = stops.indexOf(document.activeElement);
    const next = at < 0 ? (delta > 0 ? 0 : stops.length - 1) : (at + delta + stops.length) % stops.length;
    stops[next].focus();
  }

  document.addEventListener("keydown", (e) => {
    if (!menuVisible() || e.isComposing) return;
    const plain = !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
    const stops = menu.querySelectorAll("button");
    let handled = true;
    if (plain && e.key === "ArrowDown") move(1);
    else if (plain && e.key === "ArrowUp") move(-1);
    else if (plain && e.key === "Home" && stops.length) stops[0].focus();
    else if (plain && e.key === "End" && stops.length) stops[stops.length - 1].focus();
    else if (e.key === "Tab" && !e.ctrlKey && !e.altKey) move(e.shiftKey ? -1 : 1);
    else handled = false;
    if (handled) e.preventDefault();
  });

  // Esc first backs out of the question; only then it closes the page (the
  // overlay's own handler, which hears it after this one).
  document.addEventListener(
    "keydown",
    (e) => {
      if (e.key === "Escape" && visible() && confirming) {
        e.stopImmediatePropagation();
        e.preventDefault();
        want = { id: confirming, ctl: "remove" };
        confirming = null;
        redraw();
      }
    },
    true,
  );

  // Focus moved elsewhere (the strip, the page, the popup): both close.
  window.addEventListener("blur", () => {
    if (visible() || menuVisible()) send("ov-close");
  });
  document.addEventListener("xb-clear", hide);

  window.xbx = Object.freeze({ show, actions });
})();
