"use strict";
// The reading list's panel in the overlay webview (#reading,
// src/reading_list.rs). Rust sends the rows (xbr.show) and does everything
// (rl-* commands, which name a row by its number): this page draws them and
// keeps the keyboard where the user was across a redraw. Titles and addresses
// are the sites': written as text only, never markup.
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);

  const panel = $("reading");
  const title = $("r-title");
  const add = $("r-add");
  const scroll = $("r-scroll");
  const empty = $("r-empty");
  const status = $("r-status");
  const unread = { part: $("r-unread"), list: $("r-unread-list") };
  const read = { part: $("r-read"), list: $("r-read-list") };

  /** The drawing the rows are of (Rust ignores a row of another one). */
  let serial = 0;

  const str = (v) => (typeof v === "string" ? v : "");

  function el(tag, cls, text) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text) e.textContent = text;
    return e;
  }

  const open = (i, tab) => send(`rl-open:${serial}:${i}:${tab ? "t" : "s"}`);

  function opener(x, i) {
    const b = el("button", "flex min-w-0 flex-1 items-center gap-3 py-1.5 pl-4 text-left focus-visible:bg-hover focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent");
    b.type = "button";
    b.dataset.ctl = "open";
    b.title = str(x.u);
    const text = el("span", "flex min-w-0 flex-col gap-1");
    text.append(el("span", "truncate", str(x.t) || str(x.u)));
    if (str(x.t)) text.append(el("span", "truncate text-muted text-[12px]", str(x.u)));
    b.append(xbo.siteIcon(x), text);
    // Ctrl+click, the middle button and Ctrl+Enter: a new tab, as on a bookmark.
    b.addEventListener("click", (e) => open(i, e.ctrlKey));
    b.addEventListener("auxclick", (e) => {
      if (e.button !== 1) return;
      e.preventDefault();
      open(i, true);
    });
    b.addEventListener("keydown", (e) => {
      if (e.isComposing || e.repeat || e.key !== "Enter" || !e.ctrlKey) return;
      e.preventDefault();
      open(i, true);
    });
    return b;
  }

  function marker(x, i, name) {
    const b = el("button", "row-btn hover:text-ink", x.r === true ? "↺" : "✓");
    b.type = "button";
    b.dataset.ctl = "mark";
    b.title = x.r === true ? xbT("reading.mark-unread") : xbT("reading.mark-read");
    b.setAttribute("aria-label", x.r === true ? xbT("reading.mark-unread-label", { name }) : xbT("reading.mark-read-label", { name }));
    b.addEventListener("click", () => send(`rl-mark:${serial}:${i}`));
    return b;
  }

  function row(x, i) {
    const li = el("li", "group flex items-center gap-1 pr-3 hover:bg-hover");
    const name = str(x.t) || str(x.u);
    const remove = xbo.removeButton(`rl-remove:${serial}:${i}`, name, xbT("reading.remove-label", { name }), xbT("reading.remove"));
    remove.dataset.ctl = "remove";
    li.append(opener(x, i), marker(x, i, name), remove);
    return li;
  }

  const rows = () => [...scroll.querySelectorAll("li")];

  /** Where the keyboard is: a row's place and which of its buttons. */
  function where() {
    const li = document.activeElement && document.activeElement.closest("#r-scroll li");
    return li ? { at: rows().indexOf(li), ctl: document.activeElement.dataset.ctl } : null;
  }

  /** The same button of the row now in place `at`, else of the last one. */
  function focusRow(at, ctl) {
    const all = rows();
    const li = all[Math.min(at, all.length - 1)];
    (li ? li.querySelector(`[data-ctl="${ctl}"]`) : title).focus();
  }

  // `view` is { serial, rows, add, full } (PanelView), the unread rows first.
  // `keep`: an update of the open panel.
  function show(view, keep) {
    if (!view) return;
    const was = keep ? where() : null;
    serial = Number.isSafeInteger(view.serial) ? view.serial : 0;
    const items = (Array.isArray(view.rows) ? view.rows : []).filter((x) => x && typeof x === "object");
    const drawn = items.map(row);
    for (const [part, isRead] of [[unread, false], [read, true]]) {
      const mine = drawn.filter((_, i) => (items[i].r === true) === isRead);
      part.list.replaceChildren(...mine);
      part.part.hidden = mine.length === 0;
    }
    scroll.hidden = items.length === 0;
    empty.hidden = items.length > 0;
    const added = document.activeElement === add;
    add.disabled = view.add !== true;
    const said = view.full === true ? xbT("reading.full") : "";
    if (status.textContent !== said) status.textContent = said;
    panel.hidden = false;
    if (was) {
      focusRow(was.at, was.ctl);
    } else if (!keep) {
      scroll.scrollTop = 0;
      focusRow(0, "open");
    } else if (added && add.disabled) {
      // The page just added is on top.
      scroll.scrollTop = 0;
      focusRow(0, "open");
    }
  }

  add.addEventListener("click", () => send("rl-add"));

  // ↑ and ↓ go to the same button of the next row, Home and End to the first
  // and the last one.
  scroll.addEventListener("keydown", (e) => {
    // A held Enter repeats as presses: they would act on the next row too.
    if (e.repeat && e.key === "Enter") return e.preventDefault();
    if (e.isComposing || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
    const was = where();
    if (!was) return;
    const to = { ArrowDown: was.at + 1, ArrowUp: Math.max(was.at - 1, 0), Home: 0, End: rows().length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    focusRow(to, was.ctl);
  });

  // Focus moved elsewhere (the strip, the page): the panel closes.
  window.addEventListener("blur", () => {
    if (!panel.hidden) send("ov-close");
  });
  document.addEventListener("xb-clear", () => {
    panel.hidden = true;
    unread.list.replaceChildren();
    read.list.replaceChildren();
    status.textContent = "";
  });

  window.xbr = Object.freeze({ show });
})();
