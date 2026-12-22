"use strict";
// The settings page, shown in a tab of its own (settings.html, src/settings.rs).
// Rust sends the current values and the section shown (xbs.show) and applies
// every change it is told of (st-* commands); this page only draws them. It
// keeps no state of its own but what is being typed: the search text, a box's
// text and the open "clear browsing data" question.
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);

  const engines = [...document.querySelectorAll('input[name="s-engine"]')];
  const startups = [...document.querySelectorAll('input[name="s-startup"]')];
  const trackings = [...document.querySelectorAll('input[name="s-tracking"]')];
  const appearances = [...document.querySelectorAll('input[name="s-appearance"]')];
  const languages = [...document.querySelectorAll('input[name="s-language"]')];
  const sleeps = [...document.querySelectorAll('input[name="s-sleep"]')];
  // Off unless told on.
  const recent = $("s-recent");
  const autofill = $("s-autofill");
  const zoom = $("s-zoom");
  const askDownload = $("s-askdownload");
  const versionRow = $("s-version-row");
  const version = $("s-version");
  // Switches that are on unless told off: element id -> command.
  const switches = [["s-https", "st-https", "https_only"], ["s-strip", "st-strip", "strip_params"], ["s-gpc", "st-gpc", "gpc"], ["s-updates", "st-updates", "updates"], ["s-closeask", "st-closeask", "confirm_close"]].map(
    ([id, cmd, key]) => ({ el: $(id), cmd, key }),
  );
  // Clearing at quit: off unless told on; its kinds show only while it is on.
  const exitClear = $("s-exit");
  const exitKinds = $("s-exit-kinds");
  const kinds = [["s-exit-history", "st-exithistory", "exit_history"], ["s-exit-cookies", "st-exitcookies", "exit_cookies"], ["s-exit-cache", "st-exitcache", "exit_cache"]].map(
    ([id, cmd, key]) => ({ el: $(id), cmd, key }),
  );
  const folder = $("s-folder");
  const hint = $("s-folder-hint");
  const home = $("s-home");
  const status = $("s-status");
  const actions = $("s-actions");
  const confirmRow = $("s-confirm");

  const search = $("s-search");
  const found = $("s-found");
  const none = $("s-none");
  const navItems = [...document.querySelectorAll("[data-nav]")];
  const sections = [...document.querySelectorAll("[data-section]")];
  // The search ignores case and accents by comparing with a collator, never by
  // changing the case of a text (Turkish has a dotted and a dotless i).
  const collator = (() => {
    try {
      return new Intl.Collator(document.documentElement.lang || undefined, { sensitivity: "base" });
    } catch {
      return new Intl.Collator(undefined, { sensitivity: "base" });
    }
  })();
  const has = (text, word) => {
    for (let i = 0; i + word.length <= text.length; i++) if (collator.compare(text.slice(i, i + word.length), word) === 0) return true;
    return false;
  };
  // Each unit's text, read once (the text of a unit does not change: values
  // are not part of it).
  const units = [...document.querySelectorAll("[data-setting]")].map((el) => ({
    el,
    section: el.closest("[data-section]"),
    text: el.textContent.replace(/\s+/g, " "),
  }));

  const MESSAGES = {
    "folder-ok": xbT("settings.msg.folder-ok"),
    "folder-reset": xbT("settings.msg.folder-reset"),
    "tracking-failed": xbT("settings.msg.tracking-failed"),
    "appearance-failed": xbT("settings.msg.appearance-failed"),
    "language-ok": xbT("settings.msg.language-ok"),
    "folder-bad": xbT("settings.msg.folder-bad"),
    "home-ok": xbT("settings.msg.home-ok"),
    "home-reset": xbT("settings.msg.home-reset"),
    "home-bad": xbT("settings.msg.home-bad"),
  };

  const str = (v) => (typeof v === "string" ? v : "");
  let section = "";

  function hideConfirm() {
    confirmRow.hidden = true;
    actions.hidden = false;
  }

  /** What the search shows: the units whose text holds every word typed, in
   *  every section; with nothing typed, the units of the section chosen. */
  function filter() {
    const words = search.value.split(/\s+/).filter(Boolean);
    const searching = words.length > 0;
    let count = 0;
    const shown = new Set();
    for (const u of units) {
      const hit = searching ? words.every((w) => has(u.text, w)) : u.section.dataset.section === section;
      u.el.hidden = !hit;
      if (hit) {
        count += 1;
        shown.add(u.section);
      }
    }
    for (const s of sections) s.hidden = !shown.has(s);
    none.hidden = !searching || count > 0;
    // Told once per change of the text, not on every redraw.
    const said = searching ? xbT.plural("settings.found", count) : "";
    if (found.textContent !== said) found.textContent = said;
  }

  function markSection() {
    for (const b of navItems) {
      if (b.dataset.nav === section) b.setAttribute("aria-current", "true");
      else b.removeAttribute("aria-current");
    }
    filter();
  }

  /** `keep`: an update of the open page (do not move focus or reset the status). */
  function show(data, keep) {
    const d = data && typeof data === "object" ? data : {};
    const was = section;
    // Only a section of the page is one (Rust sends nothing else).
    section = navItems.some((b) => b.dataset.nav === d.section) ? d.section : navItems[0].dataset.nav;
    for (const r of engines) r.checked = r.value === d.engine;
    for (const r of startups) r.checked = r.value === d.startup;
    for (const r of trackings) r.checked = r.value === d.tracking;
    for (const r of appearances) r.checked = r.value === d.appearance;
    for (const r of languages) r.checked = r.value === d.language;
    for (const r of sleeps) r.checked = r.value === d.sleep_tabs;
    recent.checked = d.ctrl_tab_recent === true;
    // "Clear browsing data" is the normal profile's: no row for it in a private window.
    $("s-clear").closest(".set-row").hidden = d.private === true;
    autofill.checked = d.autofill !== false;
    // The levels are Rust's, the same as the zoom keys step through.
    const levels = Array.isArray(d.zoom_levels) ? d.zoom_levels.filter(Number.isInteger) : [];
    if (zoom.options.length !== levels.length) zoom.replaceChildren(...levels.map((n) => new Option(xbT("common.percent", { n }), String(n))));
    zoom.value = String(d.default_zoom);
    for (const s of switches) s.el.checked = d[s.key] !== false;
    askDownload.checked = d.ask_download === true;
    // The running version is data from Rust: text only, and no row without it.
    const ver = str(d.version);
    version.textContent = ver ? xbT("settings.version", { version: ver }) : "";
    versionRow.hidden = !ver;
    exitClear.checked = d.exit_clear === true;
    exitKinds.hidden = !exitClear.checked;
    for (const k of kinds) k.el.checked = d[k.key] !== false;
    const code = str(d.status);
    // What is being typed in the folder box stays, unless the change was its own.
    if (!keep || (code.startsWith("folder") && code !== "folder-bad") || document.activeElement !== folder) folder.value = str(d.folder);
    // The home box the same way.
    if (!keep || (code.startsWith("home") && code !== "home-bad") || document.activeElement !== home) home.value = str(d.home);
    const def = str(d.default_folder);
    hint.textContent = d.folder ? "" : def ? xbT("settings.folder.default-is", { folder: def }) : "";
    markSection();
    // A section picked while the page is up (its sidebar, or an address that
    // names one): focus moves to its heading, which a screen reader reads out.
    if (keep && was !== "" && was !== section && search.value === "") {
      const heading = document.getElementById("sec-" + section);
      if (heading) heading.focus();
    }
    if (!keep) {
      hideConfirm();
      status.textContent = "";
      // After a language change the page comes back where it was picked.
      const first = code === "language-ok" ? languages.find((r) => r.checked) : null;
      (first || navItems.find((b) => b.dataset.nav === section)).focus();
    }
    if (code) status.textContent = MESSAGES[code] || "";
  }

  /** "Clear browsing data" has finished (`ok`: all of it). */
  function cleared(ok) {
    status.textContent = ok === true ? xbT("browsing-data.cleared") : xbT("browsing-data.cleared-partly");
  }

  for (const b of navItems) {
    b.addEventListener("click", () => {
      // Picking a section ends the search, which showed all of them.
      if (search.value !== "") {
        search.value = "";
        filter();
      }
      send("st-section:" + b.dataset.nav);
    });
  }
  search.addEventListener("input", filter);
  search.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && search.value !== "") {
      e.preventDefault();
      search.value = "";
      filter();
    }
  });

  for (const r of engines) r.addEventListener("change", () => r.checked && send("st-engine:" + r.value));
  for (const r of startups) r.addEventListener("change", () => r.checked && send("st-startup:" + r.value));
  for (const r of trackings) r.addEventListener("change", () => r.checked && send("st-tracking:" + r.value));
  for (const r of appearances) r.addEventListener("change", () => r.checked && send("st-appearance:" + r.value));
  for (const r of languages) r.addEventListener("change", () => r.checked && send("st-language:" + r.value));
  for (const r of sleeps) r.addEventListener("change", () => r.checked && send("st-sleep:" + r.value));
  recent.addEventListener("change", () => send("st-recenttabs:" + (recent.checked ? "1" : "0")));
  autofill.addEventListener("change", () => send("st-autofill:" + (autofill.checked ? "1" : "0")));
  zoom.addEventListener("change", () => send("st-zoom:" + zoom.value));
  for (const s of switches) s.el.addEventListener("change", () => send(s.cmd + ":" + (s.el.checked ? "1" : "0")));
  askDownload.addEventListener("change", () => send("st-askdownload:" + (askDownload.checked ? "1" : "0")));
  exitClear.addEventListener("change", () => send("st-exitclear:" + (exitClear.checked ? "1" : "0")));
  for (const k of kinds) k.el.addEventListener("change", () => send(k.cmd + ":" + (k.el.checked ? "1" : "0")));
  const applyFolder = () => send("st-folder:" + folder.value.trim());
  $("s-folder-apply").addEventListener("click", applyFolder);
  $("s-folder-reset").addEventListener("click", () => send("st-folder:"));
  folder.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.isComposing) {
      e.preventDefault();
      applyFolder();
    }
  });
  const applyHome = () => send("st-home:" + home.value.trim());
  $("s-home-apply").addEventListener("click", applyHome);
  $("s-home-reset").addEventListener("click", () => send("st-home:"));
  home.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.isComposing) {
      e.preventDefault();
      applyHome();
    }
  });

  $("s-clear").addEventListener("click", () => {
    actions.hidden = true;
    confirmRow.hidden = false;
    $("s-no").focus();
  });
  $("s-yes").addEventListener("click", () => {
    hideConfirm();
    status.textContent = xbT("browsing-data.clearing");
    send("st-clear");
    $("s-clear").focus();
  });
  $("s-no").addEventListener("click", () => {
    hideConfirm();
    $("s-clear").focus();
  });
  // Esc backs out of the question.
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !confirmRow.hidden) {
      e.preventDefault();
      hideConfirm();
      $("s-clear").focus();
    }
  });

  window.xbs = Object.freeze({ show, cleared });
  // Ready once the page's script has run: Rust then sends what to draw.
  send("st-ready");
})();
