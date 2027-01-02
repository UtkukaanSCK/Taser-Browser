# Privacy and security

## Privacy

Three switches under "Privacy" in the settings, all on by default:

- **HTTPS-only** (`https_only`): an `http://` address is tried as `https://`
  first. If that fails, the tab shows Taser's error page saying "This site does not offer a secure connection", with "Open with http anyway" (load the http
  address; the host is then let through on http until Taser closes) and
  "Try again" (try https again). Local and private hosts (`localhost`,
  loopback, private and link-local addresses, single-label names, `.local`,
  `.lan`, `.internal`, `.home.arpa`, `.test` and the like) and addresses with
  an explicit port are never upgraded.
- **Tracking parameters** (`strip_params`): known click-tracking parameters
  (`utm_*`, `fbclid`, `gclid`, `dclid`, `msclkid`, `mc_eid`, `igshid`,
  `yclid`, `_hsenc`, `_hsmsclk` and others, in `src/url_clean.rs`) are removed
  from the address before a page loads. The rest of the query, its order and
  the `#fragment` stay. When a page or a redirect asked for the load, the
  address bar does not take the cleaned (or upgraded) address until it opens.
- **Global Privacy Control** (`gpc`): every request a tab makes carries
  `Sec-GPC: 1`, and pages see `navigator.globalPrivacyControl === true`.

Under "Browsing data", "Clear browsing data on exit" (off by
default) clears history, cookies and site data, and the cache at each quit
and when Windows signs out or shuts down; what that could not finish, or a
crash left, is cleared at the next start; see ["Clearing at quit"](features.md#history-suggestions-and-clearing-data).

Setup's privacy page asks whether Taser should install uBlock Origin Lite
(an ad and tracker blocker) from the Chrome Web Store on its first start,
ticked by default, and links to this section. Cleared, Taser does not
download it (`first_run_ublock` in `settings.json`; see
[extensions.md](extensions.md)). A profile with no answer in its
`settings.json`, such as one Setup never wrote, installs it, as Taser did
before Setup asked. Once installed it is removed on the Extensions page like
any other extension, and Taser does not install it again.

Setup's import page (shown when Google Chrome, Microsoft Edge or Brave is
found) is at "Don't import" until you pick a browser. Setup itself only looks
whether that browser's `Local State` file is there. With a browser picked,
Taser reads these files of one of its profiles at its next start, and at later
ones while the import is unfinished (three starts at most; see
["Importing from another browser"](features.md#importing-from-another-browser)):
`Local State` (which profile was used last; when that does not say, also the
names of the profile folders); `Bookmarks` and
`AccountBookmarks`; `Preferences` and `Secure Preferences` (which extensions);
`History` with `History-wal` or `History-journal`. It only reads them: history
is copied into `import-tmp` in Taser's data folder, only the copy is opened as
a database, and it is deleted afterwards (also when history is cleared, at
quit, by the uninstaller, and at the next start). The ids and names of the
extensions still to install are kept in `settings.json` until the import is
over. Taser never
opens `Login Data`, `Cookies` or `Web Data`, so no password, cookie, sign-in,
saved form or payment card is read; browsers tie those to themselves, and
getting round that is what password stealers do. What is read is treated as
untrusted: sizes and counts are capped, only web addresses are kept, and links
in place of the files are not followed for history. Nothing of it is sent
anywhere; the only requests are the Chrome Web Store downloads of the
extensions taken over, which tell the store their ids. Those extensions are
installed without the question Taser asks for one you add yourself.

Apart from the Chrome Web Store requests for extensions (see
[extensions.md](extensions.md)), Taser's own requests are for its
updates: a daily check and, only when you press "Update", that check once
more and two downloads.
While "Check for new versions once a day" (under "Updates", on by default)
is on, it asks
`https://api.github.com/repositories/1455381198/releases/latest` (the
repository by its number, which GitHub never gives to another, not by
name) at most once a day, the first time about a minute after start-up. Taser
makes this request only to `api.github.com` (on port 443, redirects
included), with the User-Agent `Taser`, and no cookie, credentials or
profile data. GitHub sees your IP address, as any site you visit does; if
Windows is set to find a proxy automatically, finding it may fetch the
network's proxy script first. From the answer Taser reads the version,
whether it is a draft or pre-release, the release notes, and the
addresses of the release page, of `SHA256SUMS.txt` and of the Setup
for the architecture this Taser was built for (`taser-setup.exe` for
x64, `taser-setup-arm64.exe` for ARM64). Those addresses are used only in the exact form GitHub
gives them (see the known limits below), and of them only the
repository's owner and name are kept; the check follows none of them.
Turning the switch off stops the daily check and an update under way.

Updating to a newer version (only when you press "Update") asks the same
address once more (same host, limits and User-Agent), to be sure the
release is still the newest, then downloads two files of that release from
`github.com` (GitHub's file hosts `objects.githubusercontent.com` and
`release-assets.githubusercontent.com` may answer the redirect), on port
443 only: `SHA256SUMS.txt` (at most 4 KiB) and that Setup (at most
32 MiB). Their addresses are built from the version and the repository's
owner and name that this answer gave. Setup is
checked against the SHA-256 that `SHA256SUMS.txt` gives for it before it
is written to the profile's `update\` folder; the file is then opened
again (a link put in its place is refused, not followed), held open, so
that no other program can write to it, rename it or delete it under that
name before it starts, read back and compared, and started from there. A
download that does not match is never written; a mismatch, a missing
file or any other failure runs nothing and leaves no file behind. No
Mark-of-the-Web is added to the
file, since it was checked here: Windows' warning for downloaded programs
does not appear, though antivirus still scans it and Smart App Control or
a company policy may still refuse an unsigned Setup.

Taser keeps a log, `taser.log`, in its profile folder (see
["Data files"](features.md#data-files)). It stays on the computer: Taser
never uploads it or sends it anywhere. Deleting it loses nothing. It keeps
out what you browse: every line in the file (a panic's included), and every
other line on stderr, has its addresses (anything with `://`, and `data:`, `javascript:`, `mailto:`,
`about:`, `blob:`, `view-source:`, `xb:`, `file:` addresses) replaced by
`<url>` and your user folder by `%USERPROFILE%` (also in its short 8.3
form; a local app data folder outside it becomes `%LOCALAPPDATA%`). Taser
never logs page titles, typed text, bookmarks or history entries, and a
profile file that cannot be read is logged with its line and column, not
its contents. It does name extensions by their ID (when one is installed,
when an install or removal fails, or when Taser turns one off because it
did not install it), so it can show which extensions you have. When a
WebView2 process fails, the line gives the reason and the exit code, and
for a renderer the sort of webview it drew (a tab, the strip, ...), never
the page. For a page that does not respond a second line says how long its
process was busy in two seconds and how many pages are in it. A panic (how Rust stops on an error in Taser, or in a
library it uses, that the code cannot go on from) adds one line to the
file, with its place in the code and its message; stderr shows the panic
as Rust prints it, not hidden. That message is whatever the failing code
said: in the file its addresses and user folder are hidden, and so is the
string Rust's slicing errors quote (as `<text>`); nothing else in it is
checked. This cannot be turned off. The bug report form asks for the file;
read it before you attach it.

Known limits, left as they are:

- A rewritten load (stripped or upgraded) is started again as a plain GET: a
  form posted to an address with tracking parameters, or to http, loses its
  body. Each load is rewritten at most 4 times, so two rewrites cannot loop.
- An https page that redirects back to http on the same host is let through
  on http (the site asks for it); it is not marked as an exception.
- The http exceptions are for the run only and are not saved.
- Turning GPC off or on reaches requests at once but `navigator` only in
  documents loaded after; open pages see the change when they are reloaded.
- GPC is set with WebView2's request hook (`WebResourceRequested` on every
  request of the tab) while it is on. With the hook in place, adding or
  updating an extension cancels a page load still in flight in an open tab;
  the tab keeps its previous page until it is loaded again.
- Only top-level page loads are rewritten; frames and requests a page makes
  itself keep their addresses.
- In the log, an address is hidden up to the first space in it; addresses
  normally arrive encoded, without spaces.
- In the log, only addresses with `://` and the eight schemes above are
  recognised. Other schemes (`tel:`, `sms:`, `steam:`) and host names with
  no scheme (`example.com`) are not, so no log line carries them: a failed
  external-application launch is logged with its tab number, not its
  scheme.
- In the log, the user folder and the local app data folder are recognised
  by their paths (long or 8.3 form, any case, either slash); reached
  another way (a junction, a mapped drive, the 8.3 form of a folder below
  them) they are not hidden.
- `SHA256SUMS.txt` comes from the same release as Setup: it catches a
  download that is broken or not the one in the release; it does not
  prove who made the release. Someone with write access to the
  repository, a tampered build, or anyone who can intercept HTTPS with a
  certificate this computer trusts can supply both files. Setup is not
  code-signed yet. Each release carries a provenance attestation (see
  "Releasing" in [development.md](development.md)), but Taser does not
  check it.
- The check finds the latest release by the repository's number, which
  GitHub never gives to another. The addresses of the Setup,
  `SHA256SUMS.txt` and the release page come from that same answer, so
  they carry the repository's present owner and name. They are taken only
  in the exact form
  `https://github.com/<owner>/<repo>/releases/download/v<version>/<file>`
  (and `…/releases/tag/v<version>` for the page), with the same owner and
  repository in all three and the version the answer announces; anything
  else (another host, path, file name or version, a query or fragment, a
  name outside GitHub's rules) means no update is offered. So an account
  or repository name that was given up and then taken by someone else can
  neither make Taser offer a version nor serve the files.
  "Update" downloads from the names in the answer it gets when it is
  pressed. "Release page" opens the names from the last answer kept in
  `update.json`: until the next check (or longer, if checks fail or are
  off), a page under a name given up since could be opened, but nothing
  from it is downloaded or run. Deleting the repository does not open
  this either: the check by number then finds nothing to offer. This does
  not change who controls updates: whoever controls the repository (its
  owner's account, or anyone with write access to it) still decides what
  Taser installs, and the attestation is still not checked (see the point
  above).
- Taser does not offer "Update" while it runs elevated (as administrator),
  or when Windows does not say: Setup would start elevated from the
  `update\` folder in the user's profile, whose parent folders a program
  at the user's normal level can move (see the next point). The page then
  offers the release page only. (With
  User Account Control off every administrator is elevated, so there
  "Update" is never offered.)
- Holding the downloaded Setup open stops other programs from changing
  that file under its name, not the folders above it: a program running
  as the same user could still move or replace those before Setup starts.
- Without a profile folder Taser can write to, the time of the last update
  check is not kept, so each start asks again (once).
- Only a panic is logged as Taser ends. A stack overflow, running out of
  memory, or a fault in native code (WebView2's own, or Windows') ends Taser
  without a line about it: the log then stops after its last ordinary line.

## Network address in calls (WebRTC)

Pages make calls and send data straight to another computer with WebRTC, and
the page learns the network addresses that could be used. "Network address in
calls (WebRTC)", under "Privacy" in the settings, limits which (`webrtc` in
`settings.json`):

| Choice | What a page gets |
| --- | --- |
| Standard (default) | the browser engine's own behaviour, no switch added. A page without the microphone sees made-up local names (`….local`) and, through a server it picks, the public address. Once it may use the microphone it sees the real addresses of every network adapter |
| Hide local address | no local address or name, also with the microphone allowed. The public address is still shown |
| Only through the proxy (calls may fail) | no address, and nothing is sent over UDP outside a proxy. Calls work only through a relay reached over TCP |

It is one setting for all windows, private ones and containers included,
because all of them share one browser process. That process gets it when it
starts (`--webrtc-ip-handling-policy`, `ui::release_args`), so a change takes
effect after Taser is restarted. Only two fixed texts can be added to the
process's arguments; an unknown value in the file reads as Standard.

What each choice does was tried with WebView2 runtime 159.0.4402.78, against
servers on the same computer, without extensions.

Known limits, left as they are:

- It is about WebRTC only. Every site sees the public address you connect
  from, whatever is chosen.
- With "Hide local address" a call straight between two computers of the same
  network has no local address to use, and may fail.
- "Only through the proxy" does not set up a proxy. With none in Windows'
  settings, a page can still reach a relay over TCP directly, and the relay
  sees the public address.
- An extension that sets this itself, as some VPN extensions do, probably
  takes precedence. This was not tried.
- Started again right after a change, Taser waits up to about 10 seconds for
  the old browser process to end. If it is still there, a message says the
  previous Taser is still closing; the choice is kept for the next start.
- A later runtime could drop the switch; it would then act like Standard, with
  no message.

There is no choice of a secure DNS provider: WebView2 has no setting for it,
and the browser engine reads it only from an internal file that is not meant
to be edited. Windows has a setting of its own (DNS over HTTPS, in the network
adapter's DNS settings), which serves every program.

## What sites see

Web pages are told the browser is Chromium and Taser, not Microsoft Edge.
The `User-Agent` string is WebView2's own without its `Edg/…` token, and
the `Sec-CH-UA` request headers and `navigator.userAgentData` name
"Chromium", "Taser" and the made-up brand Chromium adds to the list.
Versions, platform and processor are the engine's own answers: nothing about
the computer is made up. This covers tabs (normal, private and in containers), the windows pages open
and extensions' toolbar popups.

Taser asks the engine what it is in a hidden page of its own that reaches no
network, and tries the override on that page before any tab gets it. The
answer is kept in `engine.json` in the profile, so the next start need not
wait for it; the engine is asked again once its version, Windows' build or
the processor Taser was built for is another, or the file is missing or not
as expected. If the answer has a shape Taser does not know, or the engine
refuses the override, the engine's identity is left as it was, the
`User-Agent` string included, and `taser.log` says so: tabs then say
Microsoft Edge everywhere. (Should the engine accept it there and refuse it
for one tab, that tab's `User-Agent` is put back, and its first page may
have left without the `Edg/…` token but with Edge's `Sec-CH-UA`.)

A window a page opens asks for its page, and a frame of another site for
what its HTML names, before the override has reached it. Taser therefore
also looks at each request on its way out, takes an `Edg/…` token out of its
`User-Agent` and replaces `Sec-CH-UA`, `Sec-CH-UA-Full-Version` and
`Sec-CH-UA-Full-Version-List` where the brands still name Edge. This is the
same hook Global Privacy Control uses, so with it on (the default) the
requests pass through Taser already; with it off they now do too.

Naming Taser tells a site which browser you use. Few people use it, so the
name narrows down who you are more than Edge's did. It is not a disguise
either way: a site that looks for differences between browsers can find
them.

Known limits, where a site still sees Microsoft Edge (measured on loopback
with WebView2 159.0.4402.78 unless said otherwise):

- Scripts in shared workers and service workers: `navigator.userAgent` and
  `navigator.userAgentData` in them name Edge, though their requests carry
  the `User-Agent` without the `Edg/…` token and no `Sec-CH-UA`. Attaching to
  them left pages loading forever. Extensions' background workers are
  service workers (not measured).
- The request for the script of a worker that another worker starts
  carries the `Edg/…` token in its `User-Agent`.
- A script that reads `navigator.userAgentData` as a frame of another site
  or a worker starts may still see Edge: the override reaches them without
  holding them back, since holding them back left pages loading forever. For
  a frame's first inline script it depends on timing: one measurement saw it
  in 87 of 553 loads (about one in six), a later one in none of 150. 200 ms
  later every frame read Taser (420 loads).
- A frame inside a frame of another site: the script and image its HTML
  names are asked for with Edge's `Sec-CH-UA`. Taser is not told of these
  requests, so it cannot replace the headers. What the frame loads or reads
  a moment later says Taser.
- A window a page opens is given the override as it starts to load, so its
  first script could still see Edge. The self-test, which looks for it, has not
  seen it happen.
- If the engine has not answered 3 seconds after Taser started, the tabs
  made until it does keep Edge's name until they are closed.

## Saved passwords

"Offer to save passwords", under "Forms and passwords" in the settings, is off
by default. While it is on, WebView2 (not Taser) offers to save the name and
password you sign in to a site with, and fills them in there later. Taser
never sees them.

- They are kept in the WebView2 profile of the tab, on this PC. Microsoft
  documents Edge's store as encrypted with a key that Windows protects for your
  user account: another program running as you can still read it.
- **Containers** each have saved passwords of their own, as they have their
  own cookies. The switch is one for all of them. Deleting a container deletes
  its passwords.
- **Private windows** never offer to save a password, whatever the switch
  says, and have none to fill in.
- "Delete all saved passwords" (asked first) deletes them in the normal profile
  and in every container. "Clear browsing data", now or at quit, keeps them.
  A private window's settings page has no such button.

Known limits, left as they are:

- WebView2 can neither list the saved passwords nor delete one of them, and
  does not open Edge's own page for them
  ([WebView2Feedback #5786](https://github.com/MicrosoftEdge/WebView2Feedback/issues/5786)):
  Taser can only delete them all.
- Turning the switch off stops new offers. WebView2 still fills in what is
  already saved until it is deleted.
- They are not synced, imported or exported.

## Containers

A container tab runs in a WebView2 profile of its own, so its cookies, site
data, cache, HTTP sign-ins, saved passwords and site permissions are not shared with other
containers or with tabs outside containers (how they are used is in
[features.md](features.md#containers)). The three switches under "Privacy",
tracking prevention and "Clear browsing data" (now and at quit) reach every
container.

What it does not do:

- **Extensions do not run there**, an ad blocker included.
- It does not hide you from a site: the address your computer is seen at, and
  what the browser tells about itself, are the same in every container.
- History, bookmarks, site icons, the download list and the suggestions in the
  address bar are shared, and what you download lands in the same folder.
- A site you chose to open over http, past the HTTPS-only page, stays allowed
  over http in every container, and in private windows, until Taser closes.
- If `containers.json` is lost or damaged, Taser reads its `.bak`, the list
  as it was before the last run that changed it: containers you added since
  are not in it. If the `.bak` is lost too, only the four starting containers
  come back, with whatever their profiles still hold. Either way the data of a
  container that is no longer in the list stays on disk: no tab reaches it,
  and neither "Clear browsing data" nor "Delete all saved passwords" clears it.

## Private window

Ctrl+Shift+N (or "New private window" in the menu) opens a window whose pages
are kept in memory only (the window's use is in [features.md](features.md#session-window-and-single-instance)).
What it does and does not do, so the name is not taken for more:

**What it does**

- Its tabs run in WebView2's InPrivate mode, in a profile of their own
  (`XbPrivate`), apart from the one the normal windows use. Cookies, site data,
  the cache and WebView2's own history are in memory, shared by every private
  window, and discarded when the last private window closes: the CI self-test
  check `private-a-new-private-window-starts-without-the-old-cookies` (passed in
  CI) sets a cookie in a private window, closes the last one, opens another and
  finds the cookie gone. Taser asks WebView2
  for that mode and reads back that it got it before a private tab loads
  anything; on a runtime that cannot give it, the tab is not made.
- Taser's own files hold nothing of it: no `history.jsonl` record, no site icon in
  `site-icons.json`, no entry in
  `session.json` or `window.json`, and a closed private tab is not remembered
  for Ctrl+Shift+T, which does nothing in a private window (the list is the
  normal windows'). "Clear browsing data" is not offered there either: it
  clears the normal profile. The window's place is not saved either.
- No extensions run there (they live in the normal profile), so a private page
  meets no extension's code, and there is no Web Store install from it.
- Autofill and password saving are off, whatever the settings say.
- A link, Ctrl+click or pop-up from a private tab opens a private tab in the
  same window; nothing a private page asks for opens in a normal window. A
  pop-up is made by Taser in the same InPrivate profile as the page that
  opened it, and its `window.opener` is that page.
- A tab never moves between a private and a normal window.

**What still reaches the disk**

| What | In a private window |
| --- | --- |
| Browsing data: cookies, storage, IndexedDB, cache, WebView2's history | held in memory and discarded with the last private window (the check above). That none of it is written to the profile's folder is not verified here: the 2026-12-09 probe in [v0.5-design.md](v0.5-design.md) saw no marker in the private profile's files, and the manual checklist repeats it |
| The profile's folder `EBWebView\WV2Profile_xbprivate\` | created: databases with no data rows and preferences, about 0.9 MB. It stays after the window closes. |
| Downloads | the file you save is in the download folder, as in other browsers' private modes; Taser's list of them ends with the last private window, the file does not |
| Screenshots | the picture you take is in the download folder, under a name of the date and time; no list and no history has it |
| Bookmarks | a bookmark you add is kept in `bookmarks.json`, a folder you make in `bookmark-folders.json`: adding one is your choice. Once you arrange the bookmarks bar, `bookmark-folders.json` also holds the addresses and folder names of up to 100 of its items; what you delete or move off the bar is taken out of it |
| New tab page | a shortcut of your own added in the settings there is kept in the normal profile's `settings.json`, a picture chosen there is copied into the normal profile as `newtab-background.jpg`: the settings are one for all windows |
| `taser.log` | as everywhere: addresses written as `<url>`, titles never |
| Crash dumps (`EBWebView\Crashpad\`) | browser-wide: a dump of a crashed renderer may hold page content. Not tested. |
| GPU and shader caches (`GPUPersistentCache`, `ShaderCache`) | browser-wide: whether a private page's WebGL shaders are kept there was not tested |
| Windows | the page file and the hibernation file can hold any process's memory: outside Taser's reach |

The address bar of a private window still suggests from the normal history
and the bookmarks (they are the user's), and the history page (Ctrl+H) shows
the normal history.

**Known limits, left as they are**

- It does not hide what you do from the sites, your network, your employer or
  your internet provider, nor from software on this computer (a keylogger, the
  extensions you installed in normal windows do not run there but are not
  removed).
- The private profile is not deleted when the private window closes, only its
  data: WebView2 discards the data when the profile's last webview closes (the
  cookie check above), and the profile's folder, with its empty databases,
  stays.
- Programs, installers and scripts you download still open WebView2's own
  download window (see "Downloads" in [features.md](features.md)); that
  window lists the downloads of the profile it hangs on, and what WebView2
  keeps of a private profile's list was not tested. Taser's own list does not
  show a private download anywhere but in private windows.
- Two private windows share one session: a cookie set in one is seen in the
  other, as in other browsers.
- Extensions are not offered in private windows at all. A per-extension "Allow
  in private windows" needs `chrome.storage` in an InPrivate profile tested
  first (below).

**Not verified** (see [v0.5-design.md](v0.5-design.md), "A private window whose
profile is never written"): that no private page content is written to the
private profile's folder or anywhere else on disk (the searches of the
manual checklist were not done on a real profile); crash dumps after a private renderer crashes; the
GPU and shader caches after a private page uses WebGL; an extension's
`chrome.storage` in an InPrivate profile; what WebView2's download list keeps
for a private profile. [v0.5-manual-checklist.md](v0.5-manual-checklist.md)
lists the steps that repeat the disk search on a real profile.

## Reader view

The reader view (see [features.md](features.md), "Reader view") draws a page's
article in a page of Taser's own, so what it takes from the site is handled as
hostile:

- The article is taken by a script run in an isolated world of the page, which
  the page's scripts cannot change. What comes back is checked in Rust: a
  closed set of blocks of plain text, with limits on their number, size and
  nesting, and `http`/`https` links outside Taser's own host. No HTML, style or
  attribute of the page reaches the reader, which draws with `textContent`
  under the same strict Content Security Policy as the rest of the interface.
- The reader's webview is a separate one in an InPrivate profile of its own
  (`XbReader`), for normal and private windows alike. It can ask only to be sent
  the article, to be closed and to follow one of its links by number.
- Nothing is written to disk, and nothing is requested from the network: images
  are left out, and the names in its links are not looked up before one is
  followed (`X-DNS-Prefetch-Control: off`).
- Known limit: a link followed from the reader is loaded by Taser, not by the
  site's page, so the site it leads to is expected to see it as it sees a typed
  address (`Sec-Fetch-Site: none`, `SameSite=Strict` cookies sent), not as a
  link from another site. Starting it from the page would let the page's
  scripts see it and send it elsewhere.

## Security indicator and external applications

The start of the address box shows the connection of the page on screen: a lock
for https, "Not secure" for http, "Certificate error" for a host whose
certificate failed in this run, and "Page crashed" with a reload button for a
crashed tab (the tab itself stays empty). A page that does not answer a click
or a key for some seconds gets "Page not responding" and the same button; the
mark goes by itself if the page answers again. A line over the page says it too,
with the keys that reload it. Reloading such a page ends its
renderer first, as a page whose script never lets go cannot be loaded again
otherwise. Pages that share the renderer (usually a page and the windows it
opened) stop responding together, and the others are then marked "Page
crashed", to be reloaded where they are; what was typed in them is lost. An address typed (or a bookmark opened) in the tab
of such a page does the same: the page is ended and the address loads. If the
page was not known to hang, it has about five seconds to answer, and is then
ended only if its process is busy, not if it waits for an answer to a question
of its own ("Leave site?"). Every state has its own icon or text,
never colour alone, and is read out by screen readers when it changes. After
more than 64 hosts with certificate errors in one run, no https page counts as
secure until the next start; the indicator then says "Certificates are not trusted" (told once, not in a dialog).
The settings tab (`taser://settings`) shows a neutral "Taser page" mark in
their place: it is a page of Taser's own, with no site, connection or
permissions behind it, so the mark is no button and there is no site panel. That
page lives in the profile of the strip and the overlay and has a channel of its
own to Rust that carries settings commands only (the strip and the overlay
cannot send them, but for the "Customize" panel, whose `cz-set` carries one of
those about the look and nothing else; a web page cannot reach it); it cannot navigate away from
itself, open a window or start a download, and a web page cannot load it.

A click on the indicator (or Enter on it) opens the site information panel
under it, for the page's site (`scheme://host[:port]`; http and https pages
only). A host written with a trailing dot (`https://example.com.`) is a
site of its own for cookies and storage, so the panel names it with the dot
and deletes its data, not that of the address without it; the two share their
permissions (WebView2 keeps them together).
It names the site and its connection and lists its permissions: Location, Camera, Microphone, Notifications, Clipboard and Autoplay always, any
other kind only once the site has one set. Each has "Ask" (for autoplay "Default"), "Allow" or "Block". A choice is kept in the profile at
once; some take effect when the page is loaded again. "Delete this site's data" asks first, then deletes that one site's cookies and storage (local and
session storage, IndexedDB, cache storage, service workers), leaving every
other site and the extensions' storage as they were. It covers that one
address: you may stay signed in where the site keeps its sign-in on another
address, and cookies set for the whole domain may remain. Tracker blocking stays
one profile-wide level (WebView2 has no per-site switch for it); uBlock Origin
Lite has its own per-site switch in its popup.

The settings tab's "Site permissions" section lists the same saved
permissions for every site at once, resets one site's and deletes one site's
data (see [features.md](features.md#menu-downloads-and-settings)). The
addresses come from the profile: they are checked to be web origins, bounded
in number and length and drawn as text, and a command naming a site is obeyed
only if that list has it. The settings page's channel can name no permission
kind or state, so it cannot grant anything. It does reset refusals too: a
site that was blocked may then ask again.

A page opens a window only when a click or key press of the user asked for it,
and only at a web address or empty (`about:blank`, which the page then sends to
an address the tab checks like a clicked link); otherwise `window.open` returns
`null`. The window is a tab like any other: the same
hooks, address checks, downloads and privacy rules, no access to Taser's own
pages or commands. The one thing it shares with its opener is what the web
gives a pop-up: `window.opener`, `postMessage` and `close()` between the two.
The opener can also write into the blank page such a window starts with, and it
chose the address the window loads, so the address bar does not name that
address until the window reports one of its own: a window that never gets an
answer cannot pass for the site it was pointed at.
A pop-up whose address Taser would change (HTTPS-only, tracking parameters) is
not linked to its page, so that the request is never sent as the page wrote it. A `noopener` window, which a
`target="_blank"` link is by default, has none of it.

A page never starts another application by itself. A `mailto:`, `tel:` or
similar link the user clicked shows a question in the overlay (the scheme, the
asking site and the whole address). "Open" counts only after a short pause
(500 ms) since the question appeared, and anything that closes the question
(Esc, a click elsewhere, a tab switch, a navigation, 60 s) answers "no".
Every other `ms-` scheme is refused without a question.

A page that cannot load (unknown host, no connection, refused connection,
time-out, bad certificate) shows Taser's own error page, never
WebView2's Edge-branded one: a title for the kind of error, a short
explanation, the failed address as plain text and a "Try again" button.
The address bar keeps the failed address, the error page never shows the
lock, and Back and Forward step over it like any page. The page is written
only into WebView2's error document (`chrome-error://`), which no site can
load or script, and only as text. The script runs without a user gesture and
stops unless `location.protocol`, which a page cannot replace, says it is in
that document, so a page that committed first gets neither. A bad certificate
has no "proceed anyway".

Known limits, left as they are:

- A real certificate error has not been checked against the error page here;
  the self-test checks unreachable hosts only.
- `ms-windows-store:` is the one `ms-` scheme let through (to the same
  question), because sites link to their Store page and it only shows a page
  of the Store.
- The question appears at a random spot near the middle, so a page cannot
  place a button under "Open" beforehand. In a narrow or short window there is
  little room around the middle and the spot hardly moves; the 500 ms pause
  still holds.
- WebView2's own find bar (Ctrl+F) is a separate window: whether it follows
  the window when the window is moved has not been verified.

