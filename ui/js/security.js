"use strict";
// Connection indicator at the start of the address box (#security). Rust
// decides the state (src/policy.rs) and pushes it with every render; this
// only draws it. Every state has its own icon or text, never colour alone.
// What the mark means is written into #security-status, which screen readers
// read out when it changes. The mark's icon and text sit in a button that
// opens the site information panel (src/site_info.rs) under it, or closes it;
// a crashed page adds a second button that reloads it.
(() => {
  const mark = ui.$("security");
  const text = ui.$("security-text");
  const reload = ui.$("security-reload");
  const status = ui.$("security-status");
  const info = ui.$("site-info");

  // state: [text shown, sentence for the tooltip and for screen readers]
  const STATES = {
    secure: ["", xbT("security.secure.status")],
    insecure: [xbT("security.insecure.text"), xbT("security.insecure.status")],
    cert: [xbT("security.cert.text"), xbT("security.cert.status")],
    taser: ["", xbT("security.taser.status")],
  };
  // The crashed page's sentence names the keys that reload it, while there are
  // some (ui.keys, core.js), so it is put together at each render.
  const crashed = () => {
    const keys = ui.keys.reload;
    const sentence = keys ? xbT("security.crashed.status", { keys }) : xbT("security.crashed.status-no-keys");
    return [xbT("security.crashed.text"), sentence];
  };
  // "cert" once Rust distrusts every https page for the rest of the session
  // (too many certificate errors to remember each site). The new sentence
  // is read out once, when it first appears, like any change of state.
  const DISTRUST = [xbT("security.distrust.text"), xbT("security.distrust.status")];

  reload.addEventListener("click", () => ui.send("reload"));

  // A press on the button while its panel is up: the panel closes as the UI
  // takes the focus (blur), so the click that follows must not open it again.
  let wasOpen = false;
  info.addEventListener("pointerdown", () => {
    wasOpen = info.getAttribute("aria-expanded") === "true";
  });
  info.addEventListener("click", () => {
    const skip = wasOpen;
    wasOpen = false;
    if (skip) return;
    ui.send("site-info:" + Math.max(0, Math.round(info.getBoundingClientRect().left)));
  });

  window.xbSecurity = Object.freeze({
    /** `state`: "" (no mark), "secure", "insecure", "cert", "crashed" or "taser"
     *  (a page of Taser's own: a mark, but no site to ask about).
     *  `distrust`: no https page counts as secure until the next start. */
    render(state, distrust) {
      const usual = state === "crashed" ? crashed() : Object.hasOwn(STATES, state) ? STATES[state] : null;
      const known = state === "cert" && distrust === true ? DISTRUST : usual;
      const said = known ? known[1] : "";
      // Written only when it changes: every render comes through here, and
      // the same sentence must not be read out again.
      if (status.textContent !== said) status.textContent = said;
      mark.hidden = !known;
      reload.hidden = state !== "crashed";
      if (!known) {
        delete mark.dataset.state;
        return;
      }
      mark.dataset.state = state;
      // Nothing to ask about a page of Taser's own: the button is only a mark.
      info.disabled = state === "taser";
      text.textContent = known[0];
      mark.title = known[1];
      info.title = xbT("security.tip", { status: known[1] });
    },
    /** The panel under the mark is up (`on`) or not. */
    expanded(on) {
      info.setAttribute("aria-expanded", on ? "true" : "false");
    },
  });
})();
