"use strict";
// The main menu and a tab's context menu in the overlay webview. Rust
// decides when one is shown and where (xbm.show, xbm.tab); this page draws
// it, moves the highlight with the keys and reports the choice. Esc is the
// overlay's own (overlay.js: "ov-esc").
(() => {
  const send = (msg) => window.ipc.postMessage(msg);
  const menu = document.getElementById("menu");
  const zoom = document.getElementById("m-zoom");
  const pin = document.getElementById("m-pin");
  const stops = [...menu.querySelectorAll("[data-stop]")];
  const tabMenu = document.getElementById("tab-menu");
  const tabPin = document.getElementById("t-pin");
  const tabClose = document.getElementById("t-close");

  const visible = () => !menu.hidden;

  const pinText = (pinned) => (pinned ? "Sekmenin sabitlemesini kaldır" : "Sekmeyi sabitle");

  // `pinned`: whether the active tab is pinned (the pin item's wording).
  function show(percent, pinned) {
    menu.hidden = false;
    setZoom(percent);
    pin.textContent = pinText(pinned === true);
    stops[0].focus();
  }

  function setZoom(percent) {
    const p = Number.isSafeInteger(percent) && percent > 0 ? percent : 100;
    zoom.textContent = "%" + p;
    zoom.setAttribute("aria-label", `Yakınlaştırma yüzde ${p}, sıfırla`);
  }

  function hide() {
    menu.hidden = true;
  }

  function move(delta) {
    const at = stops.indexOf(document.activeElement);
    const next = at < 0 ? (delta > 0 ? 0 : stops.length - 1) : (at + delta + stops.length) % stops.length;
    stops[next].focus();
  }

  for (const b of menu.querySelectorAll("button[data-item]")) {
    b.addEventListener("click", () => send("menu-pick:" + b.dataset.item));
  }

  document.addEventListener("keydown", (e) => {
    if (!visible() || e.isComposing) return;
    const plain = !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
    let handled = true;
    if (plain && e.key === "ArrowDown") move(1);
    else if (plain && e.key === "ArrowUp") move(-1);
    else if (plain && e.key === "Home") stops[0].focus();
    else if (plain && e.key === "End") stops[stops.length - 1].focus();
    else if (e.key === "Tab" && !e.ctrlKey && !e.altKey) move(e.shiftKey ? -1 : 1);
    else if (plain && document.activeElement === zoom && e.key === "ArrowLeft") send("menu-pick:zoom-out");
    else if (plain && document.activeElement === zoom && e.key === "ArrowRight") send("menu-pick:zoom-in");
    // Ctrl+F and Ctrl+P: WebView2 would answer them in this page.
    else if (e.ctrlKey && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "f") send("menu-pick:find");
    else if (e.ctrlKey && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "p") send("menu-pick:print");
    else handled = false;
    if (handled) e.preventDefault();
  });

  // The tab menu: `view` is { id, pinned } from Rust (strip.rs). Its items
  // name the tab Rust drew it for; Rust checks the id again.
  let tabId = null;

  function tab(view) {
    if (!view || !Number.isSafeInteger(view.id) || view.id < 0) return;
    tabId = view.id;
    tabPin.textContent = pinText(view.pinned === true);
    tabClose.hidden = view.pinned === true;
    tabMenu.hidden = false;
    tabPin.focus();
  }

  const tabItems = () => [tabPin, tabClose].filter((b) => !b.hidden);

  tabPin.addEventListener("click", () => {
    if (tabId !== null) send("pin:" + tabId);
  });
  tabClose.addEventListener("click", () => {
    if (tabId !== null) send("tab-close:" + tabId);
  });
  tabMenu.addEventListener("keydown", (e) => {
    if (e.isComposing) return;
    const items = tabItems();
    const at = items.indexOf(document.activeElement);
    const plain = !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
    let to = null;
    if (plain && (e.key === "ArrowDown" || e.key === "ArrowUp")) to = at + (e.key === "ArrowDown" ? 1 : -1);
    else if (e.key === "Tab" && !e.ctrlKey && !e.altKey) to = at + (e.shiftKey ? -1 : 1);
    else if (plain && e.key === "Home") to = 0;
    else if (plain && e.key === "End") to = items.length - 1;
    if (to === null) return;
    e.preventDefault();
    items[(to + items.length) % items.length].focus();
  });

  // Focus moved elsewhere (the strip, the page): the menu closes.
  window.addEventListener("blur", () => {
    if (visible() || !tabMenu.hidden) send("ov-close");
  });
  document.addEventListener("xb-clear", () => {
    hide();
    tabMenu.hidden = true;
    tabId = null;
  });

  window.xbm = Object.freeze({ show, zoom: setZoom, tab });
})();
