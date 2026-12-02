"use strict";
// Taser Setup's page. Rust holds every answer and sends the whole view
// (xbSetup.show); this page draws it and reports each click as a short
// command (installer/src/page.rs, Cmd). It keeps nothing of its own but the
// page it drew last, to move the focus when the page changes.
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);

  const pages = [...document.querySelectorAll("section[data-page]")];
  const groups = ["engine", "startup", "appearance", "tracking"].map((name) => ({
    name,
    inputs: [...document.querySelectorAll(`input[name="${name}"]`)],
  }));
  // Switch element id -> command and view key.
  const switches = [
    ["desktop", "desktop", "desktop"],
    ["start-menu", "start-menu", "start_menu"],
    ["register", "register", "register"],
  ].map(([id, cmd, key]) => ({ el: $(id), cmd, key }));
  const launch = $("launch");
  const buttons = {
    cancel: $("cancel"),
    back: $("back"),
    next: $("next"),
    install: $("install"),
    finish: $("finish"),
  };

  // What each install step is doing (install::install's progress 0..3).
  const STEPS = ["Copying files", "Saving your choices", "Adding shortcuts", "Registering with Windows", "Done"];
  // Why an install failed, by install::Failure code.
  const FAILURES = {
    running: "Taser is open. Close every Taser window, then try again.",
    damaged: "This setup file is damaged. Download it again.",
    files: "A file could not be written. Check that the disk is not full, then try again.",
    registry: "Windows could not save Taser's settings. Try again; if it keeps failing, restart Windows first.",
  };

  // What a finished install could not do, by install::Note code; the
  // detail (a reason id or the system's message) follows.
  const NOTES = {
    "settings-kept": "Your settings file was left as it is, so these answers were not saved",
    "settings-failed": "Your settings file could not be saved, so these answers were not kept",
    shortcut: "A shortcut could not be made or removed",
  };
  const REASONS = {
    unreadable: "it could not be read",
    newer: "it is from a newer Taser",
    "too large": "it is too large",
  };

  // Which footer buttons each page has.
  const FOOTER = {
    welcome: ["cancel", "next"],
    engine: ["cancel", "back", "next"],
    look: ["cancel", "back", "next"],
    privacy: ["cancel", "back", "next"],
    shortcuts: ["cancel", "back", "install"],
    installing: [],
    done: ["finish"],
    failed: ["back", "finish"],
  };

  let drawn = null;

  function show(v) {
    for (const p of pages) p.hidden = p.dataset.page !== v.page;
    $("step").textContent = v.step ? `Step ${v.step} of ${v.steps}` : "";

    $("welcome-title").textContent = v.upgrade ? "Update Taser" : "Welcome to Taser";
    $("welcome-text").textContent = v.upgrade
      ? `Taser is installed already. Setup updates it to version ${v.version}; your bookmarks, history and settings stay.`
      : "A light, fast web browser. Answer a few questions and Taser is ready to use. No administrator rights are needed.";
    $("dir").textContent = v.dir;

    for (const g of groups) {
      for (const input of g.inputs) input.checked = input.value === v.choices[g.name];
    }
    $("startup-home").hidden = v.choices.startup !== "home";
    for (const s of switches) s.el.checked = !!v.choices[s.key];

    $("installing-title").textContent = v.upgrade ? "Updating Taser…" : "Installing Taser…";
    $("progress").max = v.progress_steps;
    $("progress").value = v.progress;
    $("progress-text").textContent = STEPS[Math.min(v.progress, STEPS.length - 1)];

    $("done-title").textContent = v.upgrade ? "Taser is up to date" : "Taser is ready";
    launch.checked = !!v.launch;
    $("default-row").hidden = !v.choices.register;
    const notes = $("done-notes");
    notes.replaceChildren(
      ...(v.notes || []).map((n) => {
        const li = document.createElement("li");
        const detail = n.code === "settings-kept" ? REASONS[n.detail] || "" : n.detail || "";
        li.textContent = (NOTES[n.code] || NOTES.shortcut) + (detail ? " (" + detail + ")." : ".");
        return li;
      }),
    );
    notes.hidden = !notes.childElementCount;

    const failure = v.failure || {};
    $("failed-text").textContent = FAILURES[failure.code] || FAILURES.files;
    $("failed-detail").textContent = failure.detail || "";

    const footer = FOOTER[v.page] || [];
    for (const [name, el] of Object.entries(buttons)) el.hidden = !footer.includes(name);
    buttons.install.textContent = v.upgrade ? "Update" : "Install";
    buttons.finish.textContent = v.page === "failed" ? "Close" : "Finish";

    if (drawn !== v.page) {
      drawn = v.page;
      focusPage(v.page);
    }
  }

  // A new page: its heading takes the focus (screen readers read it), and
  // the next Tab reaches its first control.
  function focusPage(name) {
    const page = pages.find((p) => p.dataset.page === name);
    const heading = page && page.querySelector("h2");
    if (heading) heading.focus();
  }

  for (const g of groups) {
    for (const input of g.inputs) {
      input.addEventListener("change", () => {
        if (input.checked) send(`${g.name}:${input.value}`);
      });
    }
  }
  for (const s of switches) {
    s.el.addEventListener("change", () => send(`${s.cmd}:${s.el.checked ? 1 : 0}`));
  }
  launch.addEventListener("change", () => send(`launch:${launch.checked ? 1 : 0}`));
  buttons.cancel.addEventListener("click", () => send("cancel"));
  buttons.back.addEventListener("click", () => send("back"));
  buttons.next.addEventListener("click", () => send("next"));
  buttons.install.addEventListener("click", () => send("install"));
  buttons.finish.addEventListener("click", () => send("finish"));
  $("default-apps").addEventListener("click", () => send("default-apps"));

  // Esc is Cancel where there is one.
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !buttons.cancel.hidden) send("cancel");
  });

  window.xbSetup = Object.freeze({ show });
  send("ready");
})();
