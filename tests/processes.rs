//! Keeps the rule of `clippy.toml` about starting processes in the code of
//! tests, where that lint is off: it is also the one that forbids touching the
//! disk, which tests do all the time.

#![allow(clippy::disallowed_methods, reason = "it reads the repository")]

use std::fs;
use std::path::{Path, PathBuf};

const STARTS: [&str; 7] = [
    ".spawn()",
    ".output()",
    ".status()",
    "Command::spawn",
    "Command::output",
    "Command::status",
    "posix_spawn(",
];

/// The lines of `code` that start a process without an attribute that says why
/// they may. Code is as `cargo fmt` leaves it, so what an attribute covers ends
/// before the next thing written as far to the left.
fn unexplained(code: &str) -> Vec<usize> {
    // Of each attribute, its indentation and whether what it covers has begun.
    let mut covers: Vec<(usize, bool)> = Vec::new();
    let mut attribute = None;
    let mut found = Vec::new();
    for (index, line) in code.lines().enumerate() {
        let text = line.trim_start();
        if text.is_empty() || text.starts_with("//") {
            continue;
        }
        let indent = line.len() - text.len();
        if text.starts_with("#[") || attribute.is_some() {
            let start = *attribute.get_or_insert(indent);
            if text.contains("clippy::disallowed_methods") {
                covers.push((start, false));
            }
            if indent == start && text.ends_with(']') {
                attribute = None;
            }
            continue;
        }
        let continues = text.starts_with(['}', ')', ']', '{', '.']);
        covers.retain_mut(|(start, begun)| {
            let covered = indent > *start || !*begun || (indent == *start && continues);
            *begun = true;
            covered
        });
        if covers.is_empty() && STARTS.iter().any(|start| text.contains(start)) {
            found.push(index + 1);
        }
    }
    found
}

#[test]
fn tests_start_processes_only_where_a_reason_is_given() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut folders = vec![PathBuf::from("src"), "tests".into(), "examples".into()];
    let mut problems = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(root.join(&folder)).expect("a folder of the repository") {
            let entry = entry.expect("an entry of the folder");
            let path = folder.join(entry.file_name());
            if entry.file_type().expect("its type").is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && path != Path::new("tests/processes.rs")
            {
                let code = fs::read_to_string(root.join(&path)).expect("a source file");
                for line in unexplained(&code) {
                    problems.push(format!("{}:{line}", path.display()));
                }
            }
        }
    }
    assert!(
        problems.is_empty(),
        "these start a process: use `test_support::spawn`, or `spawn` or `output` in \
         tests/cli.rs, which take a lock (clippy.toml says why), or give the reason in an \
         `#[expect(clippy::disallowed_methods, reason = \"...\")]`\n- {}",
        problems.join("\n- ")
    );
}

#[test]
fn an_attribute_covers_only_what_follows_it() {
    let code = r#"
fn bare() {
    command.spawn().unwrap();
    Command::new("x")
        .arg("y")
        .output()
        .unwrap();
    // command.spawn()
}

#[expect(clippy::disallowed_methods, reason = "takes the lock")]
#[inline]
fn covered(
    command: &mut Command,
) -> Child {
    let _guard = lock();

    command.spawn().unwrap()
}

fn after() {
    #[expect(
        clippy::disallowed_methods,
        reason = "one statement"
    )]
    let status = Command::new("x")
        .status()
        .unwrap();
    let status = command.status();
    unsafe { libc::posix_spawn(a, b) };
}
"#;
    let lines: Vec<&str> = code.lines().collect();
    let found: Vec<&str> = unexplained(code)
        .into_iter()
        .map(|line| lines[line - 1].trim())
        .collect();
    assert_eq!(
        found,
        [
            "command.spawn().unwrap();",
            ".output()",
            "let status = command.status();",
            "unsafe { libc::posix_spawn(a, b) };",
        ]
    );
}
