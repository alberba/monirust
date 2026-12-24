# Quitting

## Quit button and command

SF Symbol `xmark.octagon`, label "Quit". Also View › Quit Process… (⌥⌘Q) and the row's context menu. Enabled only when the selected row is a process of the current user, or a group or project with at least one such process. The **macOS** group can never be quit as a whole, nor an area of it: it contains `loginwindow`, and quitting it would log the user out. Nor can **Widgets and Extensions**, whose apps have nothing else in common; each one inside can.

## Confirmation sheet

`NSAlert` as a window sheet, warning style. Buttons, in order: **Quit** (default, Return), **Force Quit**, **Cancel** (Escape).

- Title: `Quit “Safari” and its 12 processes?` or `Quit “node” (PID 4242)?`
- Body: what Quit does (asks the app or process to close as it normally would), what Force Quit does (stops it at once, unsaved changes are lost), and how many processes belong to another user and will keep running. A group row stands for the whole app: quitting it also quits members that Hide Apple Apps keeps out of the table, and the body says how many.
- A process row that holds others: the title names that process alone, and the body says that only it is quit and how many started from it are not.
- A project row: `Quit “storefront” and its 5 processes?`, a scrollable list of `name (PID n)` with every process in it, held or not, and a body that says the app itself keeps running. Each process is signalled on its own after its identity is checked again, and the app's main process never is.
- If some processes refuse for lack of rights, a second sheet says how many and why.

## Quit and Reopen

View › Quit and Reopen…, below Quit Process…, and the same place in the row's context menu; no shortcut and no toolbar button. Like the Quit command it keeps its title and is disabled where it does not apply. Enabled only on an app row whose bundle exists (in a folder macOS guards or on another volume the disk is not read, and opening it reports a missing one) and which has exactly one main process, of the current user, that is a regular app (one with a Dock icon). Any other app could only be stopped with a signal, which would not let it ask about unsaved changes. Never on a process, a project, the **macOS** group, **Widgets and Extensions**, monirust itself, Finder or anything else under `/System/Library/`, an app that launchd runs as one of its own jobs (it may start it again), an app running from an App Translocation path, or an app open several times, as the row does not say which copy is meant.

- **Confirmation:** `NSAlert` sheet, warning style: `Quit “Safari” and open it again?`. Buttons: **Quit and Reopen** (default, Return), **Cancel** (Escape). There is no Force Quit here, nor in anything that follows. The body says that the app can ask about unsaved changes and what happens if it stays open.
- **Wait:** only the main process is asked to quit, after its identity is checked again. monirust looks four times a second whether that same process is still there, and for at most 30 seconds, counting time asleep: enough to shut down a large app or answer a question, and short enough that the app coming back is no surprise. The window stays usable. Meanwhile Quit and Reopen and Language are disabled.
- **Opening:** through Launch Services, at the bundle path the app was running from, checked again at that moment. If the app is already open again, nothing is opened.
- **Not reopened:** a sheet titled `“Safari” was not reopened` says why: it did not quit in time, it could not be asked, it quit too late, its bundle is gone, or macOS could not open it (with its reason). If another sheet is open, this one follows it. In every case the reopen is dropped for good.
- **Cancelling:** quitting the app with the Quit command during the wait drops the reopen, as the latest order wins. If the app has quit and come back by the time Quit is clicked, the new copy is left open and a sheet says so. Quitting monirust drops the reopen too, since nothing of it stays running; an update of monirust does not start during the wait, and a sheet says why.
