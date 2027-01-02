# Changelog

What each release of Taser changed. The release workflow copies a
version's section into its GitHub release.

## [Unreleased]

### Changed

- Over a color, a wallpaper or a picture, the new tab page no longer puts boxes
  behind its name, clock, captions and shortcuts, nor discs behind the sites'
  icons. The words are white or black, whichever stands out.
- A page that stops responding says so in a line over the page as well, with
  the keys that reload it, and the log tells whether its process was busy.

### Fixed

- An address typed in a tab whose page had stopped responding could wait for
  good if it was on the same site. Taser now ends that page after about five
  seconds and loads the address.

## [0.7.0] - 2027-01-02

Two tabs side by side, workspaces, wallpapers and theme colors, a bookmarks
bar, toolbar buttons and keyboard shortcuts you choose yourself, and bringing
things over from Chrome, Edge or Brave; long-asleep tabs give their memory
back, and sites see Taser under its own name.

### Added

- A "Customize" panel beside the new tab page, with the wallpapers, light or
  dark, the theme color, corners, density and what the page shows. Each choice
  is seen at once. It opens from a button beside a new tab page and from the
  menu.
- Split view: two tabs side by side in one window, with a divider you can drag
  or move from the keyboard. "Open in split view" in a tab's menu puts it
  beside the tab you are on; the pair comes back with the last session. A click
  or a tap in a side makes it the one the address bar and the shortcuts act
  on. A page that takes the keyboard from the other side by itself has it
  handed back, but keys typed before that can reach it; the third time, the
  pair is separated. Two shortcuts, without keys until you choose them, open
  or separate a pair and go to its other side. While the "Customize" panel is
  open, the active tab is shown alone.
- Workspaces: named sets of tabs in one window, one in the strip at a time. Make
  the first from "Workspaces" in the menu, or with "Move to new workspace" in a
  tab's menu; a button at the left of the tab bar then switches between them.
  The others' tabs stay open, and all of them come back with the last session.
  Two shortcuts, without keys until you choose them, go to the next and the
  previous one.
- More on the right-click menu of a web page: open a link in a new tab behind
  the page, in split view, in a new window or in a new private window, open an
  image in a new tab, and search for the selected text with your search engine.
- A page that stops responding says so in the address box, with a button to
  reload it. Reloading now frees such a page, and the pages that were stuck with
  it; before, only closing Taser did.
- Keyboard shortcuts can be changed or turned off, in Settings under
  "Keyboard shortcuts". Tooltips and menus show the keys in use.
- Choose the toolbar's buttons under Settings, "Appearance": show or hide Home,
  Extensions and Downloads and set their order, also to either side of the
  address bar. A hidden button is still in the menu, and the downloads button
  still appears while a download is running, paused or waiting for you.
- A bookmarks bar under the toolbar (Settings, "Appearance", or Ctrl+Shift+B):
  always, only on the new tab page, or never (the default). Folders open as a
  list, what does not fit is behind "»", and a right click has the list's
  actions.
- Arrange the bookmarks bar: drag an item along it or onto one of its folders,
  or use "Move left" and "Move right" in its menu. Drop the page's icon from
  the address bar, or a link, on the bar to bookmark it there.
- A compact density under Settings, "Appearance": a lower tab bar and toolbar,
  so the page gets more room. Click areas stay at least 24 by 24 px.
- A theme color and a corner shape under Settings, "Appearance": the default
  grays, eight ready colors or your own, in light and dark, and square, normal
  or round corners. Text stays readable with any color.
- Twelve ready wallpapers under Settings, "Appearance". One dresses the new tab
  page and, unless you turn it off, the tabs and toolbar too, as your own new
  tab picture now can. Choosing one sets the theme color to "Match the
  background", which takes its color from the wallpaper, your one color or
  your picture. Private windows keep plain tabs and toolbar, and Windows
  contrast themes plain colors everywhere.
- Over a color or a picture, the new tab page no longer covers it with one
  solid panel: the content sits on it, the search box and tiles on frosted
  surfaces.
- A large download (50 MiB or more) is fetched over several connections at
  once when the server allows it.
- Setup can bring things over from Google Chrome, Microsoft Edge or Brave when
  one is on the PC: bookmarks, history, and the extensions you added from the
  Chrome Web Store, downloaded from the store again. It is off unless you pick
  a browser. Passwords, cookies and sign-ins are not brought over. An extension
  that can change the proxy, and a second content blocker while one is on, are
  installed but left turned off; the Extensions page says why.
- The new tab page can be your own, in the settings tab's "New tab page" section: a
  colour or a picture behind it, the name, clock, search box, most visited and
  bookmarks each shown or hidden, one to three rows, and up to 20 shortcuts
  you add yourself.
- "Network address in calls (WebRTC)" in Settings under "Privacy": keep your
  computer's local network address from sites, or let calls go only through a
  proxy or relay, where they may fail. It takes effect after a restart, and
  sites still see your public address.

### Changed

- A tab that has slept for an hour gives its memory back: its page is closed
  and loaded again, scrolled to where it was, when you go back to the tab. Only
  a page you have not clicked or typed in, with nothing to go back to, is
  closed; pinned and muted tabs, containers and private windows are left alone.
- Sites now see Taser as Chromium and Taser, no longer as Microsoft Edge: the
  user agent has no "Edg" token and the client hints name "Taser". Scripts in
  shared and service workers still see Edge, and so can one that runs just as
  a frame of another site starts ("What sites see" in
  docs/privacy-and-security.md).
- `taser.log` now says how each run ended, and when WebView2's browser
  process or a page's process exits or stops responding, with the reason and
  exit code, so that a crash can be told from a normal close. No address or
  title is written.
- A tab that a page opens (a link in a new tab, a pop-up) goes to the end of
  the strip, like Ctrl+T, and no longer right after the page's own tab. In a
  tab group it goes to the end of the group.
- A tab that a page opens comes to the front only if that page's tab is the
  active one. From any other tab it now opens behind, for every page, in split
  view or not.
- Starting Taser while it is already open opens a new window, as Ctrl+N does,
  instead of only bringing the open one forward.
- The "Taser is already open" message now says to close the open Taser and
  start it again.

### Fixed

- When Windows signed out or shut down with Taser open, the last second or two
  of tab and history changes were lost, and "Clear browsing data on exit" did
  not run until the next start. Taser now saves and clears in the few seconds
  Windows gives it; what does not finish then is still cleared at the next
  start.
- A page or site icon that arrived while "Clear browsing data on exit" was
  clearing could be written back to history after the clear.
- A download that a site opens in a new tab stayed at 0 in the downloads list
  and could not be cancelled, although the file arrived. It is now followed to
  its end like any other.
- Opening a link from another program said "Taser is already open" when the
  Taser in use was another copy than the installed one (a portable one, say).
  The link now opens in the one in use, once both copies have this fix.
- A site with no icon could get the icon of the site before it on the new tab
  page, now and then, when its page loaded very quickly.
- "Clear browsing data" could say the history was cleared although its file
  could not be written (a full disk, a file held by another program). It now
  says so only once the files are written, and clearing at quit that fails
  this way is tried again at the next start.
- Starting Taser while the open one could not be verified (one run as
  administrator, say) wrote the same "skipped the IPC windows" line to
  `taser.log` many times a second. It is now written once per process.
- "Delete all history" said "History deleted." before the file was written. It
  now says it once it is, and says so when the history list could not delete
  something from the disk.
- A sign-in or payment button that opens an empty window first and sends it to
  its page afterwards did nothing, or the site said the pop-up was blocked. The
  window now opens as a tab linked to the site, on a click or key press only.

## [0.6.0] - 2026-12-26

Tabs in a column on the left, tab groups, containers that keep two accounts of
one site apart, a list of recently closed tabs, a reader view, picture in
picture and screenshots; unused tabs sleep, the address bar completes what you
type, and a sign-in pop-up can answer the page that opened it.

### Added

- More on a tab's right-click menu: "Reload", "Duplicate tab", "Close other
  tabs" and "Close tabs to the right". Pinned tabs stay open. Tabs closed
  together are one entry in "Recently closed", so one Ctrl+Shift+T brings them
  all back.
- "Move to window" on a tab's right-click menu moves the tab to another open
  window, private tabs between private windows only, without loading its page
  again. A window left with no tabs is closed.
- A window you close is one entry in "Recently closed": Ctrl+Shift+T or a click
  brings the whole window back, with its tabs, their order, pins, groups and
  containers, until you quit Taser. Private windows are never kept. The list
  holds at most 2,000 tabs in all, the oldest entries making room.
- Folders in the bookmark list (Ctrl+Shift+O): open and close them, make new
  ones, rename and delete them. Deleting one that is not empty asks first and
  says how many bookmarks go with it. The bookmark editor (Ctrl+D) moves a
  bookmark to another folder.
- "Make Taser the default" under "Startup" in the settings: it opens Windows'
  Default apps settings at Taser, where you choose. Not offered for a portable
  copy, which Windows does not know.
- Search keywords in the address bar: `@g`, `@b` or `@d`, a space and your
  words search Google, Bing or DuckDuckGo just once.
- A search engine of your own: a name and an `https` address with `%s` where
  the words go, set under "Search" in the settings. It can be the default, and
  `@c` searches with it.
- A right-click menu in Taser's own text boxes (the address bar, the history
  and bookmark searches and names, the settings): Cut, Copy, Paste and Select
  all, and "Paste and go" in the address bar. The Menu key and Shift+F10 open
  it too.
- Open a history entry or an address suggestion in a new tab: Ctrl+click or a
  middle click opens it behind the tab you are on, and Alt+Enter in the address
  bar opens what you typed in a new tab. From a container tab, Alt+Enter stays
  in its container.
- More of the keys other browsers have: Alt+D and F6 go to the address bar,
  Ctrl+K and Ctrl+E go there to search (text after "?" is searched for),
  Ctrl+F5 and Ctrl+Shift+R reload without the cache, and Ctrl+Shift+Delete
  opens the privacy settings, where browsing data is cleared. Sites that use
  Ctrl+K or Ctrl+E themselves no longer get those keys.
- Right click the Back or Forward button (or press Shift+F10 or the Menu key on
  it) for a list of the pages on that side of this tab, and go straight to one.
- "Recently closed" at the top of the history list (Ctrl+H): the last tabs you
  closed, by title and address; click one to bring back that tab, or its × to
  take it off the list. A tab of a container says which, and comes back in it.
- Tabs in a column on the left instead of along the top: a switch under
  "Tabs" in the settings, off until you turn it on. Drag the column's edge
  (or use the left and right arrows on it) to set its width, and fold it to
  the tabs' icons with the button at the top left.
- Tab groups: put tabs in a named, coloured group from a tab's menu, collapse
  or expand it from its chip in the tab strip, and rename, recolour, ungroup or
  close it from the chip's menu. Drag a tab into a group or out of it; a
  group's last tab leaves when dragged past the group's end. A collapsed
  group's chip shows a speaker while one of its tabs plays sound. Groups come
  back with your session.
- Containers: tabs with their own cookies, site data and sign-ins, so two
  accounts of one site can be open side by side. Taser starts with Personal,
  Work, Banking and Shopping; add, rename, colour and delete them under
  "Containers" in the settings, and open a tab in one with "New tab in
  container" (the main menu, or a right click on the new tab button). Ad
  blockers and other extensions do not run in containers.
- A reader view. Ctrl+Shift+U or "Reader view" in the menu shows the article
  of the page as plain text (headings, paragraphs, lists, quotes, code and
  links) in the zoom and light or dark colours you use; the same key, Esc,
  Back or "Back to the page" returns to the page, which has not been reloaded.
  Images are left out. A page with no article says so. Nothing about it is
  saved or sent anywhere.
- Picture in picture from the menu or with Ctrl+Shift+Y: the page's main video
  goes into the floating window, and comes out again. A video in a frame from
  another address cannot be reached; Taser says so.
- A screenshot from the menu or with Ctrl+Shift+S: the visible part of the
  page is saved as a PNG in your download folder, never over a file that is
  there, and Taser says where it went. "Full-page screenshot" in the menu saves
  the whole page, also the part you would have to scroll to; of a page too large
  for one picture it saves the first part and says so.
- "Open Taser when Windows starts", a switch under "Startup" in the
  settings, off until you turn it on. It says when Windows has turned the
  entry off, and uninstalling removes it.
- "Site permissions" in the settings: the sites that have a saved permission,
  with what each may, and buttons to reset one site's permissions or delete
  the cookies and data of its address.
- The address bar completes what you type, as Chrome's does: with `yo` typed
  and youtube.com in your history, the box shows `youtube.com` with
  `utube.com` selected; Enter opens it, typing on replaces the selection. It
  completes only to the end of the host while you are still typing the
  host, never past a `?` or `#` in an address, never after Backspace or
  Delete, a paste or an IME composition; Enter opens the address the
  completion came from (an `http`-only host or one with a `www.` opens as it
  is in your history); and Esc takes it back before it closes the list. The suggestions now show each
  site's own small icon (or a page glyph) at 16 px, and the last row, with a
  magnifier, searches for the typed text on the engine you chose in the
  settings. Nothing is sent to the engine while you type.
- Sleeping tabs: a tab left unused in the background has its page suspended,
  and is resumed when you go back to it. It is on by default, after 30 minutes;
  the new "Tabs" section of the settings offers 5 minutes, 2 hours and never.
  Tabs playing sound, downloading, asking for a permission or on a site allowed
  to notify stay awake, and no tab sleeps while a picture-in-picture window is
  open. An upload a page runs from its own script is not seen
  and stops if the tab sleeps.
- "Ctrl+Tab goes to the tab used last", off by default, under "Tabs" in the
  settings.
- Closing a window or quitting asks first when two or more tabs would not come
  back at the next start. On by default; "Don't ask again" or the setting
  turns it off.
- A default zoom in the settings, for every page you have not zoomed yourself.
  Ctrl+0 goes back to it.
- "Offer to save passwords" in the settings, off until you turn it on: WebView2
  offers to save the password you sign in to a site with and fills it in later,
  never in a private window; each container has its own. WebView2 cannot show a
  list of them or delete just one, so "Delete all saved passwords" beside it
  deletes them all.
- "Always ask where to save files" in the settings: each download opens the
  Windows Save dialog. Off by default.
- `taser.log` now notes when WebView2's GPU process exits, with the reason
  and the exit code WebView2 gives (also in hex), in one line, not one per
  tab; exits within 2 s of a logged one share its line, so one line can
  stand for several. WebView2 starts it again and draws every page anew;
  until now nothing recorded it, so a report of stutters or mis-coloured
  blocks on a page could not be told apart from a GPU process that keeps
  restarting.
- "Clear browsing data" in the settings asks how far back to go: the last hour,
  24 hours, 7 days, 4 weeks or all time.
- Tabs move smoothly: a tab you drag stays under the pointer and the others
  slide out of its way. Nothing slides when Windows is set to reduce motion.
- The menu and the panels have round corners, and so have their rows.
- The buttons of the tab bar, the toolbar and the address box also take a click
  a few pixels beside them.

### Changed

- The settings open in a tab of their own (`taser://settings`), with an address
  for each section, instead of a panel over the page. The tab can be reloaded,
  kept open beside a page, and comes back with your session.
- A new look for the tab strip, menus and panels, new tab page, error pages and
  Setup's dark theme: the grey "Neutral" theme of the Astryx design system,
  with clearer borders.
- A tab's close button is larger, and its click area reaches the top of the tab
  bar, so in a maximized window a click at the very top of the screen hits it.

### Fixed

- The address bar no longer names a page before it has opened: while an address
  Taser cleaned of tracking codes or moved to `https` was loading, and in a
  window a page had just opened, it showed the new address over the old or a
  blank page.
- Measuring an open extension popup and writing Taser's error page no longer
  count as a click on the page, which it could use to do what only a click
  allows.
- A history file that another program kept open while Taser started could be
  replaced later by the visits of that run alone, losing the older ones. Taser
  now asks for it again and writes nothing to it before it was read.
- A download folder on a sleeping or disconnected drive no longer freezes the
  browser while Windows looks for it, at start, when a private or container tab
  is opened, or on "Apply" in the settings. Until the drive has answered,
  downloads go to the Downloads folder.
- Starting Taser again while it was still closing (a slow disk, a lot to
  clear at exit) could end in "Taser is already open" and no browser. The new
  start now sees that the old one is closing, waits up to 30 seconds for it and
  then opens.
- Starting Taser while another program held the name of its "already running"
  lock with something else could open a second Taser on the same profile. It
  now looks for the running one first and hands over to it.
- A screenshot that was written but could not be renamed (another program held
  the file) no longer just "could not be saved": the message names the `.part`
  file that holds the picture, and its folder.
- The tails of g, p and y were cut off in menus, lists and tab groups.
- A pop-up a page opens with `window.open` or a link is now the window the page
  asked for. It used to be an unrelated tab: `window.open` returned `null`
  (pages said the pop-up was blocked) and the new page had no `window.opener`.
  Now `window.opener`, `postMessage` and `window.close()` work between the two,
  so a sign-in pop-up that opens its address directly can finish, and a page
  that closes itself returns to the tab that opened it. A pop-up opened with
  no click is still refused (and gets `null`), a `noopener` window still has no
  opener, a pop-up opens as a tab and not as a small window, a private
  window's pop-ups stay in its private profile, and an address HTTPS-only or
  the tracking-parameter setting would change opens as a tab with no link to
  its page. An empty window a script sends to an address later
  (`window.open('')`, the way some sign-in libraries work) is still refused.
  Real sign-in sites have not been tried yet (see the v0.6 manual checklist).
- Leaving a page's full screen (Esc, a tab switch) no longer counts as a click
  on the page, which could use it to get past the pop-up blocker.
- A list or panel asked for in the instant after a tab was closed or switched
  no longer shuts again as soon as it opens.
- On an address with a trailing dot (`https://example.com./`), the site
  information panel names that address and "Delete this site's data" deletes
  what it stored. It used to delete the data of the address without the dot,
  which the browser keeps apart, and leave the page's own.

## [0.5.0] - 2026-12-15

More than one window and a private window, a downloads page of Taser's own,
a new tab page laid out around a search box with each site's own icon, a
question in Setup before uBlock Origin Lite is installed, Taser and Setup in
Turkish, and a Setup for Windows on ARM PCs (a beta: not yet tried on an ARM
PC).

### Added

- Setup's privacy page asks whether Taser should install uBlock Origin Lite
  (an ad and tracker blocker) on its first start, ticked by default. Cleared,
  Taser does not download it; the answer is kept as `first_run_ublock` in
  `settings.json`. A profile without that answer (Taser started without
  Setup, or installed by an older Setup) installs it as before. The same page
  links to the privacy section of the documentation, opened in your browser.
- The new tab page's tiles show each site's own small icon instead of a
  coloured letter. They are the icons the sites gave tabs you opened (Taser
  asks no site and no service for one), kept in `site-icons.json` (at most 300
  sites); a site without one keeps its letter. A private window keeps none, and
  "Delete all history", "Clear browsing data" and clearing history at exit
  clear them too, with the backup copies of the icon file and of the saved tabs
  (`session.json.bak`), which no longer keep what was cleared. A page whose icon
  keeps changing is written once a minute at most.
- A private window. Ctrl+Shift+N or "New private window" in the menu opens a
  window marked "Private" in its strip, in its caption and on its new tab page.
  Its pages are kept in memory only: they are not added to your history, the
  window is not saved for the next start, closing a private tab does not put it
  on the Ctrl+Shift+T list (the key does nothing there), and its cookies and
  site data are deleted when the last private window closes. "Clear browsing
  data" is not offered there (it clears the normal profile). Links and
  pop-ups open as private tabs in it. It has no extensions (no Web Store
  install, button or popup), and a tab does not move between a private and a
  normal window. Downloads and bookmarks you
  add are kept: the file goes to the download folder as always, and a
  private window's downloads list shows only private downloads (a normal
  window's shows none of them). Not a hiding place from your computer, your
  network or the sites: see "Private window" in
  [docs/privacy-and-security.md](docs/privacy-and-security.md).
- A downloads page of Taser's own. Ctrl+J, the menu's "Downloads" and the
  strip's downloads button open a list of the session's downloads, in every
  window: each row shows the file, the site and how far it has got, with the
  buttons it can use (open, show in folder, pause, resume, try again, cancel,
  remove from the list), and "Clear list" takes off the ones that are over.
  It works from the keyboard (↑ and ↓ between rows, Delete removes) and with a
  screen reader. Closing a tab does not end its download: the tab's page is
  kept out of sight until the download is over, so it can still be paused or
  cancelled from the list (at most four are kept; past that, a download shows
  as "Not followed" and goes on to its file). Programs, installers and scripts
  (by file extension, as Chromium's list of types it warns about) still open
  WebView2's own download window, where Windows's SmartScreen is decided, and
  their row points to it; any other file that arrives but does not finish shows
  as stuck. The list ends with Taser.
- "Move to new window" in a tab's context menu moves the tab, with its page as it
  was, into a window of its own (not for a window's only tab, nor at 20
  windows). The same menu
  has "Mute tab" and "Unmute tab".
- More than one window. Ctrl+N or "New window" in the menu opens another
  window with its own tabs; closing a window closes only it and closing the
  last one quits. "Exit" in the menu
  (Ctrl+Shift+Q) quits with every window open, so the next start brings them
  all back. The update dot, the downloads button and the settings show
  in every window, and the session brings all of them back at the next start.
  Going back to an older version keeps only one window.
- A Setup for Windows on ARM PCs: `taser-setup-arm64.exe`, next to
  `taser-setup.exe` (x64) in each release, with its line in
  `SHA256SUMS.txt` and its own provenance attestation. It carries a
  `taser.exe` built natively for ARM64. Taser's update downloads the Setup
  of the build that runs, so an x64 Taser keeps getting x64, also on an
  ARM PC. The README and `docs/install.md` say which file to download.
- Taser speaks Turkish. "Language" in the settings picks Same as Windows
  (the default: Turkish when Windows is shown in Turkish, English
  otherwise), English or Türkçe, and the choice applies at once: the strip,
  the menus, the settings, the error pages, the new tab page, the file
  dialogs and the messages change language without a restart. Product names
  and log lines stay as they are; an error page already open changes when
  you reload it.
- Setup speaks Turkish too. An update or an uninstall uses the language
  chosen in Taser; a first install, or "Same as Windows", uses the Windows
  display language: Turkish when Windows is shown in Turkish, English
  otherwise. The shortcut's tooltip and the descriptions Setup writes into
  Windows follow the same language.

### Changed

- The new tab page is laid out around its search box: a "Taser" wordmark
  above a rounded search box with a search icon, and the most visited sites
  as round icons with one-line names below it. The "Most visited" heading is
  read by screen readers but no longer shown; the bookmarks keep theirs.
- The most visited sites are counted per site, not per host: a sign-in page
  such as accounts.youtube.com no longer gets a second "YouTube" shortcut,
  and the shortcut opens the site's own address when you visited it. Sites
  that share a hosting address (github.io, blogspot and the like), IP
  addresses, localhost and each port stay apart.
- Ctrl+J opens Taser's downloads page instead of WebView2's download window,
  which now opens by itself only for a program, installer or script.
- Esc in the main menu, the extensions list or the site information panel,
  opened from the strip, puts the keyboard back on the button that opened it.
- Setup keeps its text (the wizard page, message boxes, and the shortcut and
  Default apps descriptions it writes) in a string table of its own, as the
  browser does.
- Taser is compiled, linted and unit-tested on macOS in CI, in a job that does
  not block a change yet; it does not run there yet.

### Fixed

- Searching history, bookmarks or open tabs for "istanbul" finds a page titled
  "İstanbul": İ, I, ı and i now match each other in either direction, in
  titles already saved too.
- A new tab (Ctrl+T, "+") no longer flashes white in the dark theme before
  the new tab page shows: it starts on that page's own colour.
- The strip is easier to use with a screen reader, the keyboard and a
  Windows contrast theme. The address box is a combobox that says how many
  suggestions there are and, with ↑/↓, which one is chosen ("... 2 of 5");
  a refused address is said as well as flashed red; the maximize and
  downloads buttons keep their accessible name in step with their tooltip.
  The menu, extension and suggestion rows show the keyboard's place with an
  outline, the selected tab has a bar along its top, and a muted tab's sound
  dot is a ring where a playing one is filled. In a contrast theme the
  focused address box, menu row, tab and new tab page search box, and the
  selected tab, are outlined in the theme's colours.
- The overlay pages (History, Bookmarks, Settings, Extensions, the site
  panel) work better with a screen reader and the keyboard. Each is a named
  dialog, and the overlay's page title is the name of what is open (these
  panels, the menus, the suggestions, the questions, the update page). Tab wraps inside a
  panel instead of leaving it, which closed it. The History list takes ↓, ↑
  and Enter like the bookmark list. Questions are read with their buttons,
  an armed "Delete?" button says what it deletes, filtering is announced
  (no matching entries, "Showing the newest …"), install errors are
  announced once, an extension's switch is named from the word beside it,
  and the Settings groups are all headings.
- A download folder typed with forward slashes, such as
  `C:/Users/me/Downloads`, no longer makes every download fail. The folder
  is kept and applied with backslashes, and a folder already saved with
  forward slashes is read the same way. A network path (`//server/share`)
  is still refused.
- Pausing a download in WebView2's downloads flyout no longer counts it as
  failed. A paused download counts as not running (the downloads button
  stops saying "downloading" if it was the only one), resuming it counts it
  as running again, and cancelling it while it runs still counts as failed.
- A download that WebView2 retried after a dropped connection, or that you
  resumed after it failed, no longer keeps the downloads button saying
  "downloading" for good. WebView2 starts a new operation for each retry
  and for a resume of a failure; Taser counted each as one more running
  download and only the last one ended. A download now counts once however
  many operations it takes, and a failure that is resumed stops counting as
  failed. A running download that reports nothing for 30 seconds is shown as
  not running until bytes arrive again.
- After a language change, the settings page that comes back no longer
  sometimes stays empty. The overlay said it was ready before all its
  scripts had run, so a page opened on a new overlay (as after a language
  change) could be drawn before the script that draws it existed.

## [0.4.0] - 2026-12-09

### Added

- Taser writes its log to `taser.log` in its profile folder
  (`%LOCALAPPDATA%\Taser`) as well as to stderr, one line per event with
  the time in UTC. At 512 KiB the file is renamed to `taser.old.log`, so
  the two together stay near 1 MiB. The log is never uploaded.
- The log keeps out what you browse: addresses become `<url>` and your
  user folder `%USERPROFILE%`, and no page title, typed text, bookmark or
  history entry is logged, including from a profile file that cannot be
  read.
- A panic (how Rust stops on an error in Taser, or in a library it uses,
  that the code cannot go on from) leaves its place in the code and its
  message in `taser.log` before Taser ends, and the bug report form asks
  for that file. The file copy of every line, the panic line included, is
  hidden as above, and the string a slicing error quotes becomes `<text>`;
  stderr shows the panic as Rust prints it. A panic message can be any
  other text: read the file before attaching it. A stack overflow, running
  out of memory or a fault in native code ends Taser with no line about
  it. The log names extensions by their ID (when one is installed, when an
  install or removal fails, or when Taser turns one off because it did not
  install it), so it can show which ones are installed.
- Taser asks GitHub once a day whether a newer release exists, and keeps
  the newer version and its notes in `update.json`. "Check for new versions
  once a day" under "Updates" in Settings turns it off; the same section
  shows the running version. The request goes to `api.github.com` only,
  with the User-Agent `Taser` and no cookie or profile data.
- A newer `taser-setup.exe` is downloaded from the release (from
  `github.com` and GitHub's file hosts only) and checked against the
  release's `SHA256SUMS.txt` before it is written to the profile's
  `update\` folder, then opened again (a link in its place is refused)
  and held open until it starts, so that no other program can write to
  it, rename it or delete it by its name in between. The folder is
  emptied at each start. Setup's and the checksum file's addresses, and
  the page "Release page" opens, are the ones GitHub's answer gives for
  the repository it finds by its number, taken only in the exact form
  `https://github.com/<owner>/<repo>/releases/...` for that version; any
  other form means no update is offered. So if the account or repository
  were ever renamed, whoever took the old name could not serve these files.
- When a newer release is known, the menu button carries a dot and the
  menu offers "Update to Taser x.y.z". Its page shows the release notes;
  "Update" asks GitHub again, downloads and checks Setup as above, starts
  its wizard and closes Taser, so Setup can update it in place. If the
  page was closed meanwhile, Taser does not close on its own: Setup waits
  for "Update" on the page. "Cancel", turning the check off or closing
  Taser stops the download; a failure is said on the page.
- Typing in the address bar also offers up to 3 other open tabs whose
  address or title matches, first in the list and marked "Switch to tab".
  Picking one selects that tab instead of loading its address again.

### Changed

- Bookmark import keeps each bookmark's folders, and export writes them
  again: a Chrome, Edge or Firefox export imported into Taser and exported
  again keeps its folder tree (up to 16 levels and 512 characters of
  folder names per bookmark). The bookmark list itself
  is still one list.
- Setup looks for the WebView2 Runtime before its window opens. Where it
  is missing or does not work, Setup says so and offers to open
  Microsoft's download (about 2 MB, signed by Microsoft) in the browser,
  or shows the link to copy if Windows cannot open it. Setup still
  downloads and runs nothing itself.
- `wry` 0.57.4 and `tao` 0.37.3.

### Security

- `serde_json` 1.0.157, for RUSTSEC-2026-0649 and RUSTSEC-2026-0650.
  Taser parses JSON from files and pages it does not control (imported
  bookmarks, extension manifests, GitHub's release answer).

## [0.3.1] - 2026-12-05

### Added

- Each release carries a signed provenance attestation for
  `taser-setup.exe` and `taser.exe`: `gh attestation verify taser-setup.exe
  --repo UtkukaanSCK/Taser-Browser` checks that a download was built by this
  repository's release workflow. The build job can no longer write to the
  repository; only the job that uploads the draft can.

### Fixed

- `taser.exe` and `taser-setup.exe` carry the C runtime inside them. Before,
  they needed `VCRUNTIME140.dll` from the Visual C++ Redistributable, which
  a clean Windows does not have, and Windows does not start an exe whose
  DLL is missing. `taser.exe` is 119,808 bytes larger.
- A host name too long to show reads `invalid-name.invalid`, the last
  Turkish text left in the interface (it was `gecersiz-ad.invalid`).

### Changed

- `url` 2.5.9 and `cookie` 0.18.3, for RUSTSEC-2026-0592 and
  RUSTSEC-2026-0594. Neither reached Taser: it never calls
  `Url::origin()`, and does not use private cookies or `fork`.

### Security

- The uninstaller starts `cmd.exe` and `PING.EXE` from the Windows system
  folder by their full path when it deletes itself, not by a bare name
  that Windows looks up elsewhere first.
- Setup loads the Windows DLLs it needs from System32 only. Before, a
  file named like one of them (`dwmapi.dll`, `VCRUNTIME140.dll`, ...) in
  the Downloads folder next to `taser-setup.exe` was loaded in its place.

## [0.3.0] - 2026-12-03

The first public release, installed with `taser-setup.exe`.

### Added

- **Setup.** One download, no administrator rights. Before installing it
  asks for the search engine (DuckDuckGo, Google or Bing), what opens at
  startup, the appearance, tracker blocking, shortcuts, and whether Taser is
  listed among Windows' browsers. Running a newer Setup updates in place
  and keeps bookmarks, history, sessions and extensions.
- **Uninstall** from Settings > Apps > Installed apps; browsing data is kept
  unless you ask for it to be deleted.
- **Chrome extensions** (Manifest V3) from the Chrome Web Store, each
  package's signature checked before it is unpacked; uBlock Origin Lite on
  the first start, never again once removed.
- **Site information panel**: each permission of a site, and one button to
  delete its data.
- `LICENSE.txt` and `THIRD-PARTY-NOTICES.txt` next to `taser.exe`, and
  version details in each exe's Properties.

### Changed

- The whole interface is in English.

### Known limits

- The exe is not code-signed: Windows SmartScreen may warn on the first
  run ("More info", then "Run anyway").
- Windows only; the WebView2 Runtime must be present (Windows 11 has it).
- Taser does not check for its own updates yet: watch the releases page.
