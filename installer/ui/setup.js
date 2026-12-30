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
    ["ublock", "ublock", "ublock"],
    ["import-bookmarks", "import-bookmarks", "import_bookmarks"],
    ["import-history", "import-history", "import_history"],
    ["import-extensions", "import-extensions", "import_extensions"],
  ].map(([id, cmd, key]) => ({ el: $(id), cmd, key }));
  // "Don't import" and one radio for each browser Setup found.
  const sources = [...document.querySelectorAll('input[name="import"]')];
  const launch = $("launch");
  const buttons = {
    cancel: $("cancel"),
    back: $("back"),
    next: $("next"),
    install: $("install"),
    finish: $("finish"),
  };

  // The texts are keys of installer/src/i18n/en.json; xbT (ui/js/i18n.js)
  // turns a key into the text of the language in use. Keys are literals, kept
  // in the tables below where one of several is picked by a code from Rust.

  // What each install step is doing (install::install's progress 0..3).
  const STEPS = [
    "installing.step.files",
    "installing.step.settings",
    "installing.step.shortcuts",
    "installing.step.windows",
    "installing.step.done",
  ];
  // Why an install failed, by install::Failure code.
  const FAILURES = {
    running: "failed.running",
    damaged: "failed.damaged",
    files: "failed.files",
    registry: "failed.registry",
  };

  // Why settings.json was kept as it is, by choices::Merge::Keep's reason.
  const REASONS = {
    unreadable: "note.reason.unreadable",
    newer: "note.reason.newer",
    "too large": "note.reason.too-large",
  };

  // Which footer buttons each page has.
  const FOOTER = {
    welcome: ["cancel", "next"],
    engine: ["cancel", "back", "next"],
    look: ["cancel", "back", "next"],
    privacy: ["cancel", "back", "next"],
    import: ["cancel", "back", "next"],
    shortcuts: ["cancel", "back", "install"],
    installing: [],
    done: ["finish"],
    failed: ["back", "finish"],
  };

  let drawn = null;

  function show(v) {
    for (const p of pages) p.hidden = p.dataset.page !== v.page;
    $("step").textContent = v.step ? xbT("step.of", { step: v.step, steps: v.steps }) : "";

    $("welcome-title").textContent = v.upgrade ? xbT("welcome.title-update") : xbT("welcome.title");
    $("welcome-text").textContent = v.upgrade
      ? xbT("welcome.text-update", { version: v.version })
      : xbT("welcome.text");
    $("dir").textContent = v.dir;

    for (const g of groups) {
      for (const input of g.inputs) input.checked = input.value === v.choices[g.name];
    }
    $("engine-custom").hidden = v.choices.engine !== "custom";
    $("startup-home").hidden = v.choices.startup !== "home";
    for (const s of switches) s.el.checked = !!v.choices[s.key];
    const from = v.choices.import || "none";
    for (const input of sources) input.checked = input.value === from;
    for (const row of document.querySelectorAll("[data-browser]")) {
      row.hidden = !(v.browsers || []).includes(row.dataset.browser);
    }
    $("import-what").hidden = from === "none";

    $("installing-title").textContent = v.upgrade ? xbT("installing.title-update") : xbT("installing.title");
    $("progress").max = v.progress_steps;
    $("progress").value = v.progress;
    $("progress-text").textContent = xbT(STEPS[Math.min(v.progress, STEPS.length - 1)]);

    $("done-title").textContent = v.upgrade ? xbT("done.title-update") : xbT("done.title");
    launch.checked = !!v.launch;
    $("default-row").hidden = !v.choices.register;
    const notes = $("done-notes");
    notes.replaceChildren(
      ...(v.notes || []).map((n) => {
        const li = document.createElement("li");
        li.textContent = noteText(n);
        return li;
      }),
    );
    notes.hidden = !notes.childElementCount;

    const failure = v.failure || {};
    $("failed-text").textContent = xbT(FAILURES[failure.code] || FAILURES.files);
    $("failed-detail").textContent = failure.detail || "";

    const footer = FOOTER[v.page] || [];
    for (const [name, el] of Object.entries(buttons)) el.hidden = !footer.includes(name);
    buttons.install.textContent = v.upgrade ? xbT("button.update") : xbT("button.install");
    buttons.finish.textContent = v.page === "failed" ? xbT("button.close") : xbT("button.finish");

    if (drawn !== v.page) {
      drawn = v.page;
      focusPage(v.page);
    }
  }

  // What a finished install could not do, by install::Note code. The detail is
  // a reason id (settings.json kept) or the system's message. Each text is
  // asked for by its own literal key, so a unit test can check its places.
  function noteText(n) {
    if (n.code === "settings-kept") {
      const detail = xbT(REASONS[n.detail] || REASONS.unreadable);
      return xbT("note.settings-kept", { detail });
    }
    if (n.code === "ublock-kept") return xbT("note.ublock-kept");
    if (n.code === "import-kept") return xbT("note.import-kept");
    const detail = n.detail || xbT("note.no-detail");
    if (n.code === "settings-failed") return xbT("note.settings-failed", { detail });
    return xbT("note.shortcut", { detail });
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
  for (const input of sources) {
    input.addEventListener("change", () => {
      if (input.checked) send(`import:${input.value}`);
    });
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
  $("privacy-doc").addEventListener("click", () => send("privacy-doc"));

  // Esc is Cancel where there is one.
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !buttons.cancel.hidden) send("cancel");
  });

  window.xbSetup = Object.freeze({ show });
  send("ready");
})();
