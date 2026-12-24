# Projects

- **Project row:** only inside an app group, between it and its processes: disclosure triangle, folder icon, repository name (`api (acme)` when two in the app share it), and the same figures and process count as a group row, over its visible members. PID is blank. Its tooltip is the folder. Projects come before the app's loose processes, in every view: each of the two blocks is sorted by the selected column, and reversing the sort reverses the blocks inside, never their order. It starts collapsed. The app's own main process is never inside one, and programs outside any app have none.
- **Process row that holds others:** only inside a project. The outermost process that others of the same app and project come from holds all of them, one level deep, whatever started each. It has a disclosure triangle, starts closed and shows the total of its own figures and theirs, open or closed, with the process count and the rules for "—" of a group row; it sorts by that total. It keeps its PID, name and tooltip, and is still one process: Get Info, Search the Web and Quit act on it alone. A shell whose row names no script holds nothing, so a terminal tab does not hide the tool started from it, but is held itself when another process started it. A parent counts only while it runs and is the one that started the process, not another that got its PID; when it exits, its processes get rows of their own. When Hide Apple Apps hides the process that holds others, they get rows of their own too.
- **Branch:** when an app has processes of a project in more than one worktree, each process row in it appends the branch checked out where it works: `node — fix/login`, before ` — Abandoned`. A detached `HEAD` shows its short commit, 7 characters. A held process shows it only when it differs from the row that holds it. Nothing is appended when the branch cannot be read, or not without looking into a guarded folder. It is read again about every ten seconds, once per worktree.

## Do

- Decide from the path alone, before any disk access, whether a working folder may be looked into; keep the answer for about a minute.

## Don't

- Touch the disk, not even with `stat`, inside a home's Desktop, Documents, Downloads, Movies, Music, Pictures, Trash or Library, or on any volume but the startup disk: macOS would ask the user for access. Nor run `git`. A folder that its path and the mount list cannot clear has no project. The same goes for the `HEAD` of a worktree, whose main repository can be elsewhere. Take what `HEAD` says as untrusted text.
