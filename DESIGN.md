# monirust — Style reference

> Activity Monitor, one row per app: the same quiet table, nothing added on top.

**Theme:** follows the system appearance, light or dark, and switches live. There is no default of our own and no in-app theme setting.

monirust should look like it shipped with macOS. Every colour, font and control comes from AppKit's semantic APIs, so the app inherits the system accent colour, light and dark mode, Increase Contrast and Reduce Transparency without code of its own. The table carries the interface: compact rows, alternating backgrounds, figures in monospaced digits aligned right, the app's own icon at the start of each group. There is no brand colour inside the window; the orange of the app icon stays in the Dock. Nothing moves unless the data does, and rows change in place rather than animating.

The second rule is cost. monirust exists to show what other apps spend, so it must spend close to nothing itself: no animation, no table work or drawing while the window cannot be seen, only a slow read of the counters behind the graphs, and the only drawing of its own is the history graph, redrawn once per sample while visible.

## Tokens — Colours

Only semantic `NSColor`s. They adapt to appearance, contrast settings and selection (white text on the accent-coloured selected row) on their own, so no pair below needs checking by hand.

| Name | Value | Role |
| --- | --- | --- |
| Window background | `NSColor.windowBackgroundColor` | Behind the summary bar |
| Table rows | `NSTableView` alternating row colours | Even and odd rows of the outline |
| Separator | `NSBox` of type `.separator` | Line between table and summary bar |
| Text | `NSColor.labelColor` | Names and figures |
| Secondary text | `NSColor.secondaryLabelColor` | Summary labels, and "—" for figures macOS does not disclose |
| Selection | System accent, drawn by `NSTableRowView` | Selected row |
| Toolbar and title bar | Unified window toolbar | Title, subtitle, quit button, view selector, filter control, search |
| CPU graph: user | `NSColor.systemBlueColor` | CPU history graph, user share stacked at the bottom |
| CPU graph: system | `NSColor.systemRedColor` | CPU history graph, system share stacked on top |
| Memory graph: normal | `NSColor.systemGreenColor` | Memory pressure history graph, normal level |
| Memory graph: warning | `NSColor.systemOrangeColor` | Memory pressure history graph, warning level (orange instead of yellow, which has too little contrast on the light window background) |
| Memory graph: critical | `NSColor.systemRedColor` | Memory pressure history graph, critical level |
| Disk graph: reads | `NSColor.systemBlueColor` | Disk throughput history graph, bytes read per second stacked at the bottom |
| Disk graph: writes | `NSColor.systemOrangeColor` | Disk throughput history graph, bytes written per second stacked on top |
| Network graph: sent | `NSColor.systemOrangeColor` | Network history graph, bytes sent per second |
| Network graph: received | `NSColor.systemBlueColor` | Network history graph, bytes received per second |
| Power graph | `NSColor.systemGreenColor` | Power history graph, summed power of the readable processes |
| Graph point | `NSColor.labelColor` | Dashed line on the point picked in a history graph |
| Point panel | `NSColor.windowBackgroundColor` fill, `NSColor.separatorColor` 1 pt border | Behind what a point of a history graph says |
| Graph area | `NSColor.quaternaryLabelColor` fill, `NSColor.separatorColor` 1 pt border | Behind the series, so an empty or near-zero graph is still a visible graph |

No hex values appear in the code. If a future element needs a colour that has no semantic equivalent, add it as a named colour asset with light and dark variants and record it here. The graph colours and its area are semantic system colours, so they resolve per appearance and Increase Contrast like the rest; the graphs redraw when the effective appearance changes.

## Themes

| | Light | Dark |
| --- | --- | --- |
| Source | System appearance | System appearance |
| Switch | Live, no relaunch | Live, no relaunch |
| Differences | None in code: every colour above resolves per appearance | Same |

## Tokens — Typography

- **Family:** the system font (SF Pro) everywhere; no bundled fonts.
- **Figures:** `monospacedDigitSystemFont`, so columns of numbers line up digit by digit.

| Role | Font | Weight | Size | Where |
| --- | --- | --- | --- | --- |
| Window title and subtitle | System (title bar) | System | System | "monirust" / "All Processes by App" |
| Column header | System (header cell) | Regular | System | Name, % CPU, CPU Time, Threads, Memory, Compressed Memory, Bytes Written, Bytes Read, Write/s, Read/s, Sent Bytes, Received Bytes, Sent/s, Received/s, Power, Preventing Sleep, Processes, PID |
| Row name | `systemFont` | Regular | `systemFontSize` (13 pt) | Group and process names |
| Row figure | `monospacedDigitSystemFont` | Regular | 13 pt | % CPU, CPU Time, Threads, Memory, Compressed Memory, Bytes Written, Bytes Read, Write/s, Read/s, Sent Bytes, Received Bytes, Sent/s, Received/s, Power, Preventing Sleep, Processes, PID |
| View selector | System segmented control | System | System | All, CPU, Memory, Disk, Network, Energy in the toolbar |
| Summary label | `systemFont` | Regular | `smallSystemFontSize` (11 pt) | "System:", "Memory Used:", "Data Written:", "Sent/s:"… |
| Summary value | `monospacedDigitSystemFont` | Regular | 11 pt | The figures next to them |
| Graph peak label | `systemFont` | Regular | `smallSystemFontSize` (11 pt), `secondaryLabelColor` | Top-left of a `PeakOfHistory` graph |
| Graph point panel | `monospacedDigitSystemFont`; its note `systemFont` in `secondaryLabelColor` | Regular | 11 pt | Time, value, apps and note of a point |
| Sheet title | `systemFont` | Semibold | 15 pt | App or process name |
| Sheet subtitle | `systemFont` | Regular | 12 pt | "Process", "Application"… in secondary text |
| Sheet section header | `systemFont` | Semibold | 11 pt | Identity and Origin, Signature and Provenance, Usage |
| Sheet field label | `systemFont` | Regular | 12 pt | Field names, right-aligned in secondary text |
| Sheet field value | `systemFont` | Regular | 12 pt | Field values in label text, selectable |
| Sheet figure value | `monospacedDigitSystemFont` | Regular | 12 pt | PID, usage and live figures |
| Notes heading and item title | `systemFontOfSize_weight` | Semibold | 13 pt (`systemFontSize`) | Section labels and titles in sheets' notes lists |
| Notes sentence | `systemFont` | Regular | 13 pt | Sentences below each notes title, `secondaryLabelColor` |

Bold is not used inside the table. Groups and processes are told apart by the disclosure triangle, the indentation and the icon.

## Tokens — Spacing and shapes

Points, on a 4-point rhythm where AppKit does not decide for us.

| Token | Value | Use |
| --- | --- | --- |
| Row height | 20 | Every outline row (custom row size, close to Activity Monitor) |
| Icon | 16 × 16 | Group icon in the name column |
| Icon to text | 6 | Gap between icon and name |
| Cell inset | 2 | Text inside numeric cells |
| Summary bar height | 84 | Fits four lines of 11 pt text beside a 60 pt graph |
| Summary padding | 12 vertical, 24 horizontal | Around the figure panels and graphs |
| Label to value | 12 | Inside each summary panel |
| Figure panel gap | 12 | Between figure panels when a graph is shown |
| Graph gap | 16 | Between the figure panels and the graphs, and between two graphs |
| Graph minimum width | 32 | Narrower graphs are left out, in view order |
| Graph sample | 1 point wide | One fixed-size ring buffer slot per point of graph width |
| Graph point panel | 256 wide, 8 inside, 8 from the line and the window's edge, corner radius 6 | Beside the point picked |
| Search field | 180 preferred | Toolbar search item |
| Sheet width | 600 | Information sheet |
| Sheet margin | 24 sides, 16 top and bottom | Around the information sheet content |
| Sheet label column | 140 | Right-aligned field labels |
| Sheet label gap | 12 | Between label and value |
| Sheet row gap | 2 | Between field rows |
| Sheet section gap | 12 | Between the three parts |
| Sheet max height | 560 | Taller content scrolls inside the sheet |
| Clean-up sheet | 640 × 500 | 20 pt sides, 16 pt top and bottom |
| Clean-up row | 40, 54 with a warning or a second line | A 13 pt line and one or two of 11 pt; parts are indented 20 pt more |
| Notes list width | 400 fixed | Accessory view of What's New and update sheets |
| Notes bullet indent | 16 | From bullet to title and wrapped lines; sentence aligns with title |
| Notes item gap | 8 | Between list entries |

Window: 900 × 560 at first launch, minimum 480 × 300; size and position are remembered (`frameAutosaveName`). Each view remembers its own column widths and order, and its own sort; the selected view is remembered between launches.

| Column | Used by | Width | Alignment | First click sorts |
| --- | --- | --- | --- | --- |
| Name | All, CPU, Memory, Disk, Network, Energy | 280, min 120, absorbs window resizing | Left | A to Z |
| % CPU | All, CPU | 64 | Right | Highest first |
| CPU Time | CPU | 88 | Right | Highest first |
| Threads | CPU | 64 | Right | Highest first |
| Memory | All, Memory | 84 | Right | Highest first |
| Compressed Memory | Memory | 132 | Right | Highest first |
| Bytes Written | Disk | 100 | Right | Highest first |
| Bytes Read | Disk | 100 | Right | Highest first |
| Write/s | Disk | 84 | Right | Highest first |
| Read/s | Disk | 84 | Right | Highest first |
| Sent Bytes | Network | 88 | Right | Highest first |
| Received Bytes | Network | 110 | Right | Highest first |
| Sent/s | Network | 72 | Right | Highest first |
| Received/s | Network | 80 | Right | Highest first |
| Power | Energy | 80 | Right | Highest first |
| Preventing Sleep | Energy | 120 | Right | Yes first |
| Processes | All, CPU, Memory, Disk, Network, Energy | 72 | Right | Highest first |
| PID | All, CPU, Memory, Disk, Network, Energy | 64 | Right | Highest first |

In Spanish these columns are wider, because their titles are: CPU Time 104, Threads 92, Sent Bytes 98, Received/s 84, Preventing Sleep 160. A width the user has not changed follows the language; a changed one stays, even at the default of the other language (it is then saved half a point wider, to tell them apart). Tests in `src/app/cells.rs` and `src/app/window.rs` check that every title fits its column, that every Spanish table fits the default window, and that the bottom panels do not overlap at the minimum width, in both languages. The CPU view keeps its graph at the minimum width in both.

Corner radii, shadows and borders are whatever AppKit draws for the window, sheet, toolbar and search field. We add none but the graph point panel's corner and border.

## Components

### Window and toolbar

Titled, closable, miniaturizable, resizable window with a unified toolbar. Title "monirust", subtitle "All Processes by App". Toolbar, left to right: the quit button; when at least one visible process is abandoned, a second bordered button showing how many; a flexible space; the view selector (a single plain `NSToolbarItem` whose view is a system `NSSegmentedControl` with All, CPU, Memory, Disk, Network and Energy) centred in the window; a flexible space; the filter control, the Update Available item when one exists, and the search field. The selector is registered as the toolbar's centred item (`NSToolbar.centeredItemIdentifiers`, macOS 13+; the app falls back to the older single centred item on macOS 11 and 12), so it stays centred relative to the window instead of to the items beside it. It is sized so all six segments fit uncollapsed at the default 900 pt window width; when the toolbar is tight, items move into the overflow menu at the right, whose View submenu entries select and check the current view. Closing the window quits the app, so nothing keeps running in the background.

### Views

Six views of the same processes, chosen from the toolbar's segmented control, View › All / CPU / Memory / Disk / Network / Energy, or ⌘1 to ⌘6. The chosen view is remembered between launches, and each view remembers its own sort, column widths and order in the user defaults.

| View | Columns | Bottom panel |
| --- | --- | --- |
| All | Name, % CPU, Memory, Processes, PID | CPU split; memory; processes and apps; CPU and memory history graphs (both smaller, or the CPU graph alone if both do not fit) |
| CPU | Name, % CPU, CPU Time, Threads, Processes, PID | CPU split; threads; processes; CPU history graph |
| Memory | Name, Memory, Compressed Memory, Processes, PID | physical memory, memory used, cached files, swap used; memory pressure history graph |
| Disk | Name, Bytes Written, Bytes Read, Write/s, Read/s, Processes, PID | data read/s, data written/s, data read, data written; disk throughput history graph |
| Network | Name, Sent Bytes, Received Bytes, Sent/s, Received/s, Processes, PID | whole-machine data sent and received per second and in total; network rate history graph |
| Energy | Name, Power, Preventing Sleep, Processes, PID | readable processes and their summed power; on a Mac with a battery, its charge and remaining time; power history graph |

- Adding a view is adding its columns, any panels and history graphs it needs and one entry in `VIEWS`; the existing views do not change.
- Switching views keeps the selection, expanded groups, scroll position and search. The outline's columns and sort descriptor are replaced in place, never reloaded. Switching views starts the view's graphs empty.
- Each view reads only the figures it shows: All reads exactly today's per-process and machine CPU and memory figures (plus the memory pressure level sampled with the memory figures); CPU adds CPU Time, Threads and the machine thread count; Memory adds Compressed Memory and the machine memory figures, with memory pressure only while shown; Disk adds per-process disk bytes and rates and the machine block-storage figures, with the disk counters read only while shown; Network reads per-process network counters and whole-machine interface counters, and no other view reads network counters; Energy reads the per-process energy counter, the list of power assertions and the battery, and no other view asks for any of them.
- Group rows sum the readable members for every figure shown, as before; the sorting and displayed totals count only the members the visibility options leave in and ignore the search text.
- Swap is a whole-machine figure in the Memory panel; macOS does not publish it per process.
- Compressed Memory is per process where macOS lets monirust read it (through a task name port), and "—" elsewhere. If it cannot be read for any process, the column is left out.
- Disk figures are per process where the kernel discloses them through `proc_pid_rusage`: Bytes Written and Bytes Read are cumulative since the process started, and Write/s and Read/s are deltas of those counters over the sample interval. Machine Data Read and Data Written since boot are the sum of IOKit `IOBlockStorageDriver` statistics (`Bytes (Read)` and `Bytes (Write)`), and Data Read/s and Data Written/s are deltas over the sample interval. Like CPU rates, the first sample after launch, a pause or a view that did not read those counters is only a baseline: rates show "—" instead of an average over the gap, while cumulative byte totals remain current. Figures IOKit or the kernel does not disclose show "—", each in secondary text even when other lines of the panel have figures.
- Network per-process figures come from Apple's private `NetworkStatistics.framework`, the one Activity Monitor and `nettop` use, loaded at runtime with `dlopen`/`dlsym`. Every function and key is resolved before any call; if the framework or any symbol is missing, nothing is called and the per-process columns show "—" while the machine figures stay visible. The manager is created only while the Network view is shown and the window is visible, and torn down when the user leaves the view or the window is hidden; its callbacks check a dead flag and are drained before teardown. A query waits at most 250 ms on the main thread; after a timeout the manager is dropped and recreation is skipped for five refreshes (~10 s) while per-process figures show "—", so a stalled framework cannot freeze the UI on every tick. Traffic is attributed by PID and process identity so a reused PID is never credited with another process's bytes; closed connections seen while the view is open stay in the process's total. An unprivileged manager reports only the current user's sockets: a PID absent from the snapshot reads as 0 only when the process belongs to the current user (it simply has no connections); another user's process stays "—" and counts as unreadable in the group tooltip, like the other views. Machine totals come from the public `net.link.generic` MIB (`ifmibdata`, whose 64-bit `if_data64` counters do not wrap at 4 GB like `getifaddrs`'s 32-bit `if_data`), excluding loopback.
- Power is a process's average over the last interval, in watts: the change in the kernel's cumulative energy counter (`ri_energy_nj` from `proc_pid_rusage`, flavor `RUSAGE_INFO_V6`) divided by the time elapsed. It is real processor energy, not Activity Monitor's Energy Impact, a private score that cannot be reproduced. It shows "—" for other users' processes, and wherever the counter reads zero: Intel Macs do not count energy per process, so zero there means unknown, not 0 W. A macOS that does not know the V6 flavor is read through V4, so every other figure keeps working.
- Power sorts by the figure shown, to a hundredth of a watt, and ties keep name order. Most processes draw a few milliwatts, and sorting them by what the table rounds away would shuffle rows that read the same.
- Preventing Sleep is Yes or No, from one `IOPMCopyAssertionsByProcess` call per sample (public IOKit): Yes when the process owns an active assertion that keeps the system awake, by the owning PID `pmset -g assertions` lists. The types that count are `PreventUserIdleSystemSleep`, `PreventUserIdleDisplaySleep`, `PreventSystemSleep`, `NetworkClientActive`, the two older names `NoIdleSleepAssertion` and `NoDisplaySleepAssertion`, and `InternalPreventSleep` and `DenySystemSleep`, which are not in Apple's public header but which `pmset -g` counts as preventing sleep. Display assertions count because Apple documents that the system cannot go into idle sleep while the display is kept on. A group says Yes if any visible member does. macOS answers for every user's processes, so rows whose Power is "—" still say Yes or No; the column is "—" only if the call fails.
- The first Energy sample at launch, after a pause or view switch, or for a new process or a reused PID is a baseline: Power shows "—" until the next sample.
- The first Disk or Network sample at launch, after a pause or view switch, or for a new process is a baseline: totals show, rates show "—" and the graph records a gap; the next full interval measures the rate.

### Process outline

`NSOutlineView`, full-width style, alternating rows, single selection, view-based cells (`NSTableCellView` with a text field, plus an image view in the name column). Its columns depend on the view (see Views).

- **Group row:** disclosure triangle, icon, name, summed % CPU, CPU Time, Threads, Memory, Compressed Memory, Bytes Written, Bytes Read, Write/s, Read/s, Sent Bytes, Received Bytes, Sent/s, Received/s, Power, Preventing Sleep, process count. PID is blank.
- **Project row:** only inside an app group, between it and its processes: disclosure triangle, folder icon, repository name (`api (acme)` when two in the app share it), and the same figures and process count as a group row, over its visible members. PID is blank. Its tooltip is the folder. Projects come before the app's loose processes, in every view: each of the two blocks is sorted by the selected column, and reversing the sort reverses the blocks inside, never their order. It starts collapsed. The app's own main process is never inside one, and programs outside any app have none.
- **Area row:** the project row of the macOS group, one per area of `src/known.rs` that has processes: an icon of its own, the area's name in the window's language, and the figures, order, expansion, search and selection of a project row. Every macOS process is in one: its entry's or, without one, that of the kind of extension its bundle declares; the rest are in "Other", so the areas add up to the group. "Other" is a remainder, so it is the last row whatever the sort column and direction. It is not a project: no folder, repository, branch, web search or Quit, and its processes are not folded under the one that started them. Its only tooltip is the note about undisclosed figures.
- **Container rows:** only inside OrbStack's group, in place of the row of the process that runs its virtual machine, and only once its engine has answered. A **project row** for each Compose project, with the folder icon, named `repository — branch`, or `repository — folder` with a detached `HEAD`; the Compose name when the folder is gone, guarded or in no repository. Projects that would have the same name add in parentheses the shortest thing that tells them all apart: the Compose name, the last part of the folder, the whole folder, or the Compose name and the folder. They never share a row. It starts collapsed. A **container row** has the name of its service, or its own when the project has several of that service or there is no project. Both show % CPU and Memory; a project counts its containers under Processes; the figures nobody asks for are "—", never 0, and PID is blank. Projects come first and loose containers after them, each block sorted by the selected column; then OrbStack's other processes.
- **Virtual machine row:** "Linux virtual machine (the rest)", the last of OrbStack's group whatever the sort. Its figures are those of the process less the containers', and "—" if one of them is unknown or they add up to more: never negative. The group's total stays the one macOS gives. If the engine does not answer, the process has its usual row back.
- **Process row:** indented under its group or project, no icon, name (see Process names), its own % CPU, CPU Time, Threads, Memory, Compressed Memory, Bytes Written, Bytes Read, Write/s, Read/s, Sent Bytes, Received Bytes, Sent/s, Received/s, Power, Preventing Sleep and PID. Process count is blank. A process left behind by a closed app appends ` — Abandoned` to its name in the same style, and carries the reason as its tooltip instead of its executable path.
- **Process row that holds others:** only inside a project. The outermost process that others of the same app and project come from holds all of them, one level deep, whatever started each. It has a disclosure triangle, starts closed and shows the total of its own figures and theirs, open or closed, with the process count and the rules for "—" of a group row; it sorts by that total. It keeps its PID, name and tooltip, and is still one process: Get Info, Search the Web and Quit act on it alone. A shell whose row names no script holds nothing, so a terminal tab does not hide the tool started from it, but is held itself when another process started it. A parent counts only while it runs and is the one that started the process, not another that got its PID; when it exits, its processes get rows of their own. When Hide Apple Apps hides the process that holds others, they get rows of their own too.
- **Branch:** when an app has processes of a project in more than one worktree, each process row in it appends the branch checked out where it works: `node — fix/login`, before ` — Abandoned`. A detached `HEAD` shows its short commit, 7 characters. A held process shows it only when it differs from the row that holds it. Nothing is appended when the branch cannot be read, or not without looking into a guarded folder. It is read again about every ten seconds, once per worktree.
- **Process names:** the executable's file name, unless it says little. An executable named only after a version shows its `argv[0]` (`claude`), only if that is a plain word or an absolute path without spaces; node, python, ruby, perl, sh, bash and zsh show the file name of the script when it is their very first argument (`e2e-server.mjs`), or a known tool with one of its own known subcommands (`playwright test`); a known Chromium `--type=` adds its role in parentheses (`chrome-headless-shell (GPU)`). Never copy an argument: it can be a secret. Options are never interpreted: with one before the script, as with a rewritten title, inline code or any other doubt, the row shows the executable's name. bun and deno keep their own name, since their first argument may not be what they run. A Chromium role is not added to a name that already ends in parentheses. The table, the confirmation sheets and Get Info show this name; the tooltip keeps the executable path.
- **Undisclosed figures:** "—" in secondary text. A group whose members are only partly readable shows the sum of the readable ones; its name carries a tooltip saying how many were left out. A process name carries its executable path as a tooltip, after the sentence that says what it does for a macOS process with an entry, or what its kind of extension does. The tooltip never reads the system manual.
- **Updates:** rows are removed, moved and inserted, never reloaded, so selection, expanded groups and scroll position survive every refresh and every re-sort, also when a process moves to another project or under another process, or starts or stops holding others. If the selected process moves into a closed row, that row is selected in its place; it is not opened. A search or hide option that hides the selected process still clears the selection. Only the text of loaded rows whose rounded figures changed is rewritten.

### Search

`NSSearchToolbarItem`, placeholder "Search", filters as the user types. Matching is case-insensitive on group, project, area and process names, the branch of a process when its project shows them, and on a process's executable name when the row shows another; a number also matches that PID. A group whose own name matches shows all its processes; a group shown only for some of its processes shows just those, and is expanded while the search lasts. A project whose name matches shows all its processes, and one that holds a match is expanded in the same way, as is a process row that holds one; a process that matches itself shows all it holds, without opening; rows the user had already opened stay open afterwards. ⌘F focuses the field; Escape clears it.

### Filters

Two independent options, each remembered in `NSUserDefaults`:

- **Hide macOS Processes** hides the **macOS** group.
- **Hide Apple Apps** hides every app group whose bundle signature is Apple's, wherever it is installed, and inside such a group only the processes whose own executable signature is Apple's. Processes signed by another developer or unsigned stay, and the group stays visible while any remain, with its figures and process count over the visible members; it is hidden only when no member remains. It never hides an app signed by another developer or an unsigned one.

Both sit in the View menu with a checkmark and in the toolbar's filter control (`NSMenuToolbarItem`; SF Symbol `line.horizontal.3.decrease.circle`, filled when either option is on, with a tooltip naming what is hidden). Hidden rows stay hidden during a search; sorting, expansion and selection otherwise behave as before. Signatures are read once per bundle and executable path and cached; each refresh drops paths no longer in use. A signature only decides whether the option applies: the table never waits on it when the option is off. Toggling an option while the window cannot be seen only stores it; the window refreshes when visible again.

### Quit button and command

SF Symbol `xmark.octagon`, label "Quit". Also View › Quit Process… (⌥⌘Q) and the row's context menu. Enabled only when the selected row is a process of the current user, or a group or project with at least one such process. The **macOS** group can never be quit as a whole, nor an area of it: it contains `loginwindow`, and quitting it would log the user out.

### Quit and Reopen

View › Quit and Reopen…, below Quit Process…, and the same place in the row's context menu; no shortcut and no toolbar button. Like the Quit command it keeps its title and is disabled where it does not apply. Enabled only on an app row whose bundle exists (in a folder macOS guards or on another volume the disk is not read, and opening it reports a missing one) and which has exactly one main process, of the current user, that is a regular app (one with a Dock icon). Any other app could only be stopped with a signal, which would not let it ask about unsaved changes. Never on a process, a project, the **macOS** group, monirust itself, Finder or anything else under `/System/Library/`, an app that launchd runs as one of its own jobs (it may start it again), an app running from an App Translocation path, or an app open several times, as the row does not say which copy is meant.

- **Confirmation:** `NSAlert` sheet, warning style: `Quit “Safari” and open it again?`. Buttons: **Quit and Reopen** (default, Return), **Cancel** (Escape). There is no Force Quit here, nor in anything that follows. The body says that the app can ask about unsaved changes and what happens if it stays open.
- **Wait:** only the main process is asked to quit, after its identity is checked again. monirust looks four times a second whether that same process is still there, and for at most 30 seconds, counting time asleep: enough to shut down a large app or answer a question, and short enough that the app coming back is no surprise. The window stays usable. Meanwhile Quit and Reopen and Language are disabled.
- **Opening:** through Launch Services, at the bundle path the app was running from, checked again at that moment. If the app is already open again, nothing is opened.
- **Not reopened:** a sheet titled `“Safari” was not reopened` says why: it did not quit in time, it could not be asked, it quit too late, its bundle is gone, or macOS could not open it (with its reason). If another sheet is open, this one follows it. In every case the reopen is dropped for good.
- **Cancelling:** quitting the app with the Quit command during the wait drops the reopen, as the latest order wins. If the app has quit and come back by the time Quit is clicked, the new copy is left open and a sheet says so. Quitting monirust drops the reopen too, since nothing of it stays running; an update of monirust does not start during the wait, and a sheet says why.

### Stop Containers

View › Stop Container… or Stop Containers…, and the same in the context menu, only present on a container or its project. There is no shortcut and no toolbar button, and Quit, Quit and Reopen and Search the Web are disabled on these rows.

- **Confirmation:** `NSAlert` sheet, warning style: `Stop “postgres” of “storefront — fix/login”?`, `Stop the container “mailbox”?` for one with no project, or `Stop the 4 containers of “storefront — fix/login”?`, with a scrollable list of their names. A container that would read the same as another one shown adds the engine's own name, which is unique: `db (shop-db-1)`. The body says that nothing is deleted and that they can be started again. Buttons: **Stop** (default, Return), **Cancel** (Escape). There is no Force Quit.
- **Stopping:** the list is asked for again, and only a container known to be running since the same moment is stopped: one that is gone, has started since, or does not say when it started is left alone. The rest get the engine's normal stop, by their full id, with the time it gives them to finish. The window stays usable, and another stop waits until this one ends. Meanwhile Language is disabled, an update does not start and a sheet says why, as while an app is quitting to be opened again. Quitting monirust, or closing its window, asks first: **Wait** (default) or **Quit Now**, which holds for that stop alone. When the stop ends the question closes by itself, and the result follows.
- **Result:** always a sheet, with the project and a line for each container: stopped, was no longer running, left running because it started again or may have, refused by OrbStack, not known because OrbStack could not be asked, or no answer yet. It never says that one is running without having seen it.

### Search the Web command

View › Search the Web for “name” (⇧⌘G), next to Get Info in the row's context menu, and the information sheet's **Search the Web** button. Opens the default browser on a Google search for `"<name>" macOS process`: the executable name of a process row, even when the row shows the script it runs or a branch, whose names can be private, the app name of a group row. Only the name leaves the machine. Disabled, titled "Search the Web", when nothing is selected or the row is the **macOS** group, an area of it, or a project, whose name can be private.

### Clean Up

View › Clean Up…, and a toolbar button that appears only while some visible process is abandoned and shows the count next to SF Symbol `xmark.octagon.fill`; processes hidden by the Hide options are neither counted nor listed as abandoned. Both open the clean-up sheet; the button never counts what is only unknown, heavy or set to start by itself. The menu command works with nothing abandoned too. Both are disabled while a sheet is attached or a clean-up is still quitting what was ticked.

The process row's context menu offers **Never Mark as Abandoned** with a checkmark when the choice is on; clicking it again undoes it. The choice is stored in `NSUserDefaults` by executable path and arguments.

### Confirmation sheet

`NSAlert` as a window sheet, warning style. Buttons, in order: **Quit** (default, Return), **Force Quit**, **Cancel** (Escape).

- Title: `Quit “Safari” and its 12 processes?` or `Quit “node” (PID 4242)?`
- Body: what Quit does (asks the app or process to close as it normally would), what Force Quit does (stops it at once, unsaved changes are lost), and how many processes belong to another user and will keep running. A group row stands for the whole app: quitting it also quits members that Hide Apple Apps keeps out of the table, and the body says how many.
- A process row that holds others: the title names that process alone, and the body says that only it is quit and how many started from it are not.
- A project row: `Quit “storefront” and its 5 processes?`, a scrollable list of `name (PID n)` with every process in it, held or not, and a body that says the app itself keeps running. Each process is signalled on its own after its identity is checked again, and the app's main process never is.
- If some processes refuse for lack of rights, a second sheet says how many and why.

### Information sheet

A sheet attached to the main window (never a separate window), opened by ⌘I, a double click, or **Get Info** in the View menu and the row's context menu. Only one sheet is presented at a time: Get Info, the Quit commands and Help › What's New are disabled while any sheet is attached. A double click on a group's disclosure triangle still expands or collapses it.

Three sections of selectable label/value rows, plus an action row:

1. **Identity and Origin:** process rows show name, PID, app, parent process, responsible process, user, executable path, arguments, start time and running time; group rows show name and bundle path; project rows show name, app and folder. A process in a project also shows it, and its branch when the project shows them. A process of the macOS group shows its area instead, and after its name **What It Does**: our sentence (its own or that of its kind of extension) or, without one, "Reading the system manual…" until its page is read, then the manual's words, quoted, with the name of the page and, in Spanish, a note that they are in English; "Not known" when there is no page or it says nothing. The sheet grows for them and the fields stay where they were on screen. An area shows name and app.
2. **Signature and Provenance:** who signed the executable (Apple, Developer ID or App Store with name and team, ad hoc, unsigned), bundle identifier and version. Group rows describe their `.app` bundle; project rows have no such section.
3. **Usage:** process rows show % CPU, CPU time, memory and threads; one that holds others when the sheet opens has two labelled sections, its own figures and the total with what it started; group rows show process count and summed % CPU, CPU time and memory over the members the table shows, naming any members the hide option leaves out (Hide Apple Apps, or Hide macOS Processes for the macOS group). Figures update on every sample while the sheet is open, in the same format and semantic colours as the table, in every view: while the sheet is open the sample fills the sheet's usage figures from the usage read the views already take, and reads `sys::threads` only for the sheet's process when the current view does not read thread counts.

A container's sheet shows only name, image, project, folder and state, and that of its project its name, its Compose name and its folder, with **Copy** and **Close**. The state shows "—" while OrbStack does not answer. The virtual machine row has no sheet.

The action row has **Show in Finder**, **Search the Web**, **Copy** (every field as text), **Quit…** (opens the standard confirmation sheet) and **Close** (Escape), in that order. **Search the Web** opens the default browser for the same name as View › Search the Web (the executable name of a process, the app name of a group) and leaves the sheet open; like the command, it is absent on the **macOS** group, which is no app to search for, on its areas, and on a project. On the main window the table keeps refreshing behind the sheet; the usage fields come from the read every view already takes (only the open process's thread count is read on demand when the view does not show threads), so nothing extra is read for other processes. Values macOS does not disclose for the current user show "—" in secondary text. If the process or app exits while the sheet is open, a line under the title says so, live updates stop and the last values stay readable. A sheet stays at most 560 pt tall; longer values such as a long command line scroll inside it.

### What's New sheet

`NSAlert` as an informational window sheet, with one **OK** button (default, Return). Title: `What's New in monirust <version>`. The informative text is empty; the body is a non-editable, selectable `NSTextView` accessory view 400 pt wide, its height fitting the content and scrolling only when taller than 60% of the window height. Each note is one list entry: a typographic `•` in `secondaryLabelColor`, the short title in semibold system font, and its sentence in regular system font in `secondaryLabelColor` on the line below, aligned with the title at a 16 pt hanging indent and wrapped the same way, with 8 pt between entries. Generic Markdown release bodies use the same list: `#`/`##` headings become semibold section labels, `*`/`-` bullets keep `**bold**` and clickable `[text](url)` or bare links, and auto-generated GitHub `by @user in <url>` fragments are dropped cleanly; `**Full Changelog**: <url>` becomes a "Full Changelog" link. All colours are semantic, so light, dark and Increase Contrast follow the system. It appears once on the first launch of a new version, and at any time from Help › What's New. A first-ever install records the version without showing the sheet; an install with no stored last version but with a trace of an older install (the window frame or table autosave keys 0.1.0 left in `NSUserDefaults`) is treated as an update. The last version that ran is kept in `NSUserDefaults` and only moves forward, so a downgrade does not show the sheet again. Nothing is fetched from the network.

### Clean-up sheet

A sheet of the main window, 640 × 500 pt: title **Clean Up**, a segmented control with **Leftovers**, **Unknown** and **Startup** and how many rows each has, a text that says what the section is, a list, and **Quit Ticked** (default, Return) and **Done** (Escape) at the bottom right with the number ticked at the left. Startup has no Quit Ticked and no count. It opens at once with the abandoned processes. Each list is read once, off the main thread, never on a sample: a small spinner turns while one is being read, and one that is slow or fails says so in its place without holding back the others.

It is written for a person who does not know what a process or a launch agent is. A row has the name the table shows, or one the user knows, and one plain line; no PID, path, label, team identifier or word such as "signed ad hoc". Those are in the details, opened by the `info.circle` button or ⌘I, as selectable text, and in the tooltip. Program arguments are in neither, as they can hold a password; Get Info has them.

- **Leftovers:** the abandoned processes, then what `monirust-cli candidates` finds, one row for each process. A checkbox titled `name — memory`; below, the first of its reasons in plain words. Only the abandoned start ticked, and a second line in their rows says that they are forced to quit if they do not close, and lose unsaved changes.
- **Unknown:** what `monirust-cli unknown` finds, in the same rows, all unticked. A process that is in both lists is ticked in both; if it is abandoned, its row says so in both.
- **What cannot be quit** has its checkbox disabled and says why in place of the reason.
- **Being listed proves nothing,** and the text above both lists says so.
- **Quit Ticked** acts only on the section on screen: the count beside it is of that section, and it is disabled at zero. It closes the sheet and checks each ticked process again, by the rules of `monirust-cli quit`. It sends SIGTERM, and after three seconds SIGKILL only to the abandoned ones still alive. A result sheet has one line for each process. Nothing else is ever signalled.
- **Startup:** what `monirust-cli launch-items --all` lists, in two blocks. **Yours** has a small `NSSwitch` in each row. **Installed for the whole Mac** has no control, and its header says why, once.
  - Items signed by one developer (same team identifier) are one row that opens to show its parts. Its name is that of the only app the developer has in `/Applications` (one level of folders included), with `By <developer>` below, or else the developer's. A group of one does not open. The items of macOS are the last row; who signed each is read only when the user opens it, as there are hundreds.
  - Any other item is on its own: the outermost `.app` that holds its program, or the file name of the program.
  - A shell, interpreter or other launcher says nothing about who wrote the item: it is named after the last word of its label and reads "Script; its author cannot be verified". An item that opens an app through `/usr/bin/open` belongs to that app if the app's own signature is valid. A label never joins an item to a developer: anyone can choose one.
  - Below the name: "On · running now", "On · not running now", "Off", "Partly on". A group for the whole Mac shows only who made it and how many parts it has. A third line appears only for a warning, in plain words. "Its program is no longer on this Mac" needs the disk to have said so; where it cannot be looked at without a macOS prompt, also through a link in any of its folders, nothing is claimed. Neither is anything that is running ever said to do nothing.
  - A switch asks first, with what will change, that it lasts after a restart and, to turn on, that it may start at once; it goes back if the user cancels or it fails. Nothing changes if the file is no longer the one listed. The list is read again after a change, a sheet says so if the item shown is not the one that changed, and what is still stopping is looked at again every few seconds. Changes go through `launch_control`, as in the command line, which refuses what is not the user's own and labels that `launchctl` could take for another item; such a row has no switch and says why. No file is changed or deleted.
- **Keyboard:** ↑ ↓ choose a row; Space ticks it, presses its switch, or opens it when it has none; ← → open and close a row of Startup, and otherwise go to another section; ⌘I shows the details.

### Update notice and sheet

When a stable release newer than the running version exists, a discreet **Update Available** item (`arrow.down.circle`, label and tooltip "Update Available") appears in the toolbar next to the search field. Clicking it opens an informational sheet: message "monirust {version} is available", its informative text empty, and the release's notes rendered through the same `whats_new::notes_view` list used by What's New (generic Markdown: `#`/`##` headings as semibold section labels, `*`/`-` bullets, `**bold**` spans, clickable links, and GitHub's auto-generated `by @user in <url>` fragments dropped cleanly; `**Full Changelog**: <url>` becomes a link). An empty release body says "A new version is ready to download." Buttons are **Update** (default) and **Not Now**.

Clicking **Update** replaces the sheet with a small sheet showing a spinning progress indicator and "Updating monirust to {version}" while `/usr/bin/curl` downloads the release's `monirust.zip` and `monirust.zip.sha256`, the SHA-256 is verified, the app is unpacked with `ditto` and the installed bundle is swapped. On any failure the progress sheet closes and a warning sheet says what went wrong; the installed app is left untouched. If the app is not running from a writable `.app` bundle, such as under `cargo run`, the sheet has a single **OK** button and the same notes list is stacked above the install command in a selectable monospaced field (400 pt wide, 12 pt apart, the list scrolling sooner so the combined accessory stays within about 60% of the window height) instead of **Update**.

### Summary bar

The bottom panel below the table belongs to the view. Figure panels keep their labels in secondary text on the left and figures aligned right; history graphs sit to their right. With a graph shown, the figure panels are packed from the left with 12-point gaps and the graphs share the rest of the width; when no graph fits, the figures keep the old spread across the bar (one panel centred, three spread left, centre and right):

1. **All:** CPU (System, User, Idle, as percentages of the whole machine over the last interval); Memory (Physical Memory, Memory Used, Cached Files, Swap Used, computed as Activity Monitor does); Counts (Processes, Apps); CPU and memory history graphs.
2. **CPU:** CPU split; Threads (running on the whole machine); Processes; CPU history graph.
3. **Memory:** Physical Memory, Memory Used, Cached Files, Swap Used; memory pressure history graph.
4. **Disk:** Data Read/s, Data Written/s, Data Read and Data Written (bytes since boot); disk throughput history graph.
5. **Network:** Sent/s, Received/s, Data Sent and Data Received (whole-machine totals since boot on non-loopback interfaces); network rate history graph.
6. **Energy:** Readable Processes (`415 of 588`: those whose energy macOS discloses, out of all) and Their Power, the sum of their averages; then, only on a Mac with an internal battery, Battery Charge and a line that follows its state; power history graph. A desktop has no battery lines at all, rather than "—". Like the other machine figures, the sum ignores the search and the hide options.

The battery comes from the public IOPowerSources API, read once per sample:

| State | Last line |
| --- | --- |
| Running on the battery | Time Remaining: `3:12` |
| Charging | Time Until Full: `1:05` |
| Either, while macOS still works out the estimate | the same label: `Calculating…` |
| Connected to power, not charging | Battery Status: `Not Charging` |
| Connected to power, full | Battery Status: `Fully Charged` |

### History graphs

Each view lists its graphs, in priority order, in `View::graphs`; they are drawn to the right of the figure panels:

- **CPU graph:** CPU load over time, 0–100 % of the machine on a fixed scale, with user (`systemBlueColor`) stacked below system (`systemRedColor`).
- **Memory graph:** memory pressure over time, the share of memory the system reports as under pressure (`100 - kern.memorystatus_level`, the free percentage `memory_pressure` reports), filled from the bottom on a fixed 0–100 scale. Each sample has the colour of the system's pressure level at that sample, from `kern.memorystatus_vm_pressure_level` sampled with the memory figures: green normal, orange warning, red critical. If `kern.memorystatus_level` is unavailable the sample is a gap rather than zero.
- **Disk graph:** block-storage throughput over time, bytes read per second (`systemBlueColor`) stacked below bytes written per second (`systemOrangeColor`), auto-scaled to the peak of the visible history with a floor of 1 MB/s (`PeakOfHistory { floor: 1 MiB/s }`) and labelled at the top-left with the rate formatter (e.g. `1.0 MB/s` at idle or the peak while active). A source without a fresh full-interval rate is a gap.
- **Network graph:** whole-machine bytes sent (`systemOrangeColor`) and received (`systemBlueColor`) per second over time, overlaid from the bottom on `PeakOfHistory { floor: 1024 B/s }`, so idle rates do not fill the height and the peak label reads in B/s, KB/s, MB/s or GB/s. A sample without a fresh full interval (the first after a view switch, or a failed counter read) is a gap.
- **Power graph:** summed power of the processes whose energy macOS discloses, over time (`systemGreenColor`), on `PeakOfHistory { floor: 1 W }`. It is never the whole machine's power, which macOS does not publish without root, so its label says so: `5.21 W, readable processes only`. A baseline sample is a gap.
- **All:** both graphs, sharing the available width; if both do not fit, only the CPU graph; when even one does not fit beside the three figure panels, no graph is shown. CPU, Memory, Disk, Network and Energy each show their one graph.
- **Component:** one `NSView` subclass (`src/app/graph.rs`) drawing with `NSBezierPath` from a fixed-size ring buffer (`src/history.rs`). It is generic over the number of series, stacked or overlaid drawing, one semantic colour per series, an optional per-sample palette, a unit formatter, and the vertical scale: `Fixed(max)` or `PeakOfHistory { floor }` (auto-scaled to the highest value in the visible history, the stacked sum or the largest overlaid series, but never below `floor` so a few hundred bytes per second at idle do not fill the height), so Disk and Network rates can reuse it. Readings store raw values in the scale's units plus an optional gap ("no value") that does not affect auto-scaling. A series is a continuous filled area between the baseline and the points: the part before the first sample is a flat zero baseline from the left edge and rises to the first value with the normal slope between samples (never a vertical cliff), including after the history clears on a view switch; a gap keeps its place on the time axis and is bridged by linear interpolation between the neighbouring valid samples; the newest sample's value is held to the right edge, so a gap at the newest end holds the last value. A `PeakOfHistory` graph labels the top of its scale at the top-left with its unit formatter in small secondary text (for example `1.2 MB/s`); fixed-scale graphs such as CPU % and memory pressure show no label. The buffer keeps one sample per point of graph width; the newest sample is at the right edge and the graph scrolls one point per sample. The graph area is always filled with `quaternaryLabelColor` and outlined with a 1-point `separatorColor` border before the series, so an empty or near-zero graph is still visible. The figure panels and graphs are laid out with frames in `src/app/window.rs`.
- **Freshness:** each graph kind checks its own source in `Summary::fresh` when building a reading; when that source has no new full interval (the first sample after a view switch, a kept-rate switch sample, or a missed tick) the reading is a gap rather than a stale value or zero. `system_cpu` covers machine CPU shares, `system_memory` memory figures, `system_disk` the disk rates, `system_network` the network rates and `system_power` the summed power, each set only when computed over a fresh full interval. Every graph of the view receives one reading on every timer tick, so a stale CPU tick keeps its column and is bridged in place, and the CPU and memory graphs stay column-aligned in All. Disk and network rates follow the same rule: the first sample after switching views only sets the baseline and records a gap.
- **Implementation map:** `src/history.rs` holds the ring buffer, `Scale` (`Fixed`, `PeakOfHistory { floor }`), `GraphSpec` (series, inks, scale, `UnitFormatter`) and `scale_label`; a new graph adds a `GraphKind` variant with `spec`, `reading` and `needs`, and formats its scale top with `format::rate` or another `UnitFormatter`. `src/nstat.rs` holds all of the private `NetworkStatistics.framework` loading and callbacks (the one private API added for the Network view), and `src/sys.rs` reads the machine-wide `if_data64` counters and the IOKit block-storage statistics.
- **Refresh:** one point per timer sample (every 2 s) and at most one `setNeedsDisplay:` per sample, only while the window can be seen (see below for the rest of the time); the initial fill, resume, hide toggles, view switch and delayed refreshes update the figures without adding a point. Nothing is drawn while the window is hidden, minimised or covered. The history is kept when the window becomes visible again, brought up to that moment by one last hidden sample and shown with one redraw. It starts empty after a view switch, and a graph hidden for lack of width starts empty when it returns.
- **While the window cannot be seen:** (by `occlusionState`, so also when unhidden behind another window) the 2 s timer is replaced by one every 10 s with 5 s of tolerance (never two timers), which reads only the counters behind the current view's graphs (`View::graph_needs`) against its own baselines, so the per-process baselines are untouched and nothing spikes on resume. It never goes through `Monitor::refresh`, touches the table, draws or starts the NetworkStatistics manager. The Energy graph is the one that has to list processes, to read each one's energy counter: a reused pid is told apart by its start time, a process started in between counts from zero and one that exited is left out. An exited process takes its counter with it, so a hidden sample loses up to 10 to 15 s of its energy, where a visible one loses at most 2 s, and never sees one that starts and exits between samples: with many short-lived processes, such as a build, the graph can step at the boundary between visible and hidden time without a change in the load. Switching view while hidden starts that view's graphs from a new baseline.
- **Time axis:** `Timeline` turns real elapsed time into points of 2 s, for hidden and visible samples alike, carrying the rounding, so a delayed tick neither compresses the axis nor adds a spike (rates divide by the real awake time). The points between two hidden samples are gaps, bridged like any other. Time asleep is never an average across the sleep. `GraphSpec::asleep` says how it shows: the zero baseline for CPU, disk, network and power, with the first figure after it held since the wake, and a gap for memory pressure, a level that sleep does not take to zero. Leading gaps in a full buffer hold the first value back to the left edge; the zero baseline there means no history yet, so it is only for a buffer that is not full. A fill never exceeds the buffer.
- **Points:** pointing at a graph draws a thin dashed vertical line on the point under the pointer and shows a panel beside it (`src/app/graph_panel.rs`), on its other side near the edge, and above the graph where a narrow window leaves no room on either. It says the time and the value, up to three apps with their figures, largest first, and a note in secondary text.
  - The apps are the top rows of the table (groups), with their names and sums: projects, areas of macOS and containers count in theirs. Neither the search nor the hide options change them, as the graph is of the whole Mac. An app whose figure would read as zero is left out. Disk and network figures add both ways up.
  - The note says that only what macOS discloses is counted; for CPU, that 100 % is one core; and for memory pressure, whose value is in words, that the largest apps are not necessarily the cause. "None used any" and "macOS disclosed none" are different notes.
  - A point recorded with the window out of sight has its value and says that its apps were not saved. One asleep, not measured, or filled in between two readings has "—" for a value and says which it is.
  - **Keyboard:** Tab goes from the table to the graphs; the newest point is picked first, the arrows move along, and Escape or losing the focus closes the panel. A click never takes the focus from the table. VoiceOver finds an adjustable element whose value is the text of the panel.
  - **Cost:** the apps are picked in one pass over the groups that the refresh has just read, their names are shared with those groups, and they live in the same slot of the ring buffer as the sample. The hidden sampler adds nothing. The panel exists only while a point is picked; with the pointer elsewhere, or moving within one point, nothing is drawn.

In every view that shows a process count (All's Counts panel and CPU's Processes panel), while a filter hides rows an indented **Hidden:** line appears under the count it belongs to; All's Apps line gains one when whole app groups are hidden. Hidden processes include Apple-signed members hidden inside an otherwise visible Apple app group; Hidden apps counts only app groups hidden entirely. The panels keep their labels and figures top-aligned as lines are added. The whole-machine figures stay as they are; the counts still total every row.

### Menu bar

monirust (About, Check for Updates…, Check for Updates Automatically, Language (System Default, English, Español), Services, Hide, Hide Others, Show All, Quit), Edit (Undo, Redo, Cut, Copy, Paste, Select All, Find), View (All, CPU, Memory, Disk, Network, Energy with ⌘1 to ⌘6; separator; Hide macOS Processes, Hide Apple Apps; separator; Get Info (⌘I); Search the Web for “name” (⇧⌘G); separator; Quit Process… (⌥⌘Q); Quit and Reopen…; Stop Containers…, only on a row about containers; Clean Up…), Window (Minimize, Zoom, Bring All to Front), Help (What's New). Standard key equivalents throughout; the current view is checked in the View menu, and the two hide options are checked while on.

**Language** checks what is in force: System Default, or the language monirust would use for whatever `AppleLanguages` holds in its own defaults, which is also where System Settings writes its per-app choice (`es-ES` checks Español; a language we do not have checks the one shown instead, English). Choosing a language writes that key and System Default removes it. AppKit reads the key only at launch, so a change applies when monirust opens again: if the language would differ from the one on screen, a sheet offers **Reopen Now** (default) and **Later**. Reopening starts the new copy the way an update does, and the old one quits when the new one has started; the view, its sort and its columns are saved first. Outside an app bundle the sheet only says when the change applies. The submenu is disabled while a sheet is attached, a clean-up is quitting what was ticked, containers are being stopped or an app is quitting to be opened again.

## Do and don't

### Do

- Use semantic system colours and system fonts only; let AppKit handle appearance, contrast and selection.
- Put figures in monospaced digits, aligned right, rounded to what is shown.
- Show "—" when macOS does not disclose a figure; never show 0 for unknown.
- Keep the user's place: selection, expanded groups and scroll position survive refreshes and view switches.
- Name things as Activity Monitor does (% CPU, CPU Time, Memory, Compressed Memory, Threads, Preventing Sleep, Processes, PID, Quit, Force Quit) so nothing needs learning.
- Decide whether an app is Apple's from its code signature, not from where it is installed.
- Decide from the path alone, before any disk access, whether a working folder may be looked into; keep the answer for about a minute.
- Confirm before quitting anything, and say plainly what Force Quit loses.
- Stop full sampling whenever the window cannot be seen, and read only the counters behind the current view's graphs, on the slow timer.
- Read only the figures the visible view or an open information sheet shows.
- Check GitHub for a newer release only at launch (at most once a day) or from Check for Updates…, and download only after Update is clicked.
- Ask OrbStack's engine only while its row is open and the window can be seen, off the main thread, one reading at a time and with a time limit. Ask once per refresh, and show the answer with the next one, so the table is drawn once for both; at once only when figures are missing. Check again that a container is the same one before stopping it.
- Say plainly when an update fails, and leave the installed app untouched.
- Use semantic system colours for graph series and its area; redraw a history graph once per sample, only while the window is visible.
- Give every graph a reading on every timer tick and let the graph's kind turn a stale source into a gap, so all graphs keep the same columns.
- Start a graph from a zero baseline at the left edge instead of a vertical cliff, and bridge gaps by linear interpolation.
- Read disk counters only in the Disk view, show cumulative bytes from the kernel and rates from consecutive samples, and show "—" on a baseline instead of averaging over a pause or a view switch.
- Read the energy counter, the power assertions and the battery only in the Energy view, and treat a zero counter as undisclosed.
- Load the private NetworkStatistics framework defensively, call nothing when a symbol is missing, and tear its manager and callbacks down when the Network view is left or the window is hidden.

### Don't

- Add a brand colour, gradient, custom background or custom-drawn control beyond the history graphs.
- Animate row changes, redraw a graph while the window cannot be seen, or do anything on the hidden timer beyond recording the graphs' counters.
- Sample figures no view or open information sheet shows, or read counters for one resource while another view is open; keep the private network manager alive outside the visible Network view.
- Sample disk counters or IOKit block-storage statistics while another view is shown.
- Present the summed power of the readable processes as the power of the Mac.
- Let a missing private framework crash or leave stale per-process network figures instead of "—".
- Say that an app caused a peak in memory pressure, or name apps for a point whose process list was not read.
- Bold or colour rows to signal state; the table stays uniform.
- Show a raw argument outside Get Info, or send the name of a script, project or branch to the web.
- Touch the disk, not even with `stat`, inside a home's Desktop, Documents, Downloads, Movies, Music, Pictures, Trash or Library, or on any volume but the startup disk: macOS would ask the user for access. Nor run `git`. A folder that its path and the mount list cannot clear has no project. The same goes for the `HEAD` of a worktree, whose main repository can be elsewhere. Take what `HEAD` says as untrusted text.
- Guess what a macOS process does, or its area, from its name. Each entry says where it was read; without a source there is no entry. What an extension declares supports only what every extension of that kind does. Nor advise what to turn off, or say that some use is normal or not.
- Explain a process whose file macOS does not protect, whatever its name. Read the system manual before someone opens Get Info on that process, on the main thread or without a time limit. Its text is untrusted: clean it, shorten it and say whose it is.
- Ask OrbStack's engine for anything but the list, the usage and the normal stop: never kill, remove, restart or inspect. Show, keep or log the environment, commands or mounts of a container. Trust what it answers: limit its size and clean its names.
- Connect to an engine's socket that is not the user's own or is reached through a link.
- Offer to quit the whole macOS group or an area of it, or anything that needs root: monirust has no privileged helper.
- Send any identifier of the user or machine, or make a request while the window is hidden beyond the single launch check.

## Surfaces and elevation

From back to front: window background (summary bar) → table rows (alternating) → selected row (accent) → toolbar and title bar (system material) → information, confirmation, clean-up, error, What's New and update sheets (system sheets). The panel of a graph's point lies over the table, without a shadow. Only the sheets float with a shadow, drawn by AppKit.

## Iconography

- **Group icons:** the app's own icon from `NSWorkspace.iconForFile` on its bundle, at 16 × 16, loaded the first time the row appears and kept until the group disappears. The macOS group uses the SF Symbol `apple.logo`; programs outside any app share one icon, that of a Unix executable.
- **Project rows:** the SF Symbol `folder`, at the size of a group icon.
- **Area rows:** the SF Symbol `square.grid.2x2`, the same for all.
- **Container rows:** their projects have the SF Symbol `folder`, like any other; containers and the virtual machine have none.
- **Process rows:** no icon; indentation marks them.
- **Toolbar:** SF Symbols only (`xmark.octagon` for Quit, `xmark.octagon.fill` for the clean-up sheet with the abandoned count, `line.horizontal.3.decrease.circle` / `.fill` for the filter control, `arrow.down.circle` for Update Available), rendered by the toolbar in the system style.
- **Notes lists:** a typographic `•` in `secondaryLabelColor` for each entry; no SF Symbol.
- **App icon:** `assets/icon.svg`, rendered at bundle time onto Apple's icon grid (the shape fills 824 of 1024 points, transparent margin).

## Layout

macOS only; no mobile layout. One window, two regions stacked: the outline fills the space below the toolbar and takes all resizing; the summary bar keeps its height at the bottom. The name column absorbs width changes; the numeric columns keep theirs.

## Languages

The window is in English and Spanish (`Lang` in `src/lang.rs`). Every text lives in `src/texts.rs`, with both languages side by side in the same entry, compiled into the binary: nothing is loaded at launch, it works the same with and without an app bundle, and a missing translation does not compile. The areas and sentences of macOS processes are the exception: they are in `src/known.rs`, `src/known/entries.rs` and `src/known/extensions.rs`, beside their sources, with both languages in each entry too. macOS chooses the language, by the same matching it applies to a bundle's localisations. `CFBundleLocalizations` in `scripts/Info.plist` declares both, so what AppKit adds (Services, the Edit menu's own items) follows too.

**To add a text,** add an entry to the table in `src/texts.rs` and use its name:

- `texts!` for a fixed text: `NAME = "English", "Español";`
- `messages!` for one with values, by name, in the order each language needs: `name(app) = "Quit {app}?", "¿Salir de {app}?";`
- `plurals!` for one with a count, with the singular and plural of each language. Never build a plural or a sentence from pieces.

**To explain a macOS process,** read a page that says what it does and add an entry to `src/known/entries.rs`, in its area: the executable's exact name, one sentence of our own in each language, short enough for a tooltip, in plain words and with Apple's names for its features, and the page. A kind of extension goes in `src/known/extensions.rs`, by its exact extension point, with what all of that kind do. Tests check that every entry is complete, that no name is repeated and that no sentence is too long.

`cargo test` fails when a text is the same in both languages without being listed in `SAME`, when a placeholder is missing from one, and when a literal in the window's code looks like a text outside the table: a capital first, several words, or one lowercase word that is not a listed identifier. No test can judge a meaning; only Quit, Force Quit and Cancel are pinned. Try the window with `target/release/monirust -AppleLanguages "(es)"`, at the default and minimum widths.

**Spanish of Spain,** with the words of the Spanish Activity Monitor and macOS where they exist, and as short as the space needs:

| English | Spanish | | English | Spanish |
| --- | --- | --- | --- | --- |
| Memory / Disk / Network / Energy | Memoria / Disco / Red / Energía | | Quit / Force Quit / Reopen | Salir / Forzar salida / Volver a abrir |
| Leftovers / Unknown / Startup | Olvidados / Desconocidos / Inicio automático | | Turn Off / Turn On | Desactivar / Activar |
| Threads | Subprocesos | | CPU Time | Tiempo de CPU |
| Compressed Memory | Memoria comprimida | | Preventing Sleep | Impedir entrada en reposo |
| Get Info | Obtener información | | Show in Finder | Mostrar en el Finder |
| Container | Contenedor | | Stop (a container) | Detener |

Buttons and menu commands use the infinitive (Cancelar, Copiar); sentences address the user as «tú». Quotes are “ ” in both languages, as in macOS.

**Not translated:** `monirust-cli` and its JSON, logs, the names of processes, release notes, and anything stored or compared (view keys, column identifiers, defaults), which never depends on the language.

## Numbers

| Value | Format | Example |
| --- | --- | --- |
| % CPU | One decimal; 100 is one full core, so busy apps exceed 100 | `12.3`, `245.0` |
| CPU Time | `M:SS.ss` under an hour, `H:MM:SS.ss` from an hour; one hundredth of a second | `1:07.75`, `1:02:03.45` |
| Memory below 1 MB | Whole KB | `976 KB` |
| Memory below 1 GB | One decimal, MB | `412.5 MB` |
| Memory from 1 GB | Two decimals, GB | `3.62 GB` |
| Bytes Written / Bytes Read / Sent Bytes / Received Bytes | Same units as Memory | `412.5 MB`, `3.62 GB` |
| Byte rates (Write/s, Read/s, Sent/s, Received/s) | Whole B/s below 1 KB/s, one decimal in KB/s and MB/s below 1 GB/s, two decimals in GB/s; unit chosen after rounding | `512 B/s`, `1.2 MB/s`, `1.50 GB/s` |
| Power | Two decimals and ` W`; below 0.005 W it reads `0.00 W` | `0.65 W`, `12.35 W` |
| Battery charge | Whole percent | `80 %` |
| Battery time | `H:MM` | `3:12` |
| Summary percentages | Two decimals and ` %` | `16.84 %` |
| Counts and PIDs | Integer, no grouping | `619`, `10392` |
| Undisclosed | Em dash | `—` |

Units are binary (1 GB = 1024 MB), as in Activity Monitor's memory columns. Activity Monitor's Disk tab shows the same block-storage totals in decimal units (1 TB = 1000 GB). The decimal separator follows the user's region, not the language of the window (`12,3` in Spain). All numeric columns are right-aligned.

## Motion

| Name | From | Duration | Curve | Use |
| --- | --- | --- | --- | --- |
| Row changes | Data refresh | None | — | Rows are moved, inserted and removed without animation |
| History graph | Data refresh | None | — | One point appended, one redraw per sample; when the window becomes visible again, one redraw shows what was recorded meanwhile |
| View switch | View selector, menu or shortcut | None | — | Columns and sort change in place; selection, expansion and scroll stay |
| Disclosure | User click | System | System | Expanding and collapsing groups |
| Sheet | Get Info, Quit and Clean Up commands, update | System | System | Information, confirmation, clean-up, error and update sheets |
| Sheet | Launch after an update, Help › What's New | System | System | What's New sheet |

Everything that moves is drawn by AppKit, which already honours Reduce Motion; the history graph only redraws with the data. Keyboard focus uses the system focus ring.

## Implementation map

Where each part of this reference lives in the code:

| Part | File |
| --- | --- |
| Window, toolbar layout, centred view selector, summary bar | `src/app/window.rs` |
| History graph drawing (`NSView` with `NSBezierPath`) | `src/app/graph.rs` |
| Panel of a graph's point | `src/app/graph_panel.rs`, tested with the graph in `tests/graph.rs` |
| What a graph's point says, and its apps | `src/peaks.rs` |
| Columns, cell views, row height, fonts | `src/app/cells.rs` |
| Data source, refresh, search, sort, filters, toolbar items, view switching | `src/app/controller.rs` |
| Outline rows: their order, expansion, selection and scroll through updates | `src/app/outline.rs`, tested in `tests/outline.rs` |
| Visibility filtering and hidden counts; which process holds which | `src/monitor.rs` |
| Code-signature classification (Apple, Developer ID, App Store, ad hoc, unsigned) | `src/signature.rs` |
| Remembered view, sort and column widths | `src/app/prefs.rs` |
| Information sheet | `src/app/info.rs` |
| Confirmation sheets and quitting | `src/app/quit.rs` |
| Quit and Reopen | Rules in `src/reopen.rs`, sheets and wait in `src/app/reopen.rs` |
| Search the Web | `src/app/web.rs` |
| What's New sheet and launch record | `src/app/whats_new.rs` |
| Release notes parsing and launch rule | `src/release_notes.rs`, `release-notes/README.md` |
| Version comparison, checksum and bundle swap | `src/update.rs` |
| Update check, sheet and in-place install | `src/app/updater.rs` |
| Menu bar | `src/app/menu.rs` |
| Texts in every language | `src/lang.rs`, `src/texts.rs` |
| Language at launch, Language menu and reopening | `src/app/lang.rs` |
| Abandoned detection, reasons, ignored list | `src/abandoned.rs` |
| Clean-up sheet | `src/app/clean_up.rs` |
| What Leftovers and Unknown list, and quitting what is ticked | `src/cleanup.rs`, with the rules in `src/candidates.rs`, `src/unknown.rs` and `src/terminate.rs` |
| Names and groups of what starts by itself | `src/startup.rs` |
| Launch items and turning them off and on, shared with the command line | `src/launch_items.rs`, `src/launch_control.rs` |
| Process names from what they run | `src/naming.rs` |
| Projects: the repository of a working folder, its branch, and where not to look | `src/project.rs` |
| OrbStack's containers: rows, figures and the rest; the engine's socket; its JSON | `src/containers.rs`, `src/containers/engine.rs`, `src/containers/json.rs` |
| When containers are read, and the sheets that stop them | `src/app/containers.rs` |
| What macOS processes do: areas, sentences and their sources | `src/known.rs`, `src/known/entries.rs`, `src/known/extensions.rs` |
| Reading the system manual | `src/manual.rs` |
| Bundle identifier resolution | `src/bundle.rs` |
| Process environment and descriptor reads; process resource counters, including disk bytes and energy; IOKit block-storage, power assertion and battery reads; machine network reads | `src/sys.rs` |
| Per-process network counters (private NetworkStatistics framework) | `src/nstat.rs` |
| View definitions: columns, panels, graphs, sampling needs (All, CPU, Memory, Disk, Network, Energy) | `src/views.rs` |
| History ring buffer, time axis and graph specs | `src/history.rs` |
| Graph counters while the window cannot be seen | `src/background.rs` |
| Sampling, per-view figures, disk rate and power baselines | `src/monitor.rs`, `src/sys.rs` |
| Number and age formats, including byte rates | `src/format.rs` |
| App icon rendering | `examples/render_icon.rs`, `scripts/bundle.sh` |
