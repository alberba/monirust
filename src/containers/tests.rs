use std::fs;
use std::path::PathBuf;

use super::*;

const SECOND: u64 = 1_000_000_000;
const MEMORY: Sort = Sort {
    column: Column::Memory,
    ascending: false,
};

/// Container `number`, which has used `cpu_ms` of processor time and `memory`
/// bytes, read `at_ms` after the start.
fn reading(number: u64, at_ms: u64, cpu_ms: u64, memory: u64) -> Reading {
    Reading {
        id: format!("{number:064x}"),
        name: format!("c{number}"),
        image: "img".to_owned(),
        compose: None,
        service: None,
        paused: false,
        started: Some(Started::at(1_000)),
        usage: Some(Usage {
            cpu_ns: cpu_ms * 1_000_000,
            memory,
            at_ns: SECOND + at_ms * 1_000_000,
        }),
    }
}

fn in_project(mut reading: Reading, project: &str, folder: Option<&str>, service: &str) -> Reading {
    reading.compose = Some(Compose {
        project: project.to_owned(),
        folder: folder.map(str::to_owned),
    });
    reading.service = Some(service.to_owned());
    reading
}

fn only(tracker: &Tracker) -> &Container {
    assert_eq!(tracker.containers.len(), 1);
    tracker.containers.values().next().unwrap()
}

fn names(tracker: &Tracker, sort: Sort, filter: &str) -> Vec<String> {
    let filter = Filter::new(filter);
    let mut names = Vec::new();
    for entry in tracker.entries(sort, &filter) {
        match entry {
            Entry::Container(id) => names.push(tracker.container(id).unwrap().name.clone()),
            Entry::Stack(id) => {
                names.push(format!("[{}]", tracker.stack(id).unwrap().name));
                let inside = tracker.stack_entries(id, sort, &filter);
                let name = |id| tracker.container(id).unwrap().name.clone();
                names.extend(inside.into_iter().map(name));
            }
        }
    }
    names
}

#[test]
fn cpu_comes_from_two_readings_in_percent_of_one_core() {
    let mut tracker = Tracker::default();
    tracker.update(Some(vec![reading(1, 0, 90_000, 10)]));
    // Only a baseline, not its average since it started.
    assert_eq!(only(&tracker).cpu, None);
    assert_eq!(only(&tracker).memory, Some(10));
    tracker.update(Some(vec![reading(1, 2_000, 93_000, 20)]));
    assert_eq!(only(&tracker).cpu, Some(150.0));
    assert_eq!(only(&tracker).memory, Some(20));
}

#[test]
fn a_reading_too_soon_keeps_the_figure() {
    let mut tracker = Tracker::default();
    tracker.update(Some(vec![reading(1, 0, 0, 10)]));
    tracker.update(Some(vec![reading(1, 50, 50, 10)]));
    assert_eq!(only(&tracker).cpu, None);
    tracker.update(Some(vec![reading(1, 2_000, 1_000, 10)]));
    assert_eq!(only(&tracker).cpu, Some(50.0));
    tracker.update(Some(vec![reading(1, 2_300, 1_300, 10)]));
    assert_eq!(only(&tracker).cpu, Some(50.0));
    // Measured since the last that counted.
    tracker.update(Some(vec![reading(1, 4_000, 3_000, 10)]));
    assert_eq!(only(&tracker).cpu, Some(100.0));
}

#[test]
fn a_pause_or_a_failure_is_not_measured_over() {
    let start = || {
        let mut tracker = Tracker::default();
        tracker.update(Some(vec![reading(1, 0, 0, 10)]));
        tracker.update(Some(vec![reading(1, 2_000, 1_000, 10)]));
        assert!(only(&tracker).cpu.is_some());
        tracker
    };
    let mut paused = start();
    paused.pause();
    assert_eq!(only(&paused).cpu, None);
    let mut failed = start();
    failed.update(None);
    let mut unread = start();
    let without = Reading {
        usage: None,
        ..reading(1, 4_000, 0, 0)
    };
    unread.update(Some(vec![without]));
    assert_eq!(only(&unread).memory, None);
    for mut tracker in [paused, failed, unread] {
        tracker.update(Some(vec![reading(1, 60_000, 50_000, 10)]));
        assert_eq!(only(&tracker).cpu, None);
        tracker.update(Some(vec![reading(1, 62_000, 51_000, 10)]));
        assert_eq!(only(&tracker).cpu, Some(50.0));
    }
}

#[test]
fn a_container_that_starts_again_causes_no_spike() {
    let started = |second, mut reading: Reading| {
        reading.started = Some(Started::at(second));
        reading
    };
    let mut tracker = Tracker::default();
    tracker.update(Some(vec![started(1_000, reading(1, 0, 100, 10))]));
    let id = only(&tracker).id;
    // Its new counter is already past the old one.
    tracker.update(Some(vec![started(1_060, reading(1, 2_000, 9_000, 10))]));
    assert_eq!(only(&tracker).cpu, None);
    assert_eq!(only(&tracker).id, id);
    // And if the start did not tell, the counter that went back does.
    tracker.update(Some(vec![started(1_060, reading(1, 4_000, 10, 10))]));
    assert_eq!(only(&tracker).cpu, None);
}

#[test]
fn a_name_used_again_is_another_container() {
    let mut tracker = Tracker::default();
    tracker.update(Some(vec![reading(1, 0, 0, 10)]));
    let id = only(&tracker).id;
    let mut next = reading(2, 2_000, 60_000, 10);
    next.name = "c1".to_owned();
    tracker.update(Some(vec![next]));
    assert_eq!(only(&tracker).cpu, None);
    assert_ne!(only(&tracker).id, id);
}

#[test]
fn rows_keep_their_ids_through_a_failure() {
    let both = || {
        vec![
            in_project(reading(1, 0, 0, 10), "shop", None, "db"),
            reading(2, 0, 0, 10),
        ]
    };
    let mut tracker = Tracker::default();
    tracker.update(Some(both()));
    let entries = tracker.entries(MEMORY, &Filter::default());
    tracker.update(None);
    assert!(!tracker.is_live());
    assert!(!tracker.any_matches(&Filter::default()));
    tracker.update(Some(both()));
    assert!(tracker.is_live());
    assert_eq!(tracker.entries(MEMORY, &Filter::default()), entries);
    // Without containers there is nothing to show either.
    tracker.update(Some(Vec::new()));
    assert!(!tracker.is_live());
    tracker.update(Some(both()));
    assert_ne!(tracker.entries(MEMORY, &Filter::default()), entries);
}

#[test]
fn projects_come_first_and_both_blocks_follow_the_order() {
    let mut tracker = Tracker::default();
    tracker.update(Some(vec![
        reading(1, 0, 0, 900),
        reading(2, 0, 0, 5_000),
        in_project(reading(3, 0, 0, 10), "small", None, "web"),
        in_project(reading(4, 0, 0, 20), "small", None, "db"),
        in_project(reading(5, 0, 0, 100), "big", None, "web"),
    ]));
    let all = ["[big]", "web", "[small]", "db", "web", "c2", "c1"];
    assert_eq!(names(&tracker, MEMORY, ""), all);
    let up = Sort {
        ascending: true,
        ..MEMORY
    };
    let reversed = ["[small]", "web", "db", "[big]", "web", "c1", "c2"];
    assert_eq!(names(&tracker, up, ""), reversed);
    // A column that says nothing of them.
    let other = Sort {
        column: Column::BytesRead,
        ascending: false,
    };
    let by_name = ["[big]", "web", "[small]", "db", "web", "c1", "c2"];
    assert_eq!(names(&tracker, other, ""), by_name);

    assert_eq!(names(&tracker, MEMORY, "SMALL"), ["[small]", "db", "web"]);
    assert_eq!(names(&tracker, MEMORY, "db"), ["[small]", "db"]);
    // By its own name too.
    assert_eq!(names(&tracker, MEMORY, "c5"), ["[big]", "web"]);
    assert!(tracker.any_matches(&Filter::new("db")));
    assert!(!tracker.any_matches(&Filter::new("nothing")));
}

#[test]
fn copies_of_a_service_go_by_their_own_names() {
    let mut tracker = Tracker::default();
    tracker.update(Some(vec![
        in_project(reading(1, 0, 0, 1), "shop", None, "web"),
        in_project(reading(2, 0, 0, 2), "shop", None, "web"),
        in_project(reading(3, 0, 0, 3), "shop", None, "db"),
        in_project(reading(4, 0, 0, 4), "blog", None, "web"),
    ]));
    let all = ["[shop]", "db", "c2", "c1", "[blog]", "web"];
    assert_eq!(names(&tracker, MEMORY, ""), all);
}

#[test]
fn the_rest_is_what_the_containers_leave() {
    let mut tracker = Tracker::default();
    tracker.update(Some(vec![reading(1, 0, 0, 300), reading(2, 0, 0, 200)]));
    // Their % CPU is not known yet, so neither is the rest.
    let rest = tracker.rest(Some(100.0), Some(1_000));
    assert_eq!((rest.cpu, rest.memory), (None, Some(500)));
    tracker.update(Some(vec![
        reading(1, 2_000, 500, 300),
        reading(2, 2_000, 1_000, 200),
    ]));
    let rest = tracker.rest(Some(100.0), Some(500));
    assert_eq!((rest.cpu, rest.memory), (Some(25.0), Some(0)));
    // Never below zero.
    let rest = tracker.rest(Some(74.0), Some(499));
    assert_eq!((rest.cpu, rest.memory), (None, None));
    // Nor invented.
    let rest = tracker.rest(None, None);
    assert_eq!((rest.cpu, rest.memory), (None, None));
    let unknown = Reading {
        usage: None,
        ..reading(2, 0, 0, 0)
    };
    tracker.update(Some(vec![reading(1, 4_000, 0, 300), unknown]));
    assert_eq!(tracker.rest(Some(100.0), Some(1_000)).memory, None);
}

#[test]
fn a_project_adds_up_what_is_known() {
    let unknown = Reading {
        usage: None,
        ..reading(2, 0, 0, 0)
    };
    let mut tracker = Tracker::default();
    tracker.update(Some(vec![
        in_project(reading(1, 0, 0, 300), "shop", None, "web"),
        in_project(unknown.clone(), "shop", None, "db"),
        in_project(reading(3, 0, 0, 50), "shop", None, "cache"),
    ]));
    let figures = |tracker: &Tracker| {
        let id = *tracker.stacks.keys().next().unwrap();
        tracker.stack_figures(id)
    };
    let expected = Figures {
        cpu: None,
        memory: Some(350),
        count: 3,
    };
    assert_eq!(figures(&tracker), expected);
    tracker.update(Some(vec![in_project(unknown, "shop", None, "db")]));
    assert_eq!(figures(&tracker).memory, None);
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let name = format!("monirust-containers-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        Folder(folder.canonicalize().unwrap())
    }

    fn path(&self, inside: &str) -> String {
        self.0.join(inside).to_str().unwrap().to_owned()
    }

    fn file(&self, inside: &str, text: &str) {
        let path = self.0.join(inside);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn projects_are_named_by_their_repository_and_branch() {
    let root = Folder::new("names");
    root.file("shop/.git/HEAD", "ref: refs/heads/main\n");
    root.file("shop/docker/x", "");
    root.file("shop/other/x", "");
    root.file(
        "trees/fix/.git",
        &format!("gitdir: {}\n", root.path("shop/.git/worktrees/fix")),
    );
    root.file(
        "shop/.git/worktrees/fix/HEAD",
        "ref: refs/heads/fix/login\n",
    );
    root.file("old/.git/HEAD", &"a".repeat(40));
    root.file("home/Documents/secret/.git/HEAD", "ref: refs/heads/main\n");
    root.file("plain/x", "");

    let mut tracker = Tracker::new(Some(root.path("home")));
    let mut shown = |folders: &[(&str, Option<&str>)]| {
        let readings = folders.iter().zip(1..).map(|((project, folder), number)| {
            let folder = folder.map(|folder| root.path(folder));
            in_project(reading(number, 0, 0, 1), project, folder.as_deref(), "web")
        });
        tracker.update(Some(readings.collect()));
        let mut names: Vec<String> = tracker.stacks.values().map(|s| s.name.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(
        shown(&[
            ("a-1f", Some("shop/docker")),
            ("b-2f", Some("trees/fix")),
            ("detached", Some("old")),
            ("gone", Some("nowhere")),
            ("guarded", Some("home/Documents/secret")),
            ("plain", Some("plain")),
            ("unknown", None),
        ]),
        [
            "gone",
            "guarded",
            "old — old",
            "plain",
            "shop — fix/login",
            "shop — main",
            "unknown"
        ]
    );
    // Two in the same worktree are two rows, and look different.
    assert_eq!(
        shown(&[("a-1f", Some("shop/docker")), ("c", Some("shop/other"))]),
        ["shop — main (a-1f)", "shop — main (c)"]
    );
    // So are two of the same name in different folders.
    assert_eq!(
        shown(&[("app", Some("shop/docker")), ("app", Some("plain"))]),
        ["app", "shop — main"]
    );
}

#[test]
fn two_repositories_of_one_name_say_which() {
    let root = Folder::new("twins");
    root.file("acme/api/.git/HEAD", "ref: refs/heads/main\n");
    root.file("bolt/api/.git/HEAD", "ref: refs/heads/main\n");
    let mut tracker = Tracker::default();
    tracker.update(Some(vec![
        in_project(
            reading(1, 0, 0, 2),
            "a",
            Some(&root.path("acme/api")),
            "web",
        ),
        in_project(
            reading(2, 0, 0, 1),
            "b",
            Some(&root.path("bolt/api")),
            "web",
        ),
    ]));
    let rows = ["[api (acme) — main]", "web", "[api (bolt) — main]", "web"];
    assert_eq!(names(&tracker, MEMORY, ""), rows);
}

#[test]
fn only_orbstacks_own_program_is_its_machine() {
    let app = "/Applications/OrbStack.app";
    assert!(is_helper(Some(&format!("{app}{HELPER}")), app));
    for path in [
        format!("{app}/Contents/MacOS/OrbStack"),
        format!("/tmp/x{app}{HELPER}"),
        format!("{app}{HELPER}/more"),
    ] {
        assert!(!is_helper(Some(&path), app), "{path}");
    }
    assert!(!is_helper(None, app));
}

#[test]
fn the_machine_is_the_users_oldest_and_in_no_project() {
    let app = "/Applications/OrbStack.app";
    let path = format!("{app}{HELPER}");
    let process = |pid, uid, order, in_project| Candidate {
        pid,
        path: Some(&path),
        uid,
        order,
        in_project,
    };
    let choose = |all: &[Candidate]| choose(all.iter().copied(), app, 501);
    let (new, old) = (process(1, 501, 20, false), process(2, 501, 10, false));
    assert_eq!(choose(&[new, old]), Some(2));
    assert_eq!(choose(&[process(3, 0, 5, false), new]), Some(1));
    assert_eq!(choose(&[process(3, 0, 5, false)]), None);
    // It is still the machine, but its row is somewhere else.
    assert_eq!(choose(&[process(4, 501, 5, true), new]), None);
}

#[test]
fn nothing_old_is_shown_or_found_after_closing() {
    let mut tracker = Tracker::new(None);
    let db = |at, cpu| in_project(reading(1, at, cpu, 100), "shop", None, "db");
    tracker.update(Some(vec![db(0, 0)]));
    assert!(tracker.is_incomplete());
    tracker.update(Some(vec![db(2_000, 100)]));
    assert!(!tracker.is_incomplete());
    assert!(tracker.any_matches(&Filter::new("db")));
    let id = only(&tracker).id;

    tracker.close();
    assert!(!tracker.is_live());
    assert!(!tracker.any_matches(&Filter::new("db")));
    assert_eq!((only(&tracker).cpu, only(&tracker).memory), (None, None));

    tracker.update(Some(vec![db(4_000, 200)]));
    assert!(tracker.any_matches(&Filter::new("db")));
    assert_eq!((only(&tracker).id, only(&tracker).cpu), (id, None));
}

/// As on going from the Disk view to Memory.
#[test]
fn a_list_without_figures_is_incomplete() {
    let mut tracker = Tracker::new(None);
    let bare = Reading {
        usage: None,
        ..reading(1, 0, 0, 0)
    };
    tracker.update(Some(vec![bare.clone()]));
    assert!(tracker.is_incomplete());
    tracker.update(Some(vec![reading(1, 0, 0, 100)]));
    tracker.update(Some(vec![reading(1, 2_000, 100, 100)]));
    assert!(!tracker.is_incomplete());
    // One the engine does not measure is not waited for.
    let bare = Reading {
        id: format!("{:064x}", 2),
        ..bare
    };
    tracker.update(Some(vec![reading(1, 4_000, 200, 100), bare]));
    assert!(!tracker.is_incomplete());
}

#[test]
fn a_kept_answer_is_shown_once_and_not_after_a_pause() {
    let mut tracker = Tracker::new(None);
    tracker.update(Some(vec![reading(1, 0, 0, 100)]));
    tracker.keep(Some(vec![reading(1, 2_000, 1_000, 200)]));
    assert_eq!(only(&tracker).memory, Some(100));
    tracker.show_kept();
    assert_eq!(only(&tracker).memory, Some(200));
    assert_eq!(only(&tracker).cpu, Some(50.0));

    tracker.keep(Some(vec![reading(1, 4_000, 2_000, 300)]));
    tracker.pause();
    tracker.show_kept();
    assert_eq!(only(&tracker).memory, None);
}

#[test]
fn projects_of_one_name_are_told_apart() {
    let mut tracker = Tracker::new(None);
    let web = |number, project, folder| {
        in_project(reading(number, 0, 0, number), project, Some(folder), "web")
    };
    tracker.update(Some(vec![
        web(1, "app", "/gone/one"),
        web(2, "app", "/gone/two"),
        web(3, "api", "/gone/a/src"),
        web(4, "api", "/gone/b/src"),
    ]));
    let rows = [
        "[api (/gone/b/src)]",
        "web",
        "[api (/gone/a/src)]",
        "web",
        "[app (two)]",
        "web",
        "[app (one)]",
        "web",
    ];
    assert_eq!(names(&tracker, MEMORY, ""), rows);

    let compose = |project: &str, folder: &str| Compose {
        project: project.to_owned(),
        folder: Some(folder.to_owned()),
    };
    // Neither the project nor the folder is enough on its own.
    let all = [compose("a", "/x"), compose("a", "/y"), compose("b", "/x")];
    let twins: Vec<&Compose> = all.iter().collect();
    assert_eq!(tell_apart(&all[0], &twins).as_deref(), Some("a, /x"));
    assert_eq!(tell_apart(&all[0], &twins[..1]), None);
}

#[test]
fn containers_that_read_the_same_go_by_the_engines_name() {
    let mut tracker = Tracker::new(None);
    let named = |number, name: &str| Reading {
        name: name.to_owned(),
        ..reading(number, 0, 0, 0)
    };
    // As when a service has the name another container goes by.
    let copies = in_project(named(1, "db"), "shop", None, "x");
    let other = in_project(named(2, "shop-db-1"), "shop", None, "db");
    let copy = in_project(named(3, "shop-x-2"), "shop", None, "x");
    tracker.update(Some(vec![copies, other, copy, named(4, "db")]));
    let exact = |number: u64| {
        let id = format!("{number:064x}");
        let container = tracker.containers.values().find(|c| c.reading.id == id);
        tracker.exact_name(container.unwrap())
    };
    // Copies of a service already go by their own names.
    assert_eq!(exact(1), "db (000000000000)");
    assert_eq!(exact(2), "db (shop-db-1)");
    assert_eq!(exact(3), "shop-x-2");
    // Outside any project, so it is not taken for those.
    assert_eq!(exact(4), "db");
}
