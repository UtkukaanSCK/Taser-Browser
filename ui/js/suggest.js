"use strict";
// Address-bar suggestions. The list itself is drawn by the overlay webview,
// which Rust places under the address box. The address input keeps focus
// throughout: while the list is open, ↑/↓/Enter/Esc go to Rust instead of
// the input (Rust says when the list opens or closes with xbSuggest.set).
// Rust also works out the completion of the typed text ("yo" -> "yo|utube.com|", the
// part after the typed text selected); this file only applies it, when the
// input still holds the text it was worked out for.
(() => {
  const { $, send } = ui;
  const addr = $("address");
  const box = $("address-box");
  const status = $("suggest-status");
  /** Longer text gets no suggestions (Rust refuses over 8 KiB). */
  const MAX_BYTES = 8000;
  const utf8 = new TextEncoder();

  let open = false;
  /** What the user typed; ↑/↓ show a suggestion's address in its place. */
  let typed = "";
  /** Edits that leave the text as it is (as in Chrome): a deletion, an undo, and text pasted or dropped in. */
  const NOT_COMPLETED = /^(delete|history|insertFrom)/;
  /**
   * The last edit may be completed: it was typed, not one of `NOT_COMPLETED`
   * and not part of an IME composition. Spent when a completion is applied
   * or taken back.
   */
  let wanted = false;

  /** The input is a combobox: aria-expanded says whether the list is open. */
  function setOpen(on) {
    open = on;
    addr.setAttribute("aria-expanded", String(on));
  }

  /** A live region is rewritten only when its text changes (it may be read out again). */
  function say(text) {
    if (status.textContent !== text) status.textContent = text;
  }

  function close() {
    setOpen(false);
    say("");
    send("suggest-close");
  }

  /**
   * What a screen reader hears, for the list's `count` rows and the chosen
   * row `index` (-1: none). The list never takes focus (it is another
   * webview), so the status line stands in for aria-activedescendant.
   */
  function announcement(text, tab, index, count, search) {
    if (!Number.isSafeInteger(count) || count < 1) return "";
    if (Number.isSafeInteger(index) && index >= 0 && index < count) {
      // A row that switches tabs says so: its tab's title, not its address.
      // The search row says it searches.
      let row = typeof text === "string" ? text : "";
      if (typeof tab === "string") row = xbT("suggest.switch-status", { tab });
      else if (search === true) row = xbT("suggest.search-status", { text: row });
      return xbT("suggest.position", { text: row, i: index + 1, n: count });
    }
    return xbT.plural("suggest.count", count);
  }

  /** Whether the input still shows a completion Rust gave: the typed text, then a selected rest. */
  function completed() {
    const end = addr.value.length;
    return end > typed.length && addr.value.startsWith(typed) && addr.selectionStart === typed.length && addr.selectionEnd === end;
  }

  /**
   * Applies Rust's completion `c` ({ t, c }: the rest `c` goes after the
   * text `t` it was worked out for). Only if the input is focused, still
   * holds exactly `t` and has the caret at its end, so a completion that
   * arrives late never overwrites what the user did meanwhile.
   */
  function complete(c) {
    if (!wanted || !c || typeof c.t !== "string" || typeof c.c !== "string" || !c.c) return;
    const end = addr.value.length;
    if (document.activeElement !== addr || addr.value !== c.t || addr.selectionStart !== end || addr.selectionEnd !== end) return;
    wanted = false;
    addr.value = c.t + c.c;
    addr.setSelectionRange(c.t.length, addr.value.length);
  }

  addr.addEventListener("input", (e) => {
    typed = addr.value;
    wanted = !e.isComposing && !(typeof e.inputType === "string" && NOT_COMPLETED.test(e.inputType));
    if (!typed.trim() || utf8.encode(typed).length > MAX_BYTES) {
      close();
      return;
    }
    const r = box.getBoundingClientRect();
    send(`suggest:${Math.max(0, Math.round(r.left))}:${Math.max(0, Math.round(r.width))}:${typed}`);
  });

  // Capture phase on the document: runs before core.js's own Enter/Escape.
  document.addEventListener(
    "keydown",
    (e) => {
      if (!open || e.target !== addr || e.isComposing) return;
      let key;
      if (e.key === "ArrowDown") key = "down";
      else if (e.key === "ArrowUp") key = "up";
      else if (e.key === "Enter") key = "enter";
      else if (e.key === "Escape") key = "esc";
      else return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (key === "esc") {
        wanted = false;
        if (completed()) {
          // First Esc: the completion goes, the typed text and the list stay.
          addr.value = typed;
          return;
        }
        // Next Esc: back to the typed text, list closed; focus stays.
        addr.value = typed;
        close();
      } else if (key === "enter") {
        // Enter opens what the input shows (the completion included); too
        // long a text is left to Rust's own copy of what was typed.
        const shown = utf8.encode(addr.value).length <= MAX_BYTES ? addr.value : "";
        // With Alt, into a new tab (AltGr is Ctrl+Alt: not that).
        send((e.altKey && !e.ctrlKey ? "suggest-enter-tab:" : "suggest-enter:") + shown);
      } else {
        send("suggest-key:" + key);
      }
    },
    true,
  );

  addr.addEventListener("blur", () => {
    if (open) close();
  });

  window.xbSuggest = Object.freeze({
    /**
     * The list is open (`on`) with `count` rows; `text`, if a string, goes
     * into the input. `index` is the chosen row (-1: none) and `tab`, if a
     * string, names the open tab that row switches to. `more`, if an
     * object, may hold `complete` (see `complete`) and `search: true` (the
     * chosen row searches for the typed text).
     */
    set(on, text, tab, index, count, more) {
      setOpen(!!on);
      if (typeof text === "string") {
        addr.value = text;
        wanted = false;
      }
      const extra = more && typeof more === "object" ? more : {};
      say(open ? announcement(text, tab, index, count, extra.search) : "");
      if (open) complete(extra.complete);
    },
  });
})();
