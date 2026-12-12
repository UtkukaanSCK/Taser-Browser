"use strict";
// Address-bar suggestions. The list itself is drawn by the overlay webview,
// which Rust places under the address box. The address input keeps focus
// throughout: while the list is open, ↑/↓/Enter/Esc go to Rust instead of
// the input (Rust says when the list opens or closes with xbSuggest.set).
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

  /** The input is a combobox: aria-expanded says whether the list is open. */
  function setOpen(on) {
    open = on;
    addr.setAttribute("aria-expanded", String(on));
  }

  function close() {
    setOpen(false);
    if (status.textContent) status.textContent = "";
    send("suggest-close");
  }

  /**
   * What a screen reader hears, for the list's `count` rows and the chosen
   * row `index` (-1: none). The list never takes focus (it is another
   * webview), so the status line stands in for aria-activedescendant.
   */
  function announcement(text, tab, index, count) {
    if (!Number.isSafeInteger(count) || count < 1) return "";
    if (Number.isSafeInteger(index) && index >= 0 && index < count) {
      // A row that switches tabs says so: its tab's title, not its address.
      const row = typeof tab === "string" ? xbT("suggest.switch-status", { tab }) : typeof text === "string" ? text : "";
      return xbT("suggest.position", { text: row, i: index + 1, n: count });
    }
    return xbT.plural("suggest.count", count);
  }

  addr.addEventListener("input", () => {
    typed = addr.value;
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
        // First Esc: back to the typed text, list closed; focus stays.
        addr.value = typed;
        close();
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
     * string, names the open tab that row switches to.
     */
    set(on, text, tab, index, count) {
      setOpen(!!on);
      if (typeof text === "string") addr.value = text;
      // Only a changed text is written: a polite live region may read the
      // same text out again when it is rewritten.
      const next = open ? announcement(text, tab, index, count) : "";
      if (status.textContent !== next) status.textContent = next;
    },
  });
})();
