// The reader view's extractor (docs/v0.6-design.md), Taser's own. It is run by
// `native::extract_article` in an isolated world of the page: the page's
// scripts cannot change what it runs on, but the DOM is the page's, so what it
// returns is checked again in Rust (`reader::article`). It changes nothing.
(() => {
  "use strict";

  const MAX = { nodes: 60000, depth: 256, chars: 300000, blocks: 2000, spans: 20000, linkChars: 200000, nesting: 6 };
  // Less text than this in the chosen part of the page is not an article.
  const MIN_TEXT = 500;

  // The prototypes' own getters and methods: an element named `childNodes`
  // or `body` in the page cannot stand in for them.
  const getter = (proto, name) => Function.prototype.call.bind(Object.getOwnPropertyDescriptor(proto, name).get);
  const method = (proto, name) => Function.prototype.call.bind(proto[name]);
  const nodeType = getter(Node.prototype, "nodeType");
  const childNodes = getter(Node.prototype, "childNodes");
  const nodeValue = getter(Node.prototype, "nodeValue");
  const textContent = getter(Node.prototype, "textContent");
  const localName = getter(Element.prototype, "localName");
  const attr = method(Element.prototype, "getAttribute");
  const hasAttr = method(Element.prototype, "hasAttribute");
  const queryAll = method(Document.prototype, "querySelectorAll");
  const parentOf = getter(Node.prototype, "parentNode");
  const bodyOf = getter(Document.prototype, "body");
  const rootOf = getter(Document.prototype, "documentElement");
  const titleOf = getter(Document.prototype, "title");
  const hrefOf = getter(HTMLAnchorElement.prototype, "href");

  const SKIP = new Set([
    "script", "style", "noscript", "template", "nav", "aside", "footer", "form", "button", "input",
    "select", "textarea", "iframe", "frame", "object", "embed", "svg", "math", "canvas", "video",
    "audio", "img", "picture", "dialog", "menu", "figcaption",
  ]);
  const SKIP_ROLES = new Set(["navigation", "complementary", "dialog", "alertdialog", "search", "menu"]);
  const HEADINGS = new Set(["h1", "h2", "h3", "h4", "h5", "h6"]);
  // Elements the search for the root never descends into.
  const LEAVES = new Set(["p", "ul", "ol", "blockquote", "pre", "table", "a", ...HEADINGS]);
  const EMPHASIS = { em: "em", i: "em", strong: "strong", b: "strong", code: "code", kbd: "code", samp: "code", tt: "code" };
  const JUNK =
    /^(comments?|sidebar|footer|nav|navbar|menu|related|share|shares|sharing|social|promo|banner|cookies?|consent|newsletter|subscribe|widget|breadcrumbs?|pagination|advert|advertisement|advertising|ad|ads|popup|modal|outbrain|taboola|disqus)$/i;

  const clean = (s) => (s.toWellFormed ? s.toWellFormed() : s);
  const oneLine = (s, max) => clean(s.replace(/\s+/g, " ").trim().slice(0, max));

  const body = bodyOf(document);
  if (!body) return null;

  const hidden = (el) => {
    if (SKIP.has(localName(el)) || hasAttr(el, "hidden") || attr(el, "aria-hidden") === "true") return true;
    if (SKIP_ROLES.has(attr(el, "role"))) return true;
    const style = getComputedStyle(el);
    return style.display === "none" || style.visibility === "hidden";
  };

  // Every element that may be read, with how much text is in it and how much
  // of that is link text.
  const facts = new Map();
  let nodes = 0;
  // Set when a limit left something out.
  let cut = false;
  const measure = (el, depth) => {
    if (depth > MAX.depth || ++nodes > MAX.nodes) {
      cut = true;
      return null;
    }
    if (hidden(el)) return null;
    const f = { size: 0, link: 0 };
    for (const child of childNodes(el)) {
      const type = nodeType(child);
      if (type === Node.TEXT_NODE) {
        nodes++;
        f.size += nodeValue(child).trim().length;
      } else if (type === Node.ELEMENT_NODE) {
        const inner = measure(child, depth + 1);
        if (inner) {
          f.size += inner.size;
          f.link += inner.link;
        }
      }
    }
    if (localName(el) === "a") f.link = f.size;
    facts.set(el, f);
    return f;
  };
  const whole = measure(body, 0);
  if (!whole) return null;

  // Furniture by its class or id, unless it holds most of the page's text.
  const junk = (el) => {
    const tag = localName(el);
    if (tag === "body" || tag === "article" || tag === "main") return false;
    const names = `${attr(el, "class") || ""} ${attr(el, "id") || ""}`.split(/\s+/).slice(0, 50);
    const named = names.some(
      (n) => !/^(has|with|no)[-_]/i.test(n) && n.split(/[-_]+/).some((part) => JUNK.test(part)),
    );
    return named && facts.get(el).size * 2 < whole.size;
  };

  // How much running text an element holds: paragraphs without their links,
  // and longer pieces of text set directly in other elements.
  const weights = new Map();
  const weigh = (el) => {
    const f = facts.get(el);
    if (!f || junk(el)) return 0;
    const tag = localName(el);
    let own = 0;
    let inner = 0;
    for (const child of childNodes(el)) {
      const type = nodeType(child);
      if (type === Node.TEXT_NODE) {
        const length = nodeValue(child).trim().length;
        if (length > 25) own += length;
      } else if (type === Node.ELEMENT_NODE) {
        inner += weigh(child);
      }
    }
    let w = own + inner;
    if (tag === "p" || tag === "pre") w = f.size - f.link;
    else if (tag === "a") w = 0;
    weights.set(el, w);
    return w;
  };
  weigh(body);
  const weight = (el) => weights.get(el) || 0;

  const heaviest = (selector) => {
    let found = null;
    for (const el of queryAll(document, selector)) {
      if (!found || weight(el) > weight(found)) found = el;
    }
    return found;
  };
  const chooseRoot = () => {
    const stated = heaviest('[itemprop~="articleBody"]');
    if (stated && weight(stated) >= MIN_TEXT) return stated;
    const article = heaviest("article");
    if (article && weight(article) >= MIN_TEXT && weight(article) * 5 >= weight(body) * 2) return article;
    const main = heaviest('main, [role="main"]');
    return main && weight(main) >= MIN_TEXT ? main : body;
  };
  let top = chooseRoot();
  // Down to the part that holds nearly all of the running text.
  for (let moved = true; moved; ) {
    moved = false;
    for (const child of childNodes(top)) {
      if (nodeType(child) !== Node.ELEMENT_NODE || LEAVES.has(localName(child))) continue;
      if (weight(child) >= MIN_TEXT && weight(child) * 5 >= weight(top) * 4) {
        top = child;
        moved = true;
        break;
      }
    }
  }
  const chosen = facts.get(top);
  if (!chosen || weight(top) < MIN_TEXT || chosen.link * 2 > chosen.size) return null;

  const meta = (selector) => {
    const found = queryAll(document, selector)[0];
    return found ? oneLine(attr(found, "content") || "", 300) : "";
  };
  // (Only the first few matches are read: each costs its whole text.)
  const firstText = (selector, max) => {
    let tried = 0;
    for (const el of queryAll(document, selector)) {
      if (!facts.has(el)) continue;
      if (++tried > 20) break;
      const text = oneLine(textContent(el), max + 1);
      if (text && text.length <= max) return text;
    }
    return "";
  };
  // The first heading that was measured inside the chosen part.
  const inTop = () => {
    for (const el of queryAll(document, "h1")) {
      if (!facts.has(el)) continue;
      for (let at = el; at; at = parentOf(at)) {
        if (at === top) return oneLine(textContent(el), 300);
      }
    }
    return "";
  };
  const title =
    inTop() || meta('meta[property="og:title"]') || firstText("h1", 300) || oneLine(titleOf(document), 300);
  const byline =
    meta('meta[name="author"]') || firstText('[rel~="author"]', 200) || firstText('[itemprop~="author"]', 200);

  // The blocks. A "sink" collects blocks, and the spans of the paragraph
  // being built.
  const here = location.href.split("#")[0];
  const left = { chars: MAX.chars, blocks: MAX.blocks, spans: MAX.spans, links: MAX.linkChars };
  const sink = () => ({ blocks: [], spans: [] });

  const push = (out, block) => {
    if (left.blocks <= 0) {
      cut = true;
      return;
    }
    left.blocks--;
    out.blocks.push(block);
  };
  // The sink's spans as one trimmed run; empties the sink.
  const takeSpans = (out) => {
    const spans = out.spans;
    out.spans = [];
    if (spans.length) {
      spans[0].text = spans[0].text.trimStart();
      spans[spans.length - 1].text = spans[spans.length - 1].text.trimEnd();
    }
    return spans.filter((s) => s.text !== "");
  };
  const flush = (out) => {
    const spans = takeSpans(out);
    if (spans.some((s) => s.text.trim())) push(out, { t: "p", spans });
  };

  const addText = (out, raw, format) => {
    let text = raw.replace(/\s+/g, " ");
    const last = out.spans[out.spans.length - 1];
    if (text.startsWith(" ") && (!last || last.text.endsWith(" "))) text = text.slice(1);
    if (!text) return;
    if (left.chars <= 0 || left.spans <= 0) {
      cut = true;
      return;
    }
    if (text.length > left.chars) {
      text = text.slice(0, left.chars);
      cut = true;
    }
    left.chars -= text.length;
    text = clean(text);
    const alike = last && last.em === format.em && last.strong === format.strong && last.code === format.code;
    if (alike && last.href === format.href) {
      last.text += text;
      return;
    }
    // Each run carries its address into the answer, so each one pays for it.
    const href = format.href && format.href.length <= left.links ? format.href : null;
    if (href) left.links -= href.length;
    if (alike && last.href === href) {
      last.text += text;
    } else {
      left.spans--;
      out.spans.push({ text, em: format.em, strong: format.strong, code: format.code, href });
    }
  };

  const linkOf = (el) => {
    if (!(el instanceof HTMLAnchorElement) || !hasAttr(el, "href")) return null;
    const url = hrefOf(el);
    if (url.length > 2048 || !/^https?:\/\//i.test(url)) return null;
    // A jump within this page means nothing in the reader.
    if (url.includes("#") && url.split("#")[0] === here) return null;
    return clean(url);
  };

  // `flat`: no blocks here (a heading's own content), only text.
  const walkChildren = (el, out, format, nesting, flat) => {
    for (const child of childNodes(el)) {
      const type = nodeType(child);
      if (type === Node.TEXT_NODE) addText(out, nodeValue(child), format);
      else if (type === Node.ELEMENT_NODE) walk(child, out, format, nesting, flat);
    }
  };

  // A code block's text, with its line breaks and without what is hidden.
  const codeText = (el) => {
    let text = "";
    for (const child of childNodes(el)) {
      const type = nodeType(child);
      if (type === Node.TEXT_NODE) text += nodeValue(child);
      else if (type === Node.ELEMENT_NODE && facts.has(child))
        text += localName(child) === "br" ? "\n" : codeText(child);
    }
    return text;
  };

  // The blocks of `el`'s content, on their own (a quote, a list item).
  const inside = (el, format, nesting) => {
    const out = sink();
    walkChildren(el, out, format, nesting, false);
    flush(out);
    return out.blocks;
  };

  const walk = (el, out, format, nesting, flat) => {
    if (!facts.has(el) || junk(el)) return;
    const tag = localName(el);
    if (tag === "br") {
      if (flat) addText(out, " ", format);
      else flush(out);
      return;
    }
    if (tag === "a") {
      walkChildren(el, out, { ...format, href: linkOf(el) }, nesting, flat);
      return;
    }
    if (Object.hasOwn(EMPHASIS, tag)) {
      walkChildren(el, out, { ...format, [EMPHASIS[tag]]: true }, nesting, flat);
      return;
    }
    const inline = /^(inline|contents)/.test(getComputedStyle(el).display);
    if (flat) {
      if (!inline) addText(out, " ", format);
      walkChildren(el, out, format, nesting, true);
      return;
    }
    if (HEADINGS.has(tag)) {
      flush(out);
      const own = sink();
      walkChildren(el, own, format, nesting, true);
      const spans = takeSpans(own);
      const text = spans.map((s) => s.text).join("").trim();
      const level = Number(tag[1]);
      // The title is shown above the article already.
      if (!text || (level === 1 && text.toLowerCase() === title.toLowerCase())) return;
      push(out, { t: "h", level: Math.max(2, level), spans });
    } else if (tag === "blockquote" && nesting < MAX.nesting) {
      flush(out);
      const blocks = inside(el, format, nesting + 1);
      if (blocks.length) push(out, { t: "quote", blocks });
    } else if ((tag === "ul" || tag === "ol") && nesting < MAX.nesting) {
      flush(out);
      const items = [];
      for (const child of childNodes(el)) {
        if (nodeType(child) !== Node.ELEMENT_NODE || !facts.has(child) || junk(child)) continue;
        let blocks;
        if (localName(child) === "li") {
          blocks = inside(child, format, nesting + 1);
        } else {
          const own = sink();
          walk(child, own, format, nesting + 1, false);
          flush(own);
          blocks = own.blocks;
        }
        if (blocks.length) items.push(blocks);
      }
      if (items.length) push(out, { t: "list", ordered: tag === "ol", items });
    } else if (tag === "pre") {
      flush(out);
      let text = codeText(el);
      if (!text.trim()) return;
      if (text.length > left.chars) {
        text = text.slice(0, left.chars);
        cut = true;
      }
      left.chars -= text.length;
      if (text) push(out, { t: "code", text: clean(text) });
    } else if (tag === "td" || tag === "th") {
      if (out.spans.length) addText(out, " | ", { em: false, strong: false, code: false, href: null });
      walkChildren(el, out, format, nesting, false);
    } else if (inline && tag !== "tr") {
      walkChildren(el, out, format, nesting, false);
    } else {
      flush(out);
      walkChildren(el, out, format, nesting, false);
      flush(out);
    }
  };

  const article = sink();
  walk(top, article, { em: false, strong: false, code: false, href: null }, 0, false);
  flush(article);
  if (!article.blocks.length) return null;

  const root = rootOf(document);
  return {
    title,
    byline,
    lang: oneLine((root && attr(root, "lang")) || "", 35),
    dir: getComputedStyle(top).direction === "rtl" ? "rtl" : "ltr",
    blocks: article.blocks,
    cut,
  };
})()
