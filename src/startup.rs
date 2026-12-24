//! What starts by itself, told for a person who does not know what a launch
//! agent is.
//!
//! The items and what may be changed are those of `monirust-cli launch-items`,
//! from [`launch_control`]. Here they only get a name and are gathered by who
//! made them. That is taken from signatures and folders, never from a label:
//! anyone can choose a label.

use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::app_names;
use crate::disk;
use crate::lang::Text;
use crate::launch_control::{self, Action, HomeError, Listed, ListedItem};
use crate::launch_items::{self, Locked, Reason, Refusal, Scope};
use crate::signature::{Signature, SignatureCache};
use crate::sys;
use crate::texts;
use crate::unknown;

/// Programs that run something else, which is what the item is about.
const LAUNCHERS: [&str; 21] = [
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "csh",
    "tcsh",
    "fish",
    "env",
    "open",
    "osascript",
    "python",
    "node",
    "ruby",
    "perl",
    "php",
    "java",
    "deno",
    "bun",
    "tclsh",
    "lua",
];

/// Folders of programs that come with macOS. One of them set to start by an
/// item that is not Apple's says nothing about who wrote the item.
const SYSTEM_FOLDERS: [&str; 5] = [
    "/bin/",
    "/sbin/",
    "/usr/bin/",
    "/usr/sbin/",
    "/usr/libexec/",
];

/// The developers' team identifiers with the names of the apps each has in
/// the Applications folder.
pub type Apps = BTreeMap<String, Vec<String>>;

/// A launch item with what is needed to say in plain words what it is.
pub struct Source {
    pub listed: ListedItem,
    pub locked: Option<Locked>,
    pub program: Program,
    /// The app that `/usr/bin/open` opens for it, and who signed that.
    pub opens: Option<(String, Signature)>,
}

/// What the disk says of the program of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    There,
    Gone,
    /// It is not to be looked at, or macOS did not let it be read.
    NotSeen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// launchd did not answer.
    NotKnown,
    Running,
    Waiting,
    Off,
    /// Turned off, but it has not stopped yet.
    OffRunning,
}

impl State {
    pub fn text(self) -> Text {
        match self {
            State::NotKnown => texts::STATE_NOT_KNOWN,
            State::Running => texts::STATE_RUNNING,
            State::Waiting => texts::STATE_WAITING,
            State::Off => texts::STATE_OFF,
            State::OffRunning => texts::STATE_OFF_RUNNING,
        }
    }
}

/// One launch item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub label: String,
    pub plist: String,
    /// Its program without arguments.
    pub program: Option<String>,
    pub signature: Option<String>,
    /// Everything the command line marks in it.
    pub reasons: String,
    pub state: State,
    pub pid: Option<i32>,
    pub warning: Option<Text>,
    pub locked: Option<Locked>,
    pub can_change: bool,
    /// Tells whether its file is still the one that was read.
    pub digest: u64,
}

impl Part {
    /// What identifies it when it is to be changed.
    pub fn listed(&self) -> Listed {
        Listed {
            label: self.label.clone(),
            plist: self.plist.clone(),
            digest: self.digest,
        }
    }

    pub fn is_stopping(&self) -> bool {
        self.state == State::OffRunning
    }

    fn is_on(&self) -> bool {
        !matches!(self.state, State::Off | State::OffRunning)
    }
}

/// What tells a row from the others, also after the list is read again.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Id {
    /// The items of one developer, by team identifier; `mine` as in [`Thing`].
    Developer {
        mine: bool,
        team: String,
    },
    /// An item on its own, by its file.
    Item(String),
    MacOs,
}

/// What a person would call one thing: all that a developer has set to start,
/// or an item whose author is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thing {
    pub id: Id,
    pub name: String,
    /// The developer, when the name is that of an app.
    pub by: Option<String>,
    /// In the user's own folder, and not in one for the whole Mac.
    pub mine: bool,
    /// At least one; more than one only for a developer or macOS.
    pub parts: Vec<Part>,
}

impl Thing {
    /// Its only part, if it has no more.
    pub fn single(&self) -> Option<&Part> {
        match self.parts.as_slice() {
            [part] => Some(part),
            _ => None,
        }
    }

    /// The line under its name.
    pub fn summary(&self) -> String {
        let mut words = Vec::new();
        if self.id == Id::MacOs {
            words.push(texts::PART_OF_MACOS.to_string());
        } else if self.mine || self.single().is_some() {
            // Of a group for the whole Mac each part says its own.
            words.push(self.state_text().to_string());
        }
        words.extend(self.by.as_deref().map(texts::made_by));
        if self.single().is_none() {
            words.push(texts::parts_count(self.parts.len()));
        }
        words.join(" · ")
    }

    fn state_text(&self) -> Text {
        let has = |state| self.parts.iter().any(|part| part.state == state);
        let on = self.parts.iter().filter(|part| part.is_on()).count();
        if has(State::NotKnown) {
            State::NotKnown.text()
        } else if on != 0 && on != self.parts.len() {
            texts::STATE_PARTLY
        } else if has(State::Running) {
            State::Running.text()
        } else if has(State::Waiting) {
            State::Waiting.text()
        } else if has(State::OffRunning) {
            State::OffRunning.text()
        } else {
            State::Off.text()
        }
    }

    pub fn warning(&self) -> Option<Text> {
        self.parts.iter().find_map(|part| part.warning)
    }
}

/// Whether the switch of `parts` is on, if any of them can be changed.
pub fn switch(parts: &[Part]) -> Option<bool> {
    let mut parts = parts.iter().filter(|part| part.can_change).peekable();
    parts.peek()?;
    Some(parts.any(Part::is_on))
}

/// Those of `parts` that pressing their switch changes, and how.
pub fn pressed(parts: &[Part]) -> Option<(Action, Vec<Part>)> {
    let on = switch(parts)?;
    let action = if on { Action::Disable } else { Action::Enable };
    let parts = parts
        .iter()
        .filter(|part| part.can_change && part.is_on() == on);
    Some((action, parts.cloned().collect()))
}

/// Those of `asked` that are not as `action` was to leave them, now that the
/// list has been read again: `launchctl` can succeed on something else.
pub fn unchanged(action: Action, asked: &[Part], now: &[Thing]) -> Vec<Part> {
    let is_done = |part: &Part| match action {
        Action::Disable => matches!(part.state, State::Off | State::OffRunning),
        Action::Enable => matches!(part.state, State::Running | State::Waiting),
    };
    let done = |asked: &&Part| {
        now.iter()
            .flat_map(|thing| &thing.parts)
            .any(|part| part.plist == asked.plist && part.label == asked.label && is_done(part))
    };
    asked.iter().filter(|part| !done(part)).cloned().collect()
}

/// Everything that can start by itself except what is part of macOS. Not for
/// the main thread.
pub fn read_installed() -> Result<Vec<Thing>, HomeError> {
    let home = launch_control::current_home()?;
    let scopes = [Scope::UserAgent, Scope::LocalAgent, Scope::LocalDaemon];
    let listed = launch_control::list(&home, sys::current_uid(), &scopes, |_| true);
    // Whether a label is only the user's takes knowing them all.
    let items = launch_items::discover(&home);
    let mut signatures = SignatureCache::default();
    let sources: Vec<_> = listed
        .into_iter()
        .map(|listed| Source {
            locked: launch_items::locked(&items, &listed.item),
            program: program_of(&listed),
            opens: opened_app(&listed).and_then(|bundle| {
                let signature = app_signature(&bundle, &mut signatures)?;
                Some((bundle, signature))
            }),
            listed,
        })
        .collect();
    let wanted = sources
        .iter()
        .any(|source| matches!(author(source), Author::Developer { .. }));
    let apps = if wanted {
        installed_apps(Path::new("/Applications"), &mut signatures)
    } else {
        Apps::new()
    };
    Ok(things(&sources, &apps))
}

/// What is part of macOS, as one thing, without looking at its programs.
pub fn list_macos() -> Result<Vec<Thing>, HomeError> {
    macos(|_| false)
}

/// The same with who signed each program. There are hundreds, and reading them
/// can take many seconds the first time; it stops early once `cancelled`.
pub fn read_macos(cancelled: &AtomicBool) -> Result<Vec<Thing>, HomeError> {
    macos(|_| !cancelled.load(Ordering::Relaxed))
}

fn macos(may_look: impl Fn(&str) -> bool) -> Result<Vec<Thing>, HomeError> {
    let home = launch_control::current_home()?;
    let scopes = [Scope::SystemAgent, Scope::SystemDaemon];
    let sources: Vec<_> = launch_control::list(&home, sys::current_uid(), &scopes, may_look)
        .into_iter()
        .map(|listed| Source {
            locked: Some(Locked::Refused(Refusal::Apple)),
            program: Program::NotSeen,
            opens: None,
            listed,
        })
        .collect();
    Ok(things(&sources, &Apps::new()))
}

fn program_of(listed: &ListedItem) -> Program {
    match listed.item.program.as_deref() {
        // A name without a folder is looked for by launchd, not from here.
        Some(program) if listed.checked && program.starts_with('/') => look(Path::new(program)),
        _ => Program::NotSeen,
    }
}

/// What the disk says of a program that may be looked at.
#[expect(
    clippy::disallowed_methods,
    reason = "`launch_control::list` cleared it"
)]
fn look(program: &Path) -> Program {
    match std::fs::metadata(program) {
        // Opening something else, such as a pipe, could wait for ever.
        Ok(metadata) if !metadata.is_file() => Program::NotSeen,
        Ok(_) if std::fs::File::open(program).is_ok() => Program::There,
        Err(error) if error.kind() == ErrorKind::NotFound => Program::Gone,
        _ => Program::NotSeen,
    }
}

/// The bundle that an item started through `/usr/bin/open` opens, if its
/// arguments leave no doubt.
fn opened_app(listed: &ListedItem) -> Option<String> {
    if listed.item.program.as_deref() != Some("/usr/bin/open") {
        return None;
    }
    let mut named = None;
    let mut arguments = listed.item.arguments.iter().skip(1);
    while let Some(argument) = arguments.next() {
        let bundle = match argument.as_str() {
            "--args" => break,
            // These take no value.
            "-W" | "-g" | "-j" | "-n" | "-F" => continue,
            "-a" => arguments.next()?,
            _ => argument,
        };
        let bundle = bundle.trim_end_matches('/');
        let is_app = bundle.starts_with('/')
            && Path::new(bundle)
                .extension()
                .is_some_and(|extension| extension == "app");
        if !is_app || named.is_some() {
            return None;
        }
        named = Some(bundle.to_owned());
    }
    named
}

/// Who signed the app at `bundle`, if it is there for all we may see.
fn app_signature(bundle: &str, signatures: &mut SignatureCache) -> Option<Signature> {
    is_folder(Path::new(bundle))
        .then(|| signatures.get(bundle).cloned())
        .flatten()
}

/// Whether there is a folder at `path`, as far as the disk may be read.
fn is_folder(path: &Path) -> bool {
    disk::readable(path).is_some_and(|path| path.is_dir())
}

/// What is in `folder`: nothing if it is not one, or may not be read.
fn inside(folder: &Path) -> Vec<PathBuf> {
    let entries = disk::readable(folder).and_then(|folder| folder.read_dir().ok());
    let entries = entries.into_iter().flatten();
    entries.flatten().map(|entry| entry.path()).collect()
}

/// The apps in `folder` and in the folders right inside it, by developer.
fn installed_apps(folder: &Path, signatures: &mut SignatureCache) -> Apps {
    let is_app = |path: &Path| path.extension().is_some_and(|extension| extension == "app");
    let mut paths = Vec::new();
    for path in inside(folder) {
        if is_app(&path) {
            paths.push(path);
        } else {
            paths.extend(inside(&path).into_iter().filter(|path| is_app(path)));
        }
    }
    let mut apps = Apps::new();
    for path in &paths {
        let Some(path) = path.to_str() else { continue };
        let signature = app_signature(path, signatures);
        if let Some((team, _)) = signature.as_ref().and_then(developer) {
            let names = apps.entry(team).or_default();
            names.push(app_names::shown(path).into_owned());
        }
    }
    apps
}

/// The team identifier and the name of the developer who signed something.
fn developer(signature: &Signature) -> Option<(String, String)> {
    let (team, name) = match signature {
        Signature::DeveloperId { name, team } => (team, name.clone()),
        Signature::AppStore { name, team } => (team, name.clone().unwrap_or_default()),
        Signature::Apple | Signature::AdHoc | Signature::Unsigned => return None,
    };
    (!team.is_empty()).then(|| (team.clone(), name))
}

/// Who is known to have made an item.
enum Author {
    MacOs,
    Developer {
        team: String,
        name: String,
    },
    /// Run by a launcher, so its signature is not the author's.
    Script,
    NotKnown,
}

fn author(source: &Source) -> Author {
    if source.listed.item.scope.is_apple() {
        return Author::MacOs;
    }
    let signature = match (&source.opens, &source.listed.signature) {
        (Some((_, signature)), _) => match signature {
            Signature::AdHoc | Signature::Unsigned => return Author::Script,
            signature => signature,
        },
        (None, _) if is_launcher(source.listed.item.program.as_deref()) => return Author::Script,
        (None, Some(signature)) => signature,
        (None, None) => return Author::NotKnown,
    };
    match developer(signature) {
        Some((team, name)) => Author::Developer { team, name },
        None => Author::NotKnown,
    }
}

fn is_launcher(program: Option<&str>) -> bool {
    let Some(program) = program else {
        return false;
    };
    if SYSTEM_FOLDERS
        .iter()
        .any(|folder| program.starts_with(folder))
    {
        return true;
    }
    // `python3.12` is Python.
    let file = file_name(program).trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    LAUNCHERS
        .iter()
        .any(|launcher| launcher.eq_ignore_ascii_case(file))
}

fn file_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

/// The outermost `.app` in a path.
fn outermost_app(path: &str) -> Option<&str> {
    let end = path.find(".app/").map(|start| start + ".app".len());
    let end = end.or_else(|| path.ends_with(".app").then_some(path.len()))?;
    Some(&path[..end])
}

/// The last word of a label or of a file named like one.
fn last_word(label: &str) -> &str {
    label
        .rsplit('.')
        .find(|word| !word.is_empty())
        .unwrap_or(label)
}

/// The program of an item, never its arguments. One that was not found can be
/// a whole command written as if it were a path, so only its first word shows.
fn shown_program(program: &str, seen: Program) -> String {
    match program.split_once(char::is_whitespace) {
        Some((first, _)) if seen != Program::There => format!("{first}…"),
        _ => program.to_owned(),
    }
}

/// A name for one item by itself.
fn part_name(source: &Source) -> String {
    let item = &source.listed.item;
    if let (Some((bundle, _)), false) = (&source.opens, matches!(author(source), Author::Script)) {
        return app_names::shown(bundle).into_owned();
    }
    let by_label = || last_word(&item.label).to_owned();
    let Some(program) = item.program.as_deref() else {
        return by_label();
    };
    // As in `shown_program`, what follows a space may be an argument.
    let is_path = source.program == Program::There
        || item.scope.is_apple()
        || !program.contains(char::is_whitespace);
    if !is_path || (is_launcher(Some(program)) && !item.scope.is_apple()) {
        return by_label();
    }
    if let Some(app) = outermost_app(program) {
        return app_names::shown(app).into_owned();
    }
    let file = file_name(program);
    if file.is_empty() {
        by_label()
    } else if file.matches('.').count() > 1 {
        last_word(file).to_owned()
    } else {
        file.to_owned()
    }
}

/// Whether it is known to be stopped. Something that runs does something,
/// whatever has become of its file.
fn is_stopped(listed: &ListedItem) -> bool {
    listed.state_read && listed.pid.is_none()
}

/// The one thing about an item that is worth a warning.
fn warning(source: &Source) -> Option<Text> {
    let listed = &source.listed;
    if listed.item.scope.is_apple() {
        return None;
    }
    if listed.item.program.is_none() && is_stopped(listed) {
        return Some(texts::WARN_NO_PROGRAM);
    }
    if source.program == Program::Gone && is_stopped(listed) {
        return Some(texts::WARN_GONE);
    }
    if matches!(author(source), Author::Script) {
        return Some(texts::WARN_SCRIPT);
    }
    listed.reasons.iter().find_map(|reason| match reason {
        Reason::Unknown(unknown::Reason::Unsigned | unknown::Reason::AdHoc)
            if source.program != Program::There =>
        {
            None
        }
        // Not there, but not because the disk said so.
        Reason::MissingProgram => None,
        Reason::Unknown(reason) => Some(reason.plain()),
    })
}

fn part(source: &Source) -> Part {
    let listed = &source.listed;
    let state = match (listed.state_read, listed.disabled, listed.pid) {
        (false, ..) => State::NotKnown,
        (true, false, Some(_)) => State::Running,
        (true, false, None) => State::Waiting,
        (true, true, Some(_)) => State::OffRunning,
        (true, true, None) => State::Off,
    };
    let unchecked = !listed.checked && !listed.item.scope.is_apple();
    let unchecked = unchecked.then_some(texts::PROGRAM_NOT_CHECKED);
    let reasons = listed
        .reasons
        .iter()
        .filter(|&&reason| reason != Reason::MissingProgram || is_stopped(listed))
        .map(|reason| reason.text());
    let signature = match &source.opens {
        Some((_, signature)) => Some(signature),
        None => listed.signature.as_ref(),
    };
    Part {
        name: part_name(source),
        label: listed.item.label.clone(),
        plist: listed.item.plist.clone(),
        program: match (&source.opens, &listed.item.program) {
            (Some((bundle, _)), _) => Some(bundle.clone()),
            (None, program) => program
                .as_deref()
                .map(|program| shown_program(program, source.program)),
        },
        signature: signature.map(Signature::describe),
        reasons: crate::cleanup::sentence(reasons.chain(unchecked).map(|text| text.to_string())),
        state,
        pid: listed.pid,
        warning: warning(source),
        can_change: source.locked.is_none() && listed.state_read,
        locked: source.locked,
        digest: listed.item.digest,
    }
}

/// Gathers the items into things: first the user's own, then those for the
/// whole Mac, by name, with macOS itself last.
pub fn things(sources: &[Source], apps: &Apps) -> Vec<Thing> {
    let mut things: BTreeMap<Id, Thing> = BTreeMap::new();
    for source in sources {
        let part = part(source);
        let mine = !matches!(
            source.locked,
            Some(Locked::Refused(Refusal::MachineWide | Refusal::Apple))
        );
        let (id, name, by) = match author(source) {
            Author::MacOs => (Id::MacOs, "macOS".to_owned(), None),
            Author::Developer { team, name } => {
                let (name, by) = match apps.get(&team).map(Vec::as_slice) {
                    Some([app]) => (app.clone(), Some(name).filter(|name| !name.is_empty())),
                    _ if name.is_empty() => (part.name.clone(), None),
                    _ => (name, None),
                };
                (Id::Developer { mine, team }, name, by)
            }
            Author::Script | Author::NotKnown => {
                (Id::Item(part.plist.clone()), part.name.clone(), None)
            }
        };
        let thing = things.entry(id.clone()).or_insert_with(|| Thing {
            id,
            name,
            by,
            mine,
            parts: Vec::new(),
        });
        thing.parts.push(part);
    }
    let mut things: Vec<_> = things.into_values().collect();
    for thing in &mut things {
        tell_apart(&mut thing.parts);
    }
    things.sort_by_cached_key(|thing| {
        (
            !thing.mine,
            thing.id == Id::MacOs,
            thing.name.to_lowercase(),
            thing.id.clone(),
        )
    });
    things
}

/// Parts that would read the same are named after their labels.
fn tell_apart(parts: &mut [Part]) {
    let mut seen = HashSet::new();
    let repeated: HashSet<String> = parts
        .iter()
        .filter(|part| !seen.insert(part.name.clone()))
        .map(|part| part.name.clone())
        .collect();
    for part in parts.iter_mut() {
        if repeated.contains(&part.name) {
            part.name = last_word(&part.label).to_owned();
        }
    }
    parts.sort_by_cached_key(|part| (part.name.to_lowercase(), part.label.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch_items::LaunchItem;

    fn signed(team: &str, name: &str) -> Option<Signature> {
        Some(Signature::DeveloperId {
            name: name.to_owned(),
            team: team.to_owned(),
        })
    }

    fn source(scope: Scope, label: &str, program: &str, signature: Option<Signature>) -> Source {
        let reasons =
            launch_items::classify_program(Some(program), signature.is_some(), signature.as_ref());
        let item = LaunchItem {
            label: label.to_owned(),
            plist: format!("/example/{}/{label}.plist", scope.id()),
            scope,
            program: Some(program.to_owned()),
            arguments: vec![program.to_owned()],
            disabled_in_plist: false,
            digest: 0,
        };
        Source {
            locked: launch_items::locked(std::slice::from_ref(&item), &item),
            program: if signature.is_some() {
                Program::There
            } else {
                Program::Gone
            },
            opens: None,
            listed: ListedItem {
                item,
                signature,
                reasons,
                checked: true,
                state_read: true,
                loaded: true,
                running: false,
                pid: None,
                disabled: false,
                can_disable: scope.is_user_agent(),
            },
        }
    }

    fn apps(list: &[(&str, &[&str])]) -> Apps {
        list.iter()
            .map(|(team, names)| {
                let names = names.iter().map(|&name| name.to_owned()).collect();
                ((*team).to_owned(), names)
            })
            .collect()
    }

    #[test]
    fn gathers_a_developer_under_its_only_app() {
        let sources = [
            source(
                Scope::LocalDaemon,
                "com.acme.one",
                "/Library/Acme/com.acme.guard.helper",
                signed("T1", "Acme Inc."),
            ),
            source(
                Scope::LocalAgent,
                "com.acme.two",
                "/Library/Acme/agent",
                signed("T1", "Acme Inc."),
            ),
        ];
        let one = things(&sources, &apps(&[("T1", &["Acme Guard"])]));
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].name, "Acme Guard");
        assert_eq!(one[0].summary(), "By Acme Inc. · 2 parts");
        let names: Vec<_> = one[0].parts.iter().map(|part| part.name.as_str()).collect();
        assert_eq!(names, ["agent", "helper"]);

        let several = things(&sources, &apps(&[("T1", &["Acme A", "Acme B"])]));
        assert_eq!(several[0].name, "Acme Inc.");
        assert_eq!(several[0].summary(), "2 parts");
    }

    #[test]
    fn an_item_of_an_app_has_the_name_the_table_shows() {
        let inside = source(
            Scope::SystemAgent,
            "com.example.seek",
            "/System/Applications/FindMy.app/Contents/MacOS/agent",
            Some(Signature::Apple),
        );
        let mut opener = source(
            Scope::UserAgent,
            "com.example.start",
            "/usr/bin/open",
            Some(Signature::Apple),
        );
        opener.opens = Some((
            "/System/Applications/FindMy.app".to_owned(),
            Signature::Apple,
        ));
        for source in [inside, opener] {
            assert_eq!(part_name(&source), "FindMy");
            app_names::with(
                |_| "Buscar".to_owned(),
                || assert_eq!(part_name(&source), "Buscar"),
            );
        }
    }

    #[test]
    fn a_group_of_one_counts_no_parts_and_says_its_state() {
        let sources = [source(
            Scope::UserAgent,
            "com.acme.sync",
            "/opt/acme/sync",
            signed("T1", "Acme"),
        )];
        let things = things(&sources, &apps(&[("T1", &["Acme Notes"])]));
        assert_eq!(things[0].summary(), "On · not running now · By Acme");
        assert_eq!(switch(&things[0].parts), Some(true));
    }

    #[test]
    fn never_joins_by_label_nor_calls_a_launcher_apples() {
        let mut python = source(
            Scope::UserAgent,
            "com.acme.python",
            "/opt/python/bin/python3.12",
            signed("T1", "Acme"),
        );
        python.listed.disabled = true;
        let sources = [
            source(
                Scope::UserAgent,
                "com.acme.sync",
                "/opt/acme/sync",
                signed("T1", "Acme"),
            ),
            source(
                Scope::UserAgent,
                "com.acme.shell-job",
                "/bin/sh",
                Some(Signature::Apple),
            ),
            source(
                Scope::UserAgent,
                "com.acme.fake",
                "/opt/fake/tool",
                Some(Signature::Unsigned),
            ),
            python,
        ];
        let things = things(&sources, &Apps::new());
        let rows: Vec<_> = things
            .iter()
            .map(|thing| (thing.name.as_str(), thing.warning()))
            .collect();
        assert_eq!(
            rows,
            [
                ("Acme", None),
                ("python", Some(texts::WARN_SCRIPT)),
                ("shell-job", Some(texts::WARN_SCRIPT)),
                ("tool", Some(texts::WARN_UNSIGNED)),
            ]
        );
    }

    #[test]
    fn an_app_that_is_opened_counts_only_with_its_own_signature() {
        let mut opener = source(
            Scope::LocalAgent,
            "com.acme.start",
            "/usr/bin/open",
            Some(Signature::Apple),
        );
        opener.listed.item.arguments = ["/usr/bin/open", "-W", "/Applications/Acme Guard.app"]
            .map(str::to_owned)
            .to_vec();
        let bundle = opened_app(&opener.listed).unwrap();
        assert_eq!(bundle, "/Applications/Acme Guard.app");

        opener.opens = Some((bundle.clone(), Signature::Unsigned));
        let unverified = things(std::slice::from_ref(&opener), &Apps::new());
        assert_eq!(unverified[0].name, "start");
        assert_eq!(unverified[0].warning(), Some(texts::WARN_SCRIPT));

        opener.opens = Some((bundle, signed("T1", "Acme").unwrap()));
        let verified = things(
            std::slice::from_ref(&opener),
            &apps(&[("T1", &["Acme Guard"])]),
        );
        assert_eq!(verified[0].name, "Acme Guard");
        assert_eq!(verified[0].warning(), None);

        for doubt in [
            &["-b", "com.acme.guard"][..],
            &["/Applications/A.app", "/Applications/B.app"],
            &["https://example.com/x.app"],
            &["--args", "/Applications/A.app"],
        ] {
            let mut arguments = vec!["/usr/bin/open".to_owned()];
            arguments.extend(doubt.iter().map(|&word| word.to_owned()));
            opener.listed.item.arguments = arguments;
            assert_eq!(opened_app(&opener.listed), None, "{doubt:?}");
        }
    }

    #[test]
    fn a_program_that_was_not_looked_at_gets_no_warning() {
        let mut hidden = source(Scope::UserAgent, "com.acme.sync", "/Volumes/X/sync", None);
        assert_eq!(warning(&hidden), Some(texts::WARN_GONE));
        hidden.program = Program::NotSeen;
        hidden.listed.checked = false;
        hidden.listed.reasons = launch_items::classify_path("/Volumes/X/sync");
        assert_eq!(warning(&hidden), None);
        assert_eq!(part_name(&hidden), "sync");
    }

    #[test]
    fn a_program_with_an_unread_signature_gets_a_warning() {
        let mut unread = source(Scope::UserAgent, "com.acme.sync", "/opt/sync", None);
        unread.program = Program::There;
        for (path, expected) in [
            ("/opt/sync", texts::WARN_NOT_CHECKED),
            // It says more.
            ("/Users/me/Downloads/sync", texts::WARN_DOWNLOADS),
        ] {
            unread.listed.reasons = launch_items::classify_program(Some(path), true, None);
            assert_eq!(warning(&unread), Some(expected), "{path}");
        }
    }

    #[test]
    fn a_command_in_place_of_a_path_shows_no_argument() {
        let secret = source(
            Scope::UserAgent,
            "com.acme.job",
            "/opt/job --password hunter2/x.app/y",
            None,
        );
        let part = part(&secret);
        assert_eq!(part.name, "job");
        assert!(!format!("{part:?}").contains("hunter2"), "{part:?}");
    }

    #[test]
    fn the_whole_mac_and_macos_cannot_be_changed() {
        let sources = [
            source(
                Scope::SystemAgent,
                "com.apple.a",
                "/usr/libexec/a",
                Some(Signature::Apple),
            ),
            source(
                Scope::SystemDaemon,
                "com.apple.b",
                "/bin/sh",
                Some(Signature::Apple),
            ),
            source(
                Scope::LocalDaemon,
                "com.acme.d",
                "/Library/Acme/d",
                signed("T1", "Zeta"),
            ),
            source(
                Scope::UserAgent,
                "com.acme.u",
                "/opt/acme/u",
                signed("T1", "Zeta"),
            ),
        ];
        let things = things(&sources, &Apps::new());
        let rows: Vec<_> = things
            .iter()
            .map(|thing| {
                (
                    thing.name.as_str(),
                    thing.mine,
                    switch(&thing.parts),
                    thing.warning(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("Zeta", true, Some(true), None),
                ("Zeta", false, None, None),
                ("macOS", false, None, None),
            ]
        );
        assert_eq!(things[2].summary(), "Part of macOS · 2 parts");
    }

    #[test]
    fn a_switch_changes_only_what_is_in_the_way() {
        let make = |label: &str, disabled| {
            let mut source = source(
                Scope::UserAgent,
                label,
                "/opt/acme/tool",
                signed("T1", "Acme"),
            );
            source.listed.disabled = disabled;
            source
        };
        let labels = |thing: &Thing| {
            let (action, parts) = pressed(&thing.parts).unwrap();
            let labels: Vec<_> = parts.into_iter().map(|part| part.label).collect();
            (action, labels.join(" "))
        };
        let mixed = &things(&[make("a.on", false), make("a.off", true)], &Apps::new())[0];
        assert_eq!(mixed.summary(), "Partly on · 2 parts");
        assert_eq!(labels(mixed), (Action::Disable, "a.on".to_owned()));
        let off = &things(&[make("a.x", true), make("a.y", true)], &Apps::new())[0];
        assert_eq!(off.summary(), "Off · 2 parts");
        assert_eq!(labels(off), (Action::Enable, "a.x a.y".to_owned()));
        // The same program twice: the labels tell them apart.
        let names: Vec<_> = off.parts.iter().map(|part| part.name.as_str()).collect();
        assert_eq!(names, ["x", "y"]);
    }

    #[test]
    fn finds_apps_only_one_folder_deep() {
        let folder = crate::test_folder::TestFolder::new();
        for app in ["One.app", "Suite/Two.app", "Suite/More/Three.app"] {
            std::fs::create_dir_all(folder.join(app)).unwrap();
        }
        let mut signatures = SignatureCache::default();
        for app in ["One.app", "Suite/Two.app", "Suite/More/Three.app"] {
            let path = folder.join(app);
            signatures.insert(path.to_str().unwrap(), signed("T1", "Acme").unwrap());
        }
        let mut found = installed_apps(&folder, &mut signatures);
        let mut names = found.remove("T1").unwrap();
        names.sort();
        assert_eq!(names, ["One", "Two"]);
    }

    #[test]
    fn an_app_that_may_not_be_read_is_not_looked_for() {
        use crate::test_support::REFUSED_APP;
        use std::os::unix::fs::symlink;

        let folder = crate::test_folder::TestFolder::new();
        symlink(REFUSED_APP, folder.join("Away.app")).unwrap();
        symlink(
            Path::new(REFUSED_APP).parent().unwrap(),
            folder.join("Suite"),
        )
        .unwrap();
        let mut signatures = SignatureCache::default();
        // As if it had been read, to see that nobody gets to ask for it.
        for app in ["Away.app", "Suite/Safari.app"] {
            let app = folder.join(app);
            assert!(app.is_dir() && !is_folder(&app));
            let app = app.to_str().unwrap();
            signatures.insert(app, signed("T1", "Acme").unwrap());
            assert_eq!(app_signature(app, &mut signatures), None);
        }
        assert!(inside(&folder.join("Suite")).is_empty());
        assert!(installed_apps(&folder, &mut signatures).is_empty());
        assert_eq!(inside(&folder).len(), 2);
    }

    #[test]
    fn what_runs_is_never_said_to_do_nothing() {
        let mut updated = source(Scope::UserAgent, "com.acme.sync", "/opt/acme/sync", None);
        updated.listed.pid = Some(7);
        for disabled in [false, true] {
            updated.listed.disabled = disabled;
            assert_eq!(warning(&updated), None);
            assert_eq!(part(&updated).reasons, "");
        }
        updated.listed.item.program = None;
        assert_eq!(warning(&updated), None);
        updated.listed.pid = None;
        assert_eq!(warning(&updated), Some(texts::WARN_NO_PROGRAM));
        // Nobody said that it is stopped.
        updated.listed.state_read = false;
        assert_eq!(warning(&updated), None);
    }

    #[test]
    fn a_program_that_cannot_be_read_is_not_gone() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::test_folder::TestFolder::new();
        let folder = root.join("closed");
        std::fs::create_dir(&folder).unwrap();
        let program = folder.join("tool");
        std::fs::write(&program, "x").unwrap();
        let allow = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let there = look(&program);
        allow(&program, 0o000);
        let closed = look(&program);
        allow(&folder, 0o000);
        let hidden = look(&program);
        allow(&folder, 0o700);
        let is_folder = look(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(there, Program::There);
        assert_eq!(closed, Program::NotSeen);
        assert_eq!(hidden, Program::NotSeen);
        assert_eq!(is_folder, Program::NotSeen);
        assert_eq!(look(&program), Program::Gone);
    }

    #[test]
    fn a_change_that_did_not_reach_the_item_is_noticed() {
        let make = |disabled| {
            let mut source = source(
                Scope::UserAgent,
                "a.x",
                "/opt/acme/tool",
                signed("T1", "Acme"),
            );
            source.listed.disabled = disabled;
            things(&[source], &Apps::new())
        };
        let (on, off) = (make(false), make(true));
        let asked = &on[0].parts;
        assert_eq!(unchanged(Action::Disable, asked, &off), []);
        assert_eq!(unchanged(Action::Disable, asked, &on), asked[..]);
        assert_eq!(unchanged(Action::Enable, asked, &on), []);
        assert_eq!(unchanged(Action::Enable, asked, &off), asked[..]);
        assert_eq!(unchanged(Action::Disable, asked, &[]), asked[..]);
    }

    #[test]
    fn an_unsafe_label_is_mine_but_has_no_switch() {
        let odd = source(
            Scope::UserAgent,
            "com.acme.sync/x",
            "/opt/acme/sync",
            signed("T1", "Acme"),
        );
        let things = things(&[odd], &Apps::new());
        assert!(things[0].mine);
        assert_eq!(switch(&things[0].parts), None);
        assert!(pressed(&things[0].parts).is_none());
    }
}
