//! End-to-end checks of the `monirust-cli` binary, including a real quit and
//! the dry-run promise that nothing is signalled.

#![allow(
    clippy::disallowed_methods,
    reason = "tests touch their own folders; tests/processes.rs checks the rest"
)]

#[path = "../src/test_folder.rs"]
mod test_folder;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use libc::pid_t;
use test_folder::TestFolder;

const CLI: &str = env!("CARGO_BIN_EXE_monirust-cli");

/// Starts `command`, one at a time. On macOS a new pipe is close-on-exec only a
/// moment after it is made: a child that another test starts in between would
/// keep it open, and reading it would only end with that child.
#[expect(clippy::disallowed_methods, reason = "takes the lock")]
fn spawn(command: &mut Command) -> Child {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    command.spawn().expect("spawn child")
}

/// Runs `command` to its end and reads what it writes.
fn output(command: &mut Command) -> Output {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn(command).wait_with_output().expect("read child")
}

fn run_cli(args: &[&str]) -> Output {
    output(Command::new(CLI).args(args))
}

fn run_cli_with_home(args: &[&str], home: &Path) -> Output {
    output(Command::new(CLI).args(args).env("HOME", home))
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A long-lived child that is always killed and reaped on drop, even when an
/// assertion fails. The kill checks the identity captured at spawn, so a
/// reused PID is never hit.
struct SleepGuard {
    child: Child,
    identity: Option<monirust::sys::Identity>,
}

impl SleepGuard {
    fn spawn() -> Self {
        Self::spawn_program(Path::new("/bin/sleep"), &["300"])
    }

    fn spawn_program(program: &Path, args: &[&str]) -> Self {
        let child = spawn(
            Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        );
        let identity = monirust::sys::identity(child.id() as pid_t);
        SleepGuard { child, identity }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn is_running(&mut self) -> bool {
        self.child.try_wait().expect("try_wait").is_none()
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) if Instant::now() < deadline => {
                    sleep(Duration::from_millis(25));
                }
                Ok(None) => return None,
                Err(error) => panic!("try_wait failed: {error}"),
            }
        }
    }
}

impl Drop for SleepGuard {
    fn drop(&mut self) {
        if let Some(identity) = self.identity {
            let _ = monirust::sys::signal(self.child.id() as pid_t, identity, libc::SIGKILL);
        }
        let _ = self.child.wait();
    }
}

/// A copy of a program with a unique executable name, so its process group
/// cannot collide with other processes on the machine.
struct Fixture {
    dir: TestFolder,
    name: String,
    path: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self::copy_of(Path::new("/bin/sleep"));
        // A moved platform binary is killed unless signed ad hoc again.
        let signed = output(
            Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&fixture.path),
        );
        assert!(
            signed.status.success(),
            "codesign fixture failed: {:?}: {}",
            signed.status,
            stderr(&signed)
        );
        fixture
    }

    /// A copy that keeps the signature of `program`: enough for what this
    /// project builds, not for a program of macOS.
    fn copy_of(program: &Path) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("monirust-cli-fixture-{}-{id}", std::process::id());
        let dir = TestFolder::new();
        let path = dir.join(&name);
        let fixture = Fixture { dir, name, path };
        fs::copy(program, &fixture.path).expect("copy fixture program");
        let mut permissions = fs::metadata(&fixture.path)
            .expect("fixture metadata")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&fixture.path, permissions).expect("make fixture executable");
        fixture
    }
}

/// A process detached to launchd, so it does not inherit an app group from
/// the test runner's ancestors. Always killed on drop, after checking its
/// identity so a reused PID is never hit.
struct DetachedGuard {
    pid: pid_t,
    identity: monirust::sys::Identity,
}

impl DetachedGuard {
    fn spawn(program: &Path, arg: &str) -> Self {
        let script = format!(
            "\"{}\" {} >/dev/null 2>&1 & echo $!",
            program.display(),
            arg
        );
        let output = output(Command::new("/bin/sh").args(["-c", &script]));
        assert!(
            output.status.success(),
            "detached spawn failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let pid: pid_t = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .expect("detached pid");
        // Wait until the shell exited, launchd adopted the process and the
        // child finished exec'ing the fixture binary.
        let expected_name = program.file_name().and_then(|name| name.to_str());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let info = monirust::sys::short_info(pid);
            let path_name = monirust::sys::path(pid)
                .and_then(|path| path.rsplit('/').next().map(str::to_owned));
            let reparented = info
                .as_ref()
                .is_some_and(|info| info.ppid == 1 && !info.zombie);
            let executed = path_name.as_deref() == expected_name;
            if reparented && executed {
                break;
            }
            if Instant::now() >= deadline {
                panic!(
                    "detached child did not settle: reparented={reparented}, path={path_name:?}"
                );
            }
            sleep(Duration::from_millis(20));
        }
        let identity = monirust::sys::identity(pid).expect("detached fixture identity");
        DetachedGuard { pid, identity }
    }

    fn is_running(&self) -> bool {
        monirust::sys::short_info(self.pid).is_some_and(|info| !info.zombie)
    }

    fn wait_for_exit(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !self.is_running() {
                return true;
            }
            sleep(Duration::from_millis(25));
        }
        false
    }
}

impl Drop for DetachedGuard {
    fn drop(&mut self) {
        // Only kill the exact process we spawned; a reused PID reads as Gone.
        let _ = monirust::sys::signal(self.pid, self.identity, libc::SIGKILL);
    }
}

fn token_for(pid: u32) -> String {
    let output = run_cli(&["inspect", &pid.to_string(), "--json"]);
    assert!(
        output.status.success(),
        "inspect {pid} failed: {}\nstdout: {}",
        stderr(&output),
        stdout(&output)
    );
    let text = stdout(&output);
    let marker = "\"token\":\"";
    let start = text.find(marker).expect("token field in inspect JSON") + marker.len();
    let end = text[start..].find('"').expect("closing quote of token") + start;
    text[start..end].to_owned()
}

#[test]
fn quit_stops_a_real_process_and_dry_run_stops_nothing() {
    let mut process = SleepGuard::spawn();
    let pid = process.pid();
    let token = token_for(pid);

    // A bare PID is accepted with --dry-run and must not signal the process.
    let output = run_cli(&["quit", "--dry-run", &pid.to_string(), "--json"]);
    assert!(
        output.status.success(),
        "dry-run failed: {}\n{}",
        stderr(&output),
        stdout(&output)
    );
    let body = stdout(&output);
    assert!(body.contains("\"dry_run\":true"), "{body}");
    assert!(body.contains("\"status\":\"would_quit\""), "{body}");
    assert!(process.is_running(), "dry-run must not stop the process");

    // The same holds for a token, with the human output too.
    let output = run_cli(&["quit", "--dry-run", &token]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("would quit"),
        "{}",
        stdout(&output)
    );
    assert!(process.is_running(), "dry-run must not stop the process");

    // Quitting with the token signals the real process.
    let output = run_cli(&["quit", &token, "--json"]);
    assert!(
        output.status.success(),
        "quit failed: {}\n{}",
        stderr(&output),
        stdout(&output)
    );
    let body = stdout(&output);
    assert!(body.contains("\"dry_run\":false"), "{body}");
    assert!(body.contains("\"status\":\"quit\""), "{body}");
    let status = process
        .wait_for_exit(Duration::from_secs(5))
        .expect("quit must stop the process");
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
}

#[test]
fn quit_group_stops_matching_process_and_dry_run_stops_nothing() {
    let fixture = Fixture::new();
    let process = DetachedGuard::spawn(&fixture.path, "300");

    // A process macOS holds responsible for an app joins that app's group,
    // even when detached. Only test the named-group path when this process is
    // in a group of its own.
    let mut monitor = monirust::monitor::Monitor::new();
    monitor.refresh(monirust::monitor::Needs::NONE);
    let group_name = monitor
        .processes()
        .find(|tracked| tracked.pid == process.pid)
        .and_then(|tracked| monitor.group(tracked.group))
        .map(|group| group.name.clone());
    if group_name.as_deref() != Some(fixture.name.as_str()) {
        // Still exercise group resolution and the dry-run promise on whatever
        // group the environment assigned, without signalling anything.
        let group_name = group_name.expect("fixture is tracked");
        let output = run_cli(&["quit", "--dry-run", "--group", &group_name, "--json"]);
        assert_ne!(output.status.code(), Some(2), "{}", stdout(&output));
        assert!(
            output
                .status
                .code()
                .is_none_or(|code| code == 0 || (3..=7).contains(&code)),
            "unexpected exit {:?}",
            output.status.code()
        );
        let body = stdout(&output);
        assert!(body.contains("\"dry_run\":true"), "{body}");
        if !body.contains("\"reason\":\"ancestor\"")
            && !body.contains("\"reason\":\"self_process\"")
        {
            assert!(body.contains(&format!("\"pid\":{}", process.pid)), "{body}");
        }
        assert!(process.is_running(), "dry-run must not stop the group");
        eprintln!("skipping group kill assertion: fixture joined {group_name:?}");
        return;
    }

    let output = run_cli(&["quit", "--dry-run", "--group", &fixture.name, "--json"]);
    assert!(
        output.status.success(),
        "dry-run group failed: {}\n{}",
        stderr(&output),
        stdout(&output)
    );
    let body = stdout(&output);
    assert!(body.contains("\"dry_run\":true"), "{body}");
    assert!(body.contains("\"status\":\"would_quit\""), "{body}");
    assert!(process.is_running(), "dry-run must not stop the group");

    let output = run_cli(&["quit", "--group", &fixture.name, "--json"]);
    assert!(
        output.status.success(),
        "quit group failed: {}\n{}",
        stderr(&output),
        stdout(&output)
    );
    let body = stdout(&output);
    assert!(body.contains("\"status\":\"quit\""), "{body}");
    assert!(
        process.wait_for_exit(Duration::from_secs(5)),
        "quit --group must stop the process"
    );
}

#[test]
fn force_quit_sends_sigkill() {
    let mut process = SleepGuard::spawn();
    let token = token_for(process.pid());
    let output = run_cli(&["quit", "--force", &token, "--json"]);
    assert!(
        output.status.success(),
        "force quit failed: {}\n{}",
        stderr(&output),
        stdout(&output)
    );
    assert!(stdout(&output).contains("\"force\":true"));
    let status = process
        .wait_for_exit(Duration::from_secs(5))
        .expect("force quit must stop the process");
    assert_eq!(status.signal(), Some(libc::SIGKILL), "{status:?}");
}

#[test]
fn bare_pid_without_dry_run_is_refused_and_stops_nothing() {
    let mut process = SleepGuard::spawn();
    let output = run_cli(&["quit", &process.pid().to_string(), "--json"]);
    assert_eq!(
        output.status.code(),
        Some(3),
        "stdout: {}\nstderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let body = stdout(&output);
    assert!(body.contains("\"status\":\"refused\""), "{body}");
    assert!(
        body.contains("\"reason\":\"bare_pid_requires_dry_run\""),
        "{body}"
    );
    assert!(process.is_running(), "a refused quit must stop nothing");
}

#[test]
fn ancestor_is_refused_with_its_own_exit_code() {
    let pid = std::process::id();
    let token = token_for(pid);
    let output = run_cli(&["quit", &token, "--json"]);
    assert_eq!(
        output.status.code(),
        Some(7),
        "stdout: {}\nstderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let body = stdout(&output);
    assert!(body.contains("\"status\":\"refused\""), "{body}");
    assert!(body.contains("\"reason\":\"ancestor\""), "{body}");
}

#[test]
fn macos_group_is_refused_with_its_own_exit_code() {
    let output = run_cli(&["quit", "--group", "macOS", "--dry-run", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(5),
        "stdout: {}\nstderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let body = stdout(&output);
    assert!(body.contains("\"status\":\"refused\""), "{body}");
    assert!(body.contains("\"reason\":\"macos_group\""), "{body}");
    assert!(!body.contains("\"status\":\"quit\""), "{body}");
}

#[test]
fn stale_token_reports_already_gone() {
    let mut process = SleepGuard::spawn();
    let token = token_for(process.pid());
    process.child.kill().expect("kill sleep");
    process.child.wait().expect("reap sleep");
    let output = run_cli(&["quit", &token, "--json"]);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let body = stdout(&output);
    assert!(body.contains("\"status\":\"already_gone\""), "{body}");
}

#[test]
fn inspect_missing_process_is_an_error_in_json() {
    let pid = 2_000_000_000u32;
    let output = run_cli(&["inspect", &pid.to_string(), "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let body = stdout(&output);
    assert!(body.contains("\"schema_version\":1"), "{body}");
    assert!(body.contains("\"error\":\"not_found\""), "{body}");
}

#[test]
fn group_containing_the_caller_or_an_ancestor_is_refused_whole() {
    let mut monitor = monirust::monitor::Monitor::new();
    monitor.refresh(monirust::monitor::Needs::NONE);
    let own_pid = std::process::id() as pid_t;
    let group_name = monitor
        .process(own_pid)
        .and_then(|process| monitor.group(process.group))
        .map(|group| group.name.clone())
        .expect("test process has a group");
    let output = run_cli(&["quit", "--dry-run", "--group", &group_name, "--json"]);
    let body = stdout(&output);
    if output.status.code() == Some(2) && body.contains("\"error\":\"ambiguous_group\"") {
        eprintln!("skipping ancestor group refusal: group {group_name:?} is ambiguous");
        return;
    }
    assert!(
        matches!(output.status.code(), Some(6 | 7)),
        "stdout: {body}\nstderr: {}",
        stderr(&output)
    );
    assert!(body.contains("\"status\":\"refused\""), "{body}");
    assert!(
        body.contains("\"reason\":\"self_process\"") || body.contains("\"reason\":\"ancestor\""),
        "{body}"
    );
    assert!(!body.contains("\"status\":\"would_quit\""), "{body}");
}

#[test]
fn usage_errors_are_json_with_json_flag() {
    let cases: &[&[&str]] = &[
        &["inspect", "--nope", "--json"],
        &["summary", "--nope", "--json"],
        &["unknown", "--nope", "--json"],
        &["candidates", "--nope", "--json"],
        &["list", "--nope", "--json"],
        &["launch-items", "--nope", "--json"],
        &["quit", "--nope", "--json"],
    ];
    for args in cases {
        let output = run_cli(args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}: stdout={} stderr={}",
            stdout(&output),
            stderr(&output)
        );
        let body = stdout(&output);
        assert!(body.contains("\"schema_version\":1"), "{args:?}: {body}");
        assert!(body.contains("\"error\":\"usage\""), "{args:?}: {body}");
        assert!(stderr(&output).is_empty(), "{args:?}: {}", stderr(&output));
    }
}

#[test]
fn launch_items_ignores_home_for_the_user_scope() {
    // Even an ordinary fake HOME is ignored: the user scope comes from the
    // user database, not $HOME.
    let fake_home = TestFolder::new();
    fs::create_dir_all(fake_home.join("Library/LaunchAgents")).expect("create fake home");
    let fake_label = format!("com.monirust.test.fakehome.{}", std::process::id());
    fs::write(
        fake_home
            .join("Library/LaunchAgents")
            .join(format!("{fake_label}.plist")),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Label</key><string>{fake_label}</string>
<key>Program</key><string>/bin/sleep</string></dict></plist>"#
        ),
    )
    .expect("write fake plist");
    let output = run_cli_with_home(&["launch-items", "--json"], &fake_home);
    let body = stdout(&output);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        !body.contains(&fake_label),
        "HOME was used for the user scope: {body}"
    );

    // A hostile HOME must not turn Apple's or machine-wide plists into the
    // current user's agents.
    let output = run_cli_with_home(&["launch-items", "--json"], Path::new("/System"));
    assert!(output.status.success(), "{}", stderr(&output));
    let body = stdout(&output);
    assert!(body.contains("\"schema_version\":1"), "{body}");
    assert!(
        !body.contains("/System/Library/LaunchAgents/"),
        "HOME=/System leaked Apple agents as user agents: {body}"
    );

    let output = run_cli_with_home(&["launch-items", "--json"], Path::new("/."));
    assert!(output.status.success(), "{}", stderr(&output));
    let body = stdout(&output);
    assert!(
        !body.contains("/./Library/LaunchAgents/"),
        "HOME=/. leaked machine-wide agents as user agents: {body}"
    );

    if Path::new("/System/Library/LaunchAgents/com.apple.Finder.plist").exists() {
        let output = run_cli_with_home(
            &[
                "launch-items",
                "disable",
                "--dry-run",
                "--json",
                "com.apple.Finder",
            ],
            Path::new("/System"),
        );
        assert_eq!(
            output.status.code(),
            Some(4),
            "stdout: {}\nstderr: {}",
            stdout(&output),
            stderr(&output)
        );
        let body = stdout(&output);
        assert!(body.contains("\"status\":\"refused\""), "{body}");
        assert!(body.contains("\"reason\":\"apple\""), "{body}");
        assert!(body.contains("\"commands\":[]"), "{body}");
    }

    let local = monirust::launch_items::discover_in(
        "",
        &[
            monirust::launch_items::Scope::LocalAgent,
            monirust::launch_items::Scope::LocalDaemon,
        ],
    );
    if let Some(item) = local.first() {
        let output = run_cli_with_home(
            &[
                "launch-items",
                "disable",
                "--dry-run",
                "--json",
                &item.label,
            ],
            Path::new("/."),
        );
        assert_eq!(
            output.status.code(),
            Some(3),
            "stdout: {}\nstderr: {}",
            stdout(&output),
            stderr(&output)
        );
        let body = stdout(&output);
        assert!(body.contains("\"status\":\"refused\""), "{body}");
        assert!(body.contains("\"reason\":\"machine_wide\""), "{body}");
        assert!(body.contains("\"commands\":[]"), "{body}");
    }
}

#[test]
fn launch_items_help_and_missing_label() {
    let output = run_cli(&["launch-items", "--help"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let body = stdout(&output);
    for needle in [
        "launch-items disable",
        "launch-items enable",
        "--all",
        "--dry-run",
        "Nothing on disk is edited or deleted",
        "getpwuid(getuid())",
        "plist_mismatch",
        "disable_override_set",
        "applied_commands",
        "Exit codes:",
        "3  refused",
        "4  refused",
    ] {
        assert!(body.contains(needle), "help is missing {needle:?}: {body}");
    }

    let output = run_cli(&[
        "launch-items",
        "disable",
        "--dry-run",
        "--json",
        "io.github.alberba.monirust.does-not-exist",
    ]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {}\nstderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let body = stdout(&output);
    assert!(body.contains("\"status\":\"not_found\""), "{body}");
    assert!(body.contains("\"applied_commands\":[]"), "{body}");
    assert!(!body.contains("launchctl disable"), "{body}");
}

#[test]
fn list_names_a_shell_after_its_script_and_never_prints_its_arguments() {
    let name = format!("monirust-report-{}.sh", std::process::id());
    let folder = TestFolder::new();
    let script = folder.join(&name);
    // Waits by itself, as a program it started would outlive it, and only for
    // a while, in case these tests are killed.
    let pipe = folder.join("pipe");
    let made = output(Command::new("/usr/bin/mkfifo").arg(&pipe));
    assert!(made.status.success(), "{}", stderr(&made));
    let wait = format!("read -r -t 300 _ <> '{}'; :", pipe.display());
    fs::write(&script, &wait).expect("write script");
    let shell = SleepGuard::spawn_program(
        Path::new("/bin/bash"),
        &[script.to_str().unwrap(), "--password=hunter2"],
    );

    let table = run_cli(&["list", "--expand", "--filter", &name]);
    let json = run_cli(&["list", "--json", "--filter", &name]);
    let inline =
        SleepGuard::spawn_program(Path::new("/bin/bash"), &["-c", &format!("{wait} hunter2")]);
    let whole = run_cli(&["list", "--expand"]);

    let table = stdout(&table);
    // The human table cuts long names.
    let shown = format!("{:>6} {}", shell.pid(), &name[..12]);
    assert!(table.contains(&shown), "{table}");
    let json = stdout(&json);
    assert!(json.contains("\"name\":\"bash\""), "{json}");
    assert!(
        json.contains(&format!("\"display_name\":\"{name}\"")),
        "{json}"
    );
    let whole = stdout(&whole);
    assert!(whole.contains(&format!("{:>6} bash", inline.pid())));
    for output in [table, json, whole] {
        assert!(!output.contains("hunter2"));
    }
}

/// The invented app of the test below: starts its helpers, which stand beside
/// it, and stays until its input closes.
#[test]
#[ignore = "helper process for the roles test"]
fn acme_app() {
    let programs = std::env::current_exe().expect("own path");
    let mut helpers: Vec<Child> = [
        (
            "Acme Helper",
            &["--type=gpu-process", "--token=hunter2"][..],
        ),
        (
            "Acme Helper",
            &[
                "--type=utility",
                "--utility-sub-type=network.mojom.NetworkService",
            ],
        ),
        ("Acme Helper", &["--type=hunter2"]),
        ("Acme Helper (Beta)", &["--type=gpu-process"]),
    ]
    .into_iter()
    .map(|(name, args)| {
        spawn(
            Command::new(programs.with_file_name(name))
                .args(["--exact", "acme_helper", "--ignored", "--"])
                .args(args),
        )
    })
    .collect();
    for helper in &mut helpers {
        let _ = helper.wait();
    }
}

/// A helper of [`acme_app`]: stays until its input, which is the app's, closes.
#[test]
#[ignore = "helper process for the roles test"]
fn acme_helper() {
    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
}

/// Starts [`acme_app`] for real, so that the helpers are its own children. All
/// are copies of this test program, which needs no signing to run elsewhere.
#[test]
fn list_names_each_helper_of_an_app_after_its_role() {
    let program = Fixture::copy_of(&std::env::current_exe().expect("own path"));
    let app = &program.name;
    let programs = program.dir.join(format!("{app}.app/Contents/MacOS"));
    fs::create_dir_all(&programs).expect("create fixture app");
    for name in [app, "Acme Helper", "Acme Helper (Beta)"] {
        fs::copy(&program.path, programs.join(name)).expect("copy fixture program");
    }
    let mut child = spawn(
        Command::new(programs.join(app))
            .args(["--exact", "acme_app", "--ignored"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    // Helpers run as the app until `exec`: wait until all have their name.
    let deadline = Instant::now() + Duration::from_secs(20);
    let (json, table) = loop {
        let json = stdout(&run_cli(&["list", "--json", "--filter", app]));
        let started = json.matches("\"name\":\"Acme Helper").count() == 4;
        if started || Instant::now() > deadline {
            let table = run_cli(&["list", "--expand", "--filter", app]);
            break (json, stdout(&table));
        }
    };
    drop(child.stdin.take());
    let _ = child.wait();

    for name in [
        "Acme Helper (GPU)",
        "Acme Helper (Network)",
        "Acme Helper",
        "Acme Helper (Beta, GPU)",
    ] {
        let field = format!("\"display_name\":\"{name}\"");
        assert_eq!(json.matches(&field).count(), 1, "{name}: {json}");
        assert!(table.contains(&format!(" {name} ")), "{name}: {table}");
    }
    assert!(!json.contains("hunter2") && !table.contains("hunter2"));
}

/// The broken declaration of an invented app could name any file, so its
/// signature is not read, and that must show.
#[test]
fn unknown_lists_an_app_whose_signature_was_not_read() {
    let program = Fixture::copy_of(&std::env::current_exe().expect("own path"));
    let bundle = program.dir.join(format!("{}.app", program.name));
    let programs = bundle.join("Contents/MacOS");
    fs::create_dir_all(&programs).expect("create fixture app");
    fs::write(bundle.join("Contents/Info.plist"), "broken").expect("write declaration");
    let app = programs.join(&program.name);
    fs::copy(&program.path, &app).expect("copy fixture program");
    let mut child = spawn(
        Command::new(&app)
            .args(["--exact", "acme_helper", "--ignored"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let json = stdout(&run_cli(&["unknown", "--json"]));
    drop(child.stdin.take());
    let _ = child.wait();
    let start = json
        .find(&format!("{}.app\"", program.name))
        .expect("listed");
    let end = json[start..].find("\"processes\"").expect("its processes");
    let entry = &json[start..start + end];
    assert!(entry.contains("\"signature\":null"), "{entry}");
    for reason in ["signature_not_checked", "temporary_directory"] {
        assert!(entry.contains(reason), "{entry}");
    }
}

/// The invented app of the test below: starts itself again, an extension of
/// its own and, as a browser would, a tool beside the app.
#[test]
#[ignore = "helper process for the plain names test"]
fn acme_stable_app() {
    let own = std::env::current_exe().expect("own path");
    let contents = own.ancestors().nth(2).expect("bundle contents");
    let bridge = own.ancestors().nth(3).expect("bundle");
    let stay = ["--exact", "acme_helper", "--ignored"];
    let mut others: Vec<Child> = [
        (own.clone(), None),
        (
            contents.join("PlugIns/Alerts.appex/Contents/MacOS/ServiceExtension"),
            None,
        ),
        // One more filter that matches no test.
        (
            bridge.with_extension("bridge"),
            Some("chrome-extension://hunter2/"),
        ),
    ]
    .into_iter()
    .map(|(program, first)| spawn(Command::new(program).args(first).args(stay)))
    .collect();
    for other in &mut others {
        let _ = other.wait();
    }
}

#[test]
fn list_names_the_processes_whose_executable_says_little() {
    let program = Fixture::copy_of(&std::env::current_exe().expect("own path"));
    let app = &program.name;
    let contents = program.dir.join(format!("{app}.app/Contents"));
    let extension = contents.join("PlugIns/Alerts.appex/Contents");
    // It can belong to the app these tests run from, so its own name has what
    // the lists below are filtered by.
    let bridge = format!("{app}.bridge");
    for path in [
        contents.join("MacOS/stable"),
        extension.join("MacOS/ServiceExtension"),
        program.dir.join(&bridge),
    ] {
        fs::create_dir_all(path.parent().unwrap()).expect("create fixture folder");
        fs::copy(&program.path, path).expect("copy fixture program");
    }
    fs::write(
        extension.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
        <key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key>
        <string>com.apple.usernotifications.service</string></dict></dict></plist>"#,
    )
    .expect("write what the extension declares");
    let mut child = spawn(
        Command::new(contents.join("MacOS/stable"))
            .args(["--exact", "acme_stable_app", "--ignored"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    // Each runs as the app until `exec`: wait until all have their name.
    let deadline = Instant::now() + Duration::from_secs(20);
    let (json, table) = loop {
        let json = stdout(&run_cli(&["list", "--json", "--filter", app]));
        let count = |name: &str| json.matches(&format!("\"name\":\"{name}\"")).count();
        let started = (count("stable"), count("ServiceExtension"), count(&bridge)) == (2, 1, 1);
        if started || Instant::now() > deadline {
            let table = run_cli(&["list", "--expand", "--filter", app]);
            break (json, stdout(&table));
        }
    };
    drop(child.stdin.take());
    let _ = child.wait();

    for name in [
        app,
        &format!("{app} (Helper)"),
        "ServiceExtension (Notifications)",
        &format!("{bridge} (Browser Extension)"),
    ] {
        let field = format!("\"display_name\":\"{name}\"");
        assert_eq!(json.matches(&field).count(), 1, "{name}: {json}");
    }
    // The human table cuts long names.
    assert!(table.contains(" ServiceExtension (Not"), "{table}");
    assert!(!json.contains("hunter2") && !table.contains("hunter2"));
}

#[test]
fn macos_processes_have_an_area_and_an_explanation_in_english() {
    // launchd is always there, and always pid 1.
    let launchd = run_cli(&["inspect", "1", "--json"]);
    let body = stdout(&launchd);
    assert!(body.contains("\"area\":\"System\""), "{body}");
    assert!(
        body.contains("\"explanation\":{\"text\":\"Starts and manages"),
        "{body}"
    );
    assert!(body.contains("\"source\":\"monirust\""), "{body}");
    assert!(body.contains("\"reference\":\"launchd(8)\""), "{body}");

    let sleep = SleepGuard::spawn();
    let other = run_cli(&["inspect", &sleep.pid().to_string(), "--json"]);
    let body = stdout(&other);
    assert!(body.contains("\"area\":null"), "{body}");
    assert!(body.contains("\"explanation\":null"), "{body}");

    // Another program with the name of a macOS process.
    let fixture = Fixture::new();
    let copy = fixture.dir.join("mDNSResponder");
    fs::rename(&fixture.path, &copy).unwrap();
    let namesake = SleepGuard::spawn_program(&copy, &["300"]);
    let output = run_cli(&["inspect", &namesake.pid().to_string(), "--json"]);
    let body = stdout(&output);
    assert!(body.contains("\"name\":\"mDNSResponder\""), "{body}");
    assert!(body.contains("\"area\":null"), "{body}");
    assert!(body.contains("\"explanation\":null"), "{body}");

    let list = run_cli(&["list", "--json", "--filter", "launchd"]);
    let body = stdout(&list);
    assert!(
        body.contains("\"projects\":[],\"areas\":[{\"name\":\"System\","),
        "{body}"
    );
    assert!(body.contains("\"area\":\"System\""), "{body}");
}
