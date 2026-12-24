#!/usr/bin/python3
"""Shows whether a test notices that a safeguard is gone.
The usage text below is the reference."""

import fcntl
import glob
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time

USAGE = """\
Usage: scripts/without.py [options] CHANGES [-- TESTS]

Makes each change in a throwaway copy of this checkout, uncommitted edits
included, runs the tests there and says in one line what they answered:

  RED           a test failed, and which: the safeguard has a test
  GREEN         every test passed: nothing notices that it is gone. A note says
                when cargo does not list a file among the sources of these tests
  NOT COMPILED  the change says nothing about the tests: write it otherwise
  NO END        no test had failed when the time limit ended the run

  CHANGES       A file, or - for the standard input. Each change has a name and
                one or more texts to replace, given as whole lines that are
                in the file exactly once:

                # no check of the identity before signalling
                src/example.rs
                <<<<<<<
                    if !same_process(pid) {
                        return;
                    }
                =======
                >>>>>>>

  TESTS         What to run, as `cargo test` takes it (default: every test):
                -- --lib quit::    -- --test cli
                The tests inside src/app/ need --bin monirust. Those of tests/
                build it too, but do not run them
  --seconds N   Time limit of each run of the tests (default 120)
  --output      Print also what cargo said

The tests run first without any change, and have to pass. A name is a guess
until you read it: check that the test that went red is the one you expected.

DANGER: the tests act on this Mac, and a monirust without a safeguard could
signal or remove real things. Choose each change by hand, after reading what
the tests that reach it would do without it. Never generate changes, and never
run anything but `cargo test` on them, which is all that this script does.

It never writes in the checkout. When it ends or is interrupted, it ends the
processes of its own run and removes the copy. After a `kill -9`, the tests end
too, a program that they started may go on until its own limit, and the next run
removes the copy. Exit code: 0 all red, 1 some change was not, 2 an error.
"""

PREFIX = "monirust-without."
TESTS_PREFIX = "monirust-tmp-"    # Of src/test_folder.rs, before the number of its process.
BUILD_SECONDS = 600
# They would test something else than the copy, or nothing.
REFUSED = ("--manifest-path", "--target-dir", "--config", "--no-run", "-C", "--list", "--help", "-h")

# Leads the session of a run, and is alive until `Run.end`, so that no other
# process can get its number. If this script dies in any way the pipe closes,
# and then the whole group ends.
LEADER = """
exec 3<&0 </dev/null
(read -r _; kill -9 0) <&3 &
status=$1; shift
"$@" 3<&-
echo $? > "$status"
wait
"""

interrupted = 0


class Failure(Exception):
    pass


def on_signal(number, _frame):
    # Only noted: an exception here could lose a process that has just started.
    global interrupted
    interrupted = number


def stop_if_interrupted():
    if interrupted:
        raise Failure("interrupted")


def parse(text):
    """The changes in `text`, as (name, [(path, old, new)])."""
    changes, path, lines = [], None, enumerate(text.splitlines(keepends=True), 1)

    def block(end, start):
        taken = []
        for _, line in lines:
            if line.rstrip() == end:
                return "".join(taken)
            taken.append(line)
        raise Failure(f"line {start}: no {end} closes this text")

    for number, line in lines:
        line = line.rstrip()
        if line.startswith("# "):
            changes.append((line[2:].strip(), []))
            path = None
        elif line == "<<<<<<<":
            if not changes or path is None:
                raise Failure(f"line {number}: a text needs '# NAME' and the path of its file before it")
            old, new = block("=======", number), block(">>>>>>>", number)
            if not old.strip() or old == new:
                raise Failure(f"line {number}: this replaces nothing")
            changes[-1][1].append((path, old, new))
        elif line:
            path = line
    if not changes:
        raise Failure("there is no change; see --help")
    for name, edits in changes:
        if not edits:
            raise Failure(f"'{name}' changes nothing")
    return changes


def apply(edits, originals):
    """The files that `edits` change, with their new text."""
    changed = {}
    for path, old, new in edits:
        if path not in originals:
            raise Failure(f"{path} is not a file of this checkout")
        text = "\n" + (changed[path] if path in changed else read(originals[path]))
        first = text.find("\n" + old)
        if first < 0:
            raise Failure(f"the text to replace is not in {path}")
        if text.find("\n" + old, first + 1) >= 0:
            raise Failure(f"the text to replace is in {path} more than once")
        changed[path] = text[1:first + 1] + new + text[first + 1 + len(old):]
    return changed


def read(path):
    with open(path, encoding="utf-8", newline="") as file:
        return file.read()


def write(path, text):
    with open(path, "w", encoding="utf-8", newline="") as file:
        file.write(text)


def remove(folder):
    def give_access(function, path, _error):
        # Tests close some folders to themselves.
        os.chmod(os.path.dirname(path), 0o700)
        if not os.path.islink(path):
            os.chmod(path, 0o700)
        if function in (os.unlink, os.rmdir):
            function(path)
        else:
            shutil.rmtree(path)

    for _ in range(20):
        try:
            shutil.rmtree(folder, onerror=give_access)
        except OSError:
            pass
        if not os.path.lexists(folder):
            return True
        time.sleep(0.1)
    return False


def lock(folder):
    """Holds `folder` until this process ends, or None if another one does."""
    descriptor = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return descriptor
    except OSError:
        os.close(descriptor)
        return None


def remove_leftovers(parent):
    for name in os.listdir(parent):
        folder = os.path.join(parent, name)
        try:
            # A new one is not locked for a moment.
            if not name.startswith(PREFIX) or time.time() - os.lstat(folder).st_mtime < 60:
                continue
            held = lock(folder)
        except OSError:
            continue
        if held is not None:
            if not remove(folder):
                print(f"without: could not remove {folder}", file=sys.stderr)
            os.close(held)


def copy_checkout(root, tree):
    """Copies what git knows or would add. Returns the regular files."""
    names = subprocess.run(["git", "-C", root, "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
                           check=True, stdout=subprocess.PIPE).stdout.decode().split("\0")
    files = {}
    for name in filter(None, names):
        source, target = os.path.join(root, name), os.path.join(tree, name)
        try:
            mode = os.lstat(source).st_mode
        except FileNotFoundError:
            continue    # Deleted and not committed.
        os.makedirs(os.path.dirname(target), exist_ok=True)
        if stat.S_ISREG(mode):
            shutil.copy2(source, target)
            files[name] = source
        elif stat.S_ISLNK(mode):
            os.symlink(os.readlink(source), target)
    return files


def copy_dependencies(source, target):
    """Clones the built dependencies, which takes no space. Only a saving: cargo
    builds what is missing."""
    # In this order, a build at work there cannot give a fingerprint without its result.
    for part in (".fingerprint", "build", "deps"):
        try:
            names = [name for name in os.listdir(os.path.join(source, "debug", part))
                     if re.match(r"(lib)?(objc2|block2|libc|dispatch2|bitflags)", name)]
        except OSError:
            return
        if names:
            into = os.path.join(target, "debug", part)
            os.makedirs(into)
            subprocess.run(["cp", "-cpR", *(os.path.join(source, "debug", part, name) for name in names), into],
                           stderr=subprocess.DEVNULL)


class Run:
    """One cargo command in the copy, with every process that it starts."""

    def __init__(self, folder, arguments, seconds):
        status, log = os.path.join(folder, "status"), os.path.join(folder, "log")
        if os.path.exists(status):
            os.remove(status)
        # The tests use the usual temporary directory: the sockets that they make
        # would have too long a path in this folder.
        self.temporary = os.path.dirname(folder)
        environment = dict(os.environ, CARGO_TARGET_DIR=os.path.join(folder, "target"),
                           TMPDIR=self.temporary, CARGO_TERM_COLOR="never")
        with open(log, "wb") as output:
            self.leader = subprocess.Popen(
                ["/bin/sh", "-c", LEADER, "sh", status, "cargo", "test", "--locked", *arguments],
                cwd=os.path.join(folder, "tree"), env=environment, stdin=subprocess.PIPE,
                stdout=output, stderr=output, start_new_session=True)
        self.code = None    # None if it did not end in time.
        try:
            end = time.monotonic() + seconds
            while time.monotonic() < end:
                stop_if_interrupted()
                if os.path.exists(status) and (text := read(status)).endswith("\n"):
                    self.code = int(text)
                    break
                time.sleep(0.05)
        finally:
            self.end()
        with open(log, encoding="utf-8", errors="replace") as file:
            self.output = file.read()

    def members(self):
        """The processes of the session, also those in a group of their own.
        None if they could not be read."""
        # In a session of its own, where a Ctrl-C does not reach it.
        listing = subprocess.run(["ps", "-axo", "pid="], stdout=subprocess.PIPE, start_new_session=True)
        listed = listing.stdout.split()
        if listing.returncode or not listed:
            return None
        found = []
        for pid in map(int, listed):
            try:
                if pid != self.leader.pid and os.getsid(pid) == self.leader.pid:
                    found.append(pid)
            except OSError:
                pass
        return found

    def end(self):
        ended = set()
        for _ in range(40):
            members = self.members()
            if members == []:
                break
            for pid in members or ():
                ended.add(pid)
                try:
                    os.kill(pid, signal.SIGKILL)
                except OSError:
                    pass
            time.sleep(0.05)
        else:
            print("without: could not read whether a process of the tests was left" if members is None
                  else f"without: could not end the processes {members}", file=sys.stderr)
        self.leader.kill()
        self.leader.stdin.close()
        self.leader.wait()
        # A test that is killed cannot remove its folders.
        for name in os.listdir(self.temporary) if ended else ():
            number = name[len(TESTS_PREFIX):].partition("-")[0]
            if name.startswith(TESTS_PREFIX) and number.isdigit() and int(number) in ended:
                if not remove(os.path.join(self.temporary, name)):
                    print(f"without: could not remove {name}", file=sys.stderr)

    def failed(self):
        """The tests that failed, or their target if it names none."""
        names, found = [], []
        for line in self.output.splitlines():
            if match := re.match(r"test (\S+).* \.\.\. FAILED$", line):
                names.append(match[1])
            elif match := re.match(r"error: test failed, to rerun pass `(.*)`", line):
                found += names or [match[1]]
                names = []
        return found + names    # Those of a target that did not end.


def not_listed(folder, paths):
    """Those of `paths` that cargo does not list as sources of a build in this
    copy. Only for a note: a test can also read a file when it runs."""
    # That a change compiled nothing would not do: putting back the change
    # before it also compiles.
    tree, listed = os.path.join(folder, "tree"), set()
    for listing in glob.glob(os.path.join(folder, "target/**/*.d"), recursive=True):
        if os.path.isfile(listing):
            for line in read(listing).splitlines():
                if line.endswith(":"):
                    listed.add(os.path.realpath(os.path.join(tree, line[:-1])))
    return [path for path in paths if os.path.realpath(os.path.join(tree, path)) not in listed]


def test(folder, tests, seconds, show, changed=()):
    """Builds and runs the tests. Returns the answer and its detail."""
    build = Run(folder, ["--no-run", *tests], BUILD_SECONDS)
    if show:
        print(build.output, end="")
    if build.code is None:
        raise Failure(f"the build did not end in {BUILD_SECONDS} s")
    if build.code:
        errors = [line for line in build.output.splitlines() if line.startswith("error")]
        return "NOT COMPILED", errors[0] if errors else f"cargo ended with {build.code}"
    start = time.monotonic()
    run = Run(folder, ["--no-fail-fast", *tests], seconds)
    if show:
        print(run.output, end="")
    failed = run.failed()
    if run.code is None:
        late = f"stopped after {seconds} s"
        return ("RED", f"{', '.join(failed)}; {late}") if failed else ("NO END", late)
    if run.code:
        return "RED", ", ".join(failed) or f"cargo ended with {run.code}"
    passed = [int(count) for count in re.findall(r"^test result: ok\. (\d+) passed", run.output, re.M)]
    # The tests without the usual harness print no count, and take no filter.
    if passed and not sum(passed):
        raise Failure("no test has that name")
    counted = f"{sum(passed)} tests" if passed else "the tests"
    detail = f"{counted} passed in {time.monotonic() - start:.0f} s"
    if missing := not_listed(folder, changed):
        detail += (f"; cargo does not list {', '.join(missing)} among the sources of these tests: "
                   "check that they can see it")
    return "GREEN", detail


def main(arguments):
    seconds, show, source, tests = 120, False, None, []
    while arguments:
        argument = arguments.pop(0)
        if argument in ("-h", "--help"):
            print(USAGE, end="")
            return 0
        if argument == "--":
            tests, arguments = arguments, []
        elif argument == "--output":
            show = True
        elif argument == "--seconds":
            if not arguments or not re.fullmatch(r"[1-9][0-9]{0,3}", arguments[0]):
                raise Failure("--seconds needs a whole number")
            seconds = int(arguments.pop(0))
        elif source is None and (argument == "-" or not argument.startswith("-")):
            source = argument
        else:
            raise Failure(f"unknown option {argument}")
    if source is None:
        raise Failure("give the file of the changes; see --help")
    for argument in tests:
        if argument.startswith(REFUSED):
            raise Failure(f"{argument} is not for this script")
    changes = parse(sys.stdin.read() if source == "-" else read(source))

    root = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
    parent = subprocess.run(["getconf", "DARWIN_USER_TEMP_DIR"], check=True,
                            stdout=subprocess.PIPE).stdout.decode().strip().rstrip("/")
    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, on_signal)
    remove_leftovers(parent)
    folder = tempfile.mkdtemp(prefix=PREFIX, dir=parent)
    try:
        held = lock(folder)    # Until this process ends.
        assert held is not None
        tree = os.path.join(folder, "tree")
        files = {name: os.path.join(tree, name) for name in copy_checkout(root, tree)}
        originals = {name: read(files[name]) for _, edits in changes for name, _, _ in edits if name in files}
        planned = []
        for name, edits in changes:    # All of them before the first build.
            try:
                planned.append((name, apply(edits, files)))
            except Failure as failure:
                raise Failure(f"'{name}': {failure}")
        copy_dependencies(os.environ.get("CARGO_TARGET_DIR") or os.path.join(root, "target"),
                          os.path.join(folder, "target"))
        stop_if_interrupted()

        answer, detail = test(folder, tests, seconds, show)
        if answer != "GREEN":
            raise Failure(f"without any change the tests are {answer}: {detail}")
        print(f"unchanged: {detail}", flush=True)
        all_red = True
        for name, changed in planned:
            for path, text in changed.items():
                write(files[path], text)
            answer, detail = test(folder, tests, seconds, show, changed)
            print(f"{answer:<12}  {name}: {detail}", flush=True)
            all_red = all_red and answer == "RED"
            for path in changed:
                write(files[path], originals[path])
        return 0 if all_red else 1
    finally:
        if not remove(folder):
            print(f"without: could not remove {folder}", file=sys.stderr)


if __name__ == "__main__":
    try:
        code = main(sys.argv[1:])
    except (Failure, OSError, UnicodeError, subprocess.CalledProcessError) as failure:
        print(f"without: {failure}", file=sys.stderr)
        code = 128 + interrupted if interrupted else 2
    sys.exit(code)
