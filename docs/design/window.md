# Window, bottom panel and menus

## Window and toolbar

Titled, closable, miniaturizable, resizable window with a unified toolbar. Title "monirust", subtitle "All Processes by App". Toolbar, left to right: the quit button; when at least one visible process is abandoned, a second bordered button showing how many; a flexible space; the view selector (a single plain `NSToolbarItem` whose view is a system `NSSegmentedControl` with All, CPU, Memory, Disk, Network, Energy and GPU) centred in the window; a flexible space; the filter control, the Update Available item when one exists, and the search field. The selector is registered as the toolbar's centred item (`NSToolbar.centeredItemIdentifiers`, macOS 13+; the app falls back to the older single centred item on macOS 11 and 12), so it stays centred relative to the window instead of to the items beside it. Its segments are narrower than AppKit's own (`fit_segments`), and the search field is as narrow as macOS lets it be before it shows only its icon, so that all seven fit at the default 960 pt window width in both languages, also with the second button; when the toolbar is tight, items move into the overflow menu at the right, whose View submenu entries select and check the current view. Closing the window quits the app, so nothing keeps running in the background, unless the user has put the [menu bar item](menu-bar-item.md) on.

macOS only; no mobile layout. One window, two regions stacked: the outline fills the space below the toolbar and takes all resizing; the summary bar keeps its height at the bottom. The name column absorbs width changes; the numeric columns keep theirs.

Window: 960 × 560 at first launch, minimum 480 × 300; size and position are remembered (`frameAutosaveName`). Each view remembers its own column widths and order, and its own sort; the selected view is remembered between launches.

## Summary bar

The bottom panel below the table belongs to the view. Figure panels keep their labels in secondary text on the left and figures aligned right; history graphs sit to their right. With a graph shown, the figure panels are packed from the left with 12-point gaps and the graphs share the rest of the width; when no graph fits, the figures keep the old spread across the bar (one panel centred, three spread left, centre and right).

- A desktop has no battery lines at all, rather than "—".
- Like the other machine figures, the summed power ignores the search and the hide options.

The battery comes from the public IOPowerSources API, read once per sample. Its last line follows its state, and is `Calculating…` while macOS works out the time.

In every view that shows a process count (All's Counts panel and CPU's Processes panel), while a filter hides rows an indented **Hidden:** line appears under the count it belongs to; All's Apps line gains one when whole app groups are hidden. Hidden processes include Apple-signed members hidden inside an otherwise visible Apple app group; Hidden apps counts only app groups hidden entirely. The panels keep their labels and figures top-aligned as lines are added. The whole-machine figures stay as they are; the counts still total every row.

Tab goes from the table to the graphs of the view, and on to the search field. The table keeps the focus the window opens with.

## Menu bar

Standard key equivalents throughout; the current view is checked in the View menu, and the two hide options and Show in Menu Bar are checked while on.
