//! Tells the apps that are open from those of which macOS only runs widgets or
//! other extensions. It goes by the paths already read, never by the disk.

use crate::group::{is_system_path, user_facing_bundle};

/// Whether only extensions of the app at `bundle` are running, given the
/// executable of each of its processes: at least one runs from an `.appex`
/// inside the bundle, and every other one does too or is a service of macOS
/// working for it. A process whose file is not known may be the app itself.
pub fn only_extensions<'a>(bundle: &str, paths: impl Iterator<Item = Option<&'a str>>) -> bool {
    let mut found = false;
    for path in paths {
        match path {
            Some(path) if is_extension(bundle, path) => found = true,
            Some(path) if is_service(path) => {}
            _ => return false,
        }
    }
    found
}

fn is_extension(bundle: &str, path: &str) -> bool {
    path.strip_prefix(bundle)
        .is_some_and(|inside| inside.starts_with('/') && inside.contains(".appex/"))
}

/// Apple's own apps are under `/System/` too, and the rest of the disk can be
/// reached from there.
fn is_service(path: &str) -> bool {
    is_system_path(path)
        && !path.starts_with("/System/Volumes/Data/")
        && user_facing_bundle(path).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAMPS: &str = "/Applications/Lamps.app";
    const WIDGET: &str =
        "/Applications/Lamps.app/Contents/PlugIns/LampsWidget.appex/Contents/MacOS/LampsWidget";
    const SERVICE: &str =
        "/System/Library/Frameworks/WebKit.framework/XPCServices/Web.xpc/Contents/MacOS/Web";

    fn only(bundle: &str, paths: &[&str]) -> bool {
        only_extensions(bundle, paths.iter().map(|&path| Some(path)))
    }

    #[test]
    fn extensions_and_the_services_working_for_them_are_not_the_app() {
        let shares = "/Applications/Lamps.app/Contents/Extensions/Share.appex/Contents/MacOS/Share";
        let inside = "/Applications/Lamps.app/Contents/PlugIns/LampsWidget.appex/Contents/XPCServices/Sync.xpc/Contents/MacOS/Sync";
        assert!(only(LAMPS, &[WIDGET]));
        assert!(only(LAMPS, &[SERVICE, WIDGET, shares, inside]));
        assert!(only(LAMPS, &[WIDGET, "/usr/libexec/lampd"]));
    }

    #[test]
    fn anything_else_is_the_app_running() {
        for other in [
            "/Applications/Lamps.app/Contents/MacOS/Lamps",
            "/Applications/Lamps.app/Contents/XPCServices/Sync.xpc/Contents/MacOS/Sync",
            "/Applications/Lamps.app/Contents/Library/LoginItems/Lamps Helper.app/Contents/MacOS/Lamps Helper",
            // An extension, but of another bundle.
            "/Applications/Lamps.app.old/Share.appex/Contents/MacOS/Share",
            "/opt/tools/bin/lamps-sync",
            "/bin/zsh",
            "/System/Volumes/Data/opt/tools/bin/lamps-sync",
        ] {
            assert!(!only(LAMPS, &[WIDGET, other]), "{other}");
            assert!(!only(LAMPS, &[other, WIDGET]), "{other}");
        }
        let unknown = [Some(WIDGET), None];
        assert!(!only_extensions(LAMPS, unknown.into_iter()));
    }

    #[test]
    fn a_service_alone_is_no_extension() {
        assert!(!only(LAMPS, &[SERVICE]));
        assert!(!only(LAMPS, &[]));
    }

    /// Apple's apps are inside a folder of macOS, and so is Finder.
    #[test]
    fn an_app_of_apple_is_no_service() {
        for bundle in [
            "/System/Applications/Lamps.app",
            "/System/Volumes/Preboot/Cryptexes/App/System/Applications/Lamps.app",
            "/System/Library/CoreServices/Finder.app",
        ] {
            let widget = format!("{bundle}/Contents/PlugIns/Lamps.appex/Contents/MacOS/Lamps");
            let main = format!("{bundle}/Contents/MacOS/Lamps");
            assert!(only(bundle, &[&widget, SERVICE]), "{bundle}");
            assert!(!only(bundle, &[&widget, &main]), "{bundle}");
        }
    }
}
