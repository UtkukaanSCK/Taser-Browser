# Extensions (v0.3)

Content tabs can run Chrome extensions (Manifest V3; MV2 ones may stop working
on a future WebView2 runtime). They live in the content tabs' WebView2
profile only: the strip and the overlay run in a separate profile (`XbUi`)
that no extension reaches.

**Containers run no extensions.** A tab in a
[container](features.md#containers) has a WebView2 profile of its own, and
extensions are installed into the default one only: an ad blocker, uBlock
Origin Lite included, does nothing there, and the extensions' buttons are not
shown on such a tab. The list "New tab in container", the settings'
"Containers" section and the address bar's container mark say so.

**Ad blocking on first start.** uBlock Origin Lite
(`ddkjiahejlhfcafbddmgiahcphecmpfh`) installs by itself on the first start
that has a data folder, unless the box for it on Setup's privacy page was
cleared: Taser downloads it from the Chrome Web Store a few seconds after the
window is up. If that fails (no network, say), it tries again on the next
start. It is installed once: after the user removes it, Taser never installs
it again on its own (it can still be installed by hand from the store).
Setup keeps the answer as `first_run_ublock` in `settings.json`. With the box
cleared, Taser does not install it; with no answer in the file
(Taser started without Setup, or installed by a Setup from before the
question), it installs uBlock Origin Lite as before. Clearing the box when
updating does not remove a copy already installed: that is done on the
Extensions page. If Setup cannot save its answers (a `settings.json` it
leaves alone or cannot write), a cleared box is lost too, and Setup's last
page says so.

**Installing from the Chrome Web Store.** On an extension's store page the
address box shows "Add" (or "Remove" when it is installed). The store's own
"Add to Chrome" and "Remove from Chrome" buttons go through the same flow.
Every install asks first, in the overlay: name, version, and its permissions
and site access in plain words, with "Add" or "Cancel". Removing asks too.
WebView2's own "Add … to Microsoft Edge?" dialog is not used. The package is
checked before anything is unpacked: it must be a CRX3 signed by the Chrome Web
Store and by the extension's own key, and its id must be the one asked for. The
signature, not the host it came from, is what makes it trusted.

**Extensions page.** The menu's "Extensions" lists each extension with its icon,
name and version, an on/off switch, "Options" (opens its options page in a
new tab; only for an extension that has one and is turned on) and "Remove"
(asks in the page first; the extension's own settings are deleted with it).
Each operation shows on its row until WebView2 answers, and turns into an
error if it does not answer within 10 s. The two extensions built into
WebView2 (the PDF viewer among them) are not listed. The page's "Chrome Web Store" link opens the store in a new tab.

An extension that got into the profile without going through Taser (Edge's
own dialog, say) is turned off at the next start and listed as "Installed outside Taser", without an icon, options or popup. It can be turned on or
removed there; turned on, it is still not recorded, so the next start turns it
off again.

**Left off by an import.** An import from another browser installs, but does
not switch on, an extension that can change the proxy and a second content
blocker ([features.md](features.md#importing-from-another-browser) has the
rule and what it misses). Its row says which of the two it is, until it is
turned on.

**Toolbar button and popups.** While a turned-on extension has a popup
(`action.default_popup`), the strip shows a puzzle-piece button. It lists
those extensions, and a pick opens the popup under the button. With the button
turned off (Settings, "Appearance"), the menu's "Extension pop-ups" opens the
same list under the menu button. The popup
stays invisible until its page has been measured, then takes the page's own
size within Chrome's limits (25 to 800 px wide, 25 to 600 px high), and follows
it while the page grows or shrinks, so it never shows at a stale size or
place. The popup stays on its extension's pages: other navigations, new windows and downloads
are refused, and it cannot start another application, not even after a
question. It closes on Esc, on its own `window.close()`, when the focus goes
elsewhere (a click outside, another window), on a tab switch and when the
window moves or is resized. Closed by Esc or `window.close()`, it gives the
keyboard back to the puzzle-piece button, as a menu button gets it back.

**Updates.** Extensions installed from the store and turned on are checked for
updates at most once a day, on their own: a timer looks every minute, and the
time of the last check is kept in `extensions.json`. A turned-off extension is
not updated. The Extensions page's "Check for updates" runs the same check
by hand (a check already running counts as it); the button stays disabled
meanwhile, and the page then says that everything is current, how many updates
were queued, that there was nothing to check, or that the check failed. A newer
version is checked like an install (signature, same id and key, and the size
and SHA-256 the update service gave) and replaces the old one in place, so the
extension keeps its settings; the old folder is deleted afterwards. It asks
only when the new version wants a permission or site the installed one did not
have, or lets sites or other extensions message it, runs its scripts in more
frames, replaces a browser page or changes its manifest version ("Update" or "Cancel", listing only what is new). An update of an extension the Extensions page is still switching or removing waits for the next check. It asks only when nothing
else is on screen or only the Extensions page is: an update found with the page
open (by its button or by the daily check) asks over the page, and the page
comes back once the question is answered or closed ("Cancel" keeps the
installed version); if the install fails after "Update", the page says why
under the extension's row. With another overlay
page open (a menu, a question), an extension's popup open, in fullscreen or
with Taser in the background it waits for the next check. Otherwise it goes
in without a question. A version whose download
or install failed is not fetched again until the next start.

An install or update that fails with no question of its own on screen (its
question already gone, or an update that never asked), so nobody saw why, is
kept as the last error in `extensions.json`. The Extensions page shows it once,
under its extension's row (or on a line at the top if the extension is gone),
and then clears it.

Clearing browsing data leaves extensions and their settings alone.

**Network.** Installs and update checks are plain HTTPS GETs over WinHTTP
(`src/net.rs`), from a worker thread:

- The first request always goes to the Google update service,
  `https://clients2.google.com/service/update2/crx`, with the extension's id
  and the WebView2 runtime version (`prodversion`). For an install it asks for
  a redirect to the package; for an update check, for an XML answer listing
  each installed store extension's id and version.
- The package itself comes from wherever that answer points: the install's
  redirect, or the update answer's `codebase`. In practice that is
  `clients2.googleusercontent.com` (seen in the v0.3 spike), but the code does
  not pin the host. It accepts any public DNS name over HTTPS: at most 5
  redirects, each `Location` checked by hand; no `http`, IP addresses,
  single-label names or user names in URLs; TLS 1.2 or later.
- No cookies, no stored credentials and no automatic sign-in are sent. The
  User-Agent is `Taser` and nothing else. The system proxy settings are
  used.

The store page itself is an ordinary page in a content tab, like any other
site.

**Licence and credit.** uBlock Origin Lite is by Raymond Hill and
contributors, under GPLv3 ([source](https://github.com/uBlockOrigin/uBOL-home)).
Taser (MIT) does not ship it, copy it or change it: it downloads the
publisher's own package from the Chrome Web Store at run time. See
`docs/v0.3-licensing.md` (not legal advice).

Extensions live in `%LOCALAPPDATA%\Taser\extensions\<id>\<version>`
(uBlock Origin Lite takes about 47 MB once WebView2 has indexed its rules),
recorded in `extensions.json` (see ["Data files"](features.md#data-files)). Nothing is deleted under
`extensions` if that folder is itself a junction or link.

Known limits, open until checked by hand (`docs/v0.3-manual-checklist.md`):

- Optional permissions an extension asks for at run time: whether a question
  appears, and whose.
- Whether WebView2 accepts a newer version of an installed id from the store
  (an update in place worked with a local test extension).
- After `extensions.json` and its `.bak` are both lost, whether uBlock Origin
  Lite stays turned off (unknown to the record) and whether the first-run
  install runs again. The "removed by the user" choice is lost in that case,
  and also when an older v0.3 build without that field rewrites the file, or
  the main file is damaged and the `.bak` predates the removal.
- The popup matches the active tab by URL; two tabs on the same URL can
  confuse an extension's per-tab view. `tabs.getCurrent`,
  `windows.getCurrent` and `lastFocusedWindow` are not covered.
- The store button hook relies on the store's private browser contract
  (`chrome.webstorePrivate`). If Google changes it, the strip's "Add" still
  works; the store's own button may then open Edge's dialog, and an extension
  added that way shows up turned off with an unknown source.
- Removing an extension when `extensions` is a junction: nothing is deleted
  through it; what the page shows is not verified yet.

