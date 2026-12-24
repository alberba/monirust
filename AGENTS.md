# monirust

A process monitor for macOS: a window (`src/app/`) and `monirust-cli`
(`src/bin/monirust-cli/`) over one library. It runs on its owner's own Mac,
next to the copy they use every day.

## The owner's Mac is not a test bench

- **Work only on what you started.** Quit, signal, disable or change only your
  own throwaway processes, launch agents and app copies. Read the rest.
- **Try the window in an isolated copy** with its own bundle identifier, so
  that it has its own preferences and never replaces the running monirust.
  `scripts/try-window.sh` makes, drives, measures and removes it: see `--help`.
  Never start `monirust` from `target/`, nor a test binary in `target/debug/deps`
  by hand: `monirust-*` there is also the real app. Run tests with `cargo test`.
  System settings stay as they are.
- **Leave nothing behind.** Remove your copies, preferences, agents and scratch
  files, also when a trial fails, and report whatever could not be removed.
- **Capture only your own window, showing invented data.** What people publish
  here (issues, pull requests, tests, captures) is public: use made-up
  projects, branches, paths and command lines.

## Limits of the app

- **macOS must never ask for access because of monirust.** Clippy refuses a disk
  access and says what to use. It sees only the calls named in
  `clippy.toml`: clear the path with `disk::may_read` before giving it to any
  other of AppKit or Foundation, the Security framework or another program.
- **A raw argument can hold a password.** It is shown only where someone asks
  for one process's details: Get Info and `inspect`. Names, lists, JSON, logs
  and web searches carry the cleaned name.
- **Being light is a feature.** Read a figure only while something shows it,
  and measure CPU against `main` when you touch the refresh.

## Where things are

- [DESIGN.md](DESIGN.md): before changing what monirust shows, reads or does.
  Read that index, then only the topic files in `docs/design/` that its table
  gives for the files you change.
- [CODING_STANDARDS.md](CODING_STANDARDS.md): before writing or reviewing code.
- [README.md](README.md#development): the checks to run before a push.
- [release-notes/README.md](release-notes/README.md): before writing one.

A screen that does not exist yet starts as a mock-up that the owner approves.
Code, commits, issues and pull requests are in English; the owner merges.
