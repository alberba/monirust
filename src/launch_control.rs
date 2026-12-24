//! What launchd knows about launch agents and daemons, and turning the user's
//! own agents off and on through `launchctl`, without touching any file.
//!
//! The command line and the window both go through [`list`] and [`change`], so
//! neither can do what the other refuses. The rules are in
//! [`crate::launch_items`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::disk;
use crate::launch_items::{self as rules, LaunchItem, Reason, Refusal, Resolution, Scope};
use crate::signature::{Signature, SignatureCache};
use crate::sys;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Disable,
    Enable,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::Disable => "disable",
            Action::Enable => "enable",
        }
    }

    fn outcome(self) -> &'static str {
        match self {
            Action::Disable => "disabled",
            Action::Enable => "enabled",
        }
    }
}

/// How long turning an item on waits for it to finish stopping, and how often
/// it looks. By default launchd stops by force what has not closed in 5 s.
const STOP_WAIT: Duration = Duration::from_secs(8);
const STOP_LOOK: Duration = Duration::from_millis(200);

/// What a change asks of launchd, so that tests can stand in for it.
trait Launchctl {
    /// What `launchctl print` says of a job, if it is loaded.
    fn print(&mut self, target: &str) -> Option<String>;
    fn run(&mut self, spec: &CommandSpec) -> Result<(), String>;
    fn pause(&mut self, time: Duration);
}

struct RealLaunchctl;

impl Launchctl for RealLaunchctl {
    fn print(&mut self, target: &str) -> Option<String> {
        launchctl_output(&["print", target])
    }

    fn run(&mut self, spec: &CommandSpec) -> Result<(), String> {
        run_command(spec)
    }

    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// The jobs launchd has loaded and its overrides, for the user and the machine.
struct LaunchctlState {
    launchctl: Box<dyn Launchctl>,
    /// Whether launchd answered for the user's jobs and for the machine's.
    gui_read: bool,
    system_read: bool,
    gui_services: BTreeMap<String, Option<i32>>,
    gui_disabled: BTreeMap<String, bool>,
    system_services: BTreeMap<String, Option<i32>>,
    system_disabled: BTreeMap<String, bool>,
}

fn load_state(uid: u32) -> LaunchctlState {
    let gui = launchctl_output(&["print", &format!("gui/{uid}")]);
    let system = launchctl_output(&["print", "system"]);
    let (gui_read, system_read) = (gui.is_some(), system.is_some());
    let (gui, system) = (gui.unwrap_or_default(), system.unwrap_or_default());
    LaunchctlState {
        launchctl: Box::new(RealLaunchctl),
        gui_read,
        system_read,
        gui_services: rules::parse_services(&gui),
        gui_disabled: rules::parse_disabled(&gui),
        system_services: rules::parse_services(&system),
        system_disabled: rules::parse_disabled(&system),
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "what launchd has loaded can only be asked for this way"
)]
pub fn launchctl_output(args: &[&str]) -> Option<String> {
    let output = Command::new("/bin/launchctl").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeError {
    pub exit_code: i32,
    /// `untrusted_home` when the folder resolves into a protected scope,
    /// `home_unavailable` when it cannot be determined or resolved.
    pub reason: &'static str,
    pub message: String,
}

fn verify_user_agents_dir(home: &str) -> Result<PathBuf, HomeError> {
    if home.is_empty() || !home.starts_with('/') {
        return Err(HomeError {
            exit_code: 1,
            reason: "home_unavailable",
            message: "cannot determine the current user's home directory".to_owned(),
        });
    }
    let trimmed = home.trim_end_matches('/');
    let dir = if trimmed.is_empty() {
        "/Library/LaunchAgents".to_owned()
    } else {
        format!("{trimmed}/Library/LaunchAgents")
    };
    if !rules::may_read_user_agents(home) {
        // As when it cannot be read: none of its items is listed or changed.
        return Ok(PathBuf::from(dir));
    }
    #[expect(clippy::disallowed_methods, reason = "cleared by the condition above")]
    let canonical = rules::canonical_path(Path::new(&dir)).ok_or_else(|| HomeError {
        exit_code: 1,
        reason: "home_unavailable",
        message: format!("cannot resolve user LaunchAgents directory {dir}"),
    })?;
    if let Some(root) = rules::protected_root_containing(&canonical) {
        let exit_code = if root.starts_with("/System/Library") {
            4
        } else {
            3
        };
        return Err(HomeError {
            exit_code,
            reason: "untrusted_home",
            message: format!(
                "refused: user LaunchAgents directory {} resolves inside protected scope {root}",
                canonical.display()
            ),
        });
    }
    Ok(canonical)
}

/// The user's home folder, once its launch agents are known to be the user's.
pub fn current_home() -> Result<String, HomeError> {
    let home = sys::home_dir(sys::current_uid()).ok_or_else(|| HomeError {
        exit_code: 1,
        reason: "home_unavailable",
        message: "cannot determine the current user's home directory from the user database"
            .to_owned(),
    })?;
    verify_user_agents_dir(&home)?;
    Ok(home)
}

/// A launch item with what launchd and the signature of its program say.
pub struct ListedItem {
    pub item: LaunchItem,
    pub signature: Option<Signature>,
    pub reasons: Vec<Reason>,
    /// Whether the disk was read to see if the program is there and who
    /// signed it.
    pub checked: bool,
    /// Whether launchd answered; when it did not, nothing is known to be
    /// loaded.
    pub state_read: bool,
    pub loaded: bool,
    pub running: bool,
    pub pid: Option<i32>,
    pub disabled: bool,
    pub can_disable: bool,
}

/// The launch items of `scopes` in the folders of `home`. The disk is read for
/// a program only where it may be and `may_look` agrees; elsewhere it is judged
/// by its path.
pub fn list(
    home: &str,
    uid: u32,
    scopes: &[Scope],
    may_look: impl Fn(&str) -> bool,
) -> Vec<ListedItem> {
    list_in(&load_state(uid), home, scopes, may_look)
}

fn list_in(
    state: &LaunchctlState,
    home: &str,
    scopes: &[Scope],
    may_look: impl Fn(&str) -> bool,
) -> Vec<ListedItem> {
    let items = rules::discover_in(home, scopes);
    let mut cache = SignatureCache::default();
    items
        .into_iter()
        .map(|item| {
            let program = item.program.as_deref();
            let readable = program
                .filter(|program| may_look(program))
                .and_then(disk::readable);
            let checked = program.is_none() || readable.is_some();
            let exists = readable.is_some_and(|program| program.exists());
            // Reading anything else, such as a pipe, could wait for ever.
            let signature = program
                .filter(|_| readable.is_some_and(|program| program.is_file()))
                .and_then(|program| cache.get(program).cloned());
            let reasons = match program {
                // Those of macOS are not suspicious for being unread.
                Some(program) if !checked && item.scope.is_apple() => rules::classify_path(program),
                Some(program) if !checked => rules::classify_unread(program),
                _ => rules::classify_program(program, exists, signature.as_ref()),
            };
            let (read, services, disabled_map) = if item.scope.is_gui() {
                (state.gui_read, &state.gui_services, &state.gui_disabled)
            } else {
                (
                    state.system_read,
                    &state.system_services,
                    &state.system_disabled,
                )
            };
            let loaded = services.contains_key(&item.label);
            let pid = services.get(&item.label).copied().flatten();
            let disabled = disabled_map
                .get(&item.label)
                .copied()
                .unwrap_or(item.disabled_in_plist);
            let can_disable = rules::item_refusal(&item).is_none();
            ListedItem {
                item,
                signature,
                reasons,
                checked,
                state_read: read,
                loaded,
                running: pid.is_some(),
                pid,
                disabled,
                can_disable,
            }
        })
        .collect()
}

struct CommandSpec {
    argv: Vec<String>,
    display: String,
}

impl CommandSpec {
    fn new(argv: Vec<String>) -> Self {
        let display = format!(
            "launchctl {}",
            argv.iter()
                .map(|arg| shell_quote(arg))
                .collect::<Vec<_>>()
                .join(" ")
        );
        CommandSpec { argv, display }
    }
}

fn shell_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(ch, '.' | '_' | '/' | ':' | '+' | '-' | '=' | '@' | ',')
        });
    if plain {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the documented way to change a launch item"
)]
fn run_command(spec: &CommandSpec) -> Result<(), String> {
    let output = Command::new("/bin/launchctl")
        .args(&spec.argv)
        .output()
        .map_err(|error| format!("could not run `{}`: {error}", spec.display))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exit status {}", output.status)
    };
    Err(format!("`{}` failed: {detail}", spec.display))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionResult {
    pub label: String,
    pub plist: Option<String>,
    pub scope: Option<Scope>,
    pub status: &'static str,
    pub reason: Option<&'static str>,
    pub message: String,
    /// What `launchctl` said when it failed.
    pub detail: Option<String>,
    pub commands: Vec<String>,
    pub applied_commands: Vec<String>,
    pub exit_code: i32,
}

/// Turns the user's agents with these labels off or on, or only says what it
/// would do. Every rule is checked again on what is there now.
pub fn change(
    action: Action,
    labels: &[String],
    dry_run: bool,
) -> Result<Vec<ActionResult>, HomeError> {
    let home = current_home()?;
    let uid = sys::current_uid();
    let items = rules::discover(&home);
    let mut state = load_state(uid);
    Ok(evaluate_mutations(
        action, labels, dry_run, &items, uid, &mut state, &home,
    ))
}

/// An item as it was shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub label: String,
    pub plist: String,
    pub digest: u64,
}

/// Like [`change`] for items that were listed before: if any of them could not
/// be changed or is not what it was, contents of its file included, nothing is.
pub fn change_listed(
    action: Action,
    listed: &[Listed],
    dry_run: bool,
) -> Result<Vec<ActionResult>, HomeError> {
    let home = current_home()?;
    let uid = sys::current_uid();
    let items = rules::discover(&home);
    let mut state = load_state(uid);
    Ok(evaluate_listed(
        action, listed, dry_run, &items, uid, &mut state, &home,
    ))
}

fn evaluate_listed(
    action: Action,
    listed: &[Listed],
    dry_run: bool,
    items: &[LaunchItem],
    uid: u32,
    state: &mut LaunchctlState,
    home: &str,
) -> Vec<ActionResult> {
    let labels: Vec<_> = listed.iter().map(|listed| listed.label.clone()).collect();
    let mut preview = evaluate_mutations(action, &labels, true, items, uid, state, home);
    for (result, listed) in preview.iter_mut().zip(listed) {
        let is_same = items.iter().any(|item| {
            item.label == listed.label && item.plist == listed.plist && item.digest == listed.digest
        });
        if result.exit_code == 0 && (!is_same || result.plist.as_ref() != Some(&listed.plist)) {
            result.message = format!("refused: {} has changed since it was listed", listed.plist);
            result.status = "refused";
            result.reason = Some("changed_since_listed");
            result.exit_code = 1;
            result.commands.clear();
        }
    }
    if dry_run || preview.iter().any(|result| result.exit_code != 0) {
        return preview;
    }
    evaluate_mutations(action, &labels, false, items, uid, state, home)
}

fn evaluate_mutations(
    action: Action,
    labels: &[String],
    dry_run: bool,
    items: &[LaunchItem],
    uid: u32,
    state: &mut LaunchctlState,
    home: &str,
) -> Vec<ActionResult> {
    let mut results = Vec::new();
    for label in labels {
        let result = match rules::resolve(items, label) {
            Resolution::Allowed(item) => change_item(action, item, uid, state, dry_run, home),
            Resolution::Refused(refusal, item) => refused_result(item, refusal),
            Resolution::NotFound => not_found_result(label),
        };
        results.push(result);
    }
    results
}

fn change_item(
    action: Action,
    item: &LaunchItem,
    uid: u32,
    state: &mut LaunchctlState,
    dry_run: bool,
    home: &str,
) -> ActionResult {
    let target = format!("gui/{uid}/{}", item.label);
    let mut print_output = state.launchctl.print(&target);
    // It counts as loaded until it has stopped, and then it no longer is.
    let is_stopping = |output: &Option<String>| output.as_deref().is_some_and(rules::is_stopping);
    let mut will_unload = false;
    if action == Action::Enable && is_stopping(&print_output) {
        will_unload = dry_run;
        let mut waited = Duration::ZERO;
        while !dry_run && is_stopping(&print_output) {
            if waited >= STOP_WAIT {
                return still_stopping_result(item);
            }
            state.launchctl.pause(STOP_LOOK);
            waited += STOP_LOOK;
            print_output = state.launchctl.print(&target);
        }
        if print_output.is_none() {
            state.gui_services.remove(&item.label);
        }
    }
    let reported = print_output.as_deref().and_then(rules::parse_item_path);
    let loaded = state.gui_services.contains_key(&item.label) || print_output.is_some();
    if loaded
        && !reported
            .as_deref()
            .is_some_and(|path| rules::same_plist_path(path, &item.plist))
    {
        return loaded_mismatch_result(item, reported.as_deref(), home);
    }
    let domain = format!("gui/{uid}");
    let mut specs = Vec::new();
    match action {
        Action::Disable => {
            specs.push(CommandSpec::new(vec!["disable".to_owned(), target.clone()]));
            if loaded {
                specs.push(CommandSpec::new(vec!["bootout".to_owned(), target.clone()]));
            }
        }
        Action::Enable => {
            specs.push(CommandSpec::new(vec!["enable".to_owned(), target.clone()]));
            if !loaded || will_unload {
                specs.push(CommandSpec::new(vec![
                    "bootstrap".to_owned(),
                    domain,
                    item.plist.clone(),
                ]));
            }
        }
    }
    let commands = specs.iter().map(|spec| spec.display.clone()).collect();
    let message = if dry_run {
        format!("would {} {}", action.name(), item.label)
    } else {
        format!("{} {}", action.outcome(), item.label)
    };
    let mut result = ActionResult {
        label: item.label.clone(),
        plist: Some(item.plist.clone()),
        scope: Some(item.scope),
        status: action.outcome(),
        reason: None,
        message,
        detail: None,
        commands,
        applied_commands: Vec::new(),
        exit_code: 0,
    };
    if dry_run {
        return result;
    }
    let launchctl = &mut state.launchctl;
    let outcome = run_specs(&specs, |spec| launchctl.run(spec)).and_then(|applied| {
        // Only what launchd says afterwards tells whether it is on.
        let mut is_on = || {
            let output = launchctl.print(&target);
            output.is_some() && !is_stopping(&output)
        };
        if action == Action::Disable || is_on() {
            return Ok(applied);
        }
        Err(SpecFailure {
            error: format!("launchd does not have '{}' loaded", item.label),
            applied,
        })
    });
    let applied = match outcome {
        Ok(applied) => applied,
        Err(failure) => {
            let (reason, message) = failure_outcome(action, &item.label, &failure);
            result.status = "failed";
            result.reason = reason;
            result.message = message;
            result.detail = Some(failure.error);
            result.applied_commands = failure.applied;
            result.exit_code = 1;
            return result;
        }
    };
    match action {
        Action::Disable => {
            state.gui_services.remove(&item.label);
        }
        Action::Enable => {
            state.gui_services.entry(item.label.clone()).or_insert(None);
        }
    }
    result.applied_commands = applied;
    result
}

#[derive(Debug)]
struct SpecFailure {
    error: String,
    applied: Vec<String>,
}

fn run_specs(
    specs: &[CommandSpec],
    mut run: impl FnMut(&CommandSpec) -> Result<(), String>,
) -> Result<Vec<String>, SpecFailure> {
    let mut applied = Vec::new();
    for spec in specs {
        match run(spec) {
            Ok(()) => applied.push(spec.display.clone()),
            Err(error) => {
                return Err(SpecFailure { error, applied });
            }
        }
    }
    Ok(applied)
}

fn failure_outcome(
    action: Action,
    label: &str,
    failure: &SpecFailure,
) -> (Option<&'static str>, String) {
    if failure.applied.is_empty() {
        return (Some("launchctl_failed"), failure.error.clone());
    }
    let (reason, override_name, rollback) = match action {
        Action::Disable => (
            "disable_override_set",
            "disable override",
            format!("run `monirust-cli launch-items enable {label}` to roll it back"),
        ),
        Action::Enable => (
            "enable_override_set",
            "enable override",
            format!("run `monirust-cli launch-items disable {label}` to undo it"),
        ),
    };
    (
        Some(reason),
        format!(
            "{}; the {override_name} for '{label}' is already in place ({} succeeded), so {rollback}",
            failure.error,
            failure.applied.join("; ")
        ),
    )
}

fn still_stopping_result(item: &LaunchItem) -> ActionResult {
    ActionResult {
        label: item.label.clone(),
        plist: Some(item.plist.clone()),
        scope: Some(item.scope),
        status: "failed",
        reason: Some("still_stopping"),
        message: format!(
            "'{}' is still stopping, so it could not be enabled yet; nothing was changed, try again in a few seconds",
            item.label
        ),
        detail: None,
        commands: Vec::new(),
        applied_commands: Vec::new(),
        exit_code: 1,
    }
}

fn loaded_mismatch_result(item: &LaunchItem, reported: Option<&str>, home: &str) -> ActionResult {
    let mut reason = "plist_mismatch";
    let mut exit_code = 1;
    if let Some(path) = reported {
        let protected = rules::scope_for_plist(path, home)
            .and_then(rules::refusal)
            .or_else(|| rules::is_apple_cryptex(path).then_some(Refusal::Apple))
            .or_else(|| {
                #[expect(clippy::disallowed_methods, reason = "cleared in the same line")]
                let canonical =
                    disk::may_read(path).then(|| rules::canonical_path(Path::new(path)));
                canonical.flatten().and_then(|canonical| {
                    match rules::protected_root_containing(&canonical) {
                        Some(root) if root.starts_with("/System/Library") => Some(Refusal::Apple),
                        Some(_) => Some(Refusal::MachineWide),
                        None => None,
                    }
                })
            });
        if let Some(refusal) = protected {
            reason = refusal.id();
            exit_code = refusal.exit_code();
        }
    }
    let reported_text = reported.unwrap_or("an unknown source");
    ActionResult {
        label: item.label.clone(),
        plist: Some(item.plist.clone()),
        scope: Some(item.scope),
        status: "refused",
        reason: Some(reason),
        message: format!(
            "refused: launchctl reports '{}' loaded from {reported_text}, not from {}; nothing was changed",
            item.label, item.plist
        ),
        detail: None,
        commands: Vec::new(),
        applied_commands: Vec::new(),
        exit_code,
    }
}

fn refused_result(item: &LaunchItem, refusal: Refusal) -> ActionResult {
    let reason = match refusal {
        Refusal::MachineWide => format!("'{}' is machine-wide ({})", item.label, item.plist),
        Refusal::Apple => format!("'{}' is Apple's launch item ({})", item.label, item.plist),
        Refusal::UnsafeLabel => format!(
            "'{}' is not a plain label, and launchctl could take it for another item ({})",
            item.label.escape_debug(),
            item.plist
        ),
    };
    ActionResult {
        label: item.label.clone(),
        plist: Some(item.plist.clone()),
        scope: Some(item.scope),
        status: "refused",
        reason: Some(refusal.id()),
        message: format!(
            "refused: {reason}; only the current user's agents in ~/Library/LaunchAgents can be changed"
        ),
        detail: None,
        commands: Vec::new(),
        applied_commands: Vec::new(),
        exit_code: refusal.exit_code(),
    }
}

fn not_found_result(label: &str) -> ActionResult {
    ActionResult {
        label: label.to_owned(),
        plist: None,
        scope: None,
        status: "not_found",
        reason: Some("not_found"),
        message: format!("no launch item with label '{label}'"),
        detail: None,
        commands: Vec::new(),
        applied_commands: Vec::new(),
        exit_code: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;
    use std::rc::Rc;

    use crate::test_folder::TestFolder;

    struct TempHome {
        root: TestFolder,
    }

    impl TempHome {
        fn new() -> Self {
            let root = TestFolder::new();
            fs::create_dir_all(root.join("Library/LaunchAgents")).expect("create fake home");
            TempHome { root }
        }

        fn agents(&self) -> PathBuf {
            self.root.join("Library/LaunchAgents")
        }

        fn text(&self) -> &str {
            self.root.to_str().expect("utf-8 temp home")
        }
    }

    fn write_agent(home: &TempHome, filename: &str, label: &str) -> PathBuf {
        let path = home.agents().join(filename);
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
    <key>Label</key><string>{label}</string>
    <key>Program</key><string>/bin/sleep</string>
    <key>ProgramArguments</key><array><string>/bin/sleep</string><string>300</string></array>
    <key>RunAtLoad</key><true/>
</dict></plist>
"#
        );
        fs::write(&path, xml).expect("write fake launch agent");
        path
    }

    /// Stands in for `launchctl`: tests never run the real one.
    #[derive(Default)]
    struct Fake {
        /// What `print` says each time, in order; then the last one for ever.
        prints: Vec<Option<String>>,
        ran: Rc<RefCell<Vec<String>>>,
    }

    impl Launchctl for Fake {
        fn print(&mut self, _target: &str) -> Option<String> {
            if self.prints.len() > 1 {
                self.prints.remove(0)
            } else {
                self.prints.first().cloned().flatten()
            }
        }

        fn run(&mut self, spec: &CommandSpec) -> Result<(), String> {
            self.ran.borrow_mut().push(spec.argv[0].clone());
            Ok(())
        }

        fn pause(&mut self, _time: Duration) {}
    }

    fn empty_state() -> LaunchctlState {
        LaunchctlState {
            launchctl: Box::new(Fake::default()),
            gui_read: true,
            system_read: true,
            gui_services: BTreeMap::new(),
            gui_disabled: BTreeMap::new(),
            system_services: BTreeMap::new(),
            system_disabled: BTreeMap::new(),
        }
    }

    #[test]
    fn quotes_shell_arguments_only_when_needed() {
        assert_eq!(
            shell_quote("gui/501/io.github.alberba"),
            "gui/501/io.github.alberba"
        );
        assert_eq!(
            shell_quote("/Users/alice/Library/x.plist"),
            "/Users/alice/Library/x.plist"
        );
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn command_displays_are_exact_launchctl_invocations() {
        let spec = CommandSpec::new(vec![
            "bootstrap".to_owned(),
            "gui/501".to_owned(),
            "/Users/alice/Library/LaunchAgents/a.plist".to_owned(),
        ]);
        assert_eq!(
            spec.display,
            "launchctl bootstrap gui/501 /Users/alice/Library/LaunchAgents/a.plist"
        );
        assert_eq!(spec.argv.len(), 3);
    }

    #[test]
    fn home_validation_rejects_protected_scopes_and_symlinks() {
        use std::os::unix::fs::symlink;

        assert_eq!(verify_user_agents_dir("/System").unwrap_err().exit_code, 4);
        assert_eq!(verify_user_agents_dir("/.").unwrap_err().exit_code, 3);
        assert_eq!(verify_user_agents_dir("/Library").unwrap_err().exit_code, 3);
        assert_eq!(verify_user_agents_dir("/").unwrap_err().exit_code, 3);
        assert_eq!(verify_user_agents_dir("").unwrap_err().exit_code, 1);
        assert_eq!(
            verify_user_agents_dir("relative/home")
                .unwrap_err()
                .exit_code,
            1
        );
        let temp = TempHome::new();
        let canonical = verify_user_agents_dir(temp.text()).expect("temp home is valid");
        assert_eq!(canonical, temp.agents().canonicalize().expect("canonical"));

        let linked_library = TempHome::new();
        fs::remove_dir(linked_library.agents()).expect("remove empty agents dir");
        symlink("/Library/LaunchAgents", linked_library.agents()).expect("link to /Library");
        let error = verify_user_agents_dir(linked_library.text()).unwrap_err();
        assert_eq!(error.exit_code, 3);
        assert!(error.message.contains("/Library"), "{}", error.message);

        let linked_system = TempHome::new();
        fs::remove_dir(linked_system.agents()).expect("remove empty agents dir");
        symlink("/System/Library/LaunchAgents", linked_system.agents())
            .expect("link to /System/Library");
        let error = verify_user_agents_dir(linked_system.text()).unwrap_err();
        assert_eq!(error.exit_code, 4);
        assert!(
            error.message.contains("/System/Library"),
            "{}",
            error.message
        );
    }

    #[test]
    fn lists_and_previews_a_user_agent_from_a_home() {
        let home = TempHome::new();
        let label = format!("com.monirust.test.{}", std::process::id());
        write_agent(&home, "test.plist", &label);
        let uid = sys::current_uid();
        let listed = list_in(&empty_state(), home.text(), &[Scope::UserAgent], |_| true);
        let item = listed
            .iter()
            .find(|listed| listed.item.label == label)
            .expect("fake user agent is listed");
        assert_eq!(item.item.scope, Scope::UserAgent);
        assert_eq!(item.item.program.as_deref(), Some("/bin/sleep"));
        assert!(item.can_disable);
        let mut state = empty_state();
        let result = change_item(
            Action::Disable,
            &item.item,
            uid,
            &mut state,
            true,
            home.text(),
        );
        assert_eq!(result.exit_code, 0);
        assert_eq!(result.status, "disabled");
        assert_eq!(
            result.commands,
            [format!("launchctl disable gui/{uid}/{label}")]
        );
        assert!(result.applied_commands.is_empty());
    }

    #[test]
    fn shadowed_labels_are_refused_without_commands() {
        let home = TempHome::new();
        let system_items = rules::discover_in("", &[Scope::SystemAgent, Scope::SystemDaemon]);
        if let Some(apple) = system_items.first() {
            write_agent(&home, "shadow-apple.plist", &apple.label);
            let items = rules::discover(home.text());
            let mut state = empty_state();
            let results = evaluate_mutations(
                Action::Disable,
                std::slice::from_ref(&apple.label),
                true,
                &items,
                sys::current_uid(),
                &mut state,
                home.text(),
            );
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].status, "refused");
            assert_eq!(results[0].reason, Some("apple"));
            assert_eq!(results[0].exit_code, 4);
            assert!(results[0].commands.is_empty());
            assert!(results[0].applied_commands.is_empty());
        }

        let local_items = rules::discover_in("", &[Scope::LocalAgent, Scope::LocalDaemon]);
        if let Some(local) = local_items
            .iter()
            .find(|item| !system_items.iter().any(|other| other.label == item.label))
        {
            let local_home = TempHome::new();
            write_agent(&local_home, "shadow-local.plist", &local.label);
            let items = rules::discover(local_home.text());
            let mut state = empty_state();
            let results = evaluate_mutations(
                Action::Disable,
                std::slice::from_ref(&local.label),
                true,
                &items,
                sys::current_uid(),
                &mut state,
                local_home.text(),
            );
            assert_eq!(results[0].status, "refused");
            assert_eq!(results[0].reason, Some("machine_wide"));
            assert_eq!(results[0].exit_code, 3);
            assert!(results[0].commands.is_empty());
        }
    }

    #[test]
    fn partial_failure_reports_the_disable_override_is_in_place() {
        let label = "com.monirust.test.partial";
        let specs = vec![
            CommandSpec::new(vec!["disable".to_owned(), format!("gui/501/{label}")]),
            CommandSpec::new(vec!["bootout".to_owned(), format!("gui/501/{label}")]),
        ];
        let mut calls = 0;
        let failure = run_specs(&specs, |spec| {
            calls += 1;
            if calls == 1 {
                Ok(())
            } else {
                Err(format!("`{}` failed: boom", spec.display))
            }
        })
        .expect_err("second command fails");
        assert_eq!(
            failure.applied,
            [format!("launchctl disable gui/501/{label}")]
        );
        let (reason, message) = failure_outcome(Action::Disable, label, &failure);
        assert_eq!(reason, Some("disable_override_set"));
        assert!(message.contains("disable override"), "{message}");
        assert!(message.contains("already in place"), "{message}");
        assert!(message.contains("launch-items enable"), "{message}");
        assert!(message.contains("bootout"), "{message}");

        let first_failure = run_specs(&specs, |spec| Err(format!("`{}` failed: no", spec.display)))
            .expect_err("first command fails");
        assert!(first_failure.applied.is_empty());
        let (reason, message) = failure_outcome(Action::Disable, label, &first_failure);
        assert_eq!(reason, Some("launchctl_failed"));
        assert!(!message.contains("already in place"), "{message}");

        let ok = run_specs(&specs, |_| Ok(())).expect("all commands succeed");
        assert_eq!(ok.len(), 2);

        let enable_specs = vec![
            CommandSpec::new(vec!["enable".to_owned(), format!("gui/501/{label}")]),
            CommandSpec::new(vec![
                "bootstrap".to_owned(),
                "gui/501".to_owned(),
                "/tmp/x".to_owned(),
            ]),
        ];
        let mut calls = 0;
        let failure = run_specs(&enable_specs, |_| {
            calls += 1;
            if calls == 1 {
                Ok(())
            } else {
                Err("boom".to_owned())
            }
        })
        .expect_err("bootstrap fails");
        let (reason, message) = failure_outcome(Action::Enable, label, &failure);
        assert_eq!(reason, Some("enable_override_set"));
        assert!(message.contains("enable override"), "{message}");
        assert!(message.contains("already in place"), "{message}");
    }

    #[test]
    fn loaded_plist_mismatch_is_refused_without_changes() {
        let home = TempHome::new();
        let label = "com.monirust.test.mismatch";
        write_agent(&home, "mismatch.plist", label);
        let items = rules::discover(home.text());
        let item = items.iter().find(|item| item.label == label).expect("item");
        let result =
            loaded_mismatch_result(item, Some("/Library/LaunchAgents/other.plist"), home.text());
        assert_eq!(result.status, "refused");
        assert_eq!(result.reason, Some("machine_wide"));
        assert_eq!(result.exit_code, 3);
        assert!(result.commands.is_empty());
        let result = loaded_mismatch_result(item, Some("/tmp/other.plist"), home.text());
        assert_eq!(result.status, "refused");
        assert_eq!(result.reason, Some("plist_mismatch"));
        assert_eq!(result.exit_code, 1);
        assert!(
            result.message.contains("nothing was changed"),
            "{}",
            result.message
        );
    }

    #[test]
    fn a_label_with_a_path_is_refused_without_commands() {
        let home = TempHome::new();
        write_agent(&home, "odd.plist", "com.monirust.test.odd/x");
        let items = rules::discover_in(home.text(), &[Scope::UserAgent]);
        let results = evaluate_mutations(
            Action::Disable,
            &["com.monirust.test.odd/x".to_owned()],
            true,
            &items,
            sys::current_uid(),
            &mut empty_state(),
            home.text(),
        );
        assert_eq!(results[0].status, "refused");
        assert_eq!(results[0].reason, Some("unsafe_label"));
        assert_eq!(results[0].exit_code, 5);
        assert!(results[0].commands.is_empty());
        let listed = list_in(&empty_state(), home.text(), &[Scope::UserAgent], |_| true);
        assert!(!listed[0].can_disable);
    }

    #[test]
    fn nothing_changes_if_a_file_is_not_the_one_listed() {
        let home = TempHome::new();
        let label = "com.monirust.test.listed";
        let path = write_agent(&home, "listed.plist", label);
        write_agent(&home, "other.plist", "com.monirust.test.other");
        let read = || rules::discover_in(home.text(), &[Scope::UserAgent]);
        let before: Vec<_> = read()
            .into_iter()
            .map(|item| Listed {
                label: item.label,
                plist: item.plist,
                digest: item.digest,
            })
            .collect();
        let ran = Rc::new(RefCell::new(Vec::new()));
        let evaluate = |listed: &[Listed], dry_run| {
            let uid = sys::current_uid();
            let state = &mut empty_state();
            state.launchctl = Box::new(Fake {
                prints: vec![None],
                ran: ran.clone(),
            });
            evaluate_listed(
                Action::Enable,
                listed,
                dry_run,
                &read(),
                uid,
                state,
                home.text(),
            )
        };
        let refused = |results: &[ActionResult]| {
            let reasons = results.iter().map(|result| result.reason);
            reasons.collect::<Vec<_>>()
        };
        assert_eq!(refused(&evaluate(&before, true)), [None, None]);

        let mut moved = before.clone();
        moved[0].plist.push('x');
        let changed = Some("changed_since_listed");
        assert_eq!(refused(&evaluate(&moved, true)), [changed, None]);

        // Same label and program: only an argument differs.
        let text = fs::read_to_string(&path).unwrap().replace("300", "301");
        fs::write(&path, text).unwrap();
        for dry_run in [true, false] {
            let results = evaluate(&before, dry_run);
            assert_eq!(refused(&results), [changed, None]);
            assert!(results[0].commands.is_empty());
            assert!(ran.borrow().is_empty(), "not even the one that is the same");
        }
    }

    /// Turns on an agent of which `launchctl print` says each of `prints`.
    fn enable(prints: &[Option<&str>], dry_run: bool) -> (ActionResult, Vec<String>) {
        let home = TempHome::new();
        let label = "com.monirust.test.stopping";
        write_agent(&home, "stopping.plist", label);
        let items = rules::discover_in(home.text(), &[Scope::UserAgent]);
        let print = |state: &&str| format!("\tpath = {}\n\tstate = {state}\n", items[0].plist);
        let ran = Rc::new(RefCell::new(Vec::new()));
        let mut state = empty_state();
        state.gui_services.insert(label.to_owned(), None);
        state.launchctl = Box::new(Fake {
            prints: prints
                .iter()
                .map(|state| state.as_ref().map(print))
                .collect(),
            ran: ran.clone(),
        });
        let uid = sys::current_uid();
        let item = &items[0];
        let result = change_item(Action::Enable, item, uid, &mut state, dry_run, home.text());
        let ran = ran.borrow().clone();
        (result, ran)
    }

    #[test]
    fn what_is_still_stopping_is_loaded_again_once_it_has_stopped() {
        let stopping = Some("SIGTERMed");
        let (result, ran) = enable(&[stopping, stopping, None, Some("running")], false);
        assert_eq!((result.status, result.exit_code), ("enabled", 0));
        assert_eq!(ran, ["enable", "bootstrap"]);

        // Signalled, but it was to stay loaded.
        let (result, ran) = enable(&[stopping, Some("running")], false);
        assert_eq!((result.status, result.exit_code), ("enabled", 0));
        assert_eq!(ran, ["enable"]);

        let (result, ran) = enable(&[stopping], false);
        assert_eq!(result.reason, Some("still_stopping"));
        assert_eq!((result.status, result.exit_code), ("failed", 1));
        assert!(ran.is_empty(), "nothing was changed");

        // A preview does not wait, and says all that would be run.
        let (result, ran) = enable(&[stopping], true);
        assert_eq!((result.exit_code, result.commands.len()), (0, 2));
        assert!(ran.is_empty());
    }

    #[test]
    fn it_is_only_on_if_launchd_says_so_afterwards() {
        for after in [None, Some("SIGTERMed")] {
            let (result, ran) = enable(&[Some("running"), after], false);
            assert_eq!(ran, ["enable"]);
            assert_eq!((result.status, result.exit_code), ("failed", 1));
            assert_eq!(result.reason, Some("enable_override_set"));
        }
    }

    #[test]
    fn a_program_that_is_not_a_file_is_listed_without_reading_it() {
        use std::os::unix::ffi::OsStrExt;
        let home = TempHome::new();
        let pipe = home.root.join("pipe");
        let c_path = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: a valid C path.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        for (name, program) in [("pipe", pipe.as_path()), ("folder", &home.root)] {
            let path = write_agent(&home, &format!("{name}.plist"), name);
            let text = fs::read_to_string(&path).unwrap();
            let text = text.replace("/bin/sleep", program.to_str().unwrap());
            fs::write(&path, text).unwrap();
        }
        // On a thread of its own, as opening the pipe would never return.
        let (send, receive) = std::sync::mpsc::channel();
        let root = home.text().to_owned();
        std::thread::spawn(move || {
            let listed = list_in(&empty_state(), &root, &[Scope::UserAgent], |_| true);
            let signed = |listed: &ListedItem| listed.signature.is_some();
            let _ = send.send(listed.iter().map(signed).collect::<Vec<_>>());
        });
        let signed = receive.recv_timeout(Duration::from_secs(10));
        assert_eq!(signed, Ok(vec![false, false]));
    }

    #[test]
    fn a_program_with_an_unread_signature_is_marked_as_not_checked() {
        let home = TempHome::new();
        let program = home.root.join(".tools/program");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::copy("/bin/sleep", &program).unwrap();
        // It could name any other file as the one to read.
        fs::write(program.with_file_name("Info.plist"), "broken").unwrap();
        let path = write_agent(&home, "unread.plist", "unread");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("/bin/sleep", program.to_str().unwrap())).unwrap();
        let listed = list_in(&empty_state(), home.text(), &[Scope::UserAgent], |_| true);
        assert_eq!(listed[0].signature, None);
        let ids: Vec<_> = listed[0].reasons.iter().map(|reason| reason.id()).collect();
        assert!(ids.contains(&"signature_not_checked"), "{ids:?}");
        assert!(ids.contains(&"hidden_directory"), "{ids:?}");
    }

    #[test]
    fn a_program_that_may_not_be_read_is_not_checked() {
        let program = format!("{}/Contents/MacOS/Safari", crate::test_support::REFUSED_APP);
        let home = TempHome::new();
        let link = home.root.join("tool");
        std::os::unix::fs::symlink(program, &link).unwrap();
        assert!(link.is_file());
        let path = write_agent(&home, "away.plist", "away");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("/bin/sleep", link.to_str().unwrap())).unwrap();
        write_agent(&home, "near.plist", "near");
        let listed = list_in(&empty_state(), home.text(), &[Scope::UserAgent], |_| true);
        let seen = listed.iter().map(|listed| {
            let ids: Vec<_> = listed.reasons.iter().map(|reason| reason.id()).collect();
            (listed.checked, listed.signature.is_some(), ids)
        });
        let expected = [
            (
                false,
                false,
                vec!["temporary_directory", "signature_not_checked"],
            ),
            (true, true, vec![]),
        ];
        assert_eq!(seen.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_reported_path_that_may_not_be_read_is_not_followed() {
        let home = TempHome::new();
        write_agent(&home, "mine.plist", "mine");
        let items = rules::discover_in(home.text(), &[Scope::UserAgent]);
        // Out of another volume, to a place that would be recognised.
        let link = home.root.join("away");
        std::os::unix::fs::symlink("/System/Cryptexes/App", &link).unwrap();
        let reported = link.join("../../../../../Library/LaunchAgents/x.plist");
        let canonical = rules::canonical_path(&reported).unwrap();
        assert!(canonical.starts_with("/Library"), "{canonical:?}");
        let result = loaded_mismatch_result(&items[0], reported.to_str(), home.text());
        assert_eq!(result.reason, Some("plist_mismatch"));
    }
}
