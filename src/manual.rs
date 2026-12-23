//! What the system manual says about a macOS process, for those without an
//! explanation of ours (see [`crate::known`]).
//!
//! Reading a page starts `man`, so this is only for when somebody asks about
//! a process, and off the main thread. The page is not ours: its text is
//! cleaned, shortened and checked to say something before it is shown.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::project::is_unseen;

/// A page and what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    pub text: String,
    /// The page, as in `mds(8)`.
    pub page: String,
}

/// Where macOS keeps the pages about its programs. The pages of other
/// programs are elsewhere.
const FOLDERS: [&str; 2] = ["/usr/share/man/man8", "/usr/share/man/man1"];

/// Sections about programs. A page may be in the folder of the other one.
const SECTIONS: [&str; 2] = ["8", "1"];

/// How long a whole lookup may take. A page takes a few hundredths of a
/// second.
const TIME_LIMIT: Duration = Duration::from_secs(2);

/// Bytes of a page that are read. What a program is comes at the start.
const SIZE_LIMIT: u64 = 256 * 1024;

/// Characters of the description that are shown.
const LONGEST: usize = 300;

/// What the manual says the program `name` does, if it says anything useful.
/// Blocks until `man` answers or its time runs out.
pub fn describe(name: &str) -> Option<Description> {
    describe_until(name, Instant::now() + TIME_LIMIT)
}

fn describe_until(name: &str, deadline: Instant) -> Option<Description> {
    FOLDERS.iter().find_map(|folder| {
        let (page, section) = page_in(Path::new(folder), name)?;
        let left = deadline.checked_duration_since(Instant::now())?;
        let mut man = Command::new("/usr/bin/man");
        man.arg(page)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "en_US.UTF-8")
            .env("MANPAGER", "/bin/cat")
            .env("PAGER", "/bin/cat");
        let output = run(&mut man, left)?;
        Some(Description {
            text: summary(name, &String::from_utf8_lossy(&output))?,
            page: format!("{name}({section})"),
        })
    })
}

/// The page called exactly like `name`, and its section: the disk may ignore
/// case, and `Dock` is not `dock`.
fn page_in(folder: &Path, name: &str) -> Option<(PathBuf, &'static str)> {
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name();
            let (page, extension) = file.to_str()?.rsplit_once('.')?;
            let rank = SECTIONS.iter().position(|section| *section == extension)?;
            (page == name).then(|| (rank, entry.path()))
        })
        .min()
        .map(|(rank, path)| (path, SECTIONS[rank]))
}

/// What `command` writes, up to a limit, or `None` if it takes longer than
/// `limit`. Everything it started is stopped before this returns.
#[expect(
    clippy::disallowed_methods,
    reason = "only `man`, with a time limit; tests hold the lock"
)]
fn run(command: &mut Command, limit: Duration) -> Option<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let output = child.stdout.take().and_then(|stdout| {
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let mut output = Vec::new();
            let read = stdout.take(SIZE_LIMIT).read_to_end(&mut output);
            let _ = send.send(read.is_ok().then_some(output));
        });
        receive.recv_timeout(limit).ok().flatten()
    });
    // SAFETY: the group is the child's own, and its number is not reused
    // while the child has not been waited for.
    unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
    let _ = child.wait();
    output
}

/// The first useful sentences of a formatted page.
fn summary(name: &str, page: &str) -> Option<String> {
    // Pages somebody started from Apple's example and never wrote.
    const UNWRITTEN: [&str; 3] = [
        "Other_name_for_same_program",
        "This line parsed for whatis database",
        ".Nm macro",
    ];
    let page = clean(page);
    let flat = page.split_whitespace().collect::<Vec<_>>().join(" ");
    if UNWRITTEN.iter().any(|sign| flat.contains(sign)) {
        return None;
    }
    let description = section(&page, "DESCRIPTION").and_then(|text| useful(name, &text));
    description.or_else(|| {
        let line = section(&page, "NAME")?;
        let (_, about) = [" – ", " — ", " -- ", " - "]
            .iter()
            .find_map(|dash| line.split_once(dash))?;
        useful(name, about)
    })
}

/// The page as plain text: without the backspaces that draw bold and
/// underlined letters, escape sequences and characters that cannot be seen.
fn clean(page: &str) -> String {
    let mut out = String::with_capacity(page.len());
    let mut characters = page.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\u{8}' => {
                if !out.ends_with('\n') {
                    out.pop();
                }
            }
            '\u{1b}' => {
                if characters.next_if_eq(&'[').is_some() {
                    // Up to the letter that ends the sequence.
                    for character in characters.by_ref() {
                        if ('@'..='~').contains(&character) {
                            break;
                        }
                    }
                }
            }
            '\n' => out.push('\n'),
            character if character.is_whitespace() => out.push(' '),
            character if is_unseen(character) => {}
            character => out.push(character),
        }
    }
    out
}

/// The first paragraphs of a section in one line. A section goes on while its
/// lines are indented.
fn section(page: &str, title: &str) -> Option<String> {
    // The last line is the page's foot, with its date, sometimes indented.
    let page = page.trim_end().rsplit_once('\n')?.0;
    let mut lines = page.lines().skip_while(|line| line.trim_end() != title);
    lines.next()?;
    let mut text = String::new();
    for line in lines.take_while(|line| line.is_empty() || line.starts_with(' ')) {
        for word in line.split_whitespace() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
        }
    }
    (!text.is_empty()).then_some(text)
}

/// The sentences of `text` that say what the program does, up to a length.
fn useful(name: &str, text: &str) -> Option<String> {
    let mut out = String::new();
    let mut says = 0;
    for sentence in sentences(without_heading(name, text)) {
        if is_boilerplate(sentence) {
            continue;
        }
        let length = out.chars().count() + sentence.chars().count() + 1;
        if length > LONGEST {
            if says < ENOUGH_WORDS {
                let room = LONGEST.saturating_sub(out.chars().count() + 2);
                let cut: String = sentence.chars().take(room).collect();
                let cut = cut.rsplit_once(' ').map_or(&*cut, |(whole, _)| whole);
                says += telling_words(name, cut);
                push_sentence(&mut out, &format!("{cut}…"));
            }
            break;
        }
        says += telling_words(name, sentence);
        push_sentence(&mut out, sentence);
    }
    (says >= ENOUGH_WORDS).then_some(out)
}

fn push_sentence(out: &mut String, sentence: &str) {
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str(sentence);
}

/// Some pages write the program's name alone before the text.
fn without_heading<'a>(name: &str, text: &'a str) -> &'a str {
    let Some(rest) = text.strip_prefix(name) else {
        return text;
    };
    let rest = rest.trim_start_matches([',', ' ']);
    if rest.starts_with(name) || rest.starts_with("The ") || rest.starts_with("This ") {
        rest
    } else {
        text
    }
}

fn sentences(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .match_indices(". ")
            .map(|(at, _)| at + 1)
            .find(|&end| rest[end + 1..].starts_with(|c: char| c.is_uppercase()))
            .unwrap_or(rest.len());
        let (sentence, after) = rest.split_at(end);
        rest = after.trim_start();
        Some(sentence)
    })
}

/// Sentences nearly every page has, which tell who should start the program
/// and not what it does.
fn is_boilerplate(sentence: &str) -> bool {
    const SIGNS: [&str; 13] = [
        "configuration option",
        "no configuration",
        "no options",
        "not be run",
        "not run ",
        "manually",
        "invoked",
        "directly",
        "no user-specifiable",
        "following options",
        "options are as follows",
        "was introduced",
        "not user-invoked",
    ];
    let sentence = sentence.to_lowercase();
    SIGNS.iter().any(|sign| sentence.contains(sign))
}

/// Words that say something, below which a description is not worth showing.
const ENOUGH_WORDS: usize = 3;

/// How many words of `sentence` say something about the program `name`.
fn telling_words(name: &str, sentence: &str) -> usize {
    const EMPTY: [&str; 46] = [
        "the",
        "and",
        "for",
        "with",
        "that",
        "this",
        "its",
        "from",
        "are",
        "has",
        "used",
        "uses",
        "use",
        "macos",
        "mac",
        "system",
        "darwin",
        "apple",
        "daemon",
        "daemons",
        "agent",
        "agents",
        "service",
        "services",
        "server",
        "process",
        "processes",
        "program",
        "helper",
        "launchd",
        "launch",
        "background",
        "user",
        "per-user",
        "users",
        "framework",
        "private",
        "provides",
        "providing",
        "support",
        "supports",
        "supporting",
        "various",
        "related",
        "tasks",
        "responsible",
    ];
    let name = name.to_lowercase();
    // `lampd` is the daemon of `lamp`.
    let short = name.strip_suffix('d').unwrap_or(&name);
    sentence
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|word| word.chars().count() > 2 && !EMPTY.contains(word))
        .filter(|word| *word != name && *word != short)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::spawn_lock;

    fn page(name: &str, about: &str, description: &str) -> String {
        format!(
            "TEST(8)      System Manager's Manual      TEST(8)\n\nN\u{8}NA\u{8}AM\u{8}ME\u{8}E\n     {name} – {about}\n\nDESCRIPTION\n     {description}\n\nmacOS 27      January 1, 2025      macOS 27\n"
        )
    }

    #[test]
    fn a_page_is_cut_to_what_the_program_does() {
        let text = page(
            "lampd",
            "lamp daemon",
            "l\u{8}la\u{8}am\u{8}mp\u{8}pd\u{8}d controls the brightness of\n     every lamp at home.  There are no configuration options to lampd.\n\n     Users should not run lampd manually.",
        );
        assert_eq!(
            summary("lampd", &text).as_deref(),
            Some("lampd controls the brightness of every lamp at home.")
        );
    }

    #[test]
    fn an_indented_foot_is_not_part_of_the_description() {
        let text = "NAME\n     lampd\n\nDESCRIPTION\n     Controls the brightness of lamps.\n\n       May 1, 2025     lampd(8)\n";
        assert_eq!(
            summary("lampd", text).as_deref(),
            Some("Controls the brightness of lamps.")
        );
    }

    #[test]
    fn a_description_that_says_nothing_gives_way_to_the_name() {
        let text = page(
            "lampd",
            "controls the brightness of lamps",
            "lampd is a system daemon. Users should not run lampd manually.",
        );
        assert_eq!(
            summary("lampd", &text).as_deref(),
            Some("controls the brightness of lamps")
        );
    }

    #[test]
    fn a_page_that_says_nothing_is_no_description() {
        for (about, description) in [
            ("lampd", "lampd is a daemon."),
            ("Lamp daemon", "Provides support for the Lamp framework."),
            (
                "This line parsed for whatis database.",
                "Use the .Nm macro to refer to your program throughout the man page.",
            ),
            ("", ""),
        ] {
            let text = page("lampd", about, description);
            assert_eq!(summary("lampd", &text), None, "{description}");
        }
        assert_eq!(summary("lampd", ""), None);
        assert_eq!(summary("lampd", "DESCRIPTION"), None);
    }

    #[test]
    fn a_hostile_page_cannot_hide_or_flood() {
        let text = page(
            "lampd",
            "",
            "\u{1b}[31mTurns\u{1b}[0m lamps \u{202e}ylbissop\u{202c}\u{7} on\u{200b} and off \u{8}\u{8}\u{8}\u{8}out.",
        );
        assert_eq!(
            summary("lampd", &text).as_deref(),
            Some("Turns lamps ylbissop on and out.")
        );
        let endless = "bright lamps shine ".repeat(10_000);
        let long = summary("lampd", &page("lampd", "", &endless)).unwrap();
        assert!(long.chars().count() <= LONGEST && long.ends_with('…'));
        let blank = summary("lampd", &page("lampd", "", &"x".repeat(10_000)));
        assert_eq!(blank, None);
    }

    #[test]
    fn only_a_page_with_exactly_that_name_is_read() {
        let folder = std::env::temp_dir().join(format!("monirust-manual-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for file in ["Lampd.8", "bulbd.1", "wickd.1", "wickd.8", "waxd.5"] {
            std::fs::write(folder.join(file), "").unwrap();
        }
        let found = |name| page_in(&folder, name).map(|(_, section)| section);
        let answers = [
            found("Lampd"),
            found("lampd"),
            found("Lamp"),
            found("../Lampd"),
            found("bulbd"),
            found("wickd"),
            found("waxd"),
        ];
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(
            answers,
            [Some("8"), None, None, None, Some("1"), Some("8"), None]
        );
    }

    #[test]
    fn words_that_are_part_of_the_name_still_say_something() {
        let text = "homelampd is a daemon that manages home lamps and their use at Home";
        assert!(useful("homelampd", text).is_some());
        assert_eq!(telling_words("lampd", "lampd lamp"), 0);
        assert_eq!(telling_words("homelampd", "home lamps"), 2);
    }

    #[test]
    fn a_command_that_does_not_end_is_stopped() {
        let _guard = spawn_lock();
        let start = Instant::now();
        let limit = Duration::from_millis(100);
        // Its own child keeps the output open too.
        let mut slow = Command::new("/bin/sh");
        slow.args(["-c", "sleep 30 & sleep 30"]);
        assert_eq!(run(&mut slow, limit), None);
        let mut endless = Command::new("/usr/bin/yes");
        let output = run(&mut endless, Duration::from_secs(10)).unwrap();
        assert_eq!(output.len() as u64, SIZE_LIMIT);
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn the_manual_of_this_mac_can_be_read() {
        let _guard = spawn_lock();
        let found = describe("mds").unwrap();
        assert_eq!(found.page, "mds(8)");
        assert!(found.text.contains("metadata server"), "{}", found.text);
        assert_eq!(describe("no-such-program"), None);
        // The time is for the whole lookup: once over, no page is asked for.
        assert_eq!(describe_until("mds", Instant::now()), None);
    }
}
