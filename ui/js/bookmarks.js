"use strict";
// Bookmarks, both halves (Rust decides everything; see bookmarks.rs):
// - the UI page: the star in the address box (xbBm.star) and its position;
// - the overlay page: the editor and the list (xbBm.editor, xbBm.list).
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
    starBtn.title = can && on ? xbT("strip.bookmark.tip-edit") : xbT("strip.bookmark.tip");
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
    report();
  }

  // ------------------------------------------------------- overlay page

  const edit = $("bm-edit");
  const panel = $("bm-list");
  /** "none", "editor" or "list". */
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
    /** The list's generation (Rust ignores picks naming another one). */
    let gen = 0;

    const save = () => send("bm-save:" + title.value);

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
      if (data && data.remove === true) {
        remove.focus();
      } else {
        title.focus();
        title.select();
      }
    }

    done.addEventListener("click", save);
    remove.addEventListener("click", () => send("bm-remove"));
    title.addEventListener("keydown", (e) => {
      if (e.key !== "Enter" || e.isComposing) return;
      e.preventDefault();
      save();
    });

    const open = (i, tab) => send(`bm-open:${gen}:${i}:${tab ? "t" : "s"}`);
    const openers = () => [...rows.querySelectorAll("button[data-open]")];

    function row(it, i) {
      const li = el("li", "group flex items-center gap-1 pr-3 hover:bg-hover");
      const url = str(it && it.u);
      const name = str(it && it.t);
      const btn = el("button", "flex min-w-0 flex-1 flex-col gap-1 py-1.5 pl-4 text-left focus-visible:bg-hover focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent");
      btn.type = "button";
      btn.setAttribute("data-open", "");
      btn.title = url;
      btn.append(el("span", "truncate", name || url));
      if (name) btn.append(el("span", "truncate text-muted text-[12px]", url));
      btn.addEventListener("click", (e) => open(i, e.ctrlKey));
      // Middle click: a new tab.
      btn.addEventListener("auxclick", (e) => {
        if (e.button !== 1) return;
        e.preventDefault();
        open(i, true);
      });
      // One click arms the delete, the second one deletes (as in the history).
      const del = el("button", "row-btn", "×");
      del.type = "button";
      del.title = xbT("bookmarks.row-delete.tip");
      const label = name || url;
      del.setAttribute("aria-label", xbT("bookmarks.row-delete", { name: label }));
      del.addEventListener("click", () => {
        if (del.hasAttribute("data-armed")) {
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
        del.setAttribute("aria-label", xbT("bookmarks.row-delete", { name: label }));
      });
      li.append(btn, del);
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
      rows.replaceChildren(...items.map(row));
      rows.hidden = items.length === 0;
      empty.hidden = items.length > 0;
      // The two lines are a live region: set only when they change, so a
      // redraw is not read out again.
      say(empty, filter ? xbT("bookmarks.empty-filtered") : xbT("bookmarks.empty"));
      more.hidden = total <= items.length;
      say(more, xbT("bookmarks.more", { shown: items.length, total }));
      say(note, noteText(data && data.note));
      const a = document.activeElement;
      if (!keep || !a || a === document.body) search.focus();
    }

    $("bm-import").addEventListener("click", () => send("bm-import"));
    $("bm-export").addEventListener("click", () => send("bm-export"));
    search.addEventListener("input", () => send("bm-filter:" + search.value));
    search.addEventListener("keydown", (e) => {
      if (e.isComposing) return;
      if (e.key === "Enter") {
        e.preventDefault();
        if (openers().length) open(0, e.ctrlKey);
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
      if (e.key === "ArrowDown" && at + 1 < all.length) {
        e.preventDefault();
        all[at + 1].focus();
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        (at > 0 ? all[at - 1] : search).focus();
      } else if (e.key === "Enter" && e.ctrlKey) {
        e.preventDefault();
        open(at, true);
      }
    });

    // The editor and the list close once focus goes elsewhere.
    window.addEventListener("blur", () => {
      if (active !== "none") send("ov-close");
    });

    window.xbBm = Object.freeze({ star, editor, list, hide, mark });
  } else {
    window.xbBm = Object.freeze({ star, editor() {}, list() {}, hide, mark });
  }
})();
