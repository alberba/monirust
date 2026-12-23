//! Names a process after what it runs, when its executable says little.
//!
//! Three kinds of executable get a better name: one whose file name is only a
//! version (the program's own `argv[0]` names it), an interpreter (its script
//! names it) and a Chromium-style child (`--type=` tells its role).
//!
//! Arguments can hold passwords and tokens, so nothing here copies one as it
//! is. A name is built only from:
//! - the file name of `argv[0]`, for a version-named executable;
//! - the script's file name, when every option before it is one we know, so
//!   an option's value is never taken for the script;
//! - a tool and a subcommand that are both in the lists below;
//! - our own word for a known `--type=` value.
//!
//! Anything else gives no name, and the caller shows the executable's.

/// Longest script name shown; anything longer is unlikely to be a name.
const MAX_LENGTH: usize = 64;

/// Command-line tools named with their subcommand, as in `playwright test`.
const TOOLS: [&str; 41] = [
    "astro",
    "bun",
    "bunx",
    "bundle",
    "corepack",
    "cypress",
    "deno",
    "django-admin",
    "drizzle-kit",
    "esbuild",
    "eslint",
    "expo",
    "fastapi",
    "flask",
    "gunicorn",
    "http.server",
    "jest",
    "lerna",
    "netlify",
    "next",
    "npm",
    "npx",
    "nuxt",
    "nx",
    "pip",
    "playwright",
    "pnpm",
    "prettier",
    "prisma",
    "pytest",
    "rails",
    "rake",
    "storybook",
    "tsc",
    "tsx",
    "turbo",
    "uvicorn",
    "vite",
    "vitest",
    "wrangler",
    "yarn",
];

/// Subcommands shown after one of [`TOOLS`]. A word outside this list could
/// be anything the user typed, so it is left out.
const SUBCOMMANDS: [&str; 32] = [
    "add",
    "bench",
    "build",
    "check",
    "ci",
    "codegen",
    "deploy",
    "dev",
    "dlx",
    "exec",
    "export",
    "format",
    "generate",
    "info",
    "install",
    "lint",
    "migrate",
    "preview",
    "publish",
    "run",
    "run-server",
    "runserver",
    "serve",
    "server",
    "show-report",
    "start",
    "studio",
    "sync",
    "task",
    "test",
    "typecheck",
    "watch",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interpreter {
    Node,
    Bun,
    Deno,
    Python,
    Ruby,
    Perl,
    Shell,
}

/// The name to show for a process instead of `executable`, its file name;
/// `None` when that name is already the best one that is safe to show.
pub fn display_name(executable: &str, argv0: &str, args: &[String]) -> Option<String> {
    let own = is_version(executable)
        .then(|| file_name(argv0))
        .flatten()
        .filter(|name| is_program_name(name));
    let program = own.unwrap_or(executable);
    let name = match interpreter(program) {
        Some(interpreter) => script_name(interpreter, args),
        None => chromium_role(args).map(|role| format!("{program} ({role})")),
    };
    name.or_else(|| own.map(str::to_owned))
        .filter(|name| name != executable)
}

/// Whether `executable` runs scripts, so its arguments are worth reading.
pub fn is_interpreter(executable: &str) -> bool {
    interpreter(executable).is_some()
}

fn interpreter(executable: &str) -> Option<Interpreter> {
    // `python3.12` and `perl5.34` carry their version.
    let base = executable.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    // Homebrew's and Apple's Python run as `Python`.
    Some(match base {
        "node" => Interpreter::Node,
        "bun" => Interpreter::Bun,
        "deno" => Interpreter::Deno,
        "python" | "Python" => Interpreter::Python,
        "ruby" => Interpreter::Ruby,
        "perl" => Interpreter::Perl,
        "sh" | "bash" | "zsh" => Interpreter::Shell,
        _ => return None,
    })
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

/// Whether `argv[0]`'s file name looks like a program's: programs can write
/// anything there, so only a plain word counts.
fn is_program_name(name: &str) -> bool {
    name.len() <= MAX_LENGTH
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+'))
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

/// What a script argument is called: its file name, or the tool it is with
/// the subcommand in `next`.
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
    let tool = TOOLS.iter().find(|&&tool| tool == stem)?;
    Some(with_subcommand(tool, next))
}

fn with_subcommand(tool: &str, next: Option<&String>) -> String {
    match next.and_then(|next| SUBCOMMANDS.iter().find(|&&word| word == next)) {
        Some(subcommand) => format!("{tool} {subcommand}"),
        None => tool.to_owned(),
    }
}

/// Our word for the role in a Chromium-style `--type=` option.
fn chromium_role(args: &[String]) -> Option<&'static str> {
    let kind = args.iter().find_map(|arg| arg.strip_prefix("--type="))?;
    Some(match kind {
        "gpu-process" => "GPU",
        "renderer" => "Renderer",
        "utility" => "Utility",
        "ppapi" => "Plugin",
        "zygote" => "Zygote",
        "crashpad-handler" => "Crash Handler",
        _ => return None,
    })
}

/// What an argument before the script means.
enum Step {
    /// An option complete in itself.
    Alone,
    /// An option whose value is the next argument.
    TakesNext(usize),
    /// Python's `-m`: a module instead of a script, attached or next.
    Module(Option<String>),
    /// Inline code, standard input or an option we do not know: no name.
    Unknown,
}

fn script_name(interpreter: Interpreter, args: &[String]) -> Option<String> {
    let mut index = 0;
    // `bun run` and `deno run` come before the options and the script.
    let mut command: Option<String> = None;
    loop {
        let arg = args.get(index)?;
        let next = args.get(index + 1);
        if arg.is_empty() || arg == "-" {
            return None;
        }
        if arg == "--" {
            if matches!(interpreter, Interpreter::Bun | Interpreter::Deno) {
                return command;
            }
            return script(next?, args.get(index + 2));
        }
        if !arg.starts_with('-') && !(interpreter == Interpreter::Shell && arg.starts_with('+')) {
            if !matches!(interpreter, Interpreter::Bun | Interpreter::Deno) {
                // `node inspect app.js` debugs a script.
                let debugger = interpreter == Interpreter::Node && arg == "inspect";
                return if debugger { None } else { script(arg, next) };
            }
            // A path or a file with an extension is a script; a bare word is
            // a subcommand, or the name of a task the user chose.
            if arg.contains(['/', '.']) {
                return script(arg, next);
            }
            if command.is_some() {
                return command;
            }
            let program = if interpreter == Interpreter::Bun {
                "bun"
            } else {
                "deno"
            };
            let name = with_subcommand(program, Some(arg));
            if name == program {
                return None;
            }
            if !matches!(arg.as_str(), "run" | "serve") {
                return Some(name);
            }
            command = Some(name);
            index += 1;
            continue;
        }
        let step = match interpreter {
            Interpreter::Node => node_option(arg),
            Interpreter::Bun => bun_option(arg),
            Interpreter::Deno => deno_option(arg),
            Interpreter::Python => python_option(arg),
            Interpreter::Ruby => ruby_option(arg),
            Interpreter::Perl => perl_option(arg),
            Interpreter::Shell => shell_option(arg),
        };
        match step {
            Step::Alone => index += 1,
            Step::TakesNext(count) => index += 1 + count,
            Step::Module(attached) => {
                let (module, next) = match &attached {
                    Some(module) => (module, next),
                    None => (next?, args.get(index + 2)),
                };
                // The rules allow a script's file name, not a module's, so
                // only a known tool is named.
                return tool(module, next);
            }
            Step::Unknown => return None,
        }
    }
}

/// Looks a long option up: `values` take the next argument unless written
/// with `=`, `flags` take none.
fn long_option(arg: &str, flags: &[&str], values: &[&str]) -> Step {
    let (name, attached) = match arg.split_once('=') {
        Some((name, _)) => (name, true),
        None => (arg, false),
    };
    if values.contains(&name) {
        if attached {
            Step::Alone
        } else {
            Step::TakesNext(1)
        }
    } else if flags.contains(&name) {
        Step::Alone
    } else {
        Step::Unknown
    }
}

fn node_option(arg: &str) -> Step {
    const FLAGS: [&str; 29] = [
        "--abort-on-uncaught-exception",
        "--enable-source-maps",
        "--experimental-detect-module",
        "--experimental-require-module",
        "--experimental-sqlite",
        "--experimental-strip-types",
        "--experimental-transform-types",
        "--experimental-vm-modules",
        "--experimental-wasm-modules",
        "--experimental-websocket",
        "--expose-gc",
        "--expose_gc",
        "--insecure-http-parser",
        "--inspect",
        "--inspect-brk",
        "--inspect-wait",
        "--max-old-space-size",
        "--max-semi-space-size",
        "--max_old_space_size",
        "--no-deprecation",
        "--no-warnings",
        "--preserve-symlinks",
        "--preserve-symlinks-main",
        "--stack-size",
        "--test",
        "--throw-deprecation",
        "--trace-deprecation",
        "--trace-warnings",
        "--watch",
    ];
    const VALUES: [&str; 16] = [
        "-C",
        "-r",
        "--conditions",
        "--env-file",
        "--env-file-if-exists",
        "--experimental-default-type",
        "--experimental-loader",
        "--experimental-specifier-resolution",
        "--import",
        "--inspect-port",
        "--loader",
        "--require",
        "--stack-trace-limit",
        "--test-reporter",
        "--title",
        "--watch-path",
    ];
    long_option(arg, &FLAGS, &VALUES)
}

fn bun_option(arg: &str) -> Step {
    const FLAGS: [&str; 14] = [
        "-b",
        "--bun",
        "--config",
        "--cwd",
        "--env-file",
        "--hot",
        "--inspect",
        "--inspect-brk",
        "--inspect-wait",
        "--no-clear-screen",
        "--no-install",
        "--silent",
        "--smol",
        "--watch",
    ];
    // Written without `=`, these could take the next argument or not.
    const ATTACHED: [&str; 3] = ["--config", "--cwd", "--env-file"];
    if ATTACHED.contains(&arg) {
        return Step::Unknown;
    }
    long_option(arg, &FLAGS, &["-r", "--port", "--preload"])
}

fn deno_option(arg: &str) -> Step {
    const FLAGS: [&str; 34] = [
        "-A",
        "-E",
        "-I",
        "-N",
        "-R",
        "-S",
        "-W",
        "-q",
        "-r",
        "--allow-all",
        "--allow-env",
        "--allow-ffi",
        "--allow-import",
        "--allow-net",
        "--allow-read",
        "--allow-run",
        "--allow-sys",
        "--allow-write",
        "--cached-only",
        "--check",
        "--deny-env",
        "--deny-net",
        "--deny-read",
        "--deny-run",
        "--deny-write",
        "--inspect",
        "--inspect-brk",
        "--no-check",
        "--no-lock",
        "--no-prompt",
        "--quiet",
        "--reload",
        "--unstable",
        "--watch",
    ];
    const VALUES: [&str; 6] = [
        "-c",
        "--cert",
        "--config",
        "--import-map",
        "--location",
        "--seed",
    ];
    long_option(arg, &FLAGS, &VALUES)
}

/// Reads a cluster of short options such as `-Bu`, letter by letter.
/// `classify` says what the letter does with the text left after it.
fn cluster(arg: &str, classify: impl Fn(char) -> Letter) -> Step {
    let mut rest = arg[1..].chars();
    let mut waiting = 0;
    while let Some(letter) = rest.next() {
        match classify(letter) {
            Letter::Flag => {}
            Letter::Digits => {
                let digits = rest
                    .as_str()
                    .trim_start_matches(|c: char| c.is_ascii_digit());
                rest = digits.chars();
            }
            Letter::Attached => return Step::Alone,
            Letter::Value => {
                return if rest.as_str().is_empty() {
                    Step::TakesNext(1)
                } else {
                    Step::Alone
                };
            }
            Letter::NextArgument => waiting += 1,
            Letter::Module => {
                let module = rest.as_str();
                return Step::Module((!module.is_empty()).then(|| module.to_owned()));
            }
            Letter::Unknown => return Step::Unknown,
        }
    }
    if waiting > 0 {
        Step::TakesNext(waiting)
    } else {
        Step::Alone
    }
}

enum Letter {
    Flag,
    /// A flag with an optional number, as in Perl's `-0777`.
    Digits,
    /// The rest of the argument is its optional value.
    Attached,
    /// The rest of the argument is its value, or else the next argument.
    Value,
    /// Its value is the next argument, whatever letters follow it.
    NextArgument,
    Module,
    Unknown,
}

fn python_option(arg: &str) -> Step {
    if arg.starts_with("--") {
        return Step::Unknown;
    }
    cluster(arg, |letter| match letter {
        'b' | 'B' | 'd' | 'E' | 'i' | 'I' | 'O' | 'P' | 'q' | 's' | 'S' | 'u' | 'v' | 'x' => {
            Letter::Flag
        }
        'W' | 'X' => Letter::Value,
        'm' => Letter::Module,
        _ => Letter::Unknown,
    })
}

fn ruby_option(arg: &str) -> Step {
    if arg.starts_with("--") {
        const FLAGS: [&str; 6] = [
            "--disable",
            "--disable-gems",
            "--enable",
            "--jit",
            "--verbose",
            "--yjit",
        ];
        // `--enable gems` takes the next argument, `--enable=gems` does not.
        return if matches!(arg, "--disable" | "--enable") {
            Step::TakesNext(1)
        } else {
            long_option(arg, &FLAGS, &[])
        };
    }
    cluster(arg, |letter| match letter {
        'a' | 'c' | 'l' | 'n' | 'p' | 's' | 'S' | 'v' | 'w' | 'U' => Letter::Flag,
        '0' => Letter::Digits,
        'F' | 'i' | 'K' | 'T' | 'W' => Letter::Attached,
        'C' | 'E' | 'I' | 'r' => Letter::Value,
        _ => Letter::Unknown,
    })
}

fn perl_option(arg: &str) -> Step {
    if arg.starts_with("--") {
        return Step::Unknown;
    }
    cluster(arg, |letter| match letter {
        'a' | 'c' | 'f' | 'n' | 'p' | 's' | 'S' | 't' | 'T' | 'u' | 'U' | 'w' | 'W' | 'X' => {
            Letter::Flag
        }
        '0' | 'l' => Letter::Digits,
        'F' | 'i' | 'm' | 'M' => Letter::Attached,
        'I' => Letter::Value,
        _ => Letter::Unknown,
    })
}

fn shell_option(arg: &str) -> Step {
    if arg.starts_with("--") {
        const FLAGS: [&str; 5] = ["--login", "--noediting", "--noprofile", "--norc", "--posix"];
        return long_option(arg, &FLAGS, &["--init-file", "--rcfile"]);
    }
    cluster(arg, |letter| match letter {
        // `-c` runs the next argument as code; after `-s` the arguments are
        // the script's own, as the script comes from standard input.
        'c' | 's' => Letter::Unknown,
        'o' | 'O' => Letter::NextArgument,
        letter if letter.is_ascii_alphabetic() => Letter::Flag,
        _ => Letter::Unknown,
    })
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
        ] {
            assert_eq!(with_argv0("2.1.357", argv0, &[]), None, "{argv0}");
        }
        // `argv[0]` names nothing else.
        assert_eq!(with_argv0("ssh", "hunter2", &[]), None);
        assert_eq!(with_argv0("python3.12", "hunter2", &[]), None);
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
        check("bun", &["server.ts"], "server.ts");
        check("deno", &["run", "-A", "main.ts"], "main.ts");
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
        // Only a known tool: any other script's argument stays out.
        check("node", &["server.js", "test"], "server.js");
        check("python3", &["-m", "pip", "install"], "pip install");
        check("python3", &["-um", "pytest", "hunter2"], "pytest");
        assert_eq!(name("python3", &["-m", "acme.hunter2"]), None);
        assert_eq!(name("python3", &["-macme"]), None);
        assert_eq!(name("python3", &["-m"]), None);
    }

    #[test]
    fn bun_and_deno_subcommands() {
        check("bun", &["run", "dev"], "bun run");
        check("bun", &["run", "--watch", "src/server.ts"], "server.ts");
        check("bun", &["--hot", "run", "./app.ts"], "app.ts");
        check("bun", &["test", "hunter2"], "bun test");
        check("deno", &["task", "hunter2"], "deno task");
        check("deno", &["run", "--config", "a.json", "b.ts"], "b.ts");
        assert_eq!(name("bun", &["hunter2"]), None);
        assert_eq!(name("bun", &["-e", "hunter2.ts"]), None);
        assert_eq!(name("bun", &["--cwd", "hunter2.d", "app.ts"]), None);
        assert_eq!(name("deno", &["eval", "hunter2.ts"]), None);
        assert_eq!(
            name("deno", &["run", "https://user:hunter2@example.com/mod.ts"]).as_deref(),
            None
        );
    }

    #[test]
    fn options_before_the_script_are_skipped_with_their_values() {
        for args in [
            &["--require", "./hunter2.js", "app.js"][..],
            &["--require=./hunter2.js", "app.js"],
            &["-r", "hunter2", "--inspect=9229", "--no-warnings", "app.js"],
            &["--max-old-space-size=4096", "--", "app.js"],
        ] {
            check("node", args, "app.js");
        }
        check("python3", &["-W", "ignore", "-Bu", "app.py"], "app.py");
        check("python3", &["-Xdev", "-X", "utf8", "app.py"], "app.py");
        check(
            "ruby",
            &["-rhunter2", "-I", "lib", "-w", "app.rb"],
            "app.rb",
        );
        check("ruby", &["--enable", "hunter2", "app.rb"], "app.rb");
        check(
            "perl",
            &["-MHunter2", "-I", "lib", "-w", "app.pl"],
            "app.pl",
        );
        check("bash", &["-eo", "pipefail", "app.sh"], "app.sh");
        check("bash", &["-oe", "pipefail", "app.sh"], "app.sh");
        check("bash", &["--rcfile", "hunter2", "+x", "app.sh"], "app.sh");
        check("zsh", &["-f", "app.zsh"], "app.zsh");
    }

    #[test]
    fn inline_code_never_shows() {
        const CODE: &str = "connect('hunter2')";
        for (executable, options) in [
            ("node", &["-e", "--eval", "-p", "--print", "-pe"][..]),
            ("bun", &["-e", "--eval", "-p"]),
            ("python3", &["-c", "-Bc", "-uIc"]),
            ("ruby", &["-e", "-ne", "-lane"]),
            ("perl", &["-e", "-E", "-lne", "-0777ne", "-we"]),
            ("sh", &["-c", "-lc", "-ec"]),
            ("bash", &["-c", "-lc", "-euxc"]),
            ("zsh", &["-c", "-ilc", "-fc"]),
        ] {
            for option in options {
                assert_eq!(name(executable, &[option, CODE]), None, "{option}");
                assert_eq!(
                    name(executable, &[option, "hunter2", "app.js"]),
                    None,
                    "{executable} {option}"
                );
            }
        }
        assert_eq!(name("node", &["--eval=hunter2", "hunter2"]), None);
        assert_eq!(name("python3", &["-chunter2", "hunter2"]), None);
        // The arguments of a script read from standard input.
        assert_eq!(name("bash", &["-s", "hunter2"]), None);
        assert_eq!(name("bash", &["-es", "--", "hunter2"]), None);
        assert_eq!(name("node", &["-", "hunter2"]), None);
    }

    #[test]
    fn an_unknown_option_hides_what_follows() {
        for executable in ["node", "bun", "deno", "python3", "ruby", "perl", "bash"] {
            assert_eq!(name(executable, &["--password", "hunter2"]), None);
            assert_eq!(name(executable, &["--password=hunter2", "x.y"]), None);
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
        for executable in ["nodemon", "3.12", "ssh", "fish", ""] {
            assert!(!is_interpreter(executable), "{executable}");
        }
    }
}
