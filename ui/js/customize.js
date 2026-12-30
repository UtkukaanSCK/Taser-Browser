"use strict";
// The "Customize" panel (src/customize.rs): the look's choices, docked beside
// the new tab page. Rust says what each is set to; a choice made here goes back
// as the settings page's own command behind "cz-set:", and this only draws.
(() => {
  const send = (msg) => window.ipc.postMessage(msg);
  const set = (command) => send("cz-set:" + command);
  const $ = (id) => document.getElementById(id);
  const str = (v) => (typeof v === "string" ? v : "");

  const panel = $("customize");
  const all = (selector) => [...panel.querySelectorAll(selector)];
  const backgrounds = all("[data-cz-bg]");
  const appearances = all('[name="cz-appearance"]');
  const themes = all('[name="cz-theme"]');
  const corners = all('[name="cz-corners"]');
  const densities = all('[name="cz-density"]');
  const shows = all('[name="cz-ntshow"]');
  const rows = all('[name="cz-ntrows"]');
  const dots = all("[data-theme-dot]");
  const colour = $("cz-colour");
  const themePick = $("cz-theme-pick");
  const behind = $("cz-behind");
  const pick = $("cz-pick");
  const status = $("cz-status");
  const drawGallery = window.xbGallery($("cz-wallpapers"), (id) => set("st-ntwall:" + id));

  // What can go wrong with a choice made here; other codes say nothing.
  const MESSAGES = new Map([
    ["appearance-failed", xbT("settings.msg.appearance-failed")],
    ["theme-color-bad", xbT("settings.msg.theme-color-bad")],
    ["nt-picture-bad", xbT("settings.msg.nt-picture-bad")],
    ["nt-picture-large", xbT("settings.msg.nt-picture-large")],
    ["nt-picture-failed", xbT("settings.msg.nt-picture-failed")],
  ]);

  const chosen = (radios, value) => {
    for (const r of radios) r.checked = r.value === value;
  };

  /** Draws the view, opening the panel if it is not up. */
  function show(data) {
    const d = data && typeof data === "object" ? data : {};
    const tab = d.newtab && typeof d.newtab === "object" ? d.newtab : {};
    const opened = panel.hidden;
    panel.hidden = false;
    // The gallery first: what is behind the page is one group with it.
    drawGallery(d.wallpapers, tab.wallpaper);
    for (const r of backgrounds) {
      r.checked = r.value === tab.background;
      if (r.value === "picture") r.disabled = tab.has_picture !== true;
    }
    colour.value = str(tab.colour);
    // `aria-disabled`, so the keyboard is not thrown off the button meanwhile.
    pick.setAttribute("aria-disabled", String(tab.busy === true));
    behind.checked = tab.behind_tabs !== false;
    chosen(appearances, d.appearance);
    chosen(themes, d.theme);
    chosen(corners, d.corners);
    chosen(densities, d.density);
    chosen(rows, String(tab.rows));
    for (const s of shows) s.checked = tab[s.value] === true;
    const own = str(d.theme_color);
    themePick.value = own;
    const colors = new Map(Array.isArray(d.swatches) ? d.swatches : []);
    colors.set("custom", own);
    for (const dot of dots) {
      const color = colors.get(dot.dataset.themeDot);
      if (color) dot.style.setProperty("--dot", str(color));
      // (A plain background has no color: the dot's own grey.)
      else dot.style.removeProperty("--dot");
    }
    status.textContent = MESSAGES.get(d.status) || "";
    if (opened) $("cz-title").focus();
  }

  for (const r of backgrounds) r.addEventListener("change", () => r.checked && set("st-ntbg:" + r.value));
  for (const r of appearances) r.addEventListener("change", () => r.checked && set("st-appearance:" + r.value));
  for (const r of themes) r.addEventListener("change", () => r.checked && set("st-theme:" + r.value));
  for (const r of corners) r.addEventListener("change", () => r.checked && set("st-corners:" + r.value));
  for (const r of densities) r.addEventListener("change", () => r.checked && set("st-density:" + r.value));
  for (const r of rows) r.addEventListener("change", () => r.checked && set("st-ntrows:" + r.value));
  for (const s of shows) s.addEventListener("change", () => set("st-ntshow:" + s.value + ":" + (s.checked ? "1" : "0")));
  colour.addEventListener("change", () => set("st-ntcolor:" + colour.value));
  themePick.addEventListener("change", () => set("st-themecolor:" + themePick.value));
  behind.addEventListener("change", () => set("st-ntbehind:" + (behind.checked ? "1" : "0")));
  pick.addEventListener("click", () => pick.getAttribute("aria-disabled") !== "true" && set("st-ntpick"));
  $("cz-reset").addEventListener("click", () => set("st-themereset"));
  $("cz-all").addEventListener("click", () => send("cz-settings"));
  $("cz-close").addEventListener("click", () => send("ov-esc"));

  document.addEventListener("xb-clear", () => {
    panel.hidden = true;
  });
  window.xbCustomize = Object.freeze({ show });
})();
