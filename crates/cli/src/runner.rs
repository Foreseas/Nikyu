use crate::{Context, MAX_INPUT};
use anyhow::{Result, ensure};
use nikyu_core::Format;
use std::{
    ffi::OsString,
    io::{self, IsTerminal, Read, Write},
    path::Path,
    process::{Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// The format `run` selects for a command line. A shell or package runner that
/// starts one simple command (`bash -c "cargo test"`, `npx vitest run`) is judged
/// by that command; the command that is executed stays the one that was given.
fn detect(args: &[OsString]) -> Format {
    detect_in(args, std::env::current_dir().ok().as_deref())
}

/// `detect` for a command that starts in `dir`, where the `package.json` scripts that
/// `npm test` and the like run are found.
fn detect_in(args: &[OsString], dir: Option<&Path>) -> Format {
    detect_command(&resolve(args, dir))
}

/// Whether the command may end in a stack trace; see `resolve` for wrapped commands.
fn may_trace(args: &[OsString]) -> bool {
    // A package script is not followed: it may serve until it is stopped.
    may_trace_command(&resolve(args, None))
}

/// Follows shell and package-runner wrappers (at most three levels) to the command
/// they start; with a `dir`, also `npm test`, `npm run <script>`, `pnpm`, `yarn` and
/// `bun run` of the `package.json` found from there. A wrapper that is not a single simple
/// command is returned as given.
fn resolve(args: &[OsString], dir: Option<&Path>) -> Vec<OsString> {
    let mut command = args.to_vec();
    for _ in 0..5 {
        match inner_command(&command, dir) {
            Some(inner) => command = inner,
            None => break,
        }
    }
    command
}

/// The command that `sh -c`, `pwsh -Command`, `cmd /c`, `npx`, `bunx`, `npm exec`,
/// `yarn exec`, `pnpm exec`, `pnpm dlx`, `yarn dlx`, `bun x`, `uv run`, `uvx` or
/// `uv tool run` starts, if there is exactly one.
fn inner_command(args: &[OsString], dir: Option<&Path>) -> Option<Vec<OsString>> {
    let name = program_name(args.first()?);
    let rest: Vec<String> = args[1..]
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let words = match name.as_str() {
        "sh" | "bash" | "zsh" | "fish" | "dash" | "ash" | "ksh" => posix_shell_words(&rest)?,
        "pwsh" | "powershell" => {
            let mut options = rest.iter();
            loop {
                match options.next()?.to_ascii_lowercase().as_str() {
                    "-nologo" | "-noprofile" | "-nop" | "-noninteractive" | "-noni" => (),
                    "-executionpolicy" | "-ep" => {
                        options.next()?;
                    }
                    "-command" | "-c" => break,
                    _ => return None,
                }
            }
            let script: Vec<&str> = options.map(String::as_str).collect();
            if script.is_empty() {
                return None;
            }
            simple_words(&script.join(" "), true)?
        }
        "cmd" => {
            let mut options = rest.iter();
            loop {
                match options.next()?.to_ascii_lowercase().as_str() {
                    "/d" | "/s" | "/q" => (),
                    "/c" => break,
                    _ => return None,
                }
            }
            let script: Vec<&str> = options.map(String::as_str).collect();
            if script.is_empty() {
                return None;
            }
            simple_words(&script.join(" "), false)?
        }
        "npx" | "bunx" => runner_words(&rest)?,
        "npm" if rest.first().is_some_and(|s| s == "exec") => runner_words(&rest[1..])?,
        "pnpm"
            if rest
                .first()
                .is_some_and(|s| matches!(s.as_str(), "exec" | "dlx")) =>
        {
            runner_words(&rest[1..])?
        }
        "yarn"
            if rest
                .first()
                .is_some_and(|s| matches!(s.as_str(), "exec" | "dlx")) =>
        {
            runner_words(&rest[1..])?
        }
        "bun" if rest.first().is_some_and(|s| s == "x") => runner_words(&rest[1..])?,
        "npm" | "pnpm" | "yarn" | "bun" => package_script_words(&name, &rest, dir?)?,
        "uv" => uv_run_words(&rest).or_else(|| uv_tool_run_words(&rest))?,
        "uvx" => uvx_words(&rest)?,
        "env" => env_words(&rest)?,
        "command" => command_builtin_words(&rest)?,
        "exec" => exec_builtin_words(&rest)?,
        "poetry" => poetry_run_words(&rest)?,
        "pipenv" | "pdm" => subcommand_run_words(&rest)?,
        "hatch" => hatch_run_words(&rest)?,
        "timeout" => timeout_words(&rest)?,
        _ => return None,
    };
    Some(words.into_iter().map(OsString::from).collect())
}

/// Subcommands of pnpm and yarn that are not a script name when written alone.
const MANAGER_COMMANDS: &[&str] = &[
    "add",
    "audit",
    "bin",
    "cache",
    "config",
    "create",
    "dedupe",
    "deploy",
    "dlx",
    "env",
    "exec",
    "fetch",
    "global",
    "help",
    "import",
    "info",
    "init",
    "install",
    "i",
    "licenses",
    "link",
    "list",
    "ls",
    "login",
    "logout",
    "node",
    "outdated",
    "owner",
    "pack",
    "patch",
    "prune",
    "publish",
    "rebuild",
    "remove",
    "rm",
    "root",
    "run",
    "self-update",
    "set",
    "setup",
    "store",
    "tag",
    "team",
    "unlink",
    "up",
    "update",
    "upgrade",
    "version",
    "versions",
    "why",
    "workspace",
    "workspaces",
];

/// The command of the `package.json` script that `npm test`, `npm run build`, `pnpm test`,
/// `yarn lint` or `bun run lint` starts, with the arguments given after the script name.
/// Only flags without a value are skipped (a value could change the directory or the
/// workspace), and a directory or workspace option anywhere before `--` means no
/// script; the script must be one plain command, see `simple_words`.
fn package_script_words(manager: &str, rest: &[String], dir: &Path) -> Option<Vec<String>> {
    // Options of npm, pnpm, yarn and bun that select another directory or workspace.
    const SELECTORS: [&str; 13] = [
        "--prefix",
        "-w",
        "--workspace",
        "--workspaces",
        "-ws",
        "--include-workspace-root",
        "--filter",
        "-F",
        "--dir",
        "-C",
        "-r",
        "--recursive",
        "--cwd",
    ];
    const QUIET: [&str; 6] = [
        "-s",
        "--silent",
        "-q",
        "--quiet",
        "--if-present",
        "--no-color",
    ];
    let skip_flags = |from: usize| {
        from + rest[from..]
            .iter()
            .take_while(|s| QUIET.contains(&s.as_str()))
            .count()
    };
    let at = skip_flags(0);
    let word = rest.get(at)?.as_str();
    let runs = |word: &str| match manager {
        "npm" => matches!(word, "run" | "run-script" | "rum" | "urn"),
        "bun" => word == "run",
        _ => matches!(word, "run" | "run-script"),
    };
    let (name, after) = if runs(word) {
        let at = skip_flags(at + 1);
        (rest.get(at)?.as_str(), at + 1)
    } else if manager != "bun"
        && (matches!(word, "test" | "t") || manager == "npm" && word == "tst")
    {
        ("test", at + 1)
    } else if matches!(manager, "pnpm" | "yarn") && !MANAGER_COMMANDS.contains(&word) {
        (word, at + 1)
    } else {
        return None;
    };
    if name.starts_with('-') {
        return None;
    }
    // After the script name they still reach the package manager.
    let selects = |arg: &String| {
        SELECTORS.contains(&arg.split_once('=').map_or(arg.as_str(), |(flag, _)| flag))
    };
    if rest[after.min(rest.len())..]
        .iter()
        .take_while(|arg| *arg != "--")
        .any(selects)
    {
        return None;
    }
    let script = package_script(dir, name)?;
    let mut words = simple_words(&script, !cfg!(windows))?;
    let extra = &rest[after..];
    words.extend(
        extra
            .strip_prefix(&["--".to_owned()])
            .unwrap_or(extra)
            .iter()
            .cloned(),
    );
    Some(words)
}

/// The text of `scripts.<name>` in the `package.json` of `dir` or of its nearest parent
/// that has one.
fn package_script(dir: &Path, name: &str) -> Option<String> {
    let file = dir
        .ancestors()
        .map(|d| d.join("package.json"))
        .find(|f| f.is_file())?;
    // A manifest is a few KiB; anything huge is not one.
    if std::fs::metadata(&file).ok()?.len() > 1 << 20 {
        return None;
    }
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    manifest
        .get("scripts")?
        .get(name)?
        .as_str()
        .map(str::to_owned)
}

/// The command after the flags of `npx`, `bunx`, `npm exec`, `yarn exec`, `pnpm exec`,
/// `pnpm dlx`, `yarn dlx` or `bun x`. Only flags without a value are skipped; any other
/// flag means the command is not found reliably.
fn runner_words(rest: &[String]) -> Option<Vec<String>> {
    let command = rest.iter().position(|s| {
        !matches!(
            s.as_str(),
            "-y" | "--yes" | "--no" | "-q" | "--quiet" | "--no-install" | "--prefer-offline" | "--"
        )
    })?;
    let words = &rest[command..];
    (!words[0].starts_with('-')).then(|| words.to_vec())
}

/// The words of a script that is one plain command: leading `NAME=value` assignments
/// are skipped and a trailing `2>&1` is dropped. A pipe, another redirect, `&`, `;`, a
/// subshell, a variable, a backtick or a line break outside quotes means more than one
/// command or a command that cannot be read reliably, so there is no answer; inside
/// double quotes only `$` and the backtick do. Quotes group words and are removed;
/// backslashes are literal, so Windows paths stay intact. `single_quotes` is false for
/// `cmd`, where a single quote is an ordinary character.
const POSIX_SHELL_LONG_OPTS: &[&str] =
    &["--login", "--noprofile", "--norc", "--posix", "--no-config"];
const POSIX_SHELL_UNSAFE_SHORT: &[u8] = b"insxv";
const POSIX_SHELL_REJECTED_O_OPTS: &[&str] = &["xtrace", "verbose", "noexec"];

fn posix_shell_short_cluster_safe(letters: &str) -> bool {
    !letters.is_empty()
        && letters.bytes().all(|b| b.is_ascii_lowercase())
        && !letters
            .bytes()
            .any(|b| POSIX_SHELL_UNSAFE_SHORT.contains(&b))
}

/// The command that `sh`/`bash`/`zsh`/`fish`/`dash`/`ash`/`ksh` runs with `-c` after
/// recognized separate, long and `-o` options.
fn posix_shell_words(rest: &[String]) -> Option<Vec<String>> {
    let mut i = 0;
    while i < rest.len() {
        let arg = rest[i].as_str();
        if POSIX_SHELL_LONG_OPTS.contains(&arg) {
            i += 1;
            continue;
        }
        if arg == "-o" {
            i += 1;
            let opt = rest.get(i)?;
            if POSIX_SHELL_REJECTED_O_OPTS.contains(&opt.as_str()) {
                return None;
            }
            i += 1;
            continue;
        }
        let combined = arg.strip_prefix('-')?;
        if combined.is_empty() || arg.starts_with("--") {
            return None;
        }
        if combined.contains('o') && combined.contains('c') {
            return None;
        }
        if !posix_shell_short_cluster_safe(combined) {
            return None;
        }
        if combined.contains('o') && !combined.ends_with('o') {
            return None;
        }
        if combined.contains('c') {
            i += 1;
            if rest.get(i).is_some_and(|s| s == "--") {
                i += 1;
            }
            let script = rest.get(i)?;
            if i + 1 != rest.len() {
                return None;
            }
            return simple_words(script, true);
        }
        if combined.ends_with('o') {
            i += 1;
            let opt = rest.get(i)?;
            if POSIX_SHELL_REJECTED_O_OPTS.contains(&opt.as_str()) {
                return None;
            }
            i += 1;
            continue;
        }
        i += 1;
    }
    None
}

/// Whether `word` is a POSIX shell environment assignment (`NAME=VALUE`).
fn is_env_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The command that `env` runs after recognized options (`-i`, `-u NAME`, `-C DIR`,
/// `--`) and `KEY=VALUE` assignments. Unknown options or bare `env` return `None`.
fn env_words(rest: &[String]) -> Option<Vec<String>> {
    let mut i = 0;
    let mut options_done = false;
    while i < rest.len() {
        let arg = rest[i].as_str();
        if !options_done && arg == "--" {
            options_done = true;
            i += 1;
            continue;
        }
        if !options_done && arg.starts_with('-') && arg.len() > 1 {
            match arg {
                "-i" | "--ignore-environment" | "-0" | "--null" | "-v" | "--debug" => {
                    i += 1;
                }
                "-u" | "--unset" | "-C" | "--chdir" => {
                    i += 2;
                    if i > rest.len() {
                        return None;
                    }
                }
                other
                    if other.starts_with("--unset=")
                        || other.starts_with("--chdir=")
                        || other.starts_with("-u")
                        || other.starts_with("-C") =>
                {
                    i += 1;
                }
                _ => return None,
            }
            continue;
        }
        if is_env_assignment(arg) {
            i += 1;
            continue;
        }
        return Some(rest[i..].to_vec());
    }
    None
}

/// The command that POSIX `command [-p] [--] CMD...` runs. Query flags (`-v`, `-V`)
/// print a path instead of running the command and return `None`.
fn command_builtin_words(rest: &[String]) -> Option<Vec<String>> {
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "-p" => i += 1,
            "--" => {
                i += 1;
                break;
            }
            arg if arg.starts_with('-') && arg.len() > 1 => return None,
            _ => break,
        }
    }
    (i < rest.len()).then(|| rest[i..].to_vec())
}

/// The command that shell `exec [-c] [-l] [-a NAME] [--] CMD...` runs.
fn exec_builtin_words(rest: &[String]) -> Option<Vec<String>> {
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "-c" | "-l" => i += 1,
            "-a" => {
                i += 2;
                if i > rest.len() {
                    return None;
                }
            }
            "--" => {
                i += 1;
                break;
            }
            arg if arg.starts_with('-') && arg.len() > 1 => return None,
            _ => break,
        }
    }
    (i < rest.len()).then(|| rest[i..].to_vec())
}

/// The command that `poetry [global options] run [--] CMD...` runs.
fn poetry_run_words(rest: &[String]) -> Option<Vec<String>> {
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "run" => {
                i += 1;
                if rest.get(i).is_some_and(|s| s == "--") {
                    i += 1;
                }
                return (i < rest.len()).then(|| rest[i..].to_vec());
            }
            "-q" | "--quiet" | "-n" | "--no-interaction" | "--no-ansi" | "--ansi" | "-v"
            | "-vv" | "-vvv" | "--verbose" => i += 1,
            "-C" | "--directory" | "-P" | "--project" => {
                i += 2;
                if i > rest.len() {
                    return None;
                }
            }
            arg if arg.starts_with("--directory=") || arg.starts_with("--project=") => i += 1,
            _ => return None,
        }
    }
    None
}

/// The command that `<tool> run [--] CMD...` (`pipenv run`, `pdm run`) runs.
fn subcommand_run_words(rest: &[String]) -> Option<Vec<String>> {
    if rest.first().map(String::as_str) != Some("run") {
        return None;
    }
    let mut i = 1;
    if rest.get(i).is_some_and(|s| s == "--") {
        i += 1;
    }
    (i < rest.len()).then(|| rest[i..].to_vec())
}

/// The command that `hatch run [--] CMD...` runs (leaving `env:script` specs raw).
fn hatch_run_words(rest: &[String]) -> Option<Vec<String>> {
    let words = subcommand_run_words(rest)?;
    if words.first().is_some_and(|w| w.contains(':')) {
        return None;
    }
    Some(words)
}

/// The command that GNU `timeout [options] DURATION CMD...` runs.
fn timeout_words(rest: &[String]) -> Option<Vec<String>> {
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--preserve-status" | "--foreground" | "-v" | "--verbose" => i += 1,
            "-k" | "--kill-after" | "-s" | "--signal" => {
                i += 2;
                if i > rest.len() {
                    return None;
                }
            }
            arg if arg.starts_with("--kill-after=") || arg.starts_with("--signal=") => i += 1,
            "--" => {
                i += 1;
                break;
            }
            arg if arg.starts_with('-') => return None,
            _ => break,
        }
    }
    // Expect a non-empty duration token followed by at least the command name.
    let duration = rest.get(i)?;
    if duration.is_empty() || duration.starts_with('-') {
        return None;
    }
    let cmd_start = i + 1;
    (cmd_start < rest.len()).then(|| rest[cmd_start..].to_vec())
}

fn simple_words(script: &str, single_quotes: bool) -> Option<Vec<String>> {
    let script = script.trim();
    let script = script.strip_suffix("2>&1").map_or(script, str::trim_end);
    if script.contains(['\n', '\r']) || script.contains("\\\"") || script.contains("\\'") {
        return None;
    }
    let (mut words, mut word) = (Vec::new(), String::new());
    let (mut quote, mut started) = (None, false);
    for c in script.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '$' | '`') => return None,
            (Some(_), c) => word.push(c),
            (None, '"') => {
                quote = Some(c);
                started = true;
            }
            (None, '\'') if single_quotes => {
                quote = Some(c);
                started = true;
            }
            (None, '|' | '&' | ';' | '<' | '>' | '(' | ')' | '{' | '}' | '$' | '`') => return None,
            (None, c) if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, c) => {
                word.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if started {
        words.push(word);
    }
    let first = words.iter().position(|w| !is_env_assignment(w))?;
    Some(words.split_off(first))
}

/// Whether a lone `-w` on this program should force raw passthrough because it
/// means watch or workspace (`tsc`, package managers) rather than something
/// else (`git --ignore-all-space`, `uv run --with`, `uvx --with`).
fn dash_w_forces_raw(name: &str) -> bool {
    match name {
        "git" | "uv" | "uvx" => false,
        "tsc" | "vitest" | "eslint" | "npm" | "pnpm" | "yarn" | "bun" => true,
        _ => true,
    }
}

fn has_interactive_run_flags(name: &str, rest: &[std::borrow::Cow<'_, str>]) -> bool {
    rest.iter()
        .any(|s| matches!(s.as_ref(), "--pdb" | "--trace" | "--watch" | "--ui"))
        || rest.iter().any(|s| s.as_ref() == "-w") && dash_w_forces_raw(name)
}

fn detect_command(args: &[OsString]) -> Format {
    let name = program_name(&args[0]);
    let rest: Vec<_> = args[1..].iter().map(|s| s.to_string_lossy()).collect();
    if has_interactive_run_flags(&name, &rest) {
        return Format::Raw;
    }
    if is_pytest(&name, &rest) {
        return if pytest_prints_report(&name, &rest) {
            Format::Pytest
        } else {
            Format::Raw
        };
    }
    if runs_python_module(&name, &rest, "unittest") {
        return if unittest_prints_report(&name, &rest) {
            Format::Unittest
        } else {
            Format::Raw
        };
    }
    if is_pip_install(&name, &rest) {
        return Format::Pip;
    }
    if is_pip_list(&name, &rest) {
        return Format::PipList;
    }
    if is_pip_freeze(&name, &rest) {
        return Format::PipFreeze;
    }
    if is_uv_tree(&name, &rest) {
        return Format::UvTree;
    }
    if let Some(after) = python_after_module(&name, &rest, "mypy") {
        return if mypy_prints_text(after) {
            Format::Mypy
        } else {
            Format::Raw
        };
    }
    if let Some(after) = python_after_module(&name, &rest, "ruff") {
        return if after.first().is_some_and(|s| s.as_ref() == "check") && ruff_prints_text(after) {
            Format::Ruff
        } else {
            Format::Raw
        };
    }
    let first = rest
        .iter()
        .find(|s| !s.starts_with('-'))
        .map(|s| s.as_ref());
    match name.as_str() {
        "tsc" if tsc_prints_report(&rest) => Format::Tsc,
        "mypy" if mypy_prints_text(&rest) => Format::Mypy,
        "eslint" if eslint_prints_stylish(&rest) && eslint_prints_report(&rest) => Format::Eslint,
        "pnpm" => pnpm_format(&rest),
        "yarn" => yarn_format(&rest),
        "bun" if first == Some("test") && bun_test_prints_text(&rest) && bun_test_runs(&rest) => {
            Format::Bun
        }
        "vitest"
            if rest.iter().any(|s| s == "run")
                && vitest_prints_text(&rest)
                && vitest_run_prints_report(&rest) =>
        {
            Format::Vitest
        }
        "ruff" if rest.first().is_some_and(|s| s == "check") && ruff_prints_text(&rest) => {
            Format::Ruff
        }
        "go" if go_subcommand_args(&rest, "test").is_some_and(go_test_prints_text) => {
            Format::GoTest
        }
        "go" if go_subcommand_args(&rest, "list").is_some_and(go_list_is_plain_modules_all) => {
            Format::GoList
        }
        "node" | "nodejs"
            if rest.iter().any(|s| s.as_ref() == "--test")
                && node_test_prints_spec(&rest)
                && node_test_runs(&rest) =>
        {
            Format::NodeTest
        }
        "dotnet" if dotnet_verb_and_after(&rest).is_some() && !dotnet_has_help_flag(&rest) => {
            Format::Dotnet
        }
        "git" => git_format(&rest),
        "npm" => npm_format(&rest),
        "cargo" => match cargo_subcommand_and_after(&rest) {
            Some((sub, after))
                if matches!(sub, "test" | "t" | "build" | "b" | "check" | "c" | "clippy")
                    && !cargo_has_help_flag(sub, after)
                    && !after.iter().any(|s| {
                        matches!(s.as_ref(), "--nocapture" | "--no-capture" | "--show-output")
                    })
                    && cargo_prints_text(after) =>
            {
                Format::Cargo
            }
            Some(("tree", after)) if cargo_tree_is_default_view(after) => Format::CargoTree,
            _ => Format::Raw,
        },
        _ => Format::Raw,
    }
}

/// Whether `bun test` prints its default console output rather than a structured or
/// compact reporter (`--reporter=junit`, `--reporter dots`, `--reporter-outfile`).
fn bun_test_prints_text(rest: &[std::borrow::Cow<'_, str>]) -> bool {
    rest.iter().enumerate().all(|(i, s)| match s.as_ref() {
        "--reporter" => rest.get(i + 1).is_some_and(|r| r == "default"),
        "--reporter-outfile" => false,
        other => {
            !other.starts_with("--reporter-outfile=")
                && other
                    .strip_prefix("--reporter=")
                    .is_none_or(|r| r == "default")
        }
    })
}

/// Whether no argument before `--` is one of `info_flags`, skipping the argument after
/// each of `value_flags` so that an option value is never read as a flag.
fn has_no_info_flag(rest: &Args<'_>, info_flags: &[&str], value_flags: &[&str]) -> bool {
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_ref();
        if a == "--" {
            break;
        }
        if info_flags.contains(&a) {
            return false;
        }
        i += if value_flags.contains(&a) { 2 } else { 1 };
    }
    true
}

/// Whether pytest runs tests rather than printing help, its version, or the list of
/// fixtures or markers. `rest` holds the arguments of `name`, which may be a Python
/// interpreter running `-m pytest`.
fn pytest_prints_report(name: &str, rest: &Args<'_>) -> bool {
    const INFO_FLAGS: &[&str] = &[
        "-h",
        "--help",
        "-V",
        "--version",
        "--fixtures",
        "--funcargs",
        "--fixtures-per-test",
        "--markers",
    ];
    const VALUE_FLAGS: &[&str] = &[
        "-k",
        "-m",
        "-p",
        "-c",
        "-o",
        "-W",
        "-r",
        "-n",
        "--config-file",
        "--override-ini",
        "--rootdir",
        "--basetemp",
        "--deselect",
        "--ignore",
        "--ignore-glob",
        "--confcutdir",
        "--import-mode",
        "--maxfail",
        "--capture",
        "--durations",
        "--durations-min",
        "--verbosity",
        "--tb",
        "--show-capture",
        "--color",
        "--code-highlight",
        "--pastebin",
        "--junit-xml",
        "--junitxml",
        "--junit-prefix",
        "--max-warnings",
        "--pythonwarnings",
        "--report-chars",
        "--assert",
        "--pdbcls",
        "--doctest-report",
        "--doctest-glob",
        "--lfnf",
        "--last-failed-no-failures",
        "--log-level",
        "--log-format",
        "--log-date-format",
        "--log-cli-level",
        "--log-cli-format",
        "--log-cli-date-format",
        "--log-file",
        "--log-file-mode",
        "--log-file-level",
        "--log-file-format",
        "--log-file-date-format",
        "--log-auto-indent",
        "--log-disable",
    ];
    let args = if matches!(name, "pytest" | "py.test") {
        rest
    } else {
        python_after_module(name, rest, "pytest").unwrap_or(rest)
    };
    has_no_info_flag(args, INFO_FLAGS, VALUE_FLAGS)
}

/// Whether `python -m unittest` runs tests rather than printing help. `rest` holds
/// the arguments of `name`, which is a Python interpreter running `-m unittest`.
/// Scanning starts after the module name so interpreter option values are ignored.
fn unittest_prints_report(name: &str, rest: &Args<'_>) -> bool {
    const INFO_FLAGS: &[&str] = &["-h", "--help"];
    // Value-taking options from `python3 -m unittest --help` and
    // `python3 -m unittest discover --help`.
    const VALUE_FLAGS: &[&str] = &[
        "-k",
        "--durations",
        "-s",
        "--start-directory",
        "-p",
        "--pattern",
        "-t",
        "--top-level-directory",
    ];
    let args = python_after_module(name, rest, "unittest").unwrap_or(rest);
    has_no_info_flag(args, INFO_FLAGS, VALUE_FLAGS)
}

/// Whether `vitest run` runs tests rather than printing help or its version.
fn vitest_run_prints_report(rest: &Args<'_>) -> bool {
    // Required `<value>` options from vitest `cli-config.ts` at 93d42715, plus
    // shorthands and cac kebab-case aliases (hyphens within a dotted segment).
    const VALUE_FLAGS: &[&str] = &[
        "-c",
        "-p",
        "-r",
        "-t",
        "--attachments-dir",
        "--attachmentsDir",
        "--browser",
        "--browser.connect-timeout",
        "--browser.connectTimeout",
        "--browser.details-panel-position",
        "--browser.detailsPanelPosition",
        "--browser.locators",
        "--browser.name",
        "--browser.trace",
        "--browser.trace-view.mode",
        "--browser.traceView.mode",
        "--config",
        "--config-loader",
        "--configLoader",
        "--coverage.changed",
        "--coverage.custom-provider-module",
        "--coverage.customProviderModule",
        "--coverage.exclude",
        "--coverage.html-dir",
        "--coverage.htmlDir",
        "--coverage.ignore-class-methods",
        "--coverage.ignoreClassMethods",
        "--coverage.include",
        "--coverage.processing-concurrency",
        "--coverage.processingConcurrency",
        "--coverage.provider",
        "--coverage.reporter",
        "--coverage.reports-directory",
        "--coverage.reportsDirectory",
        "--coverage.thresholds.auto-update",
        "--coverage.thresholds.autoUpdate",
        "--coverage.thresholds.branches",
        "--coverage.thresholds.functions",
        "--coverage.thresholds.lines",
        "--coverage.thresholds.mcdc",
        "--coverage.thresholds.per-file",
        "--coverage.thresholds.perFile",
        "--coverage.thresholds.statements",
        "--coverage.watermarks.branches",
        "--coverage.watermarks.functions",
        "--coverage.watermarks.lines",
        "--coverage.watermarks.mcdc",
        "--coverage.watermarks.statements",
        "--diff",
        "--diff.a-annotation",
        "--diff.a-indicator",
        "--diff.aAnnotation",
        "--diff.aIndicator",
        "--diff.b-annotation",
        "--diff.b-indicator",
        "--diff.bAnnotation",
        "--diff.bIndicator",
        "--diff.common-indicator",
        "--diff.commonIndicator",
        "--diff.context-lines",
        "--diff.contextLines",
        "--diff.empty-first-or-last-line-placeholder",
        "--diff.emptyFirstOrLastLinePlaceholder",
        "--diff.max-depth",
        "--diff.maxDepth",
        "--diff.truncate-annotation",
        "--diff.truncate-threshold",
        "--diff.truncateAnnotation",
        "--diff.truncateThreshold",
        "--dir",
        "--environment",
        "--exclude",
        "--exec-argv",
        "--execArgv",
        "--expect.poll.interval",
        "--expect.poll.timeout",
        "--experimental",
        "--experimental.vcs-provider",
        "--experimental.vcsProvider",
        "--fs-module-cache-path",
        "--fsModuleCachePath",
        "--hook-timeout",
        "--hookTimeout",
        "--import-durations.limit",
        "--import-durations.print",
        "--import-durations.thresholds.danger",
        "--import-durations.thresholds.warn",
        "--importDurations.limit",
        "--importDurations.print",
        "--importDurations.thresholds.danger",
        "--importDurations.thresholds.warn",
        "--max-concurrency",
        "--max-workers",
        "--maxConcurrency",
        "--maxWorkers",
        "--mode",
        "--open-telemetry.browser-sdk-path",
        "--open-telemetry.browserSdkPath",
        "--open-telemetry.sdk-path",
        "--open-telemetry.sdkPath",
        "--openTelemetry.browser-sdk-path",
        "--openTelemetry.browserSdkPath",
        "--openTelemetry.sdk-path",
        "--openTelemetry.sdkPath",
        "--output-file",
        "--outputFile",
        "--pool",
        "--project",
        "--repeats",
        "--replay-seed",
        "--replaySeed",
        "--reporter",
        "--retry",
        "--retry.condition",
        "--retry.count",
        "--retry.delay",
        "--root",
        "--seed",
        "--sequence",
        "--sequence.hooks",
        "--sequence.seed",
        "--sequence.setup-files",
        "--sequence.setupFiles",
        "--shard",
        "--slow-test-threshold",
        "--slowTestThreshold",
        "--tags-filter",
        "--tagsFilter",
        "--teardown-timeout",
        "--teardownTimeout",
        "--test-name-pattern",
        "--test-timeout",
        "--testNamePattern",
        "--testTimeout",
        "--typecheck.checker",
        "--typecheck.spawn-timeout",
        "--typecheck.spawnTimeout",
        "--typecheck.tsconfig",
        "--vm-memory-limit",
        "--vmMemoryLimit",
    ];
    has_no_info_flag(rest, &["-h", "--help", "-v", "--version"], VALUE_FLAGS)
}

/// Whether `bun test` runs tests rather than printing help.
fn bun_test_runs(rest: &Args<'_>) -> bool {
    // Required `<STR>`/`<NUMBER>`/`<INT>` options from bun `TEST_PARAMS` in
    // `src/runtime/cli/Arguments.rs` at 57894d85 (`src/cli` is a symlink; the
    // former `Arguments.zig` is gone). `-u` is `--update-snapshots` for `test`.
    const VALUE_FLAGS: &[&str] = &[
        "-d",
        "-e",
        "-l",
        "-p",
        "-r",
        "-t",
        "--aot-checked",
        "--aot-decode-crash-report",
        "--aot-graph-fd",
        "--conditions",
        "--console-depth",
        "--coverage-dir",
        "--coverage-reporter",
        "--cpu-prof-dir",
        "--cpu-prof-interval",
        "--cpu-prof-name",
        "--cron-period",
        "--cron-title",
        "--cwd",
        "--define",
        "--disable-warning",
        "--dns-result-order",
        "--drop",
        "--env-file",
        "--environment",
        "--eval",
        "--extension-order",
        "--feature",
        "--fetch-preconnect",
        "--files-from",
        "--grep",
        "--heap-prof-dir",
        "--heap-prof-interval",
        "--heap-prof-name",
        "--import",
        "--install",
        "--jsx-factory",
        "--jsx-fragment",
        "--jsx-import-source",
        "--jsx-runtime",
        "--loader",
        "--main-fields",
        "--max-concurrency",
        "--max-http-header-size",
        "--network-family-autoselection-attempt-timeout",
        "--origin",
        "--parallel-delay",
        "--path-ignore-patterns",
        "--port",
        "--preload",
        "--print",
        "--redirect-warnings",
        "--reporter",
        "--reporter-junit-suites",
        "--reporter-outfile",
        "--require",
        "--rerun-each",
        "--retry",
        "--seed",
        "--shard",
        "--stack-trace-limit",
        "--test-name-pattern",
        "--timeout",
        "--timings",
        "--title",
        "--tls-keylog",
        "--trace-event-categories",
        "--trace-event-file-pattern",
        "--tsconfig-override",
        "--unhandled-rejections",
        "--user-agent",
        "--watch-kill-signal",
    ];
    has_no_info_flag(rest, &["-h", "--help"], VALUE_FLAGS)
}

/// Whether `tsc` prints a compiler report rather than help, version, or other info output.
fn tsc_prints_report(rest: &Args<'_>) -> bool {
    const VALUE_FLAGS: &[&str] = &[
        "-p",
        "--project",
        "--outDir",
        "--outFile",
        "--rootDir",
        "--target",
        "-t",
        "--module",
        "-m",
        "--lib",
        "--jsx",
    ];
    const VALUE_EQ_PREFIXES: &[&str] = &[
        "--project=",
        "--outDir=",
        "--outFile=",
        "--rootDir=",
        "--target=",
        "--module=",
        "--lib=",
        "--jsx=",
    ];
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_ref();
        if matches!(a, "-h" | "--help" | "-?" | "-v" | "--version")
            || a.eq_ignore_ascii_case("--all")
            || a.eq_ignore_ascii_case("--init")
            || a.eq_ignore_ascii_case("--showconfig")
            || a.eq_ignore_ascii_case("--listfilesonly")
        {
            return false;
        }
        if VALUE_FLAGS.contains(&a) {
            i += 1;
            if i < rest.len() {
                i += 1;
            }
            continue;
        }
        if VALUE_EQ_PREFIXES.iter().any(|prefix| a.starts_with(prefix)) {
            i += 1;
            continue;
        }
        i += 1;
    }
    true
}

/// Whether `eslint` prints a lint report rather than help, version, or other info output.
/// Scanning stops at `--`; file names after it are not inspected.
fn eslint_prints_report(rest: &Args<'_>) -> bool {
    const VALUE_FLAGS: &[&str] = &[
        "-c",
        "--config",
        "-f",
        "--format",
        "-o",
        "--output-file",
        "--ext",
        "--rule",
        "--plugin",
        "--parser",
        "--ignore-pattern",
        "--resolve-plugins-relative-to",
        "--max-warnings",
        "--cache-location",
    ];
    const VALUE_EQ_PREFIXES: &[&str] = &[
        "--config=",
        "--format=",
        "--output-file=",
        "--ext=",
        "--rule=",
        "--plugin=",
        "--parser=",
        "--ignore-pattern=",
        "--resolve-plugins-relative-to=",
        "--max-warnings=",
        "--cache-location=",
    ];
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_ref();
        if a == "--" {
            break;
        }
        if matches!(
            a,
            "-h" | "--help" | "-v" | "--version" | "--init" | "--env-info"
        ) || a == "--print-config"
            || a.starts_with("--print-config=")
        {
            return false;
        }
        if VALUE_FLAGS.contains(&a) {
            i += 1;
            if i < rest.len() {
                i += 1;
            }
            continue;
        }
        if VALUE_EQ_PREFIXES.iter().any(|prefix| a.starts_with(prefix)) {
            i += 1;
            continue;
        }
        i += 1;
    }
    true
}

/// Whether `eslint` prints its default stylish report: no `--format` or `-f`, or one that
/// names `stylish`.
fn eslint_prints_stylish(rest: &[std::borrow::Cow<'_, str>]) -> bool {
    rest.iter().enumerate().all(|(i, s)| match s.as_ref() {
        "-f" | "--format" => rest.get(i + 1).is_some_and(|f| f == "stylish"),
        other => other
            .strip_prefix("--format=")
            .is_none_or(|format| format == "stylish"),
    })
}

/// Whether every named option is absent or has a value accepted by `ok`.
/// `--flag value` and `--flag=value` are both checked; a missing value fails.
fn every_option_value(
    rest: &[std::borrow::Cow<'_, str>],
    flag: &str,
    ok: impl Fn(&str) -> bool,
) -> bool {
    let eq = format!("{flag}=");
    rest.iter().enumerate().all(|(i, s)| match s.as_ref() {
        name if name == flag => rest.get(i + 1).is_some_and(|value| ok(value)),
        other => other.strip_prefix(&eq).is_none_or(&ok),
    })
}

/// Whether `ruff check` prints a lint report rather than help, settings, or file lists.
/// Scanning stops at `--`; paths after it are not inspected.
fn ruff_check_prints_report(rest: &Args<'_>) -> bool {
    const VALUE_FLAGS: &[&str] = &["--config", "--select", "--extend-select"];
    const VALUE_EQ_PREFIXES: &[&str] = &["--config=", "--select=", "--extend-select="];
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_ref();
        if a == "--" {
            break;
        }
        if matches!(a, "-h" | "--help" | "--show-settings" | "--show-files") {
            return false;
        }
        if VALUE_FLAGS.contains(&a) {
            i += 1;
            if i < rest.len() {
                i += 1;
            }
            continue;
        }
        if VALUE_EQ_PREFIXES.iter().any(|prefix| a.starts_with(prefix)) {
            i += 1;
            continue;
        }
        i += 1;
    }
    true
}

/// Whether `ruff check` prints a human text report: not help or info output, and no
/// `--output-format`, or one that names `full`, `concise` or `grouped`.
fn ruff_prints_text(rest: &[std::borrow::Cow<'_, str>]) -> bool {
    ruff_check_prints_report(rest)
        && every_option_value(rest, "--output-format", |format| {
            matches!(format, "full" | "concise" | "grouped")
        })
}

/// Whether Cargo prints human diagnostics: no `--message-format`, or one whose
/// comma-separated tokens all have a value and none starts with `json`.
fn cargo_prints_text(rest: &[std::borrow::Cow<'_, str>]) -> bool {
    every_option_value(rest, "--message-format", |format| {
        !format.is_empty() && format.split(',').all(|token| !token.starts_with("json"))
    }) && every_option_value(rest, "--format", |format| format == "pretty")
}

type Args<'a> = [std::borrow::Cow<'a, str>];

const PNPM_VALUE_FLAGS: &[&str] = &[
    "-C",
    "--dir",
    "-F",
    "--filter",
    "--loglevel",
    "--store-dir",
    "--config",
];
const PNPM_ATTACHED_SHORT: &[&str] = &["-C", "-F"];

const YARN_VALUE_FLAGS: &[&str] = &[
    "--cwd",
    "--modules-folder",
    "--cache-folder",
    "--global-folder",
    "--link-folder",
    "--preferred-cache-folder",
    "--use-yarnrc",
    "--registry",
    "--proxy",
    "--https-proxy",
    "--network-timeout",
    "--network-concurrency",
    "--mutex",
];
const YARN_ATTACHED_SHORT: &[&str] = &[];

const NPM_VALUE_FLAGS: &[&str] = &["--prefix", "-C", "--loglevel", "--userconfig", "--cache"];
const NPM_ATTACHED_SHORT: &[&str] = &["-C"];

fn is_help_or_version_flag(arg: &str) -> bool {
    matches!(arg, "-h" | "--help" | "-v" | "--version")
        || (arg.starts_with('-')
            && !arg.starts_with("--")
            && arg.len() > 1
            && arg[1..].bytes().any(|b| matches!(b, b'h' | b'v')))
}

/// Whether `args` request help or version output before any `--`.
fn has_help_or_version_before_double_dash(
    args: &Args<'_>,
    value_flags: &[&str],
    attached_short: &[&str],
) -> bool {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_ref();
        if arg == "--" {
            return false;
        }
        if value_flags.contains(&arg) {
            i += 2;
            continue;
        }
        if value_flags
            .iter()
            .any(|f| f.starts_with("--") && arg.starts_with(&format!("{f}=")))
            || attached_short
                .iter()
                .any(|f| arg.starts_with(f) && arg.len() > f.len())
        {
            i += 1;
            continue;
        }
        if is_help_or_version_flag(arg) {
            return true;
        }
        i += 1;
    }
    false
}

/// The `npm` / `pnpm` subcommand, the global flag tokens before it (option
/// values excluded), and the arguments after it. `--`, help/version flags, and
/// a value-taking flag with no value return `None` so those stay raw. Valid
/// flags with no subcommand return `Some(None)`.
fn package_manager_subcommand<'a>(
    rest: &'a Args<'a>,
    value_flags: &[&str],
    attached_short: &[&str],
) -> Option<Option<(&'a str, Vec<&'a str>, &'a Args<'a>)>> {
    let mut flags = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let arg = rest[i].as_ref();
        if arg == "--" {
            return None;
        }
        if value_flags.contains(&arg) {
            rest.get(i + 1)?;
            i += 2;
            continue;
        }
        if value_flags
            .iter()
            .any(|f| f.starts_with("--") && arg.starts_with(&format!("{f}=")))
            || attached_short
                .iter()
                .any(|f| arg.starts_with(f) && arg.len() > f.len())
        {
            i += 1;
            continue;
        }
        if is_help_or_version_flag(arg) {
            return None;
        }
        if arg.starts_with('-') {
            flags.push(arg);
            i += 1;
            continue;
        }
        return Some(Some((arg, flags, &rest[i + 1..])));
    }
    Some(None)
}

fn pnpm_format(rest: &Args<'_>) -> Format {
    let Some(Some((sub, flags, after))) =
        package_manager_subcommand(rest, PNPM_VALUE_FLAGS, PNPM_ATTACHED_SHORT)
    else {
        return Format::Raw;
    };
    if has_help_or_version_before_double_dash(after, PNPM_VALUE_FLAGS, PNPM_ATTACHED_SHORT) {
        return Format::Raw;
    }
    match sub {
        "install" | "i" | "add" | "update" | "up" | "upgrade" | "remove" | "rm" | "uninstall"
        | "un" | "dedupe" | "fetch" | "rebuild" => Format::Pnpm,
        "ls" | "list" if pnpm_ls_is_default_view(&flags, after) => Format::PnpmLs,
        _ => Format::Raw,
    }
}

/// Whether `pnpm ls` / `pnpm list` prints its default tree view rather than
/// machine-readable (`--json`, `-P`/`--parseable`), long (`--long`),
/// explicit-depth (`--depth`), or project-only (`--only-projects`) output.
fn pnpm_ls_is_default_view(flags: &[&str], after: &Args<'_>) -> bool {
    flags
        .iter()
        .copied()
        .chain(after.iter().map(AsRef::as_ref).take_while(|a| *a != "--"))
        .all(|s| {
            !(matches!(
                s,
                "--json" | "-P" | "--parseable" | "--long" | "--depth" | "--only-projects"
            ) || s.starts_with("--json=")
                || s.starts_with("--parseable=")
                || s.starts_with("--long=")
                || s.starts_with("--depth=")
                || s.starts_with("--only-projects="))
        })
}

fn yarn_format(rest: &Args<'_>) -> Format {
    let Some(parsed) = package_manager_subcommand(rest, YARN_VALUE_FLAGS, YARN_ATTACHED_SHORT)
    else {
        return Format::Raw;
    };
    let Some((sub, _, after)) = parsed else {
        return Format::Yarn;
    };
    if has_help_or_version_before_double_dash(after, YARN_VALUE_FLAGS, YARN_ATTACHED_SHORT) {
        return Format::Raw;
    }
    match sub {
        "install" | "add" | "upgrade" | "up" | "remove" | "dedupe" | "import" => Format::Yarn,
        _ => Format::Raw,
    }
}

fn npm_format(rest: &Args<'_>) -> Format {
    let Some(Some((sub, flags, after))) =
        package_manager_subcommand(rest, NPM_VALUE_FLAGS, NPM_ATTACHED_SHORT)
    else {
        return Format::Raw;
    };
    if has_help_or_version_before_double_dash(after, NPM_VALUE_FLAGS, NPM_ATTACHED_SHORT) {
        return Format::Raw;
    }
    match sub {
        "install" | "i" | "add" | "ci" | "clean-install" | "update" | "up" | "upgrade" => {
            Format::Npm
        }
        "ls" | "list" if npm_ls_is_default_view(&flags, after) => Format::NpmLs,
        _ => Format::Raw,
    }
}

/// Whether `npm ls` / `npm list` prints its default tree view rather than
/// machine-readable (`--json`, `-p`/`--parseable`), long (`-l`/`--long`),
/// or explicit-depth (`--depth`) output.
fn npm_ls_is_default_view(flags: &[&str], after: &Args<'_>) -> bool {
    flags
        .iter()
        .copied()
        .chain(after.iter().map(AsRef::as_ref).take_while(|a| *a != "--"))
        .all(|s| {
            !(matches!(
                s,
                "--json" | "-p" | "--parseable" | "-l" | "--long" | "--depth"
            ) || s.starts_with("--json=")
                || s.starts_with("--parseable=")
                || s.starts_with("--long=")
                || s.starts_with("--depth="))
        })
}

/// Whether `cargo tree` uses its default indented tree view rather than a
/// specialized query (`-i`/`--invert`, `-d`/`--duplicates`, `--depth`,
/// `-f`/`--format`, a non-`indent` `--prefix`) or help/version output.
/// `after` is the argument list following the subcommand.
fn cargo_tree_is_default_view(after: &Args<'_>) -> bool {
    let mut i = 0;
    while i < after.len() {
        let a = after[i].as_ref();
        i += 1;
        if a == "--" {
            break;
        }
        match a {
            "-h" | "--help" | "-V" | "--version" | "-i" | "--invert" | "-d" | "--duplicates"
            | "--depth" | "-f" | "--format" => return false,
            "--prefix" => {
                if after.get(i).is_none_or(|v| v != "indent") {
                    return false;
                }
                i += 1;
            }
            "-e" | "--edges" | "--prune" | "--charset" | "--color" | "--config" | "-Z" | "-F"
            | "--features" | "--exclude" | "-m" | "--manifest-path" => {
                if after.get(i).is_none() {
                    return false;
                }
                i += 1;
            }
            "-p" | "--package" | "--target" => {
                if after.get(i).is_some_and(|v| !v.starts_with('-')) {
                    i += 1;
                }
            }
            _ if a.starts_with("--invert=")
                || a.starts_with("--depth=")
                || a.starts_with("--format=") =>
            {
                return false;
            }
            _ if a.starts_with("--prefix=") => {
                if &a["--prefix=".len()..] != "indent" {
                    return false;
                }
            }
            _ if a.starts_with('-') && !a.starts_with("--") => {
                for c in a[1..].chars() {
                    match c {
                        'h' | 'V' | 'd' | 'i' | 'f' => return false,
                        'e' | 'p' | 'F' | 'm' | 'Z' => break,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    true
}

/// Whether `mypy` prints a type-check report rather than help or version output.
/// Scanning stops at `--`; paths after it are not inspected.
fn mypy_prints_report(rest: &Args<'_>) -> bool {
    const VALUE_FLAGS: &[&str] = &["--config-file", "-p", "--package", "--output"];
    const VALUE_EQ_PREFIXES: &[&str] = &["--config-file=", "--package=", "--output="];
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_ref();
        if a == "--" {
            break;
        }
        if matches!(a, "-h" | "--help" | "-V" | "--version") {
            return false;
        }
        if VALUE_FLAGS.contains(&a) {
            i += 1;
            if i < rest.len() {
                i += 1;
            }
            continue;
        }
        if VALUE_EQ_PREFIXES.iter().any(|prefix| a.starts_with(prefix)) {
            i += 1;
            continue;
        }
        i += 1;
    }
    true
}

/// Whether `mypy` prints its default text report: not help or version output, and no
/// `--output`, or `--output default`.
fn mypy_prints_text(rest: &[std::borrow::Cow<'_, str>]) -> bool {
    mypy_prints_report(rest) && every_option_value(rest, "--output", |format| format == "default")
}

/// The arguments after `subcommand` when `rest` is `go <subcommand>` or
/// `go -C dir <subcommand>` (`-C` must be the first flag before the subcommand).
fn go_subcommand_args<'a>(
    rest: &'a [std::borrow::Cow<'a, str>],
    subcommand: &str,
) -> Option<&'a [std::borrow::Cow<'a, str>]> {
    let is_sub = |i: usize| rest.get(i).is_some_and(|s| s == subcommand);
    match rest.first().map(|s| s.as_ref()) {
        Some(first) if first == subcommand => Some(&rest[1..]),
        Some("-C") if rest.get(1).is_some_and(|d| !d.is_empty()) && is_sub(2) => Some(&rest[3..]),
        Some(first) if first.strip_prefix("-C=").is_some_and(|d| !d.is_empty()) && is_sub(1) => {
            Some(&rest[2..])
        }
        _ => None,
    }
}

/// Whether `arg` is exactly `-name` or `--name` for one of `names` (without leading dashes).
fn go_is_exact_flag(arg: &str, names: &[&str]) -> bool {
    names
        .iter()
        .any(|name| arg == format!("-{name}") || arg == format!("--{name}"))
}

const GO_TEST_VALUE_FLAGS: &[&str] = &[
    "bench",
    "benchtime",
    "count",
    "covermode",
    "coverpkg",
    "cpu",
    "fuzz",
    "fuzztime",
    "fuzzminimizetime",
    "list",
    "outputdir",
    "parallel",
    "run",
    "shuffle",
    "skip",
    "timeout",
    "vet",
    "blockprofile",
    "blockprofilerate",
    "coverprofile",
    "cpuprofile",
    "memprofile",
    "memprofilerate",
    "mutexprofile",
    "mutexprofilerate",
    "trace",
    "mod",
    "modfile",
    "overlay",
    "tags",
    "buildvcs",
    "o",
    "exec",
    "ldflags",
    "gcflags",
    "asmflags",
    "p",
    "pkgdir",
    "installsuffix",
    "toolexec",
    "compiler",
    "gccgoflags",
    "buildmode",
];

const GO_LIST_VALUE_FLAGS: &[&str] = &["mod", "modfile", "overlay", "tags", "buildvcs"];

/// Whether `go list` is a plain `go list -m all` invocation without structured-output
/// or extra-metadata flags (`-json`, `-f`/`--format`, `-e`, `-versions`, `-u`, help).
fn go_list_is_plain_modules_all(rest: &[std::borrow::Cow<'_, str>]) -> bool {
    let mut has_m = false;
    let mut positionals: Vec<&str> = Vec::new();
    let mut after_double_dash = false;
    let mut i = 0;

    while i < rest.len() {
        let a = rest[i].as_ref();
        if after_double_dash {
            positionals.push(a);
            i += 1;
            continue;
        }
        if a == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if matches!(a, "-h" | "-help" | "--help") {
            return false;
        }
        if matches!(a, "-m" | "--m") {
            has_m = true;
            i += 1;
            continue;
        }
        if let Some(v) = a.strip_prefix("-m=").or_else(|| a.strip_prefix("--m=")) {
            has_m = !matches!(v, "false" | "0");
            i += 1;
            continue;
        }
        // Structured-output and extra-metadata guards.
        if matches!(a, "-f" | "--f" | "-format" | "--format")
            || a.starts_with("-f=")
            || a.starts_with("--f=")
            || a.starts_with("-format=")
            || a.starts_with("--format=")
        {
            return false;
        }
        if matches!(
            a,
            "-json" | "--json" | "-e" | "--e" | "-versions" | "--versions" | "-u" | "--u"
        ) {
            return false;
        }
        if let Some(v) = a
            .strip_prefix("-json=")
            .or_else(|| a.strip_prefix("--json="))
            .or_else(|| a.strip_prefix("-e="))
            .or_else(|| a.strip_prefix("--e="))
            .or_else(|| a.strip_prefix("-versions="))
            .or_else(|| a.strip_prefix("--versions="))
            .or_else(|| a.strip_prefix("-u="))
            .or_else(|| a.strip_prefix("--u="))
        {
            if !matches!(v, "false" | "0") {
                return false;
            }
            i += 1;
            continue;
        }
        if go_is_exact_flag(a, GO_LIST_VALUE_FLAGS) {
            if i + 1 >= rest.len() {
                return false;
            }
            i += 2;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        positionals.push(a);
        i += 1;
    }

    has_m && positionals.as_slice() == ["all"]
}

/// Options of `dotnet build`/`test`/`publish`/`pack` that require a separate value argument.
/// Attached forms (`--output=x`, `-p:Foo=Bar`, `/p:Foo=Bar`) take no extra argument.
const DOTNET_VALUE_FLAGS: &[&str] = &[
    "-c",
    "--configuration",
    "-f",
    "--framework",
    "-o",
    "--output",
    "-r",
    "--runtime",
    "-v",
    "--verbosity",
    "-a",
    "--arch",
    "--os",
    "-s",
    "--source",
    "--version-suffix",
    "-l",
    "--logger",
    "--filter",
    "--settings",
    "-d",
    "--diag",
    "--results-directory",
    "--collect",
    "--blame-hang-timeout",
    "--blame-crash-dump-type",
    "--blame-hang-dump-type",
    "-e",
    "--environment",
    "--test-adapter-path",
    "--artifacts-path",
    "--configfile",
    "--packages",
    "--manifest",
];

/// Whether `rest` asks the .NET CLI for help, or ends in a value option with no value, before
/// arguments forwarded after `--`. Arguments before the verb are all scanned; after it, the
/// argument following a required-value option (such as `-o -h`) is a value, not a help flag.
fn dotnet_has_help_flag(rest: &Args<'_>) -> bool {
    let is_help = |s: &str| matches!(s, "-h" | "--help" | "-?" | "/?" | "/h");
    let Some(verb_at) = rest.iter().position(|s| !s.starts_with('-')) else {
        return rest
            .iter()
            .take_while(|s| s.as_ref() != "--")
            .any(|s| is_help(s.as_ref()));
    };
    if rest[..verb_at].iter().any(|s| is_help(s.as_ref())) {
        return true;
    }
    let after = &rest[verb_at + 1..];
    let mut i = 0;
    while i < after.len() {
        let a = after[i].as_ref();
        if a == "--" {
            return false;
        }
        if DOTNET_VALUE_FLAGS.contains(&a) {
            if i + 1 >= after.len() {
                return true;
            }
            i += 2;
            continue;
        }
        if is_help(a) {
            return true;
        }
        i += 1;
    }
    false
}

/// The `build`/`test`/`publish`/`pack` verb and following arguments, if `rest` names one.
fn dotnet_verb_and_after<'a>(rest: &'a Args<'a>) -> Option<(&'a str, &'a Args<'a>)> {
    let (i, verb) = rest.iter().enumerate().find_map(|(i, s)| {
        if s.starts_with('-') {
            None
        } else {
            Some((i, s.as_ref()))
        }
    })?;
    matches!(verb, "build" | "test" | "publish" | "pack").then_some((verb, &rest[i + 1..]))
}

/// Whether `go test` prints human text rather than JSON events (`-json`).
fn go_test_prints_text(rest: &[std::borrow::Cow<'_, str>]) -> bool {
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_ref();
        if go_is_exact_flag(a, GO_TEST_VALUE_FLAGS) {
            if i + 1 >= rest.len() {
                return false;
            }
            i += 2;
            continue;
        }
        if matches!(a, "-args" | "--") {
            break;
        }
        if matches!(a, "-h" | "-help" | "--help") {
            return false;
        }
        if matches!(a, "-json" | "--json") {
            return false;
        }
        if let Some(v) = a
            .strip_prefix("-json=")
            .or_else(|| a.strip_prefix("--json="))
            && !matches!(v, "false" | "0")
        {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether `node --test` prints its default spec report: no `--test-reporter`,
/// or `--test-reporter spec`.
fn node_test_prints_spec(rest: &[std::borrow::Cow<'_, str>]) -> bool {
    every_option_value(rest, "--test-reporter", |reporter| reporter == "spec")
}

/// Whether `node --test` runs tests rather than printing help, its version, or
/// V8 options. Node.js stops parsing its own options at `--` and at the first
/// non-option argument (the script path; a lone `-` is stdin), so later tokens
/// are not scanned.
fn node_test_runs(rest: &Args<'_>) -> bool {
    const INFO_FLAGS: &[&str] = &["-h", "--help", "-v", "--version", "--v8-options"];
    // Required-value options confirmed with `node --help` and `node --test <flag>`
    // (`requires an argument` when the value is omitted). Optional-value flags
    // such as `--inspect` and `--print` are omitted.
    const VALUE_FLAGS: &[&str] = &[
        "-C",
        "--conditions",
        "--allow-fs-read",
        "--allow-fs-write",
        "--build-snapshot-config",
        "--cpu-prof-dir",
        "--cpu-prof-interval",
        "--cpu-prof-name",
        "--diagnostic-dir",
        "--disable-proto",
        "--disable-warning",
        "--dns-result-order",
        "--env-file",
        "--env-file-if-exists",
        "-e",
        "--eval",
        "--experimental-config-file",
        "--experimental-default-type",
        "--loader",
        "--experimental-loader",
        "--experimental-sea-config",
        "--experimental-test-isolation",
        "--heap-prof-dir",
        "--heap-prof-interval",
        "--heap-prof-name",
        "--heapsnapshot-near-heap-limit",
        "--heapsnapshot-signal",
        "--icu-data-dir",
        "--import",
        "--input-type",
        "--inspect-port",
        "--debug-port",
        "--inspect-publish-uid",
        "--localstorage-file",
        "--max-http-header-size",
        "--max-old-space-size-percentage",
        "--network-family-autoselection-attempt-timeout",
        "--openssl-config",
        "--redirect-warnings",
        "--report-directory",
        "--report-dir",
        "--report-filename",
        "--report-signal",
        "-r",
        "--require",
        "--run",
        "--secure-heap",
        "--secure-heap-min",
        "--snapshot-blob",
        "--test-concurrency",
        "--test-coverage-branches",
        "--test-coverage-exclude",
        "--test-coverage-functions",
        "--test-coverage-include",
        "--test-coverage-lines",
        "--test-name-pattern",
        "--test-reporter",
        "--test-reporter-destination",
        "--test-shard",
        "--test-skip-pattern",
        "--test-timeout",
        "--title",
        "--tls-cipher-list",
        "--tls-keylog",
        "--trace-event-categories",
        "--trace-event-file-pattern",
        "--trace-require-module",
        "--unhandled-rejections",
        "--use-largepages",
        "--v8-pool-size",
        "--watch-kill-signal",
        "--watch-path",
    ];
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_ref();
        if a == "--" || a == "-" || !a.starts_with('-') {
            break;
        }
        if INFO_FLAGS.contains(&a) {
            return false;
        }
        i += if VALUE_FLAGS.contains(&a) { 2 } else { 1 };
    }
    true
}

/// Whether `vitest run` prints a standard text report: no `--reporter`, or one
/// that names `default`, `verbose` or `basic`.
fn vitest_prints_text(rest: &[std::borrow::Cow<'_, str>]) -> bool {
    let ok = |reporter: &str| matches!(reporter, "default" | "verbose" | "basic");
    every_option_value(rest, "--reporter", ok)
}

/// Whether the command runs a program of the user's own whose uncaught error ends
/// in a stack trace: a Python or Node.js script, `cargo run`, `dotnet run` or `java`.
/// Its output is then buffered and a stream that holds a trace is compacted with
/// `Format::Trace`; any other stream passes through unchanged.
///
/// Commands that wait for input or serve until they are stopped (a REPL, `--watch`,
/// `--inspect`, `runserver`, `serve`, `python -m http.server`) are left alone, as
/// they would show nothing until they end.
fn may_trace_command(args: &[OsString]) -> bool {
    let name = program_name(&args[0]);
    let rest: Vec<_> = args[1..].iter().map(|s| s.to_string_lossy()).collect();
    if rest.iter().any(|s| {
        matches!(
            s.as_ref(),
            "-i" | "--interactive"
                | "--repl"
                | "--watch"
                | "--inspect"
                | "--inspect-brk"
                | "--pdb"
                | "--trace"
                | "runserver"
                | "serve"
        )
    }) || rest.iter().any(|s| s.as_ref() == "-w") && dash_w_forces_raw(&name)
    {
        return false;
    }
    let runs_something = rest.iter().any(|s| !s.starts_with('-'))
        || rest
            .iter()
            .any(|s| matches!(s.as_ref(), "-c" | "-e" | "-p" | "--eval" | "--print"));
    match name.as_str() {
        "py" | "pypy" => runs_something && python_runs_a_program(&rest, true),
        "node" | "nodejs" | "tsx" | "ts-node" => runs_something,
        "java" => !rest.is_empty(),
        "dotnet" => rest
            .iter()
            .find(|s| !s.starts_with('-'))
            .is_some_and(|s| s == "run"),
        "cargo" => cargo_subcommand(&rest).is_some_and(|s| matches!(s, "run" | "r")),
        _ if versioned(&name, "python") || versioned(&name, "pypy") => {
            runs_something && python_runs_a_program(&rest, false)
        }
        _ => false,
    }
}

/// A Python command line that does not start a module which waits for input or serves.
fn python_runs_a_program(rest: &[std::borrow::Cow<'_, str>], launcher: bool) -> bool {
    !python_module(rest, launcher).is_some_and(|module| {
        matches!(
            module,
            "http.server" | "pdb" | "idlelib" | "code" | "IPython" | "jupyter" | "notebook"
        )
    })
}

/// The lowercase file name without a Windows executable extension, so
/// `python3.12`, `py.test`, and `Python.EXE` keep their meaningful dots.
fn program_name(program: &OsString) -> String {
    let name = Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    // A Windows path inside a command string on another host, or a Unix path on Windows.
    let name = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    for extension in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(stem) = name.strip_suffix(extension) {
            return stem.to_owned();
        }
    }
    name
}

/// `pytest`, `py.test`, or a Python interpreter (`python`, `python3.12`, the
/// Windows launcher `py`) running the `pytest` module.
fn is_pytest(name: &str, rest: &[std::borrow::Cow<'_, str>]) -> bool {
    matches!(name, "pytest" | "py.test") || runs_python_module(name, rest, "pytest")
}

/// A Python interpreter (`python`, `python3.12`, the Windows launcher `py`)
/// running `module` with `-m`.
fn runs_python_module(name: &str, rest: &[std::borrow::Cow<'_, str>], module: &str) -> bool {
    match name {
        "py" => python_module(rest, true) == Some(module),
        _ if versioned(name, "python") => python_module(rest, false) == Some(module),
        _ => false,
    }
}

/// `prefix` followed by an optional version such as `3` or `3.12`.
fn versioned(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|version| version.bytes().all(|c| c.is_ascii_digit() || c == b'.'))
}

/// `pip install`, `download` or `wheel` (also `pip3.12` and `python -m pip`).
fn is_pip_install(name: &str, rest: &[std::borrow::Cow<'_, str>]) -> bool {
    let install = |args: &[std::borrow::Cow<'_, str>]| {
        split_pip_subcommand(args)
            .is_some_and(|(sub, _, _)| matches!(sub, "install" | "download" | "wheel"))
    };
    if versioned(name, "pip") {
        return install(rest);
    }
    python_after_module(name, rest, "pip").is_some_and(install)
}

type PipArgs<'a> = &'a [std::borrow::Cow<'a, str>];

/// The first non-flag token before `--` with the arguments before and after it.
fn split_pip_subcommand<'a>(
    args: &'a [std::borrow::Cow<'a, str>],
) -> Option<(&'a str, PipArgs<'a>, PipArgs<'a>)> {
    let end = args
        .iter()
        .position(|s| s.as_ref() == "--")
        .unwrap_or(args.len());
    let pos = args[..end].iter().position(|s| !s.starts_with('-'))?;
    Some((args[pos].as_ref(), &args[..pos], &args[pos + 1..]))
}

/// The arguments after `-m <module>` / `-m<module>` of a Python interpreter
/// (`python`, `python3.12`, the Windows launcher `py`), skipping interpreter
/// options; `None` when another module runs or none is given.
fn python_after_module<'a>(
    name: &str,
    rest: &'a [std::borrow::Cow<'a, str>],
    module: &str,
) -> Option<&'a [std::borrow::Cow<'a, str>]> {
    let launcher = name == "py";
    if !launcher && !versioned(name, "python") {
        return None;
    }
    python_module_and_after(rest, launcher)
        .and_then(|(found, after)| (found == module).then_some(after))
}

/// Whether `pip list` / `uv pip list` arguments keep the default human-readable
/// columns table (structured `--format json`/`freeze`, `-o`/`--outdated`, and
/// `-v`/`--verbose` stay raw).
fn pip_list_is_columns_view(args: &[std::borrow::Cow<'_, str>]) -> bool {
    let mut iter = args.iter().map(AsRef::as_ref);
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        if arg == "--format" {
            let Some(val) = iter.next() else {
                return false;
            };
            if val != "columns" {
                return false;
            }
            continue;
        }
        if let Some(val) = arg.strip_prefix("--format=") {
            if val != "columns" {
                return false;
            }
            continue;
        }
        if matches!(
            arg,
            "-o" | "--outdated" | "-v" | "--verbose" | "-h" | "--help" | "-V" | "--version"
        ) {
            return false;
        }
        if arg.starts_with('-')
            && !arg.starts_with("--")
            && arg.len() > 1
            && arg[1..]
                .bytes()
                .any(|b| matches!(b, b'o' | b'v' | b'h' | b'V'))
        {
            return false;
        }
    }
    true
}

/// The first `uv` subcommand word and the arguments after it. Global options
/// are skipped; `--`, help/version flags, and short-flag clusters containing
/// `h` or `V` return `None` so those invocations stay raw.
fn uv_subcommand<'a>(
    rest: &'a [std::borrow::Cow<'a, str>],
) -> Option<(&'a str, &'a [std::borrow::Cow<'a, str>])> {
    let mut i = 0;
    while i < rest.len() {
        let arg = rest[i].as_ref();
        if arg == "--" {
            return None;
        }
        if matches!(
            arg,
            "-C" | "--directory" | "--project" | "--config-file" | "--cache-dir"
        ) {
            i += 2;
            continue;
        }
        if (arg.starts_with("-C") && !arg.starts_with("--"))
            || arg.starts_with("--directory=")
            || arg.starts_with("--project=")
            || arg.starts_with("--config-file=")
            || arg.starts_with("--cache-dir=")
        {
            i += 1;
            continue;
        }
        if matches!(arg, "-h" | "--help" | "-V" | "--version") {
            return None;
        }
        if arg.starts_with('-')
            && !arg.starts_with("--")
            && arg.len() > 1
            && arg[1..].bytes().any(|b| matches!(b, b'h' | b'V'))
        {
            return None;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return Some((arg, &rest[i + 1..]));
    }
    None
}

/// `pip list`, `pip3 list`, `python -m pip list`, or `uv pip list` in columns mode.
fn is_pip_list(name: &str, rest: &[std::borrow::Cow<'_, str>]) -> bool {
    let list = |args: &[std::borrow::Cow<'_, str>]| {
        matches!(
            split_pip_subcommand(args),
            Some(("list", before, after))
                if pip_list_is_columns_view(before) && pip_list_is_columns_view(after)
        )
    };
    if versioned(name, "pip") {
        return list(rest);
    }
    if let Some(after_pip) = python_after_module(name, rest, "pip") {
        return list(after_pip);
    }
    if name == "uv"
        && let Some(("pip", after)) = uv_subcommand(rest)
    {
        return list(after);
    }
    false
}

/// Whether `pip freeze` / `uv pip freeze` arguments keep the default plain pin list
/// (`-r`/`--requirement` diff-style output and help/version flags stay raw).
fn pip_freeze_is_plain_view(args: &[std::borrow::Cow<'_, str>]) -> bool {
    for arg in args.iter().map(AsRef::as_ref) {
        if arg == "--" {
            break;
        }
        if matches!(
            arg,
            "-r" | "--requirement" | "-h" | "--help" | "-V" | "--version"
        ) || arg.starts_with("--requirement=")
        {
            return false;
        }
        if arg.starts_with('-')
            && !arg.starts_with("--")
            && arg.len() > 1
            && arg[1..].bytes().any(|b| matches!(b, b'r' | b'h' | b'V'))
        {
            return false;
        }
    }
    true
}

/// `pip freeze`, `pip3 freeze`, `python -m pip freeze`, or `uv pip freeze`.
fn is_pip_freeze(name: &str, rest: &[std::borrow::Cow<'_, str>]) -> bool {
    let freeze = |args: &[std::borrow::Cow<'_, str>]| {
        matches!(
            split_pip_subcommand(args),
            Some(("freeze", before, after))
                if pip_freeze_is_plain_view(before) && pip_freeze_is_plain_view(after)
        )
    };
    if versioned(name, "pip") {
        return freeze(rest);
    }
    if let Some(after_pip) = python_after_module(name, rest, "pip") {
        return freeze(after_pip);
    }
    if name == "uv"
        && let Some(("pip", after)) = uv_subcommand(rest)
    {
        return freeze(after);
    }
    false
}

/// Whether `uv tree` / `uv pip tree` arguments keep the default dependency tree
/// (`-d`/`--depth`, `--invert`, `--outdated`, `--show-sizes`, and help/version
/// flags stay raw).
fn uv_tree_is_default_view(args: &[std::borrow::Cow<'_, str>]) -> bool {
    for arg in args.iter().map(AsRef::as_ref) {
        if arg == "--" {
            break;
        }
        if matches!(
            arg,
            "-d" | "--depth"
                | "--invert"
                | "--outdated"
                | "--show-sizes"
                | "-h"
                | "--help"
                | "-V"
                | "--version"
        ) || arg.starts_with("--depth=")
        {
            return false;
        }
        if arg.starts_with('-')
            && !arg.starts_with("--")
            && arg.len() > 1
            && arg[1..].bytes().any(|b| matches!(b, b'd' | b'h' | b'V'))
        {
            return false;
        }
    }
    true
}

/// `uv tree` or `uv pip tree` in default view.
fn is_uv_tree(name: &str, rest: &[std::borrow::Cow<'_, str>]) -> bool {
    if name != "uv" {
        return false;
    }
    match uv_subcommand(rest) {
        Some(("tree", after)) => uv_tree_is_default_view(after),
        Some(("pip", after)) => matches!(
            split_pip_subcommand(after),
            Some(("tree", before, after))
                if uv_tree_is_default_view(before) && uv_tree_is_default_view(after)
        ),
        _ => false,
    }
}

/// The Git format for a Git command: `status`, `diff`, and `log` or `show`
/// after global options such as `-C path` or `--no-pager`. Word diffs have no
/// line markers and keep raw passthrough. Option guards (`-z`, word diffs,
/// `status --porcelain`, `show REV:path`, help flags) only inspect subcommand
/// arguments before `--`. Help is the exact tokens `-h` and `--help`; values of
/// options that take a separate argument are skipped.
fn git_format(rest: &[std::borrow::Cow<'_, str>]) -> Format {
    let mut args = rest.iter().map(AsRef::as_ref);
    let mut subcommand = None;
    while let Some(arg) = args.next() {
        if matches!(
            arg,
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
        ) {
            args.next();
        } else if !arg.starts_with('-') {
            subcommand = Some(arg);
            break;
        }
    }
    let mut options = args.clone().take_while(|&arg| arg != "--");
    if options.clone().any(|arg| {
        arg == "-z" || arg.starts_with("--word-diff") || arg.starts_with("--color-words")
    }) {
        return Format::Raw;
    }
    if subcommand == Some("status")
        && options.clone().any(|arg| {
            arg == "--porcelain"
                || arg.starts_with("--porcelain=")
                // `-u[<mode>]` consumes the rest of its short-flag cluster.
                || arg
                    .strip_prefix('-')
                    .filter(|s| !s.starts_with('-'))
                    .is_some_and(|s| s.bytes().take_while(|&b| b != b'u').any(|b| b == b'z'))
        })
    {
        return Format::Raw;
    }
    // `git show REV:path` prints a file at a revision, not a patch.
    if subcommand == Some("show") && options.any(|arg| !arg.starts_with('-') && arg.contains(':')) {
        return Format::Raw;
    }
    match subcommand {
        Some("status") if !has_git_status_diff_log_show_help_flag(args.clone()) => {
            Format::GitStatus
        }
        Some("diff") if !has_git_status_diff_log_show_help_flag(args.clone()) => Format::GitDiff,
        Some("log" | "show") if !has_git_status_diff_log_show_help_flag(args.clone()) => {
            Format::GitLog
        }
        Some("ls-files") if !has_git_ls_files_raw_flag(&mut args) => Format::GitLsFiles,
        Some("branch") if !has_git_branch_raw_flag(&mut args) => Format::GitBranch,
        Some("tag") if !has_git_tag_raw_flag(&mut args) => Format::GitTag,
        Some("stash") if is_git_stash_list_compactable(&mut args) => Format::GitStashList,
        Some("reflog") if is_git_reflog_compactable(&mut args) => Format::GitReflog,
        Some("submodule") if is_git_submodule_status_compactable(&mut args) => {
            Format::GitSubmoduleStatus
        }
        Some("worktree") if is_git_worktree_list_compactable(&mut args) => Format::GitWorktreeList,
        Some("remote") if is_git_remote_verbose_compactable(&mut args) => Format::GitRemote,
        Some("shortlog") if is_git_shortlog_summary_compactable(&mut args) => Format::GitShortlog,
        Some("ls-tree") if !has_git_ls_tree_raw_flag(&mut args) => Format::GitLsTree,
        Some("show-ref") if !has_git_show_ref_raw_flag(&mut args) => Format::GitShowRef,
        Some("ls-remote") if !has_git_ls_remote_raw_flag(&mut args) => Format::GitLsRemote,
        Some("for-each-ref") if !has_git_for_each_ref_raw_flag(&mut args) => Format::GitForEachRef,
        _ => Format::Raw,
    }
}

/// Whether `git status`, `diff`, `log`, or `show` asks for help. Only the exact
/// tokens `-h` and `--help` count; short clusters that contain `h` do not.
/// Scanning stops at `--`. Options that take a separate value skip that value
/// so `git log --grep -h` and `git log -S --help` stay structured.
fn has_git_status_diff_log_show_help_flag<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if matches!(arg, "-h" | "--help") {
            return true;
        }
        if matches!(
            arg,
            "--grep"
                | "--author"
                | "--committer"
                | "-S"
                | "-G"
                | "-n"
                | "--max-count"
                | "--skip"
                | "--since"
                | "--until"
                | "--after"
                | "--before"
        ) {
            args.next();
        }
    }
    false
}

fn has_git_for_each_ref_raw_flag<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    for arg in args {
        if arg == "--" {
            break;
        }
        if matches!(
            arg,
            "--format"
                | "--shell"
                | "-s"
                | "--perl"
                | "-p"
                | "--python"
                | "--tcl"
                | "--count"
                | "-z"
                | "-h"
                | "--help"
        ) || arg.starts_with("--format=")
            || arg.starts_with("--count=")
        {
            return true;
        }
        if let Some(short) = arg.strip_prefix('-')
            && !short.starts_with('-')
            && short
                .bytes()
                .any(|b| matches!(b, b's' | b'p' | b'z' | b'h'))
        {
            return true;
        }
    }
    false
}

fn has_git_ls_remote_raw_flag<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    for arg in args {
        if arg == "--" {
            break;
        }
        if matches!(
            arg,
            "--exit-code" | "-q" | "--quiet" | "--symref" | "--get-url" | "-h" | "--help"
        ) {
            return true;
        }
        if let Some(short) = arg.strip_prefix('-')
            && !short.starts_with('-')
            && short.bytes().any(|b| matches!(b, b'q' | b'h'))
        {
            return true;
        }
    }
    false
}

fn has_git_show_ref_raw_flag<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    for arg in args {
        if arg == "--" {
            break;
        }
        if matches!(
            arg,
            "--verify"
                | "--exists"
                | "-q"
                | "--quiet"
                | "--exclude-existing"
                | "--hash"
                | "-s"
                | "-h"
                | "--help"
        ) || arg.starts_with("--exclude-existing=")
            || arg.starts_with("--hash=")
        {
            return true;
        }
        if let Some(short) = arg.strip_prefix('-')
            && !short.starts_with('-')
            && short.bytes().any(|b| matches!(b, b'q' | b's' | b'h'))
        {
            return true;
        }
    }
    false
}

fn has_git_ls_tree_raw_flag<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    for arg in args {
        if arg == "--" {
            break;
        }
        if matches!(
            arg,
            "-z" | "--name-only" | "--name-status" | "--object-only" | "-h" | "--help" | "--format"
        ) || arg.starts_with("--format=")
        {
            return true;
        }
        if let Some(short) = arg.strip_prefix('-')
            && !short.starts_with('-')
            && short.bytes().any(|b| matches!(b, b'z' | b'h'))
        {
            return true;
        }
    }
    false
}

fn is_git_shortlog_summary_compactable<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut summary = false;
    for arg in args {
        if arg == "--" {
            break;
        }
        if arg == "--summary" {
            summary = true;
        } else if arg == "--no-summary" {
            summary = false;
        } else if arg == "--help"
            || arg == "--format"
            || arg.starts_with("--format=")
            || arg == "--pretty"
            || arg.starts_with("--pretty=")
        {
            return false;
        } else if let Some(short) = arg.strip_prefix('-')
            && !short.starts_with('-')
            && !short.is_empty()
        {
            for b in short.bytes() {
                match b {
                    b'h' => return false,
                    b's' => summary = true,
                    b'w' => break,
                    _ => {}
                }
            }
        }
    }
    summary
}

fn is_git_remote_verbose_compactable<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut verbose = false;
    for arg in args {
        if arg == "--" {
            break;
        }
        if matches!(arg, "-v" | "--verbose") {
            verbose = true;
        } else {
            return false;
        }
    }
    verbose
}

fn is_git_worktree_list_compactable<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    if args.next() != Some("list") {
        return false;
    }
    for arg in args {
        if arg == "--" {
            break;
        }
        if matches!(
            arg,
            "--porcelain" | "-z" | "-v" | "--verbose" | "-h" | "--help"
        ) {
            return false;
        }
        if let Some(short) = arg.strip_prefix('-')
            && !short.starts_with('-')
            && short.bytes().any(|b| matches!(b, b'z' | b'v' | b'h'))
        {
            return false;
        }
    }
    true
}

fn is_git_submodule_status_compactable<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    let subcmd = loop {
        match args.next() {
            Some("-q" | "--quiet") => continue,
            other => break other,
        }
    };
    if subcmd != Some("status") {
        return false;
    }
    for arg in args {
        if arg == "--" {
            break;
        }
        if matches!(arg, "-h" | "--help") {
            return false;
        }
        if let Some(short) = arg.strip_prefix('-')
            && !short.starts_with('-')
            && short.bytes().any(|b| b == b'h')
        {
            return false;
        }
    }
    true
}

fn is_git_reflog_compactable<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = args.peekable();
    match args.peek().copied() {
        Some("expire" | "delete" | "exists" | "list" | "drop") => return false,
        Some("show") => {
            args.next();
        }
        _ => {}
    }
    for arg in args {
        if arg == "--" {
            break;
        }
        if matches!(
            arg,
            "-p" | "--patch"
                | "--stat"
                | "--numstat"
                | "--shortstat"
                | "--name-only"
                | "--name-status"
                | "--format"
                | "--pretty"
                | "-z"
                | "--raw"
                | "--full-diff"
                | "-h"
                | "--help"
        ) || arg.starts_with("--format=")
            || arg.starts_with("--pretty=")
            || arg.starts_with("--stat=")
            || arg.starts_with("--patch")
        {
            return false;
        }
        if let Some(short) = arg.strip_prefix('-')
            && !short.starts_with('-')
            && short.bytes().any(|b| matches!(b, b'p' | b'z' | b'h'))
        {
            return false;
        }
    }
    true
}

fn is_git_stash_list_compactable<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    if args.next() != Some("list") {
        return false;
    }
    for arg in args {
        if arg == "--" {
            break;
        }
        if matches!(
            arg,
            "-p" | "--patch"
                | "--stat"
                | "--numstat"
                | "--shortstat"
                | "--name-only"
                | "--name-status"
                | "--format"
                | "--pretty"
                | "-z"
                | "--raw"
                | "--full-diff"
                | "-h"
                | "--help"
        ) || arg.starts_with("--format=")
            || arg.starts_with("--pretty=")
            || arg.starts_with("--stat=")
            || arg.starts_with("--patch")
        {
            return false;
        }
        if let Some(short) = arg.strip_prefix('-')
            && !short.starts_with('-')
            && short.bytes().any(|b| matches!(b, b'p' | b'z' | b'h'))
        {
            return false;
        }
    }
    true
}

fn has_git_tag_raw_flag<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = args.peekable();
    let mut list_mode = false;
    while let Some(arg) = args.next() {
        if arg == "--" {
            return !list_mode && args.peek().is_some();
        }
        if matches!(
            arg,
            "-n" | "--format"
                | "--column"
                | "-h"
                | "--help"
                | "-a"
                | "--annotate"
                | "-s"
                | "--sign"
                | "--no-sign"
                | "-u"
                | "--local-user"
                | "-d"
                | "--delete"
                | "-v"
                | "--verify"
                | "-f"
                | "--force"
                | "-m"
                | "--message"
                | "-F"
                | "--file"
                | "--cleanup"
                | "--create-reflog"
                | "-e"
                | "--edit"
        ) || arg.starts_with("--format=")
            || arg.starts_with("--column=")
            || arg.starts_with("--local-user=")
            || arg.starts_with("--message=")
            || arg.starts_with("--file=")
            || arg.starts_with("--cleanup=")
        {
            return true;
        }
        if arg == "--list" {
            list_mode = true;
            continue;
        }
        if arg == "--sort" {
            args.next();
            continue;
        }
        if matches!(
            arg,
            "--points-at" | "--contains" | "--no-contains" | "--merged" | "--no-merged" | "--color"
        ) {
            if args.peek().is_some_and(|next| !next.starts_with('-')) {
                args.next();
            }
            continue;
        }
        if let Some(short) = arg.strip_prefix('-') {
            if !short.starts_with('-') {
                if short.bytes().any(|b| {
                    matches!(
                        b,
                        b'n' | b'h' | b'a' | b's' | b'u' | b'd' | b'v' | b'f' | b'm' | b'F' | b'e'
                    )
                }) {
                    return true;
                }
                if short.bytes().any(|b| b == b'l') {
                    list_mode = true;
                }
            }
            continue;
        }
        if !list_mode {
            return true;
        }
    }
    false
}

fn has_git_branch_raw_flag<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = args.peekable();
    let mut list_mode = false;
    while let Some(arg) = args.next() {
        if arg == "--" {
            return !list_mode && args.peek().is_some();
        }
        if matches!(
            arg,
            "-v" | "-vv"
                | "--verbose"
                | "--format"
                | "--show-current"
                | "--column"
                | "-h"
                | "--help"
                | "-d"
                | "-D"
                | "--delete"
                | "-m"
                | "-M"
                | "--move"
                | "-c"
                | "-C"
                | "--copy"
                | "--edit-description"
                | "-u"
                | "--set-upstream-to"
                | "--unset-upstream"
                | "-f"
                | "--force"
                | "--create-reflog"
                | "-t"
                | "--track"
                | "--no-track"
        ) || arg.starts_with("--format=")
            || arg.starts_with("--column=")
            || arg.starts_with("--set-upstream-to=")
            || arg.starts_with("--track=")
        {
            return true;
        }
        if arg == "--list" {
            list_mode = true;
            continue;
        }
        if matches!(
            arg,
            "--sort"
                | "--points-at"
                | "--contains"
                | "--no-contains"
                | "--merged"
                | "--no-merged"
                | "--color"
                | "--abbrev"
        ) {
            if args.peek().is_some_and(|next| !next.starts_with('-')) {
                args.next();
            }
            continue;
        }
        if let Some(short) = arg.strip_prefix('-') {
            if !short.starts_with('-') {
                if short.bytes().any(|b| {
                    matches!(
                        b,
                        b'v' | b'h' | b'd' | b'D' | b'm' | b'M' | b'c' | b'C' | b'u' | b'f' | b't'
                    )
                }) {
                    return true;
                }
                if short.bytes().any(|b| b == b'l') {
                    list_mode = true;
                }
            }
            continue;
        }
        if !list_mode {
            return true;
        }
    }
    false
}

fn has_git_ls_files_raw_flag<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    for arg in args {
        if arg == "--" {
            break;
        }
        if matches!(
            arg,
            "-z" | "-s"
                | "--stage"
                | "--debug"
                | "--eol"
                | "--format"
                | "-t"
                | "-v"
                | "-f"
                | "-k"
                | "--killed"
                | "-u"
                | "--unmerged"
                | "--resolve-undo"
                | "-h"
                | "--help"
        ) || arg.starts_with("--format=")
        {
            return true;
        }
        if let Some(short) = arg.strip_prefix('-')
            && !short.starts_with('-')
            && short
                .bytes()
                .any(|b| matches!(b, b'z' | b's' | b't' | b'v' | b'f' | b'k' | b'u' | b'h'))
        {
            return true;
        }
    }
    false
}

/// The module after `-m` (also `-mpytest`), skipping interpreter options and,
/// for the `py` launcher, a leading version selector such as `-3.12` or
/// `-V:3.12`. A script, `-c`, `-i`, or an unknown option means no module.
fn python_module<'a>(rest: &'a [std::borrow::Cow<'a, str>], launcher: bool) -> Option<&'a str> {
    python_module_and_after(rest, launcher).map(|(module, _)| module)
}

/// Like [`python_module`], also returning the arguments after the module.
fn python_module_and_after<'a>(
    rest: &'a [std::borrow::Cow<'a, str>],
    launcher: bool,
) -> Option<(&'a str, &'a [std::borrow::Cow<'a, str>])> {
    let mut i = 0usize;
    if launcher
        && rest.first().is_some_and(|arg| {
            let arg = arg.as_ref();
            arg.strip_prefix("-V:").is_some_and(|tag| !tag.is_empty())
                || arg.strip_prefix('-').is_some_and(|version| {
                    let version = version
                        .strip_suffix("-64")
                        .or_else(|| version.strip_suffix("-32"))
                        .unwrap_or(version);
                    version.starts_with(|c: char| c.is_ascii_digit())
                        && version.bytes().all(|c| c.is_ascii_digit() || c == b'.')
                })
        })
    {
        i += 1;
    }
    while let Some(arg) = rest.get(i).map(AsRef::as_ref) {
        if arg == "-m" {
            let module = rest.get(i + 1)?;
            return Some((module.as_ref(), &rest[i + 2..]));
        }
        if let Some(module) = arg.strip_prefix("-m") {
            return Some((module, &rest[i + 1..]));
        }
        if matches!(arg, "-X" | "-W") {
            i += 2;
        } else if arg.starts_with("-X")
            || arg.starts_with("-W")
            || arg.strip_prefix('-').is_some_and(|flags| {
                !flags.is_empty() && flags.chars().all(|c| "bBdEIOPqRsSuvx".contains(c))
            })
        {
            i += 1;
        } else {
            return None;
        }
    }
    None
}

/// Options of `uv` and `uv run` that take a separate value; used when unwrapping
/// `uv run [global options] run [run options] [--] <command>`.
const UV_RUN_VALUE_OPTIONS: [&str; 48] = [
    "--with",
    "-w",
    "--with-editable",
    "--with-requirements",
    "--python",
    "-p",
    "--project",
    "--directory",
    "--extra",
    "--no-extra",
    "--group",
    "--only-group",
    "--no-group",
    "--package",
    "--env-file",
    "--no-editable-package",
    "--index",
    "--default-index",
    "--index-url",
    "-i",
    "--extra-index-url",
    "--find-links",
    "-f",
    "--index-strategy",
    "--keyring-provider",
    "--cache-dir",
    "--config-file",
    "--color",
    "--python-platform",
    "--reinstall-package",
    "--refresh-package",
    "--upgrade-package",
    "-P",
    "--upgrade-group",
    "--no-build-package",
    "--no-binary-package",
    "--no-build-isolation-package",
    "--prerelease",
    "--resolution",
    "--fork-strategy",
    "--exclude-newer",
    "--exclude-newer-package",
    "--no-sources-package",
    "--link-mode",
    "--config-setting",
    "-C",
    "--config-settings-package",
    "--allow-insecure-host",
];

/// Options of `uv tool run` and `uvx` that take a separate value and are not
/// already listed in `UV_RUN_VALUE_OPTIONS`.
const UV_TOOL_RUN_VALUE_OPTIONS: [&str; 2] = ["--from", "--with-executables-from"];

/// Whether `arg` is a `uv` option that consumes the following token as its value.
/// `--flag=value` is a single token and does not take a separate value.
fn uv_option_takes_separate_value(arg: &str, tool_run: bool) -> bool {
    if arg.contains('=') {
        return false;
    }
    UV_RUN_VALUE_OPTIONS.contains(&arg) || (tool_run && UV_TOOL_RUN_VALUE_OPTIONS.contains(&arg))
}

/// How many tokens a `uv` option occupies, including a separate value when present.
fn uv_option_width(arg: &str, tool_run: bool) -> usize {
    if uv_option_takes_separate_value(arg, tool_run) {
        2
    } else {
        1
    }
}

/// The command after `uvx [options] [--]` or after the `run` of `uv tool run`.
/// Options that take a separate value skip it; `--` ends option parsing. An
/// unknown option with a separate value makes the value look like the command.
/// Version specifiers on the command token are left unchanged.
fn uv_tool_command_words(rest: &[String]) -> Option<Vec<String>> {
    let mut i = 0;
    while i < rest.len() {
        let arg = rest[i].as_str();
        if arg == "--" {
            i += 1;
            break;
        }
        if !arg.starts_with('-') {
            break;
        }
        i += uv_option_width(arg, true);
    }
    (i < rest.len()).then(|| rest[i..].to_vec())
}

/// The command after `uvx [options] [--] <command>`.
fn uvx_words(rest: &[String]) -> Option<Vec<String>> {
    uv_tool_command_words(rest)
}

/// The command after `uv [global options] tool run [options] [--]`. Other
/// `uv tool` subcommands (`install`, `list`, `upgrade`, `uninstall`, …) return
/// `None`.
fn uv_tool_run_words(rest: &[String]) -> Option<Vec<String>> {
    let mut i = 0;
    while i < rest.len() && rest[i] != "tool" {
        if !rest[i].starts_with('-') {
            return None;
        }
        i += uv_option_width(&rest[i], false);
    }
    if rest.get(i).map(String::as_str) != Some("tool") {
        return None;
    }
    i += 1;
    if rest.get(i).map(String::as_str) != Some("run") {
        return None;
    }
    i += 1;
    uv_tool_command_words(&rest[i..])
}

/// The command after `uv [global options] run [run options] [--]`, not `uv tool run`.
/// With `-m` / `--module`, returns `python -m <mod> …`. Options that take a separate
/// value skip it; an unknown option with a separate value makes the value look like
/// the command.
fn uv_run_words(rest: &[String]) -> Option<Vec<String>> {
    let mut i = 0;
    while i < rest.len() && rest[i] != "run" {
        if !rest[i].starts_with('-') {
            return None;
        }
        i += if UV_RUN_VALUE_OPTIONS.contains(&rest[i].as_str()) {
            2
        } else {
            1
        };
    }
    if i >= rest.len() {
        return None;
    }
    i += 1;
    while i < rest.len() {
        let arg = rest[i].as_str();
        if matches!(arg, "-m" | "--module") {
            let module = rest.get(i + 1)?.to_owned();
            i += 2;
            let mut words = vec!["python".into(), "-m".into(), module];
            words.extend(rest[i..].iter().cloned());
            return Some(words);
        }
        if arg == "--" {
            i += 1;
            break;
        }
        if !arg.starts_with('-') {
            break;
        }
        i += if UV_RUN_VALUE_OPTIONS.contains(&arg) {
            2
        } else {
            1
        };
    }
    (i < rest.len()).then(|| rest[i..].to_vec())
}

/// The Cargo subcommand after an optional `+toolchain` and global options.
/// Global options that take a separate value skip it; an unknown option with
/// a separate value makes the value look like the subcommand, so detection
/// falls back to raw passthrough.
fn cargo_subcommand<'a>(rest: &'a Args<'a>) -> Option<&'a str> {
    cargo_subcommand_and_after(rest).map(|(sub, _)| sub)
}

/// The Cargo subcommand and the arguments after it. `None` when Cargo prints
/// top-level help, version or an explanation, or a global option lacks its value.
fn cargo_subcommand_and_after<'a>(rest: &'a Args<'a>) -> Option<(&'a str, &'a Args<'a>)> {
    let mut i = 0;
    let mut toolchain_allowed = true;
    while i < rest.len() {
        let arg = rest[i].as_ref();
        i += 1;
        if toolchain_allowed && arg.starts_with('+') {
            toolchain_allowed = false;
            continue;
        }
        toolchain_allowed = false;
        match arg {
            "--" | "-h" | "--help" | "-V" | "--version" | "--explain" => return None,
            "--color" | "--config" | "-Z" | "-C" => {
                rest.get(i)?;
                i += 1;
            }
            _ if arg.starts_with("--") => {}
            _ if arg.starts_with('-') => {
                for c in arg[1..].chars() {
                    match c {
                        'h' | 'V' => return None,
                        'C' | 'Z' => break,
                        _ => {}
                    }
                }
            }
            _ => return Some((arg, &rest[i..])),
        }
    }
    None
}

/// Whether `after` asks a build-like Cargo subcommand for help: `-h`/`--help`
/// (or a short cluster containing `h`) before `--`, and for `test` also
/// libtest help after it. Values of value-taking options are skipped.
fn cargo_has_help_flag(sub: &str, after: &Args<'_>) -> bool {
    const VALUE_FLAGS: &[&str] = &[
        "-F",
        "--features",
        "--exclude",
        "--config",
        "--color",
        "-Z",
        "--manifest-path",
        "--message-format",
        "--format",
        "--profile",
        "--bin",
        "--example",
        "--test",
        "--bench",
        "--target-dir",
    ];
    const OPTIONAL_VALUE_FLAGS: &[&str] = &["-p", "--package", "--target", "-j", "--jobs"];
    let mut i = 0;
    while i < after.len() {
        let a = after[i].as_ref();
        i += 1;
        if a == "--" {
            return matches!(sub, "test" | "t")
                && after[i..]
                    .iter()
                    .any(|s| matches!(s.as_ref(), "-h" | "--help"));
        }
        if a == "--help" {
            return true;
        }
        if VALUE_FLAGS.contains(&a) {
            i += 1;
        } else if OPTIONAL_VALUE_FLAGS.contains(&a) {
            if after.get(i).is_some_and(|v| !v.starts_with('-')) {
                i += 1;
            }
        } else if a.starts_with('-') && !a.starts_with("--") {
            for (n, c) in a[1..].char_indices() {
                match c {
                    'h' => return true,
                    'F' | 'Z' => {
                        if n + 1 == a.len() - 1 {
                            i += 1;
                        }
                        break;
                    }
                    'p' | 'j' => {
                        if n + 1 == a.len() - 1 && after.get(i).is_some_and(|v| !v.starts_with('-'))
                        {
                            i += 1;
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
    false
}

enum Capture {
    Buffered(Vec<u8>),
    Streamed,
}

/// A reader closed the stream (`nikyu run ... | head`, `2>&1 | head`): not a
/// delivery failure, on stdout and stderr alike.
fn is_closed_reader(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::BrokenPipe
}

/// On overflow, replay the prefix and stream the rest. Never truncate or rerun.
/// If the reader of the stream goes away while streaming, stop reading and
/// close the pipe, as a shell pipeline would: the child gets SIGPIPE or a broken-pipe
/// error on its next write and ends on its own terms, with its own exit
/// status. Draining instead would keep an endless writer (`yes`) alive forever.
fn capture(mut input: impl Read, stderr: bool) -> io::Result<Capture> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut streaming = false;
    loop {
        let n = match input.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if !streaming && buffer.len() + n <= MAX_INPUT {
            buffer.extend_from_slice(&chunk[..n]);
            continue;
        }
        let mut writer: Box<dyn Write> = if stderr {
            Box::new(io::stderr())
        } else {
            Box::new(io::stdout())
        };
        let written = (|| {
            if !streaming {
                streaming = true;
                writer.write_all(&std::mem::take(&mut buffer))?;
            }
            writer.write_all(&chunk[..n])?;
            writer.flush()
        })();
        match written {
            Ok(()) => (),
            // Returning drops `input`, which closes the child's pipe.
            Err(e) if is_closed_reader(&e) => return Ok(Capture::Streamed),
            Err(e) => return Err(e),
        }
    }
    Ok(if streaming {
        Capture::Streamed
    } else {
        Capture::Buffered(buffer)
    })
}

fn status_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    status.code().unwrap_or(1)
}

/// Non-empty captured bytes that are not valid UTF-8 and contain no NUL.
/// NUL marks binary data, which stays silent; this is legacy text instead.
fn is_non_utf8_text(bytes: &[u8]) -> bool {
    !bytes.is_empty() && !bytes.contains(&0) && std::str::from_utf8(bytes).is_err()
}

/// Compact all buffered UTF-8 streams first, store them under one lock, then
/// write stdout before stderr. If storing fails, every stream is emitted raw.
/// `no_summary` is set when the command did not exit cleanly. `only_traces` leaves a
/// stream alone unless it holds a stack trace.
fn emit_all(
    ctx: &Context,
    captures: Vec<(Capture, bool)>,
    format: Format,
    no_summary: bool,
    only_traces: bool,
) -> Result<()> {
    let buffered: Vec<(Vec<u8>, bool)> = captures
        .into_iter()
        .filter_map(|(captured, stderr)| match captured {
            Capture::Buffered(bytes) => Some((bytes, stderr)),
            Capture::Streamed => None,
        })
        .collect();
    let eligible: Vec<Option<&str>> = buffered
        .iter()
        .map(|(bytes, _)| {
            // NUL bytes mark binary data even when the bytes happen to be valid UTF-8.
            std::str::from_utf8(bytes)
                .ok()
                .filter(|t| !t.is_empty() && !t.contains('\0'))
                // Output without a stack trace is not touched at all.
                .filter(|t| !only_traces || nikyu_core::looks_like_trace(t))
        })
        .collect();
    let inputs: Vec<&str> = eligible.iter().flatten().copied().collect();
    let mut compacted = if inputs.is_empty() {
        Vec::new()
    } else {
        match ctx.compact_batch(&inputs, format, no_summary) {
            Ok(results) => results,
            Err(e) => {
                nikyu_store::warn!("preserving original output: {e:#}");
                Vec::new()
            }
        }
    }
    .into_iter();
    let stored = compacted.len() > 0;
    let mut parts = Vec::with_capacity(buffered.len());
    for ((bytes, stderr), text) in buffered.iter().zip(&eligible) {
        let content = match (text, stored) {
            (Some(_), true) => compacted
                .next()
                .map(|result| result.content.into_bytes())
                .unwrap_or_else(|| bytes.clone()),
            _ => bytes.clone(),
        };
        parts.push((content, *stderr));
    }
    // Unlocked handles lock per write: a stream that is not written is never locked,
    // so an abandoned reader still blocked on that stream cannot stall the other one.
    let written = write_streams(&parts, &mut io::stdout(), &mut io::stderr());
    // After the original streams, so their bytes and order stay unchanged. The
    // notice is the last thing written to stderr.
    for (bytes, is_stderr) in &buffered {
        if is_non_utf8_text(bytes) {
            let stream = if *is_stderr { "stderr" } else { "stdout" };
            nikyu_store::warn!(
                "{stream} is not valid UTF-8; passed through unchanged (on Windows, try PYTHONUTF8=1 or a UTF-8 console code page)"
            );
        }
    }
    written
}

/// Write every part to its stream. A failing stream must not suppress the
/// other one: keep writing the remaining parts and report the first error
/// after all of them were attempted. A stream closed by its reader (`| head`)
/// is not an error: its remaining parts are skipped and `run` keeps the
/// child's exit status.
fn write_streams(
    parts: &[(Vec<u8>, bool)],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<()> {
    let mut failed: [Option<io::Error>; 2] = [None, None];
    let mut closed = [false; 2];
    for (content, is_stderr) in parts {
        let index = usize::from(*is_stderr);
        if failed[index].is_some() || closed[index] {
            continue;
        }
        let stream: &mut dyn Write = if *is_stderr { stderr } else { stdout };
        match stream.write_all(content).and_then(|()| stream.flush()) {
            Ok(()) => (),
            Err(e) if is_closed_reader(&e) => closed[index] = true,
            Err(e) => failed[index] = Some(e),
        }
    }
    match failed {
        [Some(e), _] => Err(anyhow::Error::new(e).context("cannot write stdout")),
        [None, Some(e)] => Err(anyhow::Error::new(e).context("cannot write stderr")),
        [None, None] => Ok(()),
    }
}

pub fn run(
    ctx: &Context,
    args: &[OsString],
    format: Option<Format>,
    timeout: Option<u64>,
) -> Result<i32> {
    ensure!(!args.is_empty(), "a command is required after --");
    // Without --format and without a format for the command, a program that may end in a
    // stack trace is buffered like the other formats, but only if nobody watches it live.
    let mut only_traces = false;
    let format = format.unwrap_or_else(|| {
        let detected = detect(args);
        if detected == Format::Raw && !io::stdout().is_terminal() && may_trace(args) {
            only_traces = true;
            return Format::Trace;
        }
        detected
    });
    // Inherit the terminal/process group for ordinary interactive passthrough.
    // Moving an interactive Unix child to a background group would cause SIGTTIN.
    if format == Format::Raw && timeout.is_none() {
        return match Command::new(&args[0]).args(&args[1..]).status() {
            Ok(status) => Ok(status_code(status)),
            Err(e) => {
                nikyu_store::warn!("could not launch {:?}: {e}", args[0]);
                Ok(if e.kind() == io::ErrorKind::NotFound {
                    127
                } else {
                    126
                })
            }
        };
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&cancelled);
    ctrlc::set_handler(move || signal.store(true, Ordering::SeqCst))?;
    let mut command = Command::new(&args[0]);
    command.args(&args[1..]).stdin(Stdio::inherit());
    if format != Format::Raw {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
    }
    let mut command = process_wrap::std::CommandWrap::from(command);
    #[cfg(unix)]
    command.wrap(process_wrap::std::ProcessGroup::leader());
    #[cfg(windows)]
    command.wrap(process_wrap::std::JobObject);
    let mut child = match spawn_retrying_busy(|| command.spawn(), thread::sleep) {
        Ok(child) => child,
        Err(e) => {
            nikyu_store::warn!("could not launch {:?}: {e}", args[0]);
            return Ok(if e.kind() == io::ErrorKind::NotFound {
                127
            } else {
                126
            });
        }
    };
    let stdout = child
        .stdout()
        .take()
        .map(|pipe| thread::spawn(move || capture(pipe, false)));
    let stderr = child
        .stderr()
        .take()
        .map(|pipe| thread::spawn(move || capture(pipe, true)));
    let start = Instant::now();
    let mut forced = None;
    let status = loop {
        let finished = stdout.as_ref().is_none_or(thread::JoinHandle::is_finished)
            && stderr.as_ref().is_none_or(thread::JoinHandle::is_finished);
        if let Some(status) = child.try_wait()?
            && finished
        {
            break status;
        }
        if cancelled.load(Ordering::SeqCst)
            || timeout.is_some_and(|t| start.elapsed() >= Duration::from_secs(t))
        {
            forced = Some(if cancelled.load(Ordering::SeqCst) {
                130
            } else {
                124
            });
            child.start_kill()?;
            break child.wait()?;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let mut delivery_failed = false;
    let mut captures = Vec::new();
    // After a forced end, a reader can still be blocked writing streamed output to
    // Nikyu's own stdout or stderr when nobody reads it, so joining it could wait
    // forever. Wait a short grace period, then leave such a reader behind; it holds
    // that stream's lock, so nothing more is written to that stream.
    let grace = Instant::now() + Duration::from_secs(2);
    let mut stuck = [false; 2];
    for (reader, is_stderr) in [(stdout, false), (stderr, true)] {
        if let Some(reader) = reader {
            while forced.is_some() && !reader.is_finished() && Instant::now() < grace {
                thread::sleep(Duration::from_millis(10));
            }
            if forced.is_some() && !reader.is_finished() {
                stuck[usize::from(is_stderr)] = true;
                delivery_failed = true;
                continue;
            }
            match reader.join() {
                Ok(Ok(captured)) => captures.push((captured, is_stderr)),
                Ok(Err(error)) => {
                    nikyu_store::warn!("failed to capture child output: {error}");
                    delivery_failed = true;
                }
                Err(_) => {
                    nikyu_store::warn!("output reader panicked");
                    delivery_failed = true;
                }
            }
        }
    }
    if stuck[0] && !stuck[1] {
        nikyu_store::warn!("stdout not delivered: nobody read it before the run ended");
    }
    // Never replace a real child failure with an optimizer/storage status.
    // A summary headline must never describe a run that failed, timed out or was interrupted.
    let clean_exit = forced.is_none() && status.success();
    if let Err(e) = emit_all(ctx, captures, format, !clean_exit, only_traces)
        && !stuck[1]
    {
        nikyu_store::warn!("output delivery failed: {e:#}");
        delivery_failed = true;
    }
    let code = forced.unwrap_or_else(|| status_code(status));
    Ok(if code == 0 && delivery_failed {
        2
    } else {
        code
    })
}

/// Maximum number of extra spawn attempts after a transient `ExecutableFileBusy`.
const SPAWN_BUSY_RETRIES: u32 = 5;
/// Runs `spawn` and retries it with a short backoff while it fails with
/// `ExecutableFileBusy` (`ETXTBSY` on Linux). That error means no process was
/// started: another thread still holds a write handle to a freshly written
/// executable, typically inherited by a concurrent fork. Every other error,
/// and any success, is returned at once, so a started process is never
/// started again.
fn spawn_retrying_busy<T>(
    mut spawn: impl FnMut() -> io::Result<T>,
    mut sleep: impl FnMut(Duration),
) -> io::Result<T> {
    let mut retries = 0;
    loop {
        match spawn() {
            Err(e)
                if e.kind() == io::ErrorKind::ExecutableFileBusy
                    && retries < SPAWN_BUSY_RETRIES =>
            {
                retries += 1;
                sleep(Duration::from_millis(10 + 2 * u64::from(retries)));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }
    fn assert_formats(cases: &[(&[&str], Format)]) {
        for (command, format) in cases {
            assert_eq!(detect(&args(command)), *format, "{command:?}");
        }
    }

    #[test]
    fn non_utf8_text_notice_only_for_invalid_utf8_without_nul() {
        assert!(!is_non_utf8_text("ünï".as_bytes()));
        assert!(!is_non_utf8_text(b"plain ascii\n"));
        assert!(is_non_utf8_text(b"caf\xe9\n"));
        assert!(!is_non_utf8_text(b"caf\xe9\0\n"));
        assert!(!is_non_utf8_text(b"abc\0\n"));
        assert!(!is_non_utf8_text(b""));
    }

    #[test]
    fn cargo_global_help_version_and_dangling_values_are_raw() {
        let raw = Format::Raw;
        assert_formats(&[
            (&["cargo", "-h", "test"], raw),
            (&["cargo", "--help", "build"], raw),
            (&["cargo", "-V", "tree"], raw),
            (&["cargo", "--version", "test"], raw),
            (&["cargo", "-qh", "test"], raw),
            (&["cargo", "-qV", "tree"], raw),
            (&["cargo", "-C", "dir", "-h", "test"], raw),
            (&["cargo", "-C"], raw),
            (&["cargo", "--explain", "E0382"], raw),
        ]);
        for command in [
            &["cargo", "-h", "run"][..],
            &["cargo", "-V", "run"],
            &["cargo", "-C"],
        ] {
            assert!(!may_trace_command(&args(command)), "{command:?}");
        }
    }

    #[test]
    fn cargo_global_option_values_do_not_pollute_subcommand_checks() {
        assert_formats(&[
            (&["cargo", "-C", "-i", "tree"], Format::CargoTree),
            (&["cargo", "-Chere", "tree"], Format::CargoTree),
            (&["cargo", "-C", "--nocapture", "test"], Format::Cargo),
            (
                &["cargo", "--config", "--message-format=json", "build"],
                Format::Cargo,
            ),
            (&["cargo", "-Zhelp", "build"], Format::Cargo),
        ]);
    }

    #[test]
    fn cargo_tree_guards_help_version_and_option_values() {
        let raw = Format::Raw;
        let tree = Format::CargoTree;
        assert_formats(&[
            (&["cargo", "tree", "-h"], raw),
            (&["cargo", "tree", "--help"], raw),
            (&["cargo", "tree", "-V"], raw),
            (&["cargo", "tree", "--version"], raw),
            (&["cargo", "tree", "-qV"], raw),
            (&["cargo", "tree", "-qh"], raw),
            (&["cargo", "tree", "-qd"], raw),
            (&["cargo", "tree", "-v"], tree),
            (&["cargo", "tree", "-q"], tree),
            (&["cargo", "tree", "-e", "normal"], tree),
            (&["cargo", "tree", "-F", "h"], tree),
            (&["cargo", "tree", "--prune", "-i"], tree),
            (
                &["cargo", "tree", "-p", "my-crate", "--prefix", "indent"],
                tree,
            ),
        ]);
    }

    #[test]
    fn cargo_build_like_help_is_guarded() {
        let raw = Format::Raw;
        let cargo = Format::Cargo;
        assert_formats(&[
            (&["cargo", "test", "-h"], raw),
            (&["cargo", "test", "--help"], raw),
            (&["cargo", "test", "-qh"], raw),
            (&["cargo", "test", "--", "--help"], raw),
            (&["cargo", "test", "--", "-h"], raw),
            (&["cargo", "build", "--help"], raw),
            (&["cargo", "check", "-h"], raw),
            (&["cargo", "clippy", "--help"], raw),
            (&["cargo", "test", "--", "--nocapture"], raw),
            (&["cargo", "test", "-F", "h"], cargo),
            (&["cargo", "test", "-p", "my-crate"], cargo),
            (&["cargo", "test", "--", "--test-threads=1"], cargo),
            (
                &["cargo", "clippy", "--all-targets", "--", "-D", "warnings"],
                cargo,
            ),
        ]);
    }

    #[test]
    fn unknown_and_interactive_commands_are_not_intercepted() {
        assert_eq!(detect(&args(&["git", "blame", "README.md"])), Format::Raw);
        assert_eq!(detect(&args(&["pytest", "--pdb"])), Format::Raw);
        assert_eq!(detect(&args(&["vitest"])), Format::Raw);
        assert_eq!(
            detect(&args(&["python", "-m", "pytest", "-v"])),
            Format::Pytest
        );
    }

    #[test]
    fn python_interpreter_option_values_do_not_hide_ruff_and_mypy() {
        for (command, format) in [
            (
                &["python", "-X", "ruff", "-m", "ruff", "check", "."][..],
                Format::Ruff,
            ),
            (
                &["python", "-W", "ruff", "-m", "ruff", "check", "."],
                Format::Ruff,
            ),
            (
                &["python", "-X", "-mruff", "-m", "ruff", "check", "."],
                Format::Ruff,
            ),
            (
                &["python3.12", "-X", "ruff", "-m", "ruff", "check", "."],
                Format::Ruff,
            ),
            (
                &["py", "-3.12", "-X", "ruff", "-m", "ruff", "check", "."],
                Format::Ruff,
            ),
            (
                &["python", "-X", "ruff=äöü", "-m", "ruff", "check", "."],
                Format::Ruff,
            ),
            (
                &[
                    "python",
                    "-X",
                    "--output-format=json",
                    "-m",
                    "ruff",
                    "check",
                    ".",
                ],
                Format::Ruff,
            ),
            (
                &["python", "-X", "--output=json", "-m", "mypy", "src"],
                Format::Mypy,
            ),
            (
                &["python", "-X", "ruff", "-mruff", "check", "."],
                Format::Ruff,
            ),
            (
                &[
                    "python", "-X", "ruff", "-m", "ruff", "format", "--check", ".",
                ],
                Format::Raw,
            ),
            (
                &[
                    "python",
                    "-X",
                    "ruff",
                    "-m",
                    "ruff",
                    "check",
                    "--output-format",
                    "json",
                    ".",
                ],
                Format::Raw,
            ),
            (
                &[
                    "python",
                    "-X",
                    "ruff",
                    "-m",
                    "ruff",
                    "check",
                    "--output-format=json",
                    ".",
                ],
                Format::Raw,
            ),
            (&["python", "-X", "ruff", "-m", "ruff"], Format::Raw),
            (
                &["python", "-X", "ruff", "-m", "other", "check"],
                Format::Raw,
            ),
            (
                &[
                    "python",
                    "-X",
                    "--output=json",
                    "-m",
                    "mypy",
                    "--output=json",
                    "src",
                ],
                Format::Raw,
            ),
            (&["python", "-X"], Format::Raw),
            (&["python", "-m"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
    }

    #[test]
    fn dash_w_is_not_interactive_for_git_or_uv_run() {
        for (command, format) in [
            (&["git", "diff", "-w", "HEAD~5"][..], Format::GitDiff),
            (
                &["git", "diff", "--ignore-all-space", "HEAD~5"],
                Format::GitDiff,
            ),
            (&["git", "log", "-w", "-5"], Format::GitLog),
            (&["git", "log", "-5"], Format::GitLog),
            (
                &["uv", "run", "-w", "pytest", "pytest", "-v"],
                Format::Pytest,
            ),
            (
                &["uv", "run", "--with", "pytest", "pytest", "-v"],
                Format::Pytest,
            ),
            (&["uvx", "-w", "pytest-cov", "pytest", "-v"], Format::Pytest),
            (
                &["uv", "tool", "run", "-w", "pytest-cov", "pytest", "-v"],
                Format::Pytest,
            ),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
    }

    #[test]
    fn dash_w_still_forces_raw_for_watch_and_workspace_commands() {
        for command in [
            &["tsc", "-w"][..],
            &["tsc", "--noEmit", "--watch"],
            &["vitest", "run", "--watch"],
            &["npm", "test", "-w", "web"],
            &["npm", "run", "-w", "web", "build"],
            &["pytest", "--pdb"],
            &["unknown-cmd", "-w"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }

    #[test]
    fn cargo_test_with_uncaptured_output_is_not_compacted() {
        assert_eq!(detect(&args(&["cargo", "test"])), Format::Cargo);
        for flag in ["--nocapture", "--show-output", "--no-capture"] {
            assert_eq!(
                detect(&args(&["cargo", "test", "--", flag])),
                Format::Raw,
                "{flag}"
            );
        }
    }

    #[test]
    fn pytest_is_detected_through_interpreters_launchers_and_uv_run() {
        for command in [
            &["pytest", "-n", "4"][..],
            &["py.test", "-v"],
            &["C:/proj/.venv/Scripts/pytest.exe", "tests"],
            &["python3.12", "-m", "pytest"],
            &["Python.EXE", "-mpytest", "-q"],
            &[
                "python", "-X", "utf8", "-u", "-B", "-m", "pytest", "-n", "auto",
            ],
            &["python", "-Wignore", "-I", "-m", "pytest"],
            &["py", "-m", "pytest", "-v"],
            &["py.exe", "-3.12", "-m", "pytest"],
            &["py", "-3", "-W", "error", "-m", "pytest"],
            &["py", "-V:3.14", "-m", "pytest"],
            &["py", "-3.13-64", "-X", "utf8", "-m", "pytest"],
            &["uv", "run", "pytest", "-n", "4"],
            &[
                "uv.exe",
                "run",
                "--frozen",
                "--with",
                "pytest-xdist",
                "pytest",
            ],
            &[
                "uv",
                "--directory",
                "api",
                "run",
                "-p",
                "3.12",
                "--",
                "pytest",
            ],
            &["uv", "run", "python", "-m", "pytest"],
            &["uv", "run", "--module", "pytest", "-q"],
            &["uv", "run", "-m", "pytest"],
            &["uv", "run", "--reinstall-package", "foo", "pytest"],
            &["uv", "run", "--upgrade-package", "bar", "pytest", "-q"],
            &[
                "uv",
                "run",
                "-P",
                "baz",
                "-i",
                "https://example.com/simple",
                "pytest",
            ],
        ] {
            assert_eq!(detect(&args(command)), Format::Pytest, "{command:?}");
        }
        for command in [
            &["python"][..],
            &["python", "tests.py"],
            &["python", "-c", "import pytest", "-m", "pytest"],
            &["python", "-i", "-m", "pytest"],
            &["python", "--version"],
            &["python", "-m", "pytest_cov"],
            &["pythonista", "-m", "pytest"],
            &["py", "-0"],
            &["py", "-3", "script.py", "-m", "pytest"],
            &["py.test", "--pdb"],
            &["python", "-m", "pytest", "--trace"],
            &["uv"],
            &["uv", "run"],
            &["uv", "pip", "install", "pytest"],
            &["uv", "tool", "install", "pytest"],
            &["uv", "run", "--unknown-option", "value", "pytest"],
            &["uv", "run", "-m", "pip"],
            &["uv", "run", "pytest", "--pdb"],
            &[
                "uv",
                "run",
                "--reinstall-package",
                "pytest",
                "python",
                "x.py",
            ],
            &[
                "uv",
                "run",
                "--refresh-package",
                "pytest",
                "python",
                "-c",
                "pass",
            ],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }

    #[test]
    fn uv_run_unwraps_wrapped_commands_for_format_detection() {
        for (command, format) in [
            (&["uv", "run", "pytest"][..], Format::Pytest),
            (
                &["uv", "run", "-w", "pytest", "pytest", "-v"],
                Format::Pytest,
            ),
            (&["uv", "run", "--with", "pytest", "pytest"], Format::Pytest),
            (&["uv", "run", "-m", "pytest"], Format::Pytest),
            (&["uv", "run", "ruff", "check"], Format::Ruff),
            (&["uv", "run", "ruff", "check", "--help"], Format::Raw),
            (&["uv", "run", "mypy", "src"], Format::Mypy),
            (&["uv", "run", "mypy", "--version"], Format::Raw),
            (&["uv", "run", "-m", "mypy", "src"], Format::Mypy),
            (&["uv", "run", "cargo", "test"], Format::Cargo),
            (&["uv", "run", "git", "diff"], Format::GitDiff),
            (&["uv", "tool", "run", "pytest"], Format::Pytest),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
        for command in [
            &["uv", "run"][..],
            &["uv", "tool", "install", "pytest"],
            &["uv", "run", "pytest", "--pdb"],
            &["uv", "run", "--unknown-option", "value", "pytest"],
            &["uv", "run", "-m", "pip"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }

    #[test]
    fn uvx_and_uv_tool_run_unwrap_wrapped_commands_for_format_detection() {
        for (command, format) in [
            (&["uvx", "ruff", "check"][..], Format::Ruff),
            (&["uvx", "ruff", "check", "--show-settings"], Format::Raw),
            (&["uvx", "pytest", "-v"], Format::Pytest),
            (&["uvx", "mypy", "src"], Format::Mypy),
            (&["uvx", "mypy", "-h"], Format::Raw),
            (&["uvx", "--from", "ruff", "ruff", "check"], Format::Ruff),
            (&["uvx", "--from=pytest", "pytest", "-v"], Format::Pytest),
            (&["uvx", "-w", "pytest-cov", "pytest", "-v"], Format::Pytest),
            (&["uvx", "--with", "pytest-cov", "pytest"], Format::Pytest),
            (&["uvx", "--", "ruff", "check"], Format::Ruff),
            (
                &["uvx", "--with-executables-from", "pkg", "ruff", "check"],
                Format::Ruff,
            ),
            (
                &["uvx", "--with-executables-from=pkg", "mypy", "src"],
                Format::Mypy,
            ),
            (&["uv", "tool", "run", "ruff", "check"], Format::Ruff),
            (
                &[
                    "uv", "--quiet", "tool", "run", "--from", "ruff", "ruff", "check",
                ],
                Format::Ruff,
            ),
            (
                &["uv", "tool", "run", "-w", "pytest-cov", "pytest", "-v"],
                Format::Pytest,
            ),
            (&["uv", "tool", "run", "--", "mypy", "src"], Format::Mypy),
            (
                &["uv", "tool", "run", "--from=ruff", "ruff", "check"],
                Format::Ruff,
            ),
            (&["env", "CI=1", "uvx", "pytest", "-v"], Format::Pytest),
            (&["bash", "-c", "uvx ruff check"], Format::Ruff),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
        for command in [
            &["uv", "tool", "install", "ruff"][..],
            &["uv", "tool", "list"],
            &["uv", "tool", "upgrade", "ruff"],
            &["uv", "tool", "uninstall", "ruff"],
            &["uvx"],
            &["uvx", "--from", "ruff"],
            &["uvx", "-w", "pkg"],
            &["uv", "tool", "run"],
            &["uv", "tool", "run", "--"],
            &["uvx", "ruff", "check", "--output-format", "json"],
            &["uv", "tool", "run", "mypy", "--output", "json", "src"],
            &["uvx", "ruff@0.9", "check"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }

    #[test]
    fn cargo_build_and_test_commands_are_detected_after_toolchain_and_options() {
        for command in [
            &["cargo", "test"][..],
            &["cargo", "build", "--release", "--locked"],
            &["cargo", "check", "--workspace"],
            &["cargo", "clippy", "--all-targets", "--", "-D", "warnings"],
            &["cargo", "t"],
            &[
                "cargo",
                "+1.98.1-x86_64-pc-windows-gnullvm",
                "test",
                "--target",
                "x",
            ],
            &["cargo", "-q", "--color", "never", "--locked", "clippy"],
            &[
                "cargo",
                "--config",
                "net.offline=true",
                "-Z",
                "unstable",
                "build",
            ],
            &["cargo", "-C", "crates/core", "--color=never", "check"],
            &[
                "/home/me/.cargo/bin/cargo",
                "test",
                "--",
                "--test-threads=1",
            ],
            &["Cargo.EXE", "test"],
        ] {
            assert_eq!(detect(&args(command)), Format::Cargo, "{command:?}");
        }
        for command in [
            &["cargo"][..],
            &["cargo", "run"],
            &["cargo", "fmt", "--check"],
            &["cargo", "watch", "-x", "test"],
            &["cargo", "--list"],
            &["cargo", "+nightly"],
            &["cargo", "test", "--watch"],
            &["cargo", "--unknown-option", "value", "test"],
            &["cargo", "--", "test"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }

    #[test]
    fn only_windows_executable_extensions_are_stripped_from_the_program() {
        for (command, format) in [
            (&["PYTEST.CMD", "-q"][..], Format::Pytest),
            (&["C:/tools/cargo.bat", "test"], Format::Cargo),
            (&["uv.com", "run", "pytest"], Format::Pytest),
            (&["Git.Exe", "status"], Format::GitStatus),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
        for command in [
            &["cargo.sh", "test"][..],
            &["./scripts/pytest.sh", "-v"],
            &["pytest.ps1", "-q"],
            &["cargo.py", "build"],
            &["python.sh", "-m", "pytest"],
            &["uv.sh", "run", "pytest"],
            &["cargo.exe.sh", "test"],
            &["pytest.exe.bak", "-q"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }

    #[test]
    fn programs_that_may_end_in_a_stack_trace_are_recognized() {
        for command in [
            &["python", "app.py"][..],
            &["python3.12", "-X", "utf8", "app.py", "--port", "1"],
            &["py", "-3.12", "app.py"],
            &["python", "-c", "print(1)"],
            &["python", "-m", "unittest", "tests.test_api"],
            &["PYTHON.EXE", "app.py"],
            &["node", "server.js"],
            &["node", "--require", "dotenv/config", "app.js"],
            &["node.exe", "-e", "console.log(1)"],
            &["tsx", "src/main.ts"],
            &["ts-node", "src/main.ts"],
            &["cargo", "run"],
            &["cargo", "+nightly", "run", "--release", "--", "--flag"],
            &["cargo", "r"],
            &["dotnet", "run", "--project", "App"],
            &["java", "-jar", "app.jar"],
            &["uv", "run", "python", "app.py"],
        ] {
            assert!(may_trace(&args(command)), "{command:?}");
        }
        for command in [
            &["python"][..],
            &["python", "-i", "app.py"],
            &["python", "-m", "http.server", "8000"],
            &["python", "-m", "pdb", "app.py"],
            &["python", "manage.py", "runserver"],
            &["python", "-V"],
            &["node"],
            &["node", "--watch", "app.js"],
            &["node", "--inspect", "app.js"],
            &["node", "serve"],
            &["cargo", "build"],
            &["cargo", "watch", "-x", "run"],
            &["dotnet", "build"],
            &["dotnet", "watch", "run"],
            &["java"],
            &["pythonista", "app.py"],
            &["nodemon", "app.js"],
            &["ls", "-l"],
            &["git", "log"],
        ] {
            assert!(!may_trace(&args(command)), "{command:?}");
        }
        // Commands with a format of their own never reach this check.
        assert_eq!(detect(&args(&["python", "-m", "pytest"])), Format::Pytest);
        assert_eq!(detect(&args(&["python", "app.py"])), Format::Raw);
    }

    #[test]
    fn tool_commands_are_detected() {
        for (command, format) in [
            (&["git", "diff"][..], Format::GitDiff),
            (
                &["git", "-C", "repo", "--no-pager", "diff", "HEAD~1"],
                Format::GitDiff,
            ),
            (&["git", "log", "-p", "-n", "3"], Format::GitLog),
            (&["git.exe", "show", "HEAD"], Format::GitLog),
            // A file at a revision is a blob, not a patch.
            (&["git", "show", "HEAD:src/main.rs"], Format::Raw),
            (&["git", "show", "v1.0:README.md"], Format::Raw),
            (&["git", "show", ":staged.txt"], Format::Raw),
            (
                &["git", "-c", "core.pager=cat", "status"],
                Format::GitStatus,
            ),
            (&["git", "diff", "--word-diff"], Format::Raw),
            (&["git", "log", "-p", "--color-words"], Format::Raw),
            (&["git", "blame", "x"], Format::Raw),
            (&["git"], Format::Raw),
            (&["npm", "install"], Format::Npm),
            (&["npm.cmd", "ci", "--loglevel", "http"], Format::Npm),
            (&["npm", "i", "express"], Format::Npm),
            (&["npm", "run", "build"], Format::Raw),
            (&["npm", "test"], Format::Raw),
            (&["pip", "install", "requests"], Format::Pip),
            (&["pip3.12", "-q", "install", "-r", "req.txt"], Format::Pip),
            (&["python", "-m", "pip", "install", "pytest"], Format::Pip),
            (
                &["python", "-m", "pip", "-q", "install", "requests"],
                Format::Pip,
            ),
            (&["python", "-mpip", "wheel", "."], Format::Pip),
            (
                &["py", "-3.12", "-m", "pip", "download", "rich"],
                Format::Pip,
            ),
            (
                &["python", "-W", "pip", "-m", "pip", "install", "requests"],
                Format::Pip,
            ),
            (&["pip", "show", "wheel"], Format::Raw),
            (&["pip", "--", "install"], Format::Raw),
            (&["python", "-m", "pip", "show", "wheel"], Format::Raw),
            (&["python", "-m", "pip", "uninstall", "wheel"], Format::Raw),
            (&["python", "-m", "pip", "show", "install"], Format::Raw),
            (
                &["python", "-m", "pip", "--no-cache-dir", "show", "wheel"],
                Format::Raw,
            ),
            (&["python", "-m", "pip", "list", "wheel"], Format::PipList),
            (
                &["python", "-m", "pip", "freeze", "wheel"],
                Format::PipFreeze,
            ),
            (
                &["python", "-W", "pip", "-m", "pip", "show", "wheel"],
                Format::Raw,
            ),
            (&["python", "-m", "pip", "--", "install"], Format::Raw),
            (&["pip", "list"], Format::PipList),
            (&["pipx", "install", "ruff"], Format::Raw),
            (&["python", "-m", "pip", "list"], Format::PipList),
            (&["uv", "pip", "install", "rich"], Format::Raw),
            (&["dotnet", "build"], Format::Dotnet),
            (&["dotnet.exe", "test", "--no-build"], Format::Dotnet),
            (
                &["dotnet", "publish", "-c", "Release", "-v", "q"],
                Format::Dotnet,
            ),
            (&["dotnet", "pack"], Format::Dotnet),
            (&["dotnet", "test", "--", "-h"], Format::Dotnet),
            (&["dotnet", "build", "--help"], Format::Raw),
            (&["dotnet", "test", "-h"], Format::Raw),
            (&["dotnet", "publish", "-?"], Format::Raw),
            (&["dotnet", "pack", "/?"], Format::Raw),
            (&["dotnet", "build", "/h"], Format::Raw),
            (&["dotnet", "-h", "build"], Format::Raw),
            (&["dotnet", "build", "-o", "-h"], Format::Dotnet),
            (&["dotnet", "test", "--filter", "/h"], Format::Dotnet),
            (&["dotnet", "test", "--logger", "-?"], Format::Dotnet),
            (
                &["dotnet", "publish", "-c", "Release", "-o", "/h"],
                Format::Dotnet,
            ),
            (&["dotnet", "build", "--output=x", "-p:A=B"], Format::Dotnet),
            (&["dotnet", "build", "-o", "x", "-h"], Format::Raw),
            (&["dotnet", "build", "-o"], Format::Raw),
            (&["dotnet", "run"], Format::Raw),
            (&["dotnet", "new", "xunit"], Format::Raw),
            (&["dotnet", "watch", "test"], Format::Raw),
            (&["dotnet", "--list-sdks"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
    }

    #[test]
    fn shell_and_package_runner_wrappers_are_judged_by_the_command_they_start() {
        for (command, format) in [
            (&["bash", "-c", "cargo test"][..], Format::Cargo),
            (&["sh", "-lc", "cargo test --workspace 2>&1"], Format::Cargo),
            (&["/bin/zsh", "-c", "CI=1 pytest -q tests/"], Format::Pytest),
            (&["fish", "-c", "git diff HEAD~1"], Format::GitDiff),
            (&["bash", "-c", "bash -c 'cargo test'"], Format::Cargo),
            (&["bash", "-c", "npx vitest run"], Format::Vitest),
            (&["bash", "-c", "dotnet test --no-build"], Format::Dotnet),
            (
                &["powershell", "-NoProfile", "-Command", "cargo test"],
                Format::Cargo,
            ),
            (
                &[
                    "pwsh",
                    "-NoLogo",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-c",
                    "dotnet",
                    "test",
                ],
                Format::Dotnet,
            ),
            (&["cmd", "/c", "dotnet build"], Format::Dotnet),
            (
                &[
                    "CMD.EXE",
                    "/d",
                    "/s",
                    "/c",
                    "\"C:\\tools\\dotnet.exe\" test --no-build",
                ],
                Format::Dotnet,
            ),
            (&["npx", "vitest", "run"], Format::Vitest),
            (&["npx", "--yes", "vitest", "run"], Format::Vitest),
            (&["pnpm", "exec", "vitest", "run"], Format::Vitest),
            (&["bunx", "vitest", "run"], Format::Vitest),
            // Not one plain command: the output is not the command's own.
            (&["bash", "-c", "cd app && cargo test"], Format::Raw),
            (&["bash", "-c", "cargo test | tail -n 20"], Format::Raw),
            (&["bash", "-c", "cargo test > out.txt"], Format::Raw),
            (&["bash", "-c", "cargo test; echo done"], Format::Raw),
            (&["bash", "-c", "cargo test &"], Format::Raw),
            (&["bash", "-c", "echo $(cargo test)"], Format::Raw),
            (&["bash", "-c", "cargo test `pwd`"], Format::Raw),
            (&["bash", "-c", "cargo test\ncargo build"], Format::Raw),
            (&["bash", "-c", "cargo test 'unbalanced"], Format::Raw),
            (&["bash", "-c", ""], Format::Raw),
            (&["bash", "-c", "FOO=1"], Format::Raw),
            (&["pwsh", "-Command", "& cargo test"], Format::Raw),
            (&["cmd", "/c", "cargo test & echo done"], Format::Raw),
            (
                &[
                    "pwsh",
                    "-Command",
                    "dotnet test --logger \"console;verbosity=normal\"",
                ],
                Format::Dotnet,
            ),
            (&["bash", "-c", "cargo test -- \"a;b\" | tail"], Format::Raw),
            // Not a command string, interactive, or with arguments of its own.
            (&["bash", "script.sh"], Format::Raw),
            (&["bash", "-c", "cargo test", "name"], Format::Raw),
            (&["bash"], Format::Raw),
            (&["pwsh", "-File", "build.ps1"], Format::Raw),
            (&["pwsh", "-NoExit", "-Command", "cargo test"], Format::Raw),
            (&["cmd", "/k", "cargo test"], Format::Raw),
            (&["cmd"], Format::Raw),
            (&["npx", "-p", "vitest", "vitest", "run"], Format::Raw),
            (&["npx", "vitest", "run", "--watch"], Format::Raw),
            (&["npx"], Format::Raw),
            (&["pnpm", "exec"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
    }

    #[test]
    fn exec_dlx_and_bun_x_wrappers_are_judged_by_the_command_they_start() {
        for (command, format) in [
            (&["npm", "exec", "--", "vitest", "run"][..], Format::Vitest),
            (&["npm", "exec", "-y", "--", "tsc", "--noEmit"], Format::Tsc),
            (&["yarn", "exec", "vitest", "run"], Format::Vitest),
            (&["yarn", "exec", "eslint", "."], Format::Eslint),
            (&["pnpm", "dlx", "tsc", "--noEmit"], Format::Tsc),
            (&["yarn", "dlx", "vitest", "run"], Format::Vitest),
            (&["bun", "x", "vitest", "run"], Format::Vitest),
            (&["bun", "x", "--yes", "tsc", "-p", "."], Format::Tsc),
            (&["bash", "-c", "npm exec -- vitest run"], Format::Vitest),
            (&["bash", "-c", "bun x tsc --noEmit"], Format::Tsc),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
        for command in [
            &["npm", "exec", "-w", "web", "--", "vitest", "run"][..],
            &["npm", "exec", "-c", "vitest run"],
            &["pnpm", "dlx", "--package=foo", "vitest", "run"],
            &["yarn", "dlx", "-p", "typescript", "tsc"],
            &["pnpm", "--filter", "web", "exec", "vitest", "run"],
            &["npm", "exec", "--", "tsc", "-w"],
            &["bun", "x", "vitest", "run", "--watch"],
            &["yarn", "exec", "eslint", ".", "-f", "json"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }

    #[test]
    fn test_runner_help_and_info_invocations_stay_raw() {
        for (command, format) in [
            (&["pytest"][..], Format::Pytest),
            (&["pytest", "--help"], Format::Raw),
            (&["pytest", "-h"], Format::Raw),
            (&["pytest", "--version"], Format::Raw),
            (&["pytest", "-V"], Format::Raw),
            (&["pytest", "--fixtures"], Format::Raw),
            (&["pytest", "--fixtures-per-test"], Format::Raw),
            (&["pytest", "--funcargs"], Format::Raw),
            (&["pytest", "--markers"], Format::Raw),
            (&["pytest", "-q", "tests/", "--markers"], Format::Raw),
            (&["py.test", "--help"], Format::Raw),
            (&["python", "-m", "pytest", "--fixtures"], Format::Raw),
            (&["python", "-m", "pytest", "--version"], Format::Raw),
            (&["python3.12", "-mpytest", "-h"], Format::Raw),
            (&["py", "-3", "-m", "pytest", "-V"], Format::Raw),
            (&["uv", "run", "pytest", "--help"], Format::Raw),
            (
                &["uv", "run", "python", "-m", "pytest", "--markers"],
                Format::Raw,
            ),
            (&["uvx", "pytest", "--version"], Format::Raw),
            (&["pytest", "-k", "-h"], Format::Pytest),
            (&["pytest", "-m", "-V"], Format::Pytest),
            (&["pytest", "-p", "--help"], Format::Pytest),
            (&["pytest", "-c", "--version"], Format::Pytest),
            (&["pytest", "-o", "-h"], Format::Pytest),
            (&["pytest", "--rootdir", "--help"], Format::Pytest),
            (&["pytest", "--basetemp", "-h"], Format::Pytest),
            (&["pytest", "--deselect", "--fixtures"], Format::Pytest),
            (&["pytest", "--ignore", "-h"], Format::Pytest),
            (&["pytest", "-k=-h"], Format::Pytest),
            (&["pytest", "--rootdir=-h"], Format::Pytest),
            (&["python", "-m", "pytest", "-k", "-h"], Format::Pytest),
            (&["uv", "run", "pytest", "-m", "--markers"], Format::Pytest),
            (&["pytest", "tests/ünï.py"], Format::Pytest),
            (&["pytest", "--", "--help"], Format::Pytest),
            (&["pytest", "-q", "--", "-V", "--markers"], Format::Pytest),
            (&["pytest", "--collect-only"], Format::Pytest),
            (&["pytest", "--co", "-q"], Format::Pytest),
            (&["vitest", "run"], Format::Vitest),
            (&["vitest", "run", "--help"], Format::Raw),
            (&["vitest", "run", "-h"], Format::Raw),
            (&["vitest", "run", "--version"], Format::Raw),
            (&["vitest", "run", "-v"], Format::Raw),
            (&["npx", "vitest", "run", "--help"], Format::Raw),
            (&["vitest", "run", "-t", "-h"], Format::Vitest),
            (
                &["vitest", "run", "--testNamePattern", "--help"],
                Format::Vitest,
            ),
            (&["vitest", "run", "-c", "--help"], Format::Vitest),
            (&["vitest", "run", "--config", "-v"], Format::Vitest),
            (&["vitest", "run", "--root", "-h"], Format::Vitest),
            (&["vitest", "run", "-p", "-h"], Format::Vitest),
            (&["vitest", "run", "--max-workers", "-h"], Format::Vitest),
            (
                &["vitest", "run", "--test-name-pattern", "--help"],
                Format::Vitest,
            ),
            (
                &["vitest", "run", "--coverage.provider", "-h"],
                Format::Vitest,
            ),
            (
                &["vitest", "run", "--typecheck.tsconfig", "--help"],
                Format::Vitest,
            ),
            (&["vitest", "run", "--reporter", "--help"], Format::Raw),
            (
                &["vitest", "run", "--reporter", "verbose", "-v"],
                Format::Raw,
            ),
            (&["vitest", "run", "src/ünï.test.ts"], Format::Vitest),
            (
                &["vitest", "run", "--dir", "src/ünï", "--help"],
                Format::Raw,
            ),
            (&["vitest", "run", "--", "--help"], Format::Vitest),
            (&["vitest", "run", "--", "-v"], Format::Vitest),
            (&["bun", "test"], Format::Bun),
            (&["bun", "test", "--help"], Format::Raw),
            (&["bun", "test", "-h"], Format::Raw),
            (&["bun", "test", "-t", "--help"], Format::Bun),
            (&["bun", "test", "-t", "-h"], Format::Bun),
            (&["bun", "test", "--test-name-pattern", "-h"], Format::Bun),
            (&["bun", "test", "--timeout", "-h"], Format::Bun),
            (&["bun", "test", "--preload", "--help"], Format::Bun),
            (
                &["bun", "test", "--path-ignore-patterns", "-h"],
                Format::Bun,
            ),
            (&["bun", "test", "--grep", "--help"], Format::Bun),
            (&["bun", "test", "--retry", "-h"], Format::Bun),
            (&["bun", "test", "-t=-h"], Format::Bun),
            (&["bun", "test", "src/ünï.test.ts"], Format::Bun),
            (
                &["bun", "test", "--coverage-dir", "cov/ünï", "-h"],
                Format::Raw,
            ),
            (&["bun", "test", "--", "--help"], Format::Bun),
            (&["bun", "test", "--", "-h"], Format::Bun),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
    }

    #[test]
    fn program_names_split_windows_and_unix_paths_on_every_host() {
        for (program, name) in [
            (r"C:\tools\dotnet.exe", "dotnet"),
            (r"..\node_modules\.bin\tsc.CMD", "tsc"),
            ("/usr/bin/cargo", "cargo"),
            ("python3.12", "python3.12"),
        ] {
            assert_eq!(program_name(&OsString::from(program)), name, "{program}");
        }
    }

    #[test]
    fn package_manager_and_checker_commands_are_detected() {
        for (command, format) in [
            (&["pnpm", "install"][..], Format::Pnpm),
            (&["pnpm.cmd", "add", "left-pad"], Format::Pnpm),
            (&["pnpm", "--silent", "update"], Format::Pnpm),
            (&["pnpm", "dlx", "create-app"], Format::Raw),
            (&["pnpm", "list"], Format::PnpmLs),
            (&["pnpm", "why", "react"], Format::Raw),
            (&["yarn"], Format::Yarn),
            (&["yarn", "install", "--frozen-lockfile"], Format::Yarn),
            (&["yarn.cmd", "add", "left-pad"], Format::Yarn),
            (&["yarn", "dev"], Format::Raw),
            (&["yarn", "--frozen-lockfile"], Format::Yarn),
            (&["yarn", "add", "left-pad", "--", "--help"], Format::Yarn),
            (
                &["yarn", "--cwd", "packages/app", "add", "left-pad"],
                Format::Yarn,
            ),
            (
                &["yarn", "--cwd=packages/app", "add", "left-pad"],
                Format::Yarn,
            ),
            (&["yarn", "--cwd", "packages/app"], Format::Yarn),
            (
                &["yarn", "--cwd", "packages/app", "--frozen-lockfile"],
                Format::Yarn,
            ),
            (
                &["yarn", "--cwd", "install", "--frozen-lockfile"],
                Format::Yarn,
            ),
            (
                &["yarn", "--modules-folder", "custom", "install"],
                Format::Yarn,
            ),
            (&["yarn", "--help"], Format::Raw),
            (&["yarn", "-h"], Format::Raw),
            (&["yarn", "--version"], Format::Raw),
            (&["yarn", "-v"], Format::Raw),
            (&["yarn", "add", "--help"], Format::Raw),
            (&["yarn", "install", "-h"], Format::Raw),
            (&["yarn", "upgrade", "--version"], Format::Raw),
            (&["yarn", "--"], Format::Raw),
            (&["yarn", "--", "add", "left-pad"], Format::Raw),
            (&["yarn", "--cwd"], Format::Raw),
            (&["yarn", "--cwd", "install", "test"], Format::Raw),
            (&["yarn", "--cwd", "packages/app", "--help"], Format::Raw),
            (
                &["yarn", "--cwd", "packages/app", "add", "--help"],
                Format::Raw,
            ),
            (&["bun", "test"], Format::Bun),
            (&["bun.exe", "test", "--bail"], Format::Bun),
            (&["env", "CI=1", "bun", "test"], Format::Bun),
            (&["timeout", "30", "bun", "test"], Format::Bun),
            (&["sh", "-c", "bun test"], Format::Bun),
            (&["bun", "test", "--reporter=junit"], Format::Raw),
            (&["bun", "test", "--reporter", "junit"], Format::Raw),
            (&["bun", "test", "--reporter=dots"], Format::Raw),
            (
                &["bun", "test", "--reporter-outfile", "report.xml"],
                Format::Raw,
            ),
            (&["bun", "test", "--watch"], Format::Raw),
            (&["bun", "install"], Format::Raw),
            (&["bun", "run", "dev"], Format::Raw),
            (&["tsc"], Format::Tsc),
            (&["tsc.cmd", "-p", "."], Format::Tsc),
            (&["tsc", "--noEmit"], Format::Tsc),
            (&["tsc", "-p", "tsconfig.json"], Format::Tsc),
            (&["tsc", "-p", "-h"], Format::Tsc),
            (&["tsc", "--help"], Format::Raw),
            (&["tsc", "-v"], Format::Raw),
            (&["tsc", "--version"], Format::Raw),
            (&["tsc", "--init"], Format::Raw),
            (&["tsc", "--showConfig"], Format::Raw),
            (&["tsc", "--SHOWCONFIG"], Format::Raw),
            (&["tsc", "--listFilesOnly"], Format::Raw),
            (&["tsc", "--all"], Format::Raw),
            (&["tsc", "--noEmit", "--watch"], Format::Raw),
            (&["eslint", "."], Format::Eslint),
            (&["eslint", "src/häuser.js"], Format::Eslint),
            (&["eslint", "-f", "stylish", "src"], Format::Eslint),
            (&["eslint", "-c", ".eslintrc.json", "src"], Format::Eslint),
            (&["eslint", "-c", "-h.json", "src"], Format::Eslint),
            (&["eslint", "--rule", "no-v", "src"], Format::Eslint),
            (&["eslint", "src", "--", "--help"], Format::Eslint),
            (&["eslint", "--format=stylish", "src"], Format::Eslint),
            (&["eslint", "--help"], Format::Raw),
            (&["eslint", "-v"], Format::Raw),
            (&["eslint", "--version"], Format::Raw),
            (&["eslint", "--init"], Format::Raw),
            (&["eslint", "--env-info"], Format::Raw),
            (&["eslint", "--print-config", "file.js"], Format::Raw),
            (&["eslint", "--print-config=file.js"], Format::Raw),
            (&["eslint", "-f", "json", "src"], Format::Raw),
            (&["eslint", "--format", "unix"], Format::Raw),
            (&["eslint", "-f"], Format::Raw),
            (&["mypy", "pkg"], Format::Mypy),
            (&["python", "-m", "mypy", "pkg"], Format::Mypy),
            (&["py", "-m", "mypy"], Format::Mypy),
            (&["mypy", "--help"], Format::Raw),
            (&["mypy", "-h"], Format::Raw),
            (&["mypy", "-V"], Format::Raw),
            (&["mypy", "--version"], Format::Raw),
            (&["python", "-m", "mypy", "--help"], Format::Raw),
            (&["mypy", "-v", "src"], Format::Mypy),
            (&["mypy", "--config-file", "-h", "src"], Format::Mypy),
            (&["mypy", "-p", "-V"], Format::Mypy),
            (&["mypy", "src", "--", "--help"], Format::Mypy),
            (&["ruff", "check", "--help"], Format::Raw),
            (&["ruff", "check", "-h"], Format::Raw),
            (&["ruff", "check", "--show-settings"], Format::Raw),
            (&["ruff", "check", "--show-files"], Format::Raw),
            (&["python", "-m", "ruff", "check", "-h"], Format::Raw),
            (&["ruff", "check", "--config", "-h.toml", "."], Format::Ruff),
            (&["ruff", "check", "--select", "F401", "."], Format::Ruff),
            (&["ruff", "check", ".", "--", "--help"], Format::Ruff),
            (&["npx", "tsc", "-p", "."], Format::Tsc),
            (&["bunx", "eslint", "."], Format::Eslint),
            (&["pnpm", "exec", "tsc"], Format::Tsc),
            (&["bash", "-c", "mypy pkg"], Format::Mypy),
        ] {
            assert_eq!(detect_in(&args(command), None), format, "{command:?}");
        }
    }

    #[test]
    fn structured_output_flags_keep_ruff_cargo_mypy_and_vitest_raw() {
        for (command, format) in [
            (&["ruff", "check"][..], Format::Ruff),
            (
                &["ruff", "check", "--output-format", "concise"],
                Format::Ruff,
            ),
            (&["ruff", "check", "--output-format=full"], Format::Ruff),
            (
                &["ruff", "check", "--output-format", "grouped"],
                Format::Ruff,
            ),
            (&["uv", "run", "ruff", "check"], Format::Ruff),
            (
                &["uv", "run", "ruff", "check", "--output-format", "concise"],
                Format::Ruff,
            ),
            (&["ruff", "check", "--output-format", "json"], Format::Raw),
            (&["ruff", "check", "--output-format=json"], Format::Raw),
            (&["ruff", "check", "--output-format", "sarif"], Format::Raw),
            (&["ruff", "check", "--output-format=sarif"], Format::Raw),
            (&["ruff", "check", "--output-format", "junit"], Format::Raw),
            (&["ruff", "check", "--output-format=junit"], Format::Raw),
            (
                &["ruff", "check", "--output-format", "json-lines"],
                Format::Raw,
            ),
            (&["ruff", "check", "--output-format"], Format::Raw),
            (
                &["uv", "run", "ruff", "check", "--output-format", "json"],
                Format::Raw,
            ),
            (&["cargo", "check"], Format::Cargo),
            (
                &["cargo", "build", "--message-format", "short"],
                Format::Cargo,
            ),
            (
                &["cargo", "clippy", "--message-format=human"],
                Format::Cargo,
            ),
            (&["cargo", "check", "--message-format", "json"], Format::Raw),
            (
                &["cargo", "build", "--message-format=json-render-diagnostics"],
                Format::Raw,
            ),
            (
                &["cargo", "clippy", "--message-format=json-diagnostic-short"],
                Format::Raw,
            ),
            (&["cargo", "test", "--message-format=json"], Format::Raw),
            (
                &["cargo", "test", "--message-format", "short,json"],
                Format::Raw,
            ),
            (&["cargo", "check", "--message-format"], Format::Raw),
            (&["mypy", "src"], Format::Mypy),
            (&["python", "-m", "mypy", "src"], Format::Mypy),
            (&["mypy", "--output", "default", "src"], Format::Mypy),
            (&["mypy", "--output=default", "src"], Format::Mypy),
            (&["mypy", "--output", "json", "src"], Format::Raw),
            (&["mypy", "--output=json", "src"], Format::Raw),
            (
                &["python", "-m", "mypy", "--output=json", "src"],
                Format::Raw,
            ),
            (
                &["python", "-m", "mypy", "--output", "json", "src"],
                Format::Raw,
            ),
            (&["mypy", "--output"], Format::Raw),
            (&["vitest", "run"], Format::Vitest),
            (&["vitest", "run", "--reporter", "verbose"], Format::Vitest),
            (&["vitest", "run", "--reporter=default"], Format::Vitest),
            (&["vitest", "run", "--reporter", "basic"], Format::Vitest),
            (&["npx", "vitest", "run"], Format::Vitest),
            (&["vitest", "run", "--reporter", "json"], Format::Raw),
            (&["vitest", "run", "--reporter=junit"], Format::Raw),
            (&["vitest", "run", "--reporter", "tap"], Format::Raw),
            (&["vitest", "run", "--reporter=tap-flat"], Format::Raw),
            (&["vitest", "run", "--reporter"], Format::Raw),
            (&["npx", "vitest", "run", "--reporter=json"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
    }

    fn package(scripts: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let manifest = format!("{{\"name\": \"app\", \"scripts\": {{{scripts}}}}}");
        std::fs::write(dir.path().join("package.json"), manifest).unwrap();
        dir
    }

    #[test]
    fn package_scripts_are_judged_by_the_command_they_run() {
        let dir = package(
            r#""test": "vitest run", "build": "tsc -p .", "lint": "eslint . --ext .js",
               "check": "mypy src", "both": "tsc && eslint .", "env": "NODE_ENV=test vitest run",
               "serve": "vitest", "again": "npm run build", "cargo": "cargo test""#,
        );
        let sub = dir.path().join("src").join("deep");
        std::fs::create_dir_all(&sub).unwrap();
        for (command, format) in [
            (&["npm", "test"][..], Format::Vitest),
            (&["npm", "t"], Format::Vitest),
            (&["npm", "run", "build"], Format::Tsc),
            (&["npm", "run-script", "lint"], Format::Eslint),
            (&["npm", "--silent", "run", "lint"], Format::Eslint),
            (&["npm", "run", "check"], Format::Mypy),
            (&["npm", "run", "env"], Format::Vitest),
            (&["npm.cmd", "run", "build", "--", "--noEmit"], Format::Tsc),
            (&["npm", "run", "build", "--", "--watch"], Format::Raw),
            (&["npm", "run", "again"], Format::Tsc),
            (&["npm", "run", "cargo"], Format::Cargo),
            (&["pnpm", "test"], Format::Vitest),
            (&["pnpm", "run", "build"], Format::Tsc),
            (&["pnpm", "lint"], Format::Eslint),
            (&["yarn", "test"], Format::Vitest),
            (&["yarn", "build"], Format::Tsc),
            (&["yarn", "run", "lint"], Format::Eslint),
            (&["bun", "run", "build"], Format::Tsc),
            (&["bash", "-c", "npm run lint"], Format::Eslint),
            // More than one command, a script that serves, an unknown script, or a flag
            // that may change the directory or the workspace.
            (&["npm", "run", "both"], Format::Raw),
            (&["npm", "run", "serve"], Format::Raw),
            (&["npm", "run", "missing"], Format::Raw),
            (&["npm", "run"], Format::Raw),
            (&["npm", "--prefix", "web", "run", "build"], Format::Raw),
            (&["npm", "run", "-w", "web", "build"], Format::Raw),
            (&["pnpm", "--filter", "web", "build"], Format::Raw),
            (&["npm", "run", "build", "--workspace", "web"], Format::Raw),
            (&["npm", "run", "build", "--workspace=web"], Format::Raw),
            (&["npm", "run", "build", "--prefix", "web"], Format::Raw),
            (&["npm", "test", "-w", "web"], Format::Raw),
            (&["npm", "test", "--workspaces"], Format::Raw),
            (&["pnpm", "build", "--filter", "web"], Format::Raw),
            (&["pnpm", "run", "build", "-C", "web"], Format::Raw),
            (&["pnpm", "test", "--recursive"], Format::Raw),
            (&["yarn", "build", "--cwd", "web"], Format::Raw),
            (&["bun", "run", "build", "--cwd=web"], Format::Raw),
            (&["npm", "run", "build", "--silent"], Format::Tsc),
            (&["pnpm", "install"], Format::Pnpm),
            (&["yarn", "add", "x"], Format::Yarn),
            // The builtin test runner of bun is not the script.
            (&["bun", "test"], Format::Bun),
            (&["npm", "install"], Format::Npm),
        ] {
            assert_eq!(detect_in(&args(command), Some(&sub)), format, "{command:?}");
        }
        // Without a directory (or without a package.json) nothing is looked up.
        assert_eq!(detect_in(&args(&["npm", "test"]), None), Format::Raw);
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            detect_in(&args(&["npm", "test"]), Some(empty.path())),
            Format::Raw
        );
        // A script is never followed to decide whether a trace may be buffered.
        assert!(!may_trace(&args(&["npm", "run", "serve"])));
    }

    #[test]
    fn a_manifest_without_scripts_or_with_broken_json_gives_no_script() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(package_script(dir.path(), "test"), None);
        std::fs::write(dir.path().join("package.json"), "{ not json").unwrap();
        assert_eq!(package_script(dir.path(), "test"), None);
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"scripts": {"test": 5}}"#,
        )
        .unwrap();
        assert_eq!(package_script(dir.path(), "test"), None);
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"scripts": {"test": "tsc"}}"#,
        )
        .unwrap();
        assert_eq!(package_script(dir.path(), "test").as_deref(), Some("tsc"));
    }

    #[test]
    fn programs_that_may_end_in_a_trace_are_found_through_a_wrapper() {
        assert!(may_trace(&args(&["bash", "-c", "python app.py"])));
        assert!(may_trace(&args(&["npx", "tsx", "main.ts"])));
        assert!(may_trace(&args(&["npm", "exec", "--", "node", "app.js"])));
        assert!(may_trace(&args(&["yarn", "exec", "tsx", "app.ts"])));
        assert!(may_trace(&args(&["bun", "x", "node", "app.js"])));
        assert!(!may_trace(&args(&["bash", "-c", "node server.js --watch"])));
        assert!(!may_trace(&args(&["bash", "-c", "python"])));
        assert!(!may_trace(&args(&[
            "bash",
            "-c",
            "python app.py | tee log"
        ])));
    }

    #[test]
    fn script_words_follow_quotes_and_skip_assignments() {
        let words = |s| simple_words(s, true);
        assert_eq!(
            words("A=1 B_2='x y' cargo test --features \"a b\" -- --nocapture"),
            Some(
                ["cargo", "test", "--features", "a b", "--", "--nocapture"]
                    .map(String::from)
                    .to_vec()
            )
        );
        assert_eq!(
            words("  C:\\Tools\\git.exe   status  "),
            Some(vec!["C:\\Tools\\git.exe".to_owned(), "status".to_owned()])
        );
        assert_eq!(
            words("echo ''"),
            Some(vec!["echo".to_owned(), String::new()])
        );
        assert_eq!(words("a=b"), None);
        // Quoted operators are text; quoted expansions and unquoted operators are not.
        assert_eq!(
            words("dotnet test --logger \"console;verbosity=normal\""),
            Some(
                ["dotnet", "test", "--logger", "console;verbosity=normal"]
                    .map(String::from)
                    .to_vec()
            )
        );
        assert_eq!(
            words("echo 'a | b'"),
            Some(vec!["echo".to_owned(), "a | b".to_owned()])
        );
        assert_eq!(words("echo \"$HOME\""), None);
        assert_eq!(words("echo '$HOME'").map(|w| w.len()), Some(2));
        assert_eq!(words("echo \"a\" | tee"), None);
        assert_eq!(words("echo \"a \\\" b\""), None);
        // `cmd` has no single quotes: an operator after one is still an operator.
        assert_eq!(simple_words("dotnet build 'x' & y", false), None);
        assert_eq!(
            simple_words("dotnet build \"a & b\"", false).map(|w| w.len()),
            Some(3)
        );
        assert_eq!(words("   "), None);
    }

    struct Failing(io::ErrorKind);
    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_stdout_closed_by_its_reader_is_not_an_error_and_stderr_is_still_written() {
        let parts = vec![
            (b"out\n".to_vec(), false),
            (b"err\n".to_vec(), true),
            (b"more\n".to_vec(), false),
        ];
        let mut stderr = Vec::new();
        write_streams(&parts, &mut Failing(io::ErrorKind::BrokenPipe), &mut stderr).unwrap();
        assert_eq!(stderr, b"err\n");
    }

    #[test]
    fn other_stdout_errors_are_reported_after_stderr_was_written() {
        let parts = vec![(b"out\n".to_vec(), false), (b"err\n".to_vec(), true)];
        let mut stderr = Vec::new();
        let error =
            write_streams(&parts, &mut Failing(io::ErrorKind::Other), &mut stderr).unwrap_err();
        assert_eq!(stderr, b"err\n");
        assert!(format!("{error:#}").contains("cannot write stdout"));
    }

    #[test]
    fn a_stderr_closed_by_its_reader_is_not_an_error_and_stdout_is_still_written() {
        let parts = vec![
            (b"err\n".to_vec(), true),
            (b"out\n".to_vec(), false),
            (b"more\n".to_vec(), true),
        ];
        let mut stdout = Vec::new();
        write_streams(&parts, &mut stdout, &mut Failing(io::ErrorKind::BrokenPipe)).unwrap();
        assert_eq!(stdout, b"out\n");
    }

    #[test]
    fn other_stderr_errors_are_reported_after_stdout_was_written() {
        let parts = vec![(b"err\n".to_vec(), true), (b"out\n".to_vec(), false)];
        let mut stdout = Vec::new();
        let error =
            write_streams(&parts, &mut stdout, &mut Failing(io::ErrorKind::Other)).unwrap_err();
        assert_eq!(stdout, b"out\n");
        assert!(format!("{error:#}").contains("cannot write stderr"));
    }

    #[test]
    fn all_parts_are_written_in_order() {
        let parts = vec![(b"a".to_vec(), false), (b"b".to_vec(), true)];
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        write_streams(&parts, &mut stdout, &mut stderr).unwrap();
        assert_eq!((stdout, stderr), (b"a".to_vec(), b"b".to_vec()));
    }

    #[test]
    fn spawn_retries_a_busy_executable_until_it_is_free() {
        let mut calls = 0;
        let mut slept = Vec::new();
        let result = super::spawn_retrying_busy(
            || {
                calls += 1;
                if calls <= 3 {
                    Err(std::io::Error::from(std::io::ErrorKind::ExecutableFileBusy))
                } else {
                    Ok(calls)
                }
            },
            |d| slept.push(d),
        );
        assert_eq!(result.unwrap(), 4);
        assert_eq!(slept.len(), 3);
    }

    #[test]
    fn spawn_gives_up_on_a_busy_executable_after_the_limit() {
        let mut calls = 0;
        let mut total = std::time::Duration::ZERO;
        let result: std::io::Result<()> = super::spawn_retrying_busy(
            || {
                calls += 1;
                Err(std::io::Error::from(std::io::ErrorKind::ExecutableFileBusy))
            },
            |d| total += d,
        );
        assert_eq!(
            result.unwrap_err().kind(),
            std::io::ErrorKind::ExecutableFileBusy
        );
        assert_eq!(calls, 1 + super::SPAWN_BUSY_RETRIES);
        assert!(total <= std::time::Duration::from_millis(150), "{total:?}");
    }

    #[test]
    fn spawn_does_not_retry_other_errors() {
        for kind in [
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::PermissionDenied,
        ] {
            let mut calls = 0;
            let result: std::io::Result<()> = super::spawn_retrying_busy(
                || {
                    calls += 1;
                    Err(std::io::Error::from(kind))
                },
                |_| panic!("must not sleep"),
            );
            assert_eq!(result.unwrap_err().kind(), kind);
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn detects_go_test_and_leaves_json_and_other_go_subcommands_raw() {
        for (command, expected) in [
            (&["go", "test"][..], Format::GoTest),
            (&["go", "test", "-v", "./..."], Format::GoTest),
            (
                &["go.exe", "test", "-count=1", "-v", "./pkg/..."],
                Format::GoTest,
            ),
            (
                &["/usr/local/bin/go", "test", "-v", "./..."],
                Format::GoTest,
            ),
            (&["sh", "-c", "go test -v ./..."], Format::GoTest),
            (&["bash", "-c", "go test ./..."], Format::GoTest),
            (
                &["go", "test", "-json=false", "-v", "./..."],
                Format::GoTest,
            ),
            (&["go", "-C", "api", "test"], Format::GoTest),
            (&["go", "-C", "api", "test", "-v", "./..."], Format::GoTest),
            (&["go", "-C=api", "test", "./..."], Format::GoTest),
            (&["go", "-C", "-json", "test", "./..."], Format::GoTest),
            (
                &["go", "-C", "api", "test", "-json=false", "./..."],
                Format::GoTest,
            ),
            (
                &["go", "-C", "api", "test", "-args", "-json"],
                Format::GoTest,
            ),
            (
                &["env", "CI=1", "go", "-C", "api", "test", "-v", "./..."],
                Format::GoTest,
            ),
            (&["bash", "-c", "go -C api test ./..."], Format::GoTest),
            (&["go", "-C"], Format::Raw),
            (&["go", "-C", "", "test"], Format::Raw),
            (&["go", "-C=", "test"], Format::Raw),
            (&["go", "-C", "api", "build"], Format::Raw),
            (&["go", "-C", "api", "run", "."], Format::Raw),
            (&["go", "-C", "api", "vet", "./..."], Format::Raw),
            (&["go", "-C", "api", "test", "-json", "./..."], Format::Raw),
            (&["go", "-C", "api", "test", "--json"], Format::Raw),
            (&["go", "-C", "api", "test", "-json=true"], Format::Raw),
            (&["go", "-C", "api", "-v", "test"], Format::Raw),
            (&["go", "-C", "api", "-C", "other", "test"], Format::Raw),
            (&["go", "test", "-json", "./..."], Format::Raw),
            (&["go", "test", "--json", "./..."], Format::Raw),
            (&["go", "test", "-json=true", "./..."], Format::Raw),
            (&["go", "test", "-h"], Format::Raw),
            (&["go", "test", "-help"], Format::Raw),
            (&["go", "test", "--help"], Format::Raw),
            (&["go", "-C", "api", "test", "-h"], Format::Raw),
            (&["go", "-C", "api", "test", "--help"], Format::Raw),
            (&["go", "test", "-json", "-h"], Format::Raw),
            (&["go", "test", "-run"], Format::Raw),
            (&["go", "test", "-mod"], Format::Raw),
            (&["go", "test", "--tags"], Format::Raw),
            (&["go", "test", "-run", "-json", "./..."], Format::GoTest),
            (&["go", "test", "-run", "-h", "./..."], Format::GoTest),
            (&["go", "test", "--skip", "-json", "./..."], Format::GoTest),
            (&["go", "test", "-run=-json", "./..."], Format::GoTest),
            (&["go", "test", "--run=-h", "./..."], Format::GoTest),
            (
                &["go", "test", "-mod", "readonly", "-v", "./..."],
                Format::GoTest,
            ),
            (
                &["go", "test", "-run", "^Testäöü$", "./..."],
                Format::GoTest,
            ),
            (&["go", "test", "-args", "-h"], Format::GoTest),
            (&["go", "test", "-args", "--help"], Format::GoTest),
            (&["go", "test", "--", "-h"], Format::GoTest),
            (&["go", "test", "--", "-json"], Format::GoTest),
            (&["sh", "-c", "go test -json ./..."], Format::Raw),
            (&["go", "build", "./..."], Format::Raw),
            (&["go", "run", "."], Format::Raw),
            (&["go", "vet", "./..."], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn posix_shell_unwraps_separate_long_and_o_flags_before_c() {
        for (command, format) in [
            (&["bash", "-l", "-c", "cargo test"][..], Format::Cargo),
            (&["sh", "-e", "-u", "-c", "pytest"], Format::Pytest),
            (
                &["bash", "-e", "-o", "pipefail", "-c", "cargo test"],
                Format::Cargo,
            ),
            (
                &["bash", "-eo", "pipefail", "-c", "cargo test"],
                Format::Cargo,
            ),
            (&["bash", "--login", "-c", "pytest"], Format::Pytest),
            (
                &["bash", "--noprofile", "--norc", "-c", "go test ./..."],
                Format::GoTest,
            ),
            (&["zsh", "-l", "-c", "ruff check"], Format::Ruff),
            (
                &["fish", "--no-config", "-c", "git diff HEAD~1"],
                Format::GitDiff,
            ),
            (&["bash", "-c", "--", "cargo test"], Format::Cargo),
            (&["bash", "-l", "-c", "uv run pytest"], Format::Pytest),
            (&["sh", "-lc", "cargo test --workspace 2>&1"], Format::Cargo),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
        for command in [
            &["bash", "-i", "-c", "cargo test"][..],
            &["bash", "-ic", "cargo test"],
            &["bash", "--interactive", "-c", "cargo test"],
            &["bash", "-x", "-c", "cargo test"],
            &["bash", "-xc", "cargo test"],
            &["bash", "-v", "-c", "cargo test"],
            &["bash", "-n", "-c", "cargo test"],
            &["bash", "-e", "-o", "xtrace", "-c", "cargo test"],
            &["bash", "-e", "-o", "verbose", "-c", "cargo test"],
            &["bash", "-o"],
            &["bash", "--rcfile", "foo", "-c", "cargo test"],
            &["bash", "-c", "cargo test", "name"],
            &["bash", "-c", "--"],
            &["bash", "-e", "-o", "noexec", "-c", "cargo test"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }

    #[test]
    fn posix_shell_may_trace_follows_interactive_and_login_flags() {
        assert!(may_trace(&args(&["bash", "-l", "-c", "python app.py"])));
        assert!(!may_trace(&args(&["bash", "-i", "-c", "python app.py"])));
        assert!(!may_trace(&args(&[
            "bash",
            "--interactive",
            "-c",
            "python app.py"
        ])));
        assert!(!may_trace(&args(&["bash", "-x", "-c", "python app.py"])));
    }

    #[test]
    fn unwraps_env_command_and_exec_wrappers_including_nested() {
        for (command, expected) in [
            (
                &["env", "RUST_LOG=debug", "cargo", "test"][..],
                Format::Cargo,
            ),
            (&["env", "CI=1", "pytest", "-q"], Format::Pytest),
            (
                &["env", "-i", "PATH=/usr/bin", "go", "test", "./..."],
                Format::GoTest,
            ),
            (
                &["env", "-u", "FOO", "--", "go", "test", "-v", "./..."],
                Format::GoTest,
            ),
            (
                &["env", "--unset=FOO", "-C", "/tmp", "cargo", "clippy"],
                Format::Cargo,
            ),
            (&["env", "CI=1", "uv", "run", "pytest"], Format::Pytest),
            (&["sh", "-c", "RUST_BACKTRACE=1 cargo test"], Format::Cargo),
            (&["sh", "-c", "CI=1 npx vitest run"], Format::Vitest),
            (&["sh", "-c", "env CI=1 uv run pytest -q"], Format::Pytest),
            (&["sh", "-c", "exec cargo test"], Format::Cargo),
            (&["sh", "-c", "command -p -- go test ./..."], Format::GoTest),
            (&["env"][..], Format::Raw),
            (&["env", "FOO=1", "BAR=2"], Format::Raw),
            (&["env", "-u"], Format::Raw),
            (&["env", "-S", "cargo test"], Format::Raw),
            (&["env", "--unknown-flag", "cargo", "test"], Format::Raw),
            (&["command", "-v", "cargo"], Format::Raw),
            (&["exec"], Format::Raw),
            (&["exec", "-a"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn detects_node_test_and_leaves_non_spec_reporters_and_watch_raw() {
        for (command, expected) in [
            (&["node", "--test"][..], Format::NodeTest),
            (&["node", "--test", "test/math.test.mjs"], Format::NodeTest),
            (
                &["node", "--test", "--test-reporter", "spec"],
                Format::NodeTest,
            ),
            (
                &["node", "--test", "--test-reporter=spec", "test/"],
                Format::NodeTest,
            ),
            (&["nodejs", "--test", "test/"], Format::NodeTest),
            (&["sh", "-c", "node --test test/"], Format::NodeTest),
            (&["env", "CI=1", "node", "--test"], Format::NodeTest),
            (&["node", "--test", "--test-reporter", "tap"], Format::Raw),
            (&["node", "--test", "--test-reporter=junit"], Format::Raw),
            (&["node", "--test", "--test-reporter=dot"], Format::Raw),
            (&["node", "--test", "--test-reporter=lcov"], Format::Raw),
            (&["node", "--test", "--test-reporter"], Format::Raw),
            (&["node", "--test", "--watch"], Format::Raw),
            (&["node", "index.js"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn structured_output_guards_keep_porcelain_nul_cargo_json_and_vitest_short_r_raw() {
        for (command, expected) in [
            (&["git", "status", "--porcelain"][..], Format::Raw),
            (&["git", "status", "--porcelain=v2"], Format::Raw),
            (&["git", "status", "-z"], Format::Raw),
            (&["git", "diff", "-z"], Format::Raw),
            (&["git", "log", "-z"], Format::Raw),
            (&["cargo", "test", "--", "--format", "json"], Format::Raw),
            (
                &[
                    "cargo",
                    "test",
                    "--",
                    "-Z",
                    "unstable-options",
                    "--format=json",
                ],
                Format::Raw,
            ),
            (&["cargo", "test", "--", "--format=terse"], Format::Raw),
            (&["cargo", "test", "--", "--format=pretty"], Format::Cargo),
            (&["vitest", "run", "-r", "json"], Format::Vitest),
            (&["vitest", "run", "-r=junit"], Format::Vitest),
            (&["vitest", "run", "-r", "verbose"], Format::Vitest),
            (&["vitest", "run", "-r", "packages/web"], Format::Vitest),
            (
                &["npx", "vitest", "run", "-r", "packages/web"],
                Format::Vitest,
            ),
            (
                &["vitest", "run", "-r", "packages/web", "--reporter", "json"],
                Format::Raw,
            ),
            (&["vitest", "run", "--reporter=junit"], Format::Raw),
            (
                &[
                    "vitest",
                    "run",
                    "-r",
                    "packages/web",
                    "--reporter",
                    "verbose",
                ],
                Format::Vitest,
            ),
            (&["vitest", "run", "-r", "-h"], Format::Vitest),
            (&["vitest", "run", "-r", "web", "--help"], Format::Raw),
            (&["python", "-m", "ruff", "check", "."], Format::Ruff),
            (
                &[
                    "python3",
                    "-m",
                    "ruff",
                    "check",
                    "--output-format=json",
                    ".",
                ],
                Format::Raw,
            ),
            (
                &["python", "-m", "ruff", "format", "--check", "."],
                Format::Raw,
            ),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn unwraps_poetry_pipenv_pdm_hatch_and_timeout_wrappers() {
        for (command, expected) in [
            (&["poetry", "run", "pytest", "-q"][..], Format::Pytest),
            (
                &["poetry", "-C", "backend", "run", "ruff", "check", "."],
                Format::Ruff,
            ),
            (
                &["poetry", "--directory=api", "run", "mypy", "src"],
                Format::Mypy,
            ),
            (&["pipenv", "run", "pytest"], Format::Pytest),
            (&["pdm", "run", "pytest", "-v"], Format::Pytest),
            (&["hatch", "run", "pytest"], Format::Pytest),
            (&["hatch", "run", "lint:check"], Format::Raw),
            (&["timeout", "60", "cargo", "test"], Format::Cargo),
            (
                &["timeout", "-k", "5s", "-s", "TERM", "30s", "pytest", "-q"],
                Format::Pytest,
            ),
            (
                &[
                    "timeout",
                    "--preserve-status",
                    "--foreground",
                    "120",
                    "go",
                    "test",
                    "./...",
                ],
                Format::GoTest,
            ),
            (
                &["timeout", "--signal=KILL", "30", "node", "--test"],
                Format::NodeTest,
            ),
            (
                &["env", "CI=1", "timeout", "60", "poetry", "run", "pytest"],
                Format::Pytest,
            ),
            (&["timeout", "60"], Format::Raw),
            (
                &["timeout", "--unknown", "60", "cargo", "test"],
                Format::Raw,
            ),
            (&["poetry", "run"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn detects_python_unittest_across_interpreters_flags_and_wrappers() {
        for (command, expected) in [
            (&["python", "-m", "unittest"][..], Format::Unittest),
            (&["python3", "-m", "unittest", "-v"], Format::Unittest),
            (
                &[
                    "python3.13",
                    "-u",
                    "-B",
                    "-W",
                    "ignore",
                    "-m",
                    "unittest",
                    "discover",
                    "-v",
                ],
                Format::Unittest,
            ),
            (&["python", "-munittest", "--locals"], Format::Unittest),
            (&["py", "-3", "-m", "unittest", "-v"], Format::Unittest),
            (
                &["uv", "run", "python", "-m", "unittest", "-v"],
                Format::Unittest,
            ),
            (
                &["poetry", "run", "python", "-m", "unittest", "-v"],
                Format::Unittest,
            ),
            (
                &["env", "CI=1", "python3", "-m", "unittest", "-v"],
                Format::Unittest,
            ),
            (
                &["sh", "-c", "python3 -m unittest discover -v"],
                Format::Unittest,
            ),
            (&["python3", "test_app.py"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn unittest_and_node_test_help_and_version_invocations_stay_raw() {
        for (command, format) in [
            (&["python", "-m", "unittest"][..], Format::Unittest),
            (
                &["python", "-m", "unittest", "-v", "tests.test_x"],
                Format::Unittest,
            ),
            (
                &["python", "-m", "unittest", "discover", "-s", "tests"],
                Format::Unittest,
            ),
            (&["python", "-m", "unittest", "-h"], Format::Raw),
            (&["python", "-m", "unittest", "--help"], Format::Raw),
            (
                &["python3", "-m", "unittest", "discover", "-h"],
                Format::Raw,
            ),
            (
                &["python3", "-m", "unittest", "discover", "--help"],
                Format::Raw,
            ),
            (&["python3.12", "-m", "unittest", "--help"], Format::Raw),
            (&["py", "-m", "unittest", "-h"], Format::Raw),
            (&["python", "-munittest", "--help"], Format::Raw),
            (
                &["python", "-X", "utf8", "-m", "unittest", "-h"],
                Format::Raw,
            ),
            (
                &["python", "-X", "utf8", "-m", "unittest", "-v"],
                Format::Unittest,
            ),
            (&["python", "-m", "unittest", "-k", "-h"], Format::Unittest),
            (
                &["python", "-m", "unittest", "--durations", "--help"],
                Format::Unittest,
            ),
            (
                &["python", "-m", "unittest", "discover", "-s", "-h"],
                Format::Unittest,
            ),
            (
                &[
                    "python",
                    "-m",
                    "unittest",
                    "discover",
                    "--start-directory",
                    "--help",
                ],
                Format::Unittest,
            ),
            (
                &["python", "-m", "unittest", "discover", "-p", "--help"],
                Format::Unittest,
            ),
            (
                &["python", "-m", "unittest", "discover", "--pattern", "-h"],
                Format::Unittest,
            ),
            (
                &["python", "-m", "unittest", "discover", "-t", "-h"],
                Format::Unittest,
            ),
            (
                &[
                    "python",
                    "-m",
                    "unittest",
                    "discover",
                    "--top-level-directory",
                    "--help",
                ],
                Format::Unittest,
            ),
            (&["python", "-m", "unittest", "--", "-h"], Format::Unittest),
            (
                &["python", "-m", "unittest", "--", "--help"],
                Format::Unittest,
            ),
            (&["node", "--test"][..], Format::NodeTest),
            (&["node", "--test", "test/a.test.js"], Format::NodeTest),
            (
                &["node", "--test", "--test-reporter", "spec"],
                Format::NodeTest,
            ),
            (&["node", "--test", "--help"], Format::Raw),
            (&["node", "--test", "-h"], Format::Raw),
            (&["node", "--test", "--version"], Format::Raw),
            (&["node", "--test", "-v"], Format::Raw),
            (&["node", "--test", "--v8-options"], Format::Raw),
            (&["nodejs", "--test", "--help"], Format::Raw),
            (
                &["node", "--test", "--test-reporter", "spec", "--help"],
                Format::Raw,
            ),
            (
                &["node", "--test", "--test-name-pattern", "--help"],
                Format::NodeTest,
            ),
            (
                &["node", "--test", "--test-skip-pattern", "-h"],
                Format::NodeTest,
            ),
            (
                &["node", "--test", "--test-reporter-destination", "--help"],
                Format::NodeTest,
            ),
            (&["node", "--test", "-r", "--help"], Format::NodeTest),
            (&["node", "--test", "--require", "-h"], Format::NodeTest),
            (&["node", "--test", "--import", "--help"], Format::NodeTest),
            (
                &["node", "--test", "--test-concurrency", "-v"],
                Format::NodeTest,
            ),
            (
                &["node", "--test", "--test-timeout", "--version"],
                Format::NodeTest,
            ),
            (&["node", "--test", "--title", "--help"], Format::NodeTest),
            (&["node", "--test", "--", "--help"], Format::NodeTest),
            (&["node", "--test", "--", "-v"], Format::NodeTest),
            (
                &["node", "--test", "test/a.test.js", "--help"],
                Format::NodeTest,
            ),
            (&["node", "--test", "tests/ünï_test.js"], Format::NodeTest),
            (
                &["python", "-m", "unittest", "tests/ünï_test.py"],
                Format::Unittest,
            ),
        ] {
            assert_eq!(detect(&args(command)), format, "{command:?}");
        }
    }

    #[test]
    fn detects_cargo_tree_and_guards_specialized_flags() {
        for (command, expected) in [
            (&["cargo", "tree"][..], Format::CargoTree),
            (
                &["cargo", "tree", "--locked", "--charset", "ascii"],
                Format::CargoTree,
            ),
            (
                &["cargo", "+stable", "tree", "--workspace"],
                Format::CargoTree,
            ),
            (&["cargo", "tree", "--prefix", "indent"], Format::CargoTree),
            (&["cargo", "tree", "-i", "serde"], Format::Raw),
            (&["cargo", "tree", "--invert", "serde"], Format::Raw),
            (&["cargo", "tree", "-d"], Format::Raw),
            (&["cargo", "tree", "--duplicates"], Format::Raw),
            (&["cargo", "tree", "--depth", "1"], Format::Raw),
            (&["cargo", "tree", "--depth=2"], Format::Raw),
            (&["cargo", "tree", "--prefix", "none"], Format::Raw),
            (&["cargo", "tree", "--prefix=depth"], Format::Raw),
            (&["cargo", "tree", "-f", "{p}"], Format::Raw),
            (&["cargo", "tree", "--format={p}"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn detects_npm_ls_and_guards_structured_and_depth_flags() {
        for (command, expected) in [
            (&["npm", "ls"][..], Format::NpmLs),
            (&["npm", "ls", "--all"], Format::NpmLs),
            (&["npm", "list", "-a", "--unicode=false"], Format::NpmLs),
            (
                &["npm", "--prefix", "/tmp/app", "ls", "--all"],
                Format::NpmLs,
            ),
            (&["npm", "ls", "--json"], Format::Raw),
            (&["npm", "ls", "--json=true"], Format::Raw),
            (&["npm", "ls", "-p"], Format::Raw),
            (&["npm", "ls", "--parseable"], Format::Raw),
            (&["npm", "ls", "-l"], Format::Raw),
            (&["npm", "ls", "--long"], Format::Raw),
            (&["npm", "ls", "--depth", "1"], Format::Raw),
            (&["npm", "ls", "--depth=2"], Format::Raw),
            (&["npm", "ll", "--all"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn detects_pnpm_ls_and_guards_structured_and_depth_flags() {
        for (command, expected) in [
            (&["pnpm", "ls"][..], Format::PnpmLs),
            (&["pnpm", "list"], Format::PnpmLs),
            (&["pnpm", "-r", "ls"], Format::PnpmLs),
            (&["pnpm", "-C", "/tmp/app", "ls"], Format::PnpmLs),
            (&["pnpm", "--dir", "/tmp/app", "list"], Format::PnpmLs),
            (&["pnpm", "--filter", "@acme/web", "ls"], Format::PnpmLs),
            (&["pnpm", "ls", "--json"], Format::Raw),
            (&["pnpm", "ls", "--json=true"], Format::Raw),
            (&["pnpm", "ls", "-P"], Format::Raw),
            (&["pnpm", "ls", "--parseable"], Format::Raw),
            (&["pnpm", "ls", "--long"], Format::Raw),
            (&["pnpm", "ls", "--depth", "1"], Format::Raw),
            (&["pnpm", "ls", "--depth=Infinity"], Format::Raw),
            (&["pnpm", "ls", "--only-projects"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn detects_pip_list_and_guards_structured_or_actionable_flags() {
        for (command, expected) in [
            (&["pip", "list"][..], Format::PipList),
            (&["pip3", "list"], Format::PipList),
            (&["pip", "list", "--format", "columns"], Format::PipList),
            (&["pip", "list", "--format=columns"], Format::PipList),
            (&["python", "-m", "pip", "list"], Format::PipList),
            (&["python3", "-m", "pip", "list"], Format::PipList),
            (&["py", "-m", "pip", "list"], Format::PipList),
            (&["uv", "pip", "list"], Format::PipList),
            (&["uv", "pip", "list", "--system"], Format::PipList),
            (
                &["uv", "--directory", "/app", "pip", "list"],
                Format::PipList,
            ),
            // Structured or actionable flags stay raw
            (&["pip", "list", "--format", "json"], Format::Raw),
            (&["pip", "list", "--format=freeze"], Format::Raw),
            (&["pip", "list", "--outdated"], Format::Raw),
            (&["pip", "list", "-o"], Format::Raw),
            (&["pip", "list", "-v"], Format::Raw),
            (
                &["python3", "-m", "pip", "list", "--format=json"],
                Format::Raw,
            ),
            (&["uv", "pip", "list", "--format", "json"], Format::Raw),
            (&["uv", "pip", "list", "--outdated"], Format::Raw),
            (&["uv", "pip", "list", "-v"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn detects_pip_freeze_and_guards_requirement_and_help_flags() {
        for (command, expected) in [
            (&["pip", "freeze"][..], Format::PipFreeze),
            (&["pip3", "freeze"], Format::PipFreeze),
            (&["pip", "freeze", "--all"], Format::PipFreeze),
            (&["python", "-m", "pip", "freeze"], Format::PipFreeze),
            (&["python3", "-m", "pip", "freeze"], Format::PipFreeze),
            (&["py", "-m", "pip", "freeze"], Format::PipFreeze),
            (&["uv", "pip", "freeze"], Format::PipFreeze),
            (&["uv", "pip", "freeze", "--system"], Format::PipFreeze),
            (
                &["uv", "--directory", "/app", "pip", "freeze"],
                Format::PipFreeze,
            ),
            (&["uv", "run", "pip", "freeze"], Format::PipFreeze),
            // Requirement-diff and help/version flags stay raw
            (&["pip", "freeze", "-r", "requirements.txt"], Format::Raw),
            (
                &["pip", "freeze", "--requirement", "requirements.txt"],
                Format::Raw,
            ),
            (
                &["pip", "freeze", "--requirement=requirements.txt"],
                Format::Raw,
            ),
            (&["pip", "freeze", "--help"], Format::Raw),
            (&["uv", "pip", "freeze", "-h"], Format::Raw),
            (&["python3", "-m", "pip", "freeze", "-V"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn pip_list_and_freeze_share_python_option_parsing_and_boundary() {
        for (command, expected) in [
            (
                &["python", "-X", "pip", "-m", "pip", "list"][..],
                Format::PipList,
            ),
            (
                &["python", "-W", "pip", "-m", "pip", "freeze"],
                Format::PipFreeze,
            ),
            (&["python", "-X", "utf8", "-mpip", "list"], Format::PipList),
            (
                &["python", "-X", "utf8", "-mpip", "freeze"],
                Format::PipFreeze,
            ),
            (&["python", "-Xutf8", "-m", "pip", "list"], Format::PipList),
            (&["py", "-3.12", "-m", "pip", "freeze"], Format::PipFreeze),
            (&["py", "-V:3.12", "-mpip", "list"], Format::PipList),
            (
                &["python", "-m", "pytest", "-m", "pip", "list"],
                Format::Pytest,
            ),
            // Global flags before the subcommand stay raw
            (&["pip", "-v", "list"], Format::Raw),
            (&["pip", "--verbose", "list"], Format::Raw),
            (&["python", "-m", "pip", "-v", "list"], Format::Raw),
            (&["python3", "-m", "pip", "--verbose", "list"], Format::Raw),
            (&["uv", "pip", "-v", "list"], Format::Raw),
            (&["pip", "-h", "list"], Format::Raw),
            (&["pip", "-V", "list"], Format::Raw),
            (&["pip", "-h", "freeze"], Format::Raw),
            (&["pip", "-V", "freeze"], Format::Raw),
            (&["python", "-m", "pip", "--help", "freeze"], Format::Raw),
            (&["pip", "--format", "list"], Format::Raw),
            (&["pip", "-q", "list"], Format::PipList),
            (&["pip", "-q", "freeze"], Format::PipFreeze),
            // `--` before the subcommand stays raw
            (&["pip", "--", "list"], Format::Raw),
            (&["python", "-m", "pip", "--", "list"], Format::Raw),
            (&["uv", "pip", "--", "list"], Format::Raw),
            (&["pip", "--", "freeze"], Format::Raw),
            (&["python", "-m", "pip", "--", "freeze"], Format::Raw),
            (&["uv", "pip", "--", "freeze"], Format::Raw),
            (&["uv", "pip", "--", "tree"], Format::Raw),
            // Option guards stop at `--`
            (&["pip", "list", "--", "--outdated"], Format::PipList),
            (&["pip", "freeze", "--", "-r"], Format::PipFreeze),
            (&["uv", "pip", "tree", "--", "-d"], Format::UvTree),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn detects_go_list_and_guards_structured_output_and_extra_flags() {
        for (command, expected) in [
            (&["go", "list", "-m", "all"][..], Format::GoList),
            (&["go", "list", "-m=true", "all"], Format::GoList),
            (
                &["go", "list", "-m", "-mod=readonly", "all"],
                Format::GoList,
            ),
            (
                &["go", "list", "-m", "-mod", "readonly", "all"],
                Format::GoList,
            ),
            (
                &["go", "list", "-m", "--mod", "readonly", "all"],
                Format::GoList,
            ),
            (
                &["go", "list", "-m", "--tags", "äöü", "all"],
                Format::GoList,
            ),
            (&["go", "list", "-m", "-mod", "-h", "all"], Format::GoList),
            (
                &["go", "list", "-m", "-mod", "-json", "all"],
                Format::GoList,
            ),
            (&["go", "list", "-m", "all", "-mod"], Format::Raw),
            (&["go", "list", "-m", "all", "--mod"], Format::Raw),
            (&["go", "list", "-m", "-tags"], Format::Raw),
            (&["go", "-C", "sub", "list", "-m", "all"], Format::GoList),
            (&["go", "-C=sub", "list", "-m", "all"], Format::GoList),
            (&["go", "list", "-m", "-json=false", "all"], Format::GoList),
            // Structured-output, extra-metadata, missing-all, and help guards stay raw
            (&["go", "list", "-m"], Format::Raw),
            (&["go", "list", "all"], Format::Raw),
            (&["go", "list", "-m", "example.com/app"], Format::Raw),
            (&["go", "list", "-m", "all", "example.com/app"], Format::Raw),
            (&["go", "list", "-m", "-json", "all"], Format::Raw),
            (&["go", "list", "-m", "--json", "all"], Format::Raw),
            (&["go", "list", "-m", "-json=true", "all"], Format::Raw),
            (&["go", "list", "-m", "-f", "{{.Path}}", "all"], Format::Raw),
            (&["go", "list", "-m", "-f={{.Path}}", "all"], Format::Raw),
            (
                &["go", "list", "-m", "--format", "{{.Path}}", "all"],
                Format::Raw,
            ),
            (
                &["go", "list", "-m", "--format={{.Path}}", "all"],
                Format::Raw,
            ),
            (&["go", "list", "-m", "-e", "all"], Format::Raw),
            (&["go", "list", "-m", "-versions", "all"], Format::Raw),
            (&["go", "list", "-m", "-u", "all"], Format::Raw),
            (&["go", "list", "-m", "-h"], Format::Raw),
            (&["go", "list", "--help"], Format::Raw),
            (&["go", "-C", "", "list", "-m", "all"], Format::Raw),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn detects_uv_tree_and_uv_pip_tree_with_wrappers_and_guards() {
        let cases: &[(&[&str], Format)] = &[
            (&["uv", "tree"], Format::UvTree),
            (&["uv", "pip", "tree"], Format::UvTree),
            (&["uv", "pip", "tree", "--system"], Format::UvTree),
            (&["uv", "--directory", "app", "tree"], Format::UvTree),
            (&["uv", "-C", "app", "pip", "tree"], Format::UvTree),
            (
                &["env", "CI=1", "uv", "pip", "tree", "--system"],
                Format::UvTree,
            ),
            (&["sh", "-c", "uv tree"], Format::UvTree),
            (&["timeout", "30", "uv", "pip", "tree"], Format::UvTree),
            (&["uv", "tree", "-d", "1"], Format::Raw),
            (&["uv", "tree", "--depth", "2"], Format::Raw),
            (&["uv", "tree", "--depth=1"], Format::Raw),
            (&["uv", "tree", "-d1"], Format::Raw),
            (&["uv", "pip", "tree", "--invert"], Format::Raw),
            (&["uv", "tree", "--outdated"], Format::Raw),
            (&["uv", "tree", "--show-sizes"], Format::Raw),
            (&["uv", "tree", "-h"], Format::Raw),
            (&["uv", "pip", "tree", "--help"], Format::Raw),
        ];
        for &(command, expected) in cases {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn uv_subcommand_parsing_is_shared_and_guards_help_version_and_separator() {
        let cases: &[(&[&str], Format)] = &[
            (&["uv", "--directory=app/V", "pip", "tree"], Format::UvTree),
            (&["uv", "-Capp/V", "pip", "tree"], Format::UvTree),
            (&["uv", "-C", "-h", "tree"], Format::UvTree),
            (&["uv", "-C", "app", "pip", "list"], Format::PipList),
            (
                &["uv", "--project", "proj", "pip", "freeze"],
                Format::PipFreeze,
            ),
            (&["uv", "-h", "tree"], Format::Raw),
            (&["uv", "--help", "tree"], Format::Raw),
            (&["uv", "-V", "tree"], Format::Raw),
            (&["uv", "--version", "tree"], Format::Raw),
            (&["uv", "-qV", "tree"], Format::Raw),
            (&["uv", "--", "tree"], Format::Raw),
            (&["uv", "-h", "pip", "list"], Format::Raw),
            (&["uv", "--help", "pip", "list"], Format::Raw),
            (&["uv", "-V", "pip", "list"], Format::Raw),
            (&["uv", "--version", "pip", "list"], Format::Raw),
            (&["uv", "--", "pip", "list"], Format::Raw),
            (&["uv", "-h", "pip", "freeze"], Format::Raw),
            (&["uv", "--help", "pip", "freeze"], Format::Raw),
            (&["uv", "-V", "pip", "freeze"], Format::Raw),
            (&["uv", "--version", "pip", "freeze"], Format::Raw),
            (&["uv", "--", "pip", "freeze"], Format::Raw),
            (&["uv", "pip", "-d", "1", "tree"], Format::Raw),
            (&["uv", "pip", "--depth", "1", "tree"], Format::Raw),
            (&["uv", "pip", "--depth=1", "tree"], Format::Raw),
            (&["uv", "pip", "-d1", "tree"], Format::Raw),
            (&["uv", "pip", "--invert", "tree"], Format::Raw),
            (&["uv", "pip", "--outdated", "tree"], Format::Raw),
            (&["uv", "pip", "--show-sizes", "tree"], Format::Raw),
            (&["uv", "pip", "-h", "tree"], Format::Raw),
            (&["uv", "pip", "--help", "tree"], Format::Raw),
            (&["uv", "pip", "-V", "tree"], Format::Raw),
            (&["uv", "pip", "--version", "tree"], Format::Raw),
        ];
        for &(command, expected) in cases {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn npm_and_pnpm_subcommand_parsing_is_shared_and_guards_help_version_and_separator() {
        let cases: &[(&[&str], Format)] = &[
            (&["npm", "--", "ls"], Format::Raw),
            (&["npm", "-h", "ls"], Format::Raw),
            (&["npm", "--help", "install"], Format::Raw),
            (&["npm", "-v", "install"], Format::Raw),
            (&["npm", "--version", "ls"], Format::Raw),
            (&["npm", "-sh", "install"], Format::Raw),
            (&["npm", "-rv", "ls"], Format::Raw),
            (&["npm", "--prefix"], Format::Raw),
            (&["npm", "install", "--help"], Format::Raw),
            (&["npm", "install", "-v"], Format::Raw),
            (&["npm", "ls", "-h"], Format::Raw),
            (&["npm", "ls", "--help"], Format::Raw),
            (&["npm", "list", "--version"], Format::Raw),
            (&["npm", "install", "--", "--help"], Format::Npm),
            (&["npm", "install", "--verbose"], Format::Npm),
            (&["npm", "ls", "--", "--help"], Format::NpmLs),
            (&["npm", "ls", "--", "--json"], Format::NpmLs),
            (&["npm", "-C/tmp/app", "ls"], Format::NpmLs),
            (&["npm", "--prefix=/tmp/app", "install"], Format::Npm),
            (&["npm", "--json", "ls"], Format::Raw),
            (&["npm", "-l", "ls"], Format::Raw),
            (&["npm", "--depth=1", "ls"], Format::Raw),
            (&["npm", "--prefix", "--json", "ls"], Format::NpmLs),
            (&["pnpm", "--", "install"], Format::Raw),
            (&["pnpm", "-h", "ls"], Format::Raw),
            (&["pnpm", "--help", "install"], Format::Raw),
            (&["pnpm", "-v", "install"], Format::Raw),
            (&["pnpm", "--version", "ls"], Format::Raw),
            (&["pnpm", "-sh", "add"], Format::Raw),
            (&["pnpm", "-rv", "ls"], Format::Raw),
            (&["pnpm", "--filter"], Format::Raw),
            (&["pnpm", "add", "--help"], Format::Raw),
            (&["pnpm", "install", "-v"], Format::Raw),
            (&["pnpm", "ls", "-h"], Format::Raw),
            (&["pnpm", "list", "--version"], Format::Raw),
            (&["pnpm", "add", "--", "--help"], Format::Pnpm),
            (&["pnpm", "ls", "--", "--long"], Format::PnpmLs),
            (&["pnpm", "-C/tmp/app", "ls"], Format::PnpmLs),
            (&["pnpm", "-F@acme/web", "ls"], Format::PnpmLs),
            (&["pnpm", "--dir=/tmp/app", "install"], Format::Pnpm),
            (&["pnpm", "--long", "ls"], Format::Raw),
            (&["pnpm", "--only-projects", "ls"], Format::Raw),
            (&["pnpm", "--depth=1", "ls"], Format::Raw),
            (&["pnpm", "--dir", "--depth", "ls"], Format::PnpmLs),
            (&["pnpm", "--filter", "--long", "ls"], Format::PnpmLs),
            (&["pnpm", "--filter", "@acme/long", "ls"], Format::PnpmLs),
        ];
        for &(command, expected) in cases {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn help_version_guard_skips_post_subcommand_option_values() {
        let cases: &[(&[&str], Format)] = &[
            (&["pnpm", "add", "x", "-F@acme/shared"], Format::Pnpm),
            (&["pnpm", "ls", "-F@acme/view"], Format::PnpmLs),
            (&["pnpm", "add", "x", "-F@acme/hätte"], Format::Pnpm),
            (&["npm", "install", "-C/home/app"], Format::Npm),
            (&["npm", "ls", "-C/var/app"], Format::NpmLs),
            (&["pnpm", "add", "x", "--filter", "-v"], Format::Pnpm),
            (&["pnpm", "add", "x", "--filter=-v"], Format::Pnpm),
            (&["npm", "install", "--prefix", "-h"], Format::Npm),
            (&["yarn", "add", "foo", "--cwd", "-v"], Format::Yarn),
            (&["pnpm", "add", "x", "-F@acme/shared", "-h"], Format::Raw),
            (&["pnpm", "ls", "-F@acme/view", "-v"], Format::Raw),
            (&["npm", "install", "-C/home/app", "-v"], Format::Raw),
            (&["npm", "ls", "-C/var/app", "--help"], Format::Raw),
            (
                &["yarn", "add", "foo", "--cwd", "/home/app", "-h"],
                Format::Raw,
            ),
            (&["pnpm", "add", "-F", "@acme/web", "-h"], Format::Raw),
            (
                &["pnpm", "add", "x", "-F@acme/shared", "--", "-h"],
                Format::Pnpm,
            ),
        ];
        for &(command, expected) in cases {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn git_ls_files_detection_and_structured_output_guards() {
        for command in [
            &["git", "ls-files"][..],
            &["git", "-C", "repo", "ls-files"],
            &["git", "--git-dir", ".git", "--work-tree", ".", "ls-files"],
            &[
                "git",
                "--git-dir=.git",
                "--no-pager",
                "ls-files",
                "--cached",
            ],
            &["git", "ls-files", "-o", "--exclude-standard"],
            &["git", "ls-files", "--deduplicate", "src/"],
            &["git", "ls-files", "--", "-s"],
            &["env", "LC_ALL=C", "git", "-C", "app", "ls-files"],
        ] {
            assert_eq!(detect(&args(command)), Format::GitLsFiles, "{command:?}");
        }
        for command in [
            &["git", "ls-files", "-z"][..],
            &["git", "ls-files", "-s"],
            &["git", "ls-files", "--stage"],
            &["git", "ls-files", "--debug"],
            &["git", "ls-files", "--eol"],
            &["git", "ls-files", "--format", "%(path)"],
            &["git", "ls-files", "--format=%(objectmode) %(path)"],
            &["git", "ls-files", "-t"],
            &["git", "ls-files", "-v"],
            &["git", "ls-files", "-f"],
            &["git", "ls-files", "-k"],
            &["git", "ls-files", "--killed"],
            &["git", "ls-files", "-u"],
            &["git", "ls-files", "--unmerged"],
            &["git", "ls-files", "--resolve-undo"],
            &["git", "ls-files", "-sz"],
            &["git", "ls-files", "-cs"],
            &["git", "ls-files", "--help"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }

    #[test]
    fn git_ls_remote_detection_and_option_guards() {
        for command in [
            &["git", "ls-remote"][..],
            &["git", "ls-remote", "origin"][..],
            &["git", "ls-remote", "--heads", "origin"][..],
            &["git", "ls-remote", "--tags", "origin"][..],
            &["git", "ls-remote", "-t", "origin"][..],
            &["git", "ls-remote", "--refs", "origin", "refs/heads/*"][..],
            &["git", "ls-remote", "--", "--exit-code"][..],
            &["git", "ls-remote", "--", "-q"][..],
            &["git", "ls-remote", "--", "-h"][..],
            &["git", "-C", "repo", "ls-remote", "origin"][..],
            &[
                "git",
                "--no-pager",
                "--git-dir=.git",
                "--work-tree=.",
                "ls-remote",
                "--tags",
                "origin",
            ][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::GitLsRemote,
                "expected GitLsRemote for {command:?}"
            );
        }

        for command in [
            &["git", "ls-remote", "--exit-code", "origin"][..],
            &["git", "ls-remote", "-q", "origin"][..],
            &["git", "ls-remote", "--quiet", "origin"][..],
            &["git", "ls-remote", "--symref", "origin"][..],
            &["git", "ls-remote", "--get-url", "origin"][..],
            &["git", "ls-remote", "-h"][..],
            &["git", "ls-remote", "--help"][..],
            &["git", "ls-remote", "-qh", "origin"][..],
            &["git", "ls-remote", "-tq", "origin"][..],
            &["git", "ls-remote", "-th", "origin"][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::Raw,
                "expected Raw for {command:?}"
            );
        }
    }

    #[test]
    fn git_show_ref_detection_and_option_guards() {
        for command in [
            &["git", "show-ref"][..],
            &["git", "show-ref", "--heads"][..],
            &["git", "show-ref", "--tags"][..],
            &["git", "show-ref", "--head", "--dereference"][..],
            &["git", "show-ref", "-d", "--heads"][..],
            &["git", "show-ref", "--", "--verify"][..],
            &["git", "show-ref", "--", "-q"][..],
            &["git", "show-ref", "--", "-h"][..],
            &["git", "-C", "repo", "show-ref", "--heads"][..],
            &[
                "git",
                "--no-pager",
                "--git-dir=.git",
                "--work-tree=.",
                "show-ref",
                "--head",
            ][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::GitShowRef,
                "expected GitShowRef for {command:?}"
            );
        }

        for command in [
            &["git", "show-ref", "--verify", "refs/heads/main"][..],
            &["git", "show-ref", "--exists", "refs/heads/main"][..],
            &["git", "show-ref", "-q", "refs/heads/main"][..],
            &["git", "show-ref", "--quiet", "refs/heads/main"][..],
            &["git", "show-ref", "--exclude-existing"][..],
            &["git", "show-ref", "--exclude-existing=refs/heads/"][..],
            &["git", "show-ref", "--hash"][..],
            &["git", "show-ref", "--hash=7"][..],
            &["git", "show-ref", "-s"][..],
            &["git", "show-ref", "-h"][..],
            &["git", "show-ref", "--help"][..],
            &["git", "show-ref", "-dq"][..],
            &["git", "show-ref", "-ds"][..],
            &["git", "show-ref", "-dh"][..],
            &["git", "show-ref", "-qs", "refs/heads/main"][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::Raw,
                "expected Raw for {command:?}"
            );
        }
    }

    #[test]
    fn git_for_each_ref_detection_and_option_guards() {
        for command in [
            &["git", "for-each-ref"][..],
            &["git", "for-each-ref", "refs/heads"][..],
            &["git", "for-each-ref", "--sort=-committerdate", "refs/heads"][..],
            &["git", "for-each-ref", "--merged", "main"][..],
            &["git", "for-each-ref", "--", "--format=%(refname)"][..],
            &["git", "for-each-ref", "--", "--shell"][..],
            &["git", "for-each-ref", "--", "-h"][..],
            &["git", "-C", "repo", "for-each-ref"][..],
            &[
                "git",
                "--no-pager",
                "--git-dir=.git",
                "--work-tree=.",
                "for-each-ref",
                "refs/heads",
            ][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::GitForEachRef,
                "expected GitForEachRef for {command:?}"
            );
        }

        for command in [
            &["git", "for-each-ref", "--format=%(refname)"][..],
            &["git", "for-each-ref", "--format", "%(refname)"][..],
            &["git", "for-each-ref", "--shell"][..],
            &["git", "for-each-ref", "-s"][..],
            &["git", "for-each-ref", "--perl"][..],
            &["git", "for-each-ref", "-p"][..],
            &["git", "for-each-ref", "--python"][..],
            &["git", "for-each-ref", "--tcl"][..],
            &["git", "for-each-ref", "--count=5"][..],
            &["git", "for-each-ref", "--count", "5"][..],
            &["git", "for-each-ref", "-z"][..],
            &["git", "for-each-ref", "-h"][..],
            &["git", "for-each-ref", "--help"][..],
            &["git", "for-each-ref", "-sp"][..],
            &["git", "for-each-ref", "-zh"][..],
            &["git", "for-each-ref", "-sh"][..],
            &["git", "for-each-ref", "-ph"][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::Raw,
                "expected Raw for {command:?}"
            );
        }
    }

    #[test]
    fn git_ls_tree_detection_and_option_guards() {
        for command in [
            &["git", "ls-tree", "HEAD"][..],
            &["git", "ls-tree", "-r", "HEAD"][..],
            &["git", "ls-tree", "-r", "-l", "HEAD"][..],
            &["git", "ls-tree", "-rt", "--long", "HEAD", "src/"][..],
            &["git", "ls-tree", "-r", "HEAD", "--", "--format=%(path)"][..],
            &["git", "ls-tree", "-r", "HEAD", "--", "--name-only"][..],
            &["git", "ls-tree", "-r", "HEAD", "--", "-h"][..],
            &["git", "-C", "repo", "ls-tree", "-r", "HEAD"][..],
            &[
                "git",
                "--no-pager",
                "--git-dir=.git",
                "--work-tree=.",
                "ls-tree",
                "-r",
                "HEAD",
            ][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::GitLsTree,
                "expected GitLsTree for {command:?}"
            );
        }

        for command in [
            &["git", "ls-tree", "-z", "HEAD"][..],
            &["git", "ls-tree", "-rz", "HEAD"][..],
            &["git", "ls-tree", "-zr", "HEAD"][..],
            &["git", "ls-tree", "-h"][..],
            &["git", "ls-tree", "-rh", "HEAD"][..],
            &["git", "ls-tree", "--help"][..],
            &["git", "ls-tree", "--name-only", "HEAD"][..],
            &["git", "ls-tree", "--name-status", "HEAD"][..],
            &["git", "ls-tree", "--object-only", "HEAD"][..],
            &["git", "ls-tree", "--format=%(path)", "HEAD"][..],
            &["git", "ls-tree", "--format", "%(path)", "HEAD"][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::Raw,
                "expected Raw for {command:?}"
            );
        }
    }

    #[test]
    fn git_shortlog_detection_and_option_guards() {
        for command in [
            &["git", "shortlog", "-s"][..],
            &["git", "shortlog", "-sn"][..],
            &["git", "shortlog", "-ns"][..],
            &["git", "shortlog", "-sne", "HEAD"][..],
            &["git", "shortlog", "-snc", "--all"][..],
            &["git", "shortlog", "--summary", "HEAD"][..],
            &["git", "shortlog", "-sn", "--", "-h"][..],
            &["git", "shortlog", "-sn", "--", "--format=%s"][..],
            &["git", "-C", "repo", "shortlog", "-sn", "HEAD"][..],
            &[
                "git",
                "--no-pager",
                "--git-dir=.git",
                "--work-tree=.",
                "shortlog",
                "--summary",
                "--numbered",
            ][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::GitShortlog,
                "expected GitShortlog for {command:?}"
            );
        }

        for command in [
            &["git", "shortlog"][..],
            &["git", "shortlog", "HEAD"][..],
            &["git", "shortlog", "-n", "HEAD"][..],
            &["git", "shortlog", "-ne", "HEAD"][..],
            &["git", "shortlog", "--", "-s"][..],
            &["git", "shortlog", "--", "--summary"][..],
            &["git", "shortlog", "-s", "--no-summary"][..],
            &["git", "shortlog", "-sn", "-h"][..],
            &["git", "shortlog", "-snh"][..],
            &["git", "shortlog", "-sn", "--help"][..],
            &["git", "shortlog", "-sn", "--format=%s"][..],
            &["git", "shortlog", "-sn", "--format", "%s"][..],
            &["git", "shortlog", "-sn", "--pretty=oneline"][..],
            &["git", "shortlog", "-sn", "--pretty", "short"][..],
            &["git", "shortlog", "-w76,6,9", "HEAD"][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::Raw,
                "expected Raw for {command:?}"
            );
        }
    }

    #[test]
    fn git_remote_detection_and_option_guards() {
        for command in [
            &["git", "remote", "-v"][..],
            &["git", "remote", "--verbose"][..],
            &["git", "remote", "-v", "--"][..],
            &["git", "remote", "-v", "--", "-h"][..],
            &["git", "-C", "repo", "remote", "-v"][..],
            &[
                "git",
                "--no-pager",
                "--git-dir=.git",
                "--work-tree=.",
                "remote",
                "--verbose",
            ][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::GitRemote,
                "expected GitRemote for {command:?}"
            );
        }

        for command in [
            &["git", "remote"][..],
            &["git", "remote", "--", "-v"][..],
            &["git", "remote", "-h"][..],
            &["git", "remote", "--help"][..],
            &["git", "remote", "-vh"][..],
            &[
                "git",
                "remote",
                "add",
                "origin",
                "https://example.invalid/a.git",
            ][..],
            &["git", "remote", "remove", "origin"][..],
            &["git", "remote", "rm", "origin"][..],
            &["git", "remote", "rename", "origin", "upstream"][..],
            &[
                "git",
                "remote",
                "set-url",
                "origin",
                "https://example.invalid/b.git",
            ][..],
            &["git", "remote", "set-head", "origin", "-a"][..],
            &["git", "remote", "set-branches", "origin", "main"][..],
            &["git", "remote", "get-url", "origin"][..],
            &["git", "remote", "prune", "origin"][..],
            &["git", "remote", "show", "origin"][..],
            &["git", "remote", "update"][..],
            &["git", "remote", "-v", "show", "origin"][..],
            &["git", "remote", "-v", "update"][..],
            &["git", "remote", "-v", "prune", "origin"][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::Raw,
                "expected Raw for {command:?}"
            );
        }
    }

    #[test]
    fn git_worktree_list_detection_and_option_guards() {
        for command in [
            &["git", "worktree", "list"][..],
            &["git", "worktree", "list", "--", "-v"][..],
            &["git", "worktree", "list", "--", "--porcelain"][..],
            &["git", "-C", "repo", "worktree", "list"][..],
            &[
                "git",
                "--no-pager",
                "--git-dir=.git",
                "--work-tree=.",
                "worktree",
                "list",
            ][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::GitWorktreeList,
                "expected GitWorktreeList for {command:?}"
            );
        }

        for command in [
            &["git", "worktree"][..],
            &["git", "worktree", "add", "../wt", "main"][..],
            &["git", "worktree", "remove", "../wt"][..],
            &["git", "worktree", "prune"][..],
            &["git", "worktree", "move", "../wt", "../wt2"][..],
            &["git", "worktree", "lock", "../wt"][..],
            &["git", "worktree", "unlock", "../wt"][..],
            &["git", "worktree", "repair"][..],
            &["git", "worktree", "list", "--porcelain"][..],
            &["git", "worktree", "list", "-z"][..],
            &["git", "worktree", "list", "-v"][..],
            &["git", "worktree", "list", "--verbose"][..],
            &["git", "worktree", "list", "-h"][..],
            &["git", "worktree", "list", "--help"][..],
            &["git", "worktree", "list", "-vz"][..],
            &["git", "worktree", "list", "-vh"][..],
            &["git", "worktree", "-h"][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::Raw,
                "expected Raw for {command:?}"
            );
        }
    }

    #[test]
    fn git_submodule_status_detection_and_option_guards() {
        for command in [
            &["git", "submodule", "status"][..],
            &["git", "submodule", "--quiet", "status"][..],
            &["git", "submodule", "-q", "status", "--cached"][..],
            &["git", "submodule", "status", "--recursive"][..],
            &[
                "git",
                "submodule",
                "status",
                "--cached",
                "--recursive",
                "libs/",
            ][..],
            &["git", "submodule", "status", "--", "-h"][..],
            &["git", "-C", "repo", "submodule", "status"][..],
            &[
                "git",
                "--no-pager",
                "--git-dir=.git",
                "--work-tree=.",
                "submodule",
                "status",
            ][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::GitSubmoduleStatus,
                "expected GitSubmoduleStatus for {command:?}"
            );
        }

        for command in [
            &["git", "submodule"][..],
            &[
                "git",
                "submodule",
                "add",
                "https://example.com/repo.git",
                "libs/a",
            ][..],
            &["git", "submodule", "init"][..],
            &["git", "submodule", "update", "--init", "--recursive"][..],
            &["git", "submodule", "deinit", "-f", "libs/a"][..],
            &["git", "submodule", "sync"][..],
            &["git", "submodule", "absorbgitdirs"][..],
            &[
                "git",
                "submodule",
                "set-branch",
                "--branch",
                "main",
                "libs/a",
            ][..],
            &[
                "git",
                "submodule",
                "set-url",
                "libs/a",
                "https://example.com/new.git",
            ][..],
            &["git", "submodule", "foreach", "git status"][..],
            &["git", "submodule", "summary"][..],
            &["git", "submodule", "-h"][..],
            &["git", "submodule", "--help"][..],
            &["git", "submodule", "status", "-h"][..],
            &["git", "submodule", "status", "--help"][..],
            &["git", "submodule", "status", "-qh"][..],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::Raw,
                "expected Raw for {command:?}"
            );
        }
    }

    #[test]
    fn git_reflog_detection_and_option_guards() {
        for command in [
            &["git", "reflog"][..],
            &["git", "reflog", "show"],
            &["git", "reflog", "show", "HEAD"],
            &["git", "reflog", "main"],
            &["git", "-C", "repo", "reflog"],
            &["git", "--git-dir=.git", "reflog", "show"],
            &["git", "--work-tree=.", "reflog"],
            &["git", "--no-pager", "reflog"],
            &["git", "reflog", "-n", "20"],
            &["git", "reflog", "show", "--date=short"],
            &["git", "reflog", "--", "-p"],
            &["git", "reflog", "show", "--", "--stat"],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::GitReflog,
                "expected GitReflog for {command:?}"
            );
        }

        for command in [
            &["git", "reflog", "expire", "--all"][..],
            &["git", "reflog", "delete", "HEAD@{0}"],
            &["git", "reflog", "exists", "HEAD"],
            &["git", "reflog", "list"],
            &["git", "reflog", "drop", "HEAD"],
            &["git", "reflog", "-p"],
            &["git", "reflog", "--patch"],
            &["git", "reflog", "--stat"],
            &["git", "reflog", "--stat=80"],
            &["git", "reflog", "--numstat"],
            &["git", "reflog", "--shortstat"],
            &["git", "reflog", "--name-only"],
            &["git", "reflog", "--name-status"],
            &["git", "reflog", "--format=%gd %gs"],
            &["git", "reflog", "--format", "%gd %gs"],
            &["git", "reflog", "--pretty=oneline"],
            &["git", "reflog", "--pretty", "fuller"],
            &["git", "reflog", "-z"],
            &["git", "reflog", "--raw"],
            &["git", "reflog", "--full-diff"],
            &["git", "reflog", "-h"],
            &["git", "reflog", "--help"],
            &["git", "reflog", "-np"],
            &["git", "reflog", "-nz"],
            &["git", "reflog", "-nh"],
            &["git", "reflog", "show", "-p"],
            &["git", "reflog", "show", "--stat"],
            &["git", "reflog", "show", "--format=%h %s"],
            &["git", "reflog", "show", "--help"],
            &["git", "reflog", "show", "-np"],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::Raw,
                "expected Raw for {command:?}"
            );
        }
    }

    #[test]
    fn git_stash_list_detection_and_option_guards() {
        for command in [
            &["git", "stash", "list"][..],
            &["git", "-C", "repo", "stash", "list"],
            &["git", "--git-dir=.git", "stash", "list"],
            &["git", "--work-tree=.", "stash", "list"],
            &["git", "--no-pager", "stash", "list"],
            &["git", "stash", "list", "-n", "20"],
            &["git", "stash", "list", "--date=short"],
            &["git", "stash", "list", "--", "-p"],
            &["git", "stash", "list", "--", "--stat"],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::GitStashList,
                "expected GitStashList for {command:?}"
            );
        }

        for command in [
            &["git", "stash"][..],
            &["git", "stash", "push"],
            &["git", "stash", "save", "wip"],
            &["git", "stash", "pop"],
            &["git", "stash", "apply"],
            &["git", "stash", "drop"],
            &["git", "stash", "clear"],
            &["git", "stash", "branch", "tmp"],
            &["git", "stash", "show"],
            &["git", "stash", "store", "deadbeef"],
            &["git", "stash", "create"],
            &["git", "stash", "-h"],
            &["git", "stash", "--help"],
            &["git", "stash", "list", "-p"],
            &["git", "stash", "list", "--patch"],
            &["git", "stash", "list", "--stat"],
            &["git", "stash", "list", "--stat=80"],
            &["git", "stash", "list", "--numstat"],
            &["git", "stash", "list", "--shortstat"],
            &["git", "stash", "list", "--name-only"],
            &["git", "stash", "list", "--name-status"],
            &["git", "stash", "list", "--format=%gd %s"],
            &["git", "stash", "list", "--format", "%gd %s"],
            &["git", "stash", "list", "--pretty=oneline"],
            &["git", "stash", "list", "--pretty", "fuller"],
            &["git", "stash", "list", "-z"],
            &["git", "stash", "list", "--raw"],
            &["git", "stash", "list", "--full-diff"],
            &["git", "stash", "list", "-h"],
            &["git", "stash", "list", "--help"],
            &["git", "stash", "list", "-np"],
            &["git", "stash", "list", "-nz"],
            &["git", "stash", "list", "-nh"],
        ] {
            assert_eq!(
                detect(&args(command)),
                Format::Raw,
                "expected Raw for {command:?}"
            );
        }
    }

    #[test]
    fn git_tag_detection_and_mutation_or_annotated_guards() {
        for command in [
            &["git", "tag"][..],
            &["git", "tag", "-l"],
            &["git", "tag", "--list"],
            &["git", "tag", "-l", "v1.*"],
            &["git", "tag", "--list", "v1.*", "v2.*"],
            &["git", "tag", "--list", "--", "v1.*"],
            &["git", "tag", "-li", "v1.*"],
            &["git", "tag", "--sort=-v:refname"],
            &["git", "tag", "--sort", "-creatordate"],
            &["git", "tag", "--points-at", "HEAD"],
            &["git", "tag", "--merged", "main"],
            &["git", "tag", "--contains", "HEAD~5"],
            &["git", "-C", "repo", "--no-pager", "tag"],
            &[
                "git",
                "--git-dir",
                ".git",
                "--work-tree",
                ".",
                "tag",
                "-l",
                "v*",
            ],
            &["env", "LC_ALL=C", "git", "tag", "--list"],
        ] {
            assert_eq!(detect(&args(command)), Format::GitTag, "{command:?}");
        }
        for command in [
            &["git", "tag", "-n"][..],
            &["git", "tag", "-n1"],
            &["git", "tag", "-n99"],
            &["git", "tag", "-ln"],
            &["git", "tag", "-ln3"],
            &["git", "tag", "--format", "%(refname:short) %(subject)"],
            &["git", "tag", "--format=%(refname:short)"],
            &["git", "tag", "--column"],
            &["git", "tag", "--column=dense"],
            &["git", "tag", "-h"],
            &["git", "tag", "--help"],
            &["git", "tag", "v1.0.0"],
            &["git", "tag", "--", "v1.0.0"],
            &["git", "tag", "-a", "v1.0.0", "-m", "release"],
            &["git", "tag", "--annotate", "v1.0.0"],
            &["git", "tag", "-s", "v1.0.0"],
            &["git", "tag", "--sign", "v1.0.0"],
            &["git", "tag", "--no-sign", "v1.0.0"],
            &["git", "tag", "-u", "KEYID", "v1.0.0"],
            &["git", "tag", "--local-user=KEYID", "v1.0.0"],
            &["git", "tag", "-d", "v1.0.0"],
            &["git", "tag", "--delete", "v1.0.0"],
            &["git", "tag", "-ld", "v1.0.0"],
            &["git", "tag", "-v", "v1.0.0"],
            &["git", "tag", "--verify", "v1.0.0"],
            &["git", "tag", "-f", "v1.0.0"],
            &["git", "tag", "--force", "v1.0.0"],
            &["git", "tag", "-m", "msg", "v1.0.0"],
            &["git", "tag", "--message=msg", "v1.0.0"],
            &["git", "tag", "-F", "msg.txt", "v1.0.0"],
            &["git", "tag", "--file=msg.txt", "v1.0.0"],
            &["git", "tag", "--cleanup=strip", "v1.0.0"],
            &["git", "tag", "--create-reflog", "v1.0.0"],
            &["git", "tag", "-e", "v1.0.0"],
            &["git", "tag", "--edit", "v1.0.0"],
            &["git", "tag", "-am", "release", "v1.0.0"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }

    #[test]
    fn git_status_diff_log_show_help_invocations_stay_raw() {
        let raw = Format::Raw;
        let status = Format::GitStatus;
        let diff = Format::GitDiff;
        let log = Format::GitLog;
        assert_formats(&[
            (&["git", "status", "-h"], raw),
            (&["git", "status", "--help"], raw),
            (&["git", "diff", "-h"], raw),
            (&["git", "diff", "--help"], raw),
            (&["git", "log", "-h"], raw),
            (&["git", "log", "--help"], raw),
            (&["git", "show", "-h"], raw),
            (&["git", "show", "--help"], raw),
            (&["git", "-C", "repo", "diff", "-h"], raw),
            (&["git", "--no-pager", "log", "--oneline", "-h"], raw),
            (&["git", "status", "-sb", "-h"], raw),
            (&["git", "log", "--oneline", "--help"], raw),
            (&["git", "diff", "-S", "needle", "-h"], raw),
            (&["git", "status", "-v"], status),
            (&["git", "status", "-sb"], status),
            (&["git", "status", "--", "-h"], status),
            (&["git", "diff", "--", "-h"], diff),
            (&["git", "diff", "-S", "-h"], diff),
            (&["git", "diff", "-G", "--help"], diff),
            (&["git", "log", "--", "--help"], log),
            (&["git", "log", "--grep", "-h"], log),
            (&["git", "log", "--author", "-h"], log),
            (&["git", "log", "--committer", "--help"], log),
            (&["git", "log", "-S", "--help"], log),
            (&["git", "log", "-G", "-h"], log),
            (&["git", "log", "-n", "5"], log),
            (&["git", "log", "-n", "-h"], log),
            (&["git", "log", "--max-count", "-h"], log),
            (&["git", "log", "--skip", "--help"], log),
            (&["git", "log", "--since", "-h"], log),
            (&["git", "log", "--until", "--help"], log),
            (&["git", "log", "--after", "-h"], log),
            (&["git", "log", "--before", "--help"], log),
            (&["git", "show", "HEAD"], log),
            (&["git", "show", "--", "-h"], log),
            (&["git", "log", "--grep=-h"], log),
            (&["git", "log", "-S-h"], log),
        ]);
    }

    #[test]
    fn git_format_option_guards_are_scoped_to_subcommand_options() {
        for command in [
            &["git", "status", "-sz"][..],
            &["git", "status", "-zs"],
            &["git", "status", "-bz"],
            &["git", "status", "-svz"],
            &["git", "status", "-zuno"],
            &["git", "status", "--porcelain"],
            &["git", "status", "--porcelain=v2"],
            &["git", "status", "-z"],
            &["git", "diff", "-z"],
            &["git", "diff", "--word-diff"],
            &["git", "log", "-p", "--color-words"],
            &["git", "show", "HEAD:src/main.rs"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
        for (command, expected) in [
            (&["git", "diff", "--", "-z"][..], Format::GitDiff),
            (&["git", "diff", "--", "--word-diff"], Format::GitDiff),
            (&["git", "show", "--", "--color-words"], Format::GitLog),
            (
                &["git", "show", "HEAD", "--", "src/a:b.txt"],
                Format::GitLog,
            ),
            (&["git", "status", "--", "--porcelain"], Format::GitStatus),
            (&["git", "status", "--", "-sz"], Format::GitStatus),
            (&["git", "-C", "-z", "status"], Format::GitStatus),
            (&["git", "-C", "--porcelain", "status"], Format::GitStatus),
            (&["git", "ls-files", "--", "-z"], Format::GitLsFiles),
            (&["git", "ls-tree", "HEAD", "--", "-z"], Format::GitLsTree),
            (&["git", "log", "-Sz"], Format::GitLog),
            (&["git", "diff", "-Gz"], Format::GitDiff),
            (&["git", "status", "-uz"], Format::GitStatus),
        ] {
            assert_eq!(detect(&args(command)), expected, "{command:?}");
        }
    }

    #[test]
    fn git_branch_detection_and_mutation_or_verbose_guards() {
        for command in [
            &["git", "branch"][..],
            &["git", "branch", "-a"],
            &["git", "branch", "--all"],
            &["git", "branch", "-r"],
            &["git", "branch", "--remotes"],
            &["git", "branch", "-a", "--sort=-committerdate"],
            &["git", "branch", "--merged", "main"],
            &["git", "branch", "-l", "feature/*"],
            &["git", "branch", "--list", "--", "feature/*"],
            &["git", "branch", "-al", "fix/*"],
            &["git", "-C", "repo", "--no-pager", "branch", "-a"],
            &[
                "git",
                "--git-dir",
                ".git",
                "--work-tree",
                ".",
                "branch",
                "-r",
            ],
            &["env", "LC_ALL=C", "git", "branch", "-a"],
        ] {
            assert_eq!(detect(&args(command)), Format::GitBranch, "{command:?}");
        }
        for command in [
            &["git", "branch", "-v"][..],
            &["git", "branch", "-vv"],
            &["git", "branch", "-av"],
            &["git", "branch", "--verbose"],
            &["git", "branch", "--format", "%(refname:short)"],
            &["git", "branch", "--format=%(refname:short)"],
            &["git", "branch", "--show-current"],
            &["git", "branch", "--column"],
            &["git", "branch", "--column=dense"],
            &["git", "branch", "-h"],
            &["git", "branch", "--help"],
            &["git", "branch", "new-feature"],
            &["git", "branch", "--", "new-feature"],
            &["git", "branch", "-d", "old"],
            &["git", "branch", "-D", "old"],
            &["git", "branch", "--delete", "old"],
            &["git", "branch", "-ad", "old"],
            &["git", "branch", "-m", "old", "new"],
            &["git", "branch", "-M", "old", "new"],
            &["git", "branch", "--move", "old", "new"],
            &["git", "branch", "-c", "old", "copy"],
            &["git", "branch", "-C", "old", "copy"],
            &["git", "branch", "--copy", "old", "copy"],
            &["git", "branch", "--edit-description"],
            &["git", "branch", "-u", "origin/main"],
            &["git", "branch", "--set-upstream-to=origin/main"],
            &["git", "branch", "--unset-upstream"],
            &["git", "branch", "-f", "main", "HEAD"],
            &["git", "branch", "--force", "main", "HEAD"],
            &["git", "branch", "--create-reflog", "new-feature"],
            &["git", "branch", "-t", "origin/dev"],
            &["git", "branch", "--track", "origin/dev"],
            &["git", "branch", "--no-track", "origin/dev"],
        ] {
            assert_eq!(detect(&args(command)), Format::Raw, "{command:?}");
        }
    }
}
