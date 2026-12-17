<div align="center">

<img src="assets/icon.svg" width="96" height="96" alt="monirust icon">

# monirust

**The activity monitor that shows what each app really costs.**

One row per application, with the CPU and memory of all its processes added up.<br>
Native, written in Rust, and lighter than the tool it replaces.

[![Checks](https://github.com/alberba/monirust/actions/workflows/ci.yml/badge.svg)](https://github.com/alberba/monirust/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform: macOS 11+](https://img.shields.io/badge/platform-macOS%2011%2B-lightgrey.svg)
![Built with Rust](https://img.shields.io/badge/built%20with-Rust-orange.svg)

</div>

---

## The problem

Open Activity Monitor with a browser running and you get this:

```text
Google Chrome Helper (Renderer)      0.3    228.6 MB
Google Chrome Helper (Renderer)      0.0    217.2 MB
Google Chrome                        1.1    421.1 MB
Google Chrome Helper (GPU)           0.3    219.4 MB
Google Chrome Helper (Renderer)      0.0    188.3 MB
…30 more rows, scattered across a list of 600
```

How much memory is the browser using? You would have to find every row and add
them up. And a process that does not belong hides easily among hundreds.

monirust answers the question directly:

```text
  Name                    % CPU      Memory   Processes
› Docker Desktop            5.9     4.56 GB           2
› Google Chrome             2.2     3.32 GB          35
› Slack                     0.0     2.39 GB          15
› macOS                     9.8     2.21 GB         401
› Spotify                   0.3    304.2 MB           9
```

<sub>Illustrative output.</sub>

On the Mac where it was built, about **600 processes become 36 rows**.

## Features

- **One row per app.** Icon, total % CPU, total memory and process count.
  Expand a row to see every process and its PID.
- **Looks like it belongs.** A real AppKit window with system colours, light
  and dark mode, and the layout you already know from Activity Monitor.
- **Sort and search.** Click any column header; press ⌘F to filter by name or
  PID.
- **System summary.** CPU split, memory used, cached files and swap below the
  table.
- **Quit or force quit** a single process or a whole app, after a confirmation.
- **Honest memory figures.** It reports the physical footprint, the same
  number as Activity Monitor's Memory column, so adding helpers up does not
  count shared memory twice.
- **No root, no installer, no background service.**

## Light by design

A monitor should not show up in its own list.

| | monirust | Activity Monitor |
| --- | --- | --- |
| Memory | 35–43 MB | 164 MB |
| CPU, window visible | 1.4–1.9 % of one core | 2.6 % (in the background) |
| CPU, window hidden | ~0 %, no sampling at all | — |

<sub>Measured once on an Apple Silicon Mac with about 600 processes. Your
numbers will differ.</sub>

How it gets there:

- **Native AppKit** through [`objc2`](https://github.com/madsmtm/objc2): no
  web view, no GUI toolkit, no threads of its own.
- **It sleeps when you are not looking.** Sampling runs every two seconds only
  while the window can be seen, and stops when it is hidden, minimised or
  covered by another window.
- **Read once, reuse.** A process's name, path, group and icon are read when
  it first appears. Later samples cost one identity check per process, which
  also catches reused PIDs, plus one usage read.
- **Rows are updated in place.** Only the figures that changed are redrawn, so
  the selection, expanded groups and scroll position stay put.

A full refresh takes between 1.5 and 6 ms. Set `MONIRUST_DEBUG=1` to log the
cost of each one to standard error.

## Install

Requires macOS 11 or later and a [Rust toolchain](https://rustup.rs). The
Xcode Command Line Tools are enough; full Xcode is not needed.

```sh
git clone https://github.com/alberba/monirust.git
cd monirust
scripts/bundle.sh                         # builds target/release/monirust.app
cp -R target/release/monirust.app /Applications/
```

There are no prebuilt downloads yet. The bundle you build carries an ad hoc
signature, which is fine for your own copy.

## Usage

Open `monirust.app`, or run it from the checkout with `cargo run --release`.

| Action | How |
| --- | --- |
| See an app's processes | Click the disclosure triangle |
| Sort | Click a column header; click again to reverse |
| Filter | ⌘F, then type part of a name or a PID |
| Quit a process or app | Select it, then the toolbar's Quit button, View › Quit Process… (⌥⌘Q) or the right-click menu |

Quit asks the app or process to close as it normally would; Force Quit stops
it at once. The **macOS** group cannot be quit as a whole, since it includes
the processes that keep your session running.

### Command line

The same table, printed once to the terminal:

```sh
cargo run --release --bin monirust-cli                     # groups sorted by memory
cargo run --release --bin monirust-cli -- --cpu            # sorted by CPU
cargo run --release --bin monirust-cli -- --expand         # list the processes inside each group
cargo run --release --bin monirust-cli -- --top 15         # only the first 15 groups
cargo run --release --bin monirust-cli -- --filter brave   # only matching groups and processes
```

`cargo install --path .` installs both `monirust` and `monirust-cli`.

## How processes are grouped

Each process goes to the first rule that matches:

| # | If… | It joins… |
| --- | --- | --- |
| 1 | its executable is inside an `.app` bundle | that app, taking the outermost bundle so nested helper apps join their parent |
| 2 | the process macOS holds responsible for it belongs to an app | that app |
| 3 | one of its ancestors belongs to an app | that app |
| 4 | it is an operating system process | the single **macOS** group |
| 5 | none of the above | a group named after the executable |

Agents that macOS ships as bundles under `/System/Library/`, such as Dock or
Control Center, do not count as apps under rule 1; Finder does.

Rule 2 is why a system service working for your browser is charged to the
browser, and rule 3 is why everything you start from a terminal is charged to
that terminal. Rule 5 is where an unknown process stands out on its own row.

## Known limitations

- **System processes show no figures.** monirust runs without root, and macOS
  only exposes CPU and memory for your own processes. Processes owned by root
  or other users are still listed and grouped, with "—" in the usage columns;
  a group that mixes both shows the sum of the readable ones.
- Processes of other users cannot be quit.
- A group that disappears from the table, because a search hides it or its
  last process exits, comes back collapsed.
- The first refresh after the window becomes visible again shows the average
  CPU use over the time it was hidden.

Open work is tracked in the [issues](https://github.com/alberba/monirust/issues).

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
scripts/bundle.sh
```

The visual rules live in [DESIGN.md](DESIGN.md).

## License

[MIT](LICENSE)
