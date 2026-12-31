"use strict";
// The settings page, shown in a tab of its own (settings.html, src/settings.rs).
// Rust sends the current values and the section shown (xbs.show) and applies
// every change it is told of (st-* commands); this page only draws them. It
// keeps no state of its own but what is being typed: the search text, a box's
// text and the open "clear browsing data", "delete all saved passwords" or
// "delete this site's data" question.
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);

  const engines = [...document.querySelectorAll('input[name="s-engine"]')];
  // The user's own search engine.
  const customRow = $("s-engine-custom-row");
  const customLabel = $("s-engine-custom-name");
  const customName = $("s-custom-name");
  const customUrl = $("s-custom-url");
  const customRemove = $("s-custom-remove");
  const startups = [...document.querySelectorAll('input[name="s-startup"]')];
  const trackings = [...document.querySelectorAll('input[name="s-tracking"]')];
  const webrtcs = [...document.querySelectorAll('input[name="s-webrtc"]')];
  const appearances = [...document.querySelectorAll('input[name="s-appearance"]')];
  const themes = [...document.querySelectorAll('input[name="s-theme"]')];
  const themeDots = [...document.querySelectorAll("[data-theme-dot]")];
  const themePick = $("s-theme-pick");
  const themeCode = $("s-theme-code");
  const corners = [...document.querySelectorAll('input[name="s-corners"]')];
  const densities = [...document.querySelectorAll('input[name="s-density"]')];
  const bmbars = [...document.querySelectorAll('input[name="s-bmbar"]')];
  const languages = [...document.querySelectorAll('input[name="s-language"]')];
  const sleeps = [...document.querySelectorAll('input[name="s-sleep"]')];
  // Off unless told on.
  const recent = $("s-recent");
  const vertical = $("s-vertical");
  const autofill = $("s-autofill");
  const passwords = $("s-passwords");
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
  // Buttons that ask to be sure in their own row before they send `cmd`.
  const ask = (actions, open, row, yes, no, cmd, busy) => ({ actions: $(actions), open: $(open), row: $(row), yes: $(yes), no: $(no), cmd, busy });
  const clearRanges = [...document.querySelectorAll("input[name=s-clear-range]")];
  const clearAsk = ask("s-actions", "s-clear", "s-confirm", "s-yes", "s-no", "st-clear", xbT("browsing-data.clearing"));
  const passwordsAsk = ask("s-pw-actions", "s-pw-delete", "s-pw-confirm", "s-pw-yes", "s-pw-no", "st-delpasswords", xbT("settings.passwords.deleting"));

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

  const wallBox = $("s-wallpapers");
  const wallBehind = $("s-wallbehind");
  const drawGallery = window.xbGallery(wallBox, (id) => send("st-ntwall:" + id));
  wallBehind.addEventListener("change", () => send("st-ntbehind:" + (wallBehind.checked ? "1" : "0")));

  /** The wallpaper gallery and the switch under it. */
  function showWallpaper(d) {
    const choice = d.newtab && typeof d.newtab === "object" ? d.newtab : {};
    const drawn = wallBox.children.length;
    drawGallery(d.wallpapers, choice.wallpaper);
    wallBehind.checked = choice.behind_tabs !== false;
    // The names are Rust's: the search reads them once they are there.
    if (!drawn) for (const u of units) if (u.el.contains(wallBox)) u.text = u.el.textContent.replace(/\s+/g, " ");
  }

  const signin = $("s-signin");
  const signinNote = $("s-signin-note");
  const makeDefault = $("s-default");
  const defaultNote = $("s-default-note");
  const siteList = $("s-sites");
  const siteNote = $("s-sites-note");
  const containerList = $("s-containers");
  const addName = $("s-cadd-name");
  const addColor = $("s-cadd-color");
  const addButton = $("s-cadd");
  // The new tab page.
  const ntBackgrounds = [...document.querySelectorAll('input[name="s-ntbg"]')];
  const ntColour = $("s-ntcolour");
  const ntPick = $("s-ntpick");
  const ntRemovePicture = $("s-ntnopic");
  const ntShows = [...document.querySelectorAll('input[name="s-ntshow"]')];
  const ntRows = $("s-ntrows");
  const ntList = $("s-ntlist");
  const ntTitle = $("s-ntadd-title");
  const ntAddress = $("s-ntadd-address");
  const ntAdd = $("s-ntadd");
  // The shortcut's button the keyboard goes to once Rust has moved or removed
  // one: its row and what it does.
  let ntFocus = null;

  // "Toolbar buttons": a row for each thing with a place there, in Rust's order.
  const tbList = $("s-tblist");
  const tbRows = new Map([...tbList.children].map((row) => [row.dataset.tb, row]));
  // The item the last "Move" was on, said once Rust has moved it.
  let tbMoved = null;
  for (const row of tbRows.values()) {
    for (const b of row.querySelectorAll("button")) {
      const name = row.querySelector("[data-name]").textContent;
      b.setAttribute("aria-label", b.dataset.act === "up" ? xbT("settings.newtab.up-of", { name }) : xbT("settings.newtab.down-of", { name }));
    }
  }

  const MESSAGES = {
    "folder-ok": xbT("settings.msg.folder-ok"),
    "folder-reset": xbT("settings.msg.folder-reset"),
    "tracking-failed": xbT("settings.msg.tracking-failed"),
    "appearance-failed": xbT("settings.msg.appearance-failed"),
    "theme-color-bad": xbT("settings.msg.theme-color-bad"),
    "language-ok": xbT("settings.msg.language-ok"),
    "folder-bad": xbT("settings.msg.folder-bad"),
    "home-ok": xbT("settings.msg.home-ok"),
    "home-reset": xbT("settings.msg.home-reset"),
    "home-bad": xbT("settings.msg.home-bad"),
    "signin-failed": xbT("settings.msg.signin-failed"),
    "passwords-deleted": xbT("settings.msg.passwords-deleted"),
    "passwords-delete-failed": xbT("settings.msg.passwords-delete-failed"),
    "default-failed": xbT("settings.msg.default-failed"),
    "custom-ok": xbT("settings.msg.custom-ok"),
    "custom-removed": xbT("settings.msg.custom-removed"),
    "custom-name-bad": xbT("settings.msg.custom-name-bad"),
    "custom-url-bad": xbT("settings.msg.custom-url-bad"),
    "container-added": xbT("settings.msg.container-added"),
    "container-deleted": xbT("settings.msg.container-deleted"),
    "container-refused": xbT("settings.msg.container-refused"),
    "container-renamed": xbT("settings.msg.container-renamed"),
    "container-recolored": xbT("settings.msg.container-recolored"),
    "container-name-needed": xbT("settings.msg.container-name-needed"),
    "container-deleting": xbT("settings.msg.container-deleting"),
    "container-delete-later": xbT("settings.msg.container-delete-later"),
    "container-delete-full": xbT("settings.msg.container-delete-full"),
    "nt-added": xbT("settings.msg.nt-added"),
    "nt-full": xbT("settings.msg.nt-full"),
    "nt-address-bad": xbT("settings.msg.home-bad"),
    "nt-address-long": xbT("settings.msg.nt-address-long"),
    "nt-picture-bad": xbT("settings.msg.nt-picture-bad"),
    "nt-picture-large": xbT("settings.msg.nt-picture-large"),
    "nt-picture-failed": xbT("settings.msg.nt-picture-failed"),
    "nt-remove-failed": xbT("settings.msg.nt-remove-failed"),
    "toolbar-reset": xbT("settings.msg.toolbar-reset"),
  };
  // What became of one site's permissions or data.
  const SITE_MESSAGES = {
    "site-reset": (site) => xbT("settings.sites.reset-done", { site }),
    "site-reset-failed": (site) => xbT("settings.sites.reset-failed", { site }),
    "site-cleared": (site) => xbT("settings.sites.cleared", { site }),
    "site-clear-failed": (site) => xbT("settings.sites.clear-failed", { site }),
  };

  const str = (v) => (typeof v === "string" ? v : "");
  let section = "";
  // The folder box's text as "Apply" sent it (or as Rust has drawn it since),
  // until the answer: a box that reads otherwise has been typed in.
  let asked = null;

  function hideConfirm(q) {
    q.row.hidden = true;
    q.actions.hidden = false;
  }

  /** What the search shows: the units whose text holds every word typed, in
   *  every section; with nothing typed, the units of the section chosen. */
  function filter() {
    const words = search.value.split(/\s+/).filter(Boolean);
    const searching = words.length > 0;
    let count = 0;
    const shown = new Set();
    for (const u of [...units, ...keyUnits.values()]) {
      const hit = searching ? words.every((w) => has(u.text, w)) : u.section.dataset.section === section;
      u.el.hidden = !hit;
      if (hit) {
        count += 1;
        shown.add(u.section);
      }
    }
    for (const s of sections) s.hidden = !shown.has(s);
    // No empty box where the search matched no shortcut.
    keyList.hidden = [...keyList.children].every((li) => li.hidden);
    none.hidden = !searching || count > 0;
    // Told once per change of the text, not on every redraw.
    const said = searching ? xbT.plural("settings.found", count) : "";
    if (found.textContent !== said) found.textContent = said;
  }

  // Keyboard shortcuts (src/keymap.rs): a row per action, kept from one
  // drawing to the next so that the keyboard stays where it is.
  const keyList = $("s-keys");
  const keyLive = $("s-keys-live");
  const keyResetAll = $("s-keys-reset");
  /** id -> the row's search unit. */
  const keyUnits = new Map();
  /** The row Rust last said is being changed, as { id, why }, or null. */
  let keyEdit = null;
  /** The number of the last thing Rust said was done: each is told once. */
  let keySaid = 0;
  /** The same for the last time keys were asked for. */
  let keyAsked = 0;

  // Why keys were refused, by Rust's code.
  const KEY_REFUSALS = {
    modifier: xbT("settings.shortcuts.why-modifier"),
    typing: xbT("settings.shortcuts.why-typing"),
    tab: xbT("settings.shortcuts.why-tab"),
    esc: xbT("settings.shortcuts.why-esc"),
    enter: xbT("settings.shortcuts.why-enter"),
    windows: xbT("settings.shortcuts.why-windows"),
    unusable: xbT("settings.shortcuts.why-unusable"),
    menu: xbT("settings.shortcuts.why-menu"),
  };
  const refusal = (code) => (Object.hasOwn(KEY_REFUSALS, code) ? KEY_REFUSALS[code] : "");

  // In the same words twice running, a text still differs (by a space nobody
  // sees), so that a screen reader reads it again.
  function announce(el, text) {
    el.textContent = el.textContent === text ? text + "\u00a0" : text;
  }

  function keyRow(id) {
    const row = element("li", "set-row flex-wrap");
    row.dataset.id = id;
    const name = element("span", "set-text");
    name.dataset.part = "name";
    const keys = element("span", "text-right tabular-nums text-muted");
    keys.id = "s-key-is-" + id;
    keys.dataset.part = "keys";
    const actions = element("span", "flex gap-2");
    const edit = element("div", "flex w-full flex-wrap items-center gap-2");
    edit.dataset.part = "edit";
    edit.hidden = true;
    const say = element("span", "mr-auto leading-snug");
    say.id = "s-key-say-" + id;
    say.dataset.part = "say";
    edit.append(say);
    for (const [to, act, text] of [
      [actions, "change", xbT("settings.shortcuts.change")],
      [actions, "off", xbT("settings.shortcuts.turn-off")],
      [actions, "reset", xbT("settings.shortcuts.reset")],
      [edit, "take", xbT("settings.shortcuts.take")],
      [edit, "cancel", xbT("common.cancel")],
    ]) {
      const b = element("button", "btn btn-secondary", text);
      b.type = "button";
      b.dataset.act = act;
      b.setAttribute("aria-describedby", to === edit ? say.id : keys.id);
      to.append(b);
    }
    row.append(name, keys, actions, edit);
    return row;
  }

  /** `r`: { id, name, keys, changed }; `edit`: the change under way in this row, or null. */
  function drawKey(row, r, edit) {
    const name = str(r.name);
    const now = (Array.isArray(r.keys) ? r.keys : []).map(str).join(", ");
    const shown = now || xbT("settings.shortcuts.off");
    row.querySelector('[data-part="name"]').textContent = name;
    row.querySelector('[data-part="keys"]').textContent = shown;
    button(row, "change").setAttribute("aria-label", xbT("settings.shortcuts.change-label", { name }));
    button(row, "off").setAttribute("aria-label", xbT("settings.shortcuts.turn-off-label", { name }));
    button(row, "reset").setAttribute("aria-label", xbT("settings.shortcuts.reset-label", { name }));
    // The main menu keeps a key: it is how settings is reached.
    button(row, "off").hidden = !now || r.id === "menu";
    button(row, "reset").hidden = r.changed !== true;
    row.querySelector('[data-part="edit"]').hidden = !edit;
    const why = edit ? str(edit.why) : "";
    let say = "";
    if (why === "conflict") say = xbT("settings.shortcuts.taken", { keys: str(edit.keys), action: str(edit.holder) });
    else if (edit) say = why ? refusal(why) : xbT("settings.shortcuts.press");
    row.querySelector('[data-part="say"]').textContent = say;
    button(row, "take").hidden = why !== "conflict";
    keyUnits.get(r.id).text = name + " " + shown;
  }

  /** What Rust says was done: { n, code, name, keys, also }. */
  function keyNews(said) {
    const name = str(said.name);
    if (said.code === "set") return xbT("settings.shortcuts.said-set", { name, keys: str(said.keys) });
    if (said.code === "off") return xbT("settings.shortcuts.said-off", { name });
    if (said.code === "reset-all") return xbT("settings.shortcuts.said-reset-all");
    if (said.code === "cancelled") return xbT("settings.shortcuts.said-cancelled", { name });
    if (said.code !== "reset") return refusal(str(said.code));
    const also = str(said.also);
    return also ? xbT("settings.shortcuts.said-reset-also", { name, also }) : xbT("settings.shortcuts.said-reset", { name });
  }

  // Two texts elsewhere name keys: they stop doing so once those keys are not
  // the defaults. (The search's copy of the text follows.)
  function retext(el, text) {
    const old = el.textContent.replace(/\s+/g, " ");
    if (el.textContent === text) return;
    for (const u of units) if (u.el.contains(el)) u.text = u.text.replace(old, text);
    el.textContent = text;
  }

  function showShortcuts(data) {
    const d = data && typeof data === "object" ? data : {};
    const rows = (Array.isArray(d.rows) ? d.rows : []).filter((r) => r && typeof r.id === "string");
    const edit = d.edit && typeof d.edit === "object" ? d.edit : null;
    const held = document.activeElement;
    for (const r of rows) {
      let unit = keyUnits.get(r.id);
      if (!unit) {
        unit = { el: keyRow(r.id), section: keyList.closest("[data-section]"), text: "" };
        keyUnits.set(r.id, unit);
        keyList.append(unit.el);
      }
      drawKey(unit.el, r, edit && edit.id === r.id ? edit : null);
    }
    keyResetAll.setAttribute("aria-disabled", String(d.changed !== true));
    const asking = keyEdit && keyEdit.why === "conflict";
    keyEdit = edit ? { id: str(edit.id), why: str(edit.why) } : null;
    const row = keyEdit && keyUnits.get(keyEdit.id)?.el;
    // A new question takes the keyboard, on the answer that changes nothing.
    if (row && keyEdit.why === "conflict" && !asking) button(row, "cancel").focus();
    // A button that went away with the change does not take the keyboard along.
    else if (keyList.contains(held)) {
      const gone = held.closest("[hidden]");
      if (gone && keyList.contains(gone) && gone !== keyList) button(held.closest("li"), "change").focus();
    }
    const live = row ? row.querySelector('[data-part="say"]').textContent : "";
    if (edit && edit.n !== keyAsked) {
      keyAsked = edit.n;
      announce(keyLive, live);
    } else if (keyLive.textContent.trim() !== live) {
      keyLive.textContent = live;
    }
    if (d.said && d.said.n !== keySaid) {
      keySaid = d.said.n;
      status.textContent = keyNews(d.said);
    }
    const changed = (...ids) => rows.some((r) => r.changed === true && ids.includes(r.id));
    const tabs = changed("cycle-tab", "cycle-tab-back", "next-tab", "prev-tab");
    retext(document.querySelector('label[for="s-recent"]'), tabs ? xbT("settings.recent.own-keys") : xbT("settings.recent"));
    retext($("s-recent-hint"), tabs ? xbT("settings.recent.hint.own-keys") : xbT("settings.recent.hint"));
    const zoomed = changed("zoom-reset");
    retext($("s-zoom-hint"), zoomed ? xbT("settings.zoom.default.hint.own-keys") : xbT("settings.zoom.default.hint"));
  }

  function markSection() {
    for (const b of navItems) {
      if (b.dataset.nav === section) b.setAttribute("aria-current", "true");
      else b.removeAttribute("aria-current");
    }
    filter();
  }

  /** "Open Taser when Windows starts": what the registry holds now. */
  function showSignin(state, other) {
    signin.checked = state === "on" || state === "blocked";
    signin.disabled = state === "unreadable";
    let note = "";
    if (state === "blocked") note = xbT("settings.signin.blocked");
    else if (state === "unreadable") note = xbT("settings.signin.unreadable");
    else if (state === "elsewhere") note = other ? xbT("settings.signin.elsewhere", { path: other }) : xbT("settings.signin.elsewhere-unknown");
    signinNote.textContent = note;
    signinNote.hidden = !note;
  }

  /** "Make Taser the default": what Windows says now. No button where there
   *  is nothing to choose (Taser is the default, or Windows has no entry). */
  function showDefault(state, other) {
    let note = xbT("settings.default.hint");
    if (state === "default") note = xbT("settings.default.is-default");
    else if (state === "unregistered") note = xbT("settings.default.unregistered");
    else if (state === "unreadable") note = xbT("settings.default.unreadable");
    else if (state === "elsewhere") note = other ? xbT("settings.default.elsewhere", { path: other }) : xbT("settings.default.elsewhere-unknown");
    defaultNote.textContent = note;
    const gone = state === "default" || state === "unregistered";
    // The keyboard is not left on a button that goes away.
    if (gone && document.activeElement === makeDefault) defaultNote.focus();
    makeDefault.hidden = gone;
  }

  function element(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  /** A button of a site's row, named to a screen reader with the site. */
  function siteButton(text, act, kind, id) {
    const b = element("button", "btn " + kind, text);
    b.type = "button";
    b.id = id + "-" + act;
    b.dataset.act = act;
    b.setAttribute("aria-labelledby", b.id + " " + id);
    return b;
  }

  /** One site: its address, what it is allowed or refused, and the buttons.
   *  The addresses are the profile's text, drawn as text only. */
  function siteRow(site, n) {
    const id = "s-site-" + n;
    const row = element("li", "set-row flex-wrap");
    row.dataset.origin = str(site.origin);
    const text = element("div", "set-text");
    const name = element("span", "break-all", row.dataset.origin);
    name.id = id;
    const perms = (Array.isArray(site.perms) ? site.perms : []).map((p) => {
      const name = str(p.name);
      return p.allow === true ? xbT("settings.sites.allowed", { name }) : xbT("settings.sites.blocked", { name });
    });
    text.append(name, element("p", "set-hint", perms.join(" · ")));
    const actions = element("div", "flex flex-wrap gap-2");
    actions.dataset.part = "actions";
    actions.append(
      siteButton(xbT("settings.sites.reset"), "reset", "btn-secondary", id),
      siteButton(xbT("site.clear"), "ask", "btn-secondary", id),
    );
    // Deleting asks first.
    const ask = element("div", "flex w-full flex-wrap items-center gap-2");
    ask.dataset.part = "confirm";
    ask.hidden = true;
    const question = element("span", "mr-auto leading-snug", xbT("site.confirm"));
    question.id = id + "-question";
    const yes = siteButton(xbT("common.delete"), "yes", "btn-danger", id);
    const no = siteButton(xbT("common.cancel"), "no", "btn-secondary", id);
    yes.setAttribute("aria-describedby", question.id);
    no.setAttribute("aria-describedby", question.id);
    ask.append(question, yes, no);
    row.append(text, actions, ask);
    return row;
  }

  function asking(row, on) {
    row.querySelector('[data-part="actions"]').hidden = on;
    row.querySelector('[data-part="confirm"]').hidden = !on;
  }

  const button = (row, act) => row.querySelector('[data-act="' + act + '"]');

  /** The sites with saved permissions. Drawing them again keeps the question
   *  that is open and where the keyboard is (on the row that took its place,
   *  when its own row is gone). */
  function showSites(data) {
    const d = data && typeof data === "object" ? data : {};
    const sites = Array.isArray(d.sites) ? d.sites : [];
    const rows = [...siteList.children];
    const held = siteList.contains(document.activeElement) ? document.activeElement : null;
    const heldRow = held && held.closest("li");
    const heldAt = heldRow ? rows.indexOf(heldRow) : -1;
    const open = rows.find((r) => !r.querySelector('[data-part="confirm"]').hidden);
    const drawn = sites.map(siteRow);
    const find = (origin) => drawn.find((r) => r.dataset.origin === origin);
    siteList.replaceChildren(...drawn);
    siteList.hidden = drawn.length === 0;
    const again = open && find(open.dataset.origin);
    if (again) asking(again, true);
    if (heldRow) {
      const same = find(heldRow.dataset.origin);
      const target = same ? button(same, held.dataset.act) : drawn.length ? button(drawn[Math.min(heldAt, drawn.length - 1)], "reset") : $("s-sites-title");
      target.focus();
    }
    const state = str(d.state);
    let note = "";
    if (state === "loading") note = xbT("settings.sites.loading");
    else if (state === "failed") note = xbT("settings.sites.failed");
    else if (state === "private") note = xbT("settings.sites.private");
    else if (state === "read" && !drawn.length) note = xbT("settings.sites.none");
    else if (d.more === true) note = xbT("settings.sites.more", { n: String(drawn.length) });
    siteNote.textContent = note;
  }

  /** One container: its colour, name and "Delete", which asks first. */
  function containerRow(id) {
    const row = element("li", "set-row flex-wrap gap-2");
    row.dataset.id = String(id);
    const mark = element("span", "ctn-mark size-3 flex-none rounded-sm");
    mark.setAttribute("aria-hidden", "true");
    const name = element("input", "field min-w-0 flex-1");
    name.type = "text";
    name.maxLength = 32;
    name.spellcheck = false;
    name.autocomplete = "off";
    name.dataset.act = "name";
    const color = addColor.cloneNode(true);
    color.removeAttribute("id");
    color.disabled = false;
    color.dataset.act = "color";
    const remove = element("button", "btn btn-secondary", xbT("common.delete"));
    remove.type = "button";
    remove.dataset.act = "ask";
    const ask = element("div", "flex w-full flex-wrap items-center gap-2");
    ask.dataset.part = "confirm";
    ask.hidden = true;
    const question = element("span", "mr-auto leading-snug");
    question.id = "s-c-question-" + id;
    question.dataset.part = "question";
    const yes = element("button", "btn btn-danger", xbT("common.delete"));
    const no = element("button", "btn btn-secondary", xbT("common.cancel"));
    for (const [b, act] of [[yes, "yes"], [no, "no"]]) {
      b.type = "button";
      b.dataset.act = act;
      b.setAttribute("aria-describedby", question.id);
    }
    ask.append(question, yes, no);
    row.append(mark, name, color, remove, ask);
    return row;
  }

  function drawContainer(row, c) {
    const label = str(c.name);
    const name = button(row, "name");
    // What is being typed stays until it is sent.
    if (document.activeElement !== name || name.value === name.defaultValue || name.dataset.sent) name.value = label;
    name.defaultValue = label;
    delete name.dataset.sent;
    name.setAttribute("aria-label", xbT("settings.containers.name-of", { name: label }));
    const color = button(row, "color");
    color.value = str(c.color);
    color.setAttribute("aria-label", xbT("settings.containers.color-of", { name: label }));
    row.querySelector(".ctn-mark").dataset.color = str(c.color);
    button(row, "ask").setAttribute("aria-label", xbT("settings.containers.delete", { name: label }));
    row.querySelector('[data-part="question"]').textContent = xbT("settings.containers.confirm", { name: label });
  }

  function askingContainer(row, on) {
    button(row, "ask").hidden = on;
    row.querySelector('[data-part="confirm"]').hidden = !on;
  }

  /** The containers; `null` in a private window, which has none. Rows are
   *  kept from one drawing to the next, with what is typed in them. */
  function showContainers(data) {
    const d = data && typeof data === "object" ? data : null;
    $("s-c-private").hidden = d !== null;
    $("s-c-all").hidden = d === null;
    const list = d && Array.isArray(d.list) ? d.list.filter((c) => c && Number.isSafeInteger(c.id)) : [];
    const before = [...containerList.children];
    const rows = list.map((c) => {
      const row = before.find((r) => r.dataset.id === String(c.id)) || containerRow(c.id);
      drawContainer(row, c);
      return row;
    });
    // Moving a row takes the keyboard off it, so only a changed list is put in again.
    if (rows.length !== before.length || rows.some((r, i) => r !== before[i])) {
      const held = containerList.contains(document.activeElement) ? document.activeElement : null;
      const heldRow = held && held.closest("li");
      const heldAt = before.indexOf(heldRow);
      containerList.replaceChildren(...rows);
      if (held) {
        const next = rows[Math.min(heldAt, rows.length - 1)];
        if (rows.includes(heldRow)) held.focus();
        else if (next) button(next, "name").focus();
        else addName.focus();
      }
    }
    containerList.hidden = rows.length === 0;
    $("s-c-empty").hidden = d === null || rows.length > 0;
    const full = d !== null && d.full === true;
    const adding = [addName, addColor, addButton];
    if (full && adding.includes(document.activeElement) && rows.length) button(rows[rows.length - 1], "name").focus();
    for (const el of adding) el.disabled = full;
    $("s-c-full").hidden = !full;
  }

  /** One site's permissions were reset, or its data deleted. */
  function site(code, origin) {
    if (Object.hasOwn(SITE_MESSAGES, code)) status.textContent = SITE_MESSAGES[code](str(origin));
  }

  /** One of the user's own shortcuts, by its place in the list. Its name and
   *  address are the profile's text, put in boxes and labels only. */
  function shortcutRow(at) {
    const row = element("li", "set-row flex-wrap gap-2");
    row.dataset.at = String(at);
    const n = String(at + 1);
    for (const [act, size, length, label] of [
      ["title", "w-40", 64, xbT("settings.newtab.name-of", { n })],
      ["address", "flex-1", 2048, xbT("settings.newtab.address-of", { n })],
    ]) {
      const box = element("input", "field " + size);
      box.type = "text";
      box.maxLength = length;
      box.spellcheck = false;
      box.autocomplete = "off";
      box.dataset.act = act;
      box.setAttribute("aria-label", label);
      row.append(box);
    }
    const actions = element("div", "flex w-full justify-end gap-2");
    for (const [act, label] of [["up", xbT("settings.newtab.up")], ["down", xbT("settings.newtab.down")], ["remove", xbT("common.remove")]]) {
      const b = element("button", "btn btn-secondary", label);
      b.type = "button";
      b.dataset.act = act;
      actions.append(b);
    }
    row.append(actions);
    return row;
  }

  function drawShortcut(row, shortcut, at, count, refused) {
    const title = str(shortcut.title);
    const url = str(shortcut.url);
    for (const [act, value] of [["title", title], ["address", url]]) {
      const box = button(row, act);
      // What is being typed stays until it is sent, and what was refused
      // stays to be mended.
      if (!refused && (document.activeElement !== box || box.value === box.defaultValue || box.dataset.sent)) box.value = value;
      box.defaultValue = value;
      delete box.dataset.sent;
    }
    const name = title || url;
    button(row, "up").setAttribute("aria-label", xbT("settings.newtab.up-of", { name }));
    button(row, "down").setAttribute("aria-label", xbT("settings.newtab.down-of", { name }));
    button(row, "remove").setAttribute("aria-label", xbT("settings.newtab.remove-of", { name }));
    // The ends stay in reach of the keyboard: Rust ignores a move past them.
    button(row, "up").setAttribute("aria-disabled", String(at === 0));
    button(row, "down").setAttribute("aria-disabled", String(at === count - 1));
  }

  /** The new tab page's choices. */
  function showNewTab(data, code, keep) {
    const d = data && typeof data === "object" ? data : {};
    const picture = d.has_picture === true;
    for (const r of ntBackgrounds) {
      r.checked = r.value === d.background;
      if (r.value === "picture") r.disabled = !picture;
    }
    ntColour.value = str(d.colour);
    // `aria-disabled`, so the keyboard is not thrown off a button meanwhile.
    for (const b of [ntPick, ntRemovePicture]) b.setAttribute("aria-disabled", String(d.busy === true));
    // A copy that is there but cannot be read can be removed all the same.
    const broken = d.unreadable === true;
    $("s-ntbroken").hidden = !broken;
    if (!picture && !broken && document.activeElement === ntRemovePicture) ntPick.focus();
    ntRemovePicture.hidden = !picture && !broken;
    for (const s of ntShows) s.checked = d[s.value] === true;
    ntRows.value = String(d.rows);
    const list = Array.isArray(d.shortcuts) ? d.shortcuts.filter((s) => s && typeof s === "object") : [];
    // Rows are kept from one drawing to the next, with what is typed in them.
    while (ntList.children.length > list.length) ntList.lastElementChild.remove();
    while (ntList.children.length < list.length) ntList.append(shortcutRow(ntList.children.length));
    const refused = keep && (code === "nt-address-bad" || code === "nt-address-long");
    list.forEach((s, at) => drawShortcut(ntList.children[at], s, at, list.length, refused));
    ntList.hidden = list.length === 0;
    $("s-ntempty").hidden = list.length > 0;
    ntAdd.setAttribute("aria-disabled", String(list.length >= d.max_shortcuts));
    if (code === "nt-added") {
      ntTitle.value = "";
      ntAddress.value = "";
    }
    if (ntFocus) {
      const row = ntList.children[Math.min(ntFocus.at, list.length - 1)];
      (row ? button(row, ntFocus.act) : ntTitle).focus();
      ntFocus = null;
    }
  }

  /** The toolbar's rows: in the order chosen, each switch as it is. */
  function showToolbar(data) {
    const d = data && typeof data === "object" ? data : {};
    const order = (Array.isArray(d.order) ? d.order : []).filter((id) => tbRows.has(id));
    const hidden = Array.isArray(d.hidden) ? d.hidden : [];
    // A row that moves takes the keyboard off it: it is put back.
    const held = tbList.contains(document.activeElement) ? document.activeElement : null;
    order.forEach((id, at) => {
      const row = tbRows.get(id);
      if (tbList.children[at] !== row) tbList.insertBefore(row, tbList.children[at] || null);
      const on = row.querySelector("input");
      if (on) on.checked = !hidden.includes(id);
      // The ends stay in reach of the keyboard: a move past them is not sent.
      for (const b of row.querySelectorAll("button")) b.setAttribute("aria-disabled", String(at === (b.dataset.act === "up" ? 0 : order.length - 1)));
    });
    if (held && document.activeElement !== held) held.focus();
  }

  /** Where the item moved last now is, for the status line. */
  function movedText() {
    const row = tbRows.get(tbMoved);
    if (!row) return "";
    const name = (row.querySelector("[data-name]") || row.firstElementChild).textContent;
    return xbT("settings.toolbar.moved", { name, n: [...tbList.children].indexOf(row) + 1, total: tbList.children.length });
  }

  /** The user's own engine: its radio and "Delete" are there only while there
   *  is one. What is being typed in its two boxes stays, unless the change was
   *  their own. */
  function showCustom(name, url, code, keep) {
    customRow.hidden = !url;
    customRemove.hidden = !url;
    customLabel.textContent = name;
    const own = code === "custom-ok" || code === "custom-removed";
    for (const [box, value] of [[customName, name], [customUrl, url]]) {
      if (!keep || own || box.value === box.defaultValue) box.value = value;
      box.defaultValue = value;
    }
  }

  /** The theme color, the own color and the corners. */
  function showTheme(d, keep) {
    const refused = d.status === "theme-color-bad";
    for (const r of themes) r.checked = r.value === d.theme;
    for (const r of corners) r.checked = r.value === d.corners;
    const own = str(d.theme_color);
    themePick.value = own;
    // What is being typed stays, and so does a refused code, which is there
    // to be corrected: Tab has already left the field when the answer comes.
    if (!keep || (!refused && document.activeElement !== themeCode)) themeCode.value = own;
    const colors = new Map(Array.isArray(d.swatches) ? d.swatches : []);
    colors.set("custom", own);
    for (const dot of themeDots) {
      const color = colors.get(dot.dataset.themeDot);
      if (color) dot.style.setProperty("--dot", str(color));
      // (A plain background has no color: the dot's own grey.)
      else dot.style.removeProperty("--dot");
    }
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
    for (const r of webrtcs) r.checked = r.value === d.webrtc;
    for (const r of appearances) r.checked = r.value === d.appearance;
    showTheme(d, keep);
    for (const r of densities) r.checked = r.value === d.density;
    for (const r of bmbars) r.checked = r.value === d.bookmarks_bar;
    showToolbar(d.toolbar);
    for (const r of languages) r.checked = r.value === d.language;
    showSignin(str(d.signin), str(d.signin_other));
    showDefault(str(d.default_browser), str(d.default_other));
    showSites(d.sites);
    showContainers(d.containers);
    showNewTab(d.newtab, str(d.status), keep);
    showWallpaper(d);
    for (const r of sleeps) r.checked = r.value === d.sleep_tabs;
    recent.checked = d.ctrl_tab_recent === true;
    vertical.checked = d.vertical_tabs === true;
    // "Clear browsing data" and the saved passwords are the normal profile's: no row for them in a private window.
    for (const q of [clearAsk, passwordsAsk]) q.open.closest(".set-row").hidden = d.private === true;
    autofill.checked = d.autofill !== false;
    passwords.checked = d.save_passwords === true;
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
    showShortcuts(d.shortcuts);
    const code = str(d.status);
    showCustom(str(d.custom_name), str(d.custom_url), code, keep);
    if (code === "container-added") addName.value = "";
    // What is being typed in the folder box stays, unless the change was its own.
    // Nor does a late answer replace what was typed since "Apply".
    const retyped = keep && asked !== null && folder.value !== asked;
    if (!retyped && (!keep || (code.startsWith("folder") && code !== "folder-bad") || document.activeElement !== folder)) {
      folder.value = str(d.folder);
      if (asked !== null) asked = folder.value;
    }
    if (code.startsWith("folder")) asked = null;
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
      hideConfirm(clearAsk);
      hideConfirm(passwordsAsk);
      status.textContent = "";
      // After a language change the page comes back where it was picked.
      const first = code === "language-ok" ? languages.find((r) => r.checked) : null;
      (first || navItems.find((b) => b.dataset.nav === section)).focus();
    }
    if (code) status.textContent = code === "toolbar-moved" ? movedText() : MESSAGES[code] || "";
  }

  /** "Clear browsing data" has finished (`ok`: all of it). */
  function cleared(ok) {
    status.textContent = ok === true ? xbT("browsing-data.cleared-range") : xbT("browsing-data.cleared-range-partly");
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
  // Rust checks both; a line break (which no box can hold) keeps them apart.
  const applyCustom = () => send("st-custom:" + customName.value.trim() + "\n" + customUrl.value.trim());
  $("s-custom-save").addEventListener("click", applyCustom);
  for (const box of [customName, customUrl]) {
    box.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !e.isComposing) {
        e.preventDefault();
        applyCustom();
      }
    });
  }
  customRemove.addEventListener("click", () => {
    // The button goes away with the engine: focus must not go with it.
    customName.focus();
    send("st-customremove");
  });
  for (const r of startups) r.addEventListener("change", () => r.checked && send("st-startup:" + r.value));
  for (const r of trackings) r.addEventListener("change", () => r.checked && send("st-tracking:" + r.value));
  for (const r of webrtcs) r.addEventListener("change", () => r.checked && send("st-webrtc:" + r.value));
  for (const r of appearances) r.addEventListener("change", () => r.checked && send("st-appearance:" + r.value));
  for (const r of themes) r.addEventListener("change", () => r.checked && send("st-theme:" + r.value));
  themePick.addEventListener("change", () => send("st-themecolor:" + themePick.value));
  themeCode.addEventListener("change", () => send("st-themecolor:" + themeCode.value.trim()));
  for (const r of corners) r.addEventListener("change", () => r.checked && send("st-corners:" + r.value));
  for (const r of densities) r.addEventListener("change", () => r.checked && send("st-density:" + r.value));
  for (const r of bmbars) r.addEventListener("change", () => r.checked && send("st-bmbar:" + r.value));
  $("s-theme-reset").addEventListener("click", () => send("st-themereset"));
  for (const r of languages) r.addEventListener("change", () => r.checked && send("st-language:" + r.value));
  signin.addEventListener("change", () => send("st-signin:" + (signin.checked ? "1" : "0")));
  makeDefault.addEventListener("click", () => send("st-default"));
  // One listener for the rows, which are drawn again and again.
  siteList.addEventListener("click", (e) => {
    const b = e.target instanceof Element ? e.target.closest("button") : null;
    const row = b && b.closest("li");
    if (!row) return;
    const origin = row.dataset.origin;
    if (b.dataset.act === "reset") send("st-sitereset:" + origin);
    else if (b.dataset.act === "ask") {
      asking(row, true);
      button(row, "no").focus();
    } else {
      if (b.dataset.act === "yes") send("st-siteclear:" + origin);
      asking(row, false);
      button(row, "ask").focus();
    }
  });
  siteList.addEventListener("keydown", (e) => {
    const row = e.target instanceof Element ? e.target.closest("li") : null;
    if (e.key === "Escape" && row && !row.querySelector('[data-part="confirm"]').hidden) {
      e.preventDefault();
      asking(row, false);
      button(row, "ask").focus();
    }
  });
  containerList.addEventListener("click", (e) => {
    const b = e.target instanceof Element ? e.target.closest("button") : null;
    const row = b && b.closest("li");
    if (!row) return;
    if (b.dataset.act === "ask") {
      askingContainer(row, true);
      button(row, "no").focus();
      return;
    }
    askingContainer(row, false);
    button(row, "ask").focus();
    if (b.dataset.act === "yes") send("st-cdel:" + row.dataset.id);
  });
  containerList.addEventListener("change", (e) => {
    const el = e.target instanceof Element ? e.target : null;
    const row = el && el.closest("li");
    if (!row) return;
    if (el.dataset.act === "name") {
      el.dataset.sent = "1";
      send("st-cname:" + row.dataset.id + ":" + el.value.trim());
    } else if (el.dataset.act === "color") send("st-ccolor:" + row.dataset.id + ":" + el.value);
  });
  containerList.addEventListener("keydown", (e) => {
    const row = e.target instanceof Element ? e.target.closest("li") : null;
    if (e.key === "Escape" && row && !row.querySelector('[data-part="confirm"]').hidden) {
      e.preventDefault();
      askingContainer(row, false);
      button(row, "ask").focus();
    }
  });
  const addContainer = () => {
    const name = addName.value.trim();
    if (name) send("st-cadd:" + addColor.value + ":" + name);
    else addName.focus();
  };
  addButton.addEventListener("click", addContainer);
  addName.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.isComposing) {
      e.preventDefault();
      addContainer();
    }
  });
  // What was said of the last command is not said of this one.
  const sendNt = (command) => {
    status.textContent = "";
    send(command);
  };
  for (const r of ntBackgrounds) r.addEventListener("change", () => r.checked && sendNt("st-ntbg:" + r.value));
  ntColour.addEventListener("change", () => sendNt("st-ntcolor:" + ntColour.value));
  const free = (b) => b.getAttribute("aria-disabled") !== "true";
  ntPick.addEventListener("click", () => free(ntPick) && sendNt("st-ntpick"));
  ntRemovePicture.addEventListener("click", () => free(ntRemovePicture) && sendNt("st-ntnopic"));
  for (const s of ntShows) s.addEventListener("change", () => sendNt("st-ntshow:" + s.value + ":" + (s.checked ? "1" : "0")));
  ntRows.addEventListener("change", () => sendNt("st-ntrows:" + ntRows.value));
  $("s-ntreset").addEventListener("click", () => sendNt("st-ntreset"));
  tbList.addEventListener("change", (e) => {
    const box = e.target instanceof HTMLInputElement ? e.target : null;
    if (box) send("st-tbshow:" + box.closest("li").dataset.tb + ":" + (box.checked ? "1" : "0"));
  });
  tbList.addEventListener("click", (e) => {
    const b = e.target instanceof Element ? e.target.closest("button") : null;
    if (!b || !free(b)) return;
    tbMoved = b.closest("li").dataset.tb;
    sendNt("st-tbmove:" + tbMoved + ":" + b.dataset.act);
  });
  $("s-tbreset").addEventListener("click", () => sendNt("st-tbreset"));
  // A line break (which no box can hold) keeps the two apart.
  const addShortcut = () => {
    const address = ntAddress.value.trim();
    if (!address) ntAddress.focus();
    else sendNt("st-ntadd:" + ntTitle.value.trim() + "\n" + address);
  };
  ntAdd.addEventListener("click", addShortcut);
  for (const box of [ntTitle, ntAddress]) {
    box.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !e.isComposing) {
        e.preventDefault();
        addShortcut();
      }
    });
  }
  ntList.addEventListener("change", (e) => {
    const row = e.target instanceof Element ? e.target.closest("li") : null;
    if (!row) return;
    const title = button(row, "title");
    const address = button(row, "address");
    title.dataset.sent = "1";
    address.dataset.sent = "1";
    sendNt("st-ntedit:" + row.dataset.at + "\n" + title.value.trim() + "\n" + address.value.trim());
  });
  ntList.addEventListener("click", (e) => {
    const b = e.target instanceof Element ? e.target.closest("button") : null;
    const row = b && b.closest("li");
    if (!row || !free(b)) return;
    const at = Number(row.dataset.at);
    const act = b.dataset.act;
    if (act === "remove") {
      ntFocus = { at, act };
      sendNt("st-ntdel:" + at);
    } else {
      ntFocus = { at: act === "up" ? at - 1 : at + 1, act };
      sendNt("st-ntmove:" + at + ":" + act);
    }
  });

  // Shown again (another tab or window was in front): what Windows and the
  // profile hold may have changed meanwhile, so it is asked for anew. (No
  // section is named: Rust may have chosen another since the last drawing.)
  const shownAgain = () => {
    if (document.visibilityState === "visible" && section) send("st-shown");
  };
  document.addEventListener("visibilitychange", shownAgain);
  window.addEventListener("focus", shownAgain);
  for (const r of sleeps) r.addEventListener("change", () => r.checked && send("st-sleep:" + r.value));
  recent.addEventListener("change", () => send("st-recenttabs:" + (recent.checked ? "1" : "0")));
  vertical.addEventListener("change", () => send("st-vertical:" + (vertical.checked ? "1" : "0")));
  autofill.addEventListener("change", () => send("st-autofill:" + (autofill.checked ? "1" : "0")));
  passwords.addEventListener("change", () => send("st-passwords:" + (passwords.checked ? "1" : "0")));
  zoom.addEventListener("change", () => send("st-zoom:" + zoom.value));
  for (const s of switches) s.el.addEventListener("change", () => send(s.cmd + ":" + (s.el.checked ? "1" : "0")));
  askDownload.addEventListener("change", () => send("st-askdownload:" + (askDownload.checked ? "1" : "0")));
  exitClear.addEventListener("change", () => send("st-exitclear:" + (exitClear.checked ? "1" : "0")));
  for (const k of kinds) k.el.addEventListener("change", () => send(k.cmd + ":" + (k.el.checked ? "1" : "0")));
  // A folder is looked for before it is answered: the last answer goes now.
  const applyFolder = () => {
    status.textContent = "";
    asked = folder.value;
    send("st-folder:" + folder.value.trim());
  };
  $("s-folder-apply").addEventListener("click", applyFolder);
  $("s-folder-reset").addEventListener("click", () => {
    asked = null;
    send("st-folder:");
  });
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

  for (const q of [clearAsk, passwordsAsk]) {
    q.open.addEventListener("click", () => {
      q.actions.hidden = true;
      q.row.hidden = false;
      if (q !== clearAsk) return q.no.focus();
      // Asked anew each time: all of it, and the keyboard where the time is picked.
      const all = clearRanges.find((r) => r.value === "all");
      all.checked = true;
      all.focus();
    });
    q.yes.addEventListener("click", () => {
      hideConfirm(q);
      status.textContent = q.busy;
      send(q === clearAsk ? q.cmd + ":" + clearRanges.find((r) => r.checked).value : q.cmd);
      q.open.focus();
    });
    q.no.addEventListener("click", () => {
      hideConfirm(q);
      q.open.focus();
    });
  }
  // Esc backs out of the question the keyboard is in, or else of any open one.
  document.addEventListener("keydown", (e) => {
    const open = [clearAsk, passwordsAsk].filter((q) => !q.row.hidden);
    const q = open.find((o) => o.row.contains(document.activeElement)) || open[0];
    if (e.key === "Escape" && q) {
      e.preventDefault();
      hideConfirm(q);
      q.open.focus();
    }
  });

  // Keyboard shortcuts.
  const KEY_ACTS = { change: "st-keychange", off: "st-keyoff", reset: "st-keyreset" };
  keyList.addEventListener("click", (e) => {
    const b = e.target instanceof Element ? e.target.closest("button") : null;
    const row = b && b.closest("li");
    if (!row) return;
    pressed = null;
    // Emptied, so that the same answer twice is told twice.
    status.textContent = "";
    if (b.dataset.act === "take") send("st-keytake");
    else if (b.dataset.act === "cancel") send("st-keycancel");
    else if (Object.hasOwn(KEY_ACTS, b.dataset.act)) {
      // Found by the search from elsewhere: Rust waits for keys only here.
      if (section !== "shortcuts") send("st-section:shortcuts");
      b.focus();
      send(KEY_ACTS[b.dataset.act] + ":" + row.dataset.id);
    }
  });
  keyList.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && keyEdit && keyEdit.why === "conflict") {
      e.preventDefault();
      send("st-keycancel");
    }
  });
  // The keyboard moved on to something else: stop waiting for it.
  const leave = (target) => {
    const row = keyEdit && keyUnits.get(keyEdit.id)?.el;
    if (row && !row.contains(target)) send("st-keycancel");
  };
  // Not at a press of the pointer on a button of the list: its click moves or
  // ends the wait. Giving up at the press would redraw the list, and could
  // move the button from under the pointer before the click.
  let pressed = null;
  document.addEventListener("pointerdown", (e) => {
    const b = e.button === 0 && e.target instanceof Element ? e.target.closest("button") : null;
    pressed = b && keyList.contains(b) ? b : null;
  });
  // Released without a click (dragged off it): the keyboard has moved after all.
  const released = () =>
    setTimeout(() => {
      if (!pressed) return;
      pressed = null;
      leave(document.activeElement);
    });
  document.addEventListener("pointerup", released);
  document.addEventListener("pointercancel", released);
  document.addEventListener("focusin", (e) => {
    if (e.target !== pressed) leave(e.target);
  });
  keyResetAll.addEventListener("click", () => {
    if (keyResetAll.getAttribute("aria-disabled") === "true") return;
    status.textContent = "";
    send("st-keyresetall");
  });
  // While new keys are waited for, no key does anything else here. Rust takes
  // the shortcuts before the page sees them; what arrives is a key that cannot
  // be one, or Esc.
  const MODIFIER_KEYS = new Set(["Shift", "Control", "Alt", "AltGraph", "Meta", "CapsLock", "NumLock", "ScrollLock"]);
  document.addEventListener(
    "keydown",
    (e) => {
      if (!keyEdit || keyEdit.why === "conflict" || MODIFIER_KEYS.has(e.key)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (e.repeat) return;
      if (e.key === "Escape") send("st-keycancel");
      else if (!e.ctrlKey && !e.altKey) {
        keyLive.textContent = "";
        send("st-keyplain:" + (e.key === "Tab" ? "tab" : "other"));
      }
    },
    true,
  );

  window.xbs = Object.freeze({ show, cleared, site });
  // Ready once the page's script has run: Rust then sends what to draw.
  send("st-ready");
})();
