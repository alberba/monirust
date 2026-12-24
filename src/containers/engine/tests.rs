use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use super::*;
use crate::test_folder::TestFolder;

/// An engine of our own on a socket in a temporary home folder.
struct Fake {
    socket: Socket,
    _home: TestFolder,
    asked: Arc<Mutex<Vec<String>>>,
    connections: Arc<AtomicUsize>,
    over: Arc<AtomicBool>,
    server: Option<JoinHandle<()>>,
}

/// What it sends back; the connection closes after an empty piece.
type Pieces = Vec<Vec<u8>>;

impl Fake {
    /// `answer` gets the method and path of each request.
    fn new(answer: impl Fn(&str) -> Pieces + Send + Sync + 'static) -> Fake {
        let home = TestFolder::new();
        let path = home.join(SOCKET.join("/"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let length = path.as_os_str().len();
        // The usual temporary directory of a user leaves about 6 to spare.
        assert!(
            length <= 103,
            "TMPDIR is too long: {} has {length} bytes and a socket takes 103",
            path.display()
        );
        let listener = UnixListener::bind(&path).unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let over = Arc::new(AtomicBool::new(false));
        let answer = Arc::new(answer);
        let server = std::thread::spawn({
            let (asked, connections, over) = (asked.clone(), connections.clone(), over.clone());
            move || {
                for stream in listener.incoming() {
                    if over.load(Ordering::Relaxed) {
                        break;
                    }
                    connections.fetch_add(1, Ordering::Relaxed);
                    let (asked, answer, over) = (asked.clone(), answer.clone(), over.clone());
                    std::thread::spawn(move || serve(stream.unwrap(), &asked, &*answer, &over));
                }
            }
        });
        Fake {
            socket: Socket::new(&*home),
            _home: home,
            asked,
            connections,
            over,
            server: Some(server),
        }
    }

    /// One that lists `list` and gives `stats` for every container.
    fn of(list: String, stats: &'static str) -> Fake {
        Fake::new(move |request| {
            if request == LIST {
                ok(&list)
            } else {
                ok(stats)
            }
        })
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn connections(&self) -> usize {
        self.connections.load(Ordering::Relaxed)
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        let _ = UnixStream::connect(self.socket.home.join(SOCKET.join("/")));
        let _ = self.server.take().unwrap().join();
    }
}

fn serve(
    mut stream: UnixStream,
    asked: &Mutex<Vec<String>>,
    answer: &dyn Fn(&str) -> Pieces,
    over: &AtomicBool,
) {
    let mut text = Vec::new();
    let mut buffer = [0; 1024];
    loop {
        while let Some(end) = find(&text, b"\r\n\r\n") {
            let head: Vec<u8> = text.drain(..end + 4).collect();
            let head = String::from_utf8(head).unwrap();
            let request = head.split(" HTTP/1.1\r\n").next().unwrap().to_owned();
            asked.lock().unwrap().push(request.clone());
            for piece in answer(&request) {
                if piece.is_empty() {
                    return;
                }
                if piece == WAIT {
                    // Until the test ends or the client has had enough.
                    stream
                        .set_read_timeout(Some(Duration::from_millis(20)))
                        .unwrap();
                    while !over.load(Ordering::Relaxed)
                        && !matches!(stream.read(&mut buffer), Ok(0))
                    {}
                    return;
                }
                if stream.write_all(&piece).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        match stream.read(&mut buffer) {
            Ok(count) if count > 0 => text.extend_from_slice(&buffer[..count]),
            _ => return,
        }
    }
}

/// Stands for an answer that does not come.
const WAIT: &[u8] = b"wait";
const LIST: &str = "GET /containers/json";
const STATS: &str = r#"{"cpu_stats":{"cpu_usage":{"total_usage":7000}},
    "memory_stats":{"usage":1000,"stats":{"inactive_file":400,"anon":9}}}"#;
/// Long enough for any answer that comes, and short for those that do not.
const SHORT: Duration = Duration::from_millis(150);

fn ok(body: &str) -> Pieces {
    status(200, body)
}

fn status(status: u16, body: &str) -> Pieces {
    let length = body.len();
    vec![format!("HTTP/1.1 {status} X\r\nContent-Length: {length}\r\n\r\n{body}").into_bytes()]
}

fn id(number: usize) -> String {
    format!("{number:064x}")
}

fn entry(number: usize, more: &str) -> String {
    let id = id(number);
    format!(
        r#"{{"Id":"{id}","Names":["/c{number}"],"Image":"img","State":"running","Status":"Up 5 minutes"{more}}}"#
    )
}

fn list(entries: &[String]) -> String {
    format!("[{}]", entries.join(","))
}

fn parse(entries: &[String]) -> Option<Vec<Reading>> {
    parse_list(list(entries).as_bytes(), 1_000_000)
}

#[test]
fn a_reading_lists_and_measures_over_one_connection() {
    let fake = Fake::of(list(&[entry(1, ""), entry(2, "")]), STATS);
    let readings = fake.socket.read(true).unwrap();
    assert_eq!(readings.len(), 2);
    let usage = readings[0].usage.unwrap();
    // Without the inactive file cache.
    assert_eq!((usage.cpu_ns, usage.memory), (7000, 600));
    let stats = |number| {
        let id = id(number);
        format!("GET /containers/{id}/stats?stream=false&one-shot=true")
    };
    assert_eq!(fake.asked(), [LIST.to_owned(), stats(1), stats(2)]);
    assert_eq!(fake.connections(), 1);
}

#[test]
fn a_view_without_their_figures_only_lists() {
    let fake = Fake::of(list(&[entry(1, "")]), STATS);
    assert_eq!(fake.socket.read(false).unwrap()[0].usage, None);
    assert_eq!(fake.asked(), [LIST]);
}

#[test]
fn a_container_that_leaves_during_a_reading_is_left_out() {
    let list = list(&[entry(1, ""), entry(2, ""), entry(3, "")]);
    let fake = Fake::new(move |request| match request {
        LIST => ok(&list),
        request if request.contains(&id(1)) => status(404, "{}"),
        request if request.contains(&id(2)) => status(500, "{}"),
        _ => ok(STATS),
    });
    let readings = fake.socket.read(true).unwrap();
    let known: Vec<_> = readings
        .iter()
        .map(|reading| (reading.id.clone(), reading.usage.is_some()))
        .collect();
    assert_eq!(known, [(id(2), false), (id(3), true)]);
}

#[test]
fn chunked_replies_are_put_together() {
    let text = list(&[entry(1, "")]);
    let (a, b) = text.split_at(20);
    let whole = format!(
        "HTTP/1.1 200 OK\r\ntransfer-encoding: Chunked\r\n\r\n{:x};x=1\r\n{a}\r\n{:X}\r\n{b}\r\n0\r\nT: 1\r\n\r\n",
        a.len(),
        b.len()
    );
    // However it is cut on the way.
    for size in [1, 7, 60, whole.len()] {
        let whole = whole.clone();
        let fake = Fake::new(move |request| match request {
            LIST => whole.as_bytes().chunks(size).map(<[u8]>::to_vec).collect(),
            _ => ok(STATS),
        });
        assert_eq!(fake.socket.read(true).map(|r| r.len()), Some(1), "{size}");
        assert_eq!(fake.connections(), 1);
    }
}

#[test]
fn a_connection_that_closes_is_opened_again() {
    for head in [
        "HTTP/1.0 200 OK\r\n\r\n",
        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
    ] {
        let text = list(&[entry(1, "")]);
        let fake = Fake::new(move |request| match request {
            LIST => vec![format!("{head}{text}").into_bytes(), Vec::new()],
            _ => ok(STATS),
        });
        assert!(fake.socket.read(true).unwrap()[0].usage.is_some());
        assert_eq!(fake.connections(), 2);
    }
}

#[test]
fn a_broken_or_huge_reply_gives_nothing() {
    let chunked = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    let huge = MAX_LIST + 1;
    let blanks = " ".repeat(huge);
    let cases = [
        String::new(),
        "SSH-2.0-x\r\n\r\n".to_owned(),
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_owned(),
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[".to_owned(),
        // Something after the list.
        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n[]{}".to_owned(),
        "HTTP/1.1 200 OK\r\nContent-Length: -2\r\n\r\n[]".to_owned(),
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n[]".to_owned(),
        "HTTP/1.1 500 X\r\nContent-Length: 2\r\n\r\n[]".to_owned(),
        format!("{chunked}z\r\n[]\r\n0\r\n\r\n"),
        format!("{chunked}+2\r\n[]\r\n0\r\n\r\n"),
        format!("{chunked}2\r\n[]x0\r\n\r\n"),
        format!("{chunked}ffffffffffffffff\r\n[]"),
        // Valid but for their size.
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {huge}\r\n\r\n[]{}",
            &blanks[2..]
        ),
        format!("{chunked}2\r\n[]\r\n{huge:x}\r\n{blanks}\r\n0\r\n\r\n"),
        format!("HTTP/1.1 200 OK\r\n\r\n[]{blanks}"),
        format!("HTTP/1.1 200 OK\r\nX: {blanks}\r\nContent-Length: 2\r\n\r\n[]"),
    ];
    for case in cases {
        let start: String = case.chars().take(90).collect();
        let fake = Fake::new(move |_| vec![case.clone().into_bytes(), Vec::new()]);
        assert_eq!(fake.socket.read(true), None, "{start}");
    }
    // The same way, a good one is taken.
    let fake = Fake::new(|_| vec![b"HTTP/1.1 200 OK\r\n\r\n[]".to_vec(), Vec::new()]);
    assert_eq!(fake.socket.read(true), Some(Vec::new()));
}

#[test]
fn a_reply_is_read_after_the_engine_has_closed() {
    let home = TestFolder::new();
    let socket = Socket::new(&*home);
    let mut client = Client::new(&socket, READ_LIMIT);
    let (mut ours, mut engines) = UnixStream::pair().unwrap();
    engines.write_all(b"[]").unwrap();
    drop(engines);
    assert_eq!(client.fill(&mut ours), Some(2));
    assert_eq!(client.fill(&mut ours), Some(0));
    assert_eq!(client.pending, b"[]");
    // SAFETY: the descriptor is open.
    let flags = unsafe { libc::fcntl(ours.as_raw_fd(), libc::F_GETFL) };
    assert!(
        flags & libc::O_NONBLOCK != 0,
        "it could wait without a limit"
    );
}

/// Small enough to arrive long before the time limit, which would end them too.
#[test]
fn a_head_or_a_chunk_size_that_does_not_end_is_refused() {
    let ok = "HTTP/1.1 200 OK\r\n";
    for (long, taken) in [(10, true), (3 * MAX_HEAD, false)] {
        let long = "x".repeat(long);
        for case in [
            format!("{ok}X: {long}\r\nContent-Length: 2\r\n\r\n[]"),
            format!("{ok}Transfer-Encoding: chunked\r\n\r\n2;{long}\r\n[]\r\n0\r\n\r\n"),
        ] {
            let fake = Fake::new(move |_| vec![case.clone().into_bytes()]);
            let started = Instant::now();
            assert_eq!(fake.socket.read(false).is_some(), taken);
            assert!(started.elapsed() < READ_LIMIT / 2);
        }
    }
}

#[test]
fn a_slow_reply_is_given_up() {
    let head = b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n";
    let silent = Fake::new(|_| vec![WAIT.to_vec()]);
    // Each byte comes soon, but not all of them.
    let drip = Fake::new(move |_| {
        let bytes = std::iter::repeat_n(b" ".to_vec(), 1000);
        [head.to_vec()].into_iter().chain(bytes).collect()
    });
    for fake in [silent, drip] {
        let started = Instant::now();
        assert_eq!(fake.socket.read_within(SHORT, true), None);
        let took = started.elapsed();
        assert!(took >= SHORT && took < SHORT * 8, "{took:?}");
    }
}

#[test]
fn only_a_socket_of_the_user_is_connected_to() {
    let reads = |socket: &Socket| socket.read(false).is_some();
    let fake = Fake::of("[]".to_owned(), STATS);
    assert!(reads(&fake.socket));
    assert_eq!(fake.connections(), 1);

    // Another user's.
    let other = Socket {
        owner: fake.socket.owner + 1,
        ..fake.socket.clone()
    };
    assert!(!reads(&other));

    let link = |to: &Path, from: &Path| std::os::unix::fs::symlink(to, from).unwrap();
    let real = fake.socket.home.join(".orbstack");
    let home = TestFolder::new();
    let socket = Socket::new(&*home);
    // Nothing there.
    assert!(!reads(&socket));
    // Links to it, at each step.
    link(&real, &home.join(".orbstack"));
    assert!(!reads(&socket));
    std::fs::remove_file(home.join(".orbstack")).unwrap();
    std::fs::create_dir(home.join(".orbstack")).unwrap();
    link(&real.join("run"), &home.join(".orbstack/run"));
    assert!(!reads(&socket));
    std::fs::remove_file(home.join(".orbstack/run")).unwrap();
    std::fs::create_dir(home.join(".orbstack/run")).unwrap();
    let last = home.join(".orbstack/run/docker.sock");
    link(&real.join("run/docker.sock"), &last);
    assert!(!reads(&socket));
    // A file.
    std::fs::remove_file(&last).unwrap();
    std::fs::write(&last, "").unwrap();
    assert!(!reads(&socket));
    assert_eq!(fake.connections(), 1, "it was only told apart afterwards");

    // The same folder, by a path through another volume: macOS could ask.
    let home = TestFolder::new();
    let real = fake.socket.home.canonicalize().unwrap();
    let away = Path::new("/System/Cryptexes/App/../../../../..");
    link(&away.join(real.strip_prefix("/").unwrap()), &home.join("h"));
    let socket = Socket::new(home.join("h"));
    assert!(home.join("h/.orbstack/run/docker.sock").exists());
    assert!(!reads(&socket));

    // The user's own file, served by someone else.
    let other = Socket {
        server: fake.socket.server + 1,
        ..fake.socket.clone()
    };
    assert!(!reads(&other));
    assert!(fake.asked().iter().filter(|asked| *asked == LIST).count() == 1);
}

#[test]
fn the_other_end_must_be_of_the_user() {
    let (one, _other) = UnixStream::pair().unwrap();
    let uid = sys::current_uid();
    assert!(serves(&one, uid));
    assert!(!serves(&one, uid + 1));
}

#[test]
fn only_what_is_shown_is_kept() {
    let more = r#","Command":"run --password=hunter2","Mounts":[{"Source":"/hunter2"}],
        "Env":["TOKEN=hunter2"],"HostConfig":{"x":"hunter2"},"Labels":{
        "com.docker.compose.project":"shop","com.docker.compose.service":"db",
        "com.docker.compose.project.working_dir":"/w/shop deploy","token":"hunter2",
        "com.docker.compose.project.config_files":"/hunter2.yml"}"#;
    let readings = parse(&[entry(1, more)]).unwrap();
    let expected = Reading {
        id: id(1),
        name: "c1".to_owned(),
        image: "img".to_owned(),
        compose: Some(Compose {
            project: "shop".to_owned(),
            folder: Some("/w/shop deploy".to_owned()),
        }),
        service: Some("db".to_owned()),
        paused: false,
        started: Some(Started {
            from: 1_000_000 - 360,
            to: 1_000_000 - 300,
        }),
        usage: None,
    };
    assert_eq!(readings, [expected]);
    assert!(!format!("{readings:?}").contains("hunter2"));
}

#[test]
fn only_running_containers_are_listed() {
    let with = |number, state: &str| {
        entry(number, "").replace(r#""State":"running""#, &format!(r#""State":"{state}""#))
    };
    let states = [
        "running",
        "exited",
        "paused",
        "restarting",
        "created",
        "dead",
    ];
    let entries: Vec<String> = (1..).zip(states).map(|(n, state)| with(n, state)).collect();
    let readings = parse(&entries).unwrap();
    let shown: Vec<_> = readings.iter().map(|r| (r.id.clone(), r.paused)).collect();
    assert_eq!(shown, [(id(1), false), (id(3), true)]);
}

#[test]
fn an_id_that_is_not_one_spoils_the_list() {
    for bad in [
        "",
        "abc",
        &format!("{}/../x?", "a".repeat(58)),
        &format!("{}\\r\\n", "a".repeat(62)),
        &"A".repeat(64),
        &"a".repeat(65),
    ] {
        let entry = entry(1, "").replace(&id(1), bad);
        assert_eq!(parse(&[entry]), None, "{bad}");
    }
    assert_eq!(parse(&[entry(1, ""), entry(1, "")]), None);
}

#[test]
fn too_many_containers_are_refused() {
    let entries: Vec<String> = (0..=MAX_CONTAINERS).map(|n| entry(n, "")).collect();
    assert!(parse(&entries[1..]).is_some());
    assert_eq!(parse(&entries), None);
}

#[test]
fn names_are_cleaned() {
    assert_eq!(
        clean("a\u{202e}b\n\u{1b}[1mc d\u{7}").as_deref(),
        Some("ab[1mc d")
    );
    assert_eq!(clean(" \u{200b}\t"), None);
    assert_eq!(clean(&"x".repeat(1000)).unwrap().len(), MAX_NAME);
    let named = |names: &str| {
        let entry = entry(1, "").replace(r#"["/c1"]"#, names);
        parse(&[entry]).unwrap()[0].name.clone()
    };
    assert_eq!(named(r#"["/web/db","/db"]"#), "db");
    assert_eq!(named(r#"["/a\u0007b"]"#), "ab");
    assert_eq!(named("null"), id(1)[..12]);
    // Every text that is shown.
    let labels = r#","Labels":{"com.docker.compose.project":"p\u001b","com.docker.compose.service":"s\u202e"}"#;
    let entry = entry(1, labels).replace("\"img\"", r#""i\nmg""#);
    let reading = &parse(&[entry]).unwrap()[0];
    let compose = reading.compose.as_ref().unwrap();
    let texts = (
        &*compose.project,
        reading.service.as_deref(),
        &*reading.image,
    );
    assert_eq!(texts, ("p", Some("s"), "img"));
}

#[test]
fn a_folder_that_is_not_a_path_is_dropped() {
    assert!(is_folder("/w/my shop"));
    for bad in [
        "",
        "shop",
        "/a\nb",
        "/a\u{202e}b",
        &format!("/{}", "x".repeat(MAX_FOLDER)),
    ] {
        assert!(!is_folder(bad), "{bad}");
    }
}

#[test]
fn memory_leaves_the_file_cache_out_as_docker_stats_does() {
    let read = |memory: &str| {
        let text = format!(
            r#"{{"id":"x","cpu_stats":{{"cpu_usage":{{"total_usage":5}}}},"memory_stats":{memory}}}"#
        );
        parse_usage(text.as_bytes(), "x")
            .unwrap()
            .map(|(_, memory)| memory)
    };
    assert_eq!(
        read(r#"{"usage":100,"stats":{"inactive_file":30}}"#),
        Some(70)
    );
    // The first version of control groups has a total of its own.
    let both = r#"{"usage":100,"stats":{"inactive_file":30,"total_inactive_file":40}}"#;
    assert_eq!(read(both), Some(60));
    assert_eq!(
        read(r#"{"usage":100,"stats":{"inactive_file":100}}"#),
        Some(100)
    );
    assert_eq!(read(r#"{"usage":100}"#), Some(100));
    // It has just stopped.
    assert_eq!(read("{}"), None);
    // Of another container.
    assert_eq!(parse_usage(br#"{"id":"y"}"#, "x"), None);
}

#[test]
fn the_start_is_read_from_the_age() {
    const HOUR: i64 = 3600;
    let ages = [
        ("Up Less than a second", 0, 1),
        ("Up 1 second", 1, 2),
        ("Up 59 seconds (healthy)", 59, 60),
        ("Up About a minute", 60, 120),
        ("Up 5 minutes (Paused)", 300, 360),
        ("Up About an hour", HOUR, 2 * HOUR),
        ("Up 2 hours", 2 * HOUR - 1800, 3 * HOUR),
        ("Up 3 days", 72 * HOUR - 1800, 96 * HOUR),
        ("Up 2 weeks", 14 * 24 * HOUR - 1800, 21 * 24 * HOUR),
    ];
    let now = 1_000_000_000;
    for (status, youngest, oldest) in ages {
        let started = Started::read(status, now).unwrap();
        assert_eq!(
            (now - started.to, now - started.from),
            (youngest, oldest),
            "{status}"
        );
    }
    for bad in [
        "",
        "Exited (0) 2 hours ago",
        "Up",
        "Up x hours",
        "Up -5 hours",
        "Up 5 eons",
    ] {
        assert_eq!(Started::read(bad, now), None, "{bad}");
    }
    let before = Started::read("Up 2 hours", now).unwrap();
    assert!(before.agrees(Started::read("Up 2 hours", now + 60).unwrap()));
    assert!(before.agrees(Started::read("Up 3 hours", now + HOUR).unwrap()));
    // It started again.
    let after = Started::read("Up 3 seconds", now + 60).unwrap();
    assert!(!before.agrees(after) && !after.agrees(before));
}

/// An engine with containers 1 to 3, up for five minutes, that answers a stop
/// with `answer`.
fn stoppable(answer: impl Fn(&str) -> Pieces + Send + Sync + 'static) -> Fake {
    let list = list(&[entry(1, ""), entry(2, ""), entry(3, "")]);
    Fake::new(move |request| match request {
        LIST => ok(&list),
        request => answer(request),
    })
}

fn targets(fake: &Fake, numbers: &[usize]) -> Vec<Target> {
    let readings = fake.socket.read(false).unwrap();
    let started = readings[0].started;
    fake.asked.lock().unwrap().clear();
    let target = |&number: &usize| Target {
        id: id(number),
        started,
    };
    numbers.iter().map(target).collect()
}

fn stop_request(number: usize) -> String {
    format!("POST /containers/{}/stop", id(number))
}

#[test]
fn each_container_is_stopped_and_its_outcome_told() {
    let fake = stoppable(|request| match request {
        request if request == stop_request(1) => status(204, ""),
        request if request == stop_request(2) => status(304, ""),
        _ => status(500, "{}"),
    });
    let targets = targets(&fake, &[3, 1, 2]);
    let outcomes = fake.socket.stop(&targets);
    assert_eq!(
        outcomes,
        [Outcome::Refused, Outcome::Stopped, Outcome::Gone]
    );
    // The list, one stop for each and nothing else.
    let mut asked = fake.asked();
    assert_eq!(asked.remove(0), LIST);
    asked.sort();
    assert_eq!(asked, [stop_request(1), stop_request(2), stop_request(3)]);
}

#[test]
fn a_container_that_is_not_the_one_asked_about_is_left_alone() {
    let fake = stoppable(|_| status(204, ""));
    let mut targets = targets(&fake, &[1, 2, 9]);
    // Up for hours when the sheet opened.
    targets[0].started = Started::read("Up 5 hours", 1_000);
    targets[1].started = None;
    let outcomes = fake.socket.stop(&targets);
    assert_eq!(
        outcomes,
        [Outcome::Restarted, Outcome::UnknownStart, Outcome::Gone]
    );
    assert_eq!(fake.asked(), [LIST]);
}

/// As if the engine came to say it with other words.
#[test]
fn a_container_not_known_since_when_is_left_alone() {
    let list = entry(1, "").replace("Up 5 minutes", "Running for 5 minutes");
    let list = super::tests::list(&[list]);
    let fake = Fake::new(move |request| match request {
        LIST => ok(&list),
        _ => status(204, ""),
    });
    let targets = targets(&fake, &[1]);
    assert_eq!(targets[0].started, None);
    assert_eq!(fake.socket.stop(&targets), [Outcome::UnknownStart]);
    let known = Target {
        started: Started::read("Up 5 minutes", 1_000),
        ..targets[0].clone()
    };
    assert_eq!(fake.socket.stop(&[known]), [Outcome::UnknownStart]);
    assert_eq!(fake.asked(), [LIST, LIST]);
}

#[test]
fn nothing_is_stopped_without_checking_first() {
    let fake = Fake::new(|request| match request {
        LIST => status(500, "{}"),
        _ => status(204, ""),
    });
    let target = Target {
        id: id(1),
        started: None,
    };
    assert_eq!(fake.socket.stop(&[target]), [Outcome::Unchecked]);
    assert_eq!(fake.asked(), [LIST]);
}

#[test]
fn a_stop_without_an_answer_in_time_says_so() {
    let fake = stoppable(|_| vec![WAIT.to_vec()]);
    let targets = targets(&fake, &[1, 2]);
    let started = Instant::now();
    let outcomes = fake.socket.stop_within(READ_LIMIT, SHORT, &targets);
    assert_eq!(outcomes, [Outcome::NoAnswer; 2]);
    // Both at once.
    assert!(started.elapsed() < SHORT * 8);
}

#[test]
fn a_stop_never_carries_an_odd_id() {
    let fake = stoppable(|_| status(204, ""));
    let mut client = Client::new(&fake.socket, READ_LIMIT);
    assert_eq!(client.stop("../../images/prune?"), Outcome::Refused);
    assert_eq!(client.stop(&id(1)[..12]), Outcome::Refused);
    assert!(fake.asked().is_empty());
    assert_eq!(client.stop(&id(1)), Outcome::Stopped);
}

#[test]
fn many_are_stopped_in_turns() {
    let numbers: Vec<usize> = (1..=STOPS_AT_ONCE + 2).collect();
    let entries: Vec<String> = numbers.iter().map(|&n| entry(n, "")).collect();
    let list = list(&entries);
    let fake = Fake::new(move |request| match request {
        LIST => ok(&list),
        _ => status(204, ""),
    });
    let targets = targets(&fake, &numbers);
    let outcomes = fake.socket.stop(&targets);
    assert_eq!(outcomes, vec![Outcome::Stopped; numbers.len()]);
    // Those of the second turn are checked again.
    let lists = fake.asked().iter().filter(|asked| *asked == LIST).count();
    assert_eq!(lists, 2);
}
