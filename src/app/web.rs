//! Searching the web for a process or app by name, in the default browser.
//!
//! Only an app's or an executable's name is sent, never a path, an argument or
//! the script a process row is named after, which can be private. Nothing
//! leaves the machine until the user invokes the command.

use std::fmt::Write;

use monirust::group::Kind;
use monirust::texts;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};

use super::controller::{Controller, State};
use super::rows::Row;

/// Google search URL for the quoted `name` followed by `macOS process`.
pub fn search_url(name: &str) -> String {
    let query = format!("\"{name}\" macOS process");
    let mut url = String::from("https://www.google.com/search?q=");
    for byte in query.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            url.push(byte as char);
        } else {
            let _ = write!(url, "%{byte:02X}");
        }
    }
    url
}

/// Menu label for searching `name`.
pub fn title(name: &str) -> String {
    texts::search_web_for(name)
}

/// The name to search for: the file's of an app, even when the row shows the
/// one Finder gives it, and the executable's of a process, even when the row
/// shows the script it runs. None for a project and for the macOS group, which
/// is no app to search for.
pub fn row_name(controller: &Controller, row: Row) -> Option<String> {
    name_in(&controller.state(), row)
}

fn name_in(state: &State, row: Row) -> Option<String> {
    match row {
        Row::Group(id) => state
            .monitor
            .group(id)
            .filter(|group| group.kind() != Kind::System)
            .map(|group| group.name.to_string()),
        // It is no app to search for.
        Row::Extensions => None,
        // The name of a project or a container is private: it is never sent.
        Row::Project(_) | Row::Stack(_) | Row::Container(_) | Row::Machine(_) => None,
        Row::Process(pid) | Row::Holder(pid) => state
            .monitor
            .process(pid)
            .map(|process| process.web_search_name().to_owned()),
    }
}

/// Opens a web search for `name` in the default browser.
pub fn open_name(name: &str) {
    let Some(url) = NSURL::URLWithString(&NSString::from_str(&search_url(name))) else {
        return;
    };
    NSWorkspace::sharedWorkspace().openURL(&url);
}

/// Opens a web search for `row` in the default browser.
pub fn open_row(controller: &Controller, row: Row) {
    if let Some(name) = row_name(controller, row) {
        open_name(&name);
    }
}

/// Opens a web search for the selected or right-clicked row.
pub fn open_target(controller: &Controller) {
    if let Some(row) = controller.target_row() {
        open_row(controller, row);
    }
}

#[cfg(test)]
mod tests {
    use monirust::containers::{Compose, Entry, Reading};

    use super::*;

    #[test]
    fn query_is_the_quoted_name_and_macos_process() {
        assert_eq!(
            search_url("Safari"),
            "https://www.google.com/search?q=%22Safari%22%20macOS%20process"
        );
    }

    #[test]
    fn spaces_quotes_and_non_ascii_are_percent_encoded() {
        assert_eq!(
            search_url("Brave Browser Helper"),
            "https://www.google.com/search?q=%22Brave%20Browser%20Helper%22%20macOS%20process"
        );
        assert_eq!(
            search_url("say \"hi\""),
            "https://www.google.com/search?q=%22say%20%22hi%22%22%20macOS%20process"
        );
        assert_eq!(
            search_url("Éclair"),
            "https://www.google.com/search?q=%22%C3%89clair%22%20macOS%20process"
        );
        assert_eq!(
            search_url("日本語"),
            "https://www.google.com/search?q=%22%E6%97%A5%E6%9C%AC%E8%AA%9E%22%20macOS%20process"
        );
    }

    #[test]
    fn url_delimiters_and_other_reserved_characters_are_encoded() {
        assert_eq!(
            search_url("a&b?c#d+e%f"),
            "https://www.google.com/search?q=%22a%26b%3Fc%23d%2Be%25f%22%20macOS%20process"
        );
    }

    /// Their names are private: they never reach the browser.
    #[test]
    fn a_container_or_its_project_is_never_searched_for() {
        let mut state = State::new();
        state.containers.update(Some(vec![Reading {
            id: format!("{:064x}", 1),
            name: "shop-db-1".to_owned(),
            image: "img".to_owned(),
            compose: Some(Compose {
                project: "shop".to_owned(),
                folder: None,
            }),
            service: Some("db".to_owned()),
            paused: false,
            started: None,
            usage: None,
        }]));
        let entries = state
            .containers
            .entries(Default::default(), &Default::default());
        let [Entry::Stack(stack)] = entries[..] else {
            panic!("{entries:?}");
        };
        let container = state.containers.members(stack)[0].id;
        assert_eq!(name_in(&state, Row::Stack(stack)), None);
        assert_eq!(name_in(&state, Row::Container(container)), None);
        assert_eq!(name_in(&state, Row::Machine(1)), None);
        assert_eq!(name_in(&state, Row::Extensions), None);
    }

    #[test]
    fn title_names_the_row() {
        assert_eq!(title("Safari"), "Search the Web for “Safari”");
    }
}
