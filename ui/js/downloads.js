"use strict";
// The downloads page in the overlay webview (#downloads, src/downloads.rs).
// Rust sends the rows (xbd.show) and does everything (dl-* commands, each with
// a row's number at most): this page draws them, with the buttons Rust says
// each row has, and keeps the keyboard where the user was across a redraw. The
// file names and hosts come from servers: written as text only, never markup.
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);

  const page = $("downloads");
  const title = $("d-title");
  const list = $("d-list");
  const empty = $("d-empty");
  const status = $("d-status");
  const clear = $("d-clear");

  const STATES = {
    running: xbT("downloads.state.running"),
    paused: xbT("downloads.state.paused"),
    done: xbT("downloads.state.done"),
    lost: xbT("downloads.state.lost"),
    held: xbT("downloads.state.held"),
    decide: xbT("downloads.state.decide"),
  };
  const WHY = {
    cancelled: xbT("downloads.why.cancelled"),
    disk: xbT("downloads.why.disk"),
    network: xbT("downloads.why.network"),
    server: xbT("downloads.why.server"),
    blocked: xbT("downloads.why.blocked"),
    other: xbT("downloads.why.failed"),
  };
  const SAY = {
    done: (n) => xbT("downloads.say.done", { name: n }),
    failed: (n) => xbT("downloads.say.failed", { name: n }),
    "open-failed": (n) => xbT("downloads.say.open-failed", { name: n }),
    "folder-failed": (n) => xbT("downloads.say.folder-failed", { name: n }),
    "retry-failed": (n) => xbT("downloads.say.retry-failed", { name: n }),
  };
  // The buttons a row may have, in the order they are drawn: the flag Rust sets,
  // the command it sends, and the text.
  const BUTTONS = [
    { flag: "open", cmd: "dl-open", text: xbT("downloads.open") },
    { flag: "folder", cmd: "dl-folder", text: xbT("downloads.folder") },
    { flag: "flyout", cmd: "dl-flyout", text: xbT("downloads.flyout"), bare: true },
    { flag: "pause", cmd: "dl-pause", text: xbT("downloads.pause") },
    { flag: "resume", cmd: "dl-resume", text: xbT("downloads.resume") },
    { flag: "retry", cmd: "dl-retry", text: xbT("downloads.retry") },
    { flag: "cancel", cmd: "dl-cancel", text: xbT("common.cancel") },
    { flag: "remove", cmd: "dl-remove", text: xbT("downloads.remove") },
  ];
  const KNOWN = new Set(Object.keys(STATES).concat(["failed"]));

  const str = (v) => (typeof v === "string" ? v : "");
  const count = (v) => (Number.isSafeInteger(v) && v >= 0 ? v : 0);
  const visible = () => !page.hidden;

  function el(tag, cls, text) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  /** A size in the units of the language's table, one decimal at most. */
  function size(n) {
    const nf = new Intl.NumberFormat(xbT("meta.date-locale"), { maximumFractionDigits: 1 });
    if (n < 1024) return xbT("downloads.size.b", { n: nf.format(n) });
    if (n < 1024 * 1024) return xbT("downloads.size.kb", { n: nf.format(n / 1024) });
    if (n < 1024 * 1024 * 1024) return xbT("downloads.size.mb", { n: nf.format(n / (1024 * 1024)) });
    return xbT("downloads.size.gb", { n: nf.format(n / (1024 * 1024 * 1024)) });
  }

  /** "12 MB / 40 MB", or the part that is known. */
  function amount(x) {
    if (x.state === "done") return x.total > 0 ? size(x.total) : x.received > 0 ? size(x.received) : "";
    if (x.total > 0) return xbT("downloads.progress", { done: size(x.received), total: size(x.total) });
    return x.received > 0 ? size(x.received) : "";
  }

  const percent = (x) => (x.total > 0 ? Math.min(100, Math.floor((x.received * 100) / x.total)) : 0);
  const hasBar = (x) => ["running", "paused", "held", "decide"].includes(x.state);
  const stateText = (x) => (x.state === "failed" ? WHY[x.why] || WHY.other : STATES[x.state]);

  /** The second line: the site, and how much there is. */
  const meta = (x) => [x.host, amount(x)].filter(Boolean).join(" · ");

  function bar(x) {
    const p = el("progress", "meter w-full");
    p.max = 100;
    // No value: the size is not known, so the bar only says that it runs.
    if (x.total > 0) p.value = percent(x);
    p.setAttribute("aria-label", xbT("downloads.progress-label", { name: x.name }));
    return p;
  }

  function row(x) {
    const li = el("li", "flex flex-col gap-1.5 border-b border-line px-4 py-3 outline-none last:border-b-0");
    li.dataset.id = String(x.id);
    li.tabIndex = -1;
    li.setAttribute("aria-label", x.name);

    const top = el("div", "flex items-baseline gap-3");
    top.append(el("span", "min-w-0 flex-1 truncate font-semibold leading-snug", x.name));
    const bad = x.state === "failed" && x.why !== "cancelled";
    const state = el("span", "shrink-0 text-[12px] " + (bad || x.state === "held" ? "text-danger" : "text-muted"), stateText(x));
    state.dataset.part = "state";
    top.append(state);
    li.append(top);

    const sub = el("p", "truncate text-[12px] leading-snug text-muted", meta(x));
    sub.dataset.part = "meta";
    li.append(sub);
    if (hasBar(x)) {
      const b = bar(x);
      b.dataset.part = "bar";
      li.append(b);
    }

    const actions = el("div", "flex flex-wrap items-center gap-2 pt-0.5");
    for (const b of BUTTONS) {
      if (x[b.flag] !== true) continue;
      const btn = el("button", "btn btn-secondary", b.text);
      btn.type = "button";
      btn.dataset.ctl = b.flag;
      btn.setAttribute("aria-label", xbT("downloads.action", { action: b.text, name: x.name }));
      btn.addEventListener("click", () => send(b.bare ? b.cmd : `${b.cmd}:${x.id}`));
      actions.append(btn);
    }
    if (actions.childElementCount) li.append(actions);
    return li;
  }

  /** What makes a row another row, apart from how far it has got. */
  const shape = (x) => JSON.stringify({ ...x, received: 0, total: x.total > 0 });

  /** The same row, a little further on: the numbers change in place, so a
      button that has the keyboard keeps it. */
  function advance(li, x) {
    const m = li.querySelector('[data-part="meta"]');
    if (m && m.textContent !== meta(x)) m.textContent = meta(x);
    const p = li.querySelector('[data-part="bar"]');
    if (p && x.total > 0) p.value = percent(x);
  }

  let items = [];

  function clean(data) {
    const d = data && typeof data === "object" ? data : {};
    const out = [];
    for (const x of Array.isArray(d.rows) ? d.rows : []) {
      if (!x || typeof x !== "object" || !Number.isSafeInteger(x.id) || x.id < 0) continue;
      const state = str(x.state);
      if (!KNOWN.has(state)) continue;
      const r = {
        id: x.id,
        name: str(x.name),
        host: str(x.host),
        state,
        why: str(x.why),
        received: count(x.received),
        total: count(x.total),
      };
      for (const b of BUTTONS) r[b.flag] = x[b.flag] === true;
      out.push(r);
    }
    return out;
  }

  /** Where the keyboard is: a row's number and the button on it (or none). */
  function where() {
    const at = document.activeElement;
    if (!at || !list.contains(at)) return null;
    const li = at.closest("li");
    return li ? { id: li.dataset.id, ctl: at.dataset ? at.dataset.ctl || "" : "", index: [...list.children].indexOf(li) } : null;
  }

  function refocus(was) {
    const rows = [...list.children];
    const li = rows.find((r) => r.dataset.id === was.id);
    if (li) {
      const c = was.ctl && li.querySelector(`[data-ctl="${was.ctl}"]`);
      (c || li.querySelector("button") || li).focus();
      return;
    }
    // The row is gone (removed): the one in its place now, else the title.
    const near = rows[Math.min(was.index, rows.length - 1)];
    if (near) (near.querySelector("button") || near).focus();
    else title.focus();
  }

  function redraw() {
    const was = where();
    const wasClear = document.activeElement === clear;
    const old = new Map([...list.children].map((li) => [li.dataset.id, li]));
    const next = items.map((x) => {
      const sig = shape(x);
      const li = old.get(String(x.id));
      if (li && li.dataset.sig === sig) {
        advance(li, x);
        return li;
      }
      const fresh = row(x);
      fresh.dataset.sig = sig;
      return fresh;
    });
    const keep = new Set(next);
    for (const li of [...list.children]) if (!keep.has(li)) li.remove();
    let at = list.firstElementChild;
    for (const li of next) {
      if (li === at) at = at.nextElementSibling;
      else list.insertBefore(li, at);
    }
    list.hidden = items.length === 0;
    empty.hidden = items.length > 0;
    clear.hidden = !items.some((x) => x.remove);
    if (wasClear && clear.hidden) title.focus();
    else if (was && !(document.activeElement && list.contains(document.activeElement))) refocus(was);
  }

  /** `keep`: an update of the open page (the keyboard stays where it is). */
  function show(data, keep) {
    items = clean(data);
    const d = data && typeof data === "object" ? data : {};
    const note = d.note && typeof d.note === "object" ? d.note : null;
    const say = note && SAY[str(note.code)];
    const said = say ? say(str(note.name)) : "";
    if (status.textContent !== said) status.textContent = said;
    page.hidden = false;
    redraw();
    if (!keep) {
      const first = list.querySelector("button");
      (first || title).focus();
    }
  }

  function hide() {
    page.hidden = true;
    items = [];
    list.replaceChildren();
    status.textContent = "";
  }

  clear.addEventListener("click", () => send("dl-clear"));

  // ↑ and ↓ move between the rows, to the same button where the next row has
  // one; Delete takes the row off the list. Tab and Shift+Tab go button by
  // button, the page's own trap keeps them inside (overlay.js).
  list.addEventListener("keydown", (e) => {
    if (e.ctrlKey || e.altKey || e.metaKey || e.shiftKey || e.isComposing) return;
    const at = document.activeElement;
    const li = at && at.closest("li");
    if (!li) return;
    if (e.key === "Delete") {
      const b = li.querySelector('[data-ctl="remove"]');
      if (b) {
        e.preventDefault();
        b.click();
      }
      return;
    }
    const step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    const rows = [...list.children];
    const to = rows[rows.indexOf(li) + step];
    if (!to) return;
    const ctl = at.dataset && at.dataset.ctl;
    const same = ctl && to.querySelector(`[data-ctl="${ctl}"]`);
    (same || to.querySelector("button") || to).focus();
  });

  // Focus moved elsewhere (the strip, the page): the page closes.
  window.addEventListener("blur", () => {
    if (visible()) send("ov-close");
  });
  document.addEventListener("xb-clear", hide);

  window.xbd = Object.freeze({ show });
})();
