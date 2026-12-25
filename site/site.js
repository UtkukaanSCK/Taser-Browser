// Moves the Taser window from one state to the next as the steps scroll by.
// Without this script the page is complete: the window rests in its first
// state and every step can be read.
"use strict";
(() => {
  const $ = (id) => document.getElementById(id);
  const win = $("window");
  const strip = $("strip");
  const list = $("tablist");
  const steps = [...document.querySelectorAll(".step")];
  const article = document.querySelector(".story-text");
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  const narrow = matchMedia("(width < 1024px)");
  const EASE = "cubic-bezier(0.24, 1, 0.4, 1)";

  // What each state shows. `tabs` are the ones on screen, the first is active.
  const trip = ["t-trains", "t-hotels"];
  const work = ["t-board", "t-notes"];
  const mails = ["t-mail-a", "t-mail-b"];
  const rail = { page: "trains", url: "https://rail.example/night", tabs: [...trip, ...work] };
  const both = ["g-trip", "g-project"];
  const one = ["g-trip"];
  const mail = { url: "https://mail.example/inbox", tabs: [...mails, ...trip], groups: one, side: true };
  const shop = { page: "shop", url: "https://shop.example/boots?id=42", tabs: ["t-shop", ...trip, ...mails], groups: one, side: true };
  const read = { page: "kettle", url: "https://tea.example/kettle", tabs: ["t-kettle", ...trip, ...mails], groups: one, side: true };
  const STATES = {
    start: rail,
    groups: { ...rail, groups: both },
    fold: { ...rail, tabs: trip, groups: both },
    column: { ...rail, groups: both, side: true },
    personal: { ...mail, page: "mail-a", container: ["Personal", "blue"] },
    work: { ...mail, page: "mail-b", active: "t-mail-b", container: ["Work", "orange"] },
    tail: shop,
    clean: shop,
    article: read,
    reader: read,
  };

  const parts = [...list.children, $("new-tab"), article, ...document.querySelectorAll(".rows .end")];

  function draw(name) {
    const s = STATES[name];
    win.dataset.state = name;
    win.dataset.page = s.page;
    strip.toggleAttribute("data-side", !!s.side);
    $("side-toggle").hidden = !s.side;
    for (const chip of list.querySelectorAll(".chip")) chip.hidden = !s.groups?.includes(chip.id);
    const active = s.active || s.tabs[0];
    for (const tab of list.querySelectorAll(".tab")) {
      tab.hidden = !s.tabs.includes(tab.id);
      tab.setAttribute("aria-selected", String(tab.id === active));
      if (s.groups && tab.dataset.group) tab.dataset.color = tab.dataset.group;
      else delete tab.dataset.color;
    }
    $("side-title").textContent = $(active).querySelector(".title").textContent;
    // The tail's colour and wipe are in site.css, by data-state.
    $("address").textContent = s.url;
    // Where the address is too long for its box, the tail is what to look at.
    const box = $("line").parentElement;
    win.style.setProperty("--over", `${Math.max(0, box.scrollWidth - box.clientWidth)}px`);
    const chip = $("container-chip");
    chip.hidden = !s.container;
    if (s.container) {
      $("container-name").textContent = s.container[0];
      chip.dataset.color = s.container[1];
    }
  }

  // Lays the new state out once, then plays each part from where it was on
  // screen to its new place with a transform. Parts are measured in mid-move
  // too, so a quick scroll turns them round without a jump.
  let running = [];
  const play = (el, frames) => running.push(el.animate(frames, { duration: 560, easing: EASE }));
  function show(name) {
    if (win.dataset.state === name) return;
    if (still.matches || !win.dataset.state) return draw(name);
    const before = new Map(parts.map((el) => [el, el.getBoundingClientRect()]));
    const frame = win.getBoundingClientRect();
    const sided = strip.hasAttribute("data-side");
    for (const a of running) a.cancel();
    running = [];
    draw(name);
    const dy = win.getBoundingClientRect().top - frame.top;
    for (const [el, from] of before) {
      const to = el.getBoundingClientRect();
      if (!to.width) continue;
      const x = from.left - to.left;
      const y = from.top + dy - to.top;
      if (!from.width) play(el, { opacity: [0, 1], transform: ["scale(0.94)", "none"] });
      else if (Math.abs(x) + Math.abs(y) > 0.5) {
        const frames = { transform: [`translate(${x}px, ${y}px)`, "none"] };
        // A part that got wider opens from its old width instead of jumping.
        const cut = to.width - from.width;
        if (cut > 0.5) frames.clipPath = [`inset(0 ${cut}px 0 0 round 6px)`, "inset(0 0 0 0 round 6px)"];
        play(el, frames);
      }
    }
    if (!sided && strip.hasAttribute("data-side")) play($("side-title"), { opacity: [0, 0, 1] });
    // Parts that cross each other are opaque until they have arrived.
    win.classList.add("moving");
    const mine = running;
    Promise.all(mine.map((a) => a.finished)).then(
      () => mine === running && win.classList.remove("moving"),
      () => {},
    );
  }

  // The step at the reading line decides; a step with two states changes to
  // the second when its text has come up to that line.
  function update() {
    queued = false;
    const line = innerHeight * (narrow.matches ? 0.78 : 0.5);
    let state = "start";
    for (const step of steps) {
      const box = step.getBoundingClientRect();
      const at = (line - box.top) / box.height;
      if (at < 0.12) break;
      const states = step.dataset.states.split(" ");
      state = states[1] && at > 0.55 ? states[1] : states[0];
    }
    show(state);
  }
  let queued = false;
  const queue = () => {
    if (!queued) queued = !!requestAnimationFrame(update);
  };
  addEventListener("scroll", queue, { passive: true });
  addEventListener("resize", queue);
  update();
})();
