"use strict";
// The update page in the overlay webview (#update, src/update/page.rs). Rust
// tells of the new version, its release notes and how far the update has got
// (xbUpdate.show, called again for each step); this page only draws that and
// reports the button pressed (up-* commands, no arguments: Rust holds the
// release it found and downloads that one, never an address from here). The
// notes come from the network: written as text only. Esc is the overlay's own
// (overlay.js: "ov-esc").
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);

  const box = $("update");
  const title = $("u-title");
  const current = $("u-current");
  const notes = $("u-notes");
  // Progress is a polite live region, a failure an alert of its own: two
  // nodes, so neither changes its role.
  const status = $("u-status");
  const failure = $("u-error");
  const note = $("u-note");
  const start = $("u-start");
  const cancel = $("u-cancel");
  const later = $("u-later");
  const releasePage = $("u-page");

  const STATES = ["idle", "downloading", "cancelling", "ready", "starting", "failed"];
  /** A press on "Update" within this long of the page coming up is not meant
      for it: a double click on the menu item must not start the update. */
  const ARM_MS = 400;
  let shownAt = 0;

  const STATUS = {
    downloading: "Downloading…",
    cancelling: "Cancelling…",
    ready: "Setup is downloaded and checked.",
    starting: "Starting Setup…",
  };
  const ERRORS = {
    network: "The download failed. Try again later.",
    sums: "The release has no checksum for Setup.",
    hash: "The download did not match its checksum and was deleted.",
    disk: "The download could not be saved.",
    start: "Setup could not be started.",
    cancelled: "Download cancelled.",
    gone: "This release is no longer offered.",
    blocked: "Windows blocked Setup. Get it from the release page instead.",
  };
  const GENERIC_ERROR = "The update could not be installed. Try again later.";
  const NO_NOTES = "No release notes were published.";
  const NONE_OFFERED = "No new version is offered.";
  const NOTE_INSTALL = "Taser closes and Setup opens.";
  const NOTE_ELEVATED =
    "Taser is running as administrator and will not start Setup. Start it normally to update, or get Setup from the release page.";

  const str = (v) => (typeof v === "string" ? v : "");

  /** Draws `view` ({ current, latest, notes, state, error, install }).
      `install` is true when Taser may start Setup; otherwise there is no
      "Update" and only the release page is left. Called again
      while the update goes on: the page keeps the keyboard where it is unless
      that control went away. */
  function show(view) {
    const d = view && typeof view === "object" ? view : {};
    const was = !box.hidden;
    const state = STATES.includes(d.state) ? d.state : "idle";
    // Under way: the download runs (or is being stopped); nothing else to press.
    const busy = state === "downloading" || state === "cancelling";
    // The release is gone: nothing to read or install, only "Not now".
    const gone = state === "failed" && d.error === "gone";
    const install = d.install === true;
    const latest = str(d.latest);
    const have = str(d.current);
    box.dataset.state = state;
    box.hidden = false;
    if (!was) shownAt = performance.now();

    title.textContent = gone ? NONE_OFFERED : latest ? `Taser ${latest} is available` : "A new version of Taser is available";
    current.textContent = have ? `You have ${have}.` : "";

    // Rust bounds the notes (16,384 characters); a cut here by UTF-16 units
    // could split a surrogate pair.
    const text = str(d.notes);
    const shown = text || NO_NOTES;
    if (notes.textContent !== shown) {
      notes.textContent = shown;
      notes.scrollTop = 0;
    }
    notes.toggleAttribute("data-empty", !text);
    notes.hidden = gone;
    const noted = install ? NOTE_INSTALL : NOTE_ELEVATED;
    if (note.textContent !== noted) note.textContent = noted;
    note.hidden = gone;

    // Only a changed text is announced (both are live regions).
    const said = STATUS[state] || "";
    if (status.textContent !== said) status.textContent = said;
    const failed = state === "failed" ? (Object.hasOwn(ERRORS, d.error) ? ERRORS[d.error] : GENERIC_ERROR) : "";
    if (failure.textContent !== failed) failure.textContent = failed;

    start.hidden = state === "starting" || gone || !install;
    start.disabled = busy;
    cancel.hidden = !busy;
    // Not `disabled`: the focus on it stays while it is heard and waits.
    if (state === "cancelling") cancel.setAttribute("aria-disabled", "true");
    else cancel.removeAttribute("aria-disabled");
    later.hidden = busy || state === "starting";
    releasePage.hidden = busy || state === "starting" || gone;

    // First time up, or the focused control went away or is off: move to the
    // step's safe control ("Not now": a key held down since the menu cannot
    // start the update; "Update" is a Tab away). Otherwise the place stays.
    const at = document.activeElement;
    const kept = was && at && box.contains(at) && at !== box && at.offsetParent !== null && !at.disabled;
    if (!kept) (busy ? cancel : state === "starting" ? notes : later).focus();
  }

  function hide() {
    box.hidden = true;
    delete box.dataset.state;
    status.textContent = "";
    failure.textContent = "";
    shownAt = 0;
  }

  /** The tab stops, in order: the notes, then the buttons on show. */
  const stops = () => [notes, releasePage, later, start, cancel].filter((e) => !e.hidden && !e.disabled);

  box.addEventListener("keydown", (e) => {
    if (e.isComposing) return;
    // A held Enter or Space would press again whatever the redraw focuses next.
    if (e.repeat && (e.key === "Enter" || e.key === " ") && e.target instanceof HTMLButtonElement) {
      e.preventDefault();
      return;
    }
    // Tab stays inside the page: leaving it by Tab would blur the window,
    // which closes the page (below).
    if (e.key !== "Tab" || e.ctrlKey || e.altKey || e.metaKey) return;
    const list = stops();
    const at = list.indexOf(document.activeElement);
    const next = at < 0 ? (e.shiftKey ? list.length - 1 : 0) : (at + (e.shiftKey ? -1 : 1) + list.length) % list.length;
    e.preventDefault();
    list[next].focus();
  });

  start.addEventListener("click", () => {
    if (performance.now() - shownAt < ARM_MS) return;
    send("up-start");
  });
  cancel.addEventListener("click", () => {
    if (!cancel.hasAttribute("aria-disabled")) send("up-cancel");
  });
  later.addEventListener("click", () => send("up-later"));
  releasePage.addEventListener("click", () => send("up-page"));

  // Whatever else the overlay shows, or its clearing, hides the page.
  document.addEventListener("xb-clear", hide);
  // Focus went elsewhere (the strip, the page): the page closes, so it never
  // stays up over a page being used. A download goes on without it (Rust keeps
  // it, and Setup waits as "ready"); the menu dot points back. Only "starting"
  // stays: Taser is about to close anyway. (A redraw moves focus inside this
  // page only, which is no blur: Rust does not focus the webview again for
  // the same mode, overlay.rs `present`.)
  window.addEventListener("blur", () => {
    if (!box.hidden && box.dataset.state !== "starting") send("ov-close");
  });

  window.xbUpdate = Object.freeze({ show });
})();
