"use strict";
// The reader view's page (reader.html, src/reader.rs). Rust sends the article
// of the page under it (xbReader.show), already checked (src/reader/article.rs):
// a closed set of blocks and runs of text. All of it is drawn with
// createElement and textContent. A link is followed by Rust, which is told its
// number only (rd-* commands). This page keeps no state.
(() => {
  const $ = (id) => document.getElementById(id);
  const send = (msg) => window.ipc.postMessage(msg);

  // `children` are nodes or strings; a string is always a text node.
  const el = (tag, ...children) => {
    const node = document.createElement(tag);
    node.append(...children);
    return node;
  };

  const anchor = (n, address) => {
    const a = document.createElement("a");
    // Rust keeps web addresses only; checked here too before it is an href.
    if (/^https?:\/\//i.test(address)) a.href = address;
    a.addEventListener("click", (e) => {
      e.preventDefault();
      send((e.ctrlKey || e.shiftKey ? "rd-link-tab:" : "rd-link:") + n);
    });
    a.addEventListener("auxclick", (e) => {
      if (e.button !== 1) return;
      e.preventDefault();
      send("rd-link-tab:" + n);
    });
    return a;
  };

  // Runs that follow each other in one link make one <a>.
  const runs = (spans, links) => {
    const out = [];
    let link = null;
    let box = null;
    for (const span of spans) {
      let node = document.createTextNode(span.text);
      if (span.code) node = el("code", node);
      if (span.em) node = el("em", node);
      if (span.strong) node = el("strong", node);
      if (span.link === null) {
        link = null;
        out.push(node);
        continue;
      }
      if (span.link !== link) {
        link = span.link;
        box = anchor(link, links[link]);
        out.push(box);
      }
      box.append(node);
    }
    return out;
  };

  const block = (b, links) => {
    switch (b.t) {
      case "h":
        // Rust holds the level to 2..6: the title is the only h1.
        return el("h" + b.level, ...runs(b.spans, links));
      case "p":
        return el("p", ...runs(b.spans, links));
      case "quote":
        return el("blockquote", ...b.blocks.map((x) => block(x, links)));
      case "list":
        return el(b.ordered ? "ol" : "ul", ...b.items.map((item) => el("li", ...item.map((x) => block(x, links)))));
      case "code":
        return el("pre", el("code", b.text));
      default:
        return document.createTextNode("");
    }
  };

  const line = (node, text) => {
    node.textContent = text;
    node.hidden = text === "";
  };

  window.xbReader = {
    // `article`: null for a page without one.
    show(article) {
      const box = $("r-article");
      box.hidden = article === null;
      $("r-none").hidden = article !== null;
      $("r-cut").hidden = !article?.cut;
      if (article === null) {
        document.title = xbT("reader.none");
        $("r-back").focus();
        return;
      }
      // The article's own language and direction, for screen readers.
      box.lang = article.lang;
      box.dir = article.dir;
      line($("r-title"), article.title);
      line($("r-byline"), article.byline);
      $("r-body").replaceChildren(...article.blocks.map((b) => block(b, article.links)));
      document.title = article.title || xbT("reader.title");
      box.focus();
    },
  };

  $("r-back").addEventListener("click", () => send("rd-close"));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !e.defaultPrevented) send("rd-close");
  });
  // The mouse's back button leaves the reader, as it goes back on a page.
  document.addEventListener("mouseup", (e) => {
    if (e.button !== 3) return;
    e.preventDefault();
    send("rd-close");
  });
  send("rd-ready");
})();
