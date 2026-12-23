//! Finds the Git repository a process works in, from its working folder.
//!
//! A linked worktree counts as its main repository and a submodule as a
//! repository of its own. Only small files are read; `git` is never run.
//!
//! Looking inside some folders makes macOS ask the user for access, so
//! [`Finder`] decides from the path alone whether it may touch the disk
//! there ([`is_private`], [`on_startup_disk`]). A folder it may not touch has
//! no project.

use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Read};
use std::rc::Rc;

use crate::sys;

/// Samples an answer is reused for (~1 min at the two-second interval), so
/// `git init` or a deleted repository shows up without a check per sample.
const REUSE_SAMPLES: u64 = 30;

/// A `.git` file holds one short line; anything longer is not one.
const MAX_GIT_FILE: u64 = 4096;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Repository(Rc<Repository>),
    /// Not in a repository, or in a folder we do not look into.
    Nothing,
    /// The folder no longer exists.
    Gone,
}

/// Finds repositories and remembers the answers by folder.
#[derive(Default)]
pub struct Finder {
    home: Option<String>,
    mounts: Vec<String>,
    /// Sample in which `mounts` was read.
    mounts_read: u64,
    cache: HashMap<String, (u64, Found)>,
}

impl Finder {
    pub fn new(home: Option<String>) -> Self {
        Finder {
            home,
            ..Finder::default()
        }
    }

    /// The repository containing `folder`, an absolute path without symbolic
    /// links, as the kernel reports it. `sample` counts from 1.
    pub fn find(&mut self, folder: &str, sample: u64) -> Found {
        if let Some((read, found)) = self.cache.get(folder)
            && sample.saturating_sub(*read) < REUSE_SAMPLES
        {
            return found.clone();
        }
        if self.mounts_read != sample {
            self.mounts = sys::mount_points();
            self.mounts_read = sample;
        }
        let found = find(folder, self.home.as_deref(), &self.mounts);
        self.cache
            .insert(folder.to_owned(), (sample, found.clone()));
        found
    }

    /// Drops the answers too old to be reused.
    pub fn forget_old(&mut self, sample: u64) {
        self.cache
            .retain(|_, (read, _)| sample.saturating_sub(*read) < REUSE_SAMPLES);
    }
}

fn find(folder: &str, home: Option<&str>, mounts: &[String]) -> Found {
    let folder = without_data_volume(folder);
    let allowed = |path: &str| !is_private(path, home) && on_startup_disk(path, mounts);
    if !folder.starts_with('/') || contains_home(folder, home) || !allowed(folder) {
        return Found::Nothing;
    }
    if fs::symlink_metadata(folder).is_err_and(|error| error.kind() == ErrorKind::NotFound) {
        return Found::Gone;
    }
    let mut at = folder;
    // A repository at the home folder or above it, such as one for dotfiles,
    // would take in everything: the search stops below it.
    while !contains_home(at, home) {
        if let Some(repository) = repository_at(at) {
            return if contains_home(&repository.folder, home) {
                Found::Nothing
            } else {
                Found::Repository(Rc::new(repository))
            };
        }
        at = parent(at);
    }
    Found::Nothing
}

/// The repository whose `.git` is directly in `folder`.
fn repository_at(folder: &str) -> Option<Repository> {
    let git = format!("{folder}/.git");
    let own = || Repository {
        key: git.clone(),
        folder: folder.to_owned(),
        name: file_name(folder).to_owned(),
    };
    let kind = fs::symlink_metadata(&git).ok()?.file_type();
    if kind.is_symlink() {
        // It could lead to a folder we must not touch.
        return Some(own());
    }
    if kind.is_dir() {
        let empty = fs::symlink_metadata(format!("{git}/HEAD"))
            .is_err_and(|error| error.kind() == ErrorKind::NotFound);
        return (!empty).then(own);
    }
    if !kind.is_file() {
        return None;
    }
    let mut text = Vec::new();
    let read = fs::File::open(&git).and_then(|file| file.take(MAX_GIT_FILE).read_to_end(&mut text));
    if read.is_err() {
        return Some(own());
    }
    let text = String::from_utf8_lossy(&text);
    let target = text.strip_prefix("gitdir:")?.lines().next()?.trim();
    if target.is_empty() {
        return None;
    }
    Some(from_git_dir(folder, &resolve(folder, target)))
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
    } else if file_name(common).starts_with('.') {
        // `.git`, or a bare repository beside its worktrees (`.bare`).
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
/// any user's home. Case is ignored, as the disk ignores it.
fn is_private(path: &str, home: Option<&str>) -> bool {
    let path = without_data_volume(path);
    let in_home = home.and_then(|home| below(path, home)).or_else(|| {
        let user = below(path, "/Users")?;
        user.split_once('/').map(|(_, rest)| rest)
    });
    in_home.is_some_and(|rest| {
        let first = rest.split('/').next().unwrap_or(rest);
        PRIVATE_FOLDERS
            .iter()
            .any(|folder| folder.eq_ignore_ascii_case(first))
    })
}

/// Whether `path` is on the startup disk, given every mount point: other
/// volumes can be removable or on the network, wherever they are mounted.
fn on_startup_disk(path: &str, mounts: &[String]) -> bool {
    if path.eq_ignore_ascii_case("/Volumes") || below(path, "/Volumes").is_some() {
        return false;
    }
    !mounts.iter().any(|mount| {
        !matches!(mount.as_str(), "/" | sys::DATA_VOLUME)
            && (path.eq_ignore_ascii_case(mount) || below(path, mount).is_some())
    })
}

/// What follows `folder` in `path`, if `path` is inside it.
fn below<'p>(path: &'p str, folder: &str) -> Option<&'p str> {
    let start = path.get(..folder.len())?;
    let rest = path[folder.len()..].strip_prefix('/')?;
    start.eq_ignore_ascii_case(folder).then_some(rest)
}

/// Whether `folder` is the home folder, one that contains it, or the root.
fn contains_home(folder: &str, home: Option<&str>) -> bool {
    folder == "/"
        || home
            .is_some_and(|home| home.eq_ignore_ascii_case(folder) || below(home, folder).is_some())
}

/// `/System/Volumes/Data/Users/…` is another name for `/Users/…`.
fn without_data_volume(path: &str) -> &str {
    path.strip_prefix(sys::DATA_VOLUME)
        .filter(|rest| rest.starts_with('/'))
        .unwrap_or(path)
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
            let deepest = repository.folder.matches('/').count();
            let depth = (1..deepest)
                .find(|&depth| {
                    let own = above(repository, depth);
                    twins.iter().all(|twin| above(twin, depth) != own)
                })
                .unwrap_or(deepest);
            let above = above(repository, depth);
            let above = if above.is_empty() { "/" } else { &above };
            format!("{} ({above})", repository.name)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    const HOME: Option<&str> = Some("/Users/alice");

    /// A folder under the temporary directory, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("monirust-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Folder(folder.canonicalize().unwrap())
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

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn look(folder: &str) -> Found {
        find(folder, HOME, &[])
    }

    #[track_caller]
    fn repository(folder: &str) -> Rc<Repository> {
        match look(folder) {
            Found::Repository(repository) => repository,
            other => panic!("{folder}: {other:?}"),
        }
    }

    #[test]
    fn a_folder_belongs_to_the_nearest_repository_above() {
        let root = Folder::new("nearest");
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
        let root = Folder::new("worktree");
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
    fn a_worktree_of_a_guarded_repository_is_settled_by_its_path() {
        let root = Folder::new("guarded");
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
        ] {
            let found = from_git_dir("/trees/a", git_dir);
            assert_eq!((&*found.folder, &*found.name), (folder, name));
        }
    }

    #[test]
    fn a_submodule_is_a_repository_of_its_own() {
        let root = Folder::new("submodule");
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
        let root = Folder::new("broken");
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
        let root = Folder::new("unreadable");
        root.file("shop/.git", "gitdir: /work/other/.git/worktrees/a\n");
        let git = Path::new(&root.path("shop/.git")).to_owned();
        fs::set_permissions(&git, fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(repository(&root.path("shop")).name, "shop");
    }

    #[test]
    fn a_git_link_is_not_followed() {
        let root = Folder::new("link");
        root.repository("real");
        root.folder("shop");
        std::os::unix::fs::symlink(root.path("real/.git"), root.path("shop/.git")).unwrap();
        assert_eq!(repository(&root.path("shop")).folder, root.path("shop"));
    }

    #[test]
    fn a_repository_at_home_does_not_take_everything() {
        let root = Folder::new("home");
        root.repository(".");
        root.repository("code/shop");
        let home = root.0.to_str().unwrap();
        let look = |inside: &str| find(&root.folder(inside), Some(home), &[]);
        assert_eq!(look("code"), Found::Nothing);
        assert_eq!(find(home, Some(home), &[]), Found::Nothing);
        assert!(matches!(look("code/shop/src"), Found::Repository(_)));
        // Nor does a worktree of it.
        root.file(
            "tree/.git",
            &format!("gitdir: {home}/.git/worktrees/tree\n"),
        );
        assert_eq!(look("tree"), Found::Nothing);
        // One above the home folder is as broad.
        let inner = root.folder("users/alice");
        assert_eq!(find(&root.path("users"), Some(&inner), &[]), Found::Nothing);
    }

    #[test]
    fn a_deleted_folder_is_gone() {
        let root = Folder::new("deleted");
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
            assert!(is_private(path, HOME), "{path}");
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
            assert!(!is_private(path, HOME), "{path}");
        }
        // A home folder outside /Users.
        assert!(is_private("/home/eve/Desktop/x", Some("/home/eve")));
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
        let root = Folder::new("untouched");
        root.repository("Documents/shop");
        root.repository("mnt/shop");
        let home = root.0.to_str().unwrap();
        let mounts = [root.path("mnt")];
        for inside in ["Documents/shop", "mnt/shop", "Documents/removed"] {
            assert_eq!(
                find(&root.path(inside), Some(home), &mounts),
                Found::Nothing,
                "{inside}"
            );
        }
    }

    #[test]
    fn answers_are_reused_for_a_while() {
        let root = Folder::new("cache");
        let folder = root.folder("shop");
        let mut finder = Finder::new(None);
        assert_eq!(finder.find(&folder, 1), Found::Nothing);
        root.repository("shop");
        assert_eq!(finder.find(&folder, REUSE_SAMPLES), Found::Nothing);
        let later = 1 + REUSE_SAMPLES;
        assert!(matches!(finder.find(&folder, later), Found::Repository(_)));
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
        let nested = ["/api", "/w/api"].map(make);
        assert_ne!(labels_of(&nested)[0], labels_of(&nested)[1]);
    }
}
