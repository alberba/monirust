# monirust — Design

How monirust looks and behaves, what it reads from the Mac, and why.

> Activity Monitor, one row per app: the same quiet table, nothing added on top.

Read this page, then only the topics of the files you change. A change to what a
topic says changes the topic in the same pull request.

**Theme:** follows the system appearance, light or dark, and switches live. There is no default of our own and no in-app theme setting.

monirust should look like it shipped with macOS. Every colour, font and control comes from AppKit's semantic APIs, so the app inherits the system accent colour, light and dark mode, Increase Contrast and Reduce Transparency without code of its own. The table carries the interface: compact rows, alternating backgrounds, figures in monospaced digits aligned right, the app's own icon at the start of each group. There is no brand colour inside the window; the orange of the app icon stays in the Dock. Nothing moves unless the data does, and rows change in place rather than animating.

The second rule is cost. monirust exists to show what other apps spend, so it must spend close to nothing itself: no animation, no table work or drawing while the window cannot be seen, only a slow read of the counters behind the graphs, and the only drawing of its own is the history graph, redrawn once per sample while visible.

Only one sheet is presented at a time: Get Info, the Quit commands and Help › What's New are disabled while any sheet is attached.

## Do

- Use semantic system colours and system fonts only; let AppKit handle appearance, contrast and selection.
- Put figures in monospaced digits, aligned right, rounded to what is shown.
- Show "—" when macOS does not disclose a figure; never show 0 for unknown.
- Keep the user's place: selection, expanded groups and scroll position survive refreshes and view switches.
- Name things as Activity Monitor does (% CPU, CPU Time, Memory, Compressed Memory, Threads, Preventing Sleep, Processes, PID, Quit, Force Quit) so nothing needs learning.
- Confirm before quitting anything, and say plainly what Force Quit loses.
- Stop full sampling whenever the window cannot be seen, and read only the counters behind the current view's graphs, on the slow timer.
- Read only the figures the visible view or an open information sheet shows.

## Don't

- Add a brand colour, gradient, custom background or custom-drawn control beyond the history graphs.
- Animate row changes, redraw a graph while the window cannot be seen, or do anything on the hidden timer beyond recording the graphs' counters.
- Sample figures no view or open information sheet shows, or read counters for one resource while another view is open; keep the private network manager alive outside the visible Network view.
- Bold or colour rows to signal state; the table stays uniform.
- Show a raw argument outside Get Info, or send the name of a script, project or branch to the web.
- Offer to quit the whole macOS group or an area of it, or anything that needs root: monirust has no privileged helper.
- Send any identifier of the user or machine, or make a request while the window is hidden beyond the single launch check.

## Topics

Anything drawn, such as a sheet, a font, a colour or an icon, also follows [look](docs/design/look.md).

| Topic | What it covers | Files |
| --- | --- | --- |
| [look](docs/design/look.md) | Colours, type, spacing, icons, motion | `src/app/cells.rs`, `src/app/controller.rs`, `assets/icon.svg` |
| [window](docs/design/window.md) | Window, toolbar, bottom panel, menu bar | `src/app/window.rs`, `src/app/controller.rs`, `src/app/menu.rs`, `src/app/mod.rs` |
| [views](docs/design/views.md) | Views, columns, number formats | `src/views.rs`, `src/app/controller.rs`, `src/app/cells.rs`, `src/app/prefs.rs`, `src/format.rs` |
| [figures](docs/design/figures.md) | Where each figure is read | `src/monitor.rs`, `src/sys.rs`, `src/nstat.rs` |
| [table](docs/design/table.md) | Rows, names, search, filters | `src/monitor.rs`, `src/app/controller.rs`, `src/app/outline.rs`, `src/app/rows.rs`, `src/diff.rs`, `src/group.rs`, `src/bundle.rs`, `src/naming.rs`, `src/signature.rs` |
| [projects](docs/design/projects.md) | Repositories, branches, guarded folders | `src/project.rs`, `src/monitor.rs` |
| [macos-areas](docs/design/macos-areas.md) | Areas, explanations, system manual | `src/known.rs`, `src/known/`, `src/manual.rs` |
| [containers](docs/design/containers.md) | OrbStack's containers | `src/containers.rs`, `src/containers/`, `src/app/containers.rs` |
| [graphs](docs/design/graphs.md) | What each graph draws | `src/history.rs`, `src/app/graph.rs` |
| [graph-time](docs/design/graph-time.md) | When graphs are fed, also while hidden | `src/background.rs`, `src/history.rs`, `src/monitor.rs`, `src/app/controller.rs` |
| [quitting](docs/design/quitting.md) | Quit, Quit and Reopen | `src/app/quit.rs`, `src/terminate.rs`, `src/app/reopen.rs`, `src/reopen.rs` |
| [clean-up](docs/design/clean-up.md) | Leftovers, Unknown, Startup, abandoned processes | `src/app/clean_up.rs`, `src/cleanup.rs`, `src/abandoned.rs`, `src/app/ignored.rs`, `src/candidates.rs`, `src/unknown.rs`, `src/startup.rs`, `src/launch_items.rs`, `src/launch_control.rs`, `src/plist.rs` |
| [information](docs/design/information.md) | Get Info, Search the Web | `src/app/info.rs`, `src/app/web.rs` |
| [updates](docs/design/updates.md) | What's New, updating | `src/app/updater.rs`, `src/update.rs`, `src/app/whats_new.rs`, `src/release_notes.rs` |
| [language](docs/design/language.md) | Texts, Spanish terms, Language menu | `src/texts.rs`, `src/lang.rs`, `src/app/lang.rs` |
| none | The command line, which [README.md](README.md) describes, and support code | `src/bin/monirust-cli/`, `src/main.rs`, `src/lib.rs`, `src/test_support.rs` |
