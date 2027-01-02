# Roadmap

What is planned next, in order. A stage is finished when everything in it is
merged with its tests, its spec section and an independent review. The order
can change when a bug report is more urgent; an item that turns out not to be
possible on WebView2 is written down with the reason instead of being dropped
quietly.

This page lists plans, not features: what Taser does today is in
[features.md](features.md).

## Stage 1: make it yours, and trust it

- [x] Ready wallpapers behind the whole window, with colors that match them.
- [x] A "Customize" panel beside the new tab page that shows each choice at
      once.
- [x] Importing extensions no longer turns on a VPN, a proxy or a second
      content blocker by itself; Taser says which ones are waiting.
- [x] A quieter `taser.log` that names the version in use.
- [x] Taser identifies as itself, not as Microsoft Edge, where sites still
      work with it (#184).

## Stage 2: work with several pages

- [x] Split view: two tabs side by side in one window.
- [x] Workspaces: named sets of tabs, switched from the strip.
- [x] Drag to reorder the bookmarks bar, and drop a page or a link on it.
- [x] Middle steps for groups: drag a whole group; close a grouped tab and
      stay in the group.

## Stage 3: everyday comfort

- [ ] A reading list, kept on this computer.
- [ ] Open a site as an app, in a window of its own with its own icon.
- [ ] A command search: type what you want to do, not only where to go.
- [ ] Read aloud in the reader view, with the voices Windows has.

## Stage 4: privacy and battery

- [x] A choice for how much of the local network address WebRTC shows to
      sites.
- A choice of secure DNS provider: not possible. WebView2 has no setting for
  it (asked for in WebView2Feedback #4089), the browser engine has no
  command-line switch for it, and changing the engine's own `Local State` file
  is not supported. Windows has its own setting, for every program.
- [ ] A battery saver: hidden tabs sleep sooner and wallpapers stay still when
      the computer is not plugged in.
- [ ] Deleting data says so only once it is gone, everywhere it is offered.

## Stage 5: speed, access and the release

- [ ] Measure start-up, memory with many tabs and scrolling, then fix what the
      measurements show. (Start-up and memory: measured,
      [development.md](development.md#startup-timing).)
- [ ] Go through the pages with a keyboard and a screen reader and fix what
      fails (#25).
- [ ] Clear the self-test steps that fail now and then.
- [ ] The next release, after its manual checklist.

## Later

- macOS (#83 to #89).
- Signed downloads ([signing.md](signing.md)).
- Moving wallpapers, if they can be drawn without costing battery.
