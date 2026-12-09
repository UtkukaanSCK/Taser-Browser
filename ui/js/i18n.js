"use strict";
// The pages' text (src/i18n.rs). Rust serves the strings of the chosen
// language, English where it has none, as `window.xbStrings` (strings.js) and
// the two pages' fixed text is filled in by Rust before they are served; the
// scripts ask for the rest here, by key. Nothing is fetched and no key is
// built from data: a key is always a literal in the script, so the key table
// in Rust can be checked against the scripts.
//
//   xbT("menu.update", { version })   the text, its {name} places filled in
//   xbT.plural("bookmarks.count", n)  "<key>.one" for exactly 1, else ".other"
//   xbT.nodes("launch.desc", { origin: el, scheme: el })
//                                     the text as strings and the given nodes,
//                                     for `append(...)`, where a place holds markup
//
// What comes back is plain text. Set it with textContent or an attribute,
// never as markup; a place is filled in one pass, so a value holding "{x}"
// is not read again. A key with no text (or no strings.js at all) comes back
// as the key itself, as in Rust, so the gap shows and can be searched for.
(() => {
  const table = window.xbStrings || {};
  const PLACE = /\{([a-z][a-z0-9-]*)\}/g;

  const raw = (key) => (Object.hasOwn(table, key) ? table[key] : key);

  const T = (key, vars) => {
    const text = raw(key);
    if (!vars) return text;
    return text.replace(PLACE, (place, name) => (Object.hasOwn(vars, name) ? String(vars[name]) : place));
  };

  T.plural = (key, n, vars) => T(key + (n === 1 ? ".one" : ".other"), { ...vars, n });

  T.nodes = (key, vars) => {
    const text = raw(key);
    const out = [];
    let end = 0;
    for (const m of text.matchAll(PLACE)) {
      if (m.index > end) out.push(text.slice(end, m.index));
      out.push(Object.hasOwn(vars, m[1]) ? vars[m[1]] : m[0]);
      end = m.index + m[0].length;
    }
    if (end < text.length) out.push(text.slice(end));
    return out;
  };

  window.xbT = Object.freeze(T);
})();
