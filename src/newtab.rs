//! Taser's new tab page: a search box, the user's own shortcuts, the most
//! visited sites and the first bookmarks, shown in every blank tab (Ctrl+T,
//! the strip's "+", the home button with no home address set). Which parts
//! it shows, what is behind them and the user's shortcuts are the settings'
//! (`newtab_look`).
//!
//! The tab stays at `about:blank`, so everything a blank tab does (the
//! address bar empty and focused, the "New tab" label, a session that
//! keeps it) is unchanged; once its load has completed, `fill` writes the
//! page into the blank document. Only a document the app itself opened is
//! filled: the script checks it is a top-level `about:blank` with an opaque
//! origin, which a blank page a site opened or navigated to never has (it
//! takes the site's origin), so no site can read the lists; and only while
//! it is still empty, so a page written into a blank document (HTML the app
//! loads, `document.write`) is left alone. Every address
//! and title goes in as a JSON string, and into the page as text only.
//!
//! The app also writes it only into a blank tab it opened itself and that
//! has not navigated since (`Tab::new_tab_page`): running the script gives
//! the page a user gesture, which no site's blank page may get from us.
//!
//! A tile shows the site's own small icon when Taser has seen one, and a
//! coloured letter when it has not or the image does not load. The icons are
//! the ones WebView2 gave tabs Taser showed (`siteicons`), sent with the
//! lists as `data:image/png;base64,` strings and drawn as `<img>`s; drawing
//! the page still loads nothing (no address is fetched, no service asked).
//! The page is written into the tab's `about:blank`, which has no content
//! policy of its own, so a `data:` image is allowed there (the self-test
//! checks that the image decodes). The background picture goes the same way,
//! as a `data:image/jpeg;base64,` string of the copy Taser made of it
//! (`newtab_picture`), a ready wallpaper as a `data:image/svg+xml;base64,`
//! string (`wallpaper`), drawn as an `<img>` too. Over a picture, a
//! wallpaper or a colour of the user's own, the content sits right on it, with
//! nothing behind the words and the icons. They are white or black, whichever
//! stands out (`Look::light_text`, not the theme's choice), with a soft edge of
//! the other. The search box and the private window's note keep a see-through
//! surface of the theme's own (`--frost`), dense enough that text reads over
//! any pixel (the test in `theme` proves it). Where the strip wears the same
//! picture, `place_script` lays the page's part of it where the strip's ends.

use crate::app::App;
use crate::i18n;
use crate::newtab_look::{Background, Colour};
use crate::newtab_picture;
use crate::tabs::{Tab, TabId, push_json_str};
use crate::wallpaper;

/// Characters of a tile's label at most.
const MAX_LABEL: usize = 80;

/// One tile: where it goes, what it says, the site its letter and color
/// come from, and the site's icon if one is kept (`siteicons`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub url: String,
    pub label: String,
    pub site: String,
    /// A `data:image/png;base64,` URL, as `SiteIcons::get` gives it.
    pub icon: Option<String>,
}

impl Tile {
    /// A tile for a web address (`None` for anything else), labelled with
    /// `title` or, without one, its site.
    pub fn new(url: &str, title: &str) -> Option<Tile> {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return None;
        }
        let site = crate::history::site_of(url).to_string();
        let title = title.trim();
        let label = if title.is_empty() { site.clone() } else { title.chars().take(MAX_LABEL).collect() };
        Some(Tile { url: url.to_string(), label, site, icon: None })
    }
}

/// What is behind the page's content.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Paint<'a> {
    /// The theme's page colour.
    #[default]
    Theme,
    Colour(Colour),
    /// A `data:` URL: the kept picture (JPEG) or a ready wallpaper (SVG).
    Picture(&'a str),
    /// The picture the page was sent before, which it keeps: it is megabytes,
    /// and not sent again with every change of a list.
    SamePicture,
}

/// What of the page is shown and how, apart from the lists (`newtab_look`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look<'a> {
    pub name: bool,
    pub clock: bool,
    pub search: bool,
    pub paint: Paint<'a>,
    /// What is behind the page is dark, so the words on it are white. Says
    /// nothing with `Paint::Theme`, whose words are the theme's.
    pub light_text: bool,
    /// The user's own shortcuts.
    pub own: &'a [Tile],
}

impl Default for Look<'_> {
    fn default() -> Self {
        Self { name: true, clock: false, search: true, paint: Paint::Theme, light_text: false, own: &[] }
    }
}

/// The page's look: the colors and type of `ui/input.css`, light and dark,
/// laid out like the new tab page of other browsers: everything in one
/// centred column, a "Taser" wordmark, a pill-shaped search box with a
/// leading magnifier and a soft shadow, and below it round shortcuts in
/// 112 px cells with a one-line label. The page has the toolbar's color, so
/// the active tab, the toolbar and the page above the fold read as one
/// surface; the search box is a lighter (dark theme: raised) pill on it.
///
/// A tile with an icon draws it 24 px on a 48 px disc in a neutral grey
/// (`--tile`: #e2e2e2 light, #3b3b3b dark). A pure white logo on the light
/// theme has little contrast; that is accepted. The letter tiles keep their
/// own colours. The headings of the lists are `h2`s: the sites' is visually
/// hidden (`.sr`, it names the list for a screen reader), the bookmarks' is
/// a small caption, so the second row is told from the first.
pub(crate) const CSS: &str = ":root { color-scheme: light dark; --page: #f1f1f1; --surface: #ffffff; --frost: 46%; \
  --ink: #000000; --muted: #474747; --line: rgb(0 0 0 / 0.08); --hover: rgb(0 0 0 / 0.05); --accent: #1b1b1b; \
  --tile: #e2e2e2; --edge: transparent; \
  --lift: 0 2px 4px rgb(0 0 0 / 0.05), 0 4px 8px rgb(0 0 0 / 0.10); } \
  @media (prefers-color-scheme: dark) { :root { --page: #262626; --surface: #303030; --frost: 66%; \
  --ink: #ffffff; --muted: #9e9e9e; --line: rgb(255 255 255 / 0.1); --hover: rgb(255 255 255 / 0.05); --accent: #f1f1f1; \
  --tile: #3b3b3b; --edge: rgb(255 255 255 / 0.1); --lift: 0 2px 4px rgb(0 0 0 / 0.25), 0 4px 8px rgb(0 0 0 / 0.40); } } \
  html, body { margin: 0; min-height: 100%; } \
  body { background: var(--page); color: var(--ink); \
  font: 14px/1.5 \"Segoe UI Variable Text\", \"Segoe UI\", system-ui, sans-serif; } \
  main { box-sizing: border-box; max-width: 680px; margin: 0 auto; padding: 16vh 24px 48px; } \
  h1 { margin: 0 0 28px; text-align: center; font: 700 clamp(36px, 12vw, 56px)/1.1 \"Segoe UI Variable Display\", \"Segoe UI\", \
  system-ui, sans-serif; letter-spacing: -0.02em; } \
  form { position: relative; max-width: 580px; margin: 0 auto 40px; } \
  .glass { position: absolute; inset-inline-start: 18px; top: 50%; width: 20px; height: 20px; margin-top: -10px; \
  color: var(--muted); pointer-events: none; } \
  input { box-sizing: border-box; display: block; width: 100%; height: 46px; font: inherit; font-size: 16px; \
  color: inherit; background: var(--surface); border: 1px solid var(--edge); border-radius: 999px; \
  padding-block: 0; padding-inline: 48px 20px; outline: none; box-shadow: var(--lift); \
  transition: border-color 125ms, box-shadow 125ms; } \
  input::placeholder { color: var(--muted); } \
  input:focus-visible { border-color: var(--accent); \
  box-shadow: var(--lift), 0 0 0 3px color-mix(in oklab, var(--accent) 24%, transparent); } \
  @media (forced-colors: active) { input { border-color: ButtonText; } \
  input:focus-visible { outline: 2px solid Highlight; outline-offset: 2px; } } \
  section { margin: 0 0 24px; } \
  #xb-note { box-sizing: border-box; max-width: 580px; margin: 0 auto 32px; border: 1px solid var(--line); \
  border-radius: 12px; padding: 14px 16px; } \
  #xb-note h2 { font-size: 13px; font-weight: 600; margin: 0 0 4px; } #xb-note p { margin: 0; } \
  .sr { position: absolute; width: 1px; height: 1px; margin: -1px; padding: 0; overflow: hidden; \
  clip-path: inset(50%); white-space: nowrap; border: 0; } \
  .cap { font-size: 13px; font-weight: 600; color: var(--muted); text-align: center; margin: 0 0 4px; } \
  ul { list-style: none; margin: 0 auto; padding: 0; max-width: 580px; display: flex; flex-wrap: wrap; \
  justify-content: center; } \
  li { width: 112px; } \
  .tile { box-sizing: border-box; width: 100%; display: flex; flex-direction: column; align-items: center; \
  gap: 8px; padding: 16px 8px 10px; border-radius: 12px; color: inherit; text-decoration: none; \
  transition: background-color 125ms; } \
  .tile:hover { background: var(--hover); } \
  .tile:focus-visible { background: var(--hover); outline: 2px solid var(--accent); outline-offset: -2px; } \
  .icon { width: 48px; height: 48px; border-radius: 50%; display: grid; place-items: center; color: #fff; \
  font-weight: 600; font-size: 20px; box-shadow: inset 0 0 0 1px rgb(0 0 0 / 0.06); } \
  .icon.pic { background: var(--tile); } \
  .icon img { width: 24px; height: 24px; object-fit: contain; } \
  .label { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; \
  line-height: 16px; } \
  [hidden] { display: none !important; } \
  #xb-clock { display: block; margin: 0 0 28px; text-align: center; font-size: 40px; line-height: 1.1; \
  font-variant-numeric: tabular-nums; } \
  h1:has(+ #xb-clock:not([hidden])) { margin-bottom: 8px; } \
  #xb-bg { position: fixed; top: calc(-1 * var(--wall-y, 0px)); left: calc(-1 * var(--wall-x, 0px)); \
  width: calc(100vw + var(--wall-x, 0px)); height: calc(100vh + var(--wall-y, 0px)); object-fit: cover; \
  z-index: -1; pointer-events: none; } \
  .over #xb-note, .over input { \
  background: color-mix(in srgb, var(--surface) var(--frost), transparent); backdrop-filter: blur(16px); } \
  .over { --on: #000000; --halo: #ffffff; } .over.light { --on: #ffffff; --halo: #000000; } \
  .over h1, .over #xb-clock, .over .cap, .over .label { color: var(--on); \
  text-shadow: 0 0 2px var(--halo), 0 0 5px var(--halo), 0 0 10px var(--halo); } \
  .over h1 { text-shadow: 0 1px 14px color-mix(in srgb, var(--halo) 70%, transparent); } \
  .over .label { overflow: clip; overflow-clip-margin: 10px; } \
  .over .icon.pic { background: none; box-shadow: none; } \
  .over .glass { z-index: 1; color: var(--ink); } .over input::placeholder { color: var(--ink); } \
  .over .tile:hover, .over .tile:focus-visible { \
  background: color-mix(in srgb, var(--halo) 28%, transparent); } \
  .over .tile:focus-visible { outline-color: var(--on); box-shadow: 0 0 0 2px var(--halo); } \
  .over input:focus-visible { outline: 2px solid var(--ink); outline-offset: 2px; \
  box-shadow: 0 0 0 2px var(--surface); } \
  @media (forced-colors: active) { #xb-bg { display: none; } }";

/// The wordmark above the search box. The product's name is not translated
/// (the window title is "Taser" in every language).
const PRODUCT: &str = "Taser";

fn lit(s: &str) -> String {
    let mut out = String::new();
    push_json_str(&mut out, s);
    out
}

fn push_tiles(out: &mut String, tiles: &[Tile]) {
    out.push('[');
    for (i, t) in tiles.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('[');
        push_json_str(out, &t.url);
        out.push(',');
        push_json_str(out, &t.label);
        out.push(',');
        push_json_str(out, &t.site);
        out.push(',');
        match &t.icon {
            Some(icon) => push_json_str(out, icon),
            None => out.push_str("null"),
        }
        out.push(']');
    }
    out.push(']');
}

/// The script that writes the page into a blank tab, or brings it up to
/// date when it is there already. `search` is the search engine's
/// address that the typed text is appended to, or put in place of its `%s`.
/// Run in any other document it does nothing and returns `"skip"` (`"shown"`
/// when it filled it).
///
/// What the box sends: an `http(s)://` address as it is; a word with a dot
/// and no spaces ("example.com/x") as an `https://` address; anything else
/// as a search.
///
/// `private`: the page of a private window. It says what is and is not kept
/// (a titled box, so the window is not marked by colour alone), and the
/// caller gives it no most-visited sites: the history it would show is not
/// the window's.
pub fn script(search: &str, sites: &[Tile], marks: &[Tile], private: bool, look: &Look) -> String {
    let mut data = String::from("{\"private\":");
    data.push_str(if private { "true" } else { "false" });
    data.push_str(",\"search\":");
    push_json_str(&mut data, search);
    data.push_str(",\"sites\":");
    push_tiles(&mut data, sites);
    data.push_str(",\"marks\":");
    push_tiles(&mut data, marks);
    data.push_str(",\"own\":");
    push_tiles(&mut data, look.own);
    for (key, on) in [
        (",\"name\":", look.name),
        (",\"clock\":", look.clock),
        (",\"box\":", look.search),
        (",\"light\":", look.light_text),
    ] {
        data.push_str(key);
        data.push_str(if on { "true" } else { "false" });
    }
    data.push_str(",\"colour\":");
    match look.paint {
        Paint::Colour(colour) => push_json_str(&mut data, &colour.to_string()),
        Paint::Theme | Paint::Picture(_) | Paint::SamePicture => data.push_str("null"),
    }
    data.push_str(",\"picture\":");
    match look.paint {
        Paint::Picture(url) => push_json_str(&mut data, url),
        Paint::SamePicture => data.push_str("true"),
        Paint::Theme | Paint::Colour(_) => data.push_str("null"),
    }
    data.push('}');
    format!(
        "(() => {{ if (location.href !== 'about:blank' || window.top !== window || self.origin !== 'null') return 'skip'; \
         const data = {data}; const d = document; \
         const make = (tag, props) => Object.assign(d.createElement(tag), props); \
         let main = d.getElementById('xb-newtab'); \
         if (!main && (d.title || (d.head && d.head.childElementCount) || (d.body && d.body.childElementCount))) return 'skip'; \
         if (!main) {{ \
           main = make('main', {{ id: 'xb-newtab' }}); \
           const form = make('form', {{ id: 'xb-search' }}); form.setAttribute('role', 'search'); \
           const input = make('input', {{ id: 'xb-q', type: 'search', autocomplete: 'off', spellcheck: false }}); \
           const svg = (name, attrs) => {{ const e = d.createElementNS('http://www.w3.org/2000/svg', name); \
             for (const k in attrs) e.setAttribute(k, attrs[k]); return e; }}; \
           const glass = svg('svg', {{ class: 'glass', viewBox: '0 0 20 20', fill: 'none', stroke: 'currentColor', \
             'stroke-width': '2', 'stroke-linecap': 'round', 'aria-hidden': 'true', focusable: 'false' }}); \
           glass.append(svg('circle', {{ cx: '8.5', cy: '8.5', r: '5.5' }}), svg('path', {{ d: 'M12.6 12.6 17 17' }})); \
           form.append(glass, input); \
           form.addEventListener('submit', (e) => {{ e.preventDefault(); const t = input.value.trim(); if (!t) return; \
             location.href = /^https?:\\/\\/\\S+$/i.test(t) ? t \
               : /^[^\\s\\/?#@]+\\.[a-z][a-z0-9-]*(:\\d+)?([\\/?#]\\S*)?$/i.test(t) ? 'https://' + t \
               : ((s, q) => s.includes('%s') ? s.replace('%s', () => q) : s + q)(form.dataset.search, encodeURIComponent(t)); }}); \
           const back = make('img', {{ id: 'xb-bg', alt: '', hidden: true }}); back.setAttribute('aria-hidden', 'true'); \
           const panel = make('div', {{ id: 'xb-panel' }}); \
           panel.append(make('h1', {{ textContent: {product} }}), \
             make('time', {{ id: 'xb-clock' }}), form, \
             make('section', {{ id: 'xb-note' }}), make('section', {{ id: 'xb-own' }}), \
             make('section', {{ id: 'xb-sites' }}), make('section', {{ id: 'xb-marks' }})); \
           main.append(back, panel); \
           if (!d.body) d.documentElement.append(d.createElement('body')); \
           d.body.replaceChildren(main); \
         }} \
         const sheet = d.xbSheet ??= new CSSStyleSheet(); sheet.replaceSync({css}); \
         if (!d.adoptedStyleSheets.includes(sheet)) d.adoptedStyleSheets = [...d.adoptedStyleSheets, sheet]; \
         d.documentElement.lang = {lang}; const q = d.getElementById('xb-q'); \
         q.placeholder = {label}; q.setAttribute('aria-label', {label}); \
         d.getElementById('xb-search').dataset.search = data.search; \
         const list = (id, cls, heading, tiles) => {{ const sec = d.getElementById(id); sec.hidden = !tiles.length; \
           const h = make('h2', {{ id: id + '-h', className: cls, textContent: heading }}); \
           const ul = make('ul', {{}}); ul.setAttribute('aria-labelledby', id + '-h'); \
           for (const [url, label, site, src] of tiles) {{ \
             const a = make('a', {{ href: url, title: label === site ? url : label + '\\n' + url, className: 'tile' }}); \
             let hue = 0; for (const c of site) hue = (hue * 31 + c.codePointAt(0)) % 80; \
             const icon = make('span', {{}}); icon.setAttribute('aria-hidden', 'true'); \
             const letter = () => {{ icon.className = 'icon'; icon.style.background = 'oklch(0.58 0.14 ' + (205 + hue) + ')'; \
               icon.replaceChildren(d.createTextNode((site[0] || '?').toUpperCase())); }}; \
             if (typeof src === 'string' && src.startsWith('data:image/png;base64,')) {{ \
               icon.className = 'icon pic'; \
               const img = make('img', {{ alt: '', width: 24, height: 24, draggable: false }}); \
               img.addEventListener('error', letter); img.src = src; icon.append(img); \
             }} else letter(); \
             a.append(icon, make('span', {{ className: 'label', textContent: label }})); \
             const li = make('li', {{}}); li.append(a); ul.append(li); }} \
           sec.replaceChildren(...(tiles.length ? [h, ul] : [])); }}; \
         const note = d.getElementById('xb-note'); note.hidden = !data.private; \
         note.replaceChildren(...(data.private ? [make('h2', {{ textContent: {note_h} }}), \
           make('p', {{ textContent: {note_t} }})] : [])); \
         list('xb-own', 'sr', {own_h}, data.own); \
         list('xb-sites', 'sr', {sites_h}, data.sites); list('xb-marks', 'cap', {marks_h}, data.marks); \
         const title = main.querySelector('h1'); title.hidden = !data.name; \
         d.getElementById('xb-search').hidden = !data.box; \
         const clock = d.getElementById('xb-clock'); clock.hidden = !data.clock; \
         clearInterval(Number(clock.dataset.timer)); \
         const tick = () => {{ const now = new Date(); \
           clock.textContent = now.toLocaleTimeString(undefined, {{ hour: 'numeric', minute: '2-digit' }}); \
           clock.dateTime = now.toTimeString().slice(0, 5); }}; \
         if (data.clock) {{ tick(); clock.dataset.timer = String(setInterval(tick, 1000)); }} \
         d.body.style.backgroundColor = data.colour || ''; \
         const back = d.getElementById('xb-bg'); \
         const picture = typeof data.picture === 'string' \
           && (data.picture.startsWith({jpeg}) || data.picture.startsWith({svg})) ? data.picture : null; \
         if (picture) {{ if (back.getAttribute('src') !== picture) back.src = picture; }} \
         else if (data.picture !== true) back.removeAttribute('src'); \
         back.hidden = !back.hasAttribute('src'); \
         main.classList.toggle('over', !!(back.hasAttribute('src') || data.colour)); \
         main.classList.toggle('light', data.light); \
         d.getElementById('xb-panel').hidden = !(data.name || data.clock || data.box || data.private \
           || data.own.length || data.sites.length || data.marks.length); \
         return 'shown'; }})()",
        // Set on every run, so a theme color or corners chosen since take (`theme`).
        css = lit(&format!("{CSS}{}", crate::theme::current().newtab_css())),
        product = lit(PRODUCT),
        lang = lit(i18n::t("meta.lang")),
        label = lit(i18n::t("newtab.search")),
        own_h = lit(i18n::t("newtab.own-shortcuts")),
        sites_h = lit(i18n::t("newtab.most-visited")),
        marks_h = lit(i18n::t("newtab.bookmarks")),
        note_h = lit(i18n::t("newtab.private-title")),
        note_t = lit(i18n::t("newtab.private-note")),
        jpeg = lit(newtab_picture::DATA_PREFIX),
        svg = lit(wallpaper::DATA_PREFIX),
    )
}

/// The script that lays the page's picture over the whole window, so that it
/// continues the strip's: `x` and `y` are where the page starts in the
/// window, `scale` the window's, all 0 where the strip wears none. The page
/// may be zoomed, so its CSS pixels are not the window's: it works that out
/// again at every resize. Run in any other document it does nothing.
pub fn place_script([x, y, scale]: [f64; 3]) -> String {
    format!(
        "(() => {{ if (location.href !== 'about:blank' || window.top !== window || self.origin !== 'null' \
         || !document.getElementById('xb-newtab')) return 'skip'; \
         if (!window.xbPlace) {{ window.xbPlace = () => {{ const [x, y, scale] = window.xbAt; \
           const zoom = scale ? devicePixelRatio / scale : 1; const style = document.documentElement.style; \
           style.setProperty('--wall-x', x / zoom + 'px'); style.setProperty('--wall-y', y / zoom + 'px'); }}; \
           addEventListener('resize', () => window.xbPlace()); }} \
         window.xbAt = [{x}, {y}, {scale}]; window.xbPlace(); return 'placed'; }})()"
    )
}

/// The page's script with the app's current lists, search engine and look.
/// A private window's page has no most-visited sites (the history is not the
/// window's to show); its bookmarks and shortcuts are the user's own, and
/// shown. Each list takes its icons from the same cache, by site; a private
/// window only reads it (`SiteIcons::record` is never given its icons). A
/// list the settings hide is not sent at all. `held`: the page already has the
/// picture that is to be shown.
fn app_script(app: &App, private: bool, held: bool) -> String {
    let choice = &app.settings.value.newtab;
    let icon = |site: &str, url: &str| app.icons.get(site).or_else(|| app.icons.get(&crate::history::group_of(url)));
    let tile = |url: &str, title: &str| Tile::new(url, title).map(|t| Tile { icon: icon(&t.site, url), ..t });
    let count = choice.rows.tiles();
    let sites: Vec<Tile> = if private || !choice.sites {
        Vec::new()
    } else {
        app.history.top_sites(count).iter().filter_map(|s| tile(&s.u, &s.t)).collect()
    };
    let marks: Vec<Tile> = if choice.bookmarks {
        app.bookmarks.items().iter().filter_map(|b| tile(&b.url, &b.title)).take(count).collect()
    } else {
        Vec::new()
    };
    let own: Vec<Tile> = choice.shortcuts.iter().filter_map(|s| tile(s.url(), s.title())).collect();
    let art;
    let paint = match choice.background {
        Background::Theme => Paint::Theme,
        Background::Colour => Paint::Colour(choice.colour),
        // Not read yet, or gone: the theme's.
        Background::Picture => app
            .settings
            .new_tab
            .picture()
            .map_or(Paint::Theme, |(_, url)| if held { Paint::SamePicture } else { Paint::Picture(url) }),
        Background::Wallpaper => {
            art = choice.wallpaper.data_url();
            Paint::Picture(&art)
        }
    };
    let look = Look {
        name: choice.name,
        clock: choice.clock,
        search: choice.search,
        paint,
        light_text: choice.light_text(),
        own: &own,
    };
    script(crate::search::current().box_address(), &sites, &marks, private, &look)
}

pub(crate) fn shows_new_tab(tab: &Tab) -> bool {
    tab.new_tab_page && tab.url == crate::url::BLANK
}

/// The number of the picture a page is to show now, 0 for none
/// (`Tab::new_tab_picture`).
fn picture_number(app: &App) -> u32 {
    let shown = app.settings.value.newtab.background == Background::Picture;
    app.settings.new_tab.picture().filter(|_| shown).map_or(0, |(number, _)| number)
}

/// Whether a page holding picture number `held` already has the one it is to
/// show (`number`, 0 for none), so that the script need not carry it again.
fn has_the_picture(held: u32, number: u32) -> bool {
    number != 0 && held == number
}

/// Fills tab `id` with the page if it is blank (its load just completed).
/// `written` is called once WebView2 has finished with the script: with its
/// answer, or with an empty string when the script threw (wry calls the
/// handler on an exception too, and on an older WebView2 on any error). It
/// is not called when WebView2 hands back no result at all (wry then drops
/// it). False when no script was sent: the tab is not a blank one of the
/// app's, or has no webview.
pub fn fill(app: &App, id: TabId, written: impl Fn(String) + Send + 'static) -> bool {
    let Some(tab) = app.win().tabs.get(id).filter(|t| shows_new_tab(t)) else { return false };
    // (A new document: it has no picture, whatever the one before it had.)
    let sent = app.view(id).is_some_and(|view| {
        view.evaluate_script_with_callback(&app_script(app, app.win().private, false), written).is_ok()
    });
    if sent {
        tab.new_tab_picture.set(picture_number(app));
        // (Not yet told where it is: `App::place_new_tab`.)
        tab.new_tab_placed.set([0; 3]);
    }
    sent
}

/// Brings every blank tab's page, in every window, up to date (the history
/// or bookmarks finished loading, the search engine or the page's settings
/// changed).
pub fn refresh(app: &App) {
    // The scripts written so far: by private window or not, and by whether
    // the page has the picture.
    let mut js: [[Option<String>; 2]; 2] = Default::default();
    let number = picture_number(app);
    for (_, w) in app.wins.iter() {
        for id in w.tabs.ids() {
            let Some(tab) = w.tabs.get(id).filter(|t| shows_new_tab(t)) else { continue };
            let Some((_, view)) = w.views.iter().find(|(i, _)| *i == id) else { continue };
            let held = has_the_picture(tab.new_tab_picture.get(), number);
            let [without, with] = &mut js[usize::from(w.private)];
            let script = if held { with } else { without };
            if view.evaluate_script(script.get_or_insert_with(|| app_script(app, w.private, held))).is_ok() {
                tab.new_tab_picture.set(number);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_corners_reach_every_rounded_part_of_the_page() {
        use crate::theme::{Corners, Look};
        let square = Look { corners: Corners::Square, ..Look::DEFAULT }.newtab_css();
        let (named, rule) = square.split_once('{').expect("one rule");
        assert_eq!(rule, "border-radius:0}");
        let named: Vec<&str> = named.split(',').collect();
        let mut rounded = 0;
        for (head, body) in CSS.split('}').filter_map(|rule| rule.rsplit_once('{')) {
            if body.contains("border-radius") {
                // What is before the selector is the query it is inside.
                let selector = head.rsplit('{').next().unwrap_or(head).trim();
                assert!(named.contains(&selector), "{selector} stays round");
                rounded += 1;
            }
        }
        assert_eq!(rounded, named.len(), "a selector that rounds nothing");
    }

    #[test]
    fn only_web_addresses_make_tiles() {
        assert_eq!(
            Tile::new("https://www.example.com/a", "  Example  "),
            Some(Tile {
                url: "https://www.example.com/a".into(),
                label: "Example".into(),
                site: "example.com".into(),
                icon: None
            })
        );
        assert_eq!(Tile::new("http://h:8080/", "").map(|t| t.label), Some("h:8080".into()));
        assert_eq!(Tile::new("https://x.com/", &"a".repeat(500)).map(|t| t.label.chars().count()), Some(MAX_LABEL));
        for bad in ["about:blank", "file:///C:/x", "chrome-extension://abc/p.html", "javascript:alert(1)", "xb://ui/"] {
            assert_eq!(Tile::new(bad, "t"), None, "{bad}");
        }
    }

    #[test]
    fn a_picture_the_page_has_is_not_sent_again() {
        assert!(has_the_picture(3, 3), "the same number: not sent");
        assert!(!has_the_picture(3, 4), "another picture: sent");
        assert!(!has_the_picture(0, 3), "the page holds none: sent");
        // Removed (or another background): there is nothing to hold back, and
        // the page is told so, whatever it has.
        assert!(!has_the_picture(3, 0));
        assert!(!has_the_picture(0, 0));
    }

    #[test]
    fn the_script_fills_only_the_apps_own_blank_page_and_escapes_its_data() {
        let evil = Tile {
            url: "https://e.com/</script>\"".into(),
            label: "<img onerror=x>\u{2028}".into(),
            site: "e.com".into(),
            icon: None,
        };
        let js = script("https://duckduckgo.com/?q=", &[evil], &[], false, &Look::default());
        assert!(js.starts_with(
            "(() => { if (location.href !== 'about:blank' || window.top !== window || self.origin !== 'null') return 'skip';"
        ));
        // A blank document that already holds a page is not filled.
        assert!(js.contains("if (!main && (d.title || (d.head && d.head.childElementCount) || (d.body && d.body.childElementCount))) return 'skip';"));
        assert!(!js.contains("</script>") && !js.contains("<img") && !js.contains('\u{2028}'));
        assert!(js.contains(r#""search":"https://duckduckgo.com/?q=","sites":[["https://e.com/\u003c/script>\"","\u003cimg onerror=x>\u2028","e.com",null]],"marks":[]"#));
        // Text goes in as text, never as markup.
        assert!(!js.contains("innerHTML") && !js.contains("insertAdjacentHTML"));
    }

    #[test]
    fn a_tiles_icon_goes_in_as_a_string_and_is_drawn_as_an_image_with_the_letter_behind_it() {
        let png = "data:image/png;base64,iVBORw0KGgo=";
        let tile = |site: &str, icon: Option<&str>| Tile {
            url: format!("https://{site}/"),
            label: site.into(),
            site: site.into(),
            icon: icon.map(str::to_string),
        };
        let js = script(
            "https://duckduckgo.com/?q=",
            &[tile("a.com", Some(png))],
            &[tile("b.org", None)],
            false,
            &Look::default(),
        );
        // Escaped like every other string: inside the JSON the script holds.
        let lists = format!(
            r#""sites":[["https://a.com/","a.com","a.com","{png}"]],"marks":[["https://b.org/","b.org","b.org",null]]"#
        );
        assert!(js.contains(&lists));
        // Drawn as an image with no alt text (the label names the site), only
        // from the exact `data:` shape, and the letter when it fails to load.
        assert!(js.contains("src.startsWith('data:image/png;base64,')"));
        assert!(js.contains("make('img', { alt: '', width: 24, height: 24, draggable: false })"));
        assert!(js.contains("img.addEventListener('error', letter)") && js.contains("} else letter();"));
        // An icon with a quote in it cannot leave its string.
        let hostile = tile("c.com", Some("data:image/png;base64,\"</script><img src=x onerror=y>"));
        let js = script("https://duckduckgo.com/?q=", &[hostile], &[], false, &Look::default());
        assert!(!js.contains("</script>") && !js.contains("<img src=x"));
        // `<` is written as a unicode escape and the quote as `\"`.
        let escaped = format!(r#"base64,\"{lt}/script>{lt}img src=x onerror=y>"]]"#, lt = format!("{}u003c", '\\'));
        assert!(js.contains(&escaped), "{escaped}");
        assert!(!js.contains("innerHTML") && !js.contains("insertAdjacentHTML"));
        // The tile keeps its size: the icon is a square inside the same disc.
        assert!(CSS.contains(".icon { width: 48px; height: 48px;"));
        assert!(CSS.contains(".icon img { width: 24px; height: 24px;"));
    }

    #[test]
    fn the_page_is_a_centred_column_with_a_wordmark_a_pill_box_and_round_tiles() {
        let js = script("https://duckduckgo.com/?q=", &[], &[], false, &Look::default());
        // The wordmark is the page's `h1`, the product's name as text.
        assert!(js.contains(r#"make('h1', { textContent: "Taser" })"#));
        // The magnifier is built with DOM APIs, hidden from a screen reader.
        assert!(js.contains("createElementNS('http://www.w3.org/2000/svg', name)"));
        assert!(js.contains("'aria-hidden': 'true'") && js.contains("form.append(glass, input)"));
        assert!(!js.contains("innerHTML") && !js.contains("insertAdjacentHTML"));
        // Pill box: 46 px, fully rounded, a soft shadow, a leading space for the
        // magnifier, and a focus ring that keeps the shadow.
        assert!(CSS.contains("height: 46px;") && CSS.contains("border-radius: 999px;"));
        assert!(CSS.contains("padding-inline: 48px 20px;") && CSS.contains("box-shadow: var(--lift);"));
        // Logical properties (a right-to-left table keeps the magnifier off the text), and a
        // wordmark that shrinks with the window instead of scrolling the page sideways.
        assert!(CSS.contains("inset-inline-start: 18px;") && !CSS.contains("left: 18px"));
        assert!(CSS.contains("font: 700 clamp(36px, 12vw, 56px)/1.1"));
        assert!(CSS.contains("input:focus-visible { border-color: var(--accent); box-shadow: var(--lift), 0 0 0 3px"));
        assert!(CSS.contains("forced-colors: active"));
        // Light and dark both set every colour the page uses.
        let (light, dark) = CSS.split_once("prefers-color-scheme: dark").expect("a dark scheme");
        for var in
            ["--page", "--surface", "--ink", "--muted", "--line", "--hover", "--accent", "--tile", "--edge", "--lift"]
        {
            assert!(light.contains(&format!("{var}:")) && dark.contains(&format!("{var}:")), "{var}");
        }
        // Round discs, 112 px cells, one-line labels, a highlight on hover and focus.
        assert!(CSS.contains(".icon { width: 48px; height: 48px; border-radius: 50%;"));
        assert!(CSS.contains("li { width: 112px; }"));
        assert!(CSS.contains("text-overflow: ellipsis; white-space: nowrap;"));
        assert!(
            CSS.contains(".tile:hover { background: var(--hover); }")
                && CSS.contains(".tile:focus-visible { background: var(--hover); outline: 2px solid var(--accent);")
        );
        // The sites' list is named by a heading only a screen reader gets;
        // the bookmarks' heading is shown, as a caption.
        assert!(js.contains("list('xb-sites', 'sr', ") && js.contains("list('xb-marks', 'cap', "));
        assert!(js.contains("ul.setAttribute('aria-labelledby', id + '-h')"));
        assert!(CSS.contains(".sr { position: absolute; width: 1px; height: 1px;"));
        assert!(
            js.contains(&lit(crate::i18n::t("newtab.most-visited")))
                && js.contains(&lit(crate::i18n::t("newtab.bookmarks")))
        );
        // Nothing is loaded and no font or image is fetched by the style sheet.
        assert!(!CSS.contains("url(") && !CSS.contains("@import"));
    }

    #[test]
    fn a_private_window_page_says_what_is_kept_and_has_no_sites() {
        let normal = script("https://duckduckgo.com/?q=", &[], &[], false, &Look::default());
        let private = script("https://duckduckgo.com/?q=", &[], &[], true, &Look::default());
        assert!(normal.contains("\"private\":false") && private.contains("\"private\":true"));
        // The text is in both: the page decides by the flag, and shows it only when set.
        let note = crate::i18n::t("newtab.private-note");
        assert!(note.contains("not added to your history"), "the note says what is kept: {note}");
        assert!(private.contains(&lit(note)) && private.contains(&lit(crate::i18n::t("newtab.private-title"))));
        assert!(private.contains("note.hidden = !data.private"));
        assert!(!private.contains("innerHTML") && !private.contains("insertAdjacentHTML"));
    }

    #[test]
    fn the_script_sets_the_language_each_time_it_runs() {
        // A language change runs it again in the blank tabs that are open: the
        // box's label and the page's language are not only set when the page
        // is made.
        crate::i18n::set_current(crate::i18n::Language::Turkish);
        let js = script("https://duckduckgo.com/?q=", &[], &[], false, &Look::default());
        let made = js.find("d.body.replaceChildren(main)").expect("the page is made");
        let label = js.find("q.placeholder = \"Arayın veya adres girin\"").expect("the label is set");
        assert!(label > made, "after the block that makes the page, so a page that is there gets it too");
        assert!(js.contains("d.documentElement.lang = \"tr\""));
        assert!(js.contains("\"En çok ziyaret edilenler\"") && js.contains("\"Yer imleri\""));
    }

    #[test]
    fn the_look_goes_to_the_page_as_data() {
        let plain = script("https://duckduckgo.com/?q=", &[], &[], false, &Look::default());
        assert!(
            plain.contains(
                r#""own":[],"name":true,"clock":false,"box":true,"light":false,"colour":null,"picture":null}"#
            )
        );
        let own = [Tile::new("https://own.test/a", "Own </script>").unwrap()];
        let colour = Look {
            name: false,
            clock: true,
            search: false,
            paint: Paint::Colour(Colour::parse("#102030").unwrap()),
            light_text: true,
            own: &own,
        };
        let js = script("https://duckduckgo.com/?q=", &[], &[], false, &colour);
        assert!(
            js.contains(r##""name":false,"clock":true,"box":false,"light":true,"colour":"#102030","picture":null}"##)
        );
        assert!(js.contains(r#""own":[["https://own.test/a","#));
        let picture = Look { paint: Paint::Picture("data:image/jpeg;base64,AAAA"), ..Look::default() };
        let js = script("https://duckduckgo.com/?q=", &[], &[], false, &picture);
        assert!(js.contains(r#""colour":null,"picture":"data:image/jpeg;base64,AAAA"}"#));
        // A page that has the picture is told to keep it, and sent no copy.
        let same = Look { paint: Paint::SamePicture, ..Look::default() };
        let kept = script("https://duckduckgo.com/?q=", &[], &[], false, &same);
        assert!(kept.contains(r#""colour":null,"picture":true}"#));
        // The page takes a picture only in the shape Taser makes it, and
        // nothing of the look is written into its style sheet.
        assert!(js.contains("data.picture.startsWith(\"data:image/jpeg;base64,\")"));
        assert!(js.contains("data.picture.startsWith(\"data:image/svg+xml;base64,\")"));
        assert!(!CSS.contains("url("));
    }

    /// Where the strip wears the picture too, the page is told where it starts
    /// in the window, with numbers and nothing else, in its own blank document
    /// only.
    #[test]
    fn the_page_is_placed_by_three_numbers_in_its_own_document() {
        let js = place_script([240.0, 76.0, 1.25]);
        assert!(js.contains("window.xbAt = [240, 76, 1.25]; window.xbPlace();"), "{js}");
        assert!(js.starts_with("(() => { if (location.href !== 'about:blank' || window.top !== window"), "{js}");
        assert!(place_script([0.0; 3]).contains("window.xbAt = [0, 0, 0];"));
        // Nothing of the strip's layout: the picture covers the page alone.
        assert!(CSS.contains("top: calc(-1 * var(--wall-y, 0px)); left: calc(-1 * var(--wall-x, 0px));"));
    }
}
