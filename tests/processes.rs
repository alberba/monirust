//! Keeps the rule of `clippy.toml` about starting processes in the code of
//! tests, where that lint is off: it is also the one that forbids touching the
//! disk, which tests do all the time.

#![allow(clippy::disallowed_methods, reason = "it reads the repository")]

use std::fs;
use std::path::{Path, PathBuf};

const STARTS: [&str; 8] = [
    ".spawn()",
    ".output()",
    ".status()",
    "Command::spawn",
    "Command::output",
    "Command::status",
    "posix_spawn(",
    "posix_spawnp(",
];

/// Longest attribute taken for one, in lines: with more, its end was missed.
const LONGEST: usize = 20;

/// An attribute that is being read.
struct Attribute {
    line: usize,
    indent: usize,
    /// Brackets still open, and whether a string is.
    depth: usize,
    in_string: bool,
}

impl Attribute {
    /// Reads on, and returns what is left of `text` if the attribute ends in it.
    fn end<'a>(&mut self, text: &'a str) -> Option<&'a str> {
        let mut escaped = false;
        for (at, letter) in text.char_indices() {
            match letter {
                _ if escaped => escaped = false,
                '\\' if self.in_string => escaped = true,
                '"' => self.in_string = !self.in_string,
                '[' if !self.in_string => self.depth += 1,
                ']' if !self.in_string => {
                    self.depth -= 1;
                    if self.depth == 0 {
                        return Some(text[at + 1..].trim_start());
                    }
                }
                _ => {}
            }
        }
        None
    }
}

/// The lines of `code` that start a process without an attribute that says why
/// they may. Code is as `cargo fmt` leaves it, so what an attribute covers ends
/// before the next thing written as far to the left. Fails if an attribute does
/// not seem to end, as nothing after it would be looked at.
fn unexplained(code: &str) -> Result<Vec<usize>, String> {
    // Of each attribute, its indentation and whether what it covers has begun.
    let mut covers: Vec<(usize, bool)> = Vec::new();
    let mut attribute: Option<Attribute> = None;
    let mut found = Vec::new();
    for (index, line) in code.lines().enumerate() {
        let mut text = line.trim_start();
        let indent = line.len() - text.len();
        while attribute.is_some() || text.starts_with("#[") {
            let open = attribute.get_or_insert(Attribute {
                line: index + 1,
                indent,
                depth: 0,
                in_string: false,
            });
            if index + 1 - open.line >= LONGEST {
                return Err(format!("{}: no end of this attribute", open.line));
            }
            let rest = open.end(text);
            let inside = &text[..text.len() - rest.map_or(0, str::len)];
            if inside.contains("clippy::disallowed_methods") {
                covers.push((open.indent, false));
            }
            text = rest.unwrap_or_default();
            if rest.is_none() {
                break;
            }
            attribute = None;
        }
        if text.is_empty() || text.starts_with("//") {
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
    match attribute {
        Some(open) => Err(format!("{}: no end of this attribute", open.line)),
        None => Ok(found),
    }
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
                match unexplained(&code) {
                    Ok(lines) => problems.extend(
                        lines
                            .iter()
                            .map(|line| format!("{}:{line}", path.display())),
                    ),
                    Err(error) => panic!("{}:{error}", path.display()),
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
        .unwrap()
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

#[test]
fn an_attribute_ends_where_its_brackets_do() {
    for attribute in [
        "#[expect(dead_code, reason = \"removed with it\")] TestFolder,",
        "#[inline] // why",
        "#[expect(\n    dead_code,\n    reason = \"two lines\"\n)]",
        "#[expect(\n    dead_code,\n    reason = \"two lines\"\n)] TestFolder,",
        "#[doc = \"one [ and \\\" [\"]",
        "#[doc = \"one ]\"]",
        "#[doc = \"over [\n    two lines\"]",
        "#[cfg_attr(test, link_args = [[\"a\"], [\"b\"]])]",
        "#[inline] #[cold]",
    ] {
        let code = format!("{attribute}\ncommand.spawn();\n");
        let last = code.lines().count();
        assert_eq!(unexplained(&code), Ok(vec![last]), "{attribute}");
    }
    let with = |rest: &str| {
        let explained = "#[expect(clippy::disallowed_methods, reason = \"it [ does\")]";
        unexplained(&format!("{explained}{rest}"))
    };
    assert_eq!(with(" command.spawn();\ncommand.spawn();"), Ok(vec![2]));
    assert_eq!(with("\n#[inline]\ncommand.spawn();"), Ok(vec![]));
    // On the line of an attribute that says something else.
    let code = "#[inline] command.spawn();";
    assert_eq!(unexplained(code), Ok(vec![1]));
}

#[test]
fn an_attribute_without_an_end_is_an_error() {
    assert!(unexplained("\n#[doc = \"[\ncommand.spawn();\n").is_err());
    // Not even if something much later seems to end it.
    let code = format!("#[doc = [\n{}]]\n", "command.spawn();\n".repeat(LONGEST));
    assert!(unexplained(&code).is_err());
}
