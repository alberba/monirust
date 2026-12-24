//! Every text of the window goes through `src/texts.rs`, in both languages.

#![allow(clippy::disallowed_methods, reason = "it reads the repository")]

use std::path::Path;

/// Literals in the window's code that look like a text but are not one shown
/// to the user, or read the same in every language.
const NOT_TRANSLATED: &[&str] = &[
    // Names of programs, formats and identifiers.
    "macOS",
    "monirust",
    "{name} (PID {pid})",
    "{} (PID {pid})",
    "PID {pid}",
    "{} (PID {})",
    "{name} — {memory}",
    "{line}. {force}",
    "{name}: {what}",
    "{name}: {figure}",
    "MONIRUST_TEST_ENGINE_HOME",
    // Only for the web search, which is in English.
    "\\\"{name}\\\" macOS process",
    // Sentences of `texts` put one after another.
    "{} {loss}",
    "{} {loss} {}",
    // Toolbar and window identifiers.
    "Main",
    "MainWindow",
    // Keys of the defaults.
    "SelectedView",
    "ShowInMenuBar",
    "ViewSort.Column.{view_key}",
    "ViewSort.Ascending.{view_key}",
    "ViewColumns.{view_key}",
    "NSTableView Columns v3 Processes",
    "NSTableView Columns v2 Processes",
    "NSTableView Columns Processes",
    "NSTableView Supports v2 Processes",
    "NSWindow Frame MainWindow",
    "LastSeenVersion",
    "HideMacOSProcesses",
    "HideAppleApps",
    "CheckForUpdatesAutomatically",
    "UpdateLastChecked",
    "AppleLanguages",
    "NeverMarkAbandoned",
    "Identifier",
    "Width",
    "Array",
    // Headers of the update request.
    "User-Agent: monirust",
    "Accept: */*",
];

/// Single lowercase words that are identifiers, keys or tools. They are still
/// found where a text is shown (see [`shows_text`]).
const IDENTIFIERS: &[&str] = &[
    // The thread that reads them.
    "containers",
    // Columns, views and toolbar items.
    "name",
    "cpu",
    "threads",
    "memory",
    "power",
    "count",
    "pid",
    "all",
    "disk",
    "network",
    "energy",
    "gpu",
    "quit",
    "views",
    "update",
    "search",
    "filter",
    // An SF Symbol, tools, a folder and fields of a release.
    "folder",
    "curl",
    "ditto",
    "xattr",
    "extract",
    "body",
    "draft",
    "prerelease",
    // A reason that `launch_control` gives.
    "apple",
];

/// Whether `code` gives AppKit a text to show.
fn shows_text(code: &str) -> bool {
    [
        "Title",
        "Label",
        "ToolTip",
        "StringValue",
        "MessageText",
        "InformativeText",
        "PlaceholderString",
        "labelWithString",
        "submenu(",
        "add(",
    ]
    .iter()
    .any(|call| code.contains(call))
}

/// The string literals of Rust code, without its comments and test module.
fn literals(code: &str) -> Vec<(usize, String)> {
    let code = code.split("#[cfg(test)]\nmod tests").next().unwrap();
    let mut found = Vec::new();
    for (index, line) in code.lines().enumerate() {
        let mut rest = line;
        while let Some(start) = rest.find(['"', '/']) {
            if rest[start..].starts_with("//") {
                break;
            }
            let after = &rest[start + 1..];
            if !rest[start..].starts_with('"') {
                rest = after;
                continue;
            }
            let mut escaped = false;
            let end = after.find(|c| {
                let ends = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                ends
            });
            // A literal of several lines: its first line is enough.
            let (text, next) = match end {
                Some(end) => (&after[..end], &after[end + 1..]),
                None => (after, ""),
            };
            found.push((index + 1, text.to_owned()));
            rest = next;
        }
    }
    found
}

/// Whether `text` reads as words: a capital first, a lowercase word on its own,
/// or two words in a row.
fn looks_like_text(text: &str) -> bool {
    let word = |word: &str| word.chars().filter(|c| c.is_alphabetic()).count() >= 2;
    text.trim_start().starts_with(char::is_uppercase) && word(text)
        || text.len() >= 2 && text.chars().all(char::is_lowercase)
        || text.split(' ').filter(|part| word(part)).count() >= 2
}

#[test]
fn the_window_has_no_text_of_its_own() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files: Vec<_> = std::fs::read_dir(src.join("app"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.push(src.join("views.rs"));
    let mut left = Vec::new();
    for file in files {
        let code = std::fs::read_to_string(&file).unwrap();
        let lines: Vec<_> = code.lines().collect();
        for (number, text) in literals(&code) {
            // Messages for developers, and names Apple gives to its keys.
            let context = lines[number.saturating_sub(3)..number].join("\n");
            let internal = ["expect(", "eprintln!", "unreachable!", "MONIRUST_DEBUG"]
                .iter()
                .any(|call| context.contains(call));
            let apple = text.starts_with("NS") || text.starts_with("CF") || text.starts_with("Sec");
            // The call can be on the line above its argument.
            let above = lines[number.saturating_sub(2)];
            let call = if above.ends_with('(') {
                above
            } else {
                lines[number - 1]
            };
            let known = NOT_TRANSLATED.contains(&text.as_str())
                || IDENTIFIERS.contains(&text.as_str()) && !shows_text(call);
            if looks_like_text(&text) && !internal && !apple && !known {
                left.push(format!("{}:{number}: {text}", file.display()));
            }
        }
    }
    assert!(
        left.is_empty(),
        "add these to texts.rs:\n{}",
        left.join("\n")
    );
}

#[test]
fn a_text_left_in_the_code_is_found() {
    for text in [
        "Quit",
        "Search the Web",
        "some processes left",
        "Ayuda",
        "quit",
        "atrás",
    ] {
        assert!(looks_like_text(text), "{text}");
    }
    for text in ["", "s", "xmark.octagon", "{} {}", "/usr/bin/curl", "—"] {
        assert!(!looks_like_text(text), "{text}");
    }
    let code =
        "a(\"One\"); // \"no\"\nb(\"Two \\\" 2\", \"Three\");\n#[cfg(test)]\nmod tests { \"no\" }";
    let found: Vec<_> = literals(code).into_iter().map(|(_, text)| text).collect();
    assert_eq!(found, ["One", "Two \\\" 2", "Three"]);
}

#[test]
fn the_bundle_declares_the_languages_we_have() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/Info.plist");
    let script = std::fs::read_to_string(script).unwrap();
    let list = script
        .split("<key>CFBundleLocalizations</key>")
        .nth(1)
        .and_then(|rest| rest.split("</array>").next())
        .expect("CFBundleLocalizations");
    let declared: Vec<_> = list
        .split("<string>")
        .skip(1)
        .map(|item| item.split('<').next().unwrap())
        .collect();
    let ours: Vec<_> = monirust::lang::Lang::ALL
        .iter()
        .map(|lang| lang.code())
        .collect();
    assert_eq!(declared, ours);
}
