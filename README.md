<div align="center">

<img src="assets/banner.svg" alt="monirust: 600 processes, 36 rows. See what every app really costs." width="100%">

<br><br>

[![Checks](https://github.com/alberba/monirust/actions/workflows/ci.yml/badge.svg)](https://github.com/alberba/monirust/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform: macOS 11+](https://img.shields.io/badge/platform-macOS%2011%2B-lightgrey.svg)
![Built with Rust](https://img.shields.io/badge/built%20with-Rust-orange.svg)

### Your Mac runs 600 processes. You only care about 30 apps.

**monirust** is the activity monitor that adds it all up:<br>
one row per app, with the CPU, memory, disk and network of every helper it spawns.

[**Get it**](#install) · [How it groups](#how-processes-are-grouped) · [Why it is light](#light-by-design)

<br>

<img src="assets/screenshots/window.png" alt="The monirust window: one row per application with its total CPU and memory" width="820">

</div>

## Stop adding up helper processes

Activity Monitor shows your browser as forty separate rows scattered through a
list of six hundred. To know what it costs, you find each one and do the sum
yourself. A process that should not be there hides in the noise.

monirust does the sum for you, and puts the strangers on rows of their own.

<table>
<tr>
<td align="center" width="25%"><h3>600 → 36</h3>processes folded into rows you recognise</td>
<td align="center" width="25%"><h3>~40 MB</h3>of memory, a quarter of Activity Monitor's</td>
<td align="center" width="25%"><h3>0 %</h3>CPU while the window is out of sight</td>
<td align="center" width="25%"><h3>No root</h3>no installer, no background service</td>
</tr>
</table>

## Everything you expect, nothing you have to learn

<table>
<tr>
<td width="50%"><img src="assets/screenshots/expanded.png" alt="A group expanded to show each of its processes"></td>
<td width="50%"><img src="assets/screenshots/quit.png" alt="The confirmation shown before quitting a process"></td>
</tr>
<tr>
<td valign="top"><b>Open any app to see inside.</b><br>Every helper, renderer and background service it owns, each with its own figures and PID.</td>
<td valign="top"><b>Quit one process, or the whole app.</b><br>A polite Quit or an immediate Force Quit, always after a confirmation.</td>
</tr>
</table>

- **It looks like it shipped with your Mac.** A real AppKit window: system
  colours, light and dark mode, the layout you know from Activity Monitor.
- **The true total.** Memory is the physical footprint, the same figure as
  Activity Monitor's Memory column, so helpers that share memory are not
  counted twice.
- **Find the culprit in a second.** Click a column to sort; press ⌘F to filter
  by name or PID.
- **Spot what does not belong.** Anything that is not part of an app or of
  macOS gets a row of its own, named after its executable. Processes an app
  left running after it quit are marked **Abandoned** and can be quit together,
  and **Clean Up** shows what is unknown and what starts by itself.
- **See which project it is for.** Inside a terminal or an editor, the
  processes working in the same Git repository share a row of their own, with
  their total, each tool with the helpers it started folded into its row. [How
  projects are found](#projects-inside-an-app).
- **See what your containers use.** Open OrbStack's row and its containers are
  there, by project and branch, with their CPU and memory. Stop one, or a whole
  project, without leaving the window. [How containers are
  shown](#orbstacks-containers).
- **Understand what macOS is doing.** The system's own processes are gathered by
  what they do, and more than 300 of them say it in one plain sentence. [How
  macOS processes are explained](#what-macos-processes-do).
- **Look at one resource at a time.** All keeps today's table; CPU adds CPU
  Time, Threads and the machine's thread count; Memory adds Compressed Memory
  and the machine's memory figures; Disk adds Bytes Written and Bytes Read per
  process (since it started), Write/s and Read/s over the last interval, and
  the machine's disk throughput and totals; Network adds bytes sent and
  received and their rates per second, per process and app; Energy adds the
  average power each process and app draws, in watts, and which ones keep the
  Mac from sleeping; GPU adds each one's share of the GPU and its GPU time. The whole machine stays below the table.
- **The whole machine at a glance.** Each view has its own bottom panel: CPU
  split, memory used, cached files and swap in All; CPU split, threads and
  processes in CPU; physical memory, memory used, cached files and swap in
  Memory; data read and written per second and since boot in Disk;
  whole-machine network rates and totals in Network; the summed power of the
  processes macOS discloses it for, and the battery's charge and remaining
  time on a laptop, in Energy; how much of the GPU is in use and by how many
  processes, in GPU. Beside the figures, a
  history graph scrolls one point per sample: CPU load with system and user
  stacked, memory pressure (the share the system reports as under pressure)
  coloured green, orange or red by the system's pressure level, disk
  throughput with reads and writes stacked, network rates with bytes sent and
  received overlaid, the power of the readable processes, and the use of the
  GPU.

## Views

The toolbar's All / CPU / Memory / Disk / Network / Energy / GPU selector (also
View › All / CPU / Memory / Disk / Network / Energy / GPU, ⌘1 to ⌘7) shows the same
processes in seven ways. It sits centred in the toolbar as in Activity Monitor, moving
into the toolbar's overflow menu when the window is too narrow:

| View | Columns | Bottom panel |
| --- | --- | --- |
| **All** | Name, % CPU, Memory, Processes, PID | System, User, Idle; Physical Memory, Memory Used, Cached Files, Swap Used; Processes, Apps; CPU load and memory pressure graphs |
| **CPU** | Name, % CPU, CPU Time, Threads, Processes, PID | System, User, Idle; Threads; Processes; CPU load graph |
| **Memory** | Name, Memory, Compressed Memory, Processes, PID | Physical Memory, Memory Used, Cached Files, Swap Used; memory pressure graph |
| **Disk** | Name, Bytes Written, Bytes Read, Write/s, Read/s, Processes, PID | Data Read/s, Data Written/s, Data Read, Data Written; disk throughput graph |
| **Network** | Name, Sent Bytes, Received Bytes, Sent/s, Received/s, Processes, PID | Sent/s, Received/s, Data Sent, Data Received; network rate graph |
| **Energy** | Name, Power, Preventing Sleep, Processes, PID | Readable Processes, Their Power; on a laptop, Battery Charge and Time Remaining; power graph |
| **GPU** | Name, % GPU, GPU Time, Processes, PID | GPU Use, Processes Using It; GPU use graph |

Group rows still sum their processes. Each view remembers its own sort, column
widths and order, and the selected view is remembered between launches.
Switching views keeps the selection, expanded groups, scroll position and
search. The All view is today's window, and reads no figures a view does not
show. Swap is a whole-machine figure; Compressed Memory is per process for
your own processes and shows "—" for processes macOS does not disclose it for.
Network figures are read only while the Network view is shown and the window
is visible.

Disk figures are read only while the Disk view is shown. Bytes Written and
Bytes Read per process come from the same `proc_pid_rusage` call as CPU and
memory and are cumulative since the process started; Write/s and Read/s are
deltas over the last interval. Whole-machine Data Read and Data Written since
boot come from IOKit block-storage driver statistics and are the same byte
totals Activity Monitor's Disk tab reports, though Activity Monitor displays
them in decimal units (2.76 TB) while monirust uses binary units (2570.90 GB).
Data Read/s and Data Written/s are their deltas over the last interval. The
first sample after launch, after the window was hidden, or after a view that
did not read the counters, is only a baseline: rates show "—" rather than a
spike or an average over the gap, while the cumulative byte totals stay
current. A process that starts later first shows its average since it started,
as % CPU does for every process at launch. Processes owned by other users and
any figure macOS does not disclose show "—".

Power is the real average a process drew over the last interval, in watts,
from the kernel's per-process energy counter; an app's is the sum of its
processes. It covers the processor energy macOS charges to the process, not
the display, the graphics processor or the radios, and it is not Activity
Monitor's Energy Impact, a private score with no unit. The counter is read
only while the Energy view is shown. The first sample after launch, after the
window was hidden, after another view or for a new process is only a
baseline, so it shows "—" rather than a spike. `0.00 W` is a measured figure
below 0.005 W.

Preventing Sleep says Yes when the process holds a power assertion that keeps
the Mac awake, the ones `pmset -g assertions` lists under its PID; an app says
Yes when any of its processes does. Assertions that only keep the display on
count too, because macOS does not sleep from inactivity while the display is
kept on. Assertions that do not keep the Mac awake, such as `UserIsActive` and
`BackgroundTask`, do not count. The answer covers every user's processes, and
is read only while the Energy view is shown.

Energy's bottom panel adds up the power of the readable processes and says how
many they are, such as `415 of 588`; its graph plots that sum. It is not the
power of the whole Mac: it leaves out other users' processes, the display and
everything else the counter does not cover. On a laptop the panel also shows
the battery's charge and, from macOS's own estimate, the time remaining or the
time until full, `Calculating…` while macOS works it out, and `Not Charging`
or `Fully Charged` when it is connected to power and not charging. A desktop
Mac shows no battery lines.

% GPU is the share of the last interval in which the GPU worked for a process.
100 % is the whole GPU, not one core. GPU Time is what it has used in all, and
0 means that it does not use it; other users' processes and those of macOS have
figures too. Both come from the I/O Registry, where the graphics driver lists
the clients of the GPU and the time of each; an app's are the sums of its
processes. When a client closes, or releases one of its command queues, that
time stays in the process's total if monirust had seen it, and is not known
otherwise. So GPU Time starts from what
the clients open at the time have used, not always from the start of the process. The first
reading after launch, after the window was hidden or after another view gives
GPU Time and "—" for % GPU.

GPU Use, in the bottom panel and the graph, adds up what all the processes used
over the interval, up to 100 %. If that of any of them is not known it shows
"—", and the graph a gap, rather than a sum that leaves it out. Processes Using
It counts those that have the GPU open, also when idle. All of it is read only
while the GPU view is the chosen one: out of sight, only the clients' times are,
every 10 to 15 seconds, for the graph.

The history graphs keep one 2-second point per point of graph width, newest at
the right, and start from a zero baseline at launch and after a view switch. They
keep filling while the window is hidden, minimised or covered: every 10 to 15
seconds monirust reads only the counters behind the graphs on show, and the
points in between are interpolated. Points follow real elapsed time, so a
late sample does not squeeze the time axis. Time the Mac spent asleep is flat
at 0, like the time before the first sample, except for memory pressure,
which sleep does not empty: it is bridged like a gap. While the window is
hidden the Energy graph misses more of the energy of processes that start and
exit quickly, such as a build's, so it can step down when the window is hidden
and up when it is shown again with no change in the load.

The graphs are continuous areas rather than a
cliff at the first sample: the part before the first sample is flat at 0 from
the left edge and rises to the first value with the normal slope, a gap in the
history is bridged by linear interpolation, and a gap at the newest end holds
the last value. All shows both graphs when there is room, or only the CPU
graph when the window is too narrow for both; CPU, Memory, Disk, Network, Energy
and GPU each show their own graph. CPU, memory pressure and GPU have fixed scales; the disk
graph scales to the peak of its visible history with a 1 MB/s floor, and the
network graph with a 1 KB/s floor and the power graph with a 1 W floor; all
three label the top at the top-left in small text (for example `1.2 MB/s`).
The first sample after a view switch is a gap instead of a spike. No graph is
drawn while the window is hidden, minimised or
covered. Their area stays outlined even with no samples or near-zero load.

**What caused that peak?** Point at a graph and a small panel says the time, the
value and the three apps that used the most at that moment, by the same names
and sums as the table's top rows. Tab reaches the graph from the table, the
left and right arrows move along it, Escape closes the panel, and VoiceOver
reads the same. The search and the hide options do not change those apps: the
graph is of the whole Mac. Memory pressure lists the largest apps, which are
not necessarily its cause. Only what macOS discloses is counted. A point
from while the window was out of sight has no apps and says why, and one that was
asleep, not measured or filled in between two readings says so. The apps come
from the list each refresh reads anyway, and are kept in memory only, for as
long as the graph shows them.

## Light by design

A monitor should not show up in its own list.

| | monirust | Activity Monitor |
| --- | --- | --- |
| Memory, All view | **45–49 MB** | 164 MB |
| Memory, Network view | **51–58 MB** | — |
| CPU, All view visible | **0.9 %** of one core (release build, 760 pt; median 0.5 %, 0.0–5.3 % per second) | 2.6 % (in the background) |
| CPU, Network view visible | **0.8 %** of one core (release build, 900 pt, default sort; median 0.5 %, 0.0–4.5 % per second) | — |
| CPU, Energy view visible | **2.3 %** of one core (release build, 900 pt, default sort; 41 MB of memory) | — |
| CPU, GPU view visible | **1.9–4.1 %** of one core (release build, 900 pt, default sort; 42 MB of memory) | — |
| CPU, window hidden | **~0 %** of one core (0.01 % in the All view, 0.04 % in the Energy view, 0.04–0.05 % in the GPU view), only the graphs' counters are read | — |
| CPU, window closed with the menu bar icon on | **~0 %** of one core (0.01–0.02 %), the same as hidden: nothing is read for the icon | — |
| CPU, window closed and the icon's menu open | **1.2 %** of one core, only while it is open | — |

<sub>Measured once on an Apple Silicon Mac running a release build with about 680 processes while
other builds ran on the shared Mac. Your numbers will differ. The figure is the main process.
The Energy row was measured later, on a busier Mac with about 580 processes, where the All view took
1.7 % instead of 0.9 %.
The GPU row is from three runs of 60 s on a busy Mac with about 750 processes, where the All view
took 1.5–2.5 % at the same time. Reading the GPU takes about 1 ms each time; the rest is moving the
rows of apps that change places by a tenth of a percent.
The hidden row was measured over 60 s with the app hidden and about 590 processes; without any hidden
sampling the same views took 0.004 % and 0.015 %.
The two rows of the menu bar icon were measured in the All view, twice over 60 s each, with about
720 processes and the screen locked.
macOS services that AppKit starts on the app's behalf, and that therefore show in its group, are not
included: `MTLCompilerService` (the Metal shader compiler), the Safari AutoFill helper started by
search fields, and `SetStoreUpdateService`.</sub>

- **Native AppKit** through [`objc2`](https://github.com/madsmtm/objc2): no
  web view, no GUI toolkit, and no thread that stays. What can be slow waits
  in a thread that ends with it, so the window never does: a page of the manual
  for Get Info, what the clean-up sheet reads and does, each reading of OrbStack's
  containers while its row is open, and stopping them, which takes one more for
  each container, up to 16 at once.
- **It nearly sleeps when you are not looking.** Full sampling runs every two
  seconds only while the window can be seen. When it is hidden, minimised or
  covered, a slow timer (every 10 seconds, or up to 15 when macOS batches
  wake-ups) reads only the machine counters behind the current view's graphs.
  Nothing is drawn, the table is not touched, and no process is read, except
  for each one's energy counter while the Energy view is selected, and the GPU
  time of those that use it while the GPU view is.
- **Read once, reuse.** A process's name, path, group, icon, arguments and
  environment are read when it first appears; standard descriptors are checked
  only for candidate orphans, re-checked every few samples, and a process
  whose output is a file, terminal or `/dev/null` is ruled out for good. Later
  samples cost one identity check per process, which also catches reused PIDs,
  plus one usage read; a process's parent is read again only when that parent
  leaves the list. Working folders are read when a process appears and then
  every five samples, and the repository of each folder is remembered for about
  a minute.
- **Rows are updated in place.** Only the figures that changed are redrawn, so
  the selection, expanded groups and scroll position stay put.

A full refresh takes between 1.5 and 6 ms. Set `MONIRUST_DEBUG=1` to log the
cost of each one to standard error.

## Install

Requires macOS 11 or later, on Apple Silicon or Intel. One command downloads
the latest release and puts `monirust.app` in `/Applications`:

```sh
curl -fsSL https://raw.githubusercontent.com/alberba/monirust/main/install.sh | sh
```

It needs no Rust toolchain. Run it again to update. To install a specific
version, set `MONIRUST_VERSION`, for example `MONIRUST_VERSION=v0.1.0`. The
installer also links `monirust-cli` into the first writable one of
`/opt/homebrew/bin`, `/usr/local/bin` and `~/.local/bin` (creating
`~/.local/bin` if needed). It replaces an existing `monirust-cli` only when it
is a symlink that already points into a `monirust.app`; otherwise it leaves it
alone and prints how to link it manually. If the chosen directory is not on
your `PATH`, it prints how to add it.

To uninstall the installer copy, remove `/Applications/monirust.app` (or
`~/Applications/monirust.app`) and delete the `monirust-cli` symlink from
whichever of those bin directories it is in.

With [Homebrew](https://brew.sh) instead:

```sh
brew install --cask alberba/tap/monirust
```

The cask declares `auto_updates`, so the app updates itself (see
[Updates](#updates)); `brew uninstall monirust` removes it. The cask also links
`monirust-cli` onto your `PATH`. Writing the full name `alberba/tap/monirust`
trusts that one cask; Homebrew refuses casks from other people's taps until you
trust them.

The app is not signed with a Developer ID. A copy installed with either command
above opens normally, but one downloaded from the Releases page in a browser is
blocked by Gatekeeper until you allow it in System Settings › Privacy &
Security.

### Updates

monirust checks for a newer stable release when it opens, at most once every
24 hours, and at any time from monirust › Check for Updates…. The check is one
unauthenticated request to GitHub's releases API with the generic
`User-Agent: monirust`; it sends no identifier of you or your Mac. Nothing is
downloaded without a click, and no other automatic request is made while the
window is hidden. Turn the launch check off with monirust › Check for Updates
Automatically; the choice is remembered across launches.

When a newer version exists, an **Update Available** item appears in the
toolbar. Its sheet shows the new version, its release notes and an **Update**
button. Update downloads `monirust.zip` and its published
`monirust.zip.sha256`, checks the SHA-256, unpacks the app with `ditto`,
replaces the installed copy and reopens it. If anything fails, the installed
copy is left untouched and the sheet says what went wrong. The checksum proves
the download is intact, not who made it: releases are unsigned apart from an
ad hoc signature.

Running from outside a writable `.app` bundle, such as `cargo run`, or from a
folder that macOS guards or another volume, cannot replace itself; the sheet
shows the install command to run by hand instead of the Update button. The Homebrew cask declares `auto_updates true`, so the app
and Homebrew coexist.

### Build from source

Needs a [Rust toolchain](https://rustup.rs); the Xcode Command Line Tools are
enough, full Xcode is not needed.

```sh
git clone https://github.com/alberba/monirust.git
cd monirust
scripts/bundle.sh                         # builds target/release/monirust.app
cp -R target/release/monirust.app /Applications/
```

The bundle you build carries an ad hoc signature, which is fine for your own
copy. It also contains the command line tool at
`target/release/monirust.app/Contents/MacOS/monirust-cli`.

## Usage

Open `monirust.app`, or run it from the checkout with `cargo run --release`.

| Action | How |
| --- | --- |
| Switch views | The centred All / CPU / Memory / Disk / Network / Energy / GPU selector in the toolbar, or View › All / CPU / Memory / Disk / Network / Energy / GPU (⌘1 to ⌘7) |
| See an app's processes and projects | Click the disclosure triangle; a project has its own, and so does a process that started others in it |
| See what a macOS process does | Open the **macOS** group and an area in it, then leave the pointer on the process, or use Get Info |
| See the apps of which only widgets or other extensions run | Open **Widgets and Extensions**; the row is there when there are any |
| Sort | Click a column header; click again to reverse |
| Filter | ⌘F, then type part of a name (a process also answers to its executable's and to the branch it shows, and a project or an area of macOS to its own) or a PID |
| Keep monirust in the menu bar | View › Show in Menu Bar, off by default |
| Hide macOS processes or Apple apps | View › Hide macOS Processes / Hide Apple Apps, or the toolbar's filter control |
| See OrbStack's containers | Open OrbStack's row |
| Stop a container or all those of a project | Select it, then View › Stop Container… or the right-click menu |
| Get info on a process, project, container or app | Select it, then ⌘I, double-click it, or choose "Get Info" in the right-click menu or View menu |
| Search the Web for a process or app | Select it, then View › Search the Web for “name” (⇧⌘G) or the right-click menu |
| Quit a process, project or app | Select it, then the toolbar's Quit button, View › Quit Process… (⌥⌘Q) or the right-click menu |
| Quit an app and open it again | Select its row, then View › Quit and Reopen… or the right-click menu |
| Update monirust | Click **Update Available** in the toolbar, or monirust › Check for Updates… |
| Turn automatic checks off | monirust › Check for Updates Automatically |
| Change the language | monirust › Language › System Default / English / Español |
| See what changed | Help › What's New |
| Quit processes left behind by closed apps | The toolbar button showing how many, or View › Clean Up… |
| See what is unknown or starts by itself, and turn it off | View › Clean Up… |
| Never mark a program as abandoned | Right-click the process row → Never Mark as Abandoned; click again to undo |

**Show in Menu Bar** adds an icon to the menu bar. Its menu says how much CPU and
memory the Mac is using and which three apps use the most CPU; click one to see it in
the window. The CPU figures take about a second to measure and show "—" until then.
While the icon is on, closing the window keeps monirust running: **Open monirust** in
that menu, the Dock icon or opening the app again bring the window back as you left it.
**Quit monirust** is in the same menu. While it is off, closing the window quits.

**Hide macOS Processes** leaves out the **macOS** group. **Hide Apple Apps**
hides every app whose code is signed by Apple (Finder, Safari, Mail, Xcode…),
wherever it is installed, and inside those app groups only the processes whose
own executable is Apple-signed. Processes whose own executable is signed by
another developer or unsigned (Homebrew tools, your own builds) stay visible,
and the group stays with its remaining processes, its figures and process
count covering only the members shown. An app group is hidden only when no
member remains; apps signed by another developer and unsigned ones stay. Both
options are remembered between launches, the toolbar's filter control shows
when one is on, and the summary bar says how many processes and apps are
hidden. Hidden rows stay hidden while searching.

Quit asks the app or process to close as it normally would; Force Quit stops
it at once. The **macOS** group cannot be quit as a whole, since it includes
the processes that keep your session running, and neither can one of its areas,
nor **Widgets and Extensions**, although each app inside can.
Quitting a project lists its
processes in the confirmation and closes those alone: the app itself keeps
running. Quitting a process that holds others in its row quits that process
alone, and the confirmation says so.

**Quit and Reopen…** asks the app to quit, as its own Quit command does, waits
for its main process to exit and opens the same bundle again. It never forces
the app: if it is still running after 30 seconds, for example because it is
asking about unsaved changes, monirust says so and stops waiting, and the app
is not opened when it quits later. Quitting monirust, or quitting the app from
monirust, during the wait also cancels the reopening. An app that opens again
by itself is left alone, so there are never two copies. It is available on app
rows whose app is open once, runs as you and has a Dock icon; not on
processes, projects, the **macOS** group, **Widgets and Extensions**, Finder,
monirust itself, apps that
launchd keeps running, or apps whose bundle is no longer there.

**Get Info** opens a sheet on the main window with four parts: identity and
origin (name, PID, app, parent and responsible process, user, executable path,
arguments, when it started and how long it has run), signature and provenance
(who signed the executable, bundle identifier and version), live usage (% CPU,
CPU time, memory and threads, updated every sample in every view) and actions:
Show in Finder, Search the Web (in the default browser, leaving the sheet open;
not on the macOS group nor on **Widgets and Extensions**), Copy every field as text, and Quit… (which opens the
same confirmation as the toolbar and menu). On an app row the sheet describes
the bundle: path, version, signature, number of processes and summed usage,
matching the row's visible members and naming any members the hide option
leaves out. On a project row it shows the project's name, app, folder, number
of processes and summed usage, and on an area of macOS the same without a
folder. A macOS process also says [what it does](#what-macos-processes-do). A
process that holds others shows both its own
usage and the total. Values are selectable; what macOS does not disclose, such as
another user's arguments, shows "—". If the process or app exits while the
sheet is open, it says so and keeps the last values readable. Only one sheet
is open at a time: Get Info, the Quit commands and Help › What's New are
disabled while any sheet is attached.

### Language

The window speaks English and Spanish. It follows the preferred languages of
your Mac, with English for any other language. Choose one in monirust ›
Language, or for monirust in System Settings › General › Language & Region ›
Applications: both change the same setting. A change applies the next time
monirust opens, and the menu offers to reopen it at once. The names of the apps
that come with macOS follow the language too; decimal separators follow your
region instead. Release notes and `monirust-cli`, with its JSON, are always in
English.

### Processes left behind by closed apps

When an app quits or crashes, a process it started can keep running. launchd
adopts it and its responsible app is gone, so without help it would drift into
a row of its own. monirust marks it **Abandoned** in its app's group when all
of these hold:

- it belongs to your user;
- its environment names an app bundle (`__CFBundleIdentifier`);
- its parent is launchd and its responsible process has quit;
- its stdin, stdout and stderr are all pipes or sockets whose other end is
  closed.

A process writing to a file (`nohup`), a terminal or `/dev/null` is never
marked. Hover over a marked row for the reason and how long it has been
running.

The toolbar button that appears with their count opens the clean-up sheet,
where they start ticked (processes hidden by Hide macOS Processes or Hide
Apple Apps are neither counted nor listed as abandoned).

To stop a program from ever being marked, right-click its process row and
choose **Never Mark as Abandoned**. The choice is stored by executable path
and arguments, survives restarts, and can be undone from the same menu.

### Clean up

View › **Clean Up…** gathers in one sheet what may be worth a look. Being
listed is no proof that something should be quit.

- **Leftovers:** the abandoned processes, and other programs left running or
  holding much memory without doing anything.
- **Unknown:** programs that belong neither to an app nor to macOS, and apps
  that are unsigned or in an unusual folder.
- **Startup:** what starts by itself with the Mac or when you log in, gathered
  by who made it. A switch turns what is yours off, also after a restart, and
  on again; monirust asks first. What is installed for the whole Mac or part of
  macOS is listed but cannot be changed. The apps you open at login from System
  Settings are not listed.

Only the abandoned processes start ticked, and nothing is quit until you click
**Quit Ticked**, which quits only what is ticked in the section you see.
monirust then checks each ticked process again, skips any that
is no longer the one listed, asks the rest to quit, and says what happened to
each. Only an abandoned one is stopped by force, if it has not closed after a
few seconds, and its row says so beforehand. The button with an *i* in each row (⌘I) shows the technical
details. No file is ever changed or deleted. The lists are those of
`monirust-cli candidates`, `unknown` and `launch-items`.

### Command line

The same table, printed once to the terminal, plus commands to inspect and
clean up processes. The CLI ships inside the app at
`/Applications/monirust.app/Contents/MacOS/monirust-cli`; both installers link
it onto your `PATH` as `monirust-cli`. From a checkout:

```sh
cargo run --release --bin monirust-cli                     # groups sorted by memory
cargo run --release --bin monirust-cli -- --cpu            # sorted by CPU
cargo run --release --bin monirust-cli -- --expand         # list what is inside each group, helpers under their tool
cargo run --release --bin monirust-cli -- --top 15         # only the first 15 groups
cargo run --release --bin monirust-cli -- --filter brave   # only matching groups and processes
cargo run --release --bin monirust-cli -- --hide-macos     # drop the macOS group
cargo run --release --bin monirust-cli -- --hide-apple     # drop apps whose code is signed by Apple
cargo run --release --bin monirust-cli -- --json           # the list as versioned JSON
cargo run --release --bin monirust-cli -- summary --json
cargo run --release --bin monirust-cli -- inspect 1234 --json
cargo run --release --bin monirust-cli -- unknown --json
cargo run --release --bin monirust-cli -- candidates --json
cargo run --release --bin monirust-cli -- launch-items --json
cargo run --release --bin monirust-cli -- launch-items disable --dry-run <label>
cargo run --release --bin monirust-cli -- launch-items disable <label>
cargo run --release --bin monirust-cli -- launch-items enable <label>
cargo run --release --bin monirust-cli -- quit --dry-run <token>
cargo run --release --bin monirust-cli -- quit <token>
```

| Command | What it answers |
| --- | --- |
| `list` (default) | Today's table and flags, plus `--json`. |
| `summary` | Whole-machine CPU, memory and swap. |
| `inspect <process>` | Everything known about one process: identity, ancestors up to launchd, responsible app, user, path, arguments, start time, code signature, usage, the launch item that started it, if any, and what it does if it is one of macOS's. |
| `unknown` | Processes that belong neither to an app nor to macOS, and apps that are unsigned, ad hoc signed, with a signature that could not be read, or running from temporary folders, Downloads or hidden directories, each with its reasons. |
| `candidates` | What could be cleaned up, each with reasons and the memory it would free: zombies, standalone processes whose parent app or terminal exited and whose responsible process is gone, groups of identical leftover standalone processes (same executable path and arguments, also meeting another reason), and heavy idle standalone processes (never app processes). |
| `launch-items` | Launch agents and daemons from the Library property lists: label, defining file, program, signer, loaded/running state and PID, and reasons when the program is missing, unsigned or flagged by `unknown`. |
| `launch-items disable <label>` / `launch-items enable <label>` | Stop a launch agent of the current user and keep it stopped, or undo it; `--dry-run` prints the exact `launchctl` commands. |
| `quit <process>…` / `quit --group <name\|bundle>` | Polite quit (regular apps are asked to quit as from their Quit menu; other processes get `SIGTERM`), or `--force` with `SIGKILL`; `--dry-run` prints `would_quit` and signals nothing. |

Every command accepts `--json`; each object carries `"schema_version": 1` and
`--help` on the command lists its fields and exit codes. In `list`, a process's
`name` is its executable, `display_name` the name the table shows and `project`
the folder of its project, or `null`. `branch` is the one it works on, when its
project has processes in several worktrees, and `held_by` the PID of the process
whose row it is folded into; both are `null` otherwise. Each group lists its `projects` with their
totals, and the macOS group its `areas`; `area` is that of a macOS process. Usage errors under
`--json` also print JSON with a non-zero exit. `quit` names processes by the
token the JSON gives them (`PID:START_NS`, so a reused PID is never hit); a
bare PID is accepted only with `--dry-run`. It asks regular apps to quit
through AppKit (`asked_to_quit`, so they can save documents and their helpers
follow; with `--group` those helpers are reported as `follows_app`), sends `SIGTERM` to other processes, and refuses other users'
processes, the macOS group, itself and its own ancestors with distinct exit
codes and messages. `--group` accepts a name or bundle path; a name matching
more than one group exits 2 with `ambiguous_group`, and a group containing
`monirust-cli` or one of its ancestors is refused whole. Every process is
reported as quit, would quit, asked to quit, follows app, already gone or refused. The CLI
never needs root and never deletes files.

`launch-items` reads the property lists in `~/Library/LaunchAgents`,
`/Library/LaunchAgents` and `/Library/LaunchDaemons` (XML or binary, through
CoreFoundation) and combines them with `launchctl` for loaded/running state and
PID; `--all` adds Apple's items in `/System/Library/LaunchAgents` and
`/System/Library/LaunchDaemons`. Symlinks in `~/Library/LaunchAgents` are
ignored, so a link pointing elsewhere does not become a user agent; the
root-owned folders follow them, because macOS ships some Apple agents (Safari's)
as links into its cryptexes, and a job loaded from a cryptex counts as Apple's. It flags a
program that is missing, unsigned, signed ad hoc, or in a temporary, Downloads
or hidden directory, using the same reason IDs as `unknown`. The user's home
directory comes from the user database (`getpwuid(getuid())`), not `$HOME`; if
the canonicalised `~/Library/LaunchAgents` equals or lies inside
`/System/Library`, `/Library` or another protected launch directory, the
command refuses with reason `untrusted_home` (exit 3 or 4); if the home folder
cannot be determined it stops with `home_unavailable` (exit 1). `disable` and `enable` touch only the current user's agents in
`~/Library/LaunchAgents`, with `launchctl disable`/`enable` and
`bootout`/`bootstrap`; no file is edited or deleted, and `enable` reverses
`disable`. Machine-wide items in `/Library` and Apple's items in
`/System/Library` are listed (Apple's with `--all`) but refused for changes
with distinct exit codes (3 and 4; see `launch-items --help`). A label that is
not a plain name (empty, with a slash, a space or a control character, or
starting with a dash) is refused with reason `unsafe_label` (exit 5), because
`launchctl` would act on another item: it reads `X/anything` as `X`. A label that
also exists in either protected scope is refused even when a user plist uses
it. Before changing a loaded job, `launch-items` checks that `launchctl print
gui/<uid>/<label>` reports the user's plist (canonicalised); otherwise it
refuses with reason `plist_mismatch` and changes nothing. If `disable` succeeds
but `bootout` fails, the result is `failed` with reason `disable_override_set`,
`applied_commands` lists the commands that took effect, and the message says
the disable override is already in place and how to roll it back. `enable` waits
up to 8 seconds for an item that is still stopping; if it has not stopped by
then nothing is changed (`failed`, reason `still_stopping`). It reports success
only if `launchd` has the item loaded afterwards. `inspect`
names the launch item that started a process when it can find one.

`cargo install --path .` installs both `monirust` and `monirust-cli`.

### For agents

`monirust-cli --json` is built for scripts and coding agents: outputs are
stable, versioned (`"schema_version": 1`) and every `--help` explains the
fields, reason IDs and exit codes.

A typical cleanup loop:

1. Find work: `monirust-cli unknown --json` (strangers) or
   `monirust-cli candidates --json` (possible leftovers, with memory freed).
2. Check what it is: `monirust-cli inspect <process> --json`.
3. Preview: `monirust-cli quit --dry-run <token> --json`.
4. Act: `monirust-cli quit <token> --json` (or `quit --group <name|bundle>` for
   a whole monirust group; for a `candidates` group entry, quit each member
   token instead).
5. If it starts again, check `launch_item` in the inspect output and stop its
   source: `monirust-cli launch-items disable --dry-run <label> --json`, then
   `monirust-cli launch-items disable <label> --json`.

`unknown` and `candidates` include tokens in their JSON, so an agent can go
from finding to quitting without parsing the human tables. `quit` refuses
anything unsafe before sending a signal, so a dry run previews the same
refusals and exit codes as the real command. `launch-items disable` and
`enable` likewise refuse machine-wide and Apple items before running anything,
so a dry run shows the same refusal and exit code.

## How processes are grouped

Each process goes to the first rule that matches:

| # | If… | It joins… |
| --- | --- | --- |
| 1 | its executable is inside an `.app` bundle | that app, taking the outermost bundle so nested helper apps join their parent |
| 2 | the process macOS holds responsible for it belongs to an app | that app |
| 3 | one of its ancestors belongs to an app | that app |
| 4 | the `__CFBundleIdentifier` in its environment resolves to an installed, user-facing app | that app |
| 5 | it is an operating system process | the single **macOS** group |
| 6 | none of the above | a group named after the executable |

Agents that macOS ships as bundles under `/System/Library/`, such as Dock or
Control Center, or updates on its own under `/Library/Apple/` do not count as apps
under rule 1; Finder does. Their bundle identifiers are ignored under rule 4 too.

Rule 2 is why a system service working for your browser is charged to the
browser, and rule 3 is why everything you start from a terminal is charged to
that terminal. Rules 1–3 keep priority over rule 4, which attaches processes
launchd adopted or detached themselves to the app whose environment they
carry. Rule 6 is where an unknown process stands out on its own row.

### Apps with only extensions running

macOS runs the widgets and other extensions of apps nobody opened. The window
gathers those apps in one row, **Widgets and Extensions**, so the others are the
ones you have open. It shows the sum of its apps and is sorted like any other row;
inside, each app keeps its own row, with its commands. When you open one of them
its row moves out, extensions included, and back in when you close it.

An app is there when at least one of its processes runs from an `.appex` inside its
bundle and every other one does too or is a system service working for it. A
helper or a login item of the app counts as the app running. The totals, the count
of apps and `monirust-cli` do not change: there each app is on its own.

### Projects inside an app

Within an app, processes that work in the same Git repository are put together
under a row with a folder icon and the repository's name. The app's total does
not change. Projects come first, then the app's other processes; the selected
column sorts each of the two blocks.

- **Which repository.** The one that holds the process's working folder. All the
  linked worktrees of a repository count as that repository; a submodule is a
  repository of its own. A process whose own folder is in no repository joins the
  project of the closest process that started it, within the same app.
- **Helpers go with their tool.** The processes that come from another in the
  same app and project are folded into its row, which shows the total of them
  all. A shell holds nothing unless it runs a script, so the tools you start in a
  terminal tab stay in sight. When a process exits, those it held get rows of
  their own.
- **Which branch.** When an app has processes in several worktrees of a project,
  each one shows the branch it works on (`node — fix/login`), or the short
  commit if none is checked out. A folded process shows it only if it differs. It
  can take about ten seconds to notice a change.
- **What stays outside.** The app's own main process, always, and any process
  with no repository. Programs outside any app have no projects, and the
  **macOS** group has [areas](#what-macos-processes-do) instead.
- **Names.** Two repositories with the same name in one app show their parent
  folder too: `api (acme)` and `api (globex)`.
- **Your home folder is not a project**, even if it is a Git repository, as with
  some dotfiles setups. Otherwise it would take in everything below it.

**monirust never asks for access to your folders to do this.** It decides from
the path alone, without touching the disk, that it will not look inside Desktop,
Documents, Downloads, Movies, Music, Pictures, the Trash, `~/Library` (iCloud
Drive and other cloud drives included), any network or removable volume, or
anything under `/Volumes`. Processes working there show without a project, and a worktree
whose main repository is there shows no branch. It
finds repositories by reading a few small files and never runs `git`. If your
home folder is reached through a symbolic link, both of its paths are treated as
home.

### What macOS processes do

macOS runs hundreds of processes of its own, with names like `rapportd` or
`cfprefsd`. The **macOS** group gathers them by what they do: Search, Siri and
Apple Intelligence, Photos, Sound and Media, iCloud and Apple Account, Contacts,
Calls and Calendar, Network, Security and Privacy, Desktop and Windows, Files and
Disks, Devices, Location and Find My, Diagnostics, and System. Each area is a row
with its totals, sorted, opened and searched like a project, and together they
add up to the group.

- **One sentence each.** The tooltip of a known process and its Get Info say what
  it does, in the language of the window. The sentences come with monirust;
  nothing is looked up online. A service of macOS that an app uses, such as the
  one that decodes video, has its sentence inside the app too.
- **Never a guess.** Each one was written from a page somebody published: the
  system manual, Apple's site or another public source, noted beside it in
  `src/known/entries.rs`. A process without such a page goes to
  **Other**, always the last row.
- **Extensions, by their kind.** Widgets, wallpapers, System Settings panels and
  other extensions of macOS declare what they extend in their own bundle. One
  without a sentence of its own gets that of its kind, such as “Adds a panel to
  System Settings”, and no more. The kinds and their sources are in
  `src/known/extensions.rs`.
- **The rest, from the manual.** For a process of the **macOS** group that
  monirust does not explain, Get
  Info looks for its page in the manual that comes with macOS and quotes it, in
  English. If there is none, or it says nothing useful, it says the process is
  not known.
- **Only Apple's own.** The file has to be in a folder macOS protects, so another
  program that takes the name of a system process is not explained as if it were
  it.

monirust does not say whether a process should be running or how much it should
use.

### OrbStack's containers

[OrbStack](https://orbstack.dev) runs every container inside one virtual
machine, which macOS sees as a single process, `OrbStack Helper`. Open
OrbStack's row and that process gives way to what is inside it:

- **Projects**, one row for each Docker Compose project, named after the Git
  repository and branch it was started from (`storefront — fix/login`), or its
  folder if no branch is checked out. If the folder is gone, is in no repository
  or is one monirust [does not look into](#projects-inside-an-app), the row has
  the project's name in Compose. Two projects never share a row.
- **Containers**, by the name of their service, or their own if they belong to no
  project. Only those running or paused.
- **Linux virtual machine (the rest)**, always last: what the machine uses beyond
  its containers, such as Linux itself, its cache and memory it has not returned
  to macOS. It shows "—" when it cannot be worked out.

Memory is counted as `docker stats` does, without the file cache that can be
dropped, and 100 % CPU is one core. The CPU of a container appears with the
second reading. A project says how many containers it has under Processes. The other
figures show "—", since they are not asked for.
OrbStack's own total is still the one macOS gives and does not change.

**Stop Container…** and **Stop Containers…** ask first, naming each container.
The question names the project too, and adds the engine's own name of a container
when another one shown would read the same. monirust checks that each one is still
there and has not started again since you were asked, asks for the same stop as
`docker stop`, and says what became of each. If it cannot tell when one started, it
leaves it running and says so. Until the stop ends, monirust does not update or
change its language, and asks before it quits.
Nothing is deleted: you can start them again from OrbStack or the terminal.
Containers are not processes, so Quit and Force Quit do not apply to them.

**What monirust asks OrbStack for.** Three things, through its local socket,
`~/.orbstack/run/docker.sock`: the list of running containers, the usage of each,
and the stop you confirm. It asks only while OrbStack's row is open and the window
can be seen, every two seconds, and gives up after three. Each answer is
shown with the window's next refresh. The environment,
commands and mounts of a container are never shown or kept. If there is no answer,
or one that makes no sense, the row looks as it does without this. The socket must
be yours and not a link to somewhere else.

**What it costs.** With 14 containers and the row open, monirust took about half a
point more of one core, and OrbStack about six more: some 19 % instead of 13 %.
OrbStack pays about the same whether it is asked every two seconds or every eight.
Closed, nothing is asked.

<sub>Release build, on a Mac in use with 577 processes and its display asleep, so what
drawing the rows takes is not included. The figures of OrbStack vary by several points
from one spell to the next, also when nothing is asked.</sub>

## How apps are named

An app goes by the name of its file, without `.app`. In the window, the apps that
come with macOS, in `/System/Applications`, have the name Finder gives them
instead, in the language of the window: `FindMy` is Find My, or Buscar in Spanish.
Search finds them by either name. Apps of other developers always keep the name of
their file, as any app could declare the name of another one.

`monirust-cli`, its JSON and `--group` use the name of the file in every case, so
scripts do not depend on the language. So does **Search the Web**.

## How processes are named

A process row shows the file name of its executable, except when that says
little about what is running:

| Executable | Shown | Example |
| --- | --- | --- |
| Named only after a version | what the program calls itself (`argv[0]`), if it is one plain name or an absolute path without spaces | `2.1.357` → `claude` |
| `node`, `python`, `ruby`, `perl`, `sh`, `bash`, `zsh` | the file name of the script, when it comes first | `node` → `e2e-server.mjs` |
| The same, running a tool monirust knows | the tool, with its subcommand when that is known too | `node` → `playwright test` |
| Started with a known Chromium `--type=`, as the helpers of many apps are | the executable and its role | `Acme Helper` → `Acme Helper (GPU)` |
| Started by a browser for one of its extensions, unless it is a tool inside an app | the executable and Browser Extension | `acme` → `acme (Browser Extension)` |
| An app's own, named after a release channel (`stable`, `beta`, `nightly`…) | the name of the app | `stable` → `Acme` |
| Inside an app, started by another process of the same file | the name and Helper, while that process runs | `Acme` → `Acme (Helper)` |
| An app extension with a generic name | the executable and what it is for: Notifications, Siri, Widget or Share | `ServiceExtension` → `ServiceExtension (Notifications)` |

The roles are GPU, Renderer, Utility, Plugin, Zygote and Crash Handler. A utility
that monirust knows says what it is for instead: Network, Storage, Audio, Video
Capture or Tracing; and a renderer that runs browser extensions adds Extension. A
name that ends in parentheses gets the role inside them, as in
`Acme Helper (Beta, GPU)`, and one that already says its role stays as it is.

What an extension is for is read once from its bundle, never in a folder that
macOS guards. Programs outside any app, such as system extensions, keep their
name.

**Arguments are never shown as they are**, because they can hold passwords and
tokens. A role is always monirust's own word for a value it knows, and the address
of a browser extension is left out. A
script gives its name only when it is the first thing after the interpreter;
monirust does not interpret options. With any option before it, as
in `python -u app.py` or `node --inspect app.js`, or when the interpreter has
changed its own title, the row shows the executable's
name, as it does for inline code (`-e`, `-c`), an address or anything else in
doubt. `bun` and `deno` always keep their own name, because their first argument
can be a subcommand, a task or nothing they run. Only
**Get Info** and `monirust-cli inspect` show a process's arguments, for the one
you ask about.

The name changes nothing else: groups, the path in the tooltip, the abandoned
list and `quit` work as before, and search finds a process by either name.
**Search the Web** always sends the executable's name, never the script's, which
could be private; the menu says which name it will search for.

## Known limitations

- **System processes show no usage figures.** monirust runs without root, and
  macOS only exposes per-process CPU, CPU Time, Threads, memory, Compressed
  Memory, disk bytes read and written and power for your own processes. Processes
  owned by root or other users are still listed and grouped, with "—" in the
  usage columns; a group that mixes both shows the sum of the readable ones.
  If IOKit exposes no block-storage statistics, the Disk view's machine figures
  show "—".
- **Per-process network figures come from a private macOS framework.** macOS
  has no public per-process network counter; the Network view reads one through
  Apple's private `NetworkStatistics.framework` (the one Activity Monitor and
  `nettop` use), loaded at runtime and never called unless every symbol it
  needs is present. If the framework or a symbol is missing, per-process
  network columns show "—" and the machine totals remain. Without root the
  framework reports only your own processes' sockets, so processes owned by
  other users (including many in the **macOS** group) show "—" in the
  per-process Network columns and count as unreadable in their group's tooltip,
  like the other usage columns; a process of yours with no connections shows
  0. The Network view makes no network connection itself, and its counters are
  read only while it is shown and the window is visible.
- **Network totals have limits.** Whole-machine Data Sent and Data Received
  are the 64-bit interface counters since boot from the public
  `net.link.generic` MIB, excluding loopback, as Activity Monitor reports them.
  Per-process Sent/Received Bytes count TCP and UDP connections seen since the
  Network view started; they reset when the view is left or the window is
  hidden. The first sample after showing the view or a new process shows totals
  and "—" for rates until the next sample.
- **Intel Macs show no power figures.** Their kernel does not count energy per
  process, so the Energy view's Power column shows "—" for every process, as it
  does on a macOS too old to have the counter.
- **GPU figures come from keys that Apple does not document.** They were checked
  only on an M1 Pro with macOS 27. Another chip, an Intel Mac or a later macOS
  may lack them or name them differently; the GPU view then shows "—". A Mac with several GPUs,
  which could not be tried either, adds up the time of all of them, and 100 % is
  all of them together: with two, one that is fully busy reads 50 %.
- **Short GPU work can be missed.** What a client does between the last reading
  and closing is not counted, nor is what a command queue does between the last
  reading and its release. One made and released between two readings is never
  seen: an app that makes a new queue for each piece of work can read close to 0.
  And when a new queue takes the place of another and has already worked for
  longer than it, both look like the same one, so the older one's time is missing.
  A single piece of work counts when it ends: one that takes
  longer than two seconds shows nothing until then, and at most 100 % after.
- **Long GPU work reads too low while something else uses the GPU**, drawing the
  screen included. On the M1 Pro, one long piece of work that took 16–19 % by
  Metal's own time read 10–13 % beside only the desktop and 1.4–2.0 % beside
  another load, while the same work in 16 short pieces read almost right. The
  driver gives the missing time to no process, so GPU Use is low too.
- **Preventing Sleep names the process that holds the assertion**, as `pmset`
  does. Some system services hold one on behalf of an app: while an app plays
  audio, `coreaudiod` in the **macOS** group is the one that says Yes.
- **Repositories in guarded folders are not projects.** One kept in Documents
  or on an external disk is not looked for, because reading it would make macOS
  ask you for access. A process started by one that has since quit also loses the
  project it took from it, unless its own folder is in the repository.
- **Containers are OrbStack's only.** Docker Desktop and other engines are not
  read, nor are OrbStack's Linux machines, which count in the rest. Search finds
  a container only while OrbStack's row is open. If a search leaves that row out,
  nothing is read, and a container that starts meanwhile is not found until the
  search changes.
- **Up to 256 containers.** With more running, none is shown and OrbStack's row
  looks as it does without this.
- **A restart is told by the age of a container**, which the engine gives in
  words such as "Up 3 hours". One that had only just started when you were asked,
  and starts again within seconds, may be taken for the same.
- Processes of other users cannot be quit.
- A group that disappears from the table, because a search hides it or its
  last process exits, comes back collapsed.
- `launch-items` lists property-list-backed launch items. Login items managed
  in System Settings by apps (`SMAppService`) have no property list and are not
  listed.

Open work is tracked in the [issues](https://github.com/alberba/monirust/issues).

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Every pull request also builds the app with `scripts/bundle.sh`. Run it yourself
when you change `scripts/`, `assets/`, `examples/` or `Cargo.toml`.

How the app looks and behaves, and why, is in [DESIGN.md](DESIGN.md), an index
of the topic files in [`docs/design/`](docs/design).
User-facing release notes for each version live in
[`release-notes/`](release-notes/README.md), where their writing rules are
documented too. Agents start at [AGENTS.md](AGENTS.md), and reviews follow
[CODING_STANDARDS.md](CODING_STANDARDS.md).

## License

[MIT](LICENSE)
