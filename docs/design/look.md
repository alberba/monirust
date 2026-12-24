# Look

## Colours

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
| Graph area | `NSColor.quaternaryLabelColor` fill, `NSColor.separatorColor` 1 pt border | Behind the series, so an empty or near-zero graph is still a visible graph |

No hex values appear in the code. If a future element needs a colour that has no semantic equivalent, add it as a named colour asset with light and dark variants and record it here. The graph colours and its area are semantic system colours, so they resolve per appearance and Increase Contrast like the rest; the graphs redraw when the effective appearance changes.

## Typography

- **Family:** the system font (SF Pro) everywhere; no bundled fonts.
- **Figures:** `monospacedDigitSystemFont`, so columns of numbers line up digit by digit.

| Role | Font | Weight | Size | Where |
| --- | --- | --- | --- | --- |
| Window title and subtitle | System (title bar) | System | System | "monirust" / "All Processes by App" |
| Column header | System (header cell) | Regular | System | Every column title |
| Row name | `systemFont` | Regular | `systemFontSize` (13 pt) | Group and process names |
| Row figure | `monospacedDigitSystemFont` | Regular | 13 pt | Every column but Name |
| View selector | System segmented control | System | System | All, CPU, Memory, Disk, Network, Energy in the toolbar |
| Summary label | `systemFont` | Regular | `smallSystemFontSize` (11 pt) | "System:", "Memory Used:", "Data Written:", "Sent/s:"… |
| Summary value | `monospacedDigitSystemFont` | Regular | 11 pt | The figures next to them |
| Graph peak label | `systemFont` | Regular | `smallSystemFontSize` (11 pt), `secondaryLabelColor` | Top-left of a `PeakOfHistory` graph |
| Sheet title | `systemFont` | Semibold | 15 pt | App or process name, "Clean Up" |
| Sheet subtitle | `systemFont` | Regular | 12 pt | "Process", "Application"… in secondary text |
| Sheet section header | `systemFont` | Semibold | 11 pt | Identity and Origin, Signature and Provenance, Usage |
| Sheet field label | `systemFont` | Regular | 12 pt | Field names, right-aligned in secondary text |
| Sheet field value | `systemFont` | Regular | 12 pt | Field values in label text, selectable |
| Sheet figure value | `monospacedDigitSystemFont` | Regular | 12 pt | PID, usage and live figures |
| Clean-up block title | `systemFont` | Semibold | 13 pt | "Yours" and "Installed for the whole Mac" |
| Update progress title | `boldSystemFont` | Bold | 13 pt | "Updating monirust to…" |
| Notes heading and item title | `systemFontOfSize_weight` | Semibold | 13 pt (`systemFontSize`) | Section labels and titles in sheets' notes lists |
| Notes sentence | `systemFont` | Regular | 13 pt | Sentences below each notes title, `secondaryLabelColor` |

Bold is not used inside the table. Groups and processes are told apart by the disclosure triangle, the indentation and the icon.

## Spacing and shapes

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

Corner radii, shadows and borders are whatever AppKit draws for the window, sheet, toolbar and search field. We add none.

## Surfaces and elevation

From back to front: window background (summary bar) → table rows (alternating) → selected row (accent) → toolbar and title bar (system material) → information, confirmation, clean-up, error, What's New and update sheets (system sheets). Only the sheets float with a shadow, drawn by AppKit.

## Iconography

- **Group icons:** the app's own icon from `NSWorkspace.iconForFile` on its bundle, at 16 × 16, loaded the first time the row appears and kept until the group disappears. The macOS group uses the SF Symbol `apple.logo`; programs outside any app share one icon, that of a Unix executable.
- **Project rows:** the SF Symbol `folder`, at the size of a group icon.
- **Area rows:** the SF Symbol `square.grid.2x2`, the same for all.
- **Container rows:** their projects have the SF Symbol `folder`, like any other; containers and the virtual machine have none.
- **Process rows:** no icon; indentation marks them.
- **Toolbar:** SF Symbols only (`xmark.octagon` for Quit, `xmark.octagon.fill` for the clean-up sheet with the abandoned count, `line.horizontal.3.decrease.circle` / `.fill` for the filter control, `arrow.down.circle` for Update Available), rendered by the toolbar in the system style.
- **Notes lists:** a typographic `•` in `secondaryLabelColor` for each entry; no SF Symbol.
- **App icon:** `assets/icon.svg`, rendered at bundle time onto Apple's icon grid (the shape fills 824 of 1024 points, transparent margin).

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
