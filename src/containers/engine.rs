//! Asks OrbStack's Docker engine about its containers, over its Unix socket.
//!
//! Three calls are made and no other: the list of running containers, the
//! usage of one, and the engine's normal stop. Everything here waits for the
//! socket, so it never runs on the main thread, and every wait has a limit.
//! What answers is not trusted: sizes are limited, ids are checked before
//! they become part of a request, and names are cleaned.

use std::fs;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::json::Json;
use crate::disk;
use crate::project::is_unseen;
use crate::sys;

/// Where the socket is, inside the home folder.
const SOCKET: [&str; 3] = [".orbstack", "run", "docker.sock"];

/// Longest a whole reading may take: the list and the usage of each.
const READ_LIMIT: Duration = Duration::from_secs(3);
/// Longest wait for a container to stop. The engine gives each its own time
/// to finish, ten seconds unless it asks for more.
const STOP_LIMIT: Duration = Duration::from_secs(120);
/// Containers asked to stop at the same time.
const STOPS_AT_ONCE: usize = 16;

const MAX_HEAD: usize = 16 * 1024;
/// About 3 KB per container is usual.
const MAX_LIST: usize = 4 * 1024 * 1024;
const MAX_STATS: usize = 256 * 1024;
const MAX_CONTAINERS: usize = 256;
/// Longest name kept, in characters.
const MAX_NAME: usize = 128;
/// Longest folder kept, in bytes, as the longest path macOS takes.
const MAX_FOLDER: usize = 1024;

/// How far apart two estimates of the same start may be, in seconds: they
/// come from two clocks and whole seconds.
const START_SLACK: i64 = 2;

/// The engine's socket. Only looked for when asked something.
#[derive(Debug, Clone)]
pub struct Socket {
    home: PathBuf,
    /// Whose the file must be: the current user's.
    owner: u32,
    /// Who must be at the other end: the current user too.
    server: u32,
}

/// When a container started, as far as the list tells: it gives its age in
/// words, such as "Up 5 minutes". In seconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Started {
    from: i64,
    to: i64,
}

impl Started {
    /// Whether both can be of the same start.
    pub fn agrees(self, other: Started) -> bool {
        self.from <= other.to + START_SLACK && other.from <= self.to + START_SLACK
    }

    /// Reads the `Status` of a running container, given the time.
    fn read(status: &str, now: i64) -> Option<Started> {
        const MINUTE: i64 = 60;
        const HOUR: i64 = 60 * MINUTE;
        const DAY: i64 = 24 * HOUR;
        let age = status.strip_prefix("Up ")?;
        let (youngest, oldest) = if age.starts_with("Less than a second") {
            (0, 1)
        } else if age.starts_with("About a minute") {
            (MINUTE, 2 * MINUTE)
        } else if age.starts_with("About an hour") {
            (HOUR, 2 * HOUR)
        } else {
            let mut words = age.split(' ');
            let count: i64 = words.next()?.parse().ok()?;
            (0..=100_000).contains(&count).then_some(())?;
            let unit = match words.next()?.trim_end_matches('s') {
                "second" => 1,
                "minute" => MINUTE,
                "hour" => HOUR,
                "day" => DAY,
                "week" => 7 * DAY,
                "month" => 30 * DAY,
                "year" => 365 * DAY,
                _ => return None,
            };
            // From an hour on it is rounded to the nearest.
            let rounding = if unit < HOUR { 0 } else { HOUR / 2 };
            (count * unit - rounding, (count + 1) * unit)
        };
        Some(Started {
            from: now - oldest,
            to: now - youngest,
        })
    }

    #[cfg(test)]
    pub fn at(second: i64) -> Started {
        Started {
            from: second,
            to: second,
        }
    }
}

/// The Compose project of a container.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Compose {
    pub project: String,
    /// The folder it was started from.
    pub folder: Option<String>,
}

/// Usage at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// Processor time since the container started.
    pub cpu_ns: u64,
    /// As `docker stats` counts it: without the inactive file cache.
    pub memory: u64,
    /// When it was read, on the [`sys::now_ns`] clock.
    pub at_ns: u64,
}

/// A running container. This is all that is kept of what the engine says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// 64 hexadecimal digits.
    pub id: String,
    pub name: String,
    pub image: String,
    pub compose: Option<Compose>,
    pub service: Option<String>,
    pub paused: bool,
    pub started: Option<Started>,
    /// `None` when it was not asked for or not told.
    pub usage: Option<Usage>,
}

/// A container the user was asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub id: String,
    pub started: Option<Started>,
}

/// What became of a container that was to be stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Stopped,
    /// It was not running any more.
    Gone,
    /// It has started again since the user was asked, so it was left alone.
    Restarted,
    /// It is running, but not known since when, so it was left alone: it may
    /// have started again.
    UnknownStart,
    /// The engine could not be asked, so nothing is known of it.
    Unchecked,
    /// The engine answered, but would not stop it.
    Refused,
    /// It was asked to stop, and there was no answer in time.
    NoAnswer,
}

impl Socket {
    /// OrbStack's, in the home folder `home`.
    pub fn new(home: impl Into<PathBuf>) -> Self {
        let uid = sys::current_uid();
        Socket {
            home: home.into(),
            owner: uid,
            server: uid,
        }
    }

    /// Connects, only if the home folder may be read and the way from there is
    /// made of folders of the user, with no link, to a socket of the user that a
    /// process of the user serves.
    #[expect(
        clippy::disallowed_methods,
        reason = "the home is cleared, and no link after it is followed"
    )]
    fn connect(&self) -> Option<UnixStream> {
        disk::readable(&self.home)?;
        let mut path = self.home.clone();
        for (index, name) in SOCKET.iter().enumerate() {
            path.push(name);
            let entry = fs::symlink_metadata(&path).ok()?;
            let kind = entry.file_type();
            let right = if index + 1 == SOCKET.len() {
                kind.is_socket()
            } else {
                kind.is_dir()
            };
            (right && entry.uid() == self.owner).then_some(())?;
        }
        let stream = UnixStream::connect(&path).ok()?;
        serves(&stream, self.server).then_some(stream)
    }

    /// The running containers, with their usage if `usage`. `None` when the
    /// engine is not there, takes too long or says something unexpected.
    pub fn read(&self, usage: bool) -> Option<Vec<Reading>> {
        self.read_within(READ_LIMIT, usage)
    }

    fn read_within(&self, limit: Duration, usage: bool) -> Option<Vec<Reading>> {
        let mut client = Client::new(self, limit);
        let mut readings = client.list()?;
        if usage {
            let mut left = Vec::new();
            for reading in &mut readings {
                match client.usage(&reading.id)? {
                    Answer::Is(usage) => reading.usage = Some(usage),
                    Answer::Unknown => {}
                    Answer::Gone => left.push(reading.id.clone()),
                }
            }
            readings.retain(|reading| !left.contains(&reading.id));
        }
        Some(readings)
    }

    /// Asks the engine to stop each of `targets`, as `docker stop` does, if
    /// it is still running since the same start. The outcomes are in the
    /// same order.
    pub fn stop(&self, targets: &[Target]) -> Vec<Outcome> {
        self.stop_within(READ_LIMIT, STOP_LIMIT, targets)
    }

    fn stop_within(&self, read: Duration, stop: Duration, targets: &[Target]) -> Vec<Outcome> {
        let mut outcomes = Vec::with_capacity(targets.len());
        for targets in targets.chunks(STOPS_AT_ONCE) {
            let Some(running) = Client::new(self, read).list() else {
                outcomes.extend(targets.iter().map(|_| Outcome::Unchecked));
                continue;
            };
            let stop_one = |target: &Target| match may_stop(target, &running) {
                Ok(()) => Client::new(self, stop).stop(&target.id),
                Err(outcome) => outcome,
            };
            std::thread::scope(|scope| {
                let asked: Vec<_> = targets
                    .iter()
                    .map(|target| {
                        std::thread::Builder::new().spawn_scoped(scope, || stop_one(target))
                    })
                    .collect();
                outcomes.extend(asked.into_iter().map(|thread| {
                    // Without a thread nothing was asked.
                    let answer = thread.map(|thread| thread.join());
                    answer.map_or(Outcome::Unchecked, |answer| {
                        answer.unwrap_or(Outcome::NoAnswer)
                    })
                }));
            });
        }
        outcomes
    }
}

/// Whether the other end of `stream` is a process of user `uid`.
fn serves(stream: &UnixStream, uid: u32) -> bool {
    let (mut peer, mut group) = (0, 0);
    // SAFETY: the descriptor is open, and both ids are writable.
    let known = unsafe { libc::getpeereid(stream.as_raw_fd(), &raw mut peer, &raw mut group) };
    known == 0 && peer == uid
}

/// Whether `target` is one of the containers `running` now, and is known not
/// to have started again.
fn may_stop(target: &Target, running: &[Reading]) -> Result<(), Outcome> {
    let now = running
        .iter()
        .find(|reading| reading.id == target.id)
        .ok_or(Outcome::Gone)?;
    match (target.started, now.started) {
        (Some(before), Some(now)) if before.agrees(now) => Ok(()),
        (Some(_), Some(_)) => Err(Outcome::Restarted),
        _ => Err(Outcome::UnknownStart),
    }
}

enum Answer<T> {
    Is(T),
    /// The container is there, but the engine does not tell.
    Unknown,
    Gone,
}

/// The replies of one reading, over one connection for as long as the engine
/// keeps it open.
struct Client<'s> {
    socket: &'s Socket,
    stream: Option<UnixStream>,
    deadline: Instant,
    /// Read from the stream and not used yet.
    pending: Vec<u8>,
    /// Whether a request may have reached the engine.
    sent: bool,
}

impl<'s> Client<'s> {
    fn new(socket: &'s Socket, limit: Duration) -> Self {
        Client {
            socket,
            stream: None,
            deadline: Instant::now() + limit,
            pending: Vec::new(),
            sent: false,
        }
    }

    fn list(&mut self) -> Option<Vec<Reading>> {
        let (status, body) = self.request("GET", "/containers/json", MAX_LIST)?;
        let now = i64::try_from(sys::now_unix_ns()? / 1_000_000_000).ok()?;
        if status != 200 {
            return None;
        }
        parse_list(&body, now)
    }

    /// Only for the `id` of a [`Reading`].
    fn usage(&mut self, id: &str) -> Option<Answer<Usage>> {
        let path = format!("/containers/{id}/stats?stream=false&one-shot=true");
        let (status, body) = self.request("GET", &path, MAX_STATS)?;
        let at_ns = sys::now_ns();
        Some(match status {
            200 => match parse_usage(&body, id)? {
                Some((cpu_ns, memory)) => Answer::Is(Usage {
                    cpu_ns,
                    memory,
                    at_ns,
                }),
                None => Answer::Unknown,
            },
            404 => Answer::Gone,
            _ => Answer::Unknown,
        })
    }

    fn stop(&mut self, id: &str) -> Outcome {
        // It comes from a `Reading`, but this is the request that matters.
        if !is_id(id) {
            return Outcome::Refused;
        }
        match self.request("POST", &format!("/containers/{id}/stop"), MAX_STATS) {
            Some((204, _)) => Outcome::Stopped,
            Some((304 | 404, _)) => Outcome::Gone,
            Some(_) => Outcome::Refused,
            None if self.sent => Outcome::NoAnswer,
            None => Outcome::Unchecked,
        }
    }

    /// The status and body of the reply, which may be `limit` bytes long.
    fn request(&mut self, method: &str, path: &str, limit: usize) -> Option<(u16, Vec<u8>)> {
        let mut stream = match self.stream.take() {
            Some(stream) => stream,
            None => self.socket.connect()?,
        };
        stream.set_write_timeout(Some(self.left()?)).ok()?;
        let request =
            format!("{method} {path} HTTP/1.1\r\nHost: docker\r\nContent-Length: 0\r\n\r\n");
        self.sent = true;
        stream.write_all(request.as_bytes()).ok()?;

        let head = loop {
            if let Some(end) = find(&self.pending, b"\r\n\r\n") {
                break self.pending.drain(..end + 4).collect::<Vec<u8>>();
            }
            (self.pending.len() < MAX_HEAD).then_some(())?;
            (self.fill(&mut stream)? > 0).then_some(())?;
        };
        let head = Head::parse(&head)?;
        let body = match head.body {
            Body::Length(length) => {
                (length <= limit).then_some(())?;
                self.take(&mut stream, length)?
            }
            Body::Chunked => self.chunks(&mut stream, limit)?,
            Body::ToTheEnd => {
                while self.fill(&mut stream)? > 0 {
                    (self.pending.len() <= limit).then_some(())?;
                }
                (self.pending.len() <= limit).then_some(())?;
                std::mem::take(&mut self.pending)
            }
        };
        if head.keeps_open {
            self.stream = Some(stream);
        } else {
            self.pending.clear();
        }
        Some((head.status, body))
    }

    /// Time left, or `None` when it is over.
    fn left(&self) -> Option<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        (!left.is_zero()).then_some(left)
    }

    /// Reads what has arrived, or waits for it; returns how much.
    fn fill(&mut self, stream: &mut UnixStream) -> Option<usize> {
        let mut buffer = [0; 16 * 1024];
        if stream.set_read_timeout(Some(self.left()?)).is_err() {
            // macOS refuses it once the engine has closed the connection, but
            // what it sent before can still be read. Never wait without a limit.
            stream.set_nonblocking(true).ok()?;
        }
        let count = stream.read(&mut buffer).ok()?;
        self.pending.extend_from_slice(&buffer[..count]);
        Some(count)
    }

    fn take(&mut self, stream: &mut UnixStream, length: usize) -> Option<Vec<u8>> {
        while self.pending.len() < length {
            (self.fill(stream)? > 0).then_some(())?;
        }
        Some(self.pending.drain(..length).collect())
    }

    /// A line without its end, which is short: it only says a size.
    fn line(&mut self, stream: &mut UnixStream) -> Option<Vec<u8>> {
        loop {
            if let Some(end) = find(&self.pending, b"\r\n") {
                let mut line = self.take(stream, end + 2)?;
                line.truncate(end);
                return Some(line);
            }
            (self.pending.len() < MAX_HEAD).then_some(())?;
            (self.fill(stream)? > 0).then_some(())?;
        }
    }

    fn chunks(&mut self, stream: &mut UnixStream, limit: usize) -> Option<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            let line = self.line(stream)?;
            let size = std::str::from_utf8(&line).ok()?;
            let size = size.split(';').next()?.trim();
            let digits = !size.is_empty() && size.bytes().all(|b| b.is_ascii_hexdigit());
            let size = usize::from_str_radix(digits.then_some(size)?, 16).ok()?;
            if size == 0 {
                // Up to the empty line that ends it.
                while !self.line(stream)?.is_empty() {}
                return Some(body);
            }
            (size <= limit - body.len()).then_some(())?;
            body.append(&mut self.take(stream, size)?);
            self.line(stream)?.is_empty().then_some(())?;
        }
    }
}

enum Body {
    Length(usize),
    Chunked,
    ToTheEnd,
}

struct Head {
    status: u16,
    body: Body,
    keeps_open: bool,
}

impl Head {
    fn parse(head: &[u8]) -> Option<Head> {
        let head = std::str::from_utf8(head).ok()?;
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let version = first.next()?;
        version.starts_with("HTTP/1.").then_some(())?;
        let status = first.next()?.parse().ok()?;
        let mut body = Body::ToTheEnd;
        let mut keeps_open = version == "HTTP/1.1";
        for line in lines.filter(|line| !line.is_empty()) {
            let (name, value) = line.split_once(':')?;
            let value = value.trim();
            if name.eq_ignore_ascii_case("transfer-encoding") {
                value.eq_ignore_ascii_case("chunked").then_some(())?;
                body = Body::Chunked;
            } else if name.eq_ignore_ascii_case("content-length") {
                if !matches!(body, Body::Chunked) {
                    body = Body::Length(value.parse().ok()?);
                }
            } else if name.eq_ignore_ascii_case("connection") {
                keeps_open &= !value.eq_ignore_ascii_case("close");
            }
        }
        match status {
            // These have no body, whatever they say.
            204 | 304 => body = Body::Length(0),
            200..600 => {}
            _ => return None,
        }
        keeps_open &= !matches!(body, Body::ToTheEnd);
        Some(Head {
            status,
            body,
            keeps_open,
        })
    }
}

fn find(text: &[u8], what: &[u8]) -> Option<usize> {
    text.windows(what.len()).position(|part| part == what)
}

/// Whether `id` is a full container id, which is safe inside a request.
fn is_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `text` as it can be shown in a row: on one line, with nothing invisible
/// and not too long. `None` if nothing is left.
fn clean(text: &str) -> Option<String> {
    let seen = text.chars().filter(|&c| c == ' ' || !is_unseen(c));
    let text: String = seen.take(MAX_NAME).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The running containers in the reply to the list. Its commands, mounts and
/// other labels are stepped over.
fn parse_list(body: &[u8], now: i64) -> Option<Vec<Reading>> {
    let mut json = Json::new(body);
    let mut readings: Vec<Reading> = Vec::new();
    json.array(|json| {
        let (mut id, mut name, mut image) = (String::new(), None, None);
        let (mut state, mut status) = (String::new(), String::new());
        let (mut project, mut folder, mut service) = (None, None, None);
        json.object(|key, json| {
            match key {
                "Id" => id = json.string()?,
                "Names" => json.array(|json| {
                    // Others are links from other containers: `/other/name`.
                    let text = json.string()?;
                    let own = text.strip_prefix('/').unwrap_or(&text);
                    if name.is_none() && !own.contains('/') {
                        name = clean(own);
                    }
                    Some(())
                })?,
                "Image" => image = clean(&json.string()?),
                "State" => state = json.string()?,
                "Status" => status = json.string()?,
                "Labels" => json.object(|key, json| {
                    match key {
                        "com.docker.compose.project" => project = clean(&json.string()?),
                        "com.docker.compose.service" => service = clean(&json.string()?),
                        "com.docker.compose.project.working_dir" => {
                            folder = Some(json.string()?).filter(|folder| is_folder(folder));
                        }
                        _ => json.skip()?,
                    }
                    Some(())
                })?,
                _ => json.skip()?,
            }
            Some(())
        })?;
        let paused = match state.as_str() {
            "running" => false,
            "paused" => true,
            // Between two runs, or on its way out.
            _ => return Some(()),
        };
        let known = readings.iter().any(|reading| reading.id == id);
        (is_id(&id) && !known && readings.len() < MAX_CONTAINERS).then_some(())?;
        readings.push(Reading {
            name: name.unwrap_or_else(|| id[..12].to_owned()),
            image: image.unwrap_or_default(),
            compose: project.map(|project| Compose { project, folder }),
            service,
            paused,
            started: Started::read(&status, now),
            usage: None,
            id,
        });
        Some(())
    })?;
    json.is_over().then_some(readings)
}

/// Whether `folder` is a path that can be looked at and shown.
fn is_folder(folder: &str) -> bool {
    folder.starts_with('/')
        && folder.len() <= MAX_FOLDER
        && !folder.chars().any(|c| c != ' ' && is_unseen(c))
}

/// Processor time and memory in the usage of container `id`; `Some(None)`
/// when it does not say, as for one that has just stopped.
fn parse_usage(body: &[u8], id: &str) -> Option<Option<(u64, u64)>> {
    let mut json = Json::new(body);
    let (mut cpu, mut used) = (None, None);
    // Either version of the kernel's control groups has its own.
    let (mut inactive, mut total_inactive) = (None, None);
    let mut same = true;
    json.object(|key, json| {
        match key {
            "id" => same = json.string()? == id,
            "cpu_stats" => json.object(|key, json| match key {
                "cpu_usage" => json.object(|key, json| {
                    match key {
                        "total_usage" => cpu = json.number()?,
                        _ => json.skip()?,
                    }
                    Some(())
                }),
                _ => json.skip(),
            })?,
            "memory_stats" => json.object(|key, json| {
                match key {
                    "usage" => used = json.number()?,
                    "stats" => json.object(|key, json| {
                        match key {
                            "inactive_file" => inactive = json.number()?,
                            "total_inactive_file" => total_inactive = json.number()?,
                            _ => json.skip()?,
                        }
                        Some(())
                    })?,
                    _ => json.skip()?,
                }
                Some(())
            })?,
            _ => json.skip()?,
        }
        Some(())
    })?;
    (same && json.is_over()).then_some(())?;
    Some(cpu.zip(used).map(|(cpu, used)| {
        let cache = total_inactive.or(inactive).filter(|&cache| cache < used);
        (cpu, used - cache.unwrap_or(0))
    }))
}

#[cfg(test)]
mod tests;
