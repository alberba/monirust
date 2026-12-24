//! Names a process after what it runs, when its executable says little.
//!
//! From its arguments, three kinds of executable get a better name: one whose
//! file name is only a version (the program's own `argv[0]` names it), an
//! interpreter (its script names it) and one started in a known way: a
//! Chromium-style child (`--type=` tells its role) or a tool that a browser
//! runs for an extension.
//!
//! Without them, three more: an app's executable named after a release channel
//! ([`channel_app`]), an app extension with a generic name ([`Extensions`]) and
//! an app's second process of the same executable ([`helper_name`]).
//!
//! Arguments can hold passwords and tokens, so nothing here copies one as it
//! is. A name is built only from:
//! - the file name of `argv[0]`, for a version-named executable;
//! - the file name of a script that is the very first argument;
//! - a tool and one of its subcommands, both in the list below;
//! - our own words for known `--type=` and `--utility-sub-type=` values, and
//!   for the first argument a browser gives to a native messaging host.
//!
//! Options are never interpreted. After one, telling the script from the
//! option's value or from inline code takes the exact grammar of each version
//! of each interpreter, and one mistake there shows an argument. So
//! `python -u app.py` stays `python`, like anything else in doubt.

use std::collections::HashMap;
use std::path::Path;

use crate::{group, known, project};

/// Longest script name shown; anything longer is unlikely to be a name.
const MAX_LENGTH: usize = 64;

/// Command-line tools, each with the subcommands shown after it, as in
/// `playwright test`. Any other word could be anything the user typed.
const TOOLS: [(&str, &[&str]); 37] = [
    (
        "astro",
        &["add", "build", "check", "dev", "preview", "sync"],
    ),
    ("bundle", &["exec", "install"]),
    ("corepack", &[]),
    ("cypress", &["info", "run"]),
    ("django-admin", &["check", "migrate", "runserver", "test"]),
    (
        "drizzle-kit",
        &["check", "export", "generate", "migrate", "studio"],
    ),
    ("esbuild", &[]),
    ("eslint", &[]),
    ("expo", &["export", "install", "start"]),
    ("fastapi", &["deploy", "dev", "run"]),
    ("flask", &["run"]),
    ("gunicorn", &[]),
    ("jest", &[]),
    ("lerna", &["exec", "publish", "run", "watch"]),
    ("netlify", &["build", "deploy", "dev", "serve"]),
    ("next", &["build", "dev", "info", "lint", "start"]),
    (
        "npm",
        &["ci", "exec", "install", "publish", "run", "start", "test"],
    ),
    ("npx", &[]),
    (
        "nuxt",
        &["build", "dev", "generate", "info", "preview", "typecheck"],
    ),
    ("nx", &["run", "watch"]),
    ("pip", &["check", "install"]),
    (
        "playwright",
        &["codegen", "install", "run-server", "show-report", "test"],
    ),
    (
        "pnpm",
        &[
            "add", "dlx", "exec", "install", "publish", "run", "start", "test",
        ],
    ),
    ("prettier", &[]),
    ("prisma", &["format", "generate", "migrate", "studio"]),
    ("pytest", &[]),
    ("rails", &["generate", "server", "test"]),
    ("rake", &[]),
    ("storybook", &["build", "dev"]),
    ("tsc", &[]),
    ("tsx", &["watch"]),
    ("turbo", &["run", "watch"]),
    ("uvicorn", &[]),
    ("vite", &["build", "dev", "preview", "serve"]),
    ("vitest", &["bench", "run", "watch"]),
    ("wrangler", &["deploy", "dev"]),
    (
        "yarn",
        &[
            "add", "dlx", "exec", "install", "publish", "run", "start", "test",
        ],
    ),
];

/// The name to show for a process instead of `executable`, its file name;
/// `None` when that name is already the best one that is safe to show.
pub fn display_name(executable: &str, argv0: &str, args: &[String]) -> Option<String> {
    let own = is_version(executable)
        .then(|| program_name(argv0))
        .flatten();
    let program = own.unwrap_or(executable);
    let name = if is_interpreter(program) {
        script_name(program, args).filter(|_| names_interpreter(argv0))
    } else {
        with_roles(program, &roles(args))
    };
    name.or_else(|| own.map(str::to_owned))
        .filter(|name| name != executable)
}

/// Whether `executable` runs scripts, so its arguments are worth reading.
pub fn is_interpreter(executable: &str) -> bool {
    // Homebrew's and Apple's Python run as `Python`. bun and deno are left
    // out: their first argument can be a subcommand or a task, and with
    // `BUN_OPTIONS="--print …"` bun runs that code and not the file.
    matches!(
        without_version(executable),
        "node" | "python" | "Python" | "ruby" | "perl" | "sh" | "bash" | "zsh"
    )
}

/// Whether `executable` is a command shell, which starts whatever the user
/// types in it.
pub fn is_shell(executable: &str) -> bool {
    matches!(
        without_version(executable),
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ksh"
            | "csh"
            | "tcsh"
            | "fish"
            | "nu"
            | "pwsh"
            | "elvish"
            | "xonsh"
    )
}

/// Whether `argv[0]` still names an interpreter, as `-bash` or a path to
/// `python3` do. A program that writes a title over it can leave only pieces
/// of its arguments behind.
fn names_interpreter(argv0: &str) -> bool {
    !is_title(argv0)
        && file_name(argv0)
            .is_some_and(|name| is_interpreter(name.strip_prefix('-').unwrap_or(name)))
}

/// `python3.12` and `perl5.34` carry their version.
fn without_version(executable: &str) -> &str {
    executable.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')
}

/// Whether a file name is only a version, such as `2.1.357` or `v1.2.0-rc.1`.
fn is_version(name: &str) -> bool {
    let name = name.strip_prefix('v').unwrap_or(name);
    let numbers = name.split(['-', '+']).next().unwrap_or(name);
    numbers.contains('.')
        && numbers
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The program `argv[0]` names. Programs can write anything there, so it only
/// counts as a whole: a plain word, or an absolute path to one.
fn program_name(argv0: &str) -> Option<&str> {
    let name = if argv0.starts_with('/') && !is_title(argv0) {
        file_name(argv0)?
    } else {
        argv0
    };
    let plain = name.len() <= MAX_LENGTH
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+'));
    plain.then_some(name)
}

/// Whether a program wrote free text over its `argv[0]`.
fn is_title(argv0: &str) -> bool {
    argv0.contains(|c: char| c.is_whitespace() || c.is_control())
}

fn file_name(path: &str) -> Option<&str> {
    // An `=` or `://` means an assignment or an address, not a path. A
    // process that rewrites its title can leave its environment where its
    // arguments were, which looks like `TOKEN=…`.
    if path.contains('=') || path.contains("://") || path.starts_with("/dev/") {
        return None;
    }
    path.rsplit('/').next().filter(|name| !name.is_empty())
}

/// The script `program` runs: its first argument, or nothing.
fn script_name(program: &str, args: &[String]) -> Option<String> {
    let first = args.first()?;
    // `node inspect app.js` debugs a script.
    if first.starts_with(['-', '+']) || (program == "node" && first == "inspect") {
        return None;
    }
    script(first, args.get(1))
}

/// What a script is called: its file name, or the tool it is with the
/// subcommand in `next`.
fn script(path: &str, next: Option<&String>) -> Option<String> {
    let name = file_name(path)?;
    let plain = name.chars().count() <= MAX_LENGTH
        && !name.starts_with('-')
        && name.chars().any(char::is_alphanumeric)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | '@' | ' '));
    if !plain {
        return None;
    }
    Some(tool(name, next).unwrap_or_else(|| name.to_owned()))
}

/// The name of a known tool, with its subcommand if that is known too.
/// Packages install the same tool as `vite`, `vite.js` or `npm-cli.js`.
fn tool(name: &str, next: Option<&String>) -> Option<String> {
    let stem = [".js", ".mjs", ".cjs"]
        .iter()
        .find_map(|extension| name.strip_suffix(extension))
        .unwrap_or(name);
    let stem = stem.strip_suffix("-cli").unwrap_or(stem);
    let (tool, subcommands) = TOOLS.iter().find(|(tool, _)| *tool == stem)?;
    let subcommand = next.and_then(|next| subcommands.iter().find(|&&word| word == next));
    Some(match subcommand {
        Some(subcommand) => format!("{tool} {subcommand}"),
        None => (*tool).to_owned(),
    })
}

/// Whether an app's process can be one of several helpers that share an
/// executable, so its arguments are worth reading for a role. Chromium apps
/// call them `Acme Helper` or keep them among their frameworks, as Qt does
/// with `QtWebEngineProcess`.
pub fn is_app_helper(executable: &str, path: &str) -> bool {
    executable.contains("Helper") || path.contains(".app/Contents/Frameworks/")
}

/// The roles that say more than `Utility`, which adds nothing beside them.
const CLEAR_ROLES: [&str; 11] = [
    "GPU",
    "Renderer",
    "Network",
    "Storage",
    "Audio",
    "Video Capture",
    "Tracing",
    "Plugin",
    "Zygote",
    "Crash Handler",
    "Extension",
];

/// Our words for what `args` say the process does.
fn roles(args: &[String]) -> Vec<&'static str> {
    if is_native_host(args) {
        return vec!["Browser Extension"];
    }
    chromium_roles(args)
}

/// Whether a browser started the process to talk to one of its extensions. It
/// gives the address of the extension first; some tools put an option there.
fn is_native_host(args: &[String]) -> bool {
    args.first().is_some_and(|first| {
        first == "--chrome-native-host" || first.starts_with("chrome-extension://")
    })
}

/// Our words for what the Chromium-style options of a child say it does.
fn chromium_roles(args: &[String]) -> Vec<&'static str> {
    let value = |option: &str| args.iter().find_map(|arg| arg.strip_prefix(option));
    let role = match value("--type=") {
        Some("gpu-process") => "GPU",
        Some("renderer") => "Renderer",
        Some("utility") => match value("--utility-sub-type=") {
            Some("network.mojom.NetworkService") => "Network",
            Some("storage.mojom.StorageService") => "Storage",
            Some("audio.mojom.AudioService") => "Audio",
            Some("video_capture.mojom.VideoCaptureService") => "Video Capture",
            Some("tracing.mojom.TracingService") => "Tracing",
            _ => "Utility",
        },
        Some("ppapi") => "Plugin",
        Some("zygote") => "Zygote",
        Some("crashpad-handler") => "Crash Handler",
        _ => return Vec::new(),
    };
    let mut roles = vec![role];
    if role == "Renderer" && args.iter().any(|arg| arg == "--extension-process") {
        roles.push("Extension");
    }
    roles
}

/// `program` with the `roles` it does not say yet, in the parentheses it ends
/// in or in new ones; `None` when there is nothing to add.
fn with_roles(program: &str, roles: &[&str]) -> Option<String> {
    let open = program.strip_suffix(')');
    let inside = in_parentheses(program).map(|(_, inside)| inside);
    let missing: Vec<&str> = roles
        .iter()
        .copied()
        .filter(|role| match inside {
            Some(inside) => {
                let clear = |role: &&str| has_words(inside, role);
                !has_words(inside, role) && (*role != "Utility" || !CLEAR_ROLES.iter().any(clear))
            }
            // Only at the end: `Network Studio Helper` is named after its app.
            None => !ends_in_words(program, role),
        })
        .collect();
    if missing.is_empty() {
        return None;
    }
    let missing = missing.join(", ");
    Some(match open.filter(|_| inside.is_some()) {
        Some(open) => format!("{open}, {missing})"),
        None => format!("{program} ({missing})"),
    })
}

/// A name that ends in parentheses, as what comes before and inside them.
fn in_parentheses(name: &str) -> Option<(&str, &str)> {
    name.strip_suffix(')')?
        .rsplit_once('(')
        .filter(|(_, inside)| !inside.trim().is_empty())
}

/// The app whose main executable at `path` is named only after a release
/// channel, as in `Acme.app/Contents/MacOS/stable`.
pub fn channel_app(path: &str) -> Option<&str> {
    let bundle = group::user_facing_bundle(path)?;
    let executable = path
        .strip_prefix(bundle)?
        .strip_prefix("/Contents/MacOS/")?;
    matches!(
        executable,
        "stable" | "beta" | "preview" | "nightly" | "canary" | "dev" | "release" | "insiders"
    )
    .then(|| group::bundle_name(bundle))
}

/// The name of a process of an app that another one of the same `executable`
/// started, shown as `shown` otherwise. `None` when that already says what it
/// is, or for a program that runs whatever it is given.
pub fn helper_name(executable: &str, shown: &str) -> Option<String> {
    if is_interpreter(executable) || is_shell(executable) {
        return None;
    }
    let (name, inside) = in_parentheses(shown).unwrap_or((shown, ""));
    let says = name.trim_end().to_lowercase().ends_with("helper")
        || ["Helper", "Utility"]
            .iter()
            .chain(&CLEAR_ROLES)
            .any(|role| has_words(inside, role));
    if says {
        return None;
    }
    with_roles(shown, &["Helper"])
}

/// Our words for the extension points a generic name says nothing about.
const EXTENSION_KINDS: [(&str, &str); 8] = [
    ("com.apple.usernotifications.service", "Notifications"),
    (
        "com.apple.usernotifications.content-extension",
        "Notifications",
    ),
    ("com.apple.intents-service", "Siri"),
    ("com.apple.intents-ui-service", "Siri"),
    ("com.apple.appintents-extension", "Siri"),
    ("com.apple.widgetkit-extension", "Widget"),
    ("com.apple.widget-extension", "Widget"),
    ("com.apple.share-services", "Share"),
];

/// Names app extensions with a generic name after the kind their bundle
/// declares, reading each bundle once.
#[derive(Default)]
pub struct Extensions {
    /// Our word by path, also when there is none to say. Few get here.
    kinds: HashMap<String, Option<&'static str>>,
}

impl Extensions {
    /// The name of the extension `executable` that runs the file at `path`,
    /// if there is more to say.
    pub fn name(&mut self, executable: &str, path: &str) -> Option<String> {
        self.name_with(executable, path, |contents| {
            // The file can be a link to a guarded folder, so its path alone is
            // not enough. That is still checked first.
            project::can_read(contents.join("Info.plist").to_str()?)
                .then(|| known::declared_point(contents))
                .flatten()
        })
    }

    fn name_with(
        &mut self,
        executable: &str,
        path: &str,
        declared: impl FnOnce(&Path) -> Option<String>,
    ) -> Option<String> {
        if !matches!(
            executable,
            "ServiceExtension"
                | "NotificationService"
                | "Extension"
                | "Intents"
                | "Widget"
                | "ShareExtension"
        ) {
            return None;
        }
        let contents = known::extension_contents(path)?;
        let kind = match self.kinds.get(path) {
            Some(&kind) => kind,
            None => {
                let point = declared(contents);
                let kind = EXTENSION_KINDS
                    .iter()
                    .find(|(known, _)| Some(*known) == point.as_deref())
                    .map(|&(_, kind)| kind);
                self.kinds.insert(path.to_owned(), kind);
                kind
            }
        }?;
        // `NotificationService` says Notifications.
        let says = executable.contains(kind.trim_end_matches('s'));
        (!says).then(|| format!("{executable} ({kind})"))
    }
}

/// The words of `text`, in lower case.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn has_words(text: &str, role: &str) -> bool {
    let role = words(role);
    words(text).windows(role.len()).any(|found| found == role)
}

fn ends_in_words(text: &str, role: &str) -> bool {
    words(text).ends_with(&words(role))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(executable: &str, args: &[&str]) -> Option<String> {
        with_argv0(executable, executable, args)
    }

    fn with_argv0(executable: &str, argv0: &str, args: &[&str]) -> Option<String> {
        let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        display_name(executable, argv0, &args)
    }

    #[track_caller]
    fn check(executable: &str, args: &[&str], wanted: &str) {
        assert_eq!(name(executable, args).as_deref(), Some(wanted), "{args:?}");
    }

    #[test]
    fn a_version_gives_way_to_what_the_program_calls_itself() {
        assert_eq!(
            with_argv0("2.1.357", "claude", &["--resume"]).as_deref(),
            Some("claude")
        );
        assert_eq!(
            with_argv0("v1.2.0-rc.1", "/opt/acme/bin/acme", &[]).as_deref(),
            Some("acme")
        );
        // Nothing better to say, or something no program is called.
        for argv0 in [
            "",
            "2.1.357",
            "/opt/acme/2.1.357",
            "worker token hunter2",
            "TOKEN=hunter2",
            "-claude",
            "acme --key x/hunter2",
            "/opt/acme --key x/hunter2",
            "/opt/acme\nx/hunter2",
            "x/hunter2",
            "../hunter2",
        ] {
            assert_eq!(with_argv0("2.1.357", argv0, &[]), None, "{argv0}");
        }
        // `argv[0]` names nothing else.
        assert_eq!(with_argv0("ssh", "hunter2", &[]), None);
        assert_eq!(with_argv0("python3.12", "hunter2", &[]), None);
    }

    #[test]
    fn a_tool_started_by_a_browser_says_so_without_the_address() {
        let address = "chrome-extension://hunter2/";
        check("acme", &[address], "acme (Browser Extension)");
        check(
            "acme",
            &["--chrome-native-host"],
            "acme (Browser Extension)",
        );
        assert_eq!(
            with_argv0("2.1.358", "claude", &["--chrome-native-host"]).as_deref(),
            Some("claude (Browser Extension)")
        );
        // Only the first argument, whole or as an address.
        for args in [
            &["open", address][..],
            &["--verbose", "--chrome-native-host"],
            &["--chrome-native-host=hunter2"],
            &["--chrome-native-hosts"],
            &["chrome-extension:hunter2"],
            &["https://hunter2/chrome-extension://"],
            &[],
        ] {
            assert_eq!(name("acme", args), None, "{args:?}");
        }
        // Interpreters run a script, and never show an address.
        for executable in ["node", "python3.12", "bash"] {
            assert_eq!(name(executable, &[address]), None);
            assert_eq!(name(executable, &["--chrome-native-host"]), None);
        }
        assert_eq!(name("acme-browser-extension", &[address]), None);
    }

    #[test]
    fn a_release_channel_gives_way_to_its_app() {
        for channel in [
            "stable", "beta", "preview", "nightly", "canary", "dev", "release", "insiders",
        ] {
            let path = format!("/Applications/Acme.app/Contents/MacOS/{channel}");
            assert_eq!(channel_app(&path), Some("Acme"), "{channel}");
        }
        for path in [
            "/Applications/Acme.app/Contents/MacOS/Stable",
            "/Applications/Acme.app/Contents/MacOS/stable2",
            "/Applications/Acme.app/Contents/MacOS/bin/stable",
            "/Applications/Acme.app/Contents/Resources/stable",
            // A bundle inside the app has a name of its own.
            "/Applications/Acme.app/Contents/Frameworks/Lamp.app/Contents/MacOS/stable",
            "/opt/acme/Contents/MacOS/stable",
            "/opt/bin/stable",
            "stable",
        ] {
            assert_eq!(channel_app(path), None, "{path}");
        }
    }

    #[test]
    fn a_helper_says_so_unless_its_name_already_tells() {
        let named = |shown| helper_name("Acme", shown);
        assert_eq!(named("Acme").as_deref(), Some("Acme (Helper)"));
        assert_eq!(named("Acme (Beta)").as_deref(), Some("Acme (Beta, Helper)"));
        // Named after its app, not after a role.
        assert_eq!(named("Acme Audio").as_deref(), Some("Acme Audio (Helper)"));
        for shown in [
            "Acme Helper",
            "AcmeHelper",
            "Acme Helper (Beta)",
            "Acme (Helper)",
            "Acme (GPU)",
            "Acme (Beta, Utility)",
            "acme (Browser Extension)",
        ] {
            assert_eq!(named(shown), None, "{shown}");
        }
        for executable in ["python3.12", "Python", "zsh", "fish"] {
            assert_eq!(helper_name(executable, executable), None, "{executable}");
        }
    }

    fn extension(executable: &str, point: Option<&str>) -> Option<String> {
        let path =
            format!("/Applications/Acme.app/Contents/PlugIns/A.appex/Contents/MacOS/{executable}");
        Extensions::default().name_with(executable, &path, |contents| {
            assert!(contents.ends_with("A.appex/Contents"));
            point.map(str::to_owned)
        })
    }

    #[test]
    fn a_generic_extension_says_its_kind() {
        for (executable, point, wanted) in [
            (
                "ServiceExtension",
                "com.apple.usernotifications.service",
                "ServiceExtension (Notifications)",
            ),
            ("Intents", "com.apple.intents-service", "Intents (Siri)"),
            (
                "Extension",
                "com.apple.widgetkit-extension",
                "Extension (Widget)",
            ),
            ("Extension", "com.apple.share-services", "Extension (Share)"),
            // The bundle decides, not the name.
            (
                "NotificationService",
                "com.apple.intents-service",
                "NotificationService (Siri)",
            ),
        ] {
            assert_eq!(extension(executable, Some(point)).as_deref(), Some(wanted));
        }
        for (executable, point) in [
            // It already says so.
            ("NotificationService", "com.apple.usernotifications.service"),
            ("Widget", "com.apple.widgetkit-extension"),
            ("ShareExtension", "com.apple.share-services"),
            // Not a point we know, whole.
            ("Extension", "com.apple.share-services.hunter2"),
            ("Extension", "hunter2"),
        ] {
            assert_eq!(extension(executable, Some(point)), None, "{executable}");
        }
        assert_eq!(extension("Extension", None), None);
    }

    #[test]
    fn only_generic_extensions_are_read_and_only_once() {
        for (executable, path) in [
            ("Lamps", "/opt/A.appex/Contents/MacOS/Lamps"),
            ("Extension2", "/opt/A.appex/Contents/MacOS/Extension2"),
            ("Extension", "/opt/A.app/Contents/MacOS/Extension"),
            ("Extension", "/opt/A.appex/Contents/Resources/Extension"),
            ("Extension", "/opt/bin/Extension"),
        ] {
            let read = |_: &Path| panic!("{path} was read");
            assert_eq!(
                Extensions::default().name_with(executable, path, read),
                None
            );
        }
        for point in [Some("com.apple.share-services"), Some("hunter2"), None] {
            let mut extensions = Extensions::default();
            let mut reads = 0;
            for _ in 0..3 {
                extensions.name_with("Extension", "/opt/A.appex/Contents/MacOS/Extension", |_| {
                    reads += 1;
                    point.map(str::to_owned)
                });
            }
            assert_eq!(reads, 1, "{point:?}");
        }
    }

    /// What the bundle declares is a link out of the startup disk, to a file
    /// that can be read there without asking anyone: this program's own.
    #[test]
    fn an_extension_that_leads_out_of_the_startup_disk_is_not_read() {
        use std::os::fd::AsRawFd;
        let folder = std::env::temp_dir().join(format!("monirust-kind-{}", std::process::id()));
        let contents = folder.join("A.appex/Contents");
        std::fs::create_dir_all(&contents).unwrap();
        let declaration = contents.join("Info.plist");
        std::fs::write(
            &declaration,
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
            <key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key>
            <string>com.apple.share-services</string></dict></dict></plist>"#,
        )
        .unwrap();
        let path = contents.join("MacOS/Extension");
        let named = || Extensions::default().name("Extension", path.to_str().unwrap());
        let here = named();
        let open = std::fs::File::open(&declaration).unwrap();
        std::fs::remove_file(&declaration).unwrap();
        let elsewhere = format!("/dev/fd/{}", open.as_raw_fd());
        std::os::unix::fs::symlink(elsewhere, &declaration).unwrap();
        let away = named();
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(here.as_deref(), Some("Extension (Share)"));
        assert_eq!(away, None);
    }

    #[test]
    fn a_version_named_interpreter_is_named_after_its_script() {
        assert_eq!(
            with_argv0("22.1.0", "node", &["server.js"]).as_deref(),
            Some("server.js")
        );
        assert_eq!(
            with_argv0("22.1.0", "node", &["-e", "hunter2"]).as_deref(),
            Some("node")
        );
    }

    #[test]
    fn scripts_name_their_interpreter() {
        check(
            "node",
            &["/work/shop/tests/e2e-server.mjs"],
            "e2e-server.mjs",
        );
        check("python3.12", &["./manage.py", "runserver"], "manage.py");
        check("Python", &["../tools/report.py"], "report.py");
        check("ruby", &["bin/job.rb"], "job.rb");
        check("perl5.34", &["/usr/local/bin/ack", "hunter2"], "ack");
        check("sh", &["./run.sh"], "run.sh");
        check("bash", &["/work/deploy.sh", "hunter2"], "deploy.sh");
        check("zsh", &["my script.zsh"], "my script.zsh");
        check("node", &["análisis.js"], "análisis.js");
    }

    #[test]
    fn known_tools_show_a_known_subcommand() {
        let playwright = "/work/shop/node_modules/.bin/playwright";
        check(
            "node",
            &[playwright, "test", "--grep", "x"],
            "playwright test",
        );
        check("node", &[playwright, "hunter2"], "playwright");
        check("node", &[playwright, "--config", "test"], "playwright");
        check("node", &[playwright], "playwright");
        check("node", &["/opt/lib/npm-cli.js", "run", "secret"], "npm run");
        check("node", &["/work/vite/bin/vite.js", "build"], "vite build");
        check("python3", &["/work/venv/bin/pip", "install"], "pip install");
        // A subcommand of another tool is an argument here.
        check("node", &["/work/.bin/eslint", "build"], "eslint");
        // Only a known tool: any other script's argument stays out.
        check("node", &["server.js", "test"], "server.js");
    }

    #[test]
    fn bun_and_deno_keep_their_name() {
        for executable in ["bun", "deno"] {
            for args in [
                &["./hunter2"][..],
                &["hunter2.ts"],
                &["run", "hunter2.ts"],
                &["serve", "./hunter2"],
                &["x", "@acme/hunter2"],
            ] {
                assert_eq!(name(executable, args), None, "{executable} {args:?}");
            }
        }
    }

    #[test]
    fn a_rewritten_title_hides_the_script() {
        for title in [
            "",
            "worker",
            "node: worker x",
            "x hunter2/node",
            "node\u{1b}",
        ] {
            assert_eq!(with_argv0("node", title, &["hunter2"]), None, "{title:?}");
        }
        for argv0 in ["node", "-bash", "../venv/bin/python", "/opt/bin/node"] {
            let shown = with_argv0("node", argv0, &["app.js", SECRET]);
            assert_eq!(shown.as_deref(), Some("app.js"), "{argv0}");
        }
    }

    #[test]
    fn an_option_before_the_script_hides_it() {
        for (executable, args) in [
            ("node", &["--inspect", "app.js"][..]),
            ("node", &["--", "app.js"]),
            ("python3", &["-u", "app.py"]),
            ("python3", &["-m", "pytest"]),
            ("bash", &["-e", "app.sh"]),
            ("zsh", &["+x", "app.zsh"]),
        ] {
            assert_eq!(name(executable, args), None, "{executable} {args:?}");
        }
        assert_eq!(name("node", &["inspect", "app.js"]), None);
        // After the script they are its own.
        check("node", &["app.js", "--inspect", "hunter2"], "app.js");
    }

    /// A word that must never show, wherever it is.
    const SECRET: &str = "hunter2";

    #[test]
    fn hostile_command_lines_never_show_an_argument() {
        let rows: &[(&str, &[&str])] = &[
            ("bash", &["-O", "extglob", "d.sh", SECRET]),
            ("bash", &["-Oe", "d.sh", SECRET]),
            ("bash", &["-o", "d.sh", SECRET]),
            ("bash", &["-oo", "errexit", "pipefail", SECRET]),
            ("bash", &["--rcfile=d.sh", SECRET]),
            ("bash", &["-init-file", "-x", SECRET]),
            ("bash", &["-e", "-rcfile", "echo CODE", SECRET]),
            ("bash", &["-x", "-posix", "errexit", SECRET]),
            ("bash", &["-lc", SECRET, "d.sh"]),
            ("bash", &["-ls", SECRET]),
            ("bash", &["--debugger", "d.sh", SECRET]),
            ("bash", &["+", SECRET]),
            ("sh", &["-ec", SECRET]),
            ("sh", &["-o", SECRET, "d.sh"]),
            ("zsh", &["-login", "d.sh", SECRET]),
            ("zsh", &["-O", "d.sh", SECRET]),
            ("zsh", &["-ohunter2", "d.sh"]),
            ("zsh", &["-oerrexite", "d.sh", SECRET]),
            ("zsh", &["-oe", "errexit", SECRET]),
            ("zsh", &["-bc", SECRET]),
            ("zsh", &["--emulate", "sh", "-c", SECRET]),
            ("zsh", &["+c", SECRET]),
            ("ruby", &["-W0e", SECRET]),
            ("ruby", &["-W2e", SECRET, "d.rb"]),
            ("ruby", &["-We", SECRET]),
            ("ruby", &["-Kue", SECRET]),
            ("ruby", &["-Ke", SECRET]),
            ("ruby", &["-T1e", SECRET]),
            ("ruby", &["-0777e", SECRET]),
            ("ruby", &["-x", "d.rb", SECRET]),
            ("ruby", &["-W:no e", SECRET]),
            ("perl", &["-0777e", SECRET]),
            ("perl", &["-0xFFe", SECRET]),
            ("perl", &["-l012e", SECRET]),
            ("perl", &["-CSe", SECRET]),
            ("perl", &["-M", SECRET, "d.pl"]),
            ("perl", &["-i", "-pe", SECRET]),
            ("perl", &["-d", "d.pl", SECRET]),
            ("python3", &["-Wignore", "-c", SECRET]),
            ("python3", &["-X", "-c", SECRET]),
            ("python3", &["-Bm", SECRET, "pip"]),
            ("python3", &["--check-hash-based-pycs", "always", SECRET]),
            ("node", &["--stack-trace-limit", "d.js", SECRET]),
            ("node", &["--max-old-space-size", "4096", SECRET]),
            ("node", &["--no-warnings=d.js", SECRET]),
            ("node", &["--test", "d.js", SECRET]),
            ("node", &["-r=d.js", SECRET]),
            ("node", &["--require", "--eval", SECRET]),
            ("node", &["--run", SECRET]),
        ];
        for (executable, args) in rows {
            assert_eq!(name(executable, args), None, "{executable} {args:?}");
        }
    }

    #[test]
    fn whatever_the_options_only_a_first_script_shows() {
        let mut options: Vec<String> = [
            "-",
            "--",
            "--eval",
            "--eval=hunter2",
            "--import",
            "--password",
            "--password=hunter2",
            "--rcfile",
            "-rcfile",
            "-login",
            "-lc",
            "-oerrexit",
            "-W0e",
        ]
        .map(str::to_owned)
        .to_vec();
        for letter in ' '..='~' {
            options.push(format!("-{letter}"));
            options.push(format!("+{letter}"));
            options.push(format!("-e{letter}"));
        }
        for executable in [
            "node", "python3", "Python", "ruby", "perl", "sh", "bash", "zsh",
        ] {
            for first in &options {
                for second in options.iter().step_by(11) {
                    let hidden: [&[&str]; 5] = [
                        &[first, SECRET, "app.js"],
                        &[first, "app.js", SECRET],
                        &[first, second, SECRET, "app.js"],
                        &[first, second, "app.js", SECRET],
                        &[first, SECRET, second, SECRET],
                    ];
                    for args in hidden {
                        assert_eq!(name(executable, args), None, "{executable} {args:?}");
                    }
                    check(executable, &["app.js", first, SECRET, second], "app.js");
                }
            }
        }
    }

    #[test]
    fn missing_empty_and_rewritten_arguments() {
        for executable in ["node", "python3", "zsh", "2.1.357", "Safari"] {
            assert_eq!(with_argv0(executable, "", &[]), None);
            assert_eq!(with_argv0(executable, "", &["", ""]), None);
        }
        assert_eq!(name("node", &["", "hunter2"]), None);
        assert_eq!(name("node", &["--require"]), None);
        assert_eq!(name("node", &["--"]), None);
        // A new title can leave the environment in the arguments' place.
        assert_eq!(name("node", &["API_TOKEN=hunter2"]), None);
        assert_eq!(name("node", &["API_HOME=/srv/hunter2"]), None);
        assert_eq!(name("node", &["API_URL=https://example.com/hunter2"]), None);
    }

    #[test]
    fn what_is_not_a_file_name_does_not_show() {
        let long = "x".repeat(65);
        for script in [
            ".",
            "..",
            "/work/shop/",
            "/dev/fd/63",
            "https://example.com/hunter2",
            "echo hunter2; ls",
            "a\nb",
            "a\u{202e}b",
            long.as_str(),
        ] {
            assert_eq!(name("bash", &[script]), None, "{script:?}");
        }
    }

    #[test]
    fn chromium_children_show_a_known_role() {
        let shell = "chrome-headless-shell";
        check(
            shell,
            &["--type=gpu-process", "--token=hunter2"],
            "chrome-headless-shell (GPU)",
        );
        check(
            shell,
            &["--type=renderer"],
            "chrome-headless-shell (Renderer)",
        );
        assert_eq!(name(shell, &["--type=hunter2"]), None);
        assert_eq!(name(shell, &["--type="]), None);
        assert_eq!(name(shell, &["--headless"]), None);
    }

    #[test]
    fn helpers_of_an_app_show_what_each_one_does() {
        let utility = |kind: &str, wanted: &str| {
            let kind = format!("--utility-sub-type={kind}");
            check("Acme Helper", &["--type=utility", &kind], wanted);
        };
        check("Acme Helper", &["--type=gpu-process"], "Acme Helper (GPU)");
        utility("network.mojom.NetworkService", "Acme Helper (Network)");
        utility("storage.mojom.StorageService", "Acme Helper (Storage)");
        utility("audio.mojom.AudioService", "Acme Helper (Audio)");
        utility(
            "video_capture.mojom.VideoCaptureService",
            "Acme Helper (Video Capture)",
        );
        utility("tracing.mojom.TracingService", "Acme Helper (Tracing)");
        utility("acme.mojom.AcmeService", "Acme Helper (Utility)");
        check("Acme Helper", &["--type=utility"], "Acme Helper (Utility)");
        check(
            "Acme Helper (Beta)",
            &["--type=gpu-process"],
            "Acme Helper (Beta, GPU)",
        );
        let extension = ["--type=renderer", "--extension-process"];
        check(
            "Acme Helper (Beta Renderer)",
            &extension,
            "Acme Helper (Beta Renderer, Extension)",
        );
        check(
            "Acme Helper",
            &extension,
            "Acme Helper (Renderer, Extension)",
        );
        // Only a renderer runs extensions.
        check(
            "Acme Helper",
            &["--type=gpu-process", "--extension-process"],
            "Acme Helper (GPU)",
        );
    }

    #[test]
    fn a_role_the_name_says_is_not_repeated() {
        let capture = "--utility-sub-type=video_capture.mojom.VideoCaptureService";
        for (executable, args) in [
            ("Acme Helper (Renderer)", &["--type=renderer"][..]),
            ("Acme Helper (Beta Renderer)", &["--type=renderer"]),
            ("Acme Helper (GPU)", &["--type=gpu-process"]),
            ("Acme Helper (gpu)", &["--type=gpu-process"]),
            ("Acme Renderer", &["--type=renderer"]),
            ("Acme (Video Capture)", &["--type=utility", capture]),
        ] {
            assert_eq!(name(executable, args), None, "{executable}");
        }
        // `Utility` says less than any other role, but more than none.
        for role in CLEAR_ROLES {
            let executable = format!("Acme Helper ({role})");
            assert_eq!(name(&executable, &["--type=utility"]), None, "{role}");
        }
        let utility = ["--type=utility"];
        check(
            "Acme Helper (Beta)",
            &utility,
            "Acme Helper (Beta, Utility)",
        );
        // Part of a word, or the name of the app, says no role.
        let gpu = ["--type=gpu-process"];
        check("Acme (GPUs)", &gpu, "Acme (GPUs, GPU)");
        check("GPU Acme Helper", &gpu, "GPU Acme Helper (GPU)");
        // Parentheses that hold nothing, or never opened.
        check("Acme ()", &gpu, "Acme () (GPU)");
        check("Acme)", &gpu, "Acme) (GPU)");
    }

    #[test]
    fn unknown_or_malformed_roles_never_reach_a_name() {
        for kind in [
            "",
            " ",
            "hunter2",
            "gpu-process ",
            "GPU-PROCESS",
            "gpu-process\u{1b}[31m",
            "gpu-process) (hunter2",
            "renderer,hunter2",
            "\u{202e}renderer",
        ] {
            let option = format!("--type={kind}");
            for executable in ["Acme Helper", "Acme Helper (Beta)"] {
                let args = [option.as_str(), "--extension-process"];
                assert_eq!(name(executable, &args), None, "{kind:?}");
            }
        }
        for kind in [
            "",
            "hunter2",
            "network",
            "network.mojom.NetworkService.hunter2",
            "network.mojom.NetworkService\n",
            "hunter2/network.mojom.NetworkService",
        ] {
            let option = format!("--utility-sub-type={kind}");
            check(
                "Acme Helper",
                &["--type=utility", &option],
                "Acme Helper (Utility)",
            );
            // It says nothing without its type.
            assert_eq!(name("Acme Helper", &[&option]), None, "{kind:?}");
        }
        for args in [
            &["--type", "gpu-process"][..],
            &["-type=gpu-process"],
            &["x--type=gpu-process"],
        ] {
            assert_eq!(name("Acme Helper", args), None, "{args:?}");
        }
        check(
            "Acme Helper",
            &["--type=renderer", "--extension-process=hunter2"],
            "Acme Helper (Renderer)",
        );
    }

    #[test]
    fn clear_names_stay() {
        assert_eq!(name("cargo", &["test"]), None);
        assert_eq!(name("ssh", &["hunter2.example.com"]), None);
        assert_eq!(name("bundler", &["app.rb"]), None);
        assert_eq!(name("python-config", &["app.py"]), None);
    }

    #[test]
    fn interpreters_are_recognised_with_their_version() {
        for executable in ["node", "python3", "python3.12", "Python", "perl5.34", "zsh"] {
            assert!(is_interpreter(executable), "{executable}");
        }
        for executable in ["bun", "deno", "nodemon", "3.12", "ssh", "fish", ""] {
            assert!(!is_interpreter(executable), "{executable}");
        }
    }

    #[test]
    fn a_shell_is_not_always_an_interpreter() {
        for shell in ["zsh", "fish", "nu", "pwsh", "elvish", "xonsh"] {
            assert!(is_shell(shell), "{shell}");
        }
        for other in ["node", "python3.12", "numbat", "vim"] {
            assert!(!is_shell(other), "{other}");
        }
        // Their arguments are never read as a script's name.
        for shell in ["nu", "pwsh", "elvish", "xonsh"] {
            let args = ["/w/deploy.nu".to_owned(), "hunter2".to_owned()];
            assert!(!is_interpreter(shell), "{shell}");
            assert_eq!(display_name(shell, shell, &args), None, "{shell}");
        }
    }
}
