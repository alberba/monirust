# Process table

`NSOutlineView`, full-width style, alternating rows, single selection, view-based cells (`NSTableCellView` with a text field, plus an image view in the name column). Its columns depend on the view (see [Views](views.md)).

- **Group row:** disclosure triangle, icon, name, the sum of each figure of the view, process count. PID is blank.
- **Process row:** indented under its group or project, no icon, name (see Process names), its own figures and PID. Process count is blank. A process left behind by a closed app appends ` — Abandoned` to its name in the same style, and carries the reason as its tooltip instead of its executable path.
- **Process names:** the executable's file name, unless it says little. An executable named only after a version shows its `argv[0]` (`claude`), only if that is a plain word or an absolute path without spaces; node, python, ruby, perl, sh, bash and zsh show the file name of the script when it is their very first argument (`e2e-server.mjs`), or a known tool with one of its own known subcommands (`playwright test`); a known Chromium `--type=` adds its role in parentheses (`chrome-headless-shell (GPU)`). Never copy an argument: it can be a secret. Options are never interpreted: with one before the script, as with a rewritten title, inline code or any other doubt, the row shows the executable's name. bun and deno keep their own name, since their first argument may not be what they run. A Chromium role is not added to a name that already ends in parentheses. The table, the confirmation sheets and Get Info show this name; the tooltip keeps the executable path.
- **Undisclosed figures:** "—" in secondary text. A group whose members are only partly readable shows the sum of the readable ones; its name carries a tooltip saying how many were left out. A process name carries its executable path as a tooltip, after the sentence that says what it does for a macOS process with an entry, or what its kind of extension does. The tooltip never reads the system manual.
- **Updates:** rows are removed, moved and inserted, never reloaded, so selection, expanded groups and scroll position survive every refresh and every re-sort, also when a process moves to another project or under another process, or starts or stops holding others. If the selected process moves into a closed row, that row is selected in its place; it is not opened. A search or hide option that hides the selected process still clears the selection. Only the text of loaded rows whose rounded figures changed is rewritten.

## Search

`NSSearchToolbarItem`, placeholder "Search", filters as the user types. Matching is case-insensitive on group, project, area and process names, the branch of a process when its project shows them, and on a process's executable name when the row shows another; a number also matches that PID. A group whose own name matches shows all its processes; a group shown only for some of its processes shows just those, and is expanded while the search lasts. A project whose name matches shows all its processes, and one that holds a match is expanded in the same way, as is a process row that holds one; a process that matches itself shows all it holds, without opening; rows the user had already opened stay open afterwards. ⌘F focuses the field; Escape clears it.

## Filters

Two independent options, each remembered in `NSUserDefaults`:

- **Hide macOS Processes** hides the **macOS** group.
- **Hide Apple Apps** hides every app group whose bundle signature is Apple's, wherever it is installed, and inside such a group only the processes whose own executable signature is Apple's. Processes signed by another developer or unsigned stay, and the group stays visible while any remain, with its figures and process count over the visible members; it is hidden only when no member remains. It never hides an app signed by another developer or an unsigned one.

Both sit in the View menu with a checkmark and in the toolbar's filter control (`NSMenuToolbarItem`; SF Symbol `line.horizontal.3.decrease.circle`, filled when either option is on, with a tooltip naming what is hidden). Hidden rows stay hidden during a search; sorting, expansion and selection otherwise behave as before. Signatures are read once per bundle and executable path and cached; each refresh drops paths no longer in use. A signature only decides whether the option applies: the table never waits on it when the option is off. Toggling an option while the window cannot be seen only stores it; the window refreshes when visible again.

## Do

- Decide whether an app is Apple's from its code signature, not from where it is installed.
