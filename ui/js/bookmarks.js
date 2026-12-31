"use strict";
// Bookmarks, both halves (Rust decides everything; see bookmarks.rs):
// - the UI page: the star in the address box (xbBm.star) and its position;
// - the overlay page: the editor, the list and the menu of an item of the
//   bookmarks bar (xbBm.editor, xbBm.list, xbBm.menu).
// The same file is loaded by both pages and does only what its page has
// elements for. Addresses and titles are untrusted: textContent / value only.
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);
  const str = (v) => (typeof v === "string" ? v : "");
  const num = (v) => (Number.isSafeInteger(v) && v >= 0 ? v : 0);

  function el(tag, cls, text) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text) e.textContent = text;
    return e;
  }

  // ------------------------------------------------------------ UI page

  const starBtn = $("bm-star");
  let anchor = "";

  /** `can`: this page can be bookmarked; `on`: it is. */
  function star(can, on) {
    if (!starBtn) return;
    starBtn.disabled = !can;
    starBtn.setAttribute("aria-pressed", String(!!(can && on)));
    ui.setTip(starBtn, can && on ? xbT("strip.bookmark.tip-edit") : xbT("strip.bookmark.tip"));
  }

  /** The star's left edge and width, as Rust places the editor under it. */
  function edge() {
    const r = starBtn.getBoundingClientRect();
    return `${Math.max(0, Math.round(r.left))}:${Math.max(0, Math.round(r.width))}`;
  }

  if (starBtn) {
    // A press while the editor is open is a "close it" press: the editor
    // loses focus and closes before the click lands, and Rust needs to know
    // the click belongs to that press so it does not open the editor again.
    starBtn.addEventListener("pointerdown", (e) => {
      if (e.button === 0) send("bm-star-press");
    });
    starBtn.addEventListener("click", () => send("bm-star:" + edge()));
    const report = () => {
      const now = edge();
      if (now === anchor) return;
      anchor = now;
      send("bm-anchor:" + now);
    };
    const box = $("address-box");
    if (box && window.ResizeObserver) new ResizeObserver(report).observe(box);
    window.addEventListener("resize", report);
    // The toolbar's buttons were moved around the address field (core.js).
    window.addEventListener("xb-toolbar", report);
    report();
  }

  // ------------------------------------------------------- overlay page

  const edit = $("bm-edit");
  const panel = $("bm-list");
  const itemMenu = $("bm-menu");
  /** "none", "editor", "list" or "menu". */
  let active = "none";

  /** A star in front of a suggestion row for a bookmarked address. */
  function mark(row, it) {
    if (!it || it.b !== true) return;
    const s = el("span", "shrink-0 text-accent-text", "★");
    s.setAttribute("role", "img");
    s.setAttribute("aria-label", xbT("suggest.bookmarked"));
    row.prepend(s);
  }

  function hide() {
    active = "none";
    if (edit) edit.hidden = true;
    if (panel) panel.hidden = true;
    if (itemMenu) itemMenu.hidden = true;
  }

  if (edit && panel) {
    const title = $("bm-title");
    const search = $("bm-search");
    const rows = $("bm-rows");
    const empty = $("bm-empty");
    const more = $("bm-more");
    const remove = $("bm-remove");
    const done = $("bm-done");
    const note = $("bm-note");
    const heading = $("bm-list-title");
    const foot = $("bm-foot");
    /** Folders above the list's own (a list from the bar): no indent. */
    let base = 0;
    /** The list's generation (Rust ignores picks naming another one). */
    let gen = 0;

    const folderSet = $("bm-folders");
    const folderRows = $("bm-folder-rows");
    const editError = $("bm-edit-error");
    const ask = $("bm-ask");
    const askText = $("bm-ask-text");
    const askName = $("bm-folder-name");
    const askOk = $("bm-ask-ok");
    const askCancel = $("bm-ask-cancel");
    const askError = $("bm-ask-error");
    /** The open question's kind ("new", "rename", "delete"). */
    let asking = "";

    const save = () => send("bm-save:" + title.value);

    const arr = (v) => (Array.isArray(v) ? v : []);
    /** A folder's name; an imported one may have none. */
    const folderName = (n) => str(n) || xbT("bookmarks.folder.unnamed");
    /** The folders above a row or choice, as one line. */
    const where = (p) => arr(p).map(folderName).join(" / ");
    /** 16px a folder level, from `base`. */
    const indent = (node, depth, base) => {
      node.style.paddingLeft = `${base + Math.min(depth, 16) * 16}px`;
    };

    /** A choice of the editor's folder list: a radio button and its name. */
    function choice(it, i, serial, picked) {
      const label = el("label", "flex h-7 cursor-pointer items-center gap-2 rounded-md pr-2 hover:bg-hover");
      const radio = el("input", "shrink-0 accent-accent focus-visible:outline-2 focus-visible:outline-accent");
      radio.type = "radio";
      radio.name = "bm-folder";
      radio.checked = i === picked;
      radio.addEventListener("change", () => send(`bm-folder-pick:${serial}:${i}`));
      const above = arr(it && it.p);
      indent(label, above.length, 4);
      label.append(radio, el("span", "truncate", it ? folderName(it.n) : xbT("bookmarks.folder.top")));
      if (above.length) label.append(el("span", "sr-only", xbT("bookmarks.folder.in", { path: where(above) })));
      return label;
    }

    function editor(data) {
      hide();
      active = "editor";
      edit.hidden = false;
      $("bm-heading").textContent = data && data.added === true ? xbT("bookmarks.added") : xbT("bookmarks.edit");
      const url = str(data && data.url);
      const p = $("bm-url");
      p.textContent = url;
      p.title = url;
      title.value = str(data && data.title);
      say(editError, "");
      const folders = arr(data && data.folders);
      const serial = num(data && data.serial);
      const picked = num(data && data.picked);
      folderSet.hidden = folders.length === 0;
      folderRows.replaceChildren(...(folders.length ? [null, ...folders].map((it, i) => choice(it, i, serial, picked)) : []));
      const chosen = folderRows.querySelector("input:checked");
      if (chosen) chosen.scrollIntoView({ block: "nearest" });
      if (data && data.remove === true) {
        remove.focus();
      } else {
        title.focus();
        title.select();
      }
    }

    done.addEventListener("click", save);
    remove.addEventListener("click", () => send("bm-remove"));
    const saveOnEnter = (e) => {
      if (e.key !== "Enter" || e.isComposing) return;
      e.preventDefault();
      save();
    };
    title.addEventListener("keydown", saveOnEnter);
    folderRows.addEventListener("keydown", saveOnEnter);

    const open = (i, tab) => send(`bm-open:${gen}:${i}:${tab ? "t" : "s"}`);
    const openers = () => [...rows.querySelectorAll("button[data-open]")];
    /** Where the keyboard starts: the search, else the first row (a list
        from the bar has no search), else the list itself. */
    const home = () => (search.hidden ? openers()[0] || panel : search);

    /** A row's delete button: with `arm`, one click arms it and the second
        deletes (as in the history); else Rust asks first. */
    function deleteButton(i, aria, label, tip, arm) {
      const del = el("button", "row-btn", "×");
      del.type = "button";
      del.title = tip;
      del.setAttribute("aria-label", aria);
      del.addEventListener("click", () => {
        if (!arm || del.hasAttribute("data-armed")) {
          send(`bm-delete:${gen}:${i}`);
        } else {
          del.setAttribute("data-armed", "");
          del.textContent = xbT("common.delete-armed");
          // The name says what the visible "Delete?" asks, and for which row.
          del.setAttribute("aria-label", xbT("common.delete-armed-label", { name: label }));
        }
      });
      del.addEventListener("blur", () => {
        del.removeAttribute("data-armed");
        del.textContent = "×";
        del.setAttribute("aria-label", aria);
      });
      return del;
    }

    const ROW = "group flex items-center gap-1 pr-3 hover:bg-hover";
    const OPENER = "flex min-w-0 flex-1 py-1.5 pl-4 text-left focus-visible:bg-hover focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent";

    /** A folder's row. Open or closed shows in the triangle's shape. */
    function folderRow(it, i) {
      const li = el("li", ROW);
      const name = folderName(it.f);
      const above = arr(it.p);
      const btn = el("button", OPENER + " items-center gap-2");
      btn.type = "button";
      btn.setAttribute("data-open", "");
      btn.setAttribute("aria-expanded", String(it.o === true));
      indent(btn, above.length - base, 16);
      const twisty = el("span", "w-3 shrink-0 text-muted", it.o === true ? "▾" : "▸");
      twisty.setAttribute("aria-hidden", "true");
      btn.append(twisty, el("span", "truncate font-medium", name), el("span", "ml-auto shrink-0 text-muted text-[12px]", marks(num(it.n))));
      if (above.length) btn.append(el("span", "sr-only", xbT("bookmarks.folder.in", { path: where(above) })));
      btn.addEventListener("click", () => open(i, false));
      const tool = (glyph, text, command) => {
        const b = el("button", "row-btn hover:text-ink", glyph);
        b.type = "button";
        b.title = text;
        b.setAttribute("aria-label", text);
        b.addEventListener("click", () => send(`${command}:${gen}:${i}`));
        return b;
      };
      li.append(
        btn,
        tool("+", xbT("bookmarks.folder.new-in", { name }), "bm-folder-new"),
        tool("✎", xbT("bookmarks.folder.rename", { name }), "bm-folder-rename"),
        deleteButton(i, xbT("bookmarks.folder.delete", { name }), name, xbT("bookmarks.folder.delete", { name }), it.e === true),
      );
      return li;
    }

    function row(it, i, searching) {
      if (it && typeof it.f === "string") return folderRow(it, i);
      const li = el("li", ROW);
      const url = str(it && it.u);
      const name = str(it && it.t);
      const btn = el("button", OPENER + " flex-col gap-1");
      btn.type = "button";
      btn.setAttribute("data-open", "");
      btn.title = url;
      btn.append(el("span", "truncate", name || url));
      if (name) btn.append(el("span", "truncate text-muted text-[12px]", url));
      // In the tree the indent shows the folder; a search result says it.
      const above = arr(it && it.p);
      if (above.length) {
        const path = xbT("bookmarks.folder.in", { path: where(above) });
        btn.append(el("span", searching ? "truncate text-muted text-[12px]" : "sr-only", path));
        if (!searching) indent(btn, above.length - base, 16);
      }
      btn.addEventListener("click", (e) => open(i, e.ctrlKey));
      // Middle click: a new tab.
      btn.addEventListener("auxclick", (e) => {
        if (e.button !== 1) return;
        e.preventDefault();
        open(i, true);
      });
      const label = name || url;
      li.append(btn, deleteButton(i, xbT("bookmarks.row-delete", { name: label }), label, xbT("bookmarks.row-delete.tip"), true));
      return li;
    }

    const marks = (n) => xbT.plural("bookmarks.count", n);
    /** What an import or export did: Rust sends a code and counts. */
    const NOTES = {
      imported: (a, s) =>
        s ? xbT("bookmarks.note.imported-skipped", { count: marks(a), skipped: s }) : xbT("bookmarks.note.imported", { count: marks(a) }),
      exported: (a) => xbT("bookmarks.note.exported", { count: marks(a) }),
      "none-found": () => xbT("bookmarks.note.none-found"),
      "too-big": () => xbT("bookmarks.note.too-big"),
      "read-failed": () => xbT("bookmarks.note.read-failed"),
      "write-failed": () => xbT("bookmarks.note.write-failed"),
    };

    function noteText(n) {
      const k = str(n && n.k);
      return Object.hasOwn(NOTES, k) ? NOTES[k](num(n.a), num(n.s)) : "";
    }

    function say(node, text) {
      if (node.textContent !== text) node.textContent = text;
    }

    /** Why a folder was not made or renamed (FolderError in folders.rs). */
    const ERRORS = {
      empty: () => xbT("bookmarks.folder.error.empty"),
      taken: () => xbT("bookmarks.folder.error.taken"),
      deep: () => xbT("bookmarks.folder.error.deep"),
      full: () => xbT("bookmarks.folder.error.full"),
    };

    /** Draws the question above the list (none: hides it). */
    function question(a) {
      ask.hidden = !a;
      asking = a ? str(a.kind) : "";
      if (!a) return;
      const del = asking === "delete";
      // Isolated: a right-to-left name keeps to itself in the sentence.
      const name = `\u2068${folderName(a.name)}\u2069`;
      say(
        askText,
        del
          ? num(a.n) === 0
            ? xbT("bookmarks.folder.delete-empty-ask", { name })
            : xbT("bookmarks.folder.delete-ask", { name, count: marks(num(a.n)) })
          : asking === "rename"
            ? xbT("bookmarks.folder.rename-name", { name })
            : a.top === true
              ? xbT("bookmarks.folder.new-name")
              : xbT("bookmarks.folder.new-in-name", { name }),
      );
      askName.hidden = del;
      if (a.fresh === true) askName.value = asking === "rename" ? str(a.name) : "";
      askOk.textContent = del ? xbT("common.delete") : asking === "rename" ? xbT("bookmarks.folder.rename-ok") : xbT("bookmarks.folder.create");
      askOk.classList.toggle("btn-danger", del);
      askOk.classList.toggle("btn-primary", !del);
      const error = str(a.error);
      say(askError, Object.hasOwn(ERRORS, error) ? ERRORS[error]() : "");
      // Delete starts on Cancel: a held or second Enter deletes nothing.
      if (a.fresh === true) {
        if (del) askCancel.focus();
        else {
          askName.focus();
          askName.select();
        }
      } else if (a.refused === true) {
        askName.focus();
      }
    }

    /** The list; `keep`: an update of the open list (keep search, focus). */
    function list(data, keep) {
      hide();
      active = "list";
      panel.hidden = false;
      gen = num(data && data.serial);
      const items = Array.isArray(data && data.items) ? data.items : [];
      const total = num(data && data.total);
      const filter = str(data && data.filter);
      if (!keep) search.value = filter;
      const searching = filter.trim() !== "";
      // A folder of the bar, or what did not fit on it: no search, and no
      // import, export or new folder at the top.
      const scope = data && data.scope;
      base = num(scope && scope.base);
      say(heading, !scope ? xbT("bookmarks.title") : typeof scope.f === "string" ? folderName(scope.f) : xbT("bookmarks.bar.more"));
      rows.setAttribute("aria-label", heading.textContent);
      search.hidden = !!scope;
      foot.hidden = !!scope;
      rows.replaceChildren(...items.map((it, i) => row(it, i, searching)));
      rows.hidden = items.length === 0;
      empty.hidden = items.length > 0;
      // The two lines are a live region: set only when they change, so a
      // redraw is not read out again.
      say(empty, filter ? xbT("bookmarks.empty-filtered") : scope ? xbT("bookmarks.bar.folder-empty") : xbT("bookmarks.empty"));
      more.hidden = total <= items.length;
      const shown = items.length;
      say(more, data && data.tree === true ? xbT("bookmarks.more-rows", { shown, total }) : xbT("bookmarks.more", { shown, total }));
      say(note, noteText(data && data.note));
      const closed = asking !== "" && !(data && data.ask);
      question(data && data.ask);
      if (data && data.ask && data.ask.fresh === true) return;
      const at = data && Number.isSafeInteger(data.focus) ? openers()[data.focus] : null;
      const a = document.activeElement;
      if (data && data.new === true && !foot.hidden) $("bm-folder-new").focus();
      else if (at) at.focus();
      else if (!keep || closed || !a || a === document.body) home().focus();
    }

    const answer = () => send(asking === "delete" ? `bm-folder-delete:${gen}` : `bm-folder-name:${gen}:${askName.value}`);
    askOk.addEventListener("click", answer);
    askCancel.addEventListener("click", () => send("bm-folder-cancel"));
    ask.addEventListener("keydown", (e) => {
      if (e.isComposing) return;
      if (e.key === "Escape") {
        // Only the question closes, not the list.
        e.preventDefault();
        e.stopPropagation();
        send("bm-folder-cancel");
      } else if (e.key === "Enter" && e.target === askName) {
        e.preventDefault();
        answer();
      }
    });
    $("bm-folder-new").addEventListener("click", () => send("bm-folder-new"));
    $("bm-import").addEventListener("click", () => send("bm-import"));
    $("bm-export").addEventListener("click", () => send("bm-export"));
    search.addEventListener("input", () => send("bm-filter:" + search.value));
    search.addEventListener("keydown", (e) => {
      if (e.isComposing) return;
      if (e.key === "Enter") {
        e.preventDefault();
        // The first bookmark: a folder's row has aria-expanded.
        const at = openers().findIndex((b) => !b.hasAttribute("aria-expanded"));
        if (at >= 0) open(at, e.ctrlKey);
      } else if (e.key === "ArrowDown") {
        const first = openers()[0];
        if (first) {
          e.preventDefault();
          first.focus();
        }
      }
    });
    rows.addEventListener("keydown", (e) => {
      const t = e.target;
      if (e.isComposing || !(t instanceof HTMLButtonElement) || !t.hasAttribute("data-open")) return;
      const all = openers();
      const at = all.indexOf(t);
      // → opens a closed folder, ← closes an open one.
      const expanded = t.getAttribute("aria-expanded");
      if ((e.key === "ArrowRight" && expanded === "false") || (e.key === "ArrowLeft" && expanded === "true")) {
        e.preventDefault();
        open(at, false);
      } else if (e.key === "ArrowDown" && at + 1 < all.length) {
        e.preventDefault();
        all[at + 1].focus();
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        (at > 0 ? all[at - 1] : home()).focus();
      } else if (e.key === "Enter" && e.ctrlKey) {
        e.preventDefault();
        open(at, true);
      }
    });

    // ----- the menu of an item of the bar

    const actions = [...itemMenu.querySelectorAll("button")];
    const del = actions.find((b) => b.dataset.action === "d");
    let menuSerial = 0;
    let menuName = "";
    /** Delete asks here first: a bookmark, or a folder with nothing in it. */
    let armFirst = true;

    function disarm() {
      del.removeAttribute("data-armed");
      del.removeAttribute("aria-label");
      del.textContent = xbT("common.delete");
    }

    function menu(data) {
      hide();
      active = "menu";
      menuSerial = num(data && data.serial);
      const folder = !!data && data.folder === true;
      armFirst = !folder || data.empty === true;
      menuName = folder ? folderName(data.name) : str(data && data.name);
      itemMenu.setAttribute("aria-label", xbT("bookmarks.bar.menu", { name: menuName }));
      for (const b of actions) {
        const action = b.dataset.action;
        b.hidden = (folder ? action === "t" : action === "n" || action === "r")
          || (action === "l" && data.left !== true) || (action === "g" && data.right !== true);
      }
      disarm();
      itemMenu.hidden = false;
      actions.find((b) => !b.hidden).focus();
    }

    for (const b of actions) {
      b.addEventListener("click", () => {
        if (b === del && armFirst && !del.hasAttribute("data-armed")) {
          del.setAttribute("data-armed", "");
          del.textContent = xbT("common.delete-armed");
          del.setAttribute("aria-label", xbT("common.delete-armed-label", { name: menuName }));
          return;
        }
        send(`bm-bar-do:${menuSerial}:${b.dataset.action}`);
      });
    }
    del.addEventListener("blur", disarm);
    itemMenu.addEventListener("keydown", (e) => {
      if (e.isComposing) return;
      const items = actions.filter((b) => !b.hidden);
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

    // The editor, the list and the menu close once focus goes elsewhere.
    window.addEventListener("blur", () => {
      if (active !== "none") send("ov-close");
    });

    /** The chosen folder did not take the bookmark: the file is full. */
    const full = () => say(editError, ERRORS.full());

    window.xbBm = Object.freeze({ star, editor, full, list, menu, hide, mark });
  } else {
    window.xbBm = Object.freeze({ star, editor() {}, full() {}, list() {}, menu() {}, hide, mark });
  }
})();
