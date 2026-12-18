//! Groups processes by the application they belong to.
//!
//! Each process is assigned by the first rule that matches:
//! 1. its executable lives inside an `.app` bundle: that app, unless the
//!    bundle is a system agent (see [`user_facing_bundle`]);
//! 2. the process macOS holds responsible for it belongs to an app: that app;
//! 3. an ancestor belongs to an app: that app;
//! 4. it is an operating system process: the single "macOS" group;
//! 5. otherwise: a group per executable name.

use std::collections::HashMap;

use libc::pid_t;

/// What the grouping rules need to know about a process.
#[derive(Debug, Clone, Default)]
pub struct Process {
    pub pid: pid_t,
    pub ppid: pid_t,
    pub uid: u32,
    pub name: String,
    pub path: Option<String>,
    /// Process macOS holds responsible for this one, if it is another process.
    pub responsible: Option<pid_t>,
    /// Physical footprint in bytes. `None` when the kernel denies access.
    pub memory: Option<u64>,
    /// CPU usage since the previous sample, where 100 is one full core.
    /// `None` when access is denied.
    pub cpu: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    App,
    System,
    Other,
}

#[derive(Debug)]
pub struct Group {
    pub name: String,
    pub kind: Kind,
    /// Bundle path of an application group.
    pub bundle: Option<String>,
    /// Indices into the process slice the group was built from.
    pub members: Vec<usize>,
    /// Sum over the members whose counters are readable.
    pub cpu: f32,
    pub memory: u64,
    /// Members whose CPU and memory the kernel would not disclose.
    pub unreadable: usize,
}

/// What identifies a group: two processes with equal keys share a group.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    /// Path of the outermost `.app` bundle.
    App(String),
    System,
    Other(String),
}

impl Key {
    pub fn kind(&self) -> Kind {
        match self {
            Key::App(_) => Kind::App,
            Key::System => Kind::System,
            Key::Other(_) => Kind::Other,
        }
    }

    /// Name shown to the user.
    pub fn name(&self) -> String {
        match self {
            Key::App(bundle) => {
                let file = bundle.rsplit('/').next().unwrap_or(bundle);
                file.strip_suffix(".app").unwrap_or(file).to_owned()
            }
            Key::System => "macOS".to_owned(),
            Key::Other(name) => name.clone(),
        }
    }

    /// Bundle path of an application group.
    pub fn bundle(&self) -> Option<&str> {
        match self {
            Key::App(bundle) => Some(bundle),
            Key::System | Key::Other(_) => None,
        }
    }
}

/// Executables under these directories belong to the operating system.
const SYSTEM_PREFIXES: [&str; 5] = [
    "/System/",
    "/usr/libexec/",
    "/usr/sbin/",
    "/sbin/",
    "/Library/Apple/",
];

pub fn group(processes: &[Process], current_uid: u32) -> Vec<Group> {
    let apps = owning_apps(processes, &|_| None);
    let mut groups: Vec<Group> = Vec::new();
    let mut by_key: HashMap<Key, usize> = HashMap::new();

    for (index, (process, app)) in processes.iter().zip(apps).enumerate() {
        let key = key(process, app, current_uid);
        let slot = *by_key.entry(key.clone()).or_insert_with(|| {
            groups.push(Group {
                name: key.name(),
                kind: key.kind(),
                bundle: key.bundle().map(str::to_owned),
                members: Vec::new(),
                cpu: 0.0,
                memory: 0,
                unreadable: 0,
            });
            groups.len() - 1
        });
        let group = &mut groups[slot];
        group.members.push(index);
        group.cpu += process.cpu.unwrap_or(0.0);
        match process.memory {
            Some(memory) => group.memory += memory,
            None => group.unreadable += 1,
        }
    }
    groups
}

/// The group of a process whose owning app (rules 1 to 3) is `app`.
pub fn key(process: &Process, app: Option<String>, current_uid: u32) -> Key {
    match app {
        Some(bundle) => Key::App(bundle),
        None if is_system(process, current_uid) => Key::System,
        None => Key::Other(process.name.clone()),
    }
}

/// Looks up the owning app of a process outside the slice being resolved:
/// `Some(app)` for a pid resolved earlier, `None` for an unknown pid.
pub type Known<'k> = dyn Fn(pid_t) -> Option<Option<&'k str>> + 'k;

/// Bundle path of the app that owns each process, per rules 1 to 3.
///
/// Responsible processes and ancestors missing from `processes` are looked
/// up with `known`, so a new process can be resolved against those seen in
/// earlier samples without resolving them again.
pub fn owning_apps(processes: &[Process], known: &Known<'_>) -> Vec<Option<String>> {
    let by_pid: HashMap<pid_t, usize> = processes
        .iter()
        .enumerate()
        .map(|(index, process)| (process.pid, index))
        .collect();
    let mut apps = vec![Lookup::Pending; processes.len()];
    let mut resolver = Resolver {
        processes,
        by_pid: &by_pid,
        known,
    };
    (0..processes.len())
        .map(|index| resolver.owning_app(index, &mut apps))
        .collect()
}

#[derive(Clone)]
enum Lookup {
    Pending,
    /// Being resolved further up the call stack; reaching it again is a cycle.
    Visiting,
    Done(Option<String>),
}

struct Resolver<'a, 'k> {
    processes: &'a [Process],
    by_pid: &'a HashMap<pid_t, usize>,
    known: &'a Known<'k>,
}

impl Resolver<'_, '_> {
    /// Bundle path of the app that owns process `index`, per rules 1 to 3.
    fn owning_app(&mut self, index: usize, apps: &mut [Lookup]) -> Option<String> {
        match &apps[index] {
            Lookup::Done(app) => return app.clone(),
            Lookup::Visiting => return None,
            Lookup::Pending => {}
        }
        apps[index] = Lookup::Visiting;
        let process = &self.processes[index];
        let app = process
            .path
            .as_deref()
            .and_then(user_facing_bundle)
            .map(str::to_owned)
            .or_else(|| self.inherited(process.responsible, apps))
            // launchd (pid 1) is everyone's ancestor and owns nothing.
            .or_else(|| self.inherited(Some(process.ppid).filter(|&ppid| ppid > 1), apps));
        apps[index] = Lookup::Done(app.clone());
        app
    }

    /// The app that owns process `pid`, wherever it was resolved.
    fn inherited(&mut self, pid: Option<pid_t>, apps: &mut [Lookup]) -> Option<String> {
        let pid = pid?;
        match self.by_pid.get(&pid) {
            Some(&owner) => self.owning_app(owner, apps),
            None => (self.known)(pid).flatten().map(str::to_owned),
        }
    }
}

/// Path of the outermost `.app` bundle containing `path`, if any.
///
/// Helpers nest their own bundle inside the main one, so the outermost
/// bundle is the application the user knows.
pub fn bundle_path(path: &str) -> Option<&str> {
    let end = path.find(".app/")? + ".app".len();
    Some(&path[..end])
}

/// Like [`bundle_path`], but skips the agents macOS ships as bundles under
/// `/System/Library/` (Dock, ControlCenter, widget hosts…). They are dozens
/// of small rows nobody launched, so they belong in the "macOS" group.
fn user_facing_bundle(path: &str) -> Option<&str> {
    const FINDER: &str = "/System/Library/CoreServices/Finder.app";
    bundle_path(path).filter(|&bundle| bundle == FINDER || !bundle.starts_with("/System/Library/"))
}

fn is_system(process: &Process, current_uid: u32) -> bool {
    match &process.path {
        Some(path) => SYSTEM_PREFIXES
            .iter()
            .any(|prefix| path.starts_with(prefix)),
        // Without a path all we know is the owner.
        None => process.uid != current_uid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: u32 = 501;

    fn process(pid: pid_t, ppid: pid_t, path: &str) -> Process {
        Process {
            pid,
            ppid,
            uid: ME,
            name: path.rsplit('/').next().unwrap().to_owned(),
            path: Some(path.to_owned()),
            memory: Some(100),
            ..Process::default()
        }
    }

    fn find<'a>(groups: &'a [Group], name: &str) -> &'a Group {
        groups
            .iter()
            .find(|group| group.name == name)
            .unwrap_or_else(|| panic!("no group named {name}"))
    }

    #[test]
    fn bundle_path_is_the_outermost_bundle() {
        let helper = "/Applications/Brave Browser.app/Contents/Frameworks/X.framework/Helpers/Brave Browser Helper.app/Contents/MacOS/Brave Browser Helper";
        assert_eq!(bundle_path(helper), Some("/Applications/Brave Browser.app"));
        assert_eq!(bundle_path("/usr/bin/ssh"), None);
    }

    #[test]
    fn helpers_spawned_by_launchd_join_their_bundle() {
        let processes = [
            process(10, 1, "/Applications/OrbStack.app/Contents/MacOS/OrbStack"),
            process(
                11,
                1,
                "/Applications/OrbStack.app/Contents/Frameworks/OrbStack Helper.app/Contents/MacOS/OrbStack Helper",
            ),
        ];
        let groups = group(&processes, ME);
        assert_eq!(groups.len(), 1);
        let orbstack = find(&groups, "OrbStack");
        assert_eq!(orbstack.kind, Kind::App);
        assert_eq!(orbstack.members, [0, 1]);
        assert_eq!(orbstack.memory, 200);
    }

    #[test]
    fn responsible_process_wins_over_parent() {
        let mut service = process(
            21,
            1,
            "/System/Library/Frameworks/WebKit.framework/XPCServices/WebContent.xpc/Contents/MacOS/WebContent",
        );
        service.responsible = Some(20);
        let processes = [
            process(20, 1, "/Applications/Safari.app/Contents/MacOS/Safari"),
            service,
        ];
        let groups = group(&processes, ME);
        assert_eq!(find(&groups, "Safari").members, [0, 1]);
    }

    #[test]
    fn descendants_inherit_the_app_of_an_ancestor() {
        let processes = [
            process(30, 1, "/Applications/Ghostty.app/Contents/MacOS/ghostty"),
            process(31, 30, "/bin/zsh"),
            process(32, 31, "/opt/homebrew/bin/node"),
        ];
        let groups = group(&processes, ME);
        assert_eq!(find(&groups, "Ghostty").members, [0, 1, 2]);
    }

    #[test]
    fn system_and_standalone_processes_fall_back() {
        let mut daemon = process(40, 1, "/usr/libexec/logd");
        daemon.uid = 0;
        daemon.memory = None;
        let mut hidden = Process {
            pid: 41,
            ppid: 1,
            uid: 0,
            name: "hidden".to_owned(),
            ..Process::default()
        };
        hidden.memory = None;
        let processes = [
            daemon,
            hidden,
            process(42, 1, "/opt/homebrew/bin/syncthing"),
        ];
        let groups = group(&processes, ME);
        let system = find(&groups, "macOS");
        assert_eq!(system.kind, Kind::System);
        assert_eq!(system.members, [0, 1]);
        assert_eq!(system.unreadable, 2);
        assert_eq!(find(&groups, "syncthing").kind, Kind::Other);
    }

    #[test]
    fn system_agent_bundles_fold_into_macos() {
        let mut lookup = process(
            63,
            1,
            "/System/Library/PrivateFrameworks/Lookup.framework/LookupViewService.app/Contents/MacOS/LookupViewService",
        );
        lookup.responsible = Some(62);
        let processes = [
            process(
                60,
                1,
                "/System/Library/CoreServices/Dock.app/Contents/MacOS/Dock",
            ),
            process(
                61,
                1,
                "/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder",
            ),
            process(62, 1, "/System/Applications/Notes.app/Contents/MacOS/Notes"),
            lookup,
        ];
        let groups = group(&processes, ME);
        assert_eq!(find(&groups, "macOS").members, [0]);
        assert_eq!(find(&groups, "Finder").kind, Kind::App);
        // A system agent working for an app still counts towards that app.
        assert_eq!(find(&groups, "Notes").members, [2, 3]);
    }

    #[test]
    fn owners_resolved_earlier_are_looked_up() {
        // Pid 30 (Ghostty) and 40 (a daemon) were resolved in an earlier
        // sample; only the newcomers are passed in.
        let known = |pid| match pid {
            30 => Some(Some("/Applications/Ghostty.app")),
            40 => Some(None),
            _ => None,
        };
        let mut service = process(52, 1, "/usr/libexec/helper");
        service.responsible = Some(40);
        let processes = [
            process(50, 30, "/bin/zsh"),
            process(51, 50, "/opt/homebrew/bin/node"),
            service,
            process(53, 99, "/opt/homebrew/bin/orphan"),
        ];
        let apps = owning_apps(&processes, &known);
        let ghostty = Some("/Applications/Ghostty.app".to_owned());
        assert_eq!(apps, [ghostty.clone(), ghostty, None, None]);
        assert_eq!(key(&processes[2], None, ME), Key::System);
        assert_eq!(
            key(&processes[3], None, ME),
            Key::Other("orphan".to_owned())
        );
    }

    #[test]
    fn parent_cycles_do_not_recurse_forever() {
        let processes = [process(50, 51, "/bin/a"), process(51, 50, "/bin/b")];
        assert_eq!(group(&processes, ME).len(), 2);
    }
}
