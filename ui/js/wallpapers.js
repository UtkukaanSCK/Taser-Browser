"use strict";
// The gallery of ready wallpapers (src/wallpaper.rs): a radio group of
// thumbnails. Rust says which there are and which is chosen; this only draws
// them.
(() => {
  const tile = ([id, name]) => {
    const label = document.createElement("label");
    label.className = "wall-choice";
    const thumb = Object.assign(document.createElement("img"), { className: "wall-thumb", alt: "", draggable: false, src: "/wall/" + id + ".svg" });
    const radio = Object.assign(document.createElement("input"), { type: "radio", name: "s-wallpaper", value: id, className: "radio" });
    const row = document.createElement("span");
    row.className = "wall-name";
    row.append(radio, name);
    label.append(thumb, row);
    return label;
  };

  /** A gallery in `box`: `pick(id)` is called for a choice made. Returns
   *  `draw(list, chosen)`, which takes the `[id, name]` pairs and the id of
   *  the one in use ("" or null for none). */
  window.xbGallery = (box, pick) => {
    box.addEventListener("change", (e) => {
      if (e.target instanceof HTMLInputElement && e.target.checked) pick(e.target.value);
    });
    return (list, chosen) => {
      const all = Array.isArray(list) ? list.filter(Array.isArray) : [];
      // Drawn once, so that the keyboard stays where it is.
      if (box.children.length !== all.length) box.replaceChildren(...all.map(tile));
      for (const radio of box.querySelectorAll("input")) radio.checked = radio.value === chosen;
    };
  };
})();
