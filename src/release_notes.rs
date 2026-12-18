//! Curated, user-facing release notes and generic Markdown release bodies.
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

/// One change from a version's curated notes: a short title and one sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub title: String,
    pub sentence: String,
}

/// A styled piece of text inside a release-notes block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub link: Option<String>,
}

/// One display block of release notes, from either the curated format or
/// a generic Markdown release body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// A `#` or `##` section label.
    Heading(String),
    /// A list entry. Curated notes and `- **Title:** Sentence.` lines carry
    /// a title shown above the body; auto-generated bullets have none.
    Item {
        title: Option<String>,
        body: Vec<Span>,
    },
    /// A standalone paragraph or closing line, such as a link.
    Paragraph(Vec<Span>),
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

/// Parses notes in either the curated format or a generic Markdown release
/// body into display blocks:
///
/// - `- **Title:** Sentence.` becomes an item with a title and body.
/// - `#`/`##` headings become section labels.
/// - `*`/`-` bullets keep inline `**bold**`, `[text](url)` and bare URLs.
/// - Auto-generated GitHub fragments (`by @user in <url>`) are dropped.
/// - `**Full Changelog**: <url>` becomes a "Full Changelog" link.
pub fn blocks(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph = String::new();
    let mut bullet: Option<String> = None;

    fn flush_paragraph(blocks: &mut Vec<Block>, paragraph: &mut String) {
        let text = paragraph.trim();
        if !text.is_empty() {
            if let Some((label, url)) = full_changelog(text) {
                blocks.push(Block::Paragraph(vec![Span {
                    text: label,
                    bold: true,
                    link: Some(url),
                }]));
            } else {
                blocks.push(Block::Paragraph(parse_inline(text)));
            }
        }
        paragraph.clear();
    }

    fn flush_bullet(blocks: &mut Vec<Block>, bullet: &mut Option<String>) {
        let Some(raw) = bullet.take() else {
            return;
        };
        let cleaned = clean_generated_bullet(raw.trim());
        let text = cleaned.trim();
        if text.is_empty() {
            return;
        }
        if let Some(item) = parse_item(text) {
            blocks.push(Block::Item {
                title: Some(item.title),
                body: parse_inline(&item.sentence),
            });
        } else {
            blocks.push(Block::Item {
                title: None,
                body: parse_inline(text),
            });
        }
    }

    for line in source.lines() {
        let line = line.trim();
        if line.is_empty() {
            flush_paragraph(&mut blocks, &mut paragraph);
            flush_bullet(&mut blocks, &mut bullet);
        } else if let Some(heading) = heading_text(line) {
            flush_paragraph(&mut blocks, &mut paragraph);
            flush_bullet(&mut blocks, &mut bullet);
            let heading = parse_inline(heading)
                .into_iter()
                .map(|span| span.text)
                .collect::<String>();
            if !heading.is_empty() {
                blocks.push(Block::Heading(heading));
            }
        } else if let Some(rest) = bullet_text(line) {
            flush_paragraph(&mut blocks, &mut paragraph);
            flush_bullet(&mut blocks, &mut bullet);
            bullet = Some(rest.to_string());
        } else if let Some(current) = bullet.as_mut() {
            current.push(' ');
            current.push_str(line);
        } else {
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(line);
        }
    }
    flush_paragraph(&mut blocks, &mut paragraph);
    flush_bullet(&mut blocks, &mut bullet);
    blocks
}

fn heading_text(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches('#');
    let hashes = line.len() - rest.len();
    ((1..=6).contains(&hashes) && rest.starts_with(' ')).then(|| rest.trim())
}

fn bullet_text(line: &str) -> Option<&str> {
    line.strip_prefix("* ").or_else(|| line.strip_prefix("- "))
}

fn full_changelog(text: &str) -> Option<(String, String)> {
    let rest = text
        .strip_prefix("**Full Changelog**:")
        .or_else(|| text.strip_prefix("Full Changelog:"))?;
    let url = rest.trim();
    is_bare_url(url).then(|| ("Full Changelog".to_string(), url.to_string()))
}

/// Drops the "by @user in <url>" suffix GitHub adds to generated notes,
/// and the "in <url>" suffix of "New Contributors" lines.
fn clean_generated_bullet(text: &str) -> String {
    if let Some(index) = text.rfind(" by @") {
        let after = &text[index + 4..];
        if let Some((author, url)) = after.split_once(" in ")
            && !author.is_empty()
            && is_bare_url(url)
        {
            return text[..index].trim().to_string();
        }
    }
    if text.starts_with('@')
        && let Some(index) = text.rfind(" in ")
        && is_bare_url(&text[index + 4..])
    {
        return text[..index].trim().to_string();
    }
    text.to_string()
}

fn is_bare_url(text: &str) -> bool {
    (text.starts_with("http://") || text.starts_with("https://"))
        && !text.chars().any(char::is_whitespace)
}

fn parse_inline(text: &str) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut plain = String::new();
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        if let Some(after) = rest.strip_prefix("**") {
            if let Some(end) = after.find("**") {
                let bold = &after[..end];
                if !bold.is_empty() {
                    flush_plain(&mut spans, &mut plain);
                    push_span(
                        &mut spans,
                        Span {
                            text: bold.to_string(),
                            bold: true,
                            link: None,
                        },
                    );
                    index += 2 + end + 2;
                    continue;
                }
            }
            plain.push_str("**");
            index += 2;
            continue;
        }
        if rest.starts_with('[') {
            if let Some((label, url, consumed)) = inline_link(rest) {
                flush_plain(&mut spans, &mut plain);
                push_span(
                    &mut spans,
                    Span {
                        text: label,
                        bold: false,
                        link: Some(url),
                    },
                );
                index += consumed;
                continue;
            }
            plain.push('[');
            index += 1;
            continue;
        }
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let raw_len = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let raw = &rest[..raw_len];
            let url = raw.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}']);
            if !url.is_empty() {
                flush_plain(&mut spans, &mut plain);
                push_span(
                    &mut spans,
                    Span {
                        text: url.to_string(),
                        bold: false,
                        link: Some(url.to_string()),
                    },
                );
                index += url.len();
                continue;
            }
        }
        let ch = rest.chars().next().expect("index is on a char boundary");
        plain.push(ch);
        index += ch.len_utf8();
    }
    flush_plain(&mut spans, &mut plain);
    spans
}

fn inline_link(text: &str) -> Option<(String, String, usize)> {
    let close_label = text.find(']')?;
    let after = text.get(close_label + 1..)?;
    let rest = after.strip_prefix('(')?;
    let close_url = rest.find(')')?;
    let label = &text[1..close_label];
    let url = rest[..close_url].trim();
    if label.is_empty() || !is_bare_url(url) {
        return None;
    }
    let consumed = close_label + close_url + 3;
    Some((label.to_string(), url.to_string(), consumed))
}

fn flush_plain(spans: &mut Vec<Span>, plain: &mut String) {
    if !plain.is_empty() {
        push_span(
            spans,
            Span {
                text: std::mem::take(plain),
                bold: false,
                link: None,
            },
        );
    }
}

fn push_span(spans: &mut Vec<Span>, span: Span) {
    if let Some(last) = spans.last_mut()
        && last.bold == span.bold
        && last.link == span.link
    {
        last.text.push_str(&span.text);
    } else {
        spans.push(span);
    }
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

    fn span(text: &str, bold: bool, link: Option<&str>) -> Span {
        Span {
            text: text.to_string(),
            bold,
            link: link.map(str::to_string),
        }
    }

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
    fn blocks_render_curated_notes_as_titled_items() {
        let source = "- **One row per app:** Helpers are added up.\n\
                      - **Find anything:** Press ⌘F to filter.\n";
        assert_eq!(
            blocks(source),
            vec![
                Block::Item {
                    title: Some("One row per app".into()),
                    body: vec![span("Helpers are added up.", false, None)],
                },
                Block::Item {
                    title: Some("Find anything".into()),
                    body: vec![span("Press ⌘F to filter.", false, None)],
                },
            ]
        );
    }

    #[test]
    fn blocks_render_generated_github_release_bodies_as_a_clean_list() {
        let source = "## What's Changed\n\
                      * Keep expanded groups expanded after a search hides them by @alberba in https://github.com/alberba/monirust/pull/7\n\
                      * Install with a single command by @alberba in https://github.com/alberba/monirust/pull/9\n\
                      \n\
                      ## New Contributors\n\
                      * @alberba made their first contribution in https://github.com/alberba/monirust/pull/7\n\
                      \n\
                      **Full Changelog**: https://github.com/alberba/monirust/commits/v0.1.0\n";
        assert_eq!(
            blocks(source),
            vec![
                Block::Heading("What's Changed".into()),
                Block::Item {
                    title: None,
                    body: vec![span(
                        "Keep expanded groups expanded after a search hides them",
                        false,
                        None
                    )],
                },
                Block::Item {
                    title: None,
                    body: vec![span("Install with a single command", false, None)],
                },
                Block::Heading("New Contributors".into()),
                Block::Item {
                    title: None,
                    body: vec![span("@alberba made their first contribution", false, None)],
                },
                Block::Paragraph(vec![span(
                    "Full Changelog",
                    true,
                    Some("https://github.com/alberba/monirust/commits/v0.1.0")
                )]),
            ]
        );
    }

    #[test]
    fn inline_markdown_keeps_bold_links_and_bare_urls() {
        let source = "Read **the notes** at [monirust](https://example.com/notes) or https://example.com/raw.\n";
        assert_eq!(
            blocks(source),
            vec![Block::Paragraph(vec![
                span("Read ", false, None),
                span("the notes", true, None),
                span(" at ", false, None),
                span("monirust", false, Some("https://example.com/notes")),
                span(" or ", false, None),
                span(
                    "https://example.com/raw",
                    false,
                    Some("https://example.com/raw")
                ),
                span(".", false, None),
            ])]
        );
    }

    #[test]
    fn generic_bullets_keep_inline_formatting_and_wrap_continuations() {
        let source =
            "* Improved **speed** on [many cores](https://example.com)\n  and fewer refreshes.\n";
        assert_eq!(
            blocks(source),
            vec![Block::Item {
                title: None,
                body: vec![
                    span("Improved ", false, None),
                    span("speed", true, None),
                    span(" on ", false, None),
                    span("many cores", false, Some("https://example.com")),
                    span(" and fewer refreshes.", false, None),
                ],
            }]
        );
    }

    #[test]
    fn links_inside_generated_bullets_that_are_not_by_line_fragments_stay_visible() {
        let source = "* See details in https://example.com/releases\n";
        assert_eq!(
            blocks(source),
            vec![Block::Item {
                title: None,
                body: vec![
                    span("See details in ", false, None),
                    span(
                        "https://example.com/releases",
                        false,
                        Some("https://example.com/releases")
                    ),
                ],
            }]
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
