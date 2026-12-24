# What macOS processes do

- **Area row:** the project row of the macOS group, one per area of `src/known.rs` that has processes: an icon, the same for every area, the area's name in the window's language, and the figures, order, expansion, search and selection of a project row. Every macOS process is in one: its entry's or, without one, that of the kind of extension its bundle declares; the rest are in "Other", so the areas add up to the group. "Other" is a remainder, so it is the last row whatever the sort column and direction. It is not a project: no folder, repository, branch, web search or Quit, and its processes are not folded under the one that started them. Its only tooltip is the note about undisclosed figures.

**Inside an app,** a process that runs a file macOS protects has the same sentence, its own or that of its kind of extension, but no area: only the macOS group has them. Without a sentence nothing is said, and the system manual is not read.

**To explain a macOS process,** read a page that says what it does and add an entry to `src/known/entries.rs`, in its area: the executable's exact name, one sentence of our own in each language, short enough for a tooltip, in plain words and with Apple's names for its features, and the page. A kind of extension goes in `src/known/extensions.rs`, by its exact extension point, with what all of that kind do. Tests check that every entry is complete, that no name is repeated and that no sentence is too long.

## Don't

- Guess what a macOS process does, or its area, from its name. Each entry says where it was read; without a source there is no entry. What an extension declares supports only what every extension of that kind does. Nor advise what to turn off, or say that some use is normal or not.
- Explain a process whose file macOS does not protect, whatever its name. Read the system manual before someone opens Get Info on that process, on the main thread or without a time limit. Its text is untrusted: clean it, shorten it and say whose it is.
