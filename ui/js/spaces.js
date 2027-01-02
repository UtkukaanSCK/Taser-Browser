"use strict";
// The workspaces panel in the overlay webview (src/workspaces.rs): the
// workspaces of the window, the shown one's name, "New workspace" and "Delete
// this workspace". Rust decides when it is up and where; this page draws what
// it is sent and reports what was chosen. Esc is the overlay's own.
(() => {
  const send = (msg) => window.ipc.postMessage(msg);
  const panel = document.getElementById("spaces");
  const list = document.getElementById("w-list");
  const note = document.getElementById("w-note");
  const nameRow = document.getElementById("w-name-row");
  const name = document.getElementById("w-name");
  const add = document.getElementById("w-new");
  const remove = document.getElementById("w-delete");
  const isId = (v) => Number.isSafeInteger(v) && v >= 0;

  /** The shown workspace, which the field and "Delete" are about. */
  let shown = null;

  /** A workspace's row: { id, name, tabs, playing } from Rust. */
  function row(space) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "mi";
    const mark = document.createElement("span");
    mark.className = "w-4 shrink-0 text-center";
    mark.setAttribute("aria-hidden", "true");
    const text = document.createElement("span");
    text.className = "min-w-0 flex-1 truncate";
    // The name is the user's: text only.
    text.textContent = space.name;
    const about = document.createElement("span");
    about.className = "shrink-0 text-[12px] text-muted";
    const tabs = Number.isSafeInteger(space.tabs) ? space.tabs : 0;
    const count = xbT.plural("workspace.tabs", tabs);
    about.textContent = space.playing === true ? xbT("workspace.playing", { tabs: count }) : count;
    if (space.id === shown) {
      mark.textContent = "\u2713";
      b.setAttribute("aria-current", "true");
    }
    b.title = space.name;
    b.append(mark, text, about);
    b.addEventListener("click", () => send("space-go:" + space.id));
    return b;
  }

  // `view` is { shown, name, room, rename, spaces } (PanelView).
  function show(view) {
    if (!view) return;
    shown = isId(view.shown) ? view.shown : null;
    const spaces = (Array.isArray(view.spaces) ? view.spaces : []).filter((s) => s && isId(s.id));
    list.replaceChildren(...spaces.map(row));
    note.hidden = shown !== null;
    nameRow.hidden = remove.hidden = shown === null;
    name.value = typeof view.name === "string" ? view.name : "";
    add.disabled = view.room !== true;
    panel.hidden = false;
    if (view.rename === true && shown !== null) {
      name.focus();
      name.select();
    } else {
      (list.querySelector("[aria-current]") || add).focus();
    }
  }

  name.addEventListener("input", () => {
    // Rust refuses a name with a control character (a pasted tab).
    if (shown === null) return;
    const text = name.value.replace(/\p{Cc}/gu, " ");
    send(`space-name:${shown}:` + text);
    // The row says the same at once; Rust names an empty one for the strip.
    const label = list.querySelector("[aria-current] .truncate");
    if (label) label.textContent = text.trim() || xbT("workspace.unnamed");
  });
  name.addEventListener("keydown", (e) => {
    // The name is already kept: Enter is done, as Esc is.
    if (e.key === "Enter" && !e.isComposing) {
      e.preventDefault();
      send("ov-esc");
    }
  });
  add.addEventListener("click", () => send("space-new"));
  remove.addEventListener("click", () => {
    if (shown !== null) send("space-delete:" + shown);
  });

  // The up and down arrows and Tab go through what is there.
  panel.addEventListener("keydown", (e) => {
    if (e.isComposing || e.ctrlKey || e.altKey || e.metaKey) return;
    let by = 0;
    if (e.key === "ArrowDown" && !e.shiftKey) by = 1;
    else if (e.key === "ArrowUp" && !e.shiftKey) by = -1;
    else if (e.key === "Tab") by = e.shiftKey ? -1 : 1;
    if (by === 0) return;
    e.preventDefault();
    const stops = [...panel.querySelectorAll("button, input")].filter((el) => !el.disabled && !el.closest("[hidden]"));
    stops[(stops.indexOf(document.activeElement) + by + stops.length) % stops.length].focus();
  });

  // Focus moved elsewhere (the strip, the page): the panel closes.
  window.addEventListener("blur", () => {
    if (!panel.hidden) send("ov-close");
  });
  document.addEventListener("xb-clear", () => {
    panel.hidden = true;
    shown = null;
    list.replaceChildren();
  });

  window.xbw = Object.freeze({ show });
})();
