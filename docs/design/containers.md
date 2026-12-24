# OrbStack's containers

- **Container rows:** only inside OrbStack's group, in place of the row of the process that runs its virtual machine, and only once its engine has answered. A **project row** for each Compose project, with the folder icon, named `repository — branch`, or `repository — folder` with a detached `HEAD`; the Compose name when the folder is gone, guarded or in no repository. Projects that would have the same name add in parentheses the shortest thing that tells them all apart: the Compose name, the last part of the folder, the whole folder, or the Compose name and the folder. They never share a row. It starts collapsed. A **container row** has the name of its service, or its own when the project has several of that service or there is no project. Both show % CPU and Memory; a project counts its containers under Processes; the figures nobody asks for are "—", never 0, and PID is blank. Projects come first and loose containers after them, each block sorted by the selected column; then OrbStack's other processes.
- **Virtual machine row:** "Linux virtual machine (the rest)", the last of OrbStack's group whatever the sort. Its figures are those of the process less the containers', and "—" if one of them is unknown or they add up to more: never negative. The group's total stays the one macOS gives. If the engine does not answer, the process has its usual row back.

## Stop Containers

View › Stop Container… or Stop Containers…, and the same in the context menu, only present on a container or its project. There is no shortcut and no toolbar button, and Quit, Quit and Reopen and Search the Web are disabled on these rows.

- **Confirmation:** `NSAlert` sheet, warning style: `Stop “postgres” of “storefront — fix/login”?`, `Stop the container “mailbox”?` for one with no project, or `Stop the 4 containers of “storefront — fix/login”?`, with a scrollable list of their names. A container that would read the same as another one shown adds the engine's own name, which is unique: `db (shop-db-1)`. The body says that nothing is deleted and that they can be started again. Buttons: **Stop** (default, Return), **Cancel** (Escape). There is no Force Quit.
- **Stopping:** the list is asked for again, and only a container known to be running since the same moment is stopped: one that is gone, has started since, or does not say when it started is left alone. The rest get the engine's normal stop, by their full id, with the time it gives them to finish. The window stays usable, and another stop waits until this one ends. Meanwhile Language is disabled, an update does not start and a sheet says why, as while an app is quitting to be opened again. Quitting monirust, or closing its window when that quits it, asks first: **Wait** (default) or **Quit Now**, which holds for that stop alone. When the stop ends the question closes by itself, and the result follows.
- **Result:** always a sheet, with the project and a line for each container: stopped, was no longer running, left running because it started again or may have, refused by OrbStack, not known because OrbStack could not be asked, or no answer yet. It never says that one is running without having seen it.

## Do

- Ask OrbStack's engine only while its row is open and the window can be seen, off the main thread, one reading at a time and with a time limit. Not at all if the home folder may not be read, as on another volume. Ask once per refresh, and show the answer with the next one, so the table is drawn once for both; at once only when figures are missing. Check again that a container is the same one before stopping it.

## Don't

- Ask OrbStack's engine for anything but the list, the usage and the normal stop: never kill, remove, restart or inspect. Show, keep or log the environment, commands or mounts of a container. Trust what it answers: limit its size and clean its names.
- Connect to an engine's socket that is not the user's own or is reached through a link.
