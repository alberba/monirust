# Coding standards

What a reviewer checks here beyond the compiler, clippy and the design rules in
[DESIGN.md](DESIGN.md) and its topic files. Each one comes from a fault that
reached a review.

## Safeguards

- **Every safeguard has a test that goes red without it.** Remove the
  safeguard, see the test fail, put it back, and list in the pull request the
  ones you tried. `scripts/without.py` does this in a copy: see `--help`.
- **Green tests are no reason to remove a precaution.** They run on one macOS
  version. Remove one only when Apple's documentation makes it unnecessary, and
  otherwise leave a comment that says what it guards against.
- **Decide again at the moment of acting.** Between the list and the click a
  process can end, its number can go to another one, and a file can change.
  Compare its identity (`sys::Identity`) before signalling, and the file before
  changing what it declares.
- **What is unknown is not safe.** A state that could not be read is shown as
  unknown and allows no action. "Not seen" and "gone" are different answers.
  An error is not an absence: when a link, a folder or a file cannot be read,
  only "not found" says that nothing is there.
- **Open exactly what was cleared.** A check returns the path it walked, and the
  caller opens that one. A path changed as text after the check has not been
  checked.

## Text from outside

Names, arguments, branch names, property lists, manual pages and socket replies
are untrusted. Clean control characters, limit the length, and pass them to
another program only as separate arguments, after refusing what that program
could read as an option or a path.

## The main thread

Reading a signature, a manual page, a socket or another program's output can
take seconds. Do it on another thread with a time limit, and drop the answer if
what asked for it is no longer on screen.

## AppKit

- Give an outline a stable item for each row, and change it with the smallest
  set of insertions, removals and moves. `tests/outline.rs` drives a real
  outline through random steps: extend it when rows gain a new kind of parent.
- Say on every `unsafe` block why it holds.

## Tests

- A test that starts a process goes through `test_support::spawn_lock` in the
  library and `spawn` or `output` in `tests/cli.rs`. A pipe made by a parallel
  test can otherwise be inherited and stay open.
- A process that a test starts ends by itself within minutes, as a killed run
  stops nothing: give it a time limit or an input that closes with the test.
- Files of a test go in a `test_folder::TestFolder`, never straight in the
  temporary directory, and its preferences in a `prefs::TestDefaults`: a suite
  with any other name leaves a file in the Preferences folder for good.
- Wait for a condition with a limit, instead of sleeping for a fixed time.
- A failure you cannot explain is reported, even if the next run passes.

## Texts

Every text on screen goes in `src/texts.rs` in all its languages. The command
line stays in English. Agents and scripts read it: keep its JSON fields, reason
identifiers and exit codes, and add new ones beside them.

## Pull requests

- Add files by name and read `git diff --stat` against the base before pushing:
  a file nobody meant to touch has already been deleted that way.
- State what was not tried, and what is a deduction, apart from what was seen.

## Reviews

- A finding is a **must fix** when it is a wrong result that someone can reach, a
  loss in ordinary use, or a broken rule of this repository. The rest is
  **optional**.
- When a function shows a second gap of the same kind, ask for the rule that
  closes them all, not for one more case.
- Publish it as a comment review, since GitHub refuses an approval of one's own
  pull request: the verdict first, then each finding on its line.
- A later review starts from the threads of the earlier ones: whether each
  finding is closed, then what changed since.
