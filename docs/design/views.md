# Views, columns and number formats

Seven views of the same processes, chosen from the toolbar's segmented control, View › All / CPU / Memory / Disk / Network / Energy / GPU, or ⌘1 to ⌘7. The chosen view is remembered between launches, and each view remembers its own sort, column widths and order in the user defaults.

What each view shows is in `VIEWS` (`src/views.rs`) and in the [README](../../README.md#views).

- Adding a view is adding its columns, any panels and history graphs it needs and one entry in `VIEWS`; the existing views do not change.
- Switching views keeps the selection, expanded groups, scroll position and search. The outline's columns and sort descriptor are replaced in place, never reloaded. Switching views starts the view's graphs empty.
- Each view reads only the figures it shows: `View::needs` adds up what its columns, panels and graphs need.
- Group rows sum the readable members for every figure shown, as before; the sorting and displayed totals count only the members the visibility options leave in and ignore the search text.
- Swap is a whole-machine figure in the Memory panel; macOS does not publish it per process.

## Columns

In the GPU view 100 % is the whole GPU, not one core, so % GPU stays under 100 where % CPU does not. It sorts by the figure shown, to a tenth, as Power does.

The first click sorts figures from the highest, names from A to Z and Preventing Sleep with Yes first.

In Spanish some columns are wider, because their titles are. A width the user has not changed follows the language; a changed one stays, even at the default of the other language (it is then saved half a point wider, to tell them apart). The CPU view keeps its graph at the minimum width in both.

## Numbers

`src/format.rs` holds the formats.

Units are binary (1 GB = 1024 MB), as in Activity Monitor's memory columns. Activity Monitor's Disk tab shows the same block-storage totals in decimal units (1 TB = 1000 GB). The decimal separator follows the user's region, not the language of the window (`12,3` in Spain). All numeric columns are right-aligned.
