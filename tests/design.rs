//! Keeps the design documents short, and their index complete.

#![allow(clippy::disallowed_methods, reason = "it reads the repository")]

use std::fs;
use std::path::{Path, PathBuf};

const INDEX: &str = "DESIGN.md";
const TOPICS: &str = "docs/design";
/// Longest text of the index and longest topic file, in characters. The table
/// of the index does not count: it grows with every source file.
const INDEX_LIMIT: usize = 3_000;
const TOPIC_LIMIT: usize = 8_000;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Files under `folder` with this extension, relative to the repository.
fn files(folder: &str, extension: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![PathBuf::from(folder)];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(root().join(&folder)).expect("a folder of the repository") {
            let entry = entry.expect("an entry of the folder");
            let path = folder.join(entry.file_name());
            if entry.file_type().expect("its type").is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|found| found == extension) {
                found.push(path.to_str().expect("a UTF-8 path").to_owned());
            }
        }
    }
    found.sort();
    found
}

/// What is between each `open` and the next `close` in the rows of the table.
fn in_table<'a>(index: &'a str, open: &str, close: char) -> Vec<&'a str> {
    index
        .lines()
        .filter(|line| line.starts_with('|'))
        .flat_map(|line| line.split(open).skip(1))
        .filter_map(|rest| rest.split_once(close))
        .map(|(inside, _)| inside)
        .collect()
}

/// The paths of the table: each is between two backticks.
fn listed(index: &str) -> Vec<&str> {
    index
        .lines()
        .filter(|line| line.starts_with('|'))
        .flat_map(|line| line.split('`').skip(1).step_by(2))
        .collect()
}

#[test]
fn design_documents_are_short_and_the_index_is_complete() {
    let read = |path: &str| fs::read_to_string(root().join(path)).expect(path);
    let index = read(INDEX);
    let topics = files(TOPICS, "md");
    let paths = listed(&index);
    let links = in_table(&index, "](", ')');
    let mut problems = Vec::new();

    let length: usize = index
        .lines()
        .filter(|line| !line.starts_with('|'))
        .map(|line| line.chars().count() + 1)
        .sum();
    if length > INDEX_LIMIT {
        problems.push(format!(
            "{INDEX} has {length} characters outside its table, over {INDEX_LIMIT}: move what only \
             some changes need to a topic file; do not drop a rule or a reason"
        ));
    }
    for topic in &topics {
        let length = read(topic).chars().count();
        if length > TOPIC_LIMIT {
            problems.push(format!(
                "{topic} has {length} characters, over {TOPIC_LIMIT}: remove what only repeats \
                 the code, or split the topic in two; do not drop a rule or a reason"
            ));
        }
        if !links.contains(&topic.as_str()) {
            problems.push(format!(
                "{topic} is not in the table of {INDEX}: add its row"
            ));
        }
    }
    for path in paths.iter().chain(&links) {
        if !root().join(path).exists() {
            problems.push(format!(
                "{path} is in the table of {INDEX} but does not exist: correct or remove it"
            ));
        }
    }
    for source in files("src", "rs") {
        let covered = paths
            .iter()
            .any(|path| source == *path || (path.ends_with('/') && source.starts_with(path)));
        if !covered {
            problems.push(format!(
                "{source} is not in the table of {INDEX}: add it to the row of the topic that \
                 its changes should follow, or to the last row if there is none"
            ));
        }
    }
    assert!(problems.is_empty(), "\n- {}", problems.join("\n- "));
}
