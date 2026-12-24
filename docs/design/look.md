# Look

## Colours

Only semantic `NSColor`s. They adapt to appearance, contrast settings and selection (white text on the accent-coloured selected row) on their own, so no pair needs checking by hand.

- Secondary text (`secondaryLabelColor`) is for summary labels, and for "—" where macOS does not disclose a figure.
- The warning level of the memory pressure graph is orange instead of yellow, which has too little contrast on the light window background.

No hex values appear in the code. If a future element needs a colour that has no semantic equivalent, add it as a named colour asset with light and dark variants and record it here. The graph colours and its area are semantic system colours, so they resolve per appearance and Increase Contrast like the rest; the graphs redraw when the effective appearance changes.

## Typography

- **Family:** the system font (SF Pro) everywhere; no bundled fonts.
- **Figures:** `monospacedDigitSystemFont`, so columns of numbers line up digit by digit.
- **Sheets:** the information and clean-up sheets share a 15 pt semibold title and 16 pt margins at the top and bottom. A new sheet takes its fonts and margins from `src/app/info.rs`.

Bold is not used inside the table. Groups and processes are told apart by the disclosure triangle, the indentation and the icon.

## Spacing and shapes

Points, on a 4-point rhythm where AppKit does not decide for us.

- A row is 20 high, close to Activity Monitor.
- The bottom panel is 84 high, which fits four lines of 11 pt text beside a 60 pt graph.

Corner radii, shadows and borders are whatever AppKit draws for the window, sheet, toolbar and search field. We add none but the border and corner of the panel of a graph's point, which lies over the table without a shadow.

## Iconography

- **Group icons:** the app's own icon from `NSWorkspace.iconForFile` on its bundle, at 16 × 16, loaded the first time the row appears and kept until the group disappears. An app in a folder macOS guards or on another volume gets the icon of any app, as its bundle is not read: `NSRunningApplication` reads it too. The macOS group uses the SF Symbol `apple.logo`; programs outside any app share one icon, that of a Unix executable.
- **Project rows:** the SF Symbol `folder`, at the size of a group icon.
- **Widgets and Extensions:** the SF Symbol `puzzlepiece.extension`.
- **Area rows:** the SF Symbol `square.grid.2x2`, the same for all.
- **Container rows:** their projects have the SF Symbol `folder`, like any other; containers and the virtual machine have none.
- **Process rows:** no icon; indentation marks them.
- **Toolbar:** SF Symbols only.

## Motion

Everything that moves is drawn by AppKit, which already honours Reduce Motion; the history graph only redraws with the data. Keyboard focus uses the system focus ring.
