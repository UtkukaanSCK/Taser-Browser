"use strict";
// Scroll-driven parts of the page. The scroll position is the only clock:
// each scene gets --p (0 to 1), and the tabs travel from the strip into the
// column with the "column" scene. Positions follow the scroll with a short
// deceleration. With reduced motion nothing travels: the tabs change place in
// one step, under a short cross-fade.
(() => {
  const root = document.documentElement;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  // The same question as the --gutter rule in site.css.
  const columnFits = matchMedia("(min-height: 32.5rem)");
  // The same question as the folded column's rules in site.css.
  const columnFolds = matchMedia("(min-width: 64rem)");
  const SETTLE_MS = 90; // time constant of the deceleration
  const FOLD_MS = 300; // --duration-medium
  const FADE_MS = 200;

  const nav = document.querySelector("nav");
  const items = [...nav.querySelectorAll("li")].map((el) => ({
    el,
    chip: el.classList.contains("group"),
    link: el.querySelector("a"),
    button: el.querySelector("button"),
    color: el.dataset.color,
  }));
  const tabs = items.filter((item) => !item.chip);
  const chips = items.filter((item) => item.chip);
  const sections = tabs.map((tab) => document.querySelector(tab.link.hash));
  // A tab belongs to the chip before it as long as the colours match.
  for (const chip of chips) {
    chip.tabs = tabs.filter((tab) => tab.color === chip.color);
    chip.folded = 0;
    chip.foldTo = 0;
    for (const tab of chip.tabs) tab.chipItem = chip;
  }
  const scenes = [...document.querySelectorAll(".scene")].map((el) => ({
    el,
    stage: el.querySelector(".stage"),
    demo: el.querySelector(".demo") || el.querySelector(".copy"),
    name: el.dataset.scene,
    p: null,
    drawn: null,
  }));
  const scene = (name) => scenes.find((s) => s.name === name);

  const column = document.querySelector(".column");
  const title = document.querySelector("[data-title]");
  const address = document.querySelector(".address");
  const addressText = document.querySelector(".address-text");
  const addressNote = document.querySelector(".address-note");
  const foldRow = document.querySelector("[data-fold]");
  const colors = document.querySelector(".colors");

  const clamp = (x) => Math.min(1, Math.max(0, x));
  const smooth = (x) => x * x * (3 - 2 * x);

  let size = null;
  let active = -1;
  let last = 0;
  let frame = 0;
  let columnState = null;

  // Focus on something that goes away moves to the current tab, not to nowhere.
  function hide(el, hidden) {
    if (hidden && active >= 0 && el.contains(document.activeElement)) {
      tabs[active].link.focus({ preventScroll: true });
    }
    el.hidden = hidden;
  }

  function measure() {
    const tab = tabs[0].el;
    // First, because they change how tall their scenes are.
    hide(foldRow, !columnFits.matches || !columnFolds.matches);
    hide(colors, !columnFits.matches);
    const chrome = document.querySelector(".toolbar").getBoundingClientRect().bottom;
    size = {
      chrome,
      tabWidth: tab.getBoundingClientRect().width, // not a whole number of pixels
      tabHeight: tab.getBoundingClientRect().height,
      chipHeight: parseFloat(getComputedStyle(chips[0].el).height),
      navTop: parseFloat(getComputedStyle(nav).paddingTop),
      viewport: innerHeight,
    };
    for (const s of scenes) {
      s.el.classList.remove("flow");
      s.el.classList.toggle("flow", s.stage.offsetHeight > size.viewport - chrome + 1);
    }
  }

  // How far the reader is through a scene.
  function progress(s) {
    const box = s.el.getBoundingClientRect();
    const travel = box.height - s.stage.offsetHeight;
    if (travel > 40) return clamp((size.chrome - box.top) / (travel * 0.9));
    const top = s.demo.getBoundingClientRect().top;
    return clamp((size.viewport * 0.9 - top) / (size.viewport * 0.6));
  }

  function placeTabs(travel, grouped) {
    const count = tabs.length;
    const lag = 0.6 / (count - 1); // the last tab leaves at 0.6 of the way
    const span = 1 - lag * (count - 1);
    let y = size.chrome + 8 - size.navTop;
    let index = 0;
    for (const item of items) {
      if (item.chip) {
        hide(item.el, grouped === 0);
        item.el.style.setProperty("--grouped", grouped);
        item.el.style.transform = `translateY(${size.navTop + y + 2}px)`;
        y += grouped * (size.chipHeight + 2);
        continue;
      }
      const t = clamp((travel - index * lag) / span);
      // Left along the strip first, then down behind the toolbar.
      const across = smooth(clamp(t / 0.55));
      const down = smooth(clamp((t - 0.45) / 0.55));
      const folded = item.chipItem ? smooth(item.chipItem.folded) * grouped : 0;
      const style = item.el.style;
      style.zIndex = count - index;
      style.setProperty("--across", across);
      style.transform = `translate(${-index * size.tabWidth * across}px, ${(y - folded * 12) * down}px)`;
      style.opacity = 1 - folded;
      style.visibility = folded === 1 ? "hidden" : "";
      if (item.color) style.setProperty("--grouped", grouped);
      y += (1 - folded) * size.tabHeight;
      index += 1;
    }
    column.style.setProperty("--fill", smooth(clamp(travel / 0.6)));
    root.classList.toggle("in-column", travel > 0.97);
  }

  function clearTabs() {
    for (const item of items) {
      item.el.removeAttribute("style");
      if (item.chip) hide(item.el, true);
    }
    column.style.setProperty("--fill", 0);
    root.classList.remove("in-column");
  }

  function markActive() {
    const line = size.chrome + (size.viewport - size.chrome) * 0.4;
    let now = 0;
    sections.forEach((section, i) => {
      if (section.getBoundingClientRect().top <= line) now = i;
    });
    if (scrollY + innerHeight >= root.scrollHeight - 2) now = sections.length - 1;
    if (now === active) return;
    active = now;
    tabs.forEach((tab, i) => {
      if (i === now) tab.link.setAttribute("aria-current", "true");
      else tab.link.removeAttribute("aria-current");
    });
    title.textContent = tabs[now].link.textContent.trim();
    addressText.textContent = location.host + location.pathname + (now ? tabs[now].link.hash : "");
    address.setAttribute("aria-label", `${address.dataset.tip}: ${addressText.textContent}`);
    addressNote.textContent = "";
  }

  function draw(time) {
    frame = 0;
    const step = last ? time - last : 0;
    last = time;
    let moving = false;

    // Every position is read before anything is drawn.
    const targets = scenes.map(progress);
    markActive();
    scenes.forEach((s, i) => {
      const target = reduced.matches ? Math.round(targets[i]) : targets[i];
      if (s.p === null || reduced.matches) s.p = target;
      else s.p += (target - s.p) * (1 - Math.exp(-(step || 16) / SETTLE_MS));
      if (Math.abs(target - s.p) < 0.0005) s.p = target;
      else moving = true;
      if (s.p === s.drawn) return;
      s.drawn = s.p;
      if (reduced.matches) s.el.style.removeProperty("--p");
      else s.el.style.setProperty("--p", s.p.toFixed(4));
    });

    for (const chip of chips) {
      const left = chip.foldTo - chip.folded;
      if (!left) continue;
      const by = reduced.matches ? 1 : (step || 16) / FOLD_MS;
      chip.folded += Math.sign(left) * Math.min(Math.abs(left), by);
      if (chip.folded !== chip.foldTo) moving = true;
    }

    if (columnFits.matches) {
      const travel = scene("column").p;
      const grouped = Math.min(scene("groups").p, travel === 1 ? 1 : 0);
      const state = `${travel} ${grouped}`;
      if (reduced.matches && columnState !== null && columnState !== state) {
        nav.animate([{ opacity: 0 }, { opacity: 1 }], FADE_MS);
      }
      columnState = state;
      placeTabs(travel, smooth(grouped));
    } else {
      clearTabs();
    }

    if (moving) request();
    else last = 0;
  }

  function request() {
    if (!frame) frame = requestAnimationFrame(draw);
  }

  function refresh() {
    measure();
    for (const s of scenes) s.drawn = null;
    request();
  }

  for (const chip of chips) {
    chip.button.addEventListener("click", () => {
      chip.foldTo = 1 - chip.foldTo;
      chip.button.setAttribute("aria-expanded", String(chip.foldTo === 0));
      request();
    });
  }

  const foldButton = foldRow.querySelector("button");
  foldButton.addEventListener("click", () => {
    const folded = root.classList.toggle("folded");
    foldButton.setAttribute("aria-pressed", String(folded));
  });

  colors.addEventListener("change", (event) => {
    for (const item of [chips[0], ...chips[0].tabs]) item.el.dataset.color = event.target.value;
  });
  // The browser may keep the choice over a reload.
  const chosen = colors.querySelector("input:checked");
  for (const item of [chips[0], ...chips[0].tabs]) item.el.dataset.color = chosen.value;

  address.hidden = false;
  address.title = address.dataset.tip;
  address.addEventListener("click", async () => {
    const link = new URL(active > 0 ? tabs[active].link.hash : location.pathname, location.href);
    try {
      await navigator.clipboard.writeText(link.href);
      addressNote.textContent = address.dataset.copied;
    } catch {
      addressNote.textContent = address.dataset.blocked;
    }
  });

  document.querySelector("[data-language]").addEventListener("click", (event) => {
    event.currentTarget.hash = active > 0 ? tabs[active].link.hash : "";
  });

  addEventListener("scroll", request, { passive: true });
  addEventListener("resize", refresh);
  reduced.addEventListener("change", refresh);
  refresh();
})();
