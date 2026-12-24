# Menu bar item

Off by default. View › Show in Menu Bar puts it on, with a checkmark, and it is remembered between launches. It is an icon alone, without a figure: a figure would have to be read all day for a glance now and then. The icon is the SF Symbol `waveform.path.ecg`, a template image, named "monirust" for VoiceOver.

## Menu

A native `NSMenu`, from top to bottom: CPU and Memory; "Using the Most CPU" over three apps; Open monirust and Remove from the Menu Bar; Quit monirust (⌘Q). Names are on the left, and figures on the right in monospaced digits. They end at a fixed tab stop and a long name is cut with "…", so the width never changes. CPU and Memory are there to be read: they cannot be picked, but are not dimmed.

- **Same meaning as the window:** CPU is user plus system of the whole machine, as in its graph. The apps are those of the table, with their names and sums, one by one also when they are in Widgets and Extensions, where 100 % is one core. The hide options leave out what they leave out of the table; the search does not count.
- **"—":** the CPU figures and the apps show it until there are two readings, about a second after opening, or until the window's next sample. Figures from the last time the menu was open are never shown. Memory needs one reading, so it is there at once.
- **Picking an app** brings the window back in the view it was in, as every view has every app, with that row selected and in sight, for which Widgets and Extensions opens if it is there. A search that leaves it out is cleared. If the app has quit, only the window comes back.

## What it reads

- **Menu closed:** nothing, and it has no timer.
- **Menu open:** every 2 s, only the CPU of each process, that of the machine and its memory. The timer runs in the common modes, as an open menu has a run-loop mode of its own. The first reading waits until the menu is on screen.
- **Window visible in All or CPU:** the menu shows the figures of the window's own sample, and changes with it. Memory is read apart in CPU, which does not have it.
- **Any other time:** `busiest::Reader` measures against its own previous reading. The baselines, figures and graphs of the window are never touched, nor does its view start reading what it does not show. With the window out of sight nobody lists the processes, so `Monitor::list_apps` brings them and their apps up to date, without projects or any figure.

## Without the window

With the item on, closing the window keeps the app running, with its Dock icon. Open monirust, the Dock icon or opening the app again bring the same window back, with its view, selection, open rows and scroll position. With the item off, closing it quits.

- A closed window costs what a hidden one does: the slow timer goes on, so its graphs have no hole when it returns.
- Taking the item off with the window closed brings the window back. Quitting would be a surprise from a command that only removes an icon, and Quit is right below it.
- The window does not close while it has a sheet. A sheet that has to open later, such as the result of stopping containers, brings the window back behind the app in use.
- Closing the window during a stop of containers asks nothing, since the stop goes on. Quitting asks as always, on the window.
- At launch the window opens as always.
