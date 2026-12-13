"use strict";
// The settings page in the overlay webview. Rust sends the current values
// (xbs.show) and applies every change it is told of (st-* commands); this page
// only draws them. "Clear browsing data" is the history list's own command.
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);

  const page = $("settings");
  const engines = [...page.querySelectorAll('input[name="s-engine"]')];
  const startups = [...page.querySelectorAll('input[name="s-startup"]')];
  const trackings = [...page.querySelectorAll('input[name="s-tracking"]')];
  const appearances = [...page.querySelectorAll('input[name="s-appearance"]')];
  const languages = [...page.querySelectorAll('input[name="s-language"]')];
  const autofill = $("s-autofill");
  const versionRow = $("s-version-row");
  const version = $("s-version");
  // Privacy and update switches: element id -> command.
  const switches = [["s-https", "st-https", "https_only"], ["s-strip", "st-strip", "strip_params"], ["s-gpc", "st-gpc", "gpc"], ["s-updates", "st-updates", "updates"]].map(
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
  const visible = () => !page.hidden;

  function hideConfirm() {
    confirmRow.hidden = true;
    actions.hidden = false;
  }

  /** `keep`: an update of the open page (do not move focus or reset the status). */
  function show(data, keep) {
    const d = data && typeof data === "object" ? data : {};
    page.hidden = false;
    for (const r of engines) r.checked = r.value === d.engine;
    for (const r of startups) r.checked = r.value === d.startup;
    for (const r of trackings) r.checked = r.value === d.tracking;
    for (const r of appearances) r.checked = r.value === d.appearance;
    for (const r of languages) r.checked = r.value === d.language;
    // "Clear browsing data" is the normal profile's: no row for it in a private window.
    $("s-clear").closest(".set-row").hidden = d.private === true;
    autofill.checked = d.autofill !== false;
    for (const s of switches) s.el.checked = d[s.key] !== false;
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
    if (!keep) {
      hideConfirm();
      status.textContent = "";
      // After a language change the page comes back where it was picked.
      const first = code === "language-ok" ? languages.find((r) => r.checked) : null;
      (first || engines.find((r) => r.checked) || engines[0]).focus();
    }
    if (code) status.textContent = MESSAGES[code] || "";
  }

  function hide() {
    page.hidden = true;
    hideConfirm();
  }

  for (const r of engines) r.addEventListener("change", () => r.checked && send("st-engine:" + r.value));
  for (const r of startups) r.addEventListener("change", () => r.checked && send("st-startup:" + r.value));
  for (const r of trackings) r.addEventListener("change", () => r.checked && send("st-tracking:" + r.value));
  for (const r of appearances) r.addEventListener("change", () => r.checked && send("st-appearance:" + r.value));
  for (const r of languages) r.addEventListener("change", () => r.checked && send("st-language:" + r.value));
  autofill.addEventListener("change", () => send("st-autofill:" + (autofill.checked ? "1" : "0")));
  for (const s of switches) s.el.addEventListener("change", () => send(s.cmd + ":" + (s.el.checked ? "1" : "0")));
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
    send("ov-clear-data");
    $("s-clear").focus();
  });
  $("s-no").addEventListener("click", () => {
    hideConfirm();
    $("s-clear").focus();
  });

  // Esc first backs out of the question; only then it closes the page (the
  // overlay's own handler, which hears it after this one).
  document.addEventListener(
    "keydown",
    (e) => {
      if (e.key === "Escape" && visible() && !confirmRow.hidden) {
        e.stopImmediatePropagation();
        e.preventDefault();
        hideConfirm();
        $("s-clear").focus();
      }
    },
    true,
  );

  document.addEventListener("xb-cleared", (e) => {
    if (!visible()) return;
    status.textContent = e.detail ? xbT("browsing-data.cleared") : xbT("browsing-data.cleared-partly");
  });
  window.addEventListener("blur", () => {
    if (visible()) send("ov-close");
  });
  document.addEventListener("xb-clear", hide);

  window.xbs = Object.freeze({ show });
})();
