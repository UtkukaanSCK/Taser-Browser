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
  // `color` is a group or container colour of the app: the scene's tint.
  const STATES = {
    first: { ...rail, tabs: ["t-trains"] },
    start: rail,
    groups: { ...rail, groups: both, color: "blue" },
    fold: { ...rail, tabs: trip, groups: both, color: "green" },
    column: { ...rail, groups: both, side: true, color: "cyan" },
    personal: { ...mail, page: "mail-a", container: ["Personal", "blue"], color: "blue" },
    work: { ...mail, page: "mail-b", active: "t-mail-b", container: ["Work", "orange"], color: "orange" },
    tail: { ...shop, color: "red" },
    clean: { ...shop, color: "green" },
    ask: shop,
    typing: { ...shop, url: "", typed: ["te", "a.example"], color: "purple" },
    article: { ...read, color: "pink" },
    reader: read,
  };

  const parts = [...list.children, $("new-tab"), article, ...document.querySelectorAll(".rows .end")];

  // Where the address is too long for its box, the tail is what to look at.
  const box = $("line").parentElement;
  const fit = () => win.style.setProperty("--over", `${Math.max(0, box.scrollWidth - box.clientWidth)}px`);

  function draw(name) {
    const s = STATES[name];
    win.dataset.state = name;
    win.dataset.page = s.page;
    if (s.color) document.body.dataset.color = s.color;
    else delete document.body.dataset.color;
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
    $("typed").textContent = s.typed ? s.typed[0] : "";
    $("rest").textContent = s.typed ? s.typed[1] : "";
    fit();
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
    // The camera may show the window larger than it is laid out.
    const zoom = frame.width / win.offsetWidth;
    const dy = win.getBoundingClientRect().top - frame.top;
    for (const [el, from] of before) {
      const to = el.getBoundingClientRect();
      if (!to.width) continue;
      const x = (from.left - to.left) / zoom;
      const y = (from.top + dy - to.top) / zoom;
      if (!from.width) play(el, { opacity: [0, 1], transform: ["scale(0.94)", "none"] });
      else if (Math.abs(x) + Math.abs(y) > 0.5) {
        const frames = { transform: [`translate(${x}px, ${y}px)`, "none"] };
        // A part that got wider opens from its old width instead of jumping.
        const cut = (to.width - from.width) / zoom;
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

  // The camera. A pose is where the window's top left corner is, in pixels
  // from its place beside the steps, and how large it is shown. The left edge
  // of a close-up stays put, so it never covers the text beside it.
  const root = document.documentElement;
  const pin = win.parentElement;
  const mix = (a, b, t) => a + (b - a) * t;
  const smooth = (t) => t * t * (3 - 2 * t);
  const clamp = (t) => Math.min(1, Math.max(0, t));
  const CLOSE = { groups: 1.32, fold: 1.32, tail: 1.3, clean: 1.3, typing: 1.3, ask: 1.3, personal: 1.2, work: 1.2 };
  let pose = null;

  /** Where the camera wants to be at this scroll position. */
  function aim(state) {
    const w = win.offsetWidth;
    const h = win.offsetHeight;
    const top = (innerHeight - h) / 2;
    const left = pin.offsetLeft + pin.offsetParent.getBoundingClientRect().left;
    let s = CLOSE[state] || 1;
    // The address and its tail have to stay on the screen.
    if (state === "tail" || state === "clean") {
      const frame = win.getBoundingClientRect();
      const right = ((box.getBoundingClientRect().right - frame.left) * w) / frame.width;
      s = Math.max(1, Math.min(s, (root.clientWidth - 16 - left) / right));
    }
    // A close-up starts higher up, so its page still fills the screen below.
    let to = { x: 0, y: s === 1 ? 0 : -Math.min(top * 0.5, (h * (s - 1)) / 2), s, ink: 1 };

    // First screen: a large window under the headline.
    const head = steps[0].firstElementChild.getBoundingClientRect();
    const full = Math.min(root.clientWidth - 40, 1312) / w;
    const under = head.height + steps[0].getBoundingClientRect().top + scrollY + parseFloat(getComputedStyle(steps[0]).paddingTop) + 40;
    const t = smooth(clamp(scrollY / (innerHeight * 0.85)));
    if (t < 1) {
      const hero = { x: (root.clientWidth - w * full) / 2 - left, y: under - top, s: full };
      to = { x: mix(hero.x, to.x, t), y: mix(hero.y, to.y, t), s: mix(hero.s, to.s, t), ink: 1 };
    }

    // Last: into the page, until it is all there is to see.
    const end = steps[steps.length - 1].getBoundingClientRect().bottom;
    const z = clamp((innerHeight * 0.55 - end) / (innerHeight * 0.5));
    if (z > 0) {
      const side = parseFloat(getComputedStyle(root).getPropertyValue("--side"));
      const page = { x: side, y: 76, w: w - side, h: h - 76 };
      const big = 1.08 * Math.max(innerWidth / page.w, innerHeight / page.h);
      const e = z * z * (2 - z);
      const s2 = to.s * Math.pow(big / to.s, e);
      // The point of the window that stays where it is while it grows.
      const goal = {
        x: innerWidth / 2 - left - (page.x + page.w / 2) * big,
        y: innerHeight / 2 - top - (page.y + page.h / 2) * big,
      };
      const k = (s2 - to.s) / (big - to.s);
      to = { x: mix(to.x, goal.x, k), y: mix(to.y, goal.y, k), s: s2, ink: 1 - clamp((z - 0.35) / 0.4) };
    }
    return to;
  }

  /** One step of the camera towards its aim; true while it still moves. */
  function follow(state, dt) {
    const to = aim(state);
    const k = pose ? 1 - Math.exp(-dt / 90) : 1;
    pose ||= to;
    let left = 0;
    for (const p of ["x", "y", "s", "ink"]) {
      const d = to[p] - pose[p];
      const near = Math.abs(d) < (p === "x" || p === "y" ? 0.2 : 0.0005);
      pose[p] = near ? to[p] : pose[p] + d * k;
      if (!near) left++;
    }
    win.style.transform = `translate(${pose.x}px, ${pose.y}px) scale(${pose.s})`;
    win.style.setProperty("--ink", pose.ink);
    return left > 0;
  }

  // The step at the reading line decides; a step with two states changes to
  // the second when its text has come up to that line.
  let opened = false;
  let last = 0;
  function update(now) {
    queued = false;
    const camera = !narrow.matches && !still.matches && innerHeight >= 560;
    if (root.classList.toggle("camera", camera) === false && pose) {
      pose = null;
      win.style.transform = "";
      win.style.removeProperty("--ink");
    }
    const line = innerHeight * (narrow.matches ? 0.78 : 0.5);
    let state = opened ? "start" : "first";
    for (const step of steps) {
      const box = step.getBoundingClientRect();
      const at = (line - box.top) / box.height;
      if (at < 0.12) break;
      if (step === steps[0]) continue;
      const states = step.dataset.states.split(" ");
      state = states[1] && at > 0.55 ? states[1] : states[0];
    }
    show(state);
    const dt = Math.min(now - last, 50) || 16;
    last = now;
    if (camera && follow(state, dt)) queue();
  }
  let queued = false;
  const queue = () => {
    if (!queued) queued = !!requestAnimationFrame(update);
  };
  addEventListener("scroll", queue, { passive: true });
  addEventListener("resize", () => {
    fit();
    queue();
  });
  still.addEventListener("change", queue);
  update(performance.now());
  // One opening: the other tabs of the first screen come in.
  setTimeout(() => {
    opened = true;
    queue();
  }, 500);
})();
