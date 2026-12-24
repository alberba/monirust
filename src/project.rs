//! Finds the Git repository a process works in, from its working folder.
//!
//! A linked worktree counts as its main repository and a submodule as a
//! repository of its own. Only small files are read; `git` is never run.
//!
//! Looking inside some folders makes macOS ask the user for access, so
//! [`Finder`] decides from its path whether it may touch the disk there
//! ([`is_private`], [`on_startup_disk`]), one step at a time, as any of them
//! can be a link. A folder it may not touch has no project.

use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::rc::Rc;

use objc2::rc::autoreleasepool;
use objc2_foundation::NSString;

use crate::sys;

/// Samples an answer is reused for (~1 min at the two-second interval), so
/// `git init` or a deleted repository shows up without a check per sample.
const REUSE_SAMPLES: u64 = 30;

/// A `.git` file holds one short line; anything longer is not one.
const MAX_GIT_FILE: u64 = 4096;

/// Samples a worktree's branch is reused for (~10 s at the two-second
/// interval).
const REUSE_BRANCH_SAMPLES: u64 = 5;

/// Longest branch name kept, in characters.
const MAX_BRANCH: usize = 64;

/// Folders of a home directory that macOS guards, or that hold data it
/// guards. `Library` includes iCloud Drive (`Mobile Documents`), other cloud
/// drives (`CloudStorage`) and the containers of other apps.
const PRIVATE_FOLDERS: [&str; 8] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
    ".Trash",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// Git's common directory, shared by all the worktrees of a repository:
    /// what tells two repositories apart.
    pub key: String,
    /// Folder of the main worktree.
    pub folder: String,
    pub name: String,
}

/// One of the folders a repository is checked out in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    folder: String,
    /// Where Git keeps its `HEAD`, as written in the `.git` file; `None` when
    /// that is unknown.
    git_dir: Option<String>,
}

impl Worktree {
    /// The name of its folder.
    pub fn folder_name(&self) -> &str {
        file_name(&self.folder)
    }

    #[cfg(test)]
    pub fn new(folder: &str, git_dir: Option<String>) -> Self {
        Worktree {
            folder: folder.to_owned(),
            git_dir,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Repository(Rc<Repository>, Rc<Worktree>),
    /// Not in a repository, or in a folder we do not look into.
    Nothing,
    /// The folder no longer exists.
    Gone,
}

/// Whether the disk can be read at `path` without macOS asking the user for
/// access and without waiting for another volume. Decided from the path alone.
pub fn can_look_at(path: &str) -> bool {
    let mounts = sys::mount_points();
    let home = sys::home_dir(sys::current_uid());
    let homes = home.map_or_else(Vec::new, |home| homes(&home, &mounts));
    allowed(path, &homes, &mounts)
}

/// Like [`can_look_at`] for reading what is at `path`, wherever its symbolic
/// links lead, those of its folders included.
pub fn can_read(path: &str) -> bool {
    let mounts = sys::mount_points();
    let home = sys::home_dir(sys::current_uid());
    let homes = home.map_or_else(Vec::new, |home| homes(&home, &mounts));
    leads_to_allowed(path, &homes, &mounts)
}

fn leads_to_allowed(path: &str, homes: &[String], mounts: &[String]) -> bool {
    // Some of what opens a path tidies its `..` as text first.
    allowed(path, homes, mounts)
        && without_links(path, homes, mounts).is_ok_and(|real| allowed(&real, homes, mounts))
}

/// Whether `path` leads only through places that may be looked at, taking none
/// of its folders for a link. Each step counts: `..` leaves a guarded folder
/// only after going into it.
fn allowed(path: &str, homes: &[String], mounts: &[String]) -> bool {
    let mut at = String::from("/");
    path.split('/').all(|name| {
        let known = !goes_up_in_data_volume(&at, name);
        at = resolve(&at, name);
        known && !is_private(&at, homes) && on_startup_disk(&at, mounts)
    })
}

/// Whether `name` goes up from a folder of the data volume. Some of them are
/// joined to the system volume, at any depth: from `Users` the kernel goes up to
/// `/`, and from `usr/local` to the system's `/usr`. What comes next is unknown.
fn goes_up_in_data_volume(folder: &str, name: &str) -> bool {
    name == ".." && below(folder, sys::DATA_VOLUME).is_some()
}

/// Finds repositories and remembers the answers by folder.
#[derive(Default)]
pub struct Finder {
    /// The user's home folder as the user record writes it and as the kernel
    /// reports it, when a symbolic link or another spelling makes them differ.
    homes: Vec<String>,
    mounts: Vec<String>,
    /// Sample in which `mounts` was read.
    mounts_read: u64,
    cache: HashMap<String, (u64, Found)>,
    /// What is checked out, by the folder of the worktree.
    branches: HashMap<String, (u64, Option<Checkout>)>,
}

/// What `HEAD` points to.
#[derive(Clone)]
struct Checkout {
    /// The branch or, if it is detached, the short commit.
    name: Rc<str>,
    detached: bool,
}

impl Finder {
    /// `home` is the folder in the user record.
    pub fn new(home: Option<String>) -> Self {
        let homes = home.map_or_else(Vec::new, |home| homes(&home, &sys::mount_points()));
        Finder {
            homes,
            ..Finder::default()
        }
    }

    /// The repository containing `folder`, an absolute path that the kernel
    /// reports or that someone wrote down. Either can go through symbolic
    /// links: the kernel goes on reporting a deleted folder by its old path,
    /// whatever is there now. They are followed only as far as we may look.
    /// `sample` counts from 1.
    pub fn find(&mut self, folder: &str, sample: u64) -> Found {
        if let Some((read, found)) = self.cache.get(folder)
            && sample.saturating_sub(*read) < REUSE_SAMPLES
        {
            return found.clone();
        }
        self.read_mounts(sample);
        let found = without_links(folder, &self.homes, &self.mounts)
            .map_or(Found::Nothing, |real| {
                find(&real, &self.homes, &self.mounts)
            });
        self.cache
            .insert(folder.to_owned(), (sample, found.clone()));
        found
    }

    /// What is checked out in `worktree`: its branch or, without one, the
    /// short commit. `None` when that cannot be read, or not without looking
    /// into a folder we must not touch.
    pub fn branch(&mut self, worktree: &Worktree, sample: u64) -> Option<Rc<str>> {
        self.checkout(worktree, sample)
            .map(|checkout| checkout.name)
    }

    /// The name of the branch in `worktree` or, when it has none or it cannot
    /// be read, that of its folder.
    pub fn branch_or_folder(&mut self, worktree: &Worktree, sample: u64) -> Rc<str> {
        self.checkout(worktree, sample)
            .filter(|checkout| !checkout.detached)
            .map_or_else(|| worktree.folder_name().into(), |checkout| checkout.name)
    }

    fn checkout(&mut self, worktree: &Worktree, sample: u64) -> Option<Checkout> {
        if let Some((read, branch)) = self.branches.get(&worktree.folder)
            && sample.saturating_sub(*read) < REUSE_BRANCH_SAMPLES
        {
            return branch.clone();
        }
        self.read_mounts(sample);
        let git_dir = worktree.git_dir.as_deref();
        let branch = git_dir
            .and_then(|git_dir| read_head(git_dir, &self.homes, &self.mounts))
            .and_then(|head| {
                Some(Checkout {
                    name: branch_name(&head)?.into(),
                    detached: !head.starts_with("ref: "),
                })
            });
        self.branches
            .insert(worktree.folder.clone(), (sample, branch.clone()));
        branch
    }

    fn read_mounts(&mut self, sample: u64) {
        if self.mounts_read != sample {
            self.mounts = sys::mount_points();
            self.mounts_read = sample;
        }
    }

    /// Drops the answers too old to be reused.
    pub fn forget_old(&mut self, sample: u64) {
        self.branches
            .retain(|_, (read, _)| sample.saturating_sub(*read) < REUSE_BRANCH_SAMPLES);
        self.cache
            .retain(|_, (read, _)| sample.saturating_sub(*read) < REUSE_SAMPLES);
    }
}

/// The spellings of the home folder `home`: as given and as the kernel reports
/// it.
fn homes(home: &str, mounts: &[String]) -> Vec<String> {
    let mut homes = vec![without_data_volume(home).to_owned()];
    // As far as it could be followed: this only names the folder.
    let real = without_links(home, &[], mounts).unwrap_or_else(|stopped| stopped);
    if real != homes[0] {
        homes.push(real);
    }
    homes
}

/// `path` with its symbolic links replaced, one folder at a time. It stops
/// before anything on another volume or in a private folder, so unlike
/// `fs::canonicalize` it never waits for a server or asks the user for access.
///
/// `Ok` has the very path that was walked, or the kernel's own name for what is
/// there: never one rewritten as text, which nobody would have looked at.
///
/// `Err` when it stopped, also where it cannot tell what comes next: a link
/// that cannot be read, more of them than the kernel follows, or `..` in the
/// data volume; and when what it reached has no name outside that volume. It
/// has the rest as written, with `..` removed as text, so it no longer shows
/// what the path goes through: it is never a path to open.
fn without_links(path: &str, homes: &[String], mounts: &[String]) -> Result<String, String> {
    if !path.starts_with('/') {
        return Err(path.to_owned());
    }
    let mut real = String::from("/");
    let mut rest = path.to_owned();
    // As many links as the kernel follows.
    let mut links = 0;
    loop {
        rest = rest.trim_start_matches('/').to_owned();
        let (name, after) = rest.split_once('/').unwrap_or((&rest, ""));
        if name.is_empty() {
            // A name can be written in more than one Unicode form. This also
            // gives the plain name of what the data volume shares with `/`.
            #[expect(clippy::disallowed_methods, reason = "every step of it was cleared")]
            let real = sys::path_on_disk(&real).unwrap_or(real);
            // The rest is missing or only there: without the prefix it would
            // be another path, which can go through links nobody looked at.
            if below(&real, sys::DATA_VOLUME).is_some() {
                return Err(without_data_volume(&real).to_owned());
            }
            return Ok(real);
        }
        let next = resolve(&real, name);
        let stopped = || Err(without_data_volume(&resolve(&next, after)).to_owned());
        if goes_up_in_data_volume(&real, name)
            || !on_startup_disk(&next, mounts)
            || is_private(&next, homes)
        {
            return stopped();
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "cleared just above, and the link not followed"
        )]
        match fs::read_link(&next) {
            Ok(_) if links == 32 => return stopped(),
            Ok(target) => {
                links += 1;
                let target = target.to_string_lossy();
                if target.starts_with('/') {
                    real = String::from("/");
                }
                rest = format!("{target}/{after}");
            }
            Err(error) => {
                // Not a link, or nothing there. After any other error it can
                // be a link that the kernel does follow.
                let code = error.raw_os_error();
                if !matches!(code, Some(libc::EINVAL | libc::ENOENT | libc::ENOTDIR)) {
                    return stopped();
                }
                real = next;
                rest = after.to_owned();
            }
        }
    }
}

/// The repository containing `folder`, a path from [`without_links`].
#[expect(
    clippy::disallowed_methods,
    reason = "`allowed` cleared it, and it has no links"
)]
fn find(folder: &str, homes: &[String], mounts: &[String]) -> Found {
    if contains_home(folder, homes) || !allowed(folder, homes, mounts) {
        return Found::Nothing;
    }
    if fs::symlink_metadata(folder).is_err_and(|error| error.kind() == ErrorKind::NotFound) {
        return Found::Gone;
    }
    let mut at = folder;
    // A repository at the home folder or above it, such as one for dotfiles,
    // would take in everything: the search stops below it.
    while !contains_home(at, homes) {
        if let Some((repository, git_dir)) = repository_at(at) {
            let worktree = Worktree {
                folder: at.to_owned(),
                git_dir,
            };
            return if contains_home(&repository.folder, homes) {
                Found::Nothing
            } else {
                Found::Repository(Rc::new(repository), Rc::new(worktree))
            };
        }
        at = parent(at);
    }
    Found::Nothing
}

/// The repository whose `.git` is directly in `folder`, and the folder with
/// its `HEAD` if that is known.
#[expect(
    clippy::disallowed_methods,
    reason = "in a folder that `find` cleared, and no link is followed"
)]
fn repository_at(folder: &str) -> Option<(Repository, Option<String>)> {
    let git = format!("{folder}/.git");
    let own = || Repository {
        key: git.clone(),
        folder: folder.to_owned(),
        name: file_name(folder).to_owned(),
    };
    let kind = fs::symlink_metadata(&git).ok()?.file_type();
    if kind.is_symlink() {
        // It could lead to a folder we must not touch.
        return Some((own(), None));
    }
    if kind.is_dir() {
        let empty = fs::symlink_metadata(format!("{git}/HEAD"))
            .is_err_and(|error| error.kind() == ErrorKind::NotFound);
        return (!empty).then(|| (own(), Some(git.clone())));
    }
    if !kind.is_file() {
        return None;
    }
    let mut text = Vec::new();
    let read = fs::File::open(&git).and_then(|file| file.take(MAX_GIT_FILE).read_to_end(&mut text));
    if read.is_err() {
        return Some((own(), None));
    }
    let text = String::from_utf8_lossy(&text);
    let target = text.strip_prefix("gitdir:")?.lines().next()?.trim();
    if target.is_empty() {
        return None;
    }
    let git_dir = resolve(folder, target);
    Some((from_git_dir(folder, &git_dir), Some(git_dir)))
}

/// The contents of `HEAD` in `git_dir`, unless its path leads, also through
/// symbolic links, to a private folder or another volume.
#[expect(
    clippy::disallowed_methods,
    reason = "`allowed` cleared it, and no link is followed"
)]
fn read_head(git_dir: &str, homes: &[String], mounts: &[String]) -> Option<String> {
    let git_dir = without_links(git_dir, homes, mounts).ok()?;
    let head = format!("{git_dir}/HEAD");
    if !allowed(&head, homes, mounts) {
        return None;
    }
    // Anyone can put anything there: a link would lead elsewhere, and a pipe
    // would wait for a writer.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(head)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = Vec::new();
    file.take(MAX_GIT_FILE).read_to_end(&mut text).ok()?;
    String::from_utf8(text).ok()
}

/// The name to show for the text of a `HEAD` file: the branch or, if it is
/// detached, the short commit. Only what could be one: not longer than a row
/// can show and nothing that would change how the text around it looks.
fn branch_name(head: &str) -> Option<String> {
    let head = head.trim_end_matches(['\n', '\r']);
    let Some(name) = head.strip_prefix("ref: refs/heads/") else {
        let commit = matches!(head.len(), 40 | 64) && head.bytes().all(|b| b.is_ascii_hexdigit());
        return commit.then(|| head[..7].to_owned());
    };
    // `.invalid` stands for a branch kept in another format.
    let plain = !name.is_empty() && !name.starts_with('.') && !name.contains(is_unseen);
    plain.then(|| {
        if name.chars().count() <= MAX_BRANCH {
            return name.to_owned();
        }
        let start: String = name.chars().take(MAX_BRANCH - 1).collect();
        format!("{start}…")
    })
}

/// Whether `c` is a space, a control character or an invisible one, as those
/// that change the direction of the text. The last ones count as letters,
/// marks or symbols but are drawn blank or not at all.
pub(crate) fn is_unseen(c: char) -> bool {
    c.is_control()
        || c.is_whitespace()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}'
            | '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{ffa0}')
}

/// The repository of a `.git` file in `folder` that points to `git_dir`.
/// Decided from the path alone: it may be somewhere we must not touch.
fn from_git_dir(folder: &str, git_dir: &str) -> Repository {
    let git_dir = without_data_volume(git_dir);
    let Some(common) = main_git_dir(git_dir) else {
        // A submodule, or a repository that keeps its data elsewhere.
        return Repository {
            key: git_dir.to_owned(),
            folder: folder.to_owned(),
            name: file_name(folder).to_owned(),
        };
    };
    let folder = if let Some((above, module)) = common.split_once("/.git/modules/") {
        // Git keeps a submodule's data under the path it has in the project.
        format!("{above}/{module}")
    } else if matches!(file_name(common), ".git" | ".bare") {
        // `.bare` is the usual name for a bare repository kept beside its
        // worktrees. Any other name is the repository's own.
        parent(common).to_owned()
    } else {
        common.to_owned()
    };
    let name = file_name(&folder);
    Repository {
        key: common.to_owned(),
        name: name.strip_suffix(".git").unwrap_or(name).to_owned(),
        folder,
    }
}

/// For the data of a linked worktree, `<main>/worktrees/<name>`, the main
/// repository's.
fn main_git_dir(git_dir: &str) -> Option<&str> {
    let worktrees = parent(git_dir);
    let main = parent(worktrees);
    // A submodule inside a folder called `worktrees` looks the same.
    (file_name(worktrees) == "worktrees" && main != "/" && !main.ends_with("/.git/modules"))
        .then_some(main)
}

/// Whether macOS may guard `path`, by its name alone: a private folder of
/// any user's home, however the disk lets it be written, or a path that does
/// not say where it leads.
fn is_private(path: &str, homes: &[String]) -> bool {
    let path = without_data_volume(path);
    // `/.vol/<device>/<inode>`, `/.nofollow/…` and `/.resolve/…` reach any
    // folder. A later macOS can add others, and no work is kept there.
    if path.starts_with("/.") {
        return true;
    }
    let in_any_home =
        below(path, "/Users").and_then(|user| user.split_once('/').map(|(_, rest)| rest));
    let mut in_homes = homes
        .iter()
        .filter_map(|home| below(path, home))
        .chain(in_any_home);
    in_homes.any(|rest| {
        let first = rest.split('/').next().unwrap_or(rest);
        PRIVATE_FOLDERS
            .iter()
            .any(|folder| same_name(folder, first))
    })
}

/// Whether the disk may take one name for the other. In doubt they are the
/// same: a dotless `ı` counts as an `i`.
fn same_name(one: &str, other: &str) -> bool {
    if one.is_ascii() && other.is_ascii() {
        return one.eq_ignore_ascii_case(other);
    }
    // Most names differ here already. What follows an ASCII letter can put an
    // accent on it, but never turns it into another letter.
    let differ = match (one.as_bytes().first(), other.as_bytes().first()) {
        (Some(a), Some(b)) => a.is_ascii() && b.is_ascii() && !a.eq_ignore_ascii_case(b),
        _ => true,
    };
    !differ && (one == other || folded(one) == folded(other))
}

/// `name` without what the disk ignores: case, in every script and with
/// letters such as `ſ` and `ﬁ`, and whether accents are composed.
fn folded(name: &str) -> String {
    let apart = autoreleasepool(|_| {
        NSString::from_str(name)
            .decomposedStringWithCanonicalMapping()
            .to_string()
    });
    // The upper case brings together `ſ` and `s`, or `ß` and `ss`; the lower
    // case before it, `ẞ` and `ß`.
    apart
        .chars()
        .flat_map(char::to_lowercase)
        .flat_map(char::to_uppercase)
        .collect()
}

/// Whether `path` is on the startup disk, given every mount point: other
/// volumes can be removable or on the network, wherever they are mounted.
fn on_startup_disk(path: &str, mounts: &[String]) -> bool {
    let path = without_data_volume(path);
    if same_path(path, "/Volumes") || below(path, "/Volumes").is_some() {
        return false;
    }
    !mounts.iter().any(|mount| {
        if matches!(mount.as_str(), "/" | sys::DATA_VOLUME) {
            return false;
        }
        // The kernel names some mounts through the data volume, such as
        // `/System/Volumes/Data/home`.
        let mount = without_data_volume(mount);
        same_path(path, mount) || below(path, mount).is_some()
    })
}

/// What follows `folder` in `path`, if `path` is inside it.
fn below<'p>(path: &'p str, folder: &str) -> Option<&'p str> {
    let mut rest = path.strip_prefix('/')?;
    for name in folder.strip_prefix('/')?.split('/') {
        let (first, after) = rest.split_once('/')?;
        if !same_name(first, name) {
            return None;
        }
        rest = after;
    }
    Some(rest)
}

fn same_path(one: &str, other: &str) -> bool {
    let (mut one, mut other) = (one.split('/'), other.split('/'));
    loop {
        match (one.next(), other.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if same_name(a, b) => {}
            _ => return false,
        }
    }
}

/// Whether `folder` is the home folder, one that contains it, or the root.
fn contains_home(folder: &str, homes: &[String]) -> bool {
    folder == "/"
        || homes
            .iter()
            .any(|home| same_path(home, folder) || below(home, folder).is_some())
}

/// `/System/Volumes/Data/Users/…` is another name for `/Users/…`.
fn without_data_volume(path: &str) -> &str {
    match below(path, sys::DATA_VOLUME) {
        // From the slash before it.
        Some(rest) => &path[path.len() - rest.len() - 1..],
        None => path,
    }
}

fn parent(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(index) => &path[..index],
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `target` seen from `folder`, without `.` and `..`, never touching the disk.
fn resolve(folder: &str, target: &str) -> String {
    let start = if target.starts_with('/') { "" } else { folder };
    let mut parts: Vec<&str> = Vec::new();
    for part in start.split('/').chain(target.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// The names to show for repositories listed together: the plain name, plus
/// as much of the folder above as it takes to tell equal names apart.
pub fn labels(repositories: &[&Repository]) -> Vec<String> {
    let above = |repository: &Repository, depth: usize| {
        let mut path = parent(&repository.folder);
        let whole = path;
        for _ in 0..depth {
            path = parent(path);
        }
        whole[path.len()..].trim_matches('/').to_owned()
    };
    repositories
        .iter()
        .map(|repository| {
            let twins: Vec<_> = repositories
                .iter()
                .filter(|other| other.name == repository.name && other.key != repository.key)
                .collect();
            if twins.is_empty() {
                return repository.name.clone();
            }
            // Side by side, as `shop` and a bare `shop.git`, only the whole
            // name of the folder differs.
            let (beside, twins): (Vec<&&Repository>, Vec<_>) = twins
                .into_iter()
                .partition(|twin| parent(&twin.folder) == parent(&repository.folder));
            let name = if beside.is_empty() {
                &repository.name
            } else {
                file_name(&repository.folder)
            };
            let deepest = repository.folder.matches('/').count();
            let depth = (1..deepest)
                .find(|&depth| {
                    let own = above(repository, depth);
                    twins.iter().all(|twin| above(twin, depth) != own)
                })
                .unwrap_or(deepest);
            let above = above(repository, depth);
            let above = if above.is_empty() { "/" } else { &above };
            format!("{name} ({above})")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    use crate::test_folder::TestFolder;

    fn alice() -> Vec<String> {
        vec!["/Users/alice".to_owned()]
    }

    /// A folder of the test's own, by its real path.
    struct Folder(
        PathBuf,
        #[expect(dead_code, reason = "removed with it")] TestFolder,
    );

    impl Folder {
        fn new() -> Self {
            let folder = TestFolder::new();
            Folder(folder.canonicalize().unwrap(), folder)
        }

        fn path(&self, inside: &str) -> String {
            self.0.join(inside).to_str().unwrap().to_owned()
        }

        fn folder(&self, inside: &str) -> String {
            fs::create_dir_all(self.0.join(inside)).unwrap();
            self.path(inside)
        }

        fn file(&self, inside: &str, text: &str) {
            let path = self.0.join(inside);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn repository(&self, inside: &str) {
            self.file(&format!("{inside}/.git/HEAD"), "ref: refs/heads/main\n");
        }
    }

    fn look(folder: &str) -> Found {
        find(folder, &alice(), &[])
    }

    #[track_caller]
    fn repository(folder: &str) -> Rc<Repository> {
        match look(folder) {
            Found::Repository(repository, _) => repository,
            other => panic!("{folder}: {other:?}"),
        }
    }

    #[test]
    fn an_app_is_looked_at_only_where_nothing_asks_or_waits() {
        let mounts = ["/", "/Volumes/Backup", "/System/Volumes/Preboot"].map(str::to_owned);
        let look = |path: &str| allowed(path, &alice(), &mounts);
        assert!(look("/Applications/Acme.app"));
        assert!(look("/Users/alice/Applications/Acme.app"));
        for path in [
            "/Users/alice/Desktop/Acme.app",
            "/Users/alice/Documents/Acme.app",
            "/Users/alice/Downloads/Acme.app",
            "/Users/alice/Library/Mobile Documents/Acme.app",
            "/Volumes/Backup/Acme.app",
            "/System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app",
        ] {
            assert!(!look(path), "{path}");
        }
    }

    #[test]
    fn a_folder_belongs_to_the_nearest_repository_above() {
        let root = Folder::new();
        root.repository("shop");
        root.repository("shop/vendor/lib");
        let shop = repository(&root.folder("shop/src/deep"));
        assert_eq!(shop.name, "shop");
        assert_eq!(shop.folder, root.path("shop"));
        assert_eq!(repository(&root.path("shop")), shop);
        assert_eq!(repository(&root.path("shop/vendor/lib")).name, "lib");
        assert_eq!(look(&root.folder("elsewhere")), Found::Nothing);
    }

    #[test]
    fn a_linked_worktree_is_its_main_repository() {
        let root = Folder::new();
        root.repository("shop");
        let main = repository(&root.path("shop"));
        root.file(
            "trees/fix/.git",
            &format!("gitdir: {}\n", root.path("shop/.git/worktrees/fix")),
        );
        root.file("shop/.trees/b/.git", "gitdir: ../../.git/worktrees/b\n");
        assert_eq!(repository(&root.folder("trees/fix/src")), main);
        assert_eq!(repository(&root.path("shop/.trees/b")), main);
    }

    #[test]
    fn a_written_folder_is_followed_only_where_we_may_look() {
        let root = Folder::new();
        root.repository("shop");
        root.repository("home/Documents/secret");
        root.folder("shop/deploy");
        let link = |to: &str, from: &str| {
            std::os::unix::fs::symlink(root.path(to), root.path(from)).unwrap();
        };
        link("shop", "link");
        link("home/Documents/secret", "home/way-in");
        let mut finder = Finder {
            homes: vec![root.path("home")],
            ..Finder::default()
        };
        let mut name = |folder: &str| match finder.find(&root.path(folder), 1) {
            Found::Repository(repository, _) => Some(repository.name.clone()),
            _ => None,
        };
        assert_eq!(name("link/deploy").as_deref(), Some("shop"));
        assert_eq!(name("home/../shop/deploy").as_deref(), Some("shop"));
        // The kernel's own reading of the link would lead there.
        assert_eq!(name("home/way-in"), None);
        assert_eq!(name("home/Documents/secret"), None);
        assert_eq!(name("gone"), None);
    }

    #[test]
    fn a_link_in_place_of_a_working_folder_is_not_trusted() {
        struct Sleep(std::process::Child);
        impl Drop for Sleep {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let root = Folder::new();
        root.repository("home/Documents/code/api");
        root.repository("home/code/api");
        root.repository("work/api");
        let folder = root.path("work/api");
        let mut sleep = std::process::Command::new("/bin/sleep");
        let process = Sleep(crate::test_support::spawn(
            sleep.arg("60").current_dir(&folder),
        ));
        let pid = libc::pid_t::try_from(process.0.id()).unwrap();
        let look = || {
            // What the kernel says does not change with what is there.
            assert_eq!(sys::working_folder(pid).as_deref(), Some(&*folder));
            let mut finder = Finder {
                homes: vec![root.path("home")],
                ..Finder::default()
            };
            finder.find(&folder, 1)
        };
        assert!(matches!(look(), Found::Repository(..)));
        fs::remove_dir_all(root.path("work")).unwrap();
        assert_eq!(look(), Found::Gone);
        for (inside, cleared) in [("Documents/code", false), ("code", true)] {
            let target = root.path(&format!("home/{inside}"));
            std::os::unix::fs::symlink(target, root.path("work")).unwrap();
            let found = look();
            assert_eq!(matches!(found, Found::Repository(..)), cleared, "{inside}");
            if !cleared {
                assert_eq!(found, Found::Nothing);
            }
            fs::remove_file(root.path("work")).unwrap();
        }
    }

    #[test]
    fn a_worktree_without_a_branch_goes_by_its_folder() {
        let root = Folder::new();
        root.repository("shop");
        root.file("old/.git/HEAD", &format!("{}\n", "a".repeat(40)));
        root.file("odd/.git/HEAD", "what\n");
        let name = |inside: &str| {
            let Found::Repository(_, worktree) = look(&root.path(inside)) else {
                panic!("{inside} has no repository");
            };
            Finder::new(None).branch_or_folder(&worktree, 1)
        };
        assert_eq!(&*name("shop"), "main");
        assert_eq!(&*name("old"), "old");
        assert_eq!(&*name("odd"), "odd");
    }

    #[test]
    fn a_worktree_of_a_guarded_repository_is_settled_by_its_path() {
        let root = Folder::new();
        root.file(
            "fix/.git",
            "gitdir: /Users/alice/Documents/shop/.git/worktrees/fix\n",
        );
        let shop = repository(&root.path("fix"));
        assert_eq!(shop.folder, "/Users/alice/Documents/shop");
        assert_eq!(shop.name, "shop");
    }

    #[test]
    fn worktrees_of_a_bare_repository_share_it() {
        for (git_dir, folder, name) in [
            ("/work/shop.git/worktrees/a", "/work/shop.git", "shop"),
            ("/work/shop/.bare/worktrees/a", "/work/shop", "shop"),
            ("/work/.a.git/worktrees/a", "/work/.a.git", ".a"),
            ("/work/.b.git/worktrees/a", "/work/.b.git", ".b"),
        ] {
            let found = from_git_dir("/trees/a", git_dir);
            assert_eq!((&*found.folder, &*found.name), (folder, name));
        }
        // A bare repository for dotfiles is not the home folder.
        let root = Folder::new();
        root.file(
            "tree/.git",
            "gitdir: /Users/alice/.dotfiles/worktrees/tree\n",
        );
        let dotfiles = repository(&root.path("tree"));
        assert_eq!(dotfiles.name, ".dotfiles");
        assert_eq!(dotfiles.folder, "/Users/alice/.dotfiles");
    }

    #[test]
    fn a_submodule_is_a_repository_of_its_own() {
        let root = Folder::new();
        root.repository("shop");
        root.file("shop/libs/ui/.git", "gitdir: ../../.git/modules/libs/ui\n");
        let ui = repository(&root.path("shop/libs/ui"));
        assert_eq!(
            (&*ui.name, &*ui.folder),
            ("ui", &*root.path("shop/libs/ui"))
        );
        // Its worktrees share its row, not the project's.
        root.file(
            "ui-fix/.git",
            &format!(
                "gitdir: {}\n",
                root.path("shop/.git/modules/libs/ui/worktrees/fix")
            ),
        );
        assert_eq!(repository(&root.path("ui-fix")), ui);
        let odd = from_git_dir("/w/worktrees/x", "/w/.git/modules/worktrees/x");
        assert_eq!(odd.key, "/w/.git/modules/worktrees/x");
    }

    #[test]
    fn a_missing_or_broken_git_entry_is_no_repository() {
        let root = Folder::new();
        root.repository("shop");
        root.folder("shop/empty/.git");
        root.file("shop/text/.git", "not a repository\n");
        root.file("shop/blank/.git", "gitdir:\n");
        for inside in ["empty", "text", "blank"] {
            let found = repository(&root.path(&format!("shop/{inside}")));
            assert_eq!(found.name, "shop", "{inside}");
        }
    }

    #[test]
    fn an_unreadable_git_file_still_marks_its_folder() {
        use std::os::unix::fs::PermissionsExt;
        let root = Folder::new();
        root.file("shop/.git", "gitdir: /work/other/.git/worktrees/a\n");
        let git = Path::new(&root.path("shop/.git")).to_owned();
        fs::set_permissions(&git, fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(repository(&root.path("shop")).name, "shop");
    }

    #[test]
    fn a_git_link_is_not_followed() {
        let root = Folder::new();
        root.repository("real");
        root.folder("shop");
        std::os::unix::fs::symlink(root.path("real/.git"), root.path("shop/.git")).unwrap();
        assert_eq!(repository(&root.path("shop")).folder, root.path("shop"));
    }

    #[test]
    fn a_repository_at_home_does_not_take_everything() {
        let root = Folder::new();
        root.repository(".");
        root.repository("code/shop");
        let home = root.0.to_str().unwrap();
        let homes = [home.to_owned()];
        let look = |inside: &str| find(&root.folder(inside), &homes, &[]);
        assert_eq!(look("code"), Found::Nothing);
        assert_eq!(find(home, &homes, &[]), Found::Nothing);
        assert!(matches!(look("code/shop/src"), Found::Repository(..)));
        // Nor does a worktree of it.
        root.file(
            "tree/.git",
            &format!("gitdir: {home}/.git/worktrees/tree\n"),
        );
        assert_eq!(look("tree"), Found::Nothing);
        // One above the home folder is as broad.
        let inner = root.folder("users/alice");
        assert_eq!(find(&root.path("users"), &[inner], &[]), Found::Nothing);
    }

    #[test]
    fn a_deleted_folder_is_gone() {
        let root = Folder::new();
        root.repository("shop");
        assert_eq!(look(&root.path("shop/removed")), Found::Gone);
    }

    #[test]
    fn guarded_folders_are_known_by_their_path() {
        for path in [
            "/Users/alice/Desktop",
            "/Users/alice/Documents/shop",
            "/Users/alice/documents/shop",
            "/Users/alice/Downloads/shop/src",
            "/Users/alice/Library/Mobile Documents/com~apple~CloudDocs/shop",
            "/Users/alice/Library/CloudStorage/Drive/shop",
            "/Users/alice/Library/Containers/com.example.app/Data",
            "/Users/alice/Pictures/shop",
            "/Users/bob/Documents/shop",
            "/System/Volumes/Data/Users/alice/Documents/shop",
        ] {
            assert!(is_private(path, &alice()), "{path}");
        }
        for path in [
            "/Users/alice",
            "/Users/alice/code/shop",
            "/Users/alice/code/Documents/shop",
            "/Users/alice/Documents2/shop",
            "/Users/alice/.worktrees/shop",
            "/private/tmp/Documents",
            "/opt/shop",
        ] {
            assert!(!is_private(path, &alice()), "{path}");
        }
        // A home folder outside /Users.
        assert!(is_private("/home/eve/Desktop/x", &["/home/eve".to_owned()]));
    }

    #[test]
    fn a_path_that_hides_where_it_leads_is_refused() {
        use std::os::unix::fs::{MetadataExt, symlink};
        let root = Folder::new();
        root.repository("shop");
        let shop = root.path("shop");
        let folder = fs::metadata(&shop).unwrap();
        let by_number = format!("/.vol/{}/{}", folder.dev(), folder.ino());
        let mut finder = Finder::new(None);
        assert!(matches!(finder.find(&shop, 1), Found::Repository(..)));
        for path in [
            by_number,
            format!("/.nofollow{shop}"),
            format!("/.resolve/1{shop}"),
        ] {
            // The place is invented, so the kernel can be asked.
            assert!(fs::metadata(&path).is_ok(), "{path} leads somewhere");
            assert_eq!(look(&path), Found::Nothing, "{path}");
            assert_eq!(finder.find(&path, 1), Found::Nothing, "{path}");
            assert_eq!(read_head(&format!("{path}/.git"), &[], &[]), None, "{path}");
            let link = root.path("link");
            symlink(&path, &link).unwrap();
            for path in [
                path.clone(),
                format!("{}{path}", sys::DATA_VOLUME),
                format!("/opt/..{path}"),
                format!("{path}/../../../../../opt/tool"),
                link.clone(),
            ] {
                assert!(!leads_to_allowed(&path, &[], &[]), "{path}");
            }
            fs::remove_file(&link).unwrap();
        }
        assert!(allowed("/opt/.vol/1/2", &[], &[]), "only at the root");
    }

    #[test]
    fn names_are_compared_as_the_disk_does() {
        // Only the last pair differs for the disk, and is refused in doubt.
        for (one, other, same_on_disk) in [
            ("Downloads", "download\u{17f}", true),
            ("Desktop", "Des\u{212a}top", true),
            ("System", "Sy\u{fb06}em", true),
            ("jos\u{e9}", "JOSE\u{301}", true),
            ("\u{1ec7}", "e\u{302}\u{323}", true),
            ("stra\u{df}e", "STRASSE", true),
            ("stra\u{df}e", "STRA\u{1e9e}E", true),
            ("\u{3c3}\u{3c2}", "\u{3a3}\u{3a3}", true),
            ("\u{434}\u{43e}\u{43c}", "\u{414}\u{41e}\u{41c}", true),
            ("\u{d55c}", "\u{1112}\u{1161}\u{11ab}", true),
            ("Pictures", "P\u{131}ctures", false),
        ] {
            let root = Folder::new();
            root.folder(one);
            let found = fs::metadata(root.path(other)).is_ok();
            assert_eq!(found, same_on_disk, "{one} {other}, the disk");
            assert!(same_name(one, other), "{one} {other}");
            assert!(same_name(other, one), "{other} {one}");
        }
        let root = Folder::new();
        for (one, other) in [
            ("jose", "jos\u{e9}"),
            ("Documents", "Documents\u{301}"),
            ("Documents", "Docu\u{200b}ments"),
            ("Documents", "\u{ff24}ocuments"),
            ("dise\u{f1}o", "disen\u{303}ador"),
            ("\u{65e5}\u{672c}", "\u{65e5}\u{8a18}"),
        ] {
            root.folder(one);
            assert!(fs::metadata(root.path(other)).is_err(), "{one} {other}");
            assert!(!same_name(one, other), "{one} {other}");
        }
    }

    #[test]
    fn a_guarded_folder_is_known_in_any_spelling() {
        let homes = [alice(), vec!["/home/jos\u{e9}".to_owned()]].concat();
        let mounts = ["/".to_owned(), "/Users/alice/a\u{f1}o".to_owned()];
        let look = |path: &str| allowed(path, &homes, &mounts);
        for path in [
            "/Users/alice/Download\u{17f}/x",
            "/Users/alice/Des\u{212a}top",
            "/U\u{17f}ers/bob/Documents/x",
            "/home/jose\u{301}/Documents/x",
            "/home/JOS\u{c9}/Mu\u{17f}ic/../code",
            "/Sy\u{fb06}em/Volumes/Data/Users/bob/Documents/x",
            "/Volume\u{17f}/Backup/x",
            "/Users/alice/an\u{303}o/x",
            "/Users/alice/A\u{d1}O",
        ] {
            assert!(!look(path), "{path}");
        }
        for path in [
            "/Users/alice/a\u{f1}os/x",
            "/Users/alice/dise\u{f1}o/Documents",
            "/Users/alice/M\u{fa}sica/x",
            "/home/jose\u{301}/c\u{f3}digo",
            "/Users/jos\u{e9}/\u{65e5}\u{672c}/\u{434}\u{43e}\u{43c}",
        ] {
            assert!(look(path), "{path}");
        }
        assert!(contains_home("/home/jose\u{301}", &homes));
        assert!(contains_home("/HOME", &homes));
        assert_eq!(
            without_data_volume("/Sy\u{fb06}em/Volumes/Data/opt/x"),
            "/opt/x"
        );
        // Folders with accents or in other scripts are still read.
        let root = Folder::new();
        for name in ["dise\u{f1}o", "disen\u{303}ador", "\u{65e5}\u{672c}"] {
            root.repository(name);
            assert_eq!(repository(&root.path(name)).name, name);
        }
    }

    #[test]
    fn other_volumes_are_left_alone() {
        let mounts: Vec<String> = ["/", sys::DATA_VOLUME, "/Users/alice/mnt", "/nas"]
            .map(str::to_owned)
            .to_vec();
        for path in [
            "/Volumes",
            "/Volumes/Backup/shop",
            "/volumes/Backup/shop",
            "/Users/alice/mnt",
            "/Users/alice/mnt/shop",
            "/nas/shop",
        ] {
            assert!(!on_startup_disk(path, &mounts), "{path}");
        }
        for path in ["/Users/alice/code", "/Users/alice/mnt2", "/nasa/shop"] {
            assert!(on_startup_disk(path, &mounts), "{path}");
        }
    }

    #[test]
    fn a_guarded_folder_is_not_looked_into() {
        // The repositories are real, so touching the disk would find them.
        let root = Folder::new();
        root.repository("Documents/shop");
        root.repository("mnt/shop");
        let home = root.0.to_str().unwrap().to_owned();
        let through_data = |path: &str| format!("{}{path}", sys::DATA_VOLUME);
        let mount = root.path("mnt");
        // The kernel can name both the mount and the folder either way.
        for mounts in [[mount.clone()], [through_data(&mount)]] {
            for inside in ["Documents/shop", "mnt/shop", "Documents/removed"] {
                let folder = root.path(inside);
                for folder in [through_data(&folder), folder] {
                    assert_eq!(
                        find(&folder, std::slice::from_ref(&home), &mounts),
                        Found::Nothing,
                        "{folder} {mounts:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_home_behind_a_link_is_still_home() {
        use std::os::unix::fs::symlink;
        let root = Folder::new();
        for repository in [".", "Documents/shop", "code/shop"] {
            root.repository(&format!("disk/eve/{repository}"));
        }
        symlink("disk", root.path("people")).unwrap();
        symlink(root.path("people/eve"), root.path("eve")).unwrap();
        let recorded = root.path("eve");
        let real = root.path("disk/eve");
        let homes = homes(&recorded, &[]);
        assert_eq!(homes, [recorded.clone(), real.clone()]);
        for home in [&recorded, &real] {
            let look = |inside: &str| find(&format!("{home}{inside}"), &homes, &[]);
            assert_eq!(look("/Documents/shop"), Found::Nothing, "{home}");
            assert_eq!(look("/documents"), Found::Nothing, "{home}");
            assert_eq!(look("/code"), Found::Nothing, "{home}");
            assert_eq!(look(""), Found::Nothing, "{home}");
            assert!(
                matches!(look("/code/shop"), Found::Repository(..)),
                "{home}"
            );
        }
    }

    #[test]
    fn a_home_in_another_unicode_form_is_still_home() {
        let root = Folder::new();
        root.repository("jose\u{301}");
        root.repository("jose\u{301}/Documents/shop");
        let homes = homes(&root.path("jos\u{e9}"), &[]);
        for inside in ["Documents/shop", "code"] {
            let folder = root.folder(&format!("jose\u{301}/{inside}"));
            assert_eq!(find(&folder, &homes, &[]), Found::Nothing, "{inside}");
        }
    }

    #[test]
    fn links_are_not_read_on_other_volumes_or_in_private_folders() {
        use std::os::unix::fs::symlink;
        let root = Folder::new();
        root.folder("nas");
        root.folder("real");
        // Following this one would show that the volume was read.
        symlink(root.path("real"), root.path("nas/eve")).unwrap();
        symlink("nas/eve", root.path("home")).unwrap();
        let home = root.path("home");
        assert_eq!(without_links(&home, &[], &[]), Ok(root.path("real")));
        let mount = root.path("nas");
        for mount in [format!("{}{mount}", sys::DATA_VOLUME), mount] {
            assert_eq!(
                without_links(&home, &[], &[mount]),
                Err(root.path("nas/eve"))
            );
        }
        symlink("/Users/bob/Documents/eve", root.path("private")).unwrap();
        assert_eq!(
            without_links(&root.path("private/x"), &[], &[]),
            Err("/Users/bob/Documents/eve/x".to_owned())
        );
        // The same from the outside, for a file in a folder that is a link.
        let mounts = [root.path("nas")];
        let leads = |path: &str| leads_to_allowed(&root.path(path), &[], &mounts);
        fs::create_dir_all(root.path("real/bin")).unwrap();
        symlink(root.path("real"), root.path("near")).unwrap();
        assert!(leads("real/bin/tool"));
        assert!(leads("near/bin/tool"));
        assert!(!leads("private/tool"), "a guarded folder");
        assert!(!leads("nas/tool"), "another volume");
        symlink(root.path("nas/bin"), root.path("far")).unwrap();
        assert!(!leads("far/tool"), "a link to another volume");
        assert!(!leads_to_allowed("bin/tool", &[], &mounts), "not a path");

        // A loop leads nowhere, and a missing folder does not matter.
        symlink("loop", root.path("loop")).unwrap();
        assert_eq!(
            without_links(&root.path("loop"), &[], &[]),
            Err(root.path("loop"))
        );
        assert_eq!(
            without_links(&root.path("no/one"), &[], &[]),
            Ok(root.path("no/one"))
        );
    }

    #[test]
    fn no_step_of_a_path_can_be_a_guarded_place() {
        let mounts = ["/", sys::DATA_VOLUME, "/nas"].map(str::to_owned);
        let homes = [alice(), vec!["/home/eve".to_owned()]].concat();
        let look = |path: &str| allowed(path, &homes, &mounts);
        for folder in PRIVATE_FOLDERS {
            for home in ["/Users/alice", "/Users/bob", "/home/eve"] {
                for path in [
                    format!("{home}/{folder}/../x"),
                    format!("{home}/code/../{folder}/../x"),
                    format!("{home}//{folder}/./x"),
                    format!("{}{home}/{folder}/../x", sys::DATA_VOLUME),
                    format!("/system/volumes/data{home}/{folder}/x"),
                ] {
                    assert!(!look(&path), "{path}");
                }
            }
        }
        for path in ["/Volumes/../x", "/x/../Volumes/Backup/../../y", "/nas/../x"] {
            assert!(!look(path), "{path}");
        }
        // In the data volume, `..` can lead to the system volume.
        let up = format!("{}/Users/..", sys::DATA_VOLUME);
        for path in [
            format!("{up}{up}{up}/bob/Documents/x"),
            format!("{up}{}/Users/bob/Documents/x", sys::DATA_VOLUME),
            "/System/Volumes/Data/usr/../../Data/Users/bob/Documents/x".to_owned(),
            "/System/Volumes/Data/usr/local/../x".to_owned(),
            "/System/Volumes/Data/usr/libexec/cups/../../x".to_owned(),
            "/System/Volumes/Data/Users/alice/../alice/code".to_owned(),
        ] {
            assert!(!look(&path), "{path}");
            // No link of these is read: the walk stops at the first `..`.
            assert!(without_links(&path, &homes, &mounts).is_err(), "{path}");
        }
        for path in [
            "/System/Volumes/Data/Users/alice/code",
            "/usr/local/../bin/tool",
            "/System/Volumes/Data/opt/tool",
            "/opt/bin/../Cellar/tool/bin/tool",
            "/Users/alice/code/../bin/./tool",
            "/Users/alice/../../opt//tool",
            "/",
        ] {
            assert!(look(path), "{path}");
        }
    }

    #[test]
    fn a_link_through_a_guarded_place_is_not_followed() {
        use std::os::unix::fs::symlink;
        // The home and the volume are invented; what is guarded there is real,
        // and leads back out, so following any of it would clear the path.
        let root = Folder::new();
        root.repository("home/x");
        root.folder("home/code/deep");
        root.folder("nas/in");
        for folder in PRIVATE_FOLDERS {
            root.folder(&format!("home/{folder}/in"));
        }
        let homes = [root.path("home")];
        let mounts = [root.path("nas")];
        let leads = |path: &str| leads_to_allowed(path, &homes, &mounts);
        let mut finder = Finder {
            homes: homes.to_vec(),
            // Those of sample 1, so that they are not read.
            mounts: mounts.to_vec(),
            mounts_read: 1,
            ..Finder::default()
        };
        let mut count = 0;
        let mut link = |target: &str| {
            count += 1;
            let link = root.path(&format!("link{count}"));
            symlink(target, &link).unwrap();
            link
        };
        // Links lead out of here as they do with the folders written plainly.
        for plain in ["home/x", "home/code/../x", "home/code/deep/../../x"] {
            for target in [root.path(plain), plain.to_owned()] {
                let first = link(&target);
                let chain = link(&first);
                for path in [&first, &chain] {
                    assert!(leads(path), "{target}");
                    assert!(leads(&format!("{path}/.git/HEAD")), "{target}");
                    let found = finder.find(path, 1);
                    assert!(matches!(found, Found::Repository(..)), "{target}");
                    let git_dir = format!("{path}/.git");
                    assert!(read_head(&git_dir, &homes, &mounts).is_some(), "{target}");
                }
            }
        }
        let guarded = PRIVATE_FOLDERS.map(|folder| format!("home/{folder}"));
        for place in guarded.iter().map(String::as_str).chain(["nas"]) {
            for target in [
                format!("{place}/../home/x"),
                format!("{place}/../x"),
                format!("{place}/in/../../x"),
                format!("home/code/../../{place}/../home/x"),
                format!("missing/../{place}/../home/x"),
            ] {
                for target in [root.path(&target), target.clone()] {
                    let first = link(&target);
                    // A chain, `..` after a link, and a link to a folder of it.
                    let chain = link(&first);
                    let after = link(&format!("{chain}/../x"));
                    for path in [&first, &chain, &after] {
                        assert!(!leads(path), "{target}");
                        assert!(!leads(&format!("{path}/.git/HEAD")), "{target}");
                        assert_eq!(finder.find(path, 1), Found::Nothing, "{target}");
                        let git_dir = format!("{path}/.git");
                        assert_eq!(read_head(&git_dir, &homes, &mounts), None, "{target}");
                    }
                }
            }
        }
    }

    #[test]
    fn what_follows_a_link_starts_where_it_leads() {
        use std::os::unix::fs::symlink;
        let root = Folder::new();
        for inside in ["home/code", "home/x", "home/Music", "far/x", "far/deep"] {
            root.folder(inside);
        }
        symlink("home/code", root.path("near")).unwrap();
        symlink(root.path("far/deep"), root.path("home/out")).unwrap();
        let homes = [root.path("home")];
        let leads = |path: &str| leads_to_allowed(&root.path(path), &homes, &[]);
        // As text these are `x` and `Music`, outside the home folder.
        assert!(leads("near/../x"));
        assert!(!leads("near/../Music"));
        assert!(!leads("near/../Music/../x"));
        assert_eq!(
            without_links(&root.path("near/../x"), &homes, &[]),
            Ok(root.path("home/x"))
        );
        // This one is in `far`, but as text in a guarded folder.
        assert!(leads("home/out/../x"));
        assert!(!leads("home/out/../Music"));
    }

    #[test]
    fn a_link_does_not_go_up_in_the_data_volume() {
        use std::os::unix::fs::symlink;
        let root = Folder::new();
        root.folder("shop/src");
        symlink("shop/src", root.path("down")).unwrap();
        symlink("../shop/src", root.path("shop/up")).unwrap();
        let through_data = |inside: &str| format!("{}{}", sys::DATA_VOLUME, root.path(inside));
        for (link, cleared) in [("down", true), ("shop/up", false)] {
            symlink(through_data(link), root.path(&format!("to-{cleared}"))).unwrap();
            assert!(leads_to_allowed(&root.path(link), &[], &[]), "{link}");
            for path in [through_data(link), root.path(&format!("to-{cleared}"))] {
                assert!(fs::metadata(&path).is_ok(), "{path} leads somewhere");
                assert_eq!(leads_to_allowed(&path, &[], &[]), cleared, "{path}");
            }
        }
    }

    #[test]
    fn what_is_missing_in_the_data_volume_is_not_looked_for_outside() {
        use std::os::unix::fs::symlink;
        let root = Folder::new();
        root.repository("home/Documents/in");
        root.repository("home/code/in");
        symlink(root.path("home/Documents/in"), root.path("out")).unwrap();
        symlink(root.path("home/code/in"), root.path("near")).unwrap();
        let homes = [root.path("home")];
        // `/var` and `/tmp` are links of the system volume to folders in
        // `/private`, and the data volume does not have them.
        let real = root.path("");
        let short = real.strip_prefix("/private").expect("a temporary folder");
        let data = sys::DATA_VOLUME;
        let mut finder = Finder {
            homes: homes.to_vec(),
            ..Finder::default()
        };
        let mut check = |number: usize, path: &str, cleared: bool| {
            let found = finder.find(path, 1);
            assert_eq!(matches!(found, Found::Repository(..)), cleared, "{path}");
            let git_dir = format!("{path}/.git");
            let head = read_head(&git_dir, &homes, &[]);
            assert_eq!(head.is_some(), cleared, "{path}");
            // The same from the `gitdir:` line of a worktree.
            let tree = format!("tree{number}");
            root.file(&format!("{tree}/.git"), &format!("gitdir: {git_dir}\n"));
            let tree = worktree(&root.path(&tree));
            assert_eq!(finder.branch(&tree, 1).is_some(), cleared, "{path}");
        };
        let lower = data.to_lowercase();
        for (number, (path, cleared)) in [
            (format!("{short}near"), true),
            (format!("{data}{real}near"), true),
            (format!("{short}out"), false),
            (format!("{data}{real}out"), false),
            (format!("{data}{short}out"), false),
            (format!("{lower}{short}out"), false),
            // Not there, whatever is outside.
            (format!("{data}{short}near"), false),
        ]
        .iter()
        .enumerate()
        {
            check(number, path, *cleared);
        }
        // Nor is it when nothing has that name.
        let missing = format!("{data}/no/one");
        assert_eq!(
            without_links(&missing, &homes, &[]),
            Err("/no/one".to_owned())
        );
    }

    #[test]
    fn a_link_that_cannot_be_read_is_not_taken_for_a_folder() {
        use std::os::unix::fs::symlink;
        let root = Folder::new();
        root.repository("home/Documents/in");
        root.repository("home/code/in");
        let homes = [root.path("home")];
        let mut finder = Finder {
            homes: homes.to_vec(),
            ..Finder::default()
        };
        let mut check = |path: &str, cleared: bool| {
            // The place is invented, so the kernel can be asked.
            assert!(fs::metadata(path).is_ok(), "{path} leads somewhere");
            let walked = without_links(path, &homes, &[]);
            assert_eq!(walked.is_ok(), cleared, "{path}");
            assert_eq!(leads_to_allowed(path, &homes, &[]), cleared, "{path}");
            let found = finder.find(path, 1);
            assert_eq!(matches!(found, Found::Repository(..)), cleared, "{path}");
        };

        let closed = root.path("closed");
        symlink(root.path("home/Documents/in"), &closed).unwrap();
        let name = std::ffi::CString::new(closed.as_str()).unwrap();
        // SAFETY: `name` is a NUL-terminated path.
        let status =
            unsafe { libc::fchmodat(libc::AT_FDCWD, name.as_ptr(), 0, libc::AT_SYMLINK_NOFOLLOW) };
        assert_eq!(status, 0);
        assert!(fs::read_link(&closed).is_err());
        check(&closed, false);

        // Each folder has a short link to a long one inside it, so the way down
        // is short but the real path of the last one is too long to be used.
        let name = "n".repeat(200);
        let mut deep = root.folder("deep");
        for (folders, inside, cleared) in [(2, "code", true), (6, "Documents", false)] {
            for _ in 0..folders {
                fs::create_dir(format!("{deep}/{name}")).unwrap();
                symlink(&name, format!("{deep}/n")).unwrap();
                deep.push_str("/n");
            }
            let way_in = format!("{deep}/way-in");
            symlink(root.path(&format!("home/{inside}/in")), &way_in).unwrap();
            check(&way_in, cleared);
        }
    }

    #[test]
    fn the_links_of_package_managers_are_cleared() {
        use std::os::unix::fs::symlink;
        let root = Folder::new();
        root.file("brew/Cellar/tool/1.0/bin/tool", "");
        root.file("home/.store/pkg@2.0/node_modules/pkg/bin/cli.js", "");
        for folder in ["brew/bin", "brew/opt", "home/.local/bin", "home/Library"] {
            root.folder(folder);
        }
        for (target, link) in [
            ("../Cellar/tool/1.0", "brew/opt/tool"),
            ("../Cellar/tool/1.0/bin/tool", "brew/bin/tool"),
            ("../.store/pkg@2.0/node_modules/pkg", "home/.local/pkg"),
            ("../pkg/bin/cli.js", "home/.local/bin/cli"),
        ] {
            symlink(target, root.path(link)).unwrap();
        }
        let homes = [root.path("home")];
        for path in [
            "brew/bin/tool",
            "brew/opt/tool/bin/tool",
            "brew/opt/../bin/tool",
            "home/.local/bin/cli",
        ] {
            let path = root.path(path);
            assert!(fs::metadata(&path).is_ok(), "{path} leads somewhere");
            assert!(leads_to_allowed(&path, &homes, &[]), "{path}");
        }
    }

    #[test]
    fn more_links_than_the_kernel_follows_clear_nothing() {
        use std::os::unix::fs::symlink;
        let root = Folder::new();
        root.repository("shop");
        symlink("shop", root.path("link1")).unwrap();
        for n in 2..=33 {
            symlink(format!("link{}", n - 1), root.path(&format!("link{n}"))).unwrap();
        }
        let mut finder = Finder::new(None);
        for (link, cleared) in [("link32", true), ("link33", false)] {
            let path = root.path(link);
            assert_eq!(fs::metadata(&path).is_ok(), cleared, "{link}, the kernel");
            assert_eq!(leads_to_allowed(&path, &[], &[]), cleared, "{link}");
            let found = finder.find(&path, 1);
            assert_eq!(matches!(found, Found::Repository(..)), cleared, "{link}");
        }
    }

    #[test]
    fn answers_are_reused_for_a_while() {
        let root = Folder::new();
        let folder = root.folder("shop");
        let mut finder = Finder::new(None);
        assert_eq!(finder.find(&folder, 1), Found::Nothing);
        root.repository("shop");
        assert_eq!(finder.find(&folder, REUSE_SAMPLES), Found::Nothing);
        let later = 1 + REUSE_SAMPLES;
        assert!(matches!(finder.find(&folder, later), Found::Repository(..)));
        finder.forget_old(later + REUSE_SAMPLES);
        assert!(finder.cache.is_empty());
    }

    #[test]
    fn equal_names_are_told_apart_by_the_folder_above() {
        let make = |folder: &str| Repository {
            key: format!("{folder}/.git"),
            folder: folder.to_owned(),
            name: file_name(folder).to_owned(),
        };
        let all = ["/w/acme/api", "/w/globex/api", "/w/shop"].map(make);
        let labels_of = |all: &[Repository]| labels(&all.iter().collect::<Vec<_>>());
        assert_eq!(labels_of(&all), ["api (acme)", "api (globex)", "shop"]);
        let deep = ["/w/a/src/api", "/w/b/src/api"].map(make);
        assert_eq!(labels_of(&deep), ["api (a/src)", "api (b/src)"]);
        // A bare repository beside a clone, and another further away.
        let mut bare = ["/w/x/shop", "/w/x/shop.git", "/w/y/shop"].map(make);
        bare[1].name = "shop".to_owned();
        assert_eq!(labels_of(&bare), ["shop (x)", "shop.git (x)", "shop (y)"]);
        assert_eq!(labels_of(&bare[..2]), ["shop (x)", "shop.git (x)"]);
        let nested = ["/api", "/w/api"].map(make);
        assert_ne!(labels_of(&nested)[0], labels_of(&nested)[1]);
    }

    fn worktree(folder: &str) -> Rc<Worktree> {
        match look(folder) {
            Found::Repository(_, worktree) => worktree,
            other => panic!("{folder}: {other:?}"),
        }
    }

    fn branch(folder: &str) -> Option<String> {
        let branch = Finder::new(None).branch(&worktree(folder), 1);
        branch.map(|branch| branch.to_string())
    }

    #[test]
    fn each_worktree_has_its_branch() {
        let root = Folder::new();
        root.repository("shop");
        root.file(
            "fix/.git",
            &format!("gitdir: {}\n", root.path("shop/.git/worktrees/fix")),
        );
        root.file(
            "shop/.git/worktrees/fix/HEAD",
            "ref: refs/heads/fix/login\n",
        );
        assert_eq!(branch(&root.folder("shop/src")).as_deref(), Some("main"));
        assert_eq!(
            branch(&root.folder("fix/src")).as_deref(),
            Some("fix/login")
        );
        assert_ne!(worktree(&root.path("shop")), worktree(&root.path("fix")));
        assert_eq!(worktree(&root.path("fix/src")), worktree(&root.path("fix")));
        fs::remove_file(root.path("shop/.git/worktrees/fix/HEAD")).unwrap();
        assert_eq!(branch(&root.path("fix")), None);
    }

    #[test]
    fn head_is_not_read_in_a_guarded_folder() {
        use std::os::unix::fs::symlink;
        // The files are real, so touching the disk would give a branch.
        let root = Folder::new();
        for inside in ["Documents/shop", "mnt/shop", "code/shop"] {
            root.file(
                &format!("{inside}/.git/worktrees/fix/HEAD"),
                "ref: refs/heads/fix\n",
            );
        }
        symlink(root.path("Documents"), root.path("papers")).unwrap();
        symlink(root.path("mnt/shop"), root.path("code/far")).unwrap();
        let homes = [root.0.to_str().unwrap().to_owned()];
        let mounts = [root.path("mnt")];
        let head = |inside: &str| {
            let git_dir = root.path(&format!("{inside}/.git/worktrees/fix"));
            read_head(&git_dir, &homes, &mounts)
        };
        assert!(head("code/shop").is_some());
        for inside in ["Documents/shop", "papers/shop", "mnt/shop", "code/far"] {
            assert_eq!(head(inside), None, "{inside}");
        }
    }

    #[test]
    fn head_is_only_read_from_a_file() {
        use std::os::unix::fs::symlink;
        let root = Folder::new();
        root.file("real", "ref: refs/heads/main\n");
        root.folder("link");
        symlink(root.path("real"), root.path("link/HEAD")).unwrap();
        root.folder("folder/HEAD");
        root.folder("pipe");
        let pipe = std::ffi::CString::new(root.path("pipe/HEAD")).unwrap();
        // SAFETY: `pipe` is a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        fs::create_dir_all(root.path("bytes")).unwrap();
        fs::write(root.path("bytes/HEAD"), b"ref: refs/heads/\xff\n").unwrap();
        for inside in ["link", "folder", "pipe", "bytes", "missing"] {
            assert_eq!(read_head(&root.path(inside), &[], &[]), None, "{inside}");
        }
    }

    #[test]
    fn head_is_untrusted_text() {
        let name = |head: &str| branch_name(head);
        assert_eq!(name("ref: refs/heads/a/b\n").as_deref(), Some("a/b"));
        assert_eq!(
            name("ref: refs/heads/a\u{f1}o\n").as_deref(),
            Some("a\u{f1}o")
        );
        let commit = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(name(commit).as_deref(), Some("0123456"));
        let long = name(&format!("ref: refs/heads/{}", "x".repeat(300))).unwrap();
        assert_eq!(long.chars().count(), MAX_BRANCH);
        for head in [
            "",
            "ref: refs/heads/",
            "ref: refs/heads/.invalid",
            "ref: refs/remotes/origin/main",
            "ref: refs/heads/a\nb",
            "ref: refs/heads/a\u{1b}[31m",
            "ref: refs/heads/a\u{202e}b",
            "ref: refs/heads/a\u{200b}",
            "ref: refs/heads/a b",
            "ref: refs/heads/\u{3164}",
            "ref: refs/heads/\u{ffa0}",
            "ref: refs/heads/\u{2800}",
            "ref: refs/heads/a\u{34f}",
            "ref: refs/heads/a\u{fe0f}",
            "ref: refs/heads/a\u{e0100}",
            "0123456",
            "anything else",
        ] {
            assert_eq!(name(head), None, "{head:?}");
        }
    }

    #[test]
    fn a_new_branch_shows_within_a_few_samples() {
        let root = Folder::new();
        root.repository("shop");
        let shop = worktree(&root.path("shop"));
        let mut finder = Finder::new(None);
        assert_eq!(finder.branch(&shop, 1).as_deref(), Some("main"));
        root.file("shop/.git/HEAD", "ref: refs/heads/next\n");
        let later = 1 + REUSE_BRANCH_SAMPLES;
        assert_eq!(finder.branch(&shop, later - 1).as_deref(), Some("main"));
        assert_eq!(finder.branch(&shop, later).as_deref(), Some("next"));
        finder.forget_old(later + REUSE_BRANCH_SAMPLES);
        assert!(finder.branches.is_empty());
    }
}
