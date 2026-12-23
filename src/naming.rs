//! Names a process after what it runs, when its executable says little.
//!
//! Three kinds of executable get a better name: one whose file name is only a
//! version (the program's own `argv[0]` names it), an interpreter (its script
//! names it) and a Chromium-style child (`--type=` tells its role).
//!
//! Arguments can hold passwords and tokens, so nothing here copies one as it
//! is. A name is built only from:
//! - the file name of `argv[0]`, for a version-named executable;
//! - the file name of a script that is the very first argument;
//! - a tool and one of its subcommands, both in the list below;
//! - our own word for a known `--type=` value.
//!
//! Options are never interpreted. After one, telling the script from the
//! option's value or from inline code takes the exact grammar of each version
//! of each interpreter, and one mistake there shows an argument. So
//! `python -u app.py` stays `python`, like anything else in doubt.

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
        .then(|| file_name(argv0))
        .flatten()
        .filter(|name| is_program_name(name));
    let program = own.unwrap_or(executable);
    let name = if is_interpreter(program) {
        script_name(program, argv0, args)
    } else if program.ends_with(')') {
        // Helpers of Chromium apps can have the role in their own name.
        None
    } else {
        chromium_role(args).map(|role| format!("{program} ({role})"))
    };
    name.or_else(|| own.map(str::to_owned))
        .filter(|name| name != executable)
}

/// Whether `executable` runs scripts, so its arguments are worth reading.
pub fn is_interpreter(executable: &str) -> bool {
    // Homebrew's and Apple's Python run as `Python`.
    matches!(
        without_version(executable),
        "node" | "bun" | "deno" | "python" | "Python" | "ruby" | "perl" | "sh" | "bash" | "zsh"
    )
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

/// The script `program` runs: its first argument, or nothing.
fn script_name(program: &str, argv0: &str, args: &[String]) -> Option<String> {
    let first = args.first()?;
    let is_script = match without_version(program) {
        // Here the first word can also be a subcommand or a task. Under
        // another name, such as `bunx`, they run packages, not files.
        "bun" | "deno" => file_name(argv0) == Some(program) && is_source_file(first),
        // `node inspect app.js` debugs a script.
        "node" => first != "inspect",
        _ => true,
    };
    if !is_script || first.starts_with(['-', '+']) {
        return None;
    }
    script(first, args.get(1))
}

/// Whether bun and deno would run `arg` as a file, going by how it is written.
/// `npm:` and other schemes name packages.
fn is_source_file(arg: &str) -> bool {
    const EXTENSIONS: [&str; 8] = ["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx"];
    !arg.contains(':')
        && (arg.starts_with(['/', '.'])
            || arg
                .rsplit_once('.')
                .is_some_and(|(_, extension)| EXTENSIONS.contains(&extension)))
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
        check("deno", &["main.ts"], "main.ts");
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
    fn bun_and_deno_name_only_a_first_source_file() {
        check("bun", &["./app", "hunter2"], "app");
        check("deno", &["/work/main.ts", "hunter2"], "main.ts");
        for executable in ["bun", "deno"] {
            for args in [
                &["hunter2"][..],
                &["hunter2.d"],
                &["test", "hunter2.ts"],
                &["serve", "./hunter2"],
                &["serve", "hunter2.ts"],
                &["x", "@acme/hunter2"],
                &["eval", "hunter2.ts"],
                // The word after `run` can be the name of a task instead.
                &["run", "hunter2.ts"],
                &["run", "./hunter2.ts"],
                &["npm:hunter2.js"],
                &["npm:@acme/hunter2.js"],
                &["https://user:hunter2@example.com/mod.ts"],
            ] {
                assert_eq!(name(executable, args), None, "{executable} {args:?}");
            }
        }
        // Run as `bunx`, the first word is a package.
        for args in [&["./hunter2.js"][..], &["@acme/hunter2.js"]] {
            assert_eq!(with_argv0("bun", "/opt/bin/bunx", args), None);
        }
        assert_eq!(with_argv0("deno", "dx", &["hunter2.js"]), None);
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
            ("bun", &["--config", "d.js", SECRET]),
            ("bun", &["--filter", "shop", SECRET]),
            ("bun", &["-pe", SECRET]),
            ("bun", &["serve", "./hunter2"]),
            ("bun", &["serve", "hunter2.ts"]),
            ("bun", &["--bun", "serve", "./hunter2.js"]),
            ("deno", &["run", "--ext", "ts", SECRET]),
            ("deno", &["run", "-A=x", SECRET]),
            ("deno", &["-L", "info", SECRET]),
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
            "node", "bun", "deno", "python3", "Python", "ruby", "perl", "sh", "bash", "zsh",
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
