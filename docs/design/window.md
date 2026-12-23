# Window, bottom panel and menus

## Window and toolbar

Titled, closable, miniaturizable, resizable window with a unified toolbar. Title "monirust", subtitle "All Processes by App". Toolbar, left to right: the quit button; when at least one visible process is abandoned, a second bordered button showing how many; a flexible space; the view selector (a single plain `NSToolbarItem` whose view is a system `NSSegmentedControl` with All, CPU, Memory, Disk, Network and Energy) centred in the window; a flexible space; the filter control, the Update Available item when one exists, and the search field. The selector is registered as the toolbar's centred item (`NSToolbar.centeredItemIdentifiers`, macOS 13+; the app falls back to the older single centred item on macOS 11 and 12), so it stays centred relative to the window instead of to the items beside it. It is sized so all six segments fit uncollapsed at the default 900 pt window width; when the toolbar is tight, items move into the overflow menu at the right, whose View submenu entries select and check the current view. Closing the window quits the app, so nothing keeps running in the background.

macOS only; no mobile layout. One window, two regions stacked: the outline fills the space below the toolbar and takes all resizing; the summary bar keeps its height at the bottom. The name column absorbs width changes; the numeric columns keep theirs.

Window: 900 × 560 at first launch, minimum 480 × 300; size and position are remembered (`frameAutosaveName`). Each view remembers its own column widths and order, and its own sort; the selected view is remembered between launches.

## Summary bar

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

In every view that shows a process count (All's Counts panel and CPU's Processes panel), while a filter hides rows an indented **Hidden:** line appears under the count it belongs to; All's Apps line gains one when whole app groups are hidden. Hidden processes include Apple-signed members hidden inside an otherwise visible Apple app group; Hidden apps counts only app groups hidden entirely. The panels keep their labels and figures top-aligned as lines are added. The whole-machine figures stay as they are; the counts still total every row.

## Menu bar

monirust (About, Check for Updates…, Check for Updates Automatically, Language (System Default, English, Español), Services, Hide, Hide Others, Show All, Quit), Edit (Undo, Redo, Cut, Copy, Paste, Select All, Find), View (All, CPU, Memory, Disk, Network, Energy with ⌘1 to ⌘6; separator; Hide macOS Processes, Hide Apple Apps; separator; Get Info (⌘I); Search the Web for “name” (⇧⌘G); separator; Quit Process… (⌥⌘Q); Quit and Reopen…; Stop Containers…, only on a row about containers; Clean Up…), Window (Minimize, Zoom, Bring All to Front), Help (What's New). Standard key equivalents throughout; the current view is checked in the View menu, and the two hide options are checked while on.
