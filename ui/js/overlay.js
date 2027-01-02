"use strict";
// The overlay webview: address-bar suggestions, the history list and the
// question before another application is started. Rust
// decides what is shown and where (xbo.*); this page draws it and reports
// picks and keys. Addresses and titles are untrusted: textContent only.
// A suggestion row's icon is an <img> of a PNG data URL Rust checked, or a
// glyph built here with createElementNS; nothing is put in as markup.
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);

  const suggestList = $("suggest");
  const panel = $("history");
  const search = $("h-search");
  const list = $("h-list");
  /** The scroll area of both lists, and the "Recently closed" block in it. */
  const scroll = $("h-scroll");
  const closedBlock = $("h-closed");
  const closedList = $("h-closed-list");
  const visitsTitle = $("h-visits-title");
  const empty = $("h-empty");
  const more = $("h-more");
  const actions = $("h-actions");
  const confirmRow = $("h-confirm");
  const confirmText = $("h-confirm-text");
  const status = $("h-status");
  const question = $("launch");
  const closeBox = $("close-ask");
  const questionUri = $("l-uri");
  const questionOpen = $("l-open");
  const questionCancel = $("l-cancel");
  const questionFailed = $("l-failed");
  // The sentence holds the page's origin and the address's scheme, in the
  // order the language puts them: built once from its text, the two spans kept.
  const questionPart = (id) => {
    const span = document.createElement("span");
    span.id = id;
    span.className = "break-all font-semibold";
    return span;
  };
  $("l-desc").replaceChildren(...xbT.nodes("launch.desc", { origin: questionPart("l-origin"), scheme: questionPart("l-scheme") }));
  let questionTimer = 0;
  let guardTimer = 0;
  /** The question's wait (Rust's, plus a margin for the message to get
      there), and when the current one ends (performance.now()). */
  let guardMs = 600;
  let guardUntil = 0;
  /** The last press on "Open" since its last click: "ok", "early" or "". */
  let openPress = "";

  /** "none", "suggest", "history" or "launch". */
  let mode = "none";
  /** The history list's generation (Rust ignores picks naming another one). */
  let gen = 0;
  /** The command the confirm row's "Delete" sends. */
  let confirming = null;

  const str = (v) => (typeof v === "string" ? v : "");
  const num = (v) => (Number.isSafeInteger(v) && v >= 0 ? v : 0);

  function el(tag, cls, text) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text) e.textContent = text;
    return e;
  }

  function when(ts) {
    const d = new Date(num(ts) * 1000);
    return Number.isNaN(d.getTime()) ? "" : d.toLocaleString(xbT("meta.date-locale"), { dateStyle: "short", timeStyle: "short" });
  }

  const SVG_NS = "http://www.w3.org/2000/svg";
  /** The only kind of image a suggestion row shows (Rust checks it too). */
  const PNG_PREFIX = "data:image/png;base64,";
  /** An icon is at most 16 KiB of PNG, which is under 22 K characters of base64. */
  const MAX_ICON_CHARS = 24000;

  /** A 16 px line glyph from fixed path data (nothing from the page). */
  function glyph(...paths) {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.2");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("class", "mr-1 size-4 shrink-0 text-muted");
    for (const d of paths) {
      const path = document.createElementNS(SVG_NS, "path");
      path.setAttribute("d", d);
      svg.append(path);
    }
    return svg;
  }

  /** What a site without an icon of its own shows: a page with a folded corner. */
  const pageGlyph = () => glyph("M4 1.5h5l3.5 3.5v9H4z", "M9 1.5V5h3.5");
  /** The search row's magnifier. */
  const searchGlyph = () => glyph("M7 2.5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9z", "M10.3 10.3l3.2 3.2");

  /** The row's icon: the site's own (a PNG data URL from Rust), else the page glyph. */
  function siteIcon(it) {
    const src = str(it && it.i);
    if (!src.startsWith(PNG_PREFIX) || src.length > MAX_ICON_CHARS) return pageGlyph();
    const img = document.createElement("img");
    img.className = "mr-1 size-4 shrink-0 object-contain";
    img.alt = "";
    img.setAttribute("aria-hidden", "true");
    // An image that does not decode leaves the glyph, not a broken picture.
    img.addEventListener("error", () => img.replaceWith(pageGlyph()));
    img.src = src;
    return img;
  }

  /** The search row's text, per engine (a key is always a literal; none is built from data). */
  const SEARCH_TEXT = {
    duckduckgo: (text) => xbT("suggest.search-duckduckgo", { text }),
    google: (text) => xbT("suggest.search-google", { text }),
    bing: (text) => xbT("suggest.search-bing", { text }),
    // The name is what the user typed in the settings: text only, like the rest.
    custom: (text, name) => xbT("suggest.search-custom", { text, name }),
  };

  /** Picks row `i`; `tab`: into a new tab behind the one shown. */
  const openRow = (gen, i, tab) => send(`ov-open:${gen}:${i}:${tab ? "t" : "s"}`);

  function suggestRow(gen, i) {
    const row = el("li", "flex h-[30px] items-center gap-2 px-3 hover:bg-hover data-[sel]:bg-hover data-[sel]:outline-2 data-[sel]:-outline-offset-2 data-[sel]:outline-accent");
    row.setAttribute("role", "option");
    row.setAttribute("aria-selected", "false");
    // The address input keeps focus: a pick is reported on press.
    row.addEventListener("mousedown", (e) => {
      // The left button, or the middle one for a new tab.
      if (e.button !== 0 && e.button !== 1) return;
      e.preventDefault();
      openRow(gen, i, e.button === 1 || e.ctrlKey);
    });
    return row;
  }

  function suggest(data) {
    mode = "suggest";
    hideQuestion();
    panel.hidden = true;
    suggestList.hidden = false;
    const gen = num(data && data.serial);
    const items = Array.isArray(data && data.items) ? data.items : [];
    const rows = items.map((it, i) => {
      const row = suggestRow(gen, i);
      const url = str(it && it.u);
      const title = str(it && it.t);
      row.append(el("span", "min-w-0 shrink truncate", url));
      if (title) row.append(el("span", "min-w-0 flex-1 truncate text-muted", "– " + title));
      // An open tab: picking the row switches to it instead of loading.
      if (it && it.s === true) row.append(el("span", "ml-auto shrink-0 text-accent-text", xbT("suggest.switch")));
      if (window.xbBm) xbBm.mark(row, it);
      row.prepend(siteIcon(it));
      return row;
    });
    // The last row searches for the typed text with the chosen engine.
    const search = data && data.search && typeof data.search === "object" ? data.search : null;
    if (search) {
      const row = suggestRow(gen, items.length);
      row.setAttribute("data-search", "");
      const text = str(search.t);
      const label = Object.hasOwn(SEARCH_TEXT, search.e) ? SEARCH_TEXT[search.e](text, str(search.n)) : xbT("suggest.search-status", { text });
      row.append(searchGlyph(), el("span", "min-w-0 flex-1 truncate", label));
      rows.push(row);
    }
    suggestList.replaceChildren(...rows);
  }

  function select(i) {
    [...suggestList.children].forEach((row, j) => {
      row.toggleAttribute("data-sel", j === i);
      row.setAttribute("aria-selected", String(j === i));
    });
  }

  function hideConfirm() {
    confirming = null;
    confirmRow.hidden = true;
    actions.hidden = false;
  }

  function askConfirm(text, cmd) {
    confirming = cmd;
    confirmText.textContent = text;
    actions.hidden = true;
    confirmRow.hidden = false;
    $("h-no").focus();
  }

  /** The rows' buttons, top to bottom: the recently closed tabs, then the visits. */
  const openers = () => [...scroll.querySelectorAll("button[data-open]")];

  /** A row's button: the page's title over its address, after `lead`. */
  function openButton(lead, url, title) {
    const open = el("button", "flex min-w-0 flex-1 items-center gap-3 py-1.5 pl-4 text-left focus-visible:bg-hover focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent");
    open.type = "button";
    open.setAttribute("data-open", "");
    open.title = url;
    const text = el("span", "flex min-w-0 flex-col gap-1");
    text.append(el("span", "truncate", title || url));
    if (title) text.append(el("span", "truncate text-muted text-[12px]", url));
    open.append(lead, text);
    return open;
  }

  /** A row's ×, named `label` for the row called `name`: the first click arms
      it, the second one sends `cmd`. */
  function removeButton(cmd, name, label, tip) {
    const del = el("button", "row-btn", "×");
    del.type = "button";
    del.title = tip;
    del.setAttribute("aria-label", label);
    del.addEventListener("click", () => {
      if (del.hasAttribute("data-armed")) {
        send(cmd);
      } else {
        del.setAttribute("data-armed", "");
        del.textContent = xbT("common.delete-armed");
        // The name says what the visible "Delete?" asks, and for which row.
        del.setAttribute("aria-label", xbT("common.delete-armed-label", { name }));
      }
    });
    del.addEventListener("blur", () => {
      del.removeAttribute("data-armed");
      del.textContent = "×";
      del.setAttribute("aria-label", label);
    });
    return del;
  }

  /** The words of a row that brings back more than one tab: what it says, and
      what its two buttons are called. Each names its key in the call itself:
      i18n.rs checks the places there. */
  const tabsRow = {
    many: (n) => xbT("history.closed-tabs", { n }),
    reopen: (n, name) => xbT("history.reopen-tabs", { n, name }),
    forget: (n, name) => xbT("history.row-forget-tabs", { n, name }),
  };
  const windowRow = {
    many: (n) => xbT.plural("history.closed-window", n),
    reopen: (n, name) => xbT.plural("history.reopen-window", n, { name }),
    forget: (n, name) => xbT.plural("history.row-forget-window", n, { name }),
  };

  /** A recently closed tab; several closed together (`n` of them, named by
      the first); or a closed window (`w`, `n` tabs, named by its shown one).
      A click brings the entry back as Ctrl+Shift+T would, its × forgets it. */
  function closedRow(it, gen, i) {
    const row = el("li", "group flex items-center gap-1 pr-3 hover:bg-hover");
    const url = str(it && it.u);
    const title = str(it && it.t);
    const n = num(it && it.n);
    const words = it && it.w === true ? windowRow : n > 1 ? tabsRow : null;
    const many = words ? words.many(n) : "";
    const open = many ? openButton(siteIcon(it), title || url, many) : openButton(siteIcon(it), url, title);
    // Its container is said in words, on the row and in the buttons' names.
    const c = Array.isArray(it && it.c) ? it.c : null;
    const container = c ? str(c[0]) : "";
    const page = title || url;
    const name = c ? xbT("history.name-in-container", { name: page, container }) : page;
    if (c) {
      const mark = el("span", "ctn-mark flex h-6 max-w-32 shrink-0 items-center rounded-md px-2 text-[11px] font-semibold");
      mark.dataset.color = str(c[1]);
      mark.append(el("span", "truncate", container));
      open.append(mark);
    }
    open.setAttribute("aria-label", words ? words.reopen(n, name) : xbT("history.reopen", { name }));
    open.addEventListener("click", () => send(`ov-reopen:${gen}:${i}`));
    const label = words ? words.forget(n, name) : xbT("history.row-forget", { name });
    // Asked about by name, the shown tab's and how many go with it.
    const asked = many ? `${name} (${many})` : name;
    const forget = removeButton(`ov-forget:${gen}:${i}`, asked, label, xbT("history.row-forget.tip"));
    row.append(open, forget);
    return row;
  }

  function historyRow(it, gen, i) {
    const row = el("li", "group flex items-center gap-1 pr-3 hover:bg-hover");
    const url = str(it && it.u);
    const title = str(it && it.t);
    const open = openButton(el("span", "w-28 shrink-0 text-muted tabular-nums", when(it && it.ts)), url, title);
    open.addEventListener("click", (e) => openRow(gen, i, e.ctrlKey));
    // Middle click and Ctrl+Enter: a new tab, as on a bookmark.
    open.addEventListener("auxclick", (e) => {
      if (e.button !== 1) return;
      e.preventDefault();
      openRow(gen, i, true);
    });
    open.addEventListener("keydown", (e) => {
      if (e.isComposing || e.repeat || e.key !== "Enter" || !e.ctrlKey) return;
      e.preventDefault();
      openRow(gen, i, true);
    });
    const name = title || url;
    const del = removeButton(`ov-delete:${gen}:${i}`, name, xbT("history.row-delete", { name }), xbT("history.row-delete.tip"));
    row.append(open, del);
    return row;
  }

  /** The history list; `keep`: an update of the open list (keep search, focus). */
  function history(data, keep) {
    mode = "history";
    hideQuestion();
    suggestList.hidden = true;
    panel.hidden = false;
    gen = num(data && data.serial);
    const items = Array.isArray(data && data.items) ? data.items : [];
    const closed = Array.isArray(data && data.closed) ? data.closed : [];
    const total = num(data && data.total);
    const filter = str(data && data.filter);
    // "Clear browsing data" is the normal profile's: a private window has no
    // button for it (Rust refuses it too).
    $("h-clear").hidden = !!data && data.private === true;
    if (!keep) {
      search.value = filter;
      hideConfirm();
      status.textContent = "";
    }
    // Where the focus was, in rows of which list: a deleted row takes its
    // button with it.
    const li = keep && document.activeElement ? document.activeElement.closest("li") : null;
    const from = li && li.parentElement;
    const had = from === list || from === closedList ? [...from.children].indexOf(li) : -1;
    closedList.replaceChildren(...closed.map((it, i) => closedRow(it, gen, i)));
    closedBlock.hidden = closed.length === 0;
    list.replaceChildren(...items.map((it, i) => historyRow(it, gen, i)));
    list.hidden = items.length === 0;
    visitsTitle.hidden = closed.length === 0 || items.length === 0;
    // Without visits the area is as tall as its rows, and "No history" has the rest.
    scroll.classList.toggle("flex-1", items.length > 0);
    empty.hidden = items.length > 0;
    // The two lines are a live region: set only when they change, so a
    // redraw is not read out again.
    say(empty, filter ? xbT("history.empty-filtered") : xbT("history.empty"));
    more.hidden = total <= items.length;
    say(more, xbT("history.more", { shown: items.length, total }));
    if (!keep) {
      scroll.scrollTop = 0;
      search.focus();
    } else if (had >= 0 && (!document.activeElement || document.activeElement === document.body)) {
      // The focus was on a row that is gone: the one now in its place, else
      // the search. A focus that was elsewhere is left alone.
      const rows = [...from.querySelectorAll("button[data-open]")];
      (rows[Math.min(had, rows.length - 1)] || search).focus();
    }
  }

  function say(node, text) {
    if (node.textContent !== text) node.textContent = text;
  }

  function hideQuestion() {
    clearTimeout(questionTimer);
    clearTimeout(guardTimer);
    question.hidden = true;
    questionUri.textContent = "";
    questionOpen.setAttribute("aria-disabled", "true");
    guardUntil = 0;
    openPress = "";
    questionOpen.hidden = false;
    questionFailed.hidden = true;
    questionCancel.textContent = xbT("common.cancel");
  }

  /** "Open" counts only after a pause of `guardMs` from now. Shown as off,
      but never `disabled`: a disabled button gets no click, and the presses
      it swallowed would never restart the wait. */
  function holdOpen() {
    clearTimeout(guardTimer);
    guardUntil = performance.now() + guardMs;
    questionOpen.setAttribute("aria-disabled", "true");
    guardTimer = setTimeout(() => questionOpen.removeAttribute("aria-disabled"), guardMs);
  }

  /** "Open" waits for `ms`: a click aimed at the page a moment ago must not
      land on it. Rust measures the same wait itself and restarts it
      (calling this again) when an answer comes too early. */
  function launchGuard(ms) {
    if (mode !== "launch") return;
    guardMs = (num(ms) || 500) + 100;
    holdOpen();
  }

  /** A press inside the question (a mouse button, Enter or Space), like
      Chromium's InputEventActivationProtector: every press starts the wait
      again, and one that comes before the wait is over is told to Rust,
      which starts its own again too. A page that makes the user click one
      spot fast, where "Open" will appear, never gets it pressed: "Open" counts
      only after a pause. */
  function pressed(e) {
    if (mode !== "launch" || questionOpen.hidden) return;
    const early = performance.now() < guardUntil;
    openPress = questionOpen.contains(e.target) ? (early ? "early" : "ok") : "";
    holdOpen();
    if (early) send("launch-press");
  }

  /** The application was not started: say so, and leave only "Close". */
  function launchFailed() {
    if (mode !== "launch") return;
    clearTimeout(guardTimer);
    questionOpen.setAttribute("aria-disabled", "true");
    questionOpen.hidden = true;
    questionFailed.hidden = false;
    questionCancel.textContent = xbT("common.close");
    questionCancel.focus();
  }

  /** The question before another application is started. The answer names
      nothing: Rust opens the address it holds, not one this page sends. */
  function launch(data) {
    clear();
    mode = "launch";
    $("l-scheme").textContent = str(data && data.scheme);
    $("l-origin").textContent = str(data && data.origin) || xbT("launch.unknown-page");
    questionUri.textContent = str(data && data.uri);
    question.hidden = false;
    questionUri.scrollTop = 0;
    questionCancel.focus();
    launchGuard(data && data.guard);
    questionTimer = setTimeout(() => send("launch-cancel"), num(data && data.ms) || 60000);
  }

  /** The question before tabs are lost (close_ask.rs). The page only words
      it; Rust holds what closes. */
  function closeAsk(data) {
    clear();
    mode = "close-ask";
    const tabs = num(data && data.tabs);
    let title;
    let body;
    let yes;
    if (data && data.kind === "quit") {
      title = xbT("close-ask.quit.title");
      body = xbT.plural("close-ask.quit.body", tabs);
      yes = xbT("close-ask.quit");
    } else if (data && data.kind === "update") {
      title = xbT("close-ask.update.title");
      body = xbT.plural("close-ask.quit.body", tabs);
      yes = xbT("common.update");
    } else if (data && data.kind === "group") {
      title = xbT("close-ask.group.title");
      body = xbT.plural("close-ask.group.body", tabs);
      yes = xbT("common.close");
    } else if (data && data.kind === "space") {
      title = xbT("close-ask.space.title");
      body = xbT.plural("close-ask.space.body", tabs);
      yes = xbT("common.delete");
    } else if (data && data.kind === "tabs") {
      title = xbT("close-ask.tabs.title");
      body = xbT.plural("close-ask.tabs.body", tabs);
      yes = xbT("common.close");
    } else {
      title = xbT("close-ask.window.title");
      body = xbT.plural("close-ask.window.body", tabs);
      yes = xbT("common.close");
    }
    $("ca-title").textContent = title;
    $("ca-body").textContent = body;
    $("ca-private").textContent = data && data.private === true ? xbT("close-ask.private") : "";
    $("ca-yes").textContent = yes;
    $("ca-never").checked = false;
    closeBox.hidden = false;
    $("ca-no").focus();
    // Told that it is on screen: a question that never is does not hold the
    // window open (close_ask.rs).
    send("ask-shown");
  }

  function clear() {
    mode = "none";
    closeBox.hidden = true;
    hideQuestion();
    hideConfirm();
    suggestList.replaceChildren();
    list.replaceChildren();
    closedList.replaceChildren();
    suggestList.hidden = true;
    panel.hidden = true;
    // The menu and the other pages (menu.js, ...) hide too.
    document.dispatchEvent(new Event("xb-clear"));
  }

  function cleared(ok) {
    status.textContent = ok ? xbT("browsing-data.cleared") : xbT("browsing-data.cleared-partly");
  }

  function deleted(ok) {
    status.textContent = ok ? xbT("history.deleted") : xbT("history.delete-failed");
  }

  search.addEventListener("input", () => send("ov-filter:" + search.value));
  // A held Enter repeats as presses. On a row, after its × has removed it, they
  // would land on the next row and open that one.
  scroll.addEventListener("keydown", (e) => {
    if (e.repeat && e.key === "Enter") e.preventDefault();
  });
  $("h-delete-all").addEventListener("click", () => askConfirm(xbT("history.confirm-delete-all"), "ov-delete-all"));
  $("h-clear").addEventListener("click", () =>
    askConfirm(xbT("browsing-data.confirm"), "ov-clear-data"),
  );
  $("h-yes").addEventListener("click", () => {
    const cmd = confirming;
    hideConfirm();
    if (!cmd) return;
    // Either way Rust says how it went, once it knows.
    status.textContent = xbT("browsing-data.clearing");
    send(cmd);
    search.focus();
  });
  $("h-no").addEventListener("click", () => {
    hideConfirm();
    search.focus();
  });

  // The lists by keys, as the bookmarks' (bookmarks.js): ↓ from the search to
  // the first row, ↑/↓, Home and End through the rows of both lists, Enter in
  // the search opens the first visit (never a closed tab).
  search.addEventListener("keydown", (e) => {
    if (e.isComposing) return;
    if (e.key === "Enter") {
      e.preventDefault();
      // Not a repeat: the focus lands here when the last row under an × goes.
      if (!e.repeat && list.querySelector("button[data-open]")) openRow(gen, 0, e.ctrlKey);
    } else if (e.key === "ArrowDown") {
      const first = openers()[0];
      if (first) {
        e.preventDefault();
        first.focus();
      }
    }
  });
  scroll.addEventListener("keydown", (e) => {
    const t = e.target;
    if (e.isComposing || !(t instanceof HTMLButtonElement) || !t.hasAttribute("data-open")) return;
    const all = openers();
    const at = all.indexOf(t);
    let to = null;
    if (e.key === "ArrowDown") to = all[at + 1];
    else if (e.key === "ArrowUp") to = at > 0 ? all[at - 1] : search;
    else if (e.key === "Home") to = all[0];
    else if (e.key === "End") to = all[all.length - 1];
    if (to) {
      e.preventDefault();
      to.focus();
    }
  });

  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || e.isComposing) return;
    e.preventDefault();
    if (confirming) {
      hideConfirm();
      search.focus();
    } else {
      send("ov-esc");
    }
  });
  // The list closes once focus goes elsewhere (the strip or the page).
  window.addEventListener("blur", () => {
    if (mode === "history") send("ov-close");
    // The question waits a moment before it takes that for "no": showing it
    // again can take the keyboard away and give it straight back.
    if (mode === "launch") setTimeout(() => mode === "launch" && !document.hasFocus() && send("launch-cancel"), 100);
  });
  // Presses are looked at before anything inside the question gets them.
  document.addEventListener("pointerdown", pressed, true);
  document.addEventListener("keydown", (e) => (e.key === "Enter" || e.key === " ") && pressed(e), true);
  // A click counts if the press it came from was not early; one with no
  // press before it (a screen reader's), if the wait is over now.
  questionOpen.addEventListener("click", () => {
    const press = openPress;
    openPress = "";
    if (press === "early" || (!press && performance.now() < guardUntil)) return;
    send("launch-open");
  });
  questionCancel.addEventListener("click", () => send("launch-cancel"));
  $("ca-yes").addEventListener("click", () => send($("ca-never").checked ? "ask-close-never" : "ask-close"));
  $("ca-no").addEventListener("click", () => send("ask-cancel"));
  // No browser menu or text drags in the overlay.
  document.addEventListener("mousedown", (e) => {
    if (e.button === 1) e.preventDefault();
  });

  // Tab inside a panel wraps instead of leaving it: leaving by Tab would
  // blur the window, which closes the page. Only the step that would leave is
  // taken over; everywhere else Tab goes where the browser sends it.
  const TRAPPED = ["history", "bm-edit", "bm-list", "reading", "extensions", "site", "downloads", "close-ask", "group-menu", "customize"].map($);
  const TAB_STOPS = "a[href], button, input, select, textarea, [tabindex]";
  const stops = (panel) =>
    [...panel.querySelectorAll(TAB_STOPS)].filter((e) => {
      if (e.disabled || e.tabIndex < 0 || e.getClientRects().length === 0) return false;
      if (e.type !== "radio" || e.checked) return true;
      // A radio group is one stop: its checked button, else its first.
      const group = [...panel.querySelectorAll(`input[type="radio"][name="${CSS.escape(e.name)}"]`)];
      return !group.some((r) => r.checked) && group[0] === e;
    });
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Tab" || e.ctrlKey || e.altKey || e.metaKey || e.isComposing || e.defaultPrevented) return;
    const panel = TRAPPED.find((p) => p && !p.hidden);
    const at = document.activeElement;
    if (!panel || !at || !panel.contains(at)) return;
    const all = stops(panel);
    if (!all.length) return;
    // The stops after (or before) where the focus is: it may be on a row or a
    // title that is not a stop itself.
    const after = (s) => s !== at && (at.compareDocumentPosition(s) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
    const before = (s) => s !== at && (at.compareDocumentPosition(s) & Node.DOCUMENT_POSITION_PRECEDING) !== 0;
    if (e.shiftKey ? !all.some(before) : !all.some(after)) {
      e.preventDefault();
      (e.shiftKey ? all.at(-1) : all[0]).focus();
    }
  });

  // The page's title is the panel on show (the window's name for a screen
  // reader), from the panel's own heading or label; none is up: it is left as
  // the page has it.
  const baseTitle = document.title;
  const panels = [...document.querySelectorAll("body > [aria-labelledby], body > [aria-label]")];
  const nameOf = (p) => {
    const ref = p.getAttribute("aria-labelledby");
    const text = ref ? (document.getElementById(ref.split(" ")[0]) || {}).textContent : p.getAttribute("aria-label");
    return (text || "").trim();
  };
  function retitle() {
    const up = panels.find((p) => !p.hidden && nameOf(p));
    const title = up ? nameOf(up) : baseTitle;
    if (document.title !== title) document.title = title;
  }
  const titles = new MutationObserver(retitle);
  titles.observe(document.body, { subtree: true, attributes: true, attributeFilter: ["hidden"] });
  for (const p of panels) {
    const head = p.hasAttribute("aria-labelledby") && document.getElementById(p.getAttribute("aria-labelledby").split(" ")[0]);
    if (head) titles.observe(head, { subtree: true, childList: true, characterData: true });
  }

  // (`siteIcon` and `removeButton` are for the reading list's rows, reading.js.)
  window.xbo = Object.freeze({ suggest, select, history, launch, launchGuard, launchFailed, closeAsk, clear, cleared, deleted, siteIcon, removeButton });
  // Ready once every script of the page has run (they are deferred, and this
  // one is not the last): Rust then draws what was waiting with the other
  // scripts' calls (`xbs.show`, `xbm.show`, ...), which must exist by then.
  document.addEventListener("DOMContentLoaded", () => send("ov-ready"), { once: true });
})();
