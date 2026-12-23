//! Names a process after what it runs, when its executable says little.
//!
//! Three kinds of executable get a better name: one whose file name is only a
//! version (the program's own `argv[0]` names it), an interpreter (its script
//! names it) and a Chromium-style child (`--type=` tells its role).
//!
//! Arguments can hold passwords and tokens, so nothing here copies one as it
//! is. A name is built only from:
//! - the file name of `argv[0]`, for a version-named executable;
//! - the script's file name, when every option before it is in our list for
//!   that interpreter and written in a form we know, so an option's value is
//!   never taken for the script, nor an argument of the script for it;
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
    /// bash, also when it runs as `sh`.
    Bash,
    Zsh,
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
        // `bunx` is bun under another name. What follows is a package the
        // user chose, not a script.
        Some(Interpreter::Bun) if file_name(argv0) == Some("bunx") => Some("bunx".to_owned()),
        Some(interpreter) => script_name(interpreter, args),
        // Helpers of Chromium apps can have the role in their own name.
        None if program.ends_with(')') => None,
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
        "sh" | "bash" => Interpreter::Bash,
        "zsh" => Interpreter::Zsh,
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
    TakesNext,
    /// Python's `-m`: a module instead of a script, attached or next.
    Module(Option<String>),
    /// Inline code, standard input or an option we do not know: no name.
    Unknown,
}

/// Whether bun and deno would run `arg` as a file, going by how it is written.
fn is_source_file(arg: &str) -> bool {
    const EXTENSIONS: [&str; 8] = ["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx"];
    arg.starts_with(['/', '.'])
        || (!arg.starts_with('@')
            && arg
                .rsplit_once('.')
                .is_some_and(|(_, extension)| EXTENSIONS.contains(&extension)))
}

fn script_name(interpreter: Interpreter, args: &[String]) -> Option<String> {
    let shell = matches!(interpreter, Interpreter::Bash | Interpreter::Zsh);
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
        if !arg.starts_with('-') && !(shell && arg.starts_with('+')) {
            if !matches!(interpreter, Interpreter::Bun | Interpreter::Deno) {
                // `node inspect app.js` debugs a script.
                let debugger = interpreter == Interpreter::Node && arg == "inspect";
                return if debugger { None } else { script(arg, next) };
            }
            // A path or a source file is a script; anything else is a
            // subcommand, a package or the name of a task the user chose.
            if is_source_file(arg) {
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
            Interpreter::Node => long_option(arg, &NODE),
            Interpreter::Bun => long_option(arg, &BUN),
            Interpreter::Deno => long_option(arg, &DENO),
            Interpreter::Python => python_option(arg),
            Interpreter::Ruby => ruby_option(arg),
            Interpreter::Perl => perl_option(arg),
            Interpreter::Bash => bash_option(arg, next),
            Interpreter::Zsh => zsh_option(arg, next),
        };
        match step {
            Step::Alone => index += 1,
            // A value that looks like an option may not be one.
            Step::TakesNext if next?.is_empty() || next?.starts_with(['-', '+']) => return None,
            Step::TakesNext => index += 2,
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

/// The ways an option can be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// `--flag`, never with a value.
    Flag,
    /// `--option` or `--option=value`; the next argument is never its value.
    Optional,
    /// Only `--option=value` is recognised: without `=`, whether the next
    /// argument is its value depends on the version, or it is an error.
    Attached,
    /// `--option value`, never with `=`.
    Next,
    /// `--option value` or `--option=value`.
    Value,
}

use Form::{Attached, Flag, Next, Optional, Value};

// Every option allowed before a script, by interpreter. One that is missing,
// or written in another form, gives no name: we could not tell the script from
// the option's value. Before adding one, check it in the interpreter's own
// documentation and run the ignored test that asks the interpreters.

/// `node --help`. V8's own options take a value only after `=`.
const NODE: [(&str, Form); 34] = [
    ("--abort-on-uncaught-exception", Flag),
    ("--enable-source-maps", Flag),
    ("--experimental-strip-types", Flag),
    ("--experimental-transform-types", Flag),
    ("--experimental-vm-modules", Flag),
    ("--expose-gc", Flag),
    ("--expose_gc", Flag),
    ("--insecure-http-parser", Flag),
    ("--no-deprecation", Flag),
    ("--no-warnings", Flag),
    ("--preserve-symlinks", Flag),
    ("--preserve-symlinks-main", Flag),
    ("--throw-deprecation", Flag),
    ("--trace-deprecation", Flag),
    ("--trace-warnings", Flag),
    ("--watch", Flag),
    ("--inspect", Optional),
    ("--inspect-brk", Optional),
    ("--inspect-wait", Optional),
    ("--max-old-space-size", Attached),
    ("--max-semi-space-size", Attached),
    ("--max_old_space_size", Attached),
    ("--stack-size", Attached),
    ("--stack-trace-limit", Attached),
    ("-C", Next),
    ("-r", Next),
    ("--conditions", Value),
    ("--env-file", Value),
    ("--env-file-if-exists", Value),
    ("--experimental-loader", Value),
    ("--import", Value),
    ("--loader", Value),
    ("--require", Value),
    ("--title", Value),
];

/// `bun --help`. `--config` takes no separate value in some versions.
const BUN: [(&str, Form); 17] = [
    ("-b", Flag),
    ("--bun", Flag),
    ("--hot", Flag),
    ("--no-clear-screen", Flag),
    ("--no-install", Flag),
    ("--silent", Flag),
    ("--smol", Flag),
    ("--watch", Flag),
    ("--inspect", Optional),
    ("--inspect-brk", Optional),
    ("--inspect-wait", Optional),
    ("--config", Attached),
    ("--cwd", Attached),
    ("--env-file", Attached),
    ("-r", Next),
    ("--port", Value),
    ("--preload", Value),
];

/// `cli/args/flags.rs` in deno: `require_equals` there is [`Optional`] here.
const DENO: [(&str, Form); 38] = [
    ("-A", Flag),
    ("-q", Flag),
    ("--allow-all", Flag),
    ("--cached-only", Flag),
    ("--no-lock", Flag),
    ("--no-prompt", Flag),
    ("--quiet", Flag),
    ("--unstable", Flag),
    ("-E", Optional),
    ("-I", Optional),
    ("-N", Optional),
    ("-R", Optional),
    ("-S", Optional),
    ("-W", Optional),
    ("-r", Optional),
    ("--allow-env", Optional),
    ("--allow-ffi", Optional),
    ("--allow-import", Optional),
    ("--allow-net", Optional),
    ("--allow-read", Optional),
    ("--allow-run", Optional),
    ("--allow-sys", Optional),
    ("--allow-write", Optional),
    ("--check", Optional),
    ("--deny-env", Optional),
    ("--deny-net", Optional),
    ("--deny-read", Optional),
    ("--deny-run", Optional),
    ("--deny-write", Optional),
    ("--inspect", Optional),
    ("--inspect-brk", Optional),
    ("--no-check", Optional),
    ("--reload", Optional),
    ("--watch", Optional),
    ("-c", Next),
    ("--cert", Value),
    ("--config", Value),
    ("--import-map", Value),
];

/// `ruby --help`.
const RUBY: [(&str, Form); 6] = [
    ("--disable-gems", Flag),
    ("--jit", Flag),
    ("--yjit", Flag),
    ("--disable", Value),
    ("--enable", Value),
    ("--encoding", Value),
];

/// `man bash`. They work with one dash too, and never with `=`.
const BASH: [(&str, Form); 7] = [
    ("--login", Flag),
    ("--noediting", Flag),
    ("--noprofile", Flag),
    ("--norc", Flag),
    ("--posix", Flag),
    ("--init-file", Next),
    ("--rcfile", Next),
];

/// Names both bash and zsh take after `-o`. Any other word there gives no
/// name, so a script is never taken for an option's name.
const SHELL_OPTIONS: [&str; 10] = [
    "allexport",
    "errexit",
    "ignoreeof",
    "monitor",
    "noclobber",
    "noglob",
    "nounset",
    "pipefail",
    "verbose",
    "xtrace",
];

/// Looks an option up by its whole name and checks the way it is written.
fn long_option(arg: &str, options: &[(&str, Form)]) -> Step {
    let (name, value) = match arg.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (arg, None),
    };
    let Some((_, form)) = options.iter().find(|(option, _)| *option == name) else {
        return Step::Unknown;
    };
    match (form, value) {
        (Flag | Optional, None) => Step::Alone,
        (Next | Value, None) => Step::TakesNext,
        (Optional | Attached | Value, Some(value)) if !value.is_empty() => Step::Alone,
        _ => Step::Unknown,
    }
}

/// Reads short options written together, such as `-Bu`: letters in `flags`,
/// then maybe one in `values`, whose value is the rest of the argument or
/// else the next one.
fn cluster(arg: &str, flags: &str, values: &str) -> Step {
    let letters = &arg[1..];
    let rest = letters.trim_start_matches(|letter| flags.contains(letter));
    match rest.chars().next() {
        None if letters.is_empty() => Step::Unknown,
        None => Step::Alone,
        // Every letter we list is ASCII.
        Some(letter) if values.contains(letter) => {
            if rest.len() == 1 {
                Step::TakesNext
            } else {
                Step::Alone
            }
        }
        Some(_) => Step::Unknown,
    }
}

/// `python3 --help`.
fn python_option(arg: &str) -> Step {
    const FLAGS: &str = "bBdEiIOPqsSuvx";
    let rest = arg[1..].trim_start_matches(|letter| FLAGS.contains(letter));
    if let Some(module) = rest.strip_prefix('m') {
        return Step::Module((!module.is_empty()).then(|| module.to_owned()));
    }
    cluster(arg, FLAGS, "WX")
}

/// `ruby --help`. `-W` and `-K` take one character and then go on reading
/// options (`-W0e` runs code), so only their whole forms are here.
fn ruby_option(arg: &str) -> Step {
    if arg.starts_with("--") {
        return long_option(arg, &RUBY);
    }
    if matches!(arg, "-W" | "-W0" | "-W1" | "-W2" | "-Ku" | "-KU") {
        return Step::Alone;
    }
    if let Some(category) = arg.strip_prefix("-W:") {
        let plain = |byte: u8| byte.is_ascii_lowercase() || matches!(byte, b'-' | b'_');
        return if !category.is_empty() && category.bytes().all(plain) {
            Step::Alone
        } else {
            Step::Unknown
        };
    }
    cluster(arg, "alnpsSUvw", "CEIr")
}

/// `man perlrun`. `-0` takes octal digits and then goes on reading options.
fn perl_option(arg: &str) -> Step {
    if let Some(digits) = arg.strip_prefix("-0") {
        let octal = digits.bytes().all(|byte| matches!(byte, b'0'..=b'7'));
        return if octal && digits.len() <= 3 {
            Step::Alone
        } else {
            Step::Unknown
        };
    }
    // The module is always in the same argument.
    if let Some(module) = arg.strip_prefix("-M").or_else(|| arg.strip_prefix("-m")) {
        return if module.is_empty() {
            Step::Unknown
        } else {
            Step::Alone
        };
    }
    cluster(arg, "aflnpsStTUwWX", "I")
}

/// `man bash`: its own options and those of `set`. `-c` runs the next argument
/// as code, after `-s` the arguments are the script's own, and `-O` takes a
/// word that we could mistake for the script.
fn bash_option(arg: &str, next: Option<&String>) -> Step {
    const FLAGS: &str = "abefhiklmnpruvxBCEHPT";
    if let Some(name) = arg.strip_prefix('-') {
        // `-login` is `--login`, not `-l -o gin`.
        let long = format!("-{arg}");
        if name.starts_with('-') || BASH.iter().any(|(option, _)| *option == long) {
            let arg = if name.starts_with('-') { arg } else { &long };
            return long_option(arg, &BASH);
        }
    }
    // `-o` takes the next argument, whatever letters follow it.
    let Some((before, after)) = arg.split_once('o') else {
        return cluster(arg, FLAGS, "");
    };
    let flags = |letters: &str| letters.chars().all(|letter| FLAGS.contains(letter));
    if flags(&before[1..]) && flags(after) && next.is_some_and(|next| is_shell_option(next)) {
        Step::TakesNext
    } else {
        Step::Unknown
    }
}

/// `man zsh` and `man zshoptions`. The word after `-o` can be in the same
/// argument; `-b` ends the options, and `-O` takes no value.
fn zsh_option(arg: &str, next: Option<&String>) -> Step {
    const FLAGS: &str = "aCdefiklnuvxy";
    let Some((before, after)) = arg.split_once('o') else {
        return cluster(arg, FLAGS, "");
    };
    if !before[1..].chars().all(|letter| FLAGS.contains(letter)) {
        return Step::Unknown;
    }
    if is_shell_option(after) {
        Step::Alone
    } else if after.is_empty() && next.is_some_and(|next| is_shell_option(next)) {
        Step::TakesNext
    } else {
        Step::Unknown
    }
}

fn is_shell_option(name: &str) -> bool {
    SHELL_OPTIONS.contains(&name)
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
        check("bun", &["run", "build.hunter2"], "bun run");
        for args in [
            &["@acme/hunter2"][..],
            &["--bun", "hunter2"],
            &["vite", "build"],
        ] {
            assert_eq!(
                with_argv0("bun", "/opt/bin/bunx", args).as_deref(),
                Some("bunx")
            );
        }
        assert_eq!(name("bun", &["x", "@acme/hunter2"]), None);
        assert_eq!(
            name("deno", &["run", "npm:@acme/hunter2"]).as_deref(),
            Some("deno run")
        );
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
            "ruby",
            &["-W0", "-Ku", "-W:no-deprecated", "app.rb"],
            "app.rb",
        );
        check(
            "perl",
            &["-MHunter2", "-I", "lib", "-w", "app.pl"],
            "app.pl",
        );
        check("bash", &["-eo", "pipefail", "app.sh"], "app.sh");
        check("bash", &["-oe", "pipefail", "app.sh"], "app.sh");
        check("bash", &["--rcfile", "hunter2", "+x", "app.sh"], "app.sh");
        check("bash", &["-login", "app.sh", "hunter2"], "app.sh");
        check(
            "bash",
            &["-noprofile", "-norc", "app.sh", "hunter2"],
            "app.sh",
        );
        check("zsh", &["-f", "app.zsh"], "app.zsh");
        check("zsh", &["-oerrexit", "app.zsh", "hunter2"], "app.zsh");
        check("zsh", &["-fo", "pipefail", "+x", "app.zsh"], "app.zsh");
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
            ("bun", &["--config", "d.js", SECRET]),
            ("bun", &["--filter", "shop", SECRET]),
            ("bun", &["-pe", SECRET]),
            ("deno", &["run", "--ext", "ts", SECRET]),
            ("deno", &["run", "-A=x", SECRET]),
            ("deno", &["-L", "info", SECRET]),
        ];
        for (executable, args) in rows {
            assert_eq!(name(executable, args), None, "{executable} {args:?}");
        }
    }

    /// Per interpreter: options as documented, each complete with its value;
    /// letters that take a value; and options that run code.
    type Documented = (
        &'static str,
        &'static [&'static [&'static str]],
        &'static str,
        &'static [&'static str],
    );
    const DOCUMENTED: [Documented; 8] = [
        (
            "node",
            &[
                &["--no-warnings"],
                &["--inspect"],
                &["--inspect=9229"],
                &["--stack-size=900"],
                &["-r", SECRET],
                &["--require", SECRET],
                &["--import=hunter2"],
            ],
            "",
            &["-e", "--eval", "-p", "--print", "-pe"],
        ),
        (
            "bun",
            &[
                &["--smol"],
                &["--hot"],
                &["--cwd=hunter2"],
                &["-r", SECRET],
                &["--port", SECRET],
                &["run"],
            ],
            "",
            &["-e", "--eval", "-p", "--print"],
        ),
        (
            "deno",
            &[
                &["run"],
                &["-A"],
                &["--allow-net"],
                &["--allow-net=hunter2"],
                &["-c", SECRET],
                &["--cert", SECRET],
            ],
            "",
            &["eval"],
        ),
        (
            "python3",
            &[
                &["-B"],
                &["-Iu"],
                &["-W", SECRET],
                &["-Whunter2"],
                &["-uX", SECRET],
            ],
            "WXm",
            &["-c"],
        ),
        (
            "ruby",
            &[
                &["-w"],
                &["-W0"],
                &["-W"],
                &["-Ku"],
                &["-r", SECRET],
                &["-Ihunter2"],
                &["--enable", SECRET],
                &["--disable=hunter2"],
            ],
            "CEFIirxW:",
            &["-e"],
        ),
        (
            "perl",
            &[
                &["-w"],
                &["-0777"],
                &["-MHunter2"],
                &["-I", SECRET],
                &["-wT"],
            ],
            "ICDFMVdimx",
            &["-e", "-E"],
        ),
        (
            "bash",
            &[
                &["-e"],
                &["-login"],
                &["--norc"],
                &["-rcfile", SECRET],
                &["-euo", "pipefail"],
                &["-oe", "pipefail"],
                &["+x"],
            ],
            "",
            &["-c"],
        ),
        (
            "zsh",
            &[
                &["-f"],
                &["-o", "errexit"],
                &["-xoerrexit"],
                &["+opipefail"],
                &["-dx"],
            ],
            "o",
            &["-c"],
        ),
    ];

    #[test]
    fn no_combination_of_options_shows_a_secret() {
        let clean = |executable: &str, args: &[&str]| {
            let shown = name(executable, args);
            let leaked = shown
                .as_ref()
                .is_some_and(|name| name.to_lowercase().contains(SECRET));
            assert!(!leaked, "{executable} {args:?} shows {shown:?}");
            shown
        };
        for (executable, options, values, code) in DOCUMENTED {
            let mut lines: Vec<Vec<&str>> = vec![Vec::new()];
            let mut from = 0;
            for _ in 0..3 {
                let to = lines.len();
                for line in from..to {
                    for option in options {
                        lines.push([&lines[line], *option].concat());
                    }
                }
                from = to;
            }
            // Every short option there could be, alone and after another.
            let letters: Vec<char> = (' '..='~').collect();
            let mut clusters = Vec::new();
            for &first in &letters {
                clusters.push(format!("-{first}"));
                clusters.push(format!("+{first}"));
                for &second in &letters {
                    clusters.push(format!("-{first}{second}"));
                }
            }
            for line in &lines {
                // As an argument of the script: the script shows, or nothing.
                let shown = clean(executable, &[line, &["app.js", SECRET][..]].concat());
                assert!(
                    shown
                        .as_deref()
                        .is_none_or(|name| matches!(name, "app.js" | "bun run" | "deno run")),
                    "{executable} {line:?} shows {shown:?}"
                );
                // As inline code, and as the value of an unknown option.
                for option in code.iter().chain(&["--password", "--password=x"]) {
                    clean(
                        executable,
                        &[line, &[*option, SECRET, "app.js"][..]].concat(),
                    );
                    clean(executable, &[line, &[*option, SECRET, SECRET][..]].concat());
                }
            }
            // Code behind any other letters, unless one takes the rest of
            // the argument as its value.
            for cluster in clusters {
                if cluster.contains(|letter| values.contains(letter)) {
                    continue;
                }
                for option in code.iter().filter(|option| option.len() == 2) {
                    let option = format!("{cluster}{}", &option[1..]);
                    clean(executable, &[&option, SECRET]);
                    clean(executable, &[&option, SECRET, "app.js"]);
                }
            }
        }
    }

    /// Runs the interpreters of this Mac with every listed option and every
    /// letter, and checks that the script we name is the one they run.
    #[test]
    #[ignore = "runs every interpreter installed, thousands of times"]
    fn the_interpreters_run_the_script_we_name() {
        let interpreters = [
            (
                "node",
                &NODE[..],
                "console.log('RAN ' + process.argv[1].split('/').pop())",
            ),
            ("bun", &BUN[..], "console.log('RAN %')"),
            ("python3", &[], "print('RAN %')"),
            ("ruby", &RUBY[..], "puts('RAN %')"),
            ("/usr/bin/ruby", &RUBY[..], "puts('RAN %')"),
            ("perl", &[], "print(\"RAN %\\n\");"),
            ("/bin/bash", &BASH[..], "echo 'RAN %'"),
            ("bash", &BASH[..], "echo 'RAN %'"),
            ("/bin/sh", &BASH[..], "echo 'RAN %'"),
            ("zsh", &[], "echo 'RAN %'"),
        ];
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    while let Some((executable, options, print)) =
                        interpreters.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                    {
                        compare_with(executable, options, print);
                    }
                });
            }
        });
    }

    fn compare_with(executable: &str, options: &[(&str, Form)], print: &str) {
        use std::process::{Command, Stdio};
        let folder = std::env::temp_dir().join(format!(
            "monirust-run-{}-{}",
            std::process::id(),
            executable.replace('/', "-")
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let words = ["./one.js", "./two.js", "./three.js"];
        for word in words {
            std::fs::write(folder.join(word), print.replace('%', &word[2..])).unwrap();
        }
        let mut tokens: Vec<String> = ["pipefail", "-W0", "-0777", "-Mstrict", "-Ku", "--"]
            .map(str::to_owned)
            .to_vec();
        for (option, _) in options {
            // These wait for something.
            if ["watch", "inspect", "hot"]
                .iter()
                .any(|word| option.contains(word))
            {
                continue;
            }
            tokens.push((*option).to_owned());
            tokens.push(format!("{option}=1"));
            tokens.push(option.replacen("--", "-", 1));
        }
        // An interactive shell would take over the terminal.
        for letter in ('!'..='~').filter(|&letter| letter != 'i') {
            tokens.push(format!("-{letter}"));
            tokens.push(format!("+{letter}"));
            tokens.push(format!("-{letter}pipefail"));
            tokens.push(format!("-e{letter}"));
            tokens.push(format!("-{letter}e"));
        }
        // What `-o`, `-W0` or a dash leave for the next argument matters where
        // letters are read together; node and bun read whole words.
        let alone = matches!(executable, "node" | "bun");
        let seconds = ["", "pipefail", "--", "-e", "-W0", "-o", "-login", "+x"];
        let seconds = if alone { &seconds[..1] } else { &seconds[..] };
        let file = file_name(executable).unwrap();
        let (mut agreed, mut nothing_ran) = (0, Vec::new());
        for first in &tokens {
            for second in seconds {
                let mut args = vec![&**first];
                args.extend((!second.is_empty()).then_some(*second));
                let line = args.join(" ");
                args.extend(words);
                let Some(shown) = name(file, &args) else {
                    continue;
                };
                let output = Command::new(executable)
                    .args(&args)
                    .current_dir(&folder)
                    .env("HOME", &folder)
                    .stdin(Stdio::null())
                    .output();
                let Ok(output) = output else {
                    println!("{executable} is not installed");
                    return;
                };
                let output = String::from_utf8_lossy(&output.stdout).into_owned();
                // The last one: an option can load a file before the script.
                let mut ran = output.lines().filter_map(|line| line.strip_prefix("RAN "));
                match ran.next_back() {
                    Some(ran) => {
                        assert_eq!(shown, ran, "{executable} {args:?}");
                        agreed += 1;
                    }
                    None if second.is_empty() && first.starts_with('-') => nothing_ran.push(line),
                    None => {}
                }
            }
        }
        println!("{executable}: {agreed} agree; options that ran nothing: {nothing_ran:?}");
        let _ = std::fs::remove_dir_all(&folder);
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
        assert_eq!(name("Probe Helper (GPU)", &["--type=gpu-process"]), None);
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
