//! Curated, user-facing release notes.
//!
//! Each version's notes live in `release-notes/<version>.md` at the root of
//! the repository. The running version's file is embedded at compile time,
//! so a version without notes does not build.

/// Version this binary was built from.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Notes of this version. A missing `release-notes/<version>.md` is a
/// compile error, never an empty sheet at runtime.
pub const NOTES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/release-notes/",
    env!("CARGO_PKG_VERSION"),
    ".md"
));

/// One change from a version's notes: a short title and one sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub title: String,
    pub sentence: String,
}

/// Parses the curated notes: one Markdown list item per change, written
/// `- **Short title:** One sentence.` Continuation lines join the sentence;
/// blank lines and headings are skipped.
pub fn parse(source: &str) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for line in source.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("- ") {
            if let Some(item) = parse_item(rest) {
                items.push(item);
            }
        } else if !line.is_empty()
            && !line.starts_with('#')
            && let Some(item) = items.last_mut()
        {
            item.sentence.push(' ');
            item.sentence.push_str(line);
        }
    }
    items
}

fn parse_item(text: &str) -> Option<Item> {
    let rest = text.strip_prefix("**")?;
    let (title, sentence) = rest.split_once(":**")?;
    let title = title.trim();
    let sentence = sentence.trim();
    (!title.is_empty() && !sentence.is_empty()).then(|| Item {
        title: title.to_string(),
        sentence: sentence.to_string(),
    })
}

/// Plain text for the What's New sheet: each item's title on its own line
/// above its sentence, items apart by a blank line.
pub fn plain(items: &[Item]) -> String {
    items
        .iter()
        .map(|item| format!("{}\n{}", item.title, item.sentence))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Parses and formats notes for the What's New sheet.
pub fn render(source: &str) -> String {
    plain(&parse(source))
}

/// Whether to show the What's New sheet at launch, given the version stored
/// the last time the app ran (`None` on a first install or before versions
/// stored it), whether a previous install left its defaults keys, and the
/// running version. A first-ever install shows nothing; an upgrade from an
/// older version, including one that never stored its version, shows once.
pub fn should_show_on_launch(seen: Option<&str>, previous_install: bool, current: &str) -> bool {
    match seen {
        Some(seen) => is_newer(current, seen),
        None => previous_install,
    }
}

/// Whether to store `current` as the last version that ran. Only a missing
/// or newer version is recorded, so running an older build after a newer one
/// does not overwrite it and show the newer notes a second time.
pub fn should_record_seen(seen: Option<&str>, current: &str) -> bool {
    seen.is_none_or(|seen| is_newer(current, seen))
}

/// Whether `current` is a later version than `seen`. Compares the dotted
/// numbers of the core version, so `0.10.0` is later than `0.9.0`.
pub fn is_newer(current: &str, seen: &str) -> bool {
    match (version_parts(current), version_parts(seen)) {
        (Some(current), Some(seen)) => current > seen,
        _ => current != seen,
    }
}

fn version_parts(version: &str) -> Option<[u64; 3]> {
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some([major, minor, patch])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_title_and_sentence_items() {
        let source = "- **One row per app:** Helpers are added up.\n\
                      - **Find anything:** Press ⌘F to filter.\n";
        assert_eq!(
            parse(source),
            vec![
                Item {
                    title: "One row per app".into(),
                    sentence: "Helpers are added up.".into(),
                },
                Item {
                    title: "Find anything".into(),
                    sentence: "Press ⌘F to filter.".into(),
                },
            ]
        );
    }

    #[test]
    fn joins_wrapped_lines_and_ignores_headings() {
        let source =
            "## monirust 0.2.0\n\n- **What's New:** See what changed\n  after an update.\n";
        assert_eq!(
            parse(source),
            vec![Item {
                title: "What's New".into(),
                sentence: "See what changed after an update.".into(),
            }]
        );
    }

    #[test]
    fn ignores_lines_that_are_not_items() {
        let source = "- not a title\n\nA stray paragraph.\n- **Title:** Sentence.\n";
        assert_eq!(
            parse(source),
            vec![Item {
                title: "Title".into(),
                sentence: "Sentence.".into(),
            }]
        );
    }

    #[test]
    fn plain_text_puts_each_title_above_its_sentence() {
        let items = parse(
            "- **One:** First sentence.\n\
             - **Two:** Second sentence.\n",
        );
        assert_eq!(
            plain(&items),
            "One\nFirst sentence.\n\nTwo\nSecond sentence."
        );
    }

    #[test]
    fn first_install_shows_nothing() {
        assert!(!should_show_on_launch(None, false, "0.2.0"));
    }

    #[test]
    fn upgrade_from_a_version_without_the_key_shows_the_sheet() {
        assert!(should_show_on_launch(None, true, "0.2.0"));
    }

    #[test]
    fn an_update_shows_once() {
        assert!(should_show_on_launch(Some("0.1.0"), false, "0.2.0"));
        assert!(should_show_on_launch(Some("0.1.0"), true, "0.2.0"));
        assert!(!should_show_on_launch(Some("0.2.0"), false, "0.2.0"));
        assert!(!should_show_on_launch(Some("0.2.0"), true, "0.2.0"));
    }

    #[test]
    fn every_combination_of_seen_and_previous_install() {
        let cases = [
            (None, false, false),
            (None, true, true),
            (Some("0.1.0"), false, true),
            (Some("0.1.0"), true, true),
            (Some("0.2.0"), false, false),
            (Some("0.2.0"), true, false),
            (Some("0.3.0"), false, false),
            (Some("0.3.0"), true, false),
        ];
        for (seen, previous_install, expected) in cases {
            assert_eq!(
                should_show_on_launch(seen, previous_install, "0.2.0"),
                expected,
                "seen={seen:?}, previous_install={previous_install}"
            );
        }
    }

    #[test]
    fn skipping_versions_shows_the_installed_version() {
        assert!(should_show_on_launch(Some("0.1.0"), false, "0.4.0"));
    }

    #[test]
    fn a_downgrade_does_not_show() {
        assert!(!should_show_on_launch(Some("0.2.0"), false, "0.1.0"));
        assert!(!should_show_on_launch(Some("0.2.0"), true, "0.1.0"));
    }

    #[test]
    fn records_the_version_when_missing_or_newer() {
        assert!(should_record_seen(None, "0.2.0"));
        assert!(should_record_seen(Some("0.1.0"), "0.2.0"));
    }

    #[test]
    fn a_downgrade_does_not_overwrite_the_stored_version() {
        assert!(!should_record_seen(Some("0.3.0"), "0.2.0"));
        assert!(!should_record_seen(Some("0.2.0"), "0.2.0"));
        let mut stored: Option<String> = Some("0.3.0".into());
        let mut shown = Vec::new();
        for current in ["0.2.0", "0.3.0"] {
            let seen = stored.clone();
            shown.push(should_show_on_launch(seen.as_deref(), false, current));
            if should_record_seen(seen.as_deref(), current) {
                stored = Some(current.to_string());
            }
        }
        assert_eq!(shown, vec![false, false]);
        assert_eq!(stored.as_deref(), Some("0.3.0"));
    }

    #[test]
    fn an_upgrade_store_means_the_next_launch_does_not_show_again() {
        let mut stored: Option<String> = None;
        let mut shown = Vec::new();
        for _ in 0..2 {
            let seen = stored.clone();
            shown.push(should_show_on_launch(seen.as_deref(), true, "0.2.0"));
            if should_record_seen(seen.as_deref(), "0.2.0") {
                stored = Some("0.2.0".to_string());
            }
        }
        assert_eq!(shown, vec![true, false]);
        assert_eq!(stored.as_deref(), Some("0.2.0"));
    }

    #[test]
    fn versions_compare_by_number_not_by_string() {
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(is_newer("1.0.0-alpha", "0.9.9"));
        assert!(!is_newer("0.9.0", "0.10.0"));
        assert!(!is_newer("0.2.0", "0.2.0"));
    }

    #[test]
    fn notes_of_the_running_version_are_present_and_well_formed() {
        assert_well_formed(NOTES, &format!("release-notes/{VERSION}.md"));
    }

    #[test]
    fn every_notes_file_is_well_formed() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("release-notes");
        let mut versions = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if path.extension().and_then(|ext| ext.to_str()) != Some("md") || name == "README.md" {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            assert_well_formed(&source, name);
            versions.push(name.to_string());
        }
        // The first release and the release that ships the What's New sheet.
        assert!(versions.contains(&"0.1.0.md".to_string()));
        assert!(versions.contains(&"0.2.0.md".to_string()));
    }

    fn assert_well_formed(source: &str, name: &str) {
        let items = parse(source);
        assert!(
            !items.is_empty(),
            "{name} has no items: write `- **Title:** Sentence.`"
        );
        for item in &items {
            assert!(!item.title.is_empty());
            assert!(!item.sentence.is_empty());
            assert!(
                item.sentence.ends_with('.')
                    || item.sentence.ends_with('!')
                    || item.sentence.ends_with('?')
            );
        }
    }
}
