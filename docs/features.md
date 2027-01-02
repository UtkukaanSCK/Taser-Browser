# Features

How the browser behaves, section by section. Privacy and the security
indicator are in [privacy-and-security.md](privacy-and-security.md), extensions
in [extensions.md](extensions.md).

## Keyboard shortcuts

The shortcuts table is in the [README](../README.md#keyboard-shortcuts). It
lists the keys Taser comes with.

**Changing shortcuts.** Settings, "Keyboard shortcuts", lists Taser's actions
with their keys. "Change" waits for the next keys pressed in the settings
tab, which run nothing while it waits; Esc, "Cancel", moving the focus to
something else or leaving the section ends the wait. "Turn off" leaves an
action without keys, "Reset" gives it its default keys back (an action that
had been given one of them goes back to its own, and is named), and "Reset all
shortcuts" does that for every action, without asking. An action given new
keys has those alone, where some come with several.

- Keys that can be chosen are Ctrl or Ctrl+Shift with a key, Alt or Alt+Shift
  with a key, and F1 to F12. An action's own default keys can always be given
  back to it.
- Refused, with the reason said: Ctrl+Alt (AltGr); what text boxes need
  (Ctrl+A, C, X, Y and Delete, Ctrl+V and Z with or without Shift, Ctrl with
  Backspace, Insert, Home, End or an arrow, Alt with the number pad); Tab
  without Ctrl; Esc; Enter with Ctrl or Alt (the address bar and the lists
  open in a new tab with it); Alt+F4, Alt+Space and Shift+F10; a key alone or
  with Shift.
- Keys just chosen run nothing until they are pressed again, however long they
  are held.
- Known limit: "Switch tabs" goes further back through the tabs used last while
  Ctrl or Alt is held. A function key alone has nothing to hold, so each press
  is a walk of its own: pressed again, it goes back to the tab it came from.
- Keys another action has (or Find or Print) are named with that action, and
  move only if you say so.
- The main menu always keeps a key, so the settings can always be reached.
- Default keys that no action has any more go to the page, and WebView2's own
  action for them is off: with "Reload" turned off, F5 does not reload.
  Keys given to no action and never Taser's behave as before.
- Tooltips, the menu and the tab menu show the keys in use (the first, when an
  action has several), and nothing for an action without keys. The menu
  WebView2 shows on a right click in a page keeps its own labels.

In the tab strip, with a tab focused: ←/→/Home/End (↑/↓/Home/End in the tab
column) move focus over tabs and
group chips, Enter or Space selects the tab, Delete closes it, Shift+F10 or the
Menu key opens its context menu (on a chip: Enter or Space collapses or expands
the group, Shift+F10 or the Menu key opens the group's menu).
In the address bar's suggestion list: ↑/↓
choose, Enter opens, Esc takes back a completion shown in the box and then
closes the list and restores what was typed. In the menu:
↑/↓/Home/End move, Enter picks, Esc closes.

No shortcut is Ctrl+Alt: AltGr (Ctrl+Alt) on e.g. Turkish layouts always types
its character. Alt+D is Alt without Ctrl, for the same reason.

A shortcut of Taser's is taken before the page sees it, so a web app that uses
the same keys does not get them: for Ctrl+K (the command or link palette of
many sites) and Ctrl+E this means the app's own action is not reachable from
the keyboard, unless "Search from the address bar" is given other keys or
turned off.

**Searching from the keyboard.** Ctrl+K and Ctrl+E put "? " in the address bar.
Text after a "?" at the start of the address bar, typed or left there by these
keys, is searched for with the chosen engine even if it looks like an address;
"?" alone does nothing, and a keyword (`? @g rust`) still picks its engine. The suggestions are matched on the words after it.

**Reload without the cache.** Ctrl+F5 and Ctrl+Shift+R ask the network again
for the page and what it loads.

Ctrl+Shift+Delete opens the settings at "Privacy", which holds "Clear browsing
data" (a private window's settings have no such button).

**Pinned tabs.** A tab's context menu (right-click, or Shift+F10 / the Menu
key on a focused tab) has "Pin tab" (or "Unpin tab"), "Mute tab" (or "Unmute tab"; not for a restored tab nobody has shown yet,
which has no page to mute), "Reload", "Duplicate tab",
"Add to reading list" (see "Reading list"), the split view items
(see "Split view"), the tab group items, the workspace items (see "Workspaces"),
"Move to new window" (not for a window's only tab, nor at 20 windows), one
"Move to window: …" per other window, "Close
tab", "Close other tabs" and "Close tabs to the right"; the main menu's "Pin tab" does the same
for the active tab. There is no shortcut for it. Pinned tabs sit first in the
strip, narrow, showing the page icon only; the title is the tooltip and the
accessible name, which ends in "(pinned)". A pinned tab has no close button
and Ctrl+W, middle-click, Delete and the close command leave it open: unpin it
first. Moving a tab (Ctrl+Shift+PgUp/PgDn or dragging) keeps it on its side of
the pinned tabs, and new tabs open after the pinned ones. A dragged tab stays
under the pointer, no further than the places it can be dropped at, and the
tabs it passes slide to their new places, as does any tab that is moved
another way. With "reduce motion" set in Windows nothing slides; the dragged
tab still follows the pointer.

**Pressing beside a button.** The buttons of the tab bar, the toolbar and the
address box also take a press a few pixels beside them: up to the bar's edge
above and below, and up to half the gap to the next button at the sides. The
window's own buttons are as they were.

**Panels.** The menu and the other panels that open over the page have round
corners. What is behind a corner shows there and gets the mouse. Windows cuts
the corners without smoothing, and an extension's own popup stays square.

**Reload, duplicate and closing several.** "Reload" loads that tab's page
again, shown or not; it is offered for a web page that is there, so not for the
settings tab, a blank new tab or a restored tab nobody has shown yet (which
loads when it is shown). "Duplicate tab" (web tabs only: a window has one
settings tab; nor for an address over 8 KB, which Taser keeps only cut and never
loads again) opens the same address right after the tab and shows it, with its
container, pin, group, zoom and mute; the page is loaded anew, so its history,
scroll position and typed text stay with the original. A duplicate in a private
window is private. "Close other tabs" and "Close tabs to the right" (in the tab
column, the tabs below) leave pinned tabs open and take the tabs hidden in a
collapsed group with the rest; each is offered only when it would close
something. One run closes at most 500 tabs, and any beyond that stay open.

**Tab groups.** A tab's context menu has "Add to new group", one "Add to group:
…" item for each other group of the window, and "Remove from group"; a pinned
tab is never in a group. A group has a name (at most 64 characters, may be
empty), one of eight colours and is expanded or collapsed, and its tabs are
always next to each other. Bidirectional control characters are dropped from a
name, and one that would show nothing counts as empty. The strip draws a chip
before the tabs with the name (without one, "Unnamed group (Blue)", its colour
in words) and marks the tabs with the colour. The chip's tooltip gives the
number of tabs and whether the group is collapsed; its accessible name gives
the number, and its expanded state the rest.

- A click, Enter or Space on the chip collapses or expands the group.
  Collapsing the group that holds the active tab goes to the nearest shown tab
  outside it (the next one, else the previous one), or opens a new tab when
  there is none. Whatever makes a hidden tab active (tab search, Ctrl+1 to
  Ctrl+9, an extension, a page's window) expands its group.
- While a collapsed group hides a tab that plays sound, its chip shows a
  speaker, crossed out when every such tab is muted, and its tooltip and
  accessible name say so. A muted tab that plays nothing gives no mark.
- Ctrl+Tab, Ctrl+Shift+Tab and Ctrl+PageUp/PageDown skip collapsed tabs;
  Ctrl+1 to Ctrl+9 count every tab.
- Right click, Shift+F10 or the Menu key on the chip opens the group's menu: the
  name (saved as it is typed), the colour, "New tab in group", "Ungroup" and
  "Close group". "New tab in group" opens outside any container, like Ctrl+T
  (see "Containers"; a group may hold tabs of several). Closing a group of two tabs or more asks first (see "Ask before
  closing several tabs"). When the group holds every tab of the window, the
  window stays, with a new tab.
- A tab that a grouped tab's page opens joins the group, at its end;
  Ctrl+T and the strip's + do not. A tab dragged to just after an open group's chip, or between two of
  its tabs, is in the group; dragged away, it leaves. A group's last tab leaves
  it when dragged past the group's end, also at the end of the strip or column.
  Ctrl+Shift+PageUp/PageDown move one step, and at a group's edge the step is
  joining or leaving it. Pinning a tab, or moving it to another window, takes it
  out of its group.
- Closing a group's last tab removes the group. Ctrl+Shift+T puts a closed tab
  back into its group when that is still there. It reaches the last 25 closed
  tabs only: of a larger group closed at once, the first ones are not among
  them.

**The tab column.** "Show tabs in a column on the left", under "Tabs" in the
settings, off by default, moves the tabs of every window from the strip into a
column beside the page. The toolbar stays at the top; the top row then holds
the button that folds the column, the active tab's title and the window
buttons, and drags the window wherever it is empty.

- Each tab is a row (32 px) with its icon, name and close button; pinned tabs
  come first, with a line below them, and keep their names. A group's chip is a
  row of its own and its tabs have the colour down their left edge. A list too
  long for the window scrolls.
- What the strip does, the column does along the other axis: ↑/↓ move the
  keyboard, dragging a tab moves it up and down (never across the pinned
  tabs' end, and into and out of groups), and a tab's or a group's menu opens
  where it was asked for, moved up as far as it must be to fit the window.
  So does the new tab button's list of containers, beside the button.
- A container tab's row carries the container's name on its colour; folded, its
  first letter at the icon's corner, with the whole name in the tooltip and
  accessible name.
- The column is 220 px wide at first. Drag its inner edge, or focus the edge
  (Tab) and use ← and →, to set it from 160 to 400 px. In a narrow window it
  gives way to the page, down to 160 px.
- The button at the top left folds the column to the tabs' icons (48 px); the
  names, the close and sound buttons and the edge go, Delete and middle-click
  still close, and a tab's name is its tooltip and accessible name.
- Full screen hides the column with the rest.

The width and whether it is folded are kept in `settings.json` and are the same
in every window.

**Where a click on a tab lands.** A tab is as tall as the tab bar (36 px, 30
in the compact density); its visible pill is inset 4 px from the top (3), but the strip above the pill belongs
to the tab, so a click at the very top edge of a maximized window selects the
tab or, above its close button, closes it. In a window that is not maximized
the top 3 px stay the resize handle. A tab's close button is 24 px with a 14 px
glyph, and its hit area runs the whole height of the tab bar (2 px to its
left, and to the visible pill's edge on its right, which is 2 px inside the
tab's own, so a neighbouring tab's first pixel column is never the button's).
The empty space right of the "+" drags the window.

**Ctrl+Tab in order of use** ("Ctrl+Tab goes to the tab used last", under
"Tabs" in the settings; off by default). Ctrl+Tab goes to the tab of the window
used before this one, and each further press with Ctrl still held goes one
further back, then round to where it started; Ctrl+Shift+Tab goes the other
way. Releasing Ctrl makes the tab reached the one used last. A tab passed over
on the way does not count as used. Ctrl+PageUp and Ctrl+PageDown follow the
tab strip, as Ctrl+Tab does with the setting off.

- The order is each window's own and is not saved: after a restart it is the
  active tab, then the others as they stand in the strip.
- A restored tab that was never shown loads when the walk reaches it.
- Taser looks every 30 ms, while a walk is under way, for whether Ctrl is still
  down. Releasing it and pressing it again within that time counts as holding
  it, and so does doing both while a restored tab the walk reached is still
  being made: the next press then goes one tab further.

## Back and Forward lists

A right click on the Back or Forward button, or Shift+F10 or the Menu key with
the focus on it, lists the pages of this tab on that side: the nearest first,
at most 15, each by its title (its address when it has none). A click or Enter
goes straight to that page; Esc, or a click elsewhere, closes the list. In the
reader view, Back's first row is the page under it.

The list is WebView2's own history of the tab, read when you ask for it.
Nothing of it is saved, so a private window has it too, and it is empty after
a restart (see "Session, window and single instance").

Known limits, left as they are:

- Chromium's Back button skips pages that sent you on without a click. The list
  shows them, so a row may be one that Back passes over.
- Rows are text only, without the sites' icons, and the list does not scroll
  further back than its 15 rows.
- When a tab's history holds megabytes of addresses (a page can do that on
  purpose), it is not read and no list opens. The buttons themselves still work.

## Text boxes

A right click, the Menu key or Shift+F10 in one of Taser's own text boxes
(the address bar, the history and bookmark searches, a bookmark's or a tab
group's name, the text boxes of the settings) opens a menu with Cut, Copy,
Paste and Select all. The address bar's menu also has "Paste and go", which
pastes over what the box holds and opens it as if typed and followed by
Enter: a search, an address, or nothing for a scheme Taser blocks. With no
text on the clipboard it leaves the address as it is and opens nothing, as does
any paste over the whole address that brings no text.

It is WebView2's context menu with its entries replaced by Taser's, so it
follows Taser's light or dark appearance and its language, and has no Edge
entries. Cut, Copy and Paste are the engine's own editing; Taser reads the
clipboard only when you choose an entry that pastes. Right-clicking elsewhere
in the strip, a panel or the settings does nothing new (a debug build shows
WebView2's menu there). Web pages have another menu, below.

## The menu of a web page

A right click, the Menu key or Shift+F10 in a web page opens WebView2's own
menu with these entries of Taser's in it, in Taser's language:

| On | Entry | Opens |
| --- | --- | --- |
| a link | "Open link in new tab" | a tab behind the page |
| | "Open link in split view" | a tab to the right of the page, which stays the active one; a pair the page was in comes apart. Not for a pinned tab |
| | "Open link in new window" | a new window, private when the page's is. Not in a container |
| | "Open link in new private window" | a new private window. Not in a private window, where the entry above does it |
| | "Add link to reading list" | nothing: the link goes on the list, under its text (see "Reading list") |
| an image | "Open image in new tab" | the image, in a tab behind the page |
| selected text | "Search DuckDuckGo for “…”" (or the engine chosen in the settings) | the search, in a new tab in front |

- The new tabs are in the page's workspace, container and tab group, as those a
  page opens are.
- Links and images are offered only at a web address of at most 8 KB: not
  `javascript:`, `data:` or `file:`. WebView2's "Open link in new window" is
  taken out where Taser's entries stand in for it.
- The search stands right after "Copy". The selection is searched for as one
  line, exactly as it is: no keyword and no address is read in it. It is not
  offered in a text box or for more than 2 KB of text; the entry shows the
  first 32 characters. Nothing is sent before the entry is chosen.
- With 20 windows open, no new one is made.

Known limits, left as they are: the site is not told which page the link was
on (no `Referer`), and the new page has no `window.opener`; WebView2's own
entries keep their own language, whatever Taser is set to; there is no "Open link in
container"; the reader view and an extension's popup have WebView2's menu only.

## Containers

A tab in a container has its own cookies, site data, cache, sign-ins and site
permissions, apart from other containers and from tabs outside containers, so
two accounts of one site can be open side by side. Each container is a
WebView2 profile of its own (design and limits:
[v0.6-design.md](v0.6-design.md#containers)).

Taser starts with four: Personal, Work, Banking and Shopping. "Containers" in
the settings (`taser://settings/containers`) renames them, gives each one of
eight colours, adds more (12 in all at most, names of at most 32 characters)
and deletes one, after asking. A name left empty gives a starting container its
own name back.

"New tab in container", in the main menu and in the new tab button's context
menu (right click, Shift+F10 or the Menu key), opens a new tab in the one you
pick (the button's list opens under it, or beside it in the tab column);
"Manage containers" there opens the settings. A tab keeps its container
as long as it lives. The container is named, on its colour, on the tab (by its
first letter where the tab is narrow) and in the address bar, and a screen
reader reads the name with the tab.

- A pop-up, or a link that opens a new window, stays in the container, and so
  does a tab moved to another window, reopened with Ctrl+Shift+T or from
  "Recently closed", or restored with the session. So do Alt+Enter in the
  address bar and a "Switch to tab" row opened in a new tab ("Into a new tab"
  below). Ctrl+T, "New tab in group", a bookmark, a history row or an ordinary
  suggestion clicked into a new tab and an address from another program open
  outside any container.
- A tab group may hold tabs of several containers. A tab moved to another
  window keeps its container and leaves its group.
- **Ad blockers and other extensions do not run in containers** (see
  [extensions.md](extensions.md)). Tracking prevention, HTTPS-only, tracking
  parameter removal and Global Privacy Control work there.
- A container is not a private window: history, bookmarks, the download list
  and the address bar's suggestions are shared. Private windows have no
  containers.
- "Clear browsing data", now and at quit, covers every container, and a
  deleted one whose data is still there.
- "Site permissions" in the settings lists the sites of tabs outside
  containers. The site panel of a container tab acts on that container.
- Deleting a container closes its tabs, stops its downloads and deletes its
  cookies and site data. The settings say that the data is being deleted, then
  that the container is deleted; when the data could not be deleted, they say
  so and Taser tries again at its next start. With 8 deleted containers still
  waiting for that, a container that was used cannot be deleted.
- A saved tab whose container is gone is not restored: opening its address
  outside the container could sign you in there with another account.
- The page's right-click menu has no "Open link in container" ("Open link in
  new tab" stays in the page's), and sites are not put into containers on their
  own.

## Split view

Two tabs of one window side by side. The two are a pair: neighbours in the
strip (or the tab column), neither pinned, both in the same group or in none,
and a tab is in one pair at most. A window may have several pairs; the one the
active tab is in is on screen.

**Ways in.** "Open link in split view" in a page's menu opens the link beside
it (see "The menu of a web page").
"Open in split view" in a tab's context menu puts that tab to the
right of the active tab, which stays active; the chosen tab moves next to it
and into its group, and leaves a pair it was in. It is not offered for the
active tab itself, for a pinned tab, beside a pinned tab, or for the other
half of the active tab's own pair. A tab of a pair also has "Separate tabs"
and "Swap sides". The shortcut actions "Split view: open or separate" and
"Go to the other side of split view" have no keys until you choose them (see
"Keyboard shortcuts"): the first separates the active tab's pair, or opens a
new tab to the right of the active one, with the keyboard in the address bar
(it does nothing on a pinned tab).

**On screen.** The pages lie side by side under the toolbar, each in an
outline, with an 8 px divider between them. One of the two is the active tab:
its outline is thicker as well as in the theme color, and the address bar, the
toolbar, find, zoom and every shortcut act on it. In the strip the two tabs
carry a line, and their accessible names end in "(split view, left)" or
"(split view, right)".

**Which side is active.** A press in a pane (a mouse button, a finger or a
pen), in its page, reader view or settings page, makes its tab the active
one. So do the "Go to the other side of split view" shortcut and choosing the
tab in the strip, which are the ways in from the keyboard. The keyboard going
into the other pane by itself does not switch, and neither does a screen
reader's focus: a page that got the keyboard with nobody touching anything
would become the tab in the address bar, under what is being typed. In the
WebView2 the self-test runs on, a page has not been seen to do that: `focus()`
from the page that opened it, its own `focus()`, a field with `autofocus` and a
navigation all left the keyboard where it was. Taser does not rely on it.

Taser hands such a keyboard back, after the other pane has had it for a
moment: to an open menu or question if that had it last, which stays open,
else to the address bar (with what was half typed in it) or the rest of the
strip if that had it last, else to the active page. Keys typed in that moment
reach the other page. The third time a pane takes it, the pair is separated,
however far apart the three are. A take while Taser is behind another
program is not counted. The count starts again only when you go to that
pane: a press in it, the other-side shortcut, or its tab in the strip (a
"Switch to tab" row of the address bar or the tab search, Ctrl+Tab and Ctrl
with a number do not). A screen reader that moves the keyboard focus into the
other pane counts the same way.

Shortcuts pressed in a pane that is not the active one are ignored, except "Go
to the other side of split view". A new tab that the pane beside opens stays
behind, unless a press made that pane active first (see "Windows a page
opens").

**The divider** starts in the middle. Drag it, or double-click it to go back to
half and half. With the keyboard (Tab reaches it): ← and → move it by 2 % of
the two pages' width, with Shift by 10 %, Home and End as far as it goes. A
page gets 15 % to 85 % of the width and, while the window has room for two
such pages, at least 300 px.

**Closing, moving, pinning.** Closing one half leaves the other as an ordinary
tab, the active one if the closed tab was. Dragging a half, or moving it with
Ctrl+Shift+PageUp/PageDown, moves the pair; nothing opens or is dropped
between the two. Adding a half to a group or taking it out does so for both.
Pinning a half, or moving it to another window, separates them.

- A window with less than 608 px beside the tab column shows the active tab
  alone; the other comes back when there is room again.
- Full screen, the window's or a page's, is the active tab's alone.
- While the "Customize" panel is up, the active tab's page has the window to
  itself, as the panel would lie over one of the two. The other comes back when
  the panel closes.
- A wallpaper behind the tabs and toolbar also shows around the panes. A new
  tab page in a pane draws it for itself, not as a continuation of the strip's.
- Without the tab column, a message line moves both pages down while it is up.
- The page beside the active one is on screen, so it does not sleep, and it is
  loaded when a saved pair is first shown.
- A page's own questions (a permission, `alert`) are WebView2's and show in the
  pane of the page that asks. Taser's own, about opening another program or
  adding from the Web Store, are taken from the active tab only, as before.
- A private window has split view too; like its tabs, its pairs are not saved.

Known limits, left as they are: two panes, side by side only; a tab cannot be
dragged onto a page to split it. About the keyboard:

- It is handed back after the other pane has it, so what is typed in the
  instant between the two reaches that page, which can take it for your own
  input (to play sound, say, to open a tab behind or a file dialog, or to
  write to the clipboard).
- While the address bar has it, the typed text and the caret come back, but
  the suggestions close until the next key; an extension's popup closes.
- A link opened in the other pane without a press (a screen reader's "click",
  say) opens its new tab behind.
- A tap or a pen press has not been tried on a touch screen.
- A page's own question (`alert`, a sign-in, a permission) in the other pane
  is WebView2's: whether it can take an Enter meant for the active page has
  not been checked.

## Workspaces

Named sets of a window's tabs, one of them in the strip (or the tab column) at
a time. A window has none until you make the first, and then looks and works
as it always did; the first one you make puts the tabs that are there into
"Workspace 1" and shows "Workspace 2" with a new tab.

**The button and the panel.** While the window has workspaces, a button at the
left of the tab bar carries the shown one's name. It opens a panel, as
"Workspaces" in the main menu does (which is the way in to the first one). The
panel lists the workspaces, each with how many tabs it has and whether one of
them plays sound, marks the shown one, and holds its name, "New workspace" and
"Delete this workspace". The name is kept as you type it, at most 64
characters; an empty one shows as "Unnamed workspace". A new workspace is
shown at once, with the keyboard in its name. ↑, ↓ and Tab go through the
panel, Enter in the name field and Esc close it. At most 20 in a window.

**Switching.** Choosing one in the panel puts its tabs in the strip, with the
tab you last had there, its pinned tabs, groups and split view pairs. The tabs
of the others stay open: their pages go on as any tab that is not shown does,
with sound and downloads, and sleep as those do. The shortcut actions "Next
workspace" and "Previous workspace" go around them in order; they have no keys
until you choose them (see "Keyboard shortcuts"). Ctrl+Tab, Ctrl+1 to Ctrl+9
and "Close other tabs" stay within the shown one. Choosing an open tab of
another workspace in the address bar's suggestions ("Switch to tab") shows its
workspace.

**Moving a tab.** A tab's context menu has "Move to new workspace" (not for a
window's only tab, nor at 20 workspaces) and one "Move to workspace: …" per
other workspace. You stay where you are; the tab is the one shown when you go
there. It stays pinned if it was, and leaves its group and its split view
pair.

**Closing.** Closing a workspace's last tab leaves a new tab in it, so a window
with workspaces does not close with its last tab. "Delete this workspace"
closes its tabs, pinned ones too, after the question of "Ask before closing
several tabs" when there are at least two; Ctrl+Shift+T brings them back
together, into the workspace that is shown then. When one is left, the window
is one without workspaces again, and that one's name is gone.

A tab that a page opens goes to the workspace of that page, and stays behind when
that one is not shown.

They come back with the last session, and with a closed window that is
reopened. In the next start only the shown tab loads, as before. A private
window can have workspaces too; like its tabs, they are not saved.

Known limits, left as they are: workspaces belong to one window and cannot be
moved to another (a tab can); their order is the order they were made in; a tab
cannot be dragged to one; and they do not keep sign-ins apart, which is what
containers are for.

## Sleeping tabs

A tab left unused is put to sleep: WebView2 suspends its page, which keeps
what it holds (scroll position, typed text, script state) but runs no script or
timer, so it cannot update or notify until it is used again. Selecting the tab
wakes it, and so does anything that loads another page in it.

"Put unused tabs to sleep", under "Tabs" in the settings: never, or after 5
minutes, 30 minutes (the default) or 2 hours of not being used.

A tab stays awake while it is the active tab of its window or beside it in
split view, is not a web page
(`http` or `https`: the new tab page, the settings, extensions' pages), is
loading, plays sound (muted or not), has a download under way or waiting to be
asked where to save it, has asked for
a permission (location, notifications, camera and so on; until the tab loads a
new page), or is on a site allowed to show notifications. That last is read
from the profile each time a tab comes due, so a permission given in an earlier
run or taken back since counts; allowing it in the site information panel wakes
the site's sleeping tabs. WebView2 also refuses to suspend a page it must keep running, such
as one using the camera or the microphone or capturing the screen, or holding
a Web Lock or an IndexedDB transaction
([Edge's sleeping tabs FAQ](https://techcommunity.microsoft.com/t5/articles/sleeping-tabs-faq/m-p/1705434)
lists them); such a tab is asked again after the same time.

Windows still keeps all of a sleeping page's memory, most of it outside the
RAM. Once a tab has slept for an hour its page is closed, if nothing in it is
lost by that, and its memory is free. The tab stays in the strip with its
title and icon; selecting it loads its address again and scrolls to where the
page was. A page is closed only if the user has not clicked or typed in it
since it loaded, it was not opened by another page that it is still linked to,
it has nothing to go back or forward to, and the tab is not pinned, muted, in
the reader view, in a container or in a private window. The last page of the
normal profile also stays. Any other page sleeps on. With the sleeping set to
"Never" no page is closed.

- To be asked whether it was used, the page is woken for a moment.
- A closed page is loaded anew, so it can show something newer than it did, and
  what its own scripts had changed since it loaded is gone. Opening it needs a
  connection.
- The tab strip does not mark a sleeping tab.
- An upload a page runs from its own script, or a file it gathers that way
  before saving it, is not seen: after the time asleep in the background it
  stops with the page. Keep the tab in front, or set the sleeping to "Never".
- A permission a page asks for in one tab does not wake other tabs of the site
  that already sleep.
- A script dialog (`alert`, `confirm`, `prompt`) is not observed.
- No tab falls asleep while a picture-in-picture window is open, whether Taser's
  shortcut or the player's own button opened it: the video's page has to keep
  running, and which tab that is cannot be told from outside the page. The tabs
  are asked again after the same time.
- Content scripts of extensions in a sleeping page stop with the page.
- A tab in the reader view sleeps like any other: what sleeps is the page under
  the reader, the article stays on screen, and coming back to the tab wakes the
  page.
- Private windows do the same.

## Fullscreen

F11 and a page's own fullscreen (a video, `requestFullscreen`) hide the strip.
Every entry shows a notice over the top centre for 3.5 s: the site's host (from
the tab's URL, not from the page) and the way out (Esc; for window fullscreen
also the key "Full screen" has, if it has one). In split view the active tab
has the window to itself. Known trade-offs:

- For those 3.5 s the notice band (600x40 at the top centre) takes clicks
  there instead of the page.
- Esc in fullscreen belongs to the app: it leaves fullscreen (either kind) and
  does not reach the page, so a page cannot use Esc for itself while
  fullscreen.
- Leaving a page's fullscreen asks the page to call `document.exitFullscreen()`
  in its own world, which its script can ignore. The request does not count as
  a click, so the page cannot open a pop-up with it. The window is restored
  regardless; a page that stays in element fullscreen then only fills its own
  area below the strip.
- Keyboard Lock (`navigator.keyboard.lock()`) has no browser switch of its
  own. A script removes it from every content frame before the page's scripts
  run (best effort, like any script in the page's world), and
  `--disable-features=SystemKeyboardLock` keeps system keys (Alt+Tab, the
  Windows key) out of its reach.

## Session, window and single instance

The open tabs (order, active tab, titles, zoom, pinned, tab groups, split view
pairs and where their divider is, workspaces) and the window's size,
position and maximized state come back on the next start. F11 fullscreen does
not: the window reopens as it was before F11. Tab history (Back/Forward) is
not kept either. Only the active tab loads at start (in split view, with
the tab beside it); the others show their
saved titles and load when first selected. Closing the last tab of the last window quits and
keeps that tab for the next start. While "Clear browsing data on exit" clears history, the tabs are not kept at all (see "Clearing at
quit").

**More than one window.** Ctrl+N (or "New window" in the menu) opens another
window, with one tab on the home page or the new tab page, a little below and
to the right of the one you are in. Each window has its own tabs, address
bar, find bar, fullscreen and menu; what is Taser's as a whole is shown in
every window: the update dot, the downloads button, the extensions' buttons,
and a change in the settings (appearance, language) reaches all of them. A
tab belongs to the window it was opened in. Closing a window (its x, Alt+F4)
closes only that window; a normal one can be brought back from another normal
window with Ctrl+Shift+T or "Recently closed" (see "A closed window" below).
Closing the last tab of a window closes the window, and closing the last window
quits, as before. More than 20 windows are not opened. Starting Taser again
with no address opens a window the same way (below).

**Ask before closing several tabs** (a setting under "Tabs", on by
default). Closing a window or quitting asks first when at least two tabs would
not come back by themselves: every tab of a window closed while others stay,
every private tab, and, when the next start will not open the last session,
every other tab too. So quitting with the defaults (the last session opens
again) and no private window asks nothing. It covers the window's close button,
Alt+F4, the taskbar's "Close window" (a window that is minimized or behind
others is brought forward to show the question), the menu's "Exit",
Ctrl+Shift+Q and "Update". "Close group" in a tab group's menu asks the same
way for a group of two tabs or more. The question is in the window concerned: "Cancel" has the focus, Esc cancels, and "Don't ask
again" turns the setting off when the window is then closed (not when you
cancel). Windows signing out or shutting down is never held up, and if the
question cannot be shown the window closes; when its page has drawn nothing for
3 seconds, closing again closes without it. What Taser closes by itself (a
window's last tab) is not asked about. "Close other tabs" and "Close tabs to
the right" ask too, for two tabs or more, and close the tabs the question
counted: one opened while it is up stays.

**Move to new window.** The tab's context menu moves that tab into a window of
its own, next to the one it came from. The page is not loaded again (the same
webview moves, so what the page holds stays), and the tab keeps its pin,
zoom and container and leaves its tab group. Its keys, fullscreen and events are its new window's from then on;
downloads show in every window of the same kind (normal or private, see "Private window"). A window's only tab is not offered the move (it would leave
the window empty), and nor is it at 20 windows. If Windows cannot move the
page (not seen so far), the tab is opened again at its address in the new
window instead (the old one closes only once that worked), with its pin, zoom
and mute; that starts the page over and loses what it held.

**Move to window.** The same menu has one "Move to window: …" row for each
other window of the same kind, named by the tab that window shows (its title,
else its address). The tab moves as above: the page is not loaded again, it
goes to the end of that window's tabs (after the pinned ones, when it is pinned
itself), is shown, and that window comes to the front. Here a window's only tab
may move too, and the window it leaves empty is closed. The settings tab is not
offered a window that has one already. Nothing is added to
"Recently closed" for it. As with Ctrl+W on a window's last tab, a download
that window still ran for a tab closed earlier is dropped with it. A tab of a
normal window is never offered a private one, nor the other way round.

**Windows a page opens.** A page's `window.open` or a link with
`target="_blank"` opens a tab at the end of the strip, or at the end of the page's
tab group (Ctrl+click and middle click open it behind), when the user asked for
it with a click or a key press and the address is `http` or `https` of at most
8 KiB. It comes to the front only if the page's own tab is the active one: from
any other tab, in split view or not, it opens behind. The tab is the window the
page asked for, not an unrelated tab: `window.open` returns it, and the new
page has `window.opener`, so `postMessage`, `closed` and `close()`
work between the two, which a pop-up that reports back to its page needs, a
sign-in one for example. A window opened with `noopener` (a
`target="_blank"` link has it by default) has no `window.opener`, as in other
browsers. A page that closes itself with `window.close()` while it is in front,
as a pop-up does when the sign-in is done, closes its tab and gives the screen
back to the tab that opened it; the opener's `close()` on it closes the tab
too. A page that asks for a window with no click or key press (on load, say)
gets `null` from `window.open` and no tab, and so does one that asks for another
kind of address (`file:`, `javascript:`, `data:`) or one over 8 KiB. Until the
window's page arrives, its address bar stays empty (the page that opened it can
still write into the blank page shown there); a tab opened behind is labelled
with the address it is loading until the page has a title. From a
private tab the window is a private tab in the same window. When the address
is one Taser would change before loading it (HTTPS-only upgrades it, or it has
a tracking parameter), the window is not handed to the page: the request the
page's window would send is not allowed to reach the site as the page wrote it,
so the page gets `null` and the cleaned address opens as a tab with no link to
the page. Known limits: the
window features of a pop-up (size, position, no toolbar) are not used; it opens
as a tab, not as a small window.

A page may also open an empty window (`window.open('')` or `about:blank`) on a
click or key press and send it to an address afterwards, as some sign-in and
payment libraries do to avoid a pop-up blocker. Until then it is a blank tab with
an empty address bar, not a new tab page, and the page that opened it can write
into it. The address it is sent to is checked as a link clicked in any tab is:
HTTPS-only and tracking parameters apply when it loads, and `file:` is refused.
It stays linked to its page also when one of those changes the address.
An empty window that cannot be linked to its page opens no tab.

**Private window.** Ctrl+Shift+N (or "New private window" in the menu) opens a
window whose pages are kept in memory only. It is marked three ways, none of
them by colour alone: a "Private" label with an icon at the start of its strip,
the caption "Taser (private)" in the taskbar and Alt+Tab, and a new tab page
that says what is kept ("Pages you visit here are not added to your history.
Cookies and site data are deleted when you close this window. Downloads and
bookmarks you add are kept."). What differs from a normal window:

- Its tabs are in a WebView2 profile of their own, `XbPrivate`, in InPrivate
  mode: cookies, site data and cache are in memory, shared by every private
  window, and deleted when the last private window closes (opening one again
  starts empty). If WebView2 cannot make that profile, the tab is not made.
- Nothing of it reaches Taser's own files: pages are not added to the history
  (the address bar still suggests from the normal history and the bookmarks;
  in a private window, History shows the normal windows' history; private pages
  are never in it),
  a private tab or window closed is not on the Ctrl+Shift+T list (the key does
  nothing in a private window: that list is the normal windows'), and the window
  is not in `session.json` or `window.json`. With only private windows left (the last
  normal one was closed), the next start brings back what was saved before.
- A link, Ctrl+click or pop-up from a private tab opens as a private tab in the
  same window. An address another program hands to Taser opens in the normal
  window used last, never in a private one.
- No extensions run there: no extensions button, popup or page, no
  "Extensions" row in the menu, no Web Store install. Pages rely on WebView2's
  tracking prevention, set from the same setting.
- A tab does not move between a private and a normal window, either way, and a
  private tab's menu has no "Move to new window". It does have "Move to window:
  …" for the other private windows.
- Autofill and password saving are off, whatever the settings say. Tracking
  prevention, appearance, the
  download folder, HTTPS-only, tracking parameters and Global Privacy Control are
  the settings', as everywhere.
- Bookmarks you add are kept (`bookmarks.json`), and a bookmark's star works as
  usual. Clearing at quit and "Clear browsing data" act on the normal profile
  only (a private window's history and settings pages do not offer the button).
- Downloads are saved to the download folder like any other. Their list is the
  private windows' own: a private window's downloads page and strip button show
  private downloads only, a normal window's show none of them, and the list is
  emptied when the last private window closes (the files stay). "Try again" in
  a private window fetches in a private tab. WebView2's own download window
  (opened for a program or installer) is the one place that may still list a
  private download: see "Private window" in
  [privacy-and-security.md](privacy-and-security.md#private-window).

Up to 20 windows, private ones included, are opened.

The session keeps every window: `session.json` holds the tabs of the window
you used last (as before), and the others in `others`, each with its tabs and
its own rect (at most 500 tabs and 20 windows in all). At the next start with
"Last session" every window comes back where it was. `window.json` is still
written, with the rect of the window you used last, for older versions. Going
back to a version that has no windows keeps only one window: it opens the
window you used last, and its next save forgets the others.

Known limit: a window you close is not part of the next start. Closing windows
one by one leaves only the last one in `session.json`, so the next start opens
that window alone. "Exit" in the menu (Ctrl+Shift+Q) keeps them all: it saves
every open window and quits the way closing the last window does (clearing at
quit and so on). While Taser runs, a closed window can still be brought back
(see "A closed window" below).

Saved when the app closes and about 1.5 s after any change (in the
background), so after a crash the last saved state comes back. A window whose
saved place is on a screen that is no longer there opens on a visible one.

The files are listed under "Data files" below. Each file carries `"v": 1` and is written as a temporary file, flushed, then
renamed over the old one. The first save of a run first copies the previous
good file to `<name>.bak` (best effort; a failed save is retried by the next
one). A file that cannot be read is moved to
`<name>.corrupt` and the `.bak` is used instead, else the defaults. A file
from a newer version is read but never overwritten. What is read back is
treated as untrusted: only `http`/`https` URLs up to 8 KiB, titles cut to 512
characters, zoom 25–500 %, and at most 500 tabs (the rest are dropped).

Only one Taser runs per profile. Starting it again hands over to the running
one, and the second process then exits. With an address (web URLs and search
text only), the running Taser opens it in a new tab of the normal window used
last, which comes to the front. With none (or an argument that is no such
address), it opens a new normal window, as Ctrl+N does, and that one comes to
the front. It opens none within 3 seconds of the last one a start asked for or
of its own start (a double click is one window), while the window used last is
still loading, or with 20 windows open: that window comes forward instead.
The running Taser can be another copy of the program (a portable
one, while links from other programs start the installed one). It hands over
only to a window whose process is the same `taser.exe`, or the process and
program that `running.json` in the profile names, run by the same user at no
lower integrity level. A copy from before that file existed is not known this
way: a start of another copy then ends in the "already running" message, or,
beside an elevated one, starts anyway as below. The
instance lock is open to the current user only, and not at all to that user's
lower-integrity processes. If the lock exists but was not made by Taser
(another owner, or an integrity label below Medium) or cannot be opened at
all (access denied, or its name taken by something that is not a lock), and no
Taser window turns up within the wait below, Taser starts anyway, without the
lock, rather than not at all. A normal (Medium) lock is always taken as genuine, so an elevated
start never runs beside a normal one; and a lock that cannot be opened while
a Taser window exists (an elevated one, met by a normal start) ends in
the "already running" message, never in a second copy. A window whose process
Taser cannot inspect counts only when Windows refuses to deliver messages
to it, which proves it runs at a higher integrity level.

A start that cannot hand over keeps trying for 6 seconds, then shows that
message. A Taser that is quitting refuses hand-overs, and marks its hidden
window so that this can be seen while it is too busy to answer; once a start
has seen either, it keeps trying for up to 30 seconds. It starts as the running
Taser as soon as the lock is gone, with its address, and until then shows
nothing. A start that has seen a Taser window becomes the running Taser only by
taking the lock itself: when the wait ends it shows the message, never a second
copy.

Known limit, left as it is: a Taser running without the lock is found only
through its window. Once whatever held the name lets go, the next start takes
the lock and runs beside it. While the name is still held, a start made as such
a Taser quits can end in the message; the one after it starts. Two starts
made at nearly the same moment while the name is held can also both find no
window and both run without the lock.

Taser is not meant to run elevated (as administrator): the `.tmp`/`.bak`
writes above rely on `%LOCALAPPDATA%` being writable by the current user only.

## History, suggestions and clearing data

Every page that finishes loading is recorded in `history.jsonl` (same folder
as above): one `{"u": address, "t": title, "ts": unix seconds}` line per
visit, appended in the background at most every 2 s and when the app closes.
Only `http`/`https` addresses up to 8 KiB are kept, titles cut to 512
characters; the browser's own pages never are. The file is read as untrusted:
bad or torn lines are skipped (and dropped at the next rewrite), and at most
its last 16 MiB are read. Past 50,000 visits it is compacted to the newest
40,000, written to a temporary file and renamed over the old one. A file that
cannot be read at the start (another program has it open, say) is asked for
again every 30 s and at exit, and nothing is written to it until then, so its
older visits are not lost; if it stays unreadable until Taser closes, the
visits of that run are not saved, and pages deleted from the list (or a
cleared time range) in that run are still in the file. Clearing everything
replaces it at once.

Typing in the address bar lists up to 8 matching pages under it, by address or
title; addresses that start with the text, and pages visited often and
recently, come first. Only visits the user started count as "often": typed or
picked addresses and link clicks (as WebView2 reports them); a page's own
script navigations only refresh "recently". ↑/↓ choose one (its address goes into the box), Enter
opens it, Esc closes the list and restores what was typed (after taking back a
completion, below). The list never
takes focus from the address bar, and closes when focus or the window moves,
the window is resized, the tab changes or a page starts loading (a jump to a
`#fragment` within the same page does not close it).

**Into a new tab.** Ctrl+click or a middle click on a suggestion or on a visited
page in the history list loads it in a new tab behind the one shown (Ctrl+Enter
does it for a focused one, and in the history search for the first), and closes
the list; Shift makes no difference, as on a bookmark. The "Recently closed"
rows have no such gesture: they bring their tab back. A "Switch to tab" row
asked for in a new tab loads its address there. Alt+Enter in the address bar
opens what the box holds, address or search, in a new tab in front, with the
list open or not. A tab made from a "Switch to tab" row is in that row's tab's
container, if it has one; else one made with Alt+Enter stays in the container
of the tab shown, and one made with a click is outside any container. A private
window has no containers. A blocked address is refused as in the active tab,
and no tab is made.

**Completion.** As Chrome's address bar does, the box completes what is
typed: with `yo` typed and youtube.com in the history it shows `youtube.com`
with `utube.com` selected. Enter opens `youtube.com` (the box's text, completion
included), typing on replaces the selection, → or End accepts it. Taser picks
it: the first row of the list (open tabs come first) whose `http` or `https`
address, without its scheme and a leading `www.`, starts with the typed text,
ignoring case in the host (the typed text keeps the case it was typed in) and
exactly in the path, which is case-sensitive: `example.com/Do` is not completed
to `/docs`. Typed text still in the host is completed to the end of the host
and port, not to a page of it (`yo` gives `utube.com`, not a video); once it
has a `/`, the rest of the path follows, but never a `?` or `#` or anything
after it, so a token or an OAuth code in an address is never put in the box or
opened by Enter. Typed `https://` or `www.` only matches an address that has
it. There is no completion for text with a space, a control character, `?` or
`#`, for more than 256 bytes of it, for an address with a user name, for a
rest longer than 256 characters, or when the first matching row has nothing to
add (the whole host is typed). Enter opens the address the completion came
from, not the box's text read again: the entry's own scheme and host (with its
`www.` and port), and `/` for a host alone, so `na` completing `http://nas/`
opens that page and is not a search for "nas", and `192.1` completing
`http://192.168.0.1/admin` opens `http://192.168.0.1/`, not `https`. If the
text has been changed since, it is read as typed. The strip applies it only while the box still
holds exactly the text it was worked out for, has focus and has its caret at
its end, so a late answer never overwrites typing. None comes after a
deletion (Backspace, Delete, cut), an undo, text pasted or dropped in, or
during an IME composition, and none until the next character typed. The first
Esc takes the completion back and leaves the list open; the next one closes it
and restores the typed text. ↑/↓ and a picked row work as before, and a
private window completes from the same history and bookmarks as it lists.

**Icons and the search row.** Every row starts with a 16 px icon: the site's own
small icon when Taser keeps one (the icons of the new tab page, found by site
as its tiles find them; a private window only reads them), else a page glyph
(a line drawing). The icon is an `<img>` of a `data:image/png;base64,` URL that
Rust checks before it is sent and the page checks again (anything else, or an
image that does not decode, leaves the glyph); the overlay's content policy is
unchanged. The last row, with a magnifier, searches for the typed text:
"<text> – DuckDuckGo search" (or Google, Bing or the name of your own engine:
the engine in the settings, or the one a keyword picks, then for the words
after it; the text is cut to 200 characters for display, the search is for all
of it up to 2 KiB). ↑/↓ onto it put the typed text back in the box, Enter or a click
opens the engine's search, and a screen reader hears "Search for <text>" with
its place. It is always the last row, so the list is open for any text the
address bar accepts (not for `javascript:` and the like), even when nothing in
history matches. Nothing is sent to the engine while typing: Taser fetches no
search suggestions.

**Search keywords.** A keyword, a space and words search one engine for those
words, this once; the engine in the settings does not change.

| Keyword | Searches |
| --- | --- |
| `@g`, `@google` | Google |
| `@b`, `@bing` | Bing |
| `@d`, `@ddg`, `@duckduckgo` | DuckDuckGo |
| `@c`, `@custom` | your own engine, when you have added one |

They start with `@` because single letters and short words begin ordinary
searches: "b vitamini", "d vitamini" or "g noktası" must not be taken for a
command. Letter case does not matter. A keyword alone, a word that only starts
like one (`@gmail`), or `@c` with no engine of your own is ordinary text. What
follows a keyword is always searched for, even when it looks like an address.
The new tab page's own search box does not read keywords.

**Your own search engine** (Settings, "Search"): a name of up to 32 characters
and an address of up to 2,048 with `%s` where the words go, for example
`https://example.com/search?q=%s`. The address must be `https` with a real
host, carry no name or password, and hold `%s` once, in the path or the query,
with no `%` right before it. The host is written in ASCII: a name with other
letters goes in its `xn--` form, since a browser reads fullwidth and other
look-alike letters as plain ones. Spaces, `\`, control, direction and
zero-width characters are refused, in the name too, and the name must show
something. Once
saved it is listed with the other engines, can be the default, and answers to
`@c`. The words are percent-encoded. "Delete" removes it; if it was the
default, DuckDuckGo takes its place. An address in `settings.json` that fails
these checks reads as no engine.

Every search (these suggestions and the history and bookmarks lists)
ignores case and treats "I", "İ", "ı" and "i" as one letter: "istanbul"
finds "İstanbul" and "ISTANBUL" finds "ıstanbul". The cost is that "kır"
also finds "kir".

**Open tabs.** The list also offers up to 3 other open tabs whose address or
title matches, first and marked "Switch to tab"; picking one (Enter after ↑/↓,
or a click) selects that tab instead of loading its address, so nothing is
added to history. The active tab is never offered, and neither are tabs on
the browser's own or an extension's pages. A tab's address is matched and
shown as history keeps it and the address box shows it: without
`#fragment` or `user:password@`, with an ASCII host; tabs on the same page
count once (the first in the strip). Titles count from 3 typed characters,
as for history; only the first 1000 tabs in strip order are searched. A
history or bookmark row for the same page as a tab row is left out. The
list is what the tabs were when it was drawn: if a row's tab was closed
meanwhile, picking it loads that address in the current tab instead.
The address box is a combobox (`aria-expanded` follows the list) and the list,
a separate page, never takes focus, so a hidden status line says "N suggestions"
when it opens and "<row>, 2 of 5" on each ↑/↓; a tab row says "Switch to tab:"
and the tab's title in place of the address. Enter without a chosen row still loads what the box shows. There
is no prefix or shortcut for it: Ctrl+L then typing searches the open tabs
too.

Ctrl+H opens the history list (one row per address, newest first, with a
search box). × then "Delete?" removes every visit to that address; "Delete
all history" removes all history and the site icons of the new tab page.
"Clear browsing data" removes history (and those icons, with the copies
Taser keeps of the icon file: `.bak`, `.corrupt`) plus
WebView2's cookies and all site data (local storage, IndexedDB, cache
storage, service workers…), its disk cache and its own browsing history.
Saved passwords, autofill and the download list are kept. Both also forget
the recently closed tabs (Ctrl+Shift+T), and both ask for confirmation first.
In the settings, the question of "Clear browsing data" also asks how far back
to go: the last hour, 24 hours, 7 days, 4 weeks, or all time, which is chosen
each time it opens. A shorter range removes the visits, cookies, site data and
cache of that time; the recently closed tabs and the new tab page's icons carry
no time, so any range forgets all of them. "Delete all history" and clearing
at quit are always all time.
"Clear browsing data" says it is done only once the history file and the icon
file are written and WebView2 has answered; if a write fails (a full disk, a
file held by another program) it says that some of the data could not be
cleared. The history file is then written again with the next visit or at
quit, the icon file with the next new icon; neither is owed to the next start.
"Delete all history" likewise says "History deleted." only once both files are
written, and otherwise that not all of the history could be deleted from the
disk; a single row's × says nothing unless its write fails.
In the list, ↓ from the search box goes to the first row and ↑/↓ move between
rows (↑ from the first goes back to the search box); Enter in the search box
opens the first visit. After a row is deleted the focus goes to the row that took
its place.

**Recently closed.** While the search box is empty, a normal window's list
starts with up to 8 of the entries closed last, newest first, under the heading
"Recently closed"; the visits follow under "History". The list holds 25 entries.
An entry is one closed tab, the tabs closed together by "Close other tabs" or
"Close tabs to the right", or a closed window (below). The last two are one
entry however many tabs they hold (at most 500), so none of them pushes another
out. All entries together hold at most 2,000 tabs: past that the oldest entries
go, never the newest. The row of tabs closed together shows the first one and
how many there are. Reopening it puts them all back in their places, in a group
that is still there, without loading a page before its tab is shown, and leaves
the shown tab in front; a group they were all of is not made again. Deleting a
container takes its tabs out of such an entry, and × takes the whole entry off
the list. A row has the site's icon
when it is known, the page's title (its address when it has none, or when the
tab was closed before the page at that address had given its title, the one
the tab had then being the old page's) and the address. A click or Enter on it brings that tab back as Ctrl+Shift+T does (its
place, its group when that is still there, the settings tab's one-per-window
rule), takes it off the list and closes the panel. It is that tab the row
brings back even when other tabs were closed or reopened since the list was
drawn; when it is not on the closed list any more, nothing opens and the list
is drawn again. A tab that does not open keeps its place in the list. A tab
of a container comes back in that container, and its row says the
container's name; deleting a container takes its tabs off the list. A row's
× then "Delete?" takes that one tab off the list and leaves history as it is.
A held Enter does not go on to press the rows that move up.
↑/↓, Home and End go through both blocks as one list; Enter in the empty search
box still opens the first visit. A private window never shows the block. The
titles are kept in memory only, cut as history titles are, and go with the
closed tabs when history is deleted or cleared.

**A closed window** (its close button, Alt+F4, the taskbar's "Close window") is
one entry of that list, kept in memory only. Its row is named after the tab the
window showed and says how many tabs it had. The row, or Ctrl+Shift+T, makes a
new window with those tabs in their order, with their pins, zoom, tab groups
(name, colour, collapsed or not) and containers, the same tab shown, in the
window's old place and size. As after a restart, a page loads when its tab is
first shown, and Back and Forward, what was typed in a page and mute are not
brought back. The entry holds web pages and the settings tab; a window with
neither is not listed. A window closed because its last tab was closed or moved
away is not listed (a closed tab is, on its own), nor is the last window, whose
closing quits, and a private window never is. Deleting an address from history,
or a container, takes its tabs out of the entry, which goes with its last one.
While 20 windows are open the entry stays on the list and nothing opens.

**Clearing at quit.** "Clear browsing data on exit" in the settings
(off by default) clears, each time Taser quits, the kinds ticked under it
(all three when the switch is turned on): "History and open tabs" (history and the new tab page's site icons,
the recently closed tabs, the open tabs saved for the next start (with the backup copy of that file) and
WebView2's own browsing history), "Cookies and site data" (cookies and all
site data, as above; sites sign you out) and "Cache" (the disk cache).
Extensions with their own storage and on/off state, bookmarks, settings, saved
passwords, autofill and the download list are kept. The clear runs after the
window is hidden and waits at most about 5 s for each part (the history file,
then WebView2); what does not finish in time, or cannot be written, is logged
and cleared at the next start.

While the switch is on, `exit-clear.json` says what a quit would still owe.
A start that finds it owing something (Taser crashed, was ended from Task
Manager or the power went) clears those kinds before any tab loads, again
waiting at most about 5 s for each part; what still does not finish is tried
again at quit. A clean quit leaves it owing nothing. Once a quit has done its
work, nothing more is recorded or written: a page that finishes loading while
the clear waits does not come back into history.

**Signing out and shutting down.** When Windows ends the session (a sign-out,
a shutdown or restart, an installer that closes programs through Restart
Manager), Taser does a quit's work in the few seconds Windows gives it: it
saves the open tabs, history and site icons, then clears on exit. Nothing is
asked and the sign-out is not held up; a cancelled one leaves Taser running.
It waits 4 s at most, in all, for what is written in the background and for
WebView2; the file work on its own thread is not timed. No new webview is made for the clear,
so when a profile has no awake tab (only private windows open, or a container
without one), or something does not finish in time, the ticked kinds stay owed
and the next start clears them.

With "History and open tabs" ticked, the open tabs are not saved: "On startup: Open the last session" then opens one blank tab (or the address Taser was started
with), as there is no last session to open; the window's place is still kept.
"Open a blank tab" and "Open the home page" are unchanged, and so is every start with
history left unticked.

## Bookmark folders

The bookmark list (Ctrl+Shift+O) is a tree: at each level the folders by
name, then the bookmarks, newest first (the top level takes the bookmarks
bar's order once you have arranged it, below). A folder starts closed; a click,
Enter, or the right and left arrow keys open and close it, and it stays as
it was left until Taser closes. Its row shows how many bookmarks it holds,
those of its subfolders included. While the search box has text the list is
one flat list of matches, each naming its folder.

- **Make.** "New folder" at the foot of the list makes one at the top; "+" on
  a folder's row makes one inside it.
- **Rename.** The pencil on the row. What is in the folder goes with it.
- **Delete.** "×" on the row. An empty folder asks for a second press, as a
  bookmark does. Any other asks first and says how many bookmarks go with it
  (subfolders included), with the focus on Cancel. There is no undo.
- **Choose.** The bookmark editor (Ctrl+D, the star) lists the folders once
  there is one. A new bookmark starts at the top; the choice is saved with
  the title (Done or Enter) and dropped if the editor loses focus. Moving a
  bookmark is done here.

A folder stays when its last bookmark leaves it. Names are unique within
their folder. A path holds at most 16 folders and 512 characters of names
(128 each), and at most 1,000 folders are listed on their own.

**Names.** Control characters, and invisible ones that reorder or hide text
(the set the downloads list removes from file names, zero-width joiners
included), are left out of a name that is typed or imported. A name already
in `bookmarks.json` that has them is kept as it is, so the folder stays
apart from the one that looks the same; giving it another name cleans it,
and a new name may not look the same as one already there. A question about a folder shows the name without them, set apart from the
text around it.

**Long lists.** The tree draws at most 400 folder rows and 600 bookmark
rows, and at most 200 bookmarks at the top or in one folder. When there is
more, the folders that are open share the rows, so one large folder does not
push out the others or the top-level bookmarks, a folder just made, renamed
or closed has a row, and the foot of the list
says how many rows are shown. Search finds bookmarks, not folders: a folder
row past the limit cannot be reached until there are fewer folders.

**Files.** `bookmarks.json` is unchanged: a bookmark names its folder path,
as imports have written it since 0.4.0. A folder that was made in the list,
or that lost its last bookmark, is also listed in `bookmark-folders.json`,
so an empty one is kept. Versions 0.4.0 and 0.5.0 keep each bookmark's path
and leave the second file alone, so going back to one loses nothing; they
show one flat list. Versions before 0.4.0 drop the paths when they next
save. Removing or moving a bookmark out of a folder lists that folder even
when it still holds other bookmarks, and each one listed counts toward the
1,000. The same file keeps the bookmarks bar's order; an older Taser that
rewrites the file leaves it out, and the bar is back to the default order.

**Not there.** No drag and drop in the list itself. A folder moves into another
one only by being dragged onto it on the bookmarks bar, so only a folder of the
top level into another of the top level.
The editor offers the first 200 folders (and always the bookmark's own). If
the chosen folder cannot take the bookmark (the 4 MiB of `bookmarks.json`),
the editor says there is no room and stays open.

## Bookmarks bar

A row under the toolbar with the top level of the bookmarks, in the list's
order: at first the folders by name, then the bookmarks, newest first, and
then as you arrange it (below). Off unless chosen: under "Appearance", "Bookmarks bar" is Never (the default), Always or
Only on the new tab page. Ctrl+Shift+B hides the bar where it shows and else
sets Always (so it replaces "Only on the new tab page"); the keys can be
changed or turned off ("Keyboard shortcuts"). The choice reaches every window
at once. With "Only on the new tab page" each window follows its own active
tab: the bar goes as soon as the tab starts for another address, and the page
is resized under it. Full screen hides it with the rest of the strip.

Each item is a button with an icon (a bookmark's site icon once one has been
seen) and its name, cut at 160 px. What does not fit is behind "»" at the end,
which lists it in the order it has; the bar takes at most 100 items.

- A bookmark opens in this tab; middle click, Ctrl+click or Ctrl+Enter in a
  new one.
- A folder opens the bookmark list on that folder, under its button: the same
  rows, keys and row buttons as in Ctrl+Shift+O, without the search box and the
  list's foot. A second press on the button closes it.
- A right click (or Shift+F10, the Menu key) opens the item's menu: Open, Open
  in new tab and Delete for a bookmark; Open, New folder, Rename and Delete for
  a folder; and for both, "Move left" and "Move right" where there is an item on
  that side. Delete asks as it does in the list; New folder and Rename ask in the
  list itself.
- **Arrange.** Drag an item along the bar: a line shows where it lands. Esc, or
  letting go off the bar, changes nothing. Dropped on the middle half of a
  folder (which is outlined) it moves into that folder; nearer the folder's
  edges it goes beside it. "Move left" and "Move right" reorder from the
  keyboard, which stays on the item. Screen readers are told what each move or
  drop did. One that is refused says why in a line over the top of the page: a
  folder is not moved into one that already has a folder of its name, a folder
  path has its limit, an address may not be one that can be kept, and
  `bookmarks.json` may be full.
- **Add.** Drag the page's icon at the start of the address bar (the one that
  opens the site information) onto the bar to bookmark the page there, or drop
  a link on it. Only `http` and `https` addresses are taken. An address that is
  bookmarked already moves to where it was dropped and keeps its title.
- **The order** is of the top level, folders and bookmarks together, and the
  bookmark list's top level follows it. Once the bar has been arranged, what is
  added later goes after the arranged items, so on a full bar new bookmarks are
  under the "»" button. The places of the first 100 are kept. A bookmark or a
  folder that leaves the top level is taken out of the saved order.
- **Keyboard and screen readers.** The bar is one Tab stop; Left, Right, Home
  and End move along it. It is a toolbar named "Bookmarks bar", a folder is
  read as "Folder: <name>", and a folder's button and "»" say whether their
  list is open. Esc from a list or menu the bar opened puts the keyboard back
  on the bar.
- With the tab column the bar is beside it: the column starts under the
  toolbar whether the bar shows or not, so that it never moves as the bar
  comes and goes.

A private window shows the same bookmarks, as its list does, with icons only
from what normal browsing has already seen; nothing is fetched or recorded for
the bar. Web pages cannot reach it.

**Known limits.** A drag reaches only what shows on the bar, not what is
behind "»" or in a folder's list. No key moves an item into a folder (the
bookmark editor moves a bookmark). A tab cannot be dragged onto the bar:
dragging a tab reorders the tabs. A link dragged from a page reaches the bar
only if WebView2 hands a drag from the page's view to the toolbar's, which has
not been checked by hand yet. An export and a search do not follow the bar's
order. The overflow list shows what did not fit when it was opened. The empty
part of the bar does not drag the window.

## Reading list

Pages kept to read later, apart from the bookmarks. "Reading list" in the main
menu opens it, in the overlay; there is no shortcut for it. Esc closes it.

**Adding.** A page gets on the list in three ways: "Add this page" in the
panel, for the active tab; "Add to reading list" in a tab's context menu; and
"Add link to reading list" in the menu of a link in a page, which keeps the
link under its text without opening it. The last two say "Added to the reading
list" in a line over the page. Only web addresses are kept (not Taser's own
pages, nor an address over 8 KB), without a user name or password in them. A
page already on the list goes back to the top, as unread; "Add this page" is
off while the active tab's page is among the unread ones.

**Reading.** The panel lists the unread pages, then the read ones, each part
with the one added last on top: the site's icon if Taser has it, the title and
the address. Choosing a page opens it in the active tab (Ctrl+click, Ctrl+Enter
or the middle button: in a new tab, outside any container) and marks it as
read. ✓ marks a page as read without opening it, ↺ as unread again, and ×
removes it once it is pressed a second time ("Delete?"). ↑ and ↓ move between
rows, to the same button, and Home and End to the first and the last row.

**Where it is kept.** In `reading-list.json` on this computer, and nowhere
else: nothing is sent, and the pages themselves are not saved, only their
addresses and titles. The list is not history: "Clear browsing data" and
clearing when Taser closes leave it alone, as they do bookmarks. It is one for
all windows. A page added in a private window is kept, as a bookmark is; that
a page was opened in one is not noted, so it stays unread. At most 500 pages
are kept. A full list takes no more and says so; nothing is dropped to make
room.

Known limits, left as they are: a page that is only on the list cannot be read
without a connection; the list has no search and is not in the address bar's
suggestions; its order cannot be changed.

## Bookmark import and export

The bookmark list (Ctrl+Shift+O) has "Import…" and "Export…" at its
foot. Both use the system's Open and Save dialogs, shown by Rust on a thread
of its own, so no path or file content ever reaches the UI page: only a short
result code and counts come back, shown under the list ("3 bookmarks added, 1 skipped.").

- **Export** writes every bookmark in the Netscape bookmark HTML format that
  Chrome, Edge and Firefox import, each in its folder. A folder's links and
  subfolders keep their order; a folder is written once, where its first
  link is, and one with no link after the links.
  Titles, folder names and addresses are HTML-escaped; the file is written
  atomically (tmp → rename).
- **Import** reads such a file (Chrome, Edge and Firefox exports included) as
  untrusted input (`src/bookmarks_html.rs`): at most 8 MiB, 50,000 links and
  32 folder levels are read, only `http`/`https`
  addresses are kept (user name and password removed), titles are trimmed
  and cut to the same length as the editor's. Addresses already bookmarked,
  repeats within the file and links past the 10,000-bookmark limit are
  skipped and counted. Bytes that are not UTF-8 are read as `�`.
- **Folders.** Each imported bookmark keeps the path of folders it was in,
  so a file imported and exported again keeps its folder tree
  ("Bookmark folders" above). A path holds at
  most 16 folders and 512 characters of names (each name cut to 128); a
  folder that does not fit is left out of the path, so its own links go
  into the folder above it. Folders of the same name in the same folder become one.
  An import does not keep empty folders, folder dates, the bookmarks bar's
  mark or separators; a link that is in two folders is kept once, in the first. The
  paths count toward the 4 MiB of `bookmarks.json`, so a file of long
  paths reaches that limit with fewer bookmarks (those over it are
  skipped and counted).

## Importing from another browser

Setup can ask Taser to bring bookmarks, history and extensions over from
Google Chrome, Microsoft Edge or Brave
([install.md](install.md), `src/import.rs`). Taser does it at its next start,
after that start's check of the installed extensions, with the other browser's
files read on a thread of their own; the extension downloads also wait for the
first-run install of uBlock Origin Lite. The browser stays usable meanwhile.

The profile is the one that browser used last (`profile.last_used` in its
`Local State`), if that names a folder there; else `Default`, if there is no
`Profile <n>` folder beside it. Otherwise which profile is meant is unclear.
At the first start nothing is imported then, the message below says so and the
question is not asked again (run Setup to choose again). If that happens only
at a later start, what still needs the profile is reported as not read, and
the extensions listed before are still installed.

- **Bookmarks** from `Bookmarks` and `AccountBookmarks`, with their folders
  (the bookmarks bar and the mobile bookmarks as folders of those names,
  "Other bookmarks" at the top level), `http`
  and `https` only, under the limits of
  ["Bookmark import and export"](#bookmark-import-and-export) for addresses
  already bookmarked and for the 10,000-bookmark limit.
- **History**: the newest web addresses, one entry each with the time of the
  last visit, up to what Taser keeps (40,000). Addresses history has already
  are left alone. An address you delete from history during the import is not
  brought back, nor is anything from a time you cleared; after such a delete
  or clear (also the one at quit), a later start brings no history.
  Taser copies `History` (with its `-wal` or `-journal`) into `import-tmp` in
  its data folder, reads the copy with Windows' own SQLite and deletes it. The
  copy also goes when history is cleared, when Taser quits and when it is
  uninstalled with the data kept; one a crash left is deleted at the next
  start. A link or junction in the folder's place is refused.
- **Extensions** that were installed from the Chrome Web Store by the user and
  are switched on: each is downloaded from the store again and installed as
  from the Extensions page (signature checked), one after another, at most
  100, those Taser has already left out. The ids come from `Preferences` and
  `Secure Preferences`; once the latter lists extensions, only those count,
  and one that either file blocks is left out. Nothing is copied from the other
  browser's folder. Setup's ticked box stands for the install question, so
  they get the access to pages they ask for without it, and limits set on
  that access in the other browser are not carried over. Built-in, unpacked,
  policy-installed and blocklisted ones, themes and apps are not taken, nor
  is one that only Edge's own store has.

**Left turned off.** Two kinds are installed but not switched on, since either
may keep pages from loading:

- one whose manifest lists `proxy` in `permissions`: it can send all traffic
  through another server. Only that list counts (Chrome does not allow `proxy`
  as an optional permission, and none of the other browser's grants come over);
- a content blocker, while another one is on (uBlock Origin Lite or any
  other). Here a content blocker is an extension with `declarativeNetRequest`
  or `declarativeNetRequestWithHostAccess` in `permissions`, at least one rule
  list (`rule_resources`, on or off as installed), and access to every site
  (`<all_urls>`, or `*://*/*` and its `http` and `https` forms, as a host
  permission, an optional one or a content script's match). uBlock Origin Lite
  also counts as on while its first install is still to come (its download
  failed, say), since it joins at a later start; not once you removed or
  turned it off, or cleared Setup's box. An extension that is on but whose
  manifest cannot be read counts as a blocker too.

The blocker rule wants a rule list so that password managers and page
restylers are not caught. It misses blockers that work through `webRequest`
(Manifest V2), add all their rules at run time or only hide elements. It also
holds an extension with another purpose that ships a rule list and reaches
every site (one that rewrites headers, say). It goes by what is on when the
extension is installed: a blocker that arrives while no other is on or to come
is switched on.

The Extensions page says under each why it is off, until it is turned on with
its switch like any other. What you install yourself is not affected.

If one to be left off cannot be turned off, Taser removes it again and the
Extensions page's "last error" line says so, before the names of any that
failed. Should the removal fail too, Taser tries to turn it off again whenever
it makes a normal tab's page, and at its next start.

Not brought over: passwords, cookies and sign-ins (their files are not
opened), and the extensions' own settings and data.

**What it says.** At the end a message under the tab strip (over the tab's
title with the tab column) stays for ten seconds, on two lines when it needs
them. What did not come over is said first, for example "2 extensions not
installed (see Extensions). 1 extension left turned off (see Extensions).
Could not be read: history. Taser tries again at
its next start. Imported from Google Chrome: 12 bookmarks, 340 history
entries, 3 extensions." (only the parts that apply). It also says when history
was full, when you cleared it, when the bookmarks or history file or
`settings.json` could not be saved, and when Taser gave up after three starts;
else "Nothing new to import from Google
Chrome.", or "Nothing was imported from Google Chrome: it is not clear which
of its profiles to use." While a private window is in front it waits until a
normal one is. The names of the extensions that failed (up to ten, then how
many more) are kept for the Extensions page's "last error" line.

**If it does not finish.** Each part's mark in `settings.json` is cleared
when that part is done: for bookmarks and history, once their file is written
(bookmarks that could not be saved count as written once a later save of the
file, after any change to your bookmarks, takes them along).
When Taser is closed or crashes before that, the next start does the parts
still marked again; bookmarks, history and extensions already there are not
added twice. A part is also kept for the next start when it may go better then
(the history file is held by another program, a file of Taser's cannot be
written, the store is not reached). A part still not done at the third start
is given up, and the message says so.

The extensions still to install are written into `settings.json` as soon as
they are read, before bookmarks and history, and later starts work from that
list: the other browser's is not read again, so an extension you removed, or
said no to in the Web Store's question (its Cancel button or Esc), stays out;
a question that closes any other way (another tab or window, the window moved,
its time run out) is not a no. If `settings.json` cannot be saved, no
more extensions are installed; a removal or a no is written with its next
save that works, at the latest tried again as Taser quits.

## Reader view

Ctrl+Shift+U, or "Reader view" in the menu, shows the article of the active
tab's page as plain text in the page's place; the menu row is greyed where there
is nothing to read from (a new tab page, the settings, a page still loading to
another address). The page itself is not reloaded: it stays underneath as it
was, and the address bar, history, bookmarks and the saved session keep naming
it.

- **What is shown:** the title, the author if the page names one, headings,
  paragraphs, lists, quotes, code blocks, emphasis and links. No images, video
  or embedded content. A page without an article (too little text, or mostly
  links) says so. An article past the limits is cut, and says that too.
- **Leaving:** the same key, Esc, the mouse's back button, "Back to the page",
  the menu row, or Back (the page does not go back). Forward, Reload, an address
  typed in the address bar, and the page moving to another address by itself
  (`pushState` too) leave it and do what they say. A reader view whose process
  dies or stops responding closes too, and the page is shown again.
- **Links** open in the tab (leaving the reader); Ctrl+click, Shift+click or a
  middle click opens them in a new tab behind it. Only `http` and `https` links
  are links.
- Zoom (Ctrl+plus, Ctrl+minus, Ctrl+0), find in page (Ctrl+F), print (Ctrl+P)
  and the light or dark colours apply to it. It has real headings and the
  article's language, and takes the focus when it opens, unless you are typing
  in the address bar or a list by then. A page that does not give its article
  within 5 seconds gets no reader view.

Known limits, left as they are: the text is found by Taser's own heuristics, so
an unusual page can lose a part, keep some furniture or count as having no
article; frames and shadow DOM are not read; a table becomes a line per row; a
page that writes its text only as it is scrolled gives what is there;
Ctrl+mouse wheel does not zoom the reader; and a link followed from the reader
is started by Taser, like a typed address, not by the site's page, so it is
expected to carry no `Referer` and to take the site's `SameSite=Strict` cookies
with it.

How the article is taken from a page that may be hostile:
[v0.6-design.md](v0.6-design.md), "Reader view".

## Data files

All in `%LOCALAPPDATA%\Taser`, next to the WebView2 profile
(`EBWebView\`). A profile made before the rename (in
`%LOCALAPPDATA%\X-Browser`) stays where it is and keeps being used. A self-test build uses `<XB_SELFTEST_DIR>\profile` instead.

| File | Contents | Written |
| --- | --- | --- |
| `session.json` | open tabs (URL, title, zoom (a whole percent from 25 to 500; missing or anything else gives the tab the default zoom), `"pinned": true` only on pinned ones; missing or not a boolean reads as unpinned, and pinned tabs are kept first; `"container"` (the id from `containers.json`) only on tabs in a container, and a tab whose id names no container is not restored; on a grouped tab `"group"`, an index into the window's `groups`; on the left tab of a split view pair `"split"`, its share of the two pages' width in thousandths, brought into 150 to 850: the tab after it is the right one, and anything but a whole number from 0, or a mark with no tab after it, on or before a pinned tab, on a tab that is already a right half, or across two groups, is no pair) and the active one, at most 500 tabs in all, with that window's `window` rect; `others`: the other windows, each `{"tabs","active","window"}` (at most 20; a malformed one is dropped, the file stays `"v": 1`); a window with tab groups also has `groups`, a list of `{"name","color","collapsed"}` (the name cut to 64 characters without control or bidirectional control characters, empty when nothing of it would be seen; an unknown colour read as grey); a tab keeps its group only if it is not pinned and the group's tabs stand together; older versions ignore both fields and load every tab; a window with workspaces also has `spaces`, `{"name","at","others"}`: the shown one's name and place, its tabs being the window's own, and the other workspaces in order, each `{"name","tabs","active","groups"}` read as a window's are (at most 20 workspaces in a window, their tabs counted in the 500; anything malformed is left out; no `spaces` is read as a window without them). Older versions open the shown workspace only, and their next save forgets the others | ~1.5 s after a change and at exit |
| `containers.json` | `{"v":1,"next","containers":[{"id","name","color","used"}],"delete":[...]}`: the containers, in order (`name` absent on a starting one not renamed; `color` one of blue, turquoise, green, yellow, orange, red, pink, purple; `used`: it may hold data), and the ids of deleted ones whose data is still to be deleted; at most 12 containers, names of at most 32 characters, 8 ids to delete, file at most 16 KiB. A container's profile is named `xbc-<id>` | on each change |
| `running.json` | the running Taser's process id (`pid`) and program path (`exe`), by which another copy of Taser finds it; file at most 128 KiB | at start; left behind at exit |
| `window.json` | normal rect (physical px), maximized, of the window used last (older versions read only this) | same |
| `history.jsonl` | one `{"u","t","ts"}` line per visit; past 50,000 visits compacted to 40,000; at most the last 16 MiB read | appended at most every 2 s and at exit |
| `engine.json` | `{"v":1,"engine","reply"}`: what the engine last said it is (`reply`: its user agent, brands, versions, platform and processor; [privacy-and-security.md](privacy-and-security.md)) and what the answer depends on (`engine`: WebView2's version, Windows' build number, the processor); at most 16 KiB | when the engine was asked |
| `site-icons.json` | `{"v":1,"icons":[{"site","png"}]}`, oldest first: the icon of a site (host with its port, `www.` dropped) as base64 PNG, for the new tab page's tiles. At most 300 sites, each icon at most 16 KiB of PNG (checked by its signature and header when read), file at most 4 MiB: when they do not all fit the most recently seen sites stay. An entry that is not fit is dropped and the rest is read. Never written for a private window | 2 s after a new site's icon, and at exit (a known icon seen again only moves in the order, written with the next change and at exit; a known site whose icon changes again, as a page with a badge does, is kept in memory and written at most once a minute, with the next write or at exit); on a background thread; emptied by "Delete all history", "Clear browsing data" and clearing history at quit, which also delete its `.bak` and `.corrupt` copies |
| `bookmarks.json` | `{"v":1,"items":[{"url","title","added","folder"}]}`; `folder` (a list of names, outermost first, at most 16 of up to 128 characters, 512 in all) only for a bookmark in a folder; at most 10,000 items, file at most 4 MiB | on each change |
| `bookmark-folders.json` | `{"v":1,"folders":[["name","name inside it"]],"order":[{"f":"name"},{"u":"address"}]}`. `folders`: folder paths, outermost name first, kept so a folder outlives its last bookmark; the same limits as a bookmark's `folder`; at most 1,000 paths. `order`: the bookmarks bar as arranged, top-level folders (`f`) and bookmarks (`u`), at most 100, left out until the bar is arranged; it places items and never adds or removes one. File at most 4 MiB. An entry that is not fit is dropped and the rest is read | on each change |
| `reading-list.json` | `{"v":1,"items":[{"url","title","read"}]}`, the page added last at the end (see "Reading list"); an item that is no web address or repeats one is dropped when read, a missing or unusable `read` is unread; at most 500 items, file at most 1 MiB | on each change |
| `settings.json` | `engine` (duckduckgo, google, bing, custom), `custom_engine` (your own search engine's `name` and `url`; see "Search keywords"; absent or unusable: none, and `custom` reads as duckduckgo), `startup` (last session, one blank tab or the home page), `home` (an http/https address of at most 2,048 characters; empty: the new tab page), `autofill` (on/off), `save_passwords` (on/off, default off; see ["Saved passwords"](privacy-and-security.md#saved-passwords)), `download_dir` (empty: the system Downloads folder), `tracking` (off, basic, balanced, strict; default balanced), `https_only`, `strip_params`, `gpc` (each on/off, default on; see ["Privacy"](privacy-and-security.md#privacy)), `webrtc` (standard, hide-local, proxy-only; default standard, also for anything else; read at start; see ["Network address in calls"](privacy-and-security.md#network-address-in-calls-webrtc)), `exit_clear` (on/off, default off) with `exit_clear_history`, `exit_clear_cookies`, `exit_clear_cache` (each on/off, default on; see "Clearing at quit"), `default_zoom` (a zoom level as a whole percent, default 100; anything else reads as 100), `confirm_close` (on/off, default on), `ask_download` (on/off, default off), `appearance` (system, light, dark; default system), `theme` (default, blue, green, teal, purple, pink, red, orange, yellow, custom, background; default `default`), `theme_color` (`#rrggbb`: your own theme color, used when `theme` is custom), `corners` (square, normal, round; default normal; see "Theme color and corners"), `density` (normal, compact; default normal; see "Density"), `toolbar` (`order`: home, address, extensions, downloads; `hidden`: any of home, extensions, downloads; an unknown or repeated name is dropped, one that `order` lacks follows in the default order; see "Toolbar buttons"), `bookmarks_bar` (never, always, newtab; default never; see "Bookmarks bar"), `language` (system, en, tr; default system; see "Menu, downloads and settings"), `updates` (on/off, default on; see "Updates" below), `sleep_tabs` (off, 5m, 30m, 2h; default 30m; see "Sleeping tabs"), `ctrl_tab_recent` (on/off, default off; see "Keyboard shortcuts"), `first_run_ublock` (on/off, default on: whether the first start installs uBlock Origin Lite; Setup's answer, no switch in the settings; see [extensions.md](extensions.md)), `vertical_tabs` (on/off, default off: see "The tab column"), `side_width` (the column's width, 160 to 400, default 220), `side_collapsed` (on/off, default off), `import` (what is still to be brought from another browser: `from` chrome, edge or brave, `bookmarks`, `history`, `extensions` each on/off, `tries` the starts that have worked on it; anything else asks for nothing; see "Importing from another browser"), `newtab` (the new tab page's look: `background` theme, colour, picture or wallpaper, `colour` as `#rrggbb`, `wallpaper` (aurora, dunes, peaks, waves, night, sunset, forest, ocean, blossom, neon, mono, paper; default and anything else aurora; see "Wallpapers"), `behind_tabs` (on/off, default on: the wallpaper or picture behind the tabs and toolbar too), `picture_colour` (`#rrggbb`: the colour the kept picture has most of, written when it is set or found different on reading, removed with it; anything else reads as none), `name`, `clock`, `search`, `sites`, `bookmarks` each on/off, `rows` 1 to 3, `shortcuts` at most 20 of `{"title","url"}`, an address at most 1,024 bytes; a bad field reads as its default and a shortcut that is not fit is dropped; see "The new tab page's look"); `shortcuts` (the keys you changed: an object from an action's name, such as `new-tab`, to `off` or to keys written as `ctrl+shift+84`, the modifiers then the Windows virtual-key code; an entry that does not read, is refused or repeats another's keys leaves that action with its default keys, an unknown name is ignored, and `menu` cannot be `off`; see "Keyboard shortcuts"); file at most 128 KiB | on each change; Setup writes `engine`, `startup`, `appearance`, `tracking`, `first_run_ublock` and `import` (removed for "Don't import") and keeps the rest |
| `newtab-background.jpg` | the copy of your new tab page picture: a JPEG of at most 2,560 pixels a side and 3 MiB (a longer file is not read); written as a temporary file, flushed, then renamed, with no `.bak`; the original's path is not stored | when a picture is chosen; deleted by "Remove picture" |
| `import-tmp\` | a copy of another browser's history while it is read (see "Importing from another browser") | during an import; deleted after it, and emptied at each start |
| `update\` | a newer `taser-setup.exe` being installed (as `taser-setup-<version>-<pid>.exe`): written only after its SHA-256 matched the release's `SHA256SUMS.txt`, held open (read-only sharing) until it starts, also while it waits for "Update" because the page was closed; deleted if it does not start, when "Check for new versions" is turned off, when a check finds another release, or when Taser closes; a link or junction in its place is refused, never followed; emptied at each start | when an update is downloaded |
| `update.json` | the daily update check: `checked` (seconds, when the last check started; 0: never), `latest` (a newer version as `x.y.z`, or empty) and its `notes` (plain text without control or invisible direction characters, at most 16,384 characters and 32 KiB; empty with an empty or unreadable `latest`) and its `repo` (`<owner>/<repo>` on GitHub, as the check's answer named it: owner 1 to 39 letters, digits and single hyphens, repository 1 to 100 letters, digits, `-`, `_` and `.`; the update and "Release page" use it). A `latest` with an unreadable or missing `repo` (a file from before it was kept) empties `latest`, `notes` and `repo` and sets `checked` to 0, so the next tick checks again; an unreadable `latest` empties `notes` and `repo`; a `checked` more than a day ahead reads as 0; file at most 64 KiB | when a check starts and when it ends |
| `exit-clear.json` | what a quit still owes, as `history`, `cookies`, `cache` (each on/off; missing or unreadable: everything "Clear browsing data on exit" has ticked); file at most 1 KiB | when the switch or its kinds change, at start and at quit |
| `extensions.json` | extensions Taser installed (id, name, version, folder, source, on/off, and `held`: `proxy` or `blocker`, why an import left it off, gone once it is turned on), at most 500, `first_run_ubol` (`pending`, `done` or `user_removed`), `last_update_check` (seconds) and `last_error` (the last install error nobody saw: id, message of at most 300 characters, time); file at most 1 MiB | on each install, removal or change |
| `extensions\<id>\<version>\` | unpacked extensions Taser owns | on install, update and removal |
| `taser.log` | Taser's log: one `YYYY-MM-DD HH:MM:SSZ <message>` line (UTC) per event, each message cut to 2 KiB, with addresses and the user folder hidden and extensions named by their ID (see ["Privacy"](privacy-and-security.md#privacy)); also written to stderr. At 512 KiB it is renamed over `taser.old.log`, so the two stay near 1 MiB together. UTF-8 text, not JSON: appended directly, not through the JSON files' tmp/`.bak`/`.corrupt` path, and never read back | appended at start (`Taser <version> started (pid <n>)`, also by a start that only hands an address over), at each logged event, when WebView2's browser, GPU or renderer process exits, or a renderer stops responding (the browser's once; else at most 10 lines in ten minutes for the GPU, and as many for the exits and for the hangs of each sort of webview), at a panic (`panic at <file>:<line>:<column> in thread <name>: <message>`) and when Windows ends the session (`Windows is ending the session`, before the work that takes), at the end of a run (`Taser ended (pid <n>)`, followed by `: Windows closed it`, `: handed over to the running Taser` or ` on an error: <message key>` when it did not simply quit). A `started` line with no `ended` line of the same pid is a run that was cut off: a panic, a crash that leaves no line, the process ended from outside (Windows too, if the work at a session's end takes it too long), or one that still runs |

The JSON files carry `"v": 1` and are written as tmp → flush → rename, with a
`.bak` of the previous good file and a `.corrupt` copy of a file that could
not be read. Everything read back is treated as untrusted (http/https only,
size and count limits; a settings value this version does not know reads as
its default). Deleting the folder resets Taser to first-start state.

A download folder must be an absolute, existing folder. A path typed with `/`
(`C:/Users/me/Downloads`) is kept and applied with `\` (`C:\Users\me\Downloads`),
also when an older `settings.json` holds it so; `//server/share` is still
refused as a network path. The Windows Startup folders (yours and all users',
and anything below them) are refused, so a download cannot land where Windows
runs it at sign-in.

Whether the folder is there is looked up off the UI thread, so a sleeping or
disconnected drive does not hold the browser up. A folder chosen on the settings
page is saved, and the page says so, once the drive has answered; until then
the box keeps what was asked for and no earlier message stays up, and text
typed in it since is left there. Choosing or resetting again before that drops
the earlier request. The drive is asked about one request at a time: a folder
chosen meanwhile is looked at when that look ends, only the last one chosen.
While the saved folder
has not been found (at start, until the drive has answered, or because it is
not there) downloads go to Windows' Downloads folder; the setting is kept.

## Picture in picture and screenshots

**Picture in picture** (Ctrl+Shift+Y, or "Picture in picture" in the menu) puts
the active page's main video in the system's floating window, and takes it out
again. The main video is a playing one before a paused one, and of those the
one with the most of itself on screen; videos in frames of the page's own
origin (the same scheme, host and port) and in open shadow trees count. When
nothing can be done, a line under the strip (in fullscreen, the notice band)
says why for 3.5 s: there is no video; the only video may be in a frame from
another address; the video asks not to be taken (`disablePictureInPicture`) or
its page does not allow it (`Permissions-Policy`), both of which Taser
respects; it has loaded nothing yet (start it, then try again); or WebView2
refused. While the full-screen notice (which site holds the screen) is
up, such a message, a screenshot's too, waits for it to go.

- A video in a frame of another origin cannot be reached from the page: a
  frame from another site (most embedded players), from another address of the
  same site (`player.example.com` inside `www.example.com`), or a sandboxed
  frame. Use the button of the player itself, or open the video at its own
  address.
- The shortcut and the menu act on the active page (with the reader view up,
  on the page under it, whose video goes on playing). A video put out from
  another tab is not taken back by them: the floating window has its own
  close button.
- The script runs through the DevTools protocol in a script world of its own,
  so a page that replaces `requestPictureInPicture` does not change what it
  does. The page is given a user gesture only when a first look finds a video
  to take; a page that changes right after that look can keep it.
- Taser takes Ctrl+Shift+Y and Ctrl+Shift+S before the page sees them, so a
  site's own shortcut on either key does not work.

**Screenshot** (Ctrl+Shift+S, or "Screenshot" in the menu) saves what the
active page shows (with the reader view up, the reader), not the strip or
anything open over the page, as `Taser
2026-01-31 14.05.09.png` in the download folder of the settings (the date and
time on this computer; nothing of the page is in the name). A second one in the
same second is `... (2).png`: a file that is there is never written over. The
line under the strip then says the name and the folder, or that it could not be
saved. While it is written the file is called `... .png.part`; it gets the
`.png` name once it is whole on disk, so a crash or a power cut leaves no half
picture under that name. A whole picture that cannot be given its name (another
program holds the file) stays as the `.part` file, and the line says that it was
not renamed and names that file and its folder: renaming it by hand makes it a
picture. A `.part` file left by a crash, a power cut or a quit may be half a
picture.
Quitting waits up to 2 s for a file still being written (on a drive that does
not answer, neither the picture nor a `.part` file may be left); a screenshot
quit before the page was captured is not saved at all. It is not in the
downloads list and not in the history, in a private window too; the file stays
when the private window closes. It is saved straight to that folder also with
"Always ask where to save files" on: that setting is for downloads. Taser's own
settings page cannot be captured.

**Full-page screenshot** ("Full-page screenshot" in the menu; no shortcut)
saves all of the active page, from its top to its end, not only the part on
screen; with the reader view up, all of the reader. Names, folder, `.part` file
and message are those of the screenshot above. The engine draws it through the
DevTools protocol (`captureBeyondViewport`): the page is not scrolled and no
script is put in it. It is the picture of the tab it was asked on, also when
another tab is on top by the time it is drawn. Limits:

- At most 16384 pixels wide or high and 48 million pixels in all, counted in
  the picture's own pixels, so less of a page fits at a higher display scaling
  or page zoom. A larger page is cut at the bottom or the right, and the
  message says that only part was saved. A picture over 64 MiB is not saved.
- The picture has what the page has when it is drawn: images or blocks that a
  page loads only as you scroll may be missing. Scroll through the page first.
- A bar fixed to the window is in the picture once, where it is on screen: on a
  page scrolled part way down, that is part way down the picture.
- A page that scrolls inside a box of its own (many web apps) gives only what
  is on screen.
- Opening the reader view hides the page: a picture of it that is still being
  drawn is given up after 20 seconds, and the message says so.
- The page can tell: it sees its window change size while it is drawn, and
  once more after, when it gets its scrollbar back.
- If the tab goes to another document while it is drawn, nothing is saved and
  the message says it could not be saved. A change of address within the
  document (`pushState`) is not seen.
- One at a time in a tab: asking again meanwhile only says that one is still
  being taken.
- A page that does not answer within 20 s is given up: the message says the
  screenshot could not be saved, and nothing is saved even if the answer comes
  later. Until it comes, or the tab is closed, the tab takes no other one.
- The picture follows its tab. A tab that is not on screen when it is ready
  (another tab on top, a minimized window, the reader view over the page) has
  its scrollbar back when it is next shown. For a tab moved to another window
  meanwhile, the message is in the window you asked in, or if that one has
  closed, in the tab's.
- Closing the tab, leaving the reader view while the reader is being captured
  (moving the tab to another window leaves it too), or a page that crashes ends
  the capture: the message says it could not be saved.
- A tab you leave stays drawn under the one on top until its picture is ready.
  Turning on or widening the tab column meanwhile leaves that page over part
  of the column, for 20 seconds at most.

## Menu, downloads and settings

The interface is shown in English or Turkish. The text is kept in one table per
language (see "Interface text" in [development.md](development.md)). "Language"
in the settings picks it: Same as Windows (the default: Turkish when Windows is
shown in Turkish, English otherwise, read when Taser starts and when this
choice is picked), English or Türkçe, each named in its own language. The
choice applies at once: the strip and the overlay load again, every settings tab
loads its page again and is named in the new language, the new tab pages already
open take the new text,
and everything Taser writes from then on (error pages, the file dialogs, the
messages) is in it. An error page already in a tab keeps its text until the tab
is reloaded. The names of products (Taser, Chrome Web Store, DuckDuckGo) are not
translated; log lines, the technical reason inside some messages and the
bookmark export are English in both. Setup has its own text in both languages
and follows this choice when Taser is already installed (an update, an
uninstall), else the Windows display language; see [install.md](install.md).

The strip's ⋮ button, Alt+F or Alt+E opens the main menu: "Update to Taser
x.y.z" (first, only while a newer version is offered; see "Updating"
below), new tab, "Home page" and "Extension pop-ups" (each only while its
toolbar button is turned off; see "Toolbar buttons" below), pin or unpin the active tab, the reader view (see "Reader view"
below), find, zoom (−, +, reset),
print, picture in picture, screenshot, full-page screenshot, history, bookmarks, "Reading list" (see "Reading list"), downloads, "Customize" (see "Customize" below), settings, "Extensions" (see
["Extensions"](extensions.md)) and "Exit" (last; Ctrl+Shift+Q), which quits with
every window open. Each item calls what its own shortcut
calls. Esc closes the menu (and the extensions list and the site information
panel) and puts the keyboard back on the strip button that opened it.

**Downloads.** Ctrl+J, the menu's "Downloads" and the strip's downloads button
open Taser's own list of downloads, in the overlay; Ctrl+J or Esc closes it.
It lists every download of this session, in every window of its kind (a private
window lists only private downloads, a normal window the others), newest first: the
file's name, the site, how far it has got and where it stands (downloading,
paused, done, failed with the reason, cancelled). Each row has the buttons it
can use: open, show in folder, pause, resume, try again, cancel and remove from
the list; "Clear list" takes off every row that is over. The keyboard works
the page: ↑ and ↓ move between rows (to the same button where the next row has
it), Tab goes button by button, Delete removes the row that is over, and a
screen reader hears each button with its file's name and a finished download or
a refused "Open" in a status line. SmartScreen stays on. "Open" and "Show in
folder" ask Windows on a thread of their own, as a double click does (a
downloaded script gets Windows's security question first).

- **Try again** asks WebView2 to resume the download when it can; else it fetches
  the address again in a tab of its own, which closes when that download ends
  (unless the tab ended up on another page). It is not offered for an address
  over 2,048 bytes, which the list keeps cut, nor for one that is not a web
  address. If the tab cannot be made, the status line says so.
- A row that cannot be cancelled (WebView2 no longer has its download) turns
  into "Not followed", which can be removed.
- A file name over 200 characters is shown elided in the middle, with its end
  and so its extension kept; invisible and filler characters are dropped from
  names.
- **A closed tab** would take its download with it (a download lives and dies
  with its tab's webview). So while a download of the tab is running or paused,
  the tab leaves the strip but its webview stays, hidden, muted and on a blank
  page, and the row keeps working, with pause, resume and cancel. The webview
  goes when the last download it holds ends. At most 4 are kept; past that the
  oldest goes and its rows show "Not followed: its tab was closed" (the download
  goes on unseen, to its file). So does closing the window: its kept webviews go
  with it. A download that is stuck (below) does not keep its tab's webview: the
  only thing left to do with it is cancel it, which needs the webview, so it is
  let go when the download is called stuck and its row shows "Not followed". (One
  held for a decision in WebView2's download window keeps it: the decision is
  made there.) Rows that had ended keep their buttons.
- **A download that opens in a new tab** leaves that tab empty, and WebView2 has
  it closed at once. Its webview is kept in the same way, so the row counts the
  bytes and can be paused and cancelled.
- **Programs and installers** keep WebView2's own download window, because
  WebView2 holds a file that SmartScreen does not know until it is decided there.
  Whether a file is one is decided by the last extension of the name WebView2
  proposes (`.exe`, `.msi`, `.dll`, scripts, packages, shortcuts, Access and Visio
  macro files and the like: Chromium's list of file types it warns about, 175 of
  them; Word, Excel and PowerPoint macro files such as `.docm` are not in it, so
  they are not held),
  never by the content type. Their row says "Waiting for your decision in the
  download window", with a button that shows it. Any other file that has all
  its bytes and does not finish within 30 seconds is shown as stuck, and can only
  be cancelled: WebView2 does not say why, and deletes such a file when Taser
  quits.
- The list is kept in memory only: it ends with Taser. WebView2's own download
  window (a program's, or "Show download window" on the page) still lists what
  the profile has downloaded before.

**Several connections.** A file of 50 MiB or more is fetched over three
connections at once, each taking its own part (Chromium's parallel
downloading, always on: there is no setting, and `ui::BROWSER_ARGS` turns it
on). The parts after the first are range requests that carry the file's
`If-Match` and `If-Unmodified-Since`. Pause, resume, cancel and the progress in
the list cover all of them as one download. Known limits, seen with runtime
159.0.4402.78 against a local HTTP/1.1 server:

- A smaller file uses one connection.
- So does a server that ignores ranges or answers the extra requests with 200,
  429, 503 or 412: they are asked, then dropped, and the first connection
  brings the whole file.
- A file without a `Content-Length`, one with neither a `Last-Modified` nor a
  strong `ETag`, and the answer to a form sent with `POST` are not split.
- When the server cut the extra connections part way, the file still arrived
  whole, but the browser asked for it from the start again.
- A server that ignores `If-Match` and `If-Unmodified-Since` and serves a
  different file to the later requests leaves a file mixed from both, shown as
  done. Nothing in Taser can see it.
- Chromium's current main source (`download_job_factory.cc`,
  `download_features.cc`) allows splitting a download over HTTP/2 and HTTP/3
  too, which most sites use over https, with `UseParallelRequestsForHTTP2`
  and `UseParallelRequestsForQUIC` on by default. Neither has been tried in
  WebView2.

**Asking where to save** ("Always ask where to save files", a setting under
"Downloads", off by default). With it on, each download waits, and the system's
Save dialog opens over its window, starting in the download folder with the
proposed file name. In it, control characters, unseen ones and `%` are `_`
(not taken out, which could spell another extension), and a device name such as
`CON` gets `_` in front. Saving keeps the mark of the web as any download
does. Cancelling the dialog cancels the download, which
is then not listed. Several downloads are asked about one at a time, in the
order they started; at most 16 wait, and more are cancelled. A tab closed while
its download waits or runs keeps its webview, hidden, as above; closing the
window or quitting cancels the downloads still waiting for a path, and the next
dialog does not wait for one left over from them. A dialog that cannot be
opened cancels the download and says so. A retry or a
resume is not asked about again, and a private window's file is not added to
Windows' recent documents. An extension's popup has nothing to ask about: its
downloads are refused ([extensions.md](extensions.md)).

The strip's downloads button
appears once the session has had a download (turned off under "Toolbar
buttons", only while one is unfinished), and its tooltip says
"downloading" while a download is running. A download you pause counts as not
running, not as failed; once you resume it, it counts as running again. A
download that completes ends as done; one that stops with an error, or that
you cancel while it runs, ends as failed. When the connection drops, WebView2
retries by itself, and a failed download can be resumed: each try is a new
operation, but the download counts once, as running until it ends (a failure
that is resumed stops counting as failed). A download that has received
nothing for 30 seconds counts as not running until bytes arrive again, so a
download that is dead, or whose server stays silent, does not keep the button
showing "downloading". Settings (search engine, startup,
home page, autofill, saving passwords, download folder, tracker blocking, the three privacy
switches, clearing at quit, appearance, theme color, corners, density, the bookmarks bar, language, the update check) are saved on each
change and take effect at once. The network address in calls (WebRTC) is saved
at once too, but takes effect when Taser is started again.

**Density** (under "Appearance"): normal (the default) or compact. Compact
lowers the tab bar from 36 to 30 px and the toolbar from 40 to 34; the toolbar
buttons go from 32 to 28 px, the address box from 30 to 28, and what is in the
address box keeps its 24 px. Every click area stays at least 24 by 24 px. The
page gets the room. The tab column's rows, menus and panels do not change. The
choice reaches every window at once; a menu or panel open under the old rows is
closed, a question stays. In a window too low for all of a question under the
bookmarks bar, the question covers the bar.

**Toolbar buttons** (under "Appearance"). Home, Extensions and Downloads can
each be turned off, and moved: the list holds them and the address bar, so a
button can stand before or after it. Each row has its switch and "Move up" and
"Move down" buttons (no drag and drop); the keyboard stays on the button
pressed, the move is announced, and Tab goes through the toolbar in the order it
is seen. "Back to default" shows them all where they began. A change reaches
every window at once. Back, Forward and Reload, the address bar with everything
in it (the security mark, the container chip, the zoom, the store button, the
star) and the menu button are always there: a tab's history lists open only from
Back and Forward, Reload is the only "Stop", and the marks say what a page is. A
button that is off is still reached: Home as "Home page" in the menu; Extensions
as "Extension pop-ups" in the menu, there while an extension has a popup (the
list opens under the menu button, and Esc gives the keyboard back to it);
Downloads with Ctrl+J or the menu, and its button still appears while a download
of that kind of window (private or not) is unfinished: running or stalled,
paused, held for your decision, or waiting to be told where to save. A failed
one does not keep it there; the list has it.

**Default zoom** (under "Appearance"; one of the zoom levels of Ctrl+plus and
minus, 100% unless changed). A web tab with no zoom of its own has it, on
whatever site, and Ctrl+0, the strip's zoom button and the menu's reset go back
to it; the strip shows the zoom only when it differs from the default. Changing
the default moves the tabs that have the old one, in every window, and leaves a
tab zoomed otherwise as it is; a sleeping tab that moves is woken. The settings tab is always at 100%.

**The settings tab.** The menu's "Settings" opens the settings in a tab, as
a browser's own settings page does, at the address `taser://settings` (also
`taser://settings/<section>`, typed in the address bar, where `<section>` is
`appearance`, `search`, `startup`, `tabs`, `privacy`, `sites`, `downloads`,
`languages` or `about`; any other `taser:` text is searched for, as `about:` text is). A
window has one: opening it again switches to it, and a tab that was closed comes
back with Ctrl+Shift+T, where it was in the strip. The tab has a gear for an icon and its name in the
language, and the address bar shows a neutral "Taser page" mark instead of a
padlock (there is no site behind it); it can be moved, pinned and closed like any
tab, back and forward are off, reload loads the page again, and it has no
zoom of its own. It is not in the history. A web address typed in its address
bar turns the tab into that page. The session keeps it as `taser://settings`
only, and at its first section. A private window has the same page (its
"Clear browsing data" is left out, as the history page's is).

The page has a list of sections at the left (a `nav` with the section on show
marked as current by its weight and a bar, not by colour alone) and the
settings of one section at the right, in cards under headings; on narrow
windows the list goes above the cards. The search box at the top finds settings
by the text of their names and notes (case and accents do not matter) in every
section at once, says how many it found, and says when there are none; Esc in
it clears it, and so does picking a section (the focus then goes to the section's
heading, so a screen reader reads it out). On/off settings are switches, the
three kinds to clear at quit are checkboxes under their switch, and the rest
radio buttons or a text field with its own buttons. "Clear browsing data" asks
for a time range and confirmation in its card and says when it is done; with no web page open
anywhere (the settings tab alone) it clears cookies and cache through a hidden
blank page that is let go when the answer comes. A change made in one
window's settings tab is drawn in the settings tabs of the others. The page is
a page of Taser's own (in the profile of the strip and the overlay, as `xb://ui/`
pages are): it cannot go to any other address, open a window or download, and a
web page can neither load it nor reach its commands; see
[privacy-and-security.md](privacy-and-security.md).

**Open Taser when Windows starts.** A switch under "Startup", off until
you turn it on; nothing else turns it on (not Setup, not an update). It is
the value `Taser` under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, holding the running
`taser.exe` in quotes, for your user only; nothing about it is kept in the
profile. The registry is read each time the settings are drawn and when the
page is shown again, so the switch tells what Windows holds:

- Turned off in Task Manager ("Startup apps") or in Windows' settings: the
  switch stays on and a line says Windows turned it off, so Taser does not
  start. Taser only reads that note (`Explorer\StartupApproved\Run`) and
  never changes it: turn it on again where you turned it off. Switching off
  in Taser removes the `Run` value and leaves the note.
- The value names another program (a copy of Taser elsewhere, or one that was
  moved since): the switch is off, the line shows the path, and turning it on
  writes this copy. Taser does not rewrite it by itself. An update installs
  over the same path, so it keeps working.
- The path cannot be written (Windows runs no command longer than 260
  characters from that key) or Windows refuses: a line says so, and the
  switch shows what is there.

Switching off, and uninstalling, remove the value only when it starts that
very copy of Taser: one that names something else stays, even a file that is
no longer there. Uninstalling takes Windows' note away with the value (see
[install.md](install.md)). A
self-test build writes to keys of its own under `HKCU\Software\TaserTest`,
which Windows runs nothing from.

**Make Taser the default browser.** Under "Startup", "Default browser".
Windows lets only you change the default browser, so "Make Taser the default"
opens its Settings > Apps > Default apps page at Taser
(`ms-settings:defaultapps?registeredAppUser=Taser`), where you choose. The
address is fixed; the settings page only asks for it to be opened. Taser
writes nothing to the registry for this. Each time the settings are drawn, and
when the page is shown again, it reads Setup's registration and what Windows
opens http and https links with:

- Taser opens both: the line says it is the default, and there is no button.
- Taser is registered and does not open both: the button, and a line saying
  Windows' settings open.
- The registration starts another copy of Taser (an installed one, while this
  one runs from elsewhere): the line shows its path, as a choice made in
  Windows applies to that copy. The button stays.
- There is no registration (a portable copy, or Setup's box for listing Taser
  among the browsers was cleared): no button, and a line saying Setup
  registers it.
- The registry cannot be read: a line says so, and the button stays.

**Site permissions.** The settings' "Site permissions" section
(`taser://settings/sites`) lists the sites that have a saved permission in
the normal profile, by address, each with what it is allowed or refused.
"Reset permissions" reads the list again and puts every one of that site's
permissions back to the default, the ones given since the row was drawn
included. A permission Taser has no name for reads "Another permission".
"Delete this site's data" asks first, then deletes the
cookies and storage of that address, as the site information panel does (see
[privacy-and-security.md](privacy-and-security.md)); its saved permissions
stay until they are reset. It covers that one address: you may stay signed in
where the site keeps its sign-in on another address
(`accounts.example.com`), and cookies set for the whole domain may remain.
Sites that only keep cookies or other data are not listed: WebView2 has no
list of them, and "Clear browsing data" for all time deletes everything. An address with a
trailing dot (`https://example.com.`) shares its permissions with the one
without it and is listed as that one, but keeps cookies and storage of its
own: deleting here leaves those, and the site information panel on such a
page deletes them. A list that cannot be read whole is reported as
unreadable, not shown short.
At most the first 200 sites by address are shown, with a line
saying so when there are more. The rows are read from the profile each time
the section is opened or the page is shown again; a site's address is drawn
as text, and a command naming a site is obeyed only if the list has it. Each
button is named with its site for a screen reader; Esc backs out of the
question. In a private window the section lists nothing: its permissions are
gone with it.

**Buttons in the overlay pages.** One filled button marks the step that
finishes a dialog ("Done", "Add", "Update"); the button that confirms
a deletion or a removal ("Delete", "Remove" in the extension question) is
filled red. The question before opening another application fills
"Cancel" instead of "Open", so the safe answer is the one that stands out.
Everything else, including the button that starts a deletion, is
outlined.

**New tab page and home button.** A blank tab (Ctrl+T, the strip's +)
shows Taser's new tab page, one centred column a little above the middle
of the window: the "Taser" wordmark (the product's name, not translated),
a pill-shaped search box (46 px tall, a magnifier at its start, a soft
shadow; it searches with the chosen engine, or goes to what looks like an
address; it does not read the address bar's search keywords), below it your
own shortcuts, the most visited sites (one shortcut per site) and the first
bookmarks (eight of each unless the settings say otherwise, see "The new tab
page's look"), in rows of round shortcuts, five to a row,
each in a 112 px cell with its label on one line (cut with an ellipsis). The
sites have no visible heading, the bookmarks a small one; both lists keep
their heading for a screen reader ("Most visited", "Bookmarks"). Hovering
or focusing a shortcut with the keyboard highlights its whole cell; the
focused search box gets an accent border and ring. The page follows the
light or dark theme. A site is a registrable domain, so `www.`, `m.` and
`accounts.youtube.com` are one site, `youtube.com`. It keeps its place
by its most visited address, and its shortcut opens the site's own host
(`youtube.com` or `www.youtube.com`) when that was visited at all, otherwise
its most visited address. The rule is a short built-in list, not the public
suffix list, that fails toward not merging: the site is the last two labels,
or three under a two-letter country code with a short second label (`co.uk`,
`me.uk`, `com.tr`, `tv.tr`) or a listed longer one (`police.uk`), or under
a listed hosting suffix (`alice.github.io`, `myshopify.com`) or `blogspot`
with any suffix. IP addresses (a last label starting with a digit),
`localhost`, IPv6 addresses, names under `amazonaws.com` or `windows.net`
and each port stay separate. Only a hosting suffix or a long registry
label not on the list can still merge two owners. The tab itself stays
`about:blank`, with the address bar empty and focused; the page is written
into it only when it is the app's own empty blank document, so a site's
blank page never gets it. Each shortcut shows the site's own small icon
(24 px on a 48 px disc, a light grey, #e2e2e2, or in the dark theme a dark
grey, #3b3b3b) when Taser has seen one for the site or its registrable
domain, and a coloured letter on a disc when it has not or the image does
not load. The icons are the ones WebView2 already gave tabs Taser showed,
the PNG the tab strip draws too, kept by site in `site-icons.json` (see
"Data files"); Taser never asks a site or a service for one, so a site
you have not opened since this was added shows its letter, and drawing the
page still loads nothing. An icon larger than 16 KiB as a PNG is shown in
the tab strip (which takes up to 32 KiB) but not kept, so its site's tile
keeps the letter. An icon with the same address as on the site just before
it in the tab is not kept either: it may be left over from that site. Known
limits: of two sites that share one icon address, opened one right after the
other in a tab, only the first gets it, until the second is opened in a new
tab or after a page with another icon or none; a pure white logo on the
light theme's grey has low contrast, which is not corrected. The icons go to the page as `data:`
images with the lists (the blank document has no content policy that would
refuse them) and are drawn as `<img>` elements with no alternative text, as
the label already names the site; the bookmarks' tiles use the same icons,
by site. A private window never adds to them: its icons are not recorded,
and its page shows the ones the normal windows saw. "Clear browsing data",
clearing history at quit and "Delete all history" clear the icons with
the history; deleting a single history entry leaves its site's icon. The
strip's home button (next to reload unless moved; see "Toolbar buttons") goes
to the home address set in settings
("Home page"; it takes what the address bar would go to, as long as that
is a web address, not a search) or, with none, to the new tab page. "On
startup: Open the home page" starts with it instead of the last session.

**The new tab page's look.** The settings tab's "New tab page" section says what
the page shows; each default is the page as described above. "Background" is
the theme's (the default), one colour, a ready wallpaper (see "Wallpapers"), or
a picture of your own. The name,
the clock (hours and minutes; off by default), the search box, most visited
and bookmarks are each shown or hidden. "Rows" is 1, 2 or 3 per list of
sites and bookmarks: five, eight (the default) or fifteen shortcuts. Your own
shortcuts, at most 20, come before the two lists: add, rename, change the
address, move up or down, remove. An address is read as the home page's is
and kept only when it is a web address of at most 1,024 bytes (a longer one is
refused and said to be too long, never cut); a name is at
most 64 characters, without control characters; without one the shortcut is
named after its site. "Back to default" resets the background, the colour,
the wallpaper and its switch, what is shown and the rows, and keeps your
shortcuts and the stored picture. Over a colour, a wallpaper or a picture the
page's content sits directly on it, with nothing behind the name, the clock,
the captions, the tiles and the sites' icons. These words are white or black in
both themes, with a soft edge of the other: for a colour whichever has the
higher contrast, which is never under 4.5:1; for a picture the same by its main
colour; for each wallpaper a fixed choice. On a picture with light and dark
parts some of them can be harder to read. A tile is tinted while the pointer or
the keyboard is on it. The search box and a private window's note keep a
frosted surface of their own: the theme's surface colour at 46% (light) or 66%
(dark) over a blur, the least at which a unit test finds text at 4.5:1 and the
focus outline at 3:1 over a black and a white pixel, the two ends of any
picture. In a Windows contrast theme the
wallpaper and the picture are not shown. A private window's page
follows the same look and records nothing of its own. The settings are the
normal profile's there too: a shortcut or a picture added from a private
window is kept in it.

**The new tab page's picture.** "Choose picture…" opens the system's file
dialog; the settings page never sends a path. PNG, JPEG and WebP are taken,
told apart by their first bytes and not their name. Anything else (SVG and
GIF included), an animated PNG or WebP and a file whose headers do not hold
together is refused with a message, and so is a JPEG of more than 100 scans.
At most 25 MiB, 16,384 pixels a side and
50 million pixels: checked in the headers before anything decodes it, and
again on the size Windows' decoder reports. The decoding is Windows' own (a
codec another program added is not used), off the UI thread; WebP needs Windows' WebP codec, and without it the file is
refused. The picture is turned as a JPEG's EXIF orientation says, put on
white where it is transparent, scaled to at most 2,560 pixels a side (1,920
or 1,280, scaled from the one decoding, if the copy would be over 3 MiB) and
kept as a JPEG,
`newtab-background.jpg` in the profile. The original's path, its metadata
and its colour profile are not kept. "Remove picture" deletes the copy, and
goes back to the theme's background if the picture was shown. A copy that is
there but cannot be read is not shown: the log says why, the settings say so,
and "Remove picture" is offered all the same. The copy goes
to the page inside its script as a `data:` image, so the page still loads
nothing. It is read once at startup, off the UI thread; a new tab opened
before that shows the theme's background until it has been read. Known
limits, left as they are: a PNG with damaged image data is shown as far as
Windows' decoder reads it; a picture with a wide-gamut colour profile can
look duller in the copy.

**Wallpapers.** Twelve ready wallpapers come with Taser: Aurora, Dunes, Peaks,
Waves, Night, Sunset, Forest, Ocean, Blossom, Neon, Monochrome and Paper. They
are drawings built into the program (SVG from `assets/make_wallpapers.py`);
an SVG of your own is still refused. Settings shows them as a gallery under
"Appearance", and "Wallpaper" is also a "Background" of the new tab page.
Choosing one puts it on the new tab page and switches the theme color to
"Match the background", which you can change again afterwards. With "Show
behind the tabs and toolbar" on (the default) the strip wears the wallpaper,
or your own picture, as well: the tabs, the toolbar, the bookmarks bar and,
with vertical tabs, the tab column. It is laid over the whole window's size,
so the strip's part and the new tab page's part are one picture, and it
follows the window's size, the density, the bookmarks bar and the column.

So that text stays readable over any picture, the strip lays a veil of the
theme's surface colour over it (49% in the light theme, 61% of the frame
colour in the dark one: again the least a unit test finds enough for 4.5:1
text and 3:1 control edges and focus rings over black and white pixels). What
is written straight on the picture uses the text colour, not the muted grey or
the accent; the address field keeps its own surface; the selected tab is a
solid pill of its own, not joined to the toolbar. Private windows (which keep
their own marks), fullscreen and Windows contrast themes show no wallpaper in
the strip. The strip loads the image from Taser's own `xb://ui` origin, which
web pages and extensions cannot reach.

"Match the background" takes the theme color from what is behind the new tab
page: a wallpaper's own color, the one color you picked, or the color your
picture has most of (vivid pixels counting for more than grey ones), worked
out off the UI thread when the picture is read and kept in `settings.json`, so
the next start has it from the first paint. With none of these, as with the
theme's own background, the palette is the neutral gray one.

A new tab is shown before its page is written in. Until then its webview shows
the page's own background (#f1f1f1 light, #262626 dark; with one colour chosen
as the background, that colour in both themes), not WebView2's white, so a new tab does not flash white in the dark theme. This is for a tab opened
as a new tab page (Ctrl+T, the strip's +, a new window's first tab, a blank
tab of the last session when it is first shown). Once the page is in, the tab
goes back to white underneath, and at once if an address is typed or loaded
before that: a site that sets no background of its own is drawn on white, as
in any browser. Known limits: in the dark theme the blank document itself is
drawn for a frame or two in Chromium's own dark grey (#121212) before the page
goes in; it is not hidden. A tab that already has a page and goes back to the
new tab page (the home button with no home address), or a new tab page
reloaded with F5, is drawn on white until the page is in again, so it can
still flash white; so can Back to a blank page, which gets no new tab page.

Tracker blocking is WebView2's tracking prevention for the content
profile (the tabs and their extensions, not the UI's own profile): Basic (known harmful trackers only), Balanced (the default, also trackers from
sites you have not visited), Strict (most trackers; some sites may break) or
Off, which leaves blocking to the extensions (uBlock Origin Lite) when the
two together break a site. `settings.json` stores them as basic, balanced,
strict and off.

"Appearance" picks light or dark for the whole browser: Same as Windows (the
default, follows the Windows app mode as it changes), Light or Dark. It sets
the window's own theme (its border), the strip, menus and settings, and the
colour scheme both WebView2 profiles report, so sites that support dark mode
(`prefers-color-scheme`) and Taser's new tab and error pages follow it too.
The strip and the overlay are built with a chosen theme, and each tab gets it
before its first page loads, so nothing flashes in the other theme at start.
A profile that already has the scheme is not written again. `settings.json`
stores it as system, light or dark.

**Theme color and corners.** Under "Appearance" the settings tab also picks a
theme color: the default grays, one of eight ready colors, your own (the
color picker, or a `#rrggbb` code; anything else is refused and the settings
tab says so), or "Match the background" (see "Wallpapers"). From that one color Taser works out both the light and the dark
palette: every surface keeps the brightness of its gray and takes the color's
hue, and the accent takes the color itself, held to a brightness that reads on
every surface. Text therefore keeps 4.5:1 and control edges and the focus ring
3:1 whatever is chosen; a unit test checks this over many colors. A gray as
your own color leaves the surfaces gray. The danger red, the fullscreen
notice, tab group colors and container colors do not change, and a private
window keeps its own marks. "Corners" is square, normal or round. "Back to
default" goes back to the default theme and normal corners, the first
wallpaper and its switch on, and takes a wallpaper off the new tab page; your
own color, a colour or a picture as the background and the stored picture are
kept.

The choice reaches every window at once: the strip, menus and panels, the
settings tab, the reader view, open new tab pages and the window's background,
and it is there from the first paint at the next start. An error page that is
already shown keeps its colors until it is loaded again. Web pages are not
touched. A new tab page background of your own (a colour, a wallpaper or a
picture, see "The new tab page's look") stays in place of the theme's; the
frosted search box on it then takes the theme's surface colour, and the corner
choice reaches them too. The colors are worked out in Rust (`src/theme.rs`); pages get them as
a style sheet (`theme.css`) or a constructed one, never as inline style.

Both themes use the Neutral theme of the Astryx design system
([meta/astryx](https://github.com/meta/astryx), MIT): grayscale surfaces, a
near-black accent (near-white in the dark theme), Neutral's status red, its
corner radii (6 px inside a control, 10 px for buttons, fields and tabs,
12 px for boxes of rows) and its 125 ms transitions. The strip, the overlay,
the new tab page, the error page and Setup share these values (`ui/input.css`
and the pages' own styles). One value differs: Neutral's control border is
under 3:1 against its surfaces, so control edges use a darker grey. In the
strip, the menus and the settings, text meets 4.5:1 and control edges and
the focus ring 3:1 in both themes. Known limit: the address field at rest and
the new tab page's search box are told by their fill and shadow, which are
under 3:1 against what is around them, as before. The
font stays Segoe UI: Neutral's Figtree would have to ship inside Taser.

**Customize.** A panel at the right edge of the window, full height below the
strip, for the choices that change what Taser looks like, with the new tab page
still in view to its left and nothing dimmed, so each choice shows at once. It
opens from the strip's "Customize" button, which is there only while the active
tab is a new tab page, and from the main menu's "Customize", which opens a new
tab page first when the active tab is none. Web pages have no way to open it.
It has, in this order: the wallpaper gallery with the theme's background, one
colour and your own picture ("Choose picture…"); "Show behind the tabs and
toolbar"; light, dark or Same as Windows; the theme color, with "Match the
background"; corners; density; what the new tab page shows; "Back to default"
(of the theme color, corners and wallpaper, as in the settings); and "All
settings", which opens the settings tab at "Appearance". These are the
settings page's own choices: they are saved, reach every window and behave the
same there.

The panel is 340 px wide, or as wide as the window leaves beside the tab
column, and its contents scroll. Choices are radio groups, switches and
buttons, all reached with the keyboard. It stays up while the theme, the
density, the bookmarks bar, the tab column or the window's size changes, and
while the system's picture dialog has the keyboard. Its close button, or Esc
while the keyboard is in the panel, closes it and puts the keyboard back on the
button that opened it (the menu button, when the menu did); switching the tab or leaving the new tab page
closes it too. Typing in the address bar puts the suggestions in its place,
and so does a shortcut that opens another panel. A private window has it as
well: its choices are Taser's settings, the same ones its settings tab offers,
and its strip still shows no wallpaper.

"Updates" shows the running version and "Check for new versions once a
day" (on by default, `updates` in `settings.json`). While it is on, Taser
asks GitHub for its latest release at most once a day, starting about a
minute after start-up (see ["Privacy"](privacy-and-security.md#privacy)).
A release newer than the running one is kept in `update.json` with its
notes; one that is not newer, or a failed check, changes nothing shown, and
the next check comes a day later either way. Turning it on does not check
at once; turning it off drops an answer still on its way.

**Updating.** While the check is on and a newer release is known (and
Taser has its profile folder), the strip's menu button carries a dot (its
name and tooltip say "update available"), and the menu's first row is
"Update to Taser x.y.z"; the update page opens only then. It shows the new
version, the one installed, the release notes as plain text, and "Update",
"Not now" and "Release page" (the release on GitHub, in a new tab).
"Update" first asks GitHub again: a release that is no longer newer is
forgotten (the page says it is no longer offered; the dot and the row go),
and another release than the one shown (still newer than this build) is
shown instead, for "Update" to be pressed again. Otherwise Taser
downloads that release's Setup for the architecture Taser was built for
(`taser-setup.exe` for x64, `taser-setup-arm64.exe` for ARM64; an x64
Taser on an ARM PC gets x64) and checks it against the release's `SHA256SUMS.txt` (see
["Privacy"](privacy-and-security.md#privacy)). With the page still up,
Setup's wizard starts and Taser closes as the window's close button does
(the session is saved, clearing at quit runs); Setup updates Taser in
place. If the page was closed meanwhile, Taser does not close on its own:
the checked Setup waits, the dot and the row stay, and "Update" on the
page starts it. The page also closes while it downloads when it loses the
focus (a click in the web page or the strip, in another program, another
tab): the download goes on, and Setup then waits for "Update" the same
way. While it downloads, "Cancel" (or Esc) stops it ("Cancelling…" until it
has). Turning "Check for new versions" off, or closing Taser, stops it too
and deletes a Setup still waiting. A daily check that finds the release
withdrawn says so on an open page. A failure is
said on the page: the download failed, the release has no checksum for
Setup, the download did not match its checksum and was deleted, it could
not be saved, Setup could not be started (or Windows blocked it: get it
from the release page then), or the download was cancelled; "Update" tries
again, and the page starts afresh the next time it opens. One update runs
at a time. A Taser that runs elevated (as administrator) does not start
Setup: its page has no "Update" and says so, and "Release page" is what
is left (Setup would run elevated from a folder a program at the normal
level can change). The same when Windows does not say how Taser runs.

