use crate::{Format, Policy};
use std::collections::{HashMap, HashSet};

#[inline]
fn no_crlf(s: &str) -> bool {
    !s.bytes().any(|b| b == b'\r' || b == b'\n')
}

/// Strip an optional trailing ` +[ *\d+%]` percentage suffix.
#[inline]
fn strip_optional_pct_suffix(s: &str) -> &str {
    let Some(before_pct) = s.strip_suffix("%]") else {
        return s;
    };
    let b = before_pct.as_bytes();
    let mut i = b.len();
    while i > 0 && b[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == b.len() {
        return s;
    }
    while i > 0 && b[i - 1] == b' ' {
        i -= 1;
    }
    if i == 0 || b[i - 1] != b'[' {
        return s;
    }
    i -= 1;
    let before_bracket = i;
    while i > 0 && b[i - 1] == b' ' {
        i -= 1;
    }
    if i == before_bracket {
        return s;
    }
    &s[..i]
}

/// Zero-regex parser for `^([^\r\n]+::[^\r\n]+) RERUN(?: +\[ *\d+%\])?$`.
fn parse_pytest_rerun(line: &str) -> Option<&str> {
    if !no_crlf(line) {
        return None;
    }
    let rest = strip_optional_pct_suffix(line);
    let id = rest.strip_suffix(" RERUN")?;
    if id.len() >= 4 && id[1..id.len() - 1].contains("::") {
        Some(id)
    } else {
        None
    }
}

/// Zero-regex parser for `^(?:[^\s]+\.py +)?\.{3,}(?: +\[ *\d+%\])?$`.
fn is_pytest_dots(line: &str) -> bool {
    if !no_crlf(line) {
        return false;
    }
    let rest = strip_optional_pct_suffix(line);
    let is_dots = |s: &str| s.len() >= 3 && s.bytes().all(|b| b == b'.');
    if is_dots(rest) {
        return true;
    }
    let Some(ws_pos) = rest.find(char::is_whitespace) else {
        return false;
    };
    let prefix = &rest[..ws_pos];
    if prefix.len() <= 3 || !prefix.ends_with(".py") {
        return false;
    }
    let after = &rest[ws_pos..];
    let after_spaces = after.trim_start_matches(' ');
    after_spaces.len() < after.len() && is_dots(after_spaces)
}

/// Zero-regex parser for `^\[gw\d+\] \[ *\d+%\] (PASSED|RERUN) ([^\s][^\r\n]*::[^\r\n]*?) ?$`.
fn parse_xdist_status<'a>(line: &'a str, status: &str) -> Option<&'a str> {
    if !no_crlf(line) {
        return None;
    }
    let rest = line.strip_prefix("[gw")?;
    let digits_end = rest
        .bytes()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(rest.len());
    if digits_end == 0 {
        return None;
    }
    let rest = rest[digits_end..].strip_prefix("] [")?;
    let rest = rest.trim_start_matches(' ');
    let pct_end = rest
        .bytes()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(rest.len());
    if pct_end == 0 {
        return None;
    }
    let rest = rest[pct_end..].strip_prefix("%] ")?;
    let rest = rest.strip_prefix(status)?.strip_prefix(' ')?;
    let id = rest.strip_suffix(' ').unwrap_or(rest);
    if id.chars().next().is_some_and(|c| !c.is_whitespace()) && id.contains("::") {
        Some(id)
    } else {
        None
    }
}

/// Zero-regex parser for `^([^\s\[][^\r\n]*::[^\r\n]*[^\s]) $`.
fn parse_xdist_start(line: &str) -> Option<&str> {
    if !no_crlf(line) {
        return None;
    }
    let id = line.strip_suffix(' ')?;
    let first = id.chars().next()?;
    let last = id.chars().next_back()?;
    if first == '[' || first.is_whitespace() || last.is_whitespace() {
        return None;
    }
    let first_len = first.len_utf8();
    let last_len = last.len_utf8();
    if id.len() >= first_len + last_len + 2 && id[first_len..id.len() - last_len].contains("::") {
        Some(id)
    } else {
        None
    }
}

/// Zero-regex parser for `^ *(Compiling|Checking) [^\s]+ v[0-9][^\s]*(?: \([^\r\n]+\))?$`.
/// Returns `Some(true)` for `Checking`, `Some(false)` for `Compiling`.
fn parse_cargo_progress(line: &str) -> Option<bool> {
    if !no_crlf(line) {
        return None;
    }
    let s = line.trim_start_matches(' ');
    let (is_checking, rest) = if let Some(r) = s.strip_prefix("Compiling ") {
        (false, r)
    } else {
        let r = s.strip_prefix("Checking ")?;
        (true, r)
    };
    let name_end = rest.find(char::is_whitespace)?;
    if name_end == 0 || !rest[name_end..].starts_with(' ') {
        return None;
    }
    let after_name = &rest[name_end + 1..];
    let ver_end = after_name
        .find(char::is_whitespace)
        .unwrap_or(after_name.len());
    let ver = &after_name[..ver_end];
    if ver.len() < 2 || !ver.starts_with('v') || !ver.as_bytes()[1].is_ascii_digit() {
        return None;
    }
    let tail = &after_name[ver_end..];
    if tail.is_empty() {
        return Some(is_checking);
    }
    if tail.starts_with(" (") && tail.ends_with(')') && tail.len() >= 4 {
        Some(is_checking)
    } else {
        None
    }
}

#[inline]
fn take_digits(s: &str) -> Option<(&str, &str)> {
    let end = s
        .bytes()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(s.len());
    if end == 0 {
        None
    } else {
        Some((&s[..end], &s[end..]))
    }
}

#[inline]
fn is_seconds_suffix(s: &str) -> bool {
    let Some(body) = s.strip_suffix('s') else {
        return false;
    };
    let Some((_, rest)) = take_digits(body) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    rest.strip_prefix('.')
        .is_some_and(|frac| !frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit()))
}

/// Zero-regex parser for `^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in \d+(?:\.\d+)?s$`.
fn parse_cargo_result_ok(line: &str) -> Option<[usize; 4]> {
    let rest = line.strip_prefix("test result: ok. ")?;
    let (p, rest) = take_digits(rest)?;
    let rest = rest.strip_prefix(" passed; 0 failed; ")?;
    let (ig, rest) = take_digits(rest)?;
    let rest = rest.strip_prefix(" ignored; ")?;
    let (m, rest) = take_digits(rest)?;
    let rest = rest.strip_prefix(" measured; ")?;
    let (f, rest) = take_digits(rest)?;
    let rest = rest.strip_prefix(" filtered out; finished in ")?;
    if !is_seconds_suffix(rest) {
        return None;
    }
    Some([
        p.parse().ok()?,
        ig.parse().ok()?,
        m.parse().ok()?,
        f.parse().ok()?,
    ])
}

/// Zero-regex parser for `^test [^\r\n]+ \.\.\. ignored(?:, [^\r\n]*)?$`.
fn is_cargo_test_ignored(line: &str) -> bool {
    if !no_crlf(line) {
        return false;
    }
    let Some(rest) = line.strip_prefix("test ") else {
        return false;
    };
    if let Some(name) = rest.strip_suffix(" ... ignored") {
        return !name.is_empty();
    }
    rest.find(" ... ignored, ").is_some_and(|p| p > 0)
}

/// Zero-regex parser for `^running (\d+) tests?$`.
fn parse_cargo_running_tests(line: &str) -> Option<usize> {
    let rest = line.strip_prefix("running ")?;
    let num = rest
        .strip_suffix(" tests")
        .or_else(|| rest.strip_suffix(" test"))?;
    if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
        num.parse().ok()
    } else {
        None
    }
}

/// Zero-regex parser for `^ *(?:Running (?:unittests )?[^\s]+ \([^\r\n]+\)|Running [^\s]*target[/\\][^\s]+|Doc-tests [^\s]+)$`.
fn is_cargo_test_target(line: &str) -> bool {
    if !no_crlf(line) {
        return false;
    }
    let s = line.trim_start_matches(' ');
    if let Some(rest) = s.strip_prefix("Doc-tests ") {
        return !rest.is_empty() && !rest.chars().any(char::is_whitespace);
    }
    let Some(rest) = s.strip_prefix("Running ") else {
        return false;
    };
    let candidate = rest.strip_prefix("unittests ").unwrap_or(rest);
    if let Some((tok, tail)) = candidate.split_once(" (")
        && !tok.is_empty()
        && !tok.chars().any(char::is_whitespace)
        && tail.ends_with(')')
        && tail.len() >= 2
    {
        return true;
    }
    if !rest.chars().any(char::is_whitespace) {
        for pat in ["target/", "target\\"] {
            if let Some(pos) = rest.find(pat)
                && pos + pat.len() < rest.len()
            {
                return true;
            }
        }
    }
    false
}

/// Zero-regex parser for `^test result: FAILED\. \d+ passed; \d+ failed; \d+ ignored; \d+ measured; \d+ filtered out(?:; finished in \d+(?:\.\d+)?s)?$`.
fn is_cargo_result_failed(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("test result: FAILED. ") else {
        return false;
    };
    let Some((_, rest)) = take_digits(rest) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(" passed; ") else {
        return false;
    };
    let Some((_, rest)) = take_digits(rest) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(" failed; ") else {
        return false;
    };
    let Some((_, rest)) = take_digits(rest) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(" ignored; ") else {
        return false;
    };
    let Some((_, rest)) = take_digits(rest) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(" measured; ") else {
        return false;
    };
    let Some((_, rest)) = take_digits(rest) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(" filtered out") else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    rest.strip_prefix("; finished in ")
        .is_some_and(is_seconds_suffix)
}

/// Zero-regex parser for `^ *Finished [^\r\n]+$`.
#[inline]
fn is_cargo_finished(line: &str) -> bool {
    no_crlf(line)
        && line
            .trim_start_matches(' ')
            .strip_prefix("Finished ")
            .is_some_and(|r| !r.is_empty())
}

/// Zero-regex parser for `^npm warn deprecated (\S+@\S*): (\S[^\r\n]*)$`.
fn parse_npm_deprecated(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("npm warn deprecated ")?;
    if !no_crlf(rest) {
        return None;
    }
    let ws = rest.find(char::is_whitespace)?;
    if ws == 0 || rest.as_bytes()[ws] != b' ' || rest.as_bytes()[ws - 1] != b':' {
        return None;
    }
    let spec = &rest[..ws - 1];
    if !spec.rfind('@').is_some_and(|at| at > 0) {
        return None;
    }
    let msg = &rest[ws + 1..];
    msg.chars()
        .next()
        .is_some_and(|c| !c.is_whitespace())
        .then_some((spec, msg))
}

/// Zero-regex parser for `^\d+ packages? (?:is|are) looking for funding$`.
fn is_npm_funding(line: &str) -> bool {
    let n = line.bytes().take_while(u8::is_ascii_digit).count();
    if n == 0 {
        return false;
    }
    matches!(
        &line[n..],
        " package is looking for funding"
            | " package are looking for funding"
            | " packages is looking for funding"
            | " packages are looking for funding"
    )
}

const NPM_FUND_HINT: &str = "  run `npm fund` for details";
/// The fixed advice npm prints below the vulnerability count of an install.
const NPM_AUDIT_ADVICE: [&str; 8] = [
    "To address issues that do not require attention, run:",
    "To address all issues possible (including breaking changes), run:",
    "To address all issues (including breaking changes), run:",
    "  npm audit fix",
    "  npm audit fix --force",
    "Some issues need review, and may require choosing",
    "a different dependency.",
    "Run `npm audit` for details.",
];

/// Zero-regex parser for `^warning ((?:\S+ > )*\S+@[^\s:]+): (\S[^\r\n]*)$`.
/// `warning "x" has unmet peer dependency` lines never match.
fn parse_yarn_deprecated(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("warning ")?;
    if !no_crlf(rest) {
        return None;
    }
    let mut cursor = 0;
    let mut best: Option<(&str, &str)> = None;
    while let Some(rel_ws) = rest[cursor..].find(char::is_whitespace) {
        if rel_ws == 0 {
            break;
        }
        let ws = cursor + rel_ws;
        let token = &rest[cursor..ws];
        if rest.as_bytes()[ws] == b' '
            && let Some(last_pkg) = token.strip_suffix(':')
            && let Some(at) = last_pkg.rfind('@')
            && at > 0
        {
            let ver = &last_pkg[at + 1..];
            if !ver.is_empty() && !ver.contains(':') {
                let msg = &rest[ws + 1..];
                if msg.chars().next().is_some_and(|c| !c.is_whitespace()) {
                    best = Some((&rest[..ws - 1], msg));
                }
            }
        }
        if rest[ws..].starts_with(" > ") {
            cursor = ws + 3;
        } else {
            break;
        }
    }
    best
}
/// Zero-regex parser for `^Progress: resolved \d+, reused \d+, downloaded \d+, added \d+(?:, done)?$`.
fn is_pnpm_progress(line: &str) -> bool {
    let Some(s) = line.strip_prefix("Progress: resolved ") else {
        return false;
    };
    fn take_digits(input: &str) -> Option<&str> {
        let n = input.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0).then(|| &input[n..])
    }
    let Some(s) = take_digits(s).and_then(|r| r.strip_prefix(", reused ")) else {
        return false;
    };
    let Some(s) = take_digits(s).and_then(|r| r.strip_prefix(", downloaded ")) else {
        return false;
    };
    let Some(s) = take_digits(s).and_then(|r| r.strip_prefix(", added ")) else {
        return false;
    };
    let Some(s) = take_digits(s) else {
        return false;
    };
    s.is_empty() || s == ", done"
}

/// Zero-regex parser for `^[+\-↓↑]{10,}$`.
fn is_pnpm_bar(line: &str) -> bool {
    let bytes = line.as_bytes();
    if bytes.len() < 10 || !matches!(bytes[0], b'+' | b'-' | 0xE2) {
        return false;
    }
    if line.is_ascii() {
        return bytes.iter().all(|&b| b == b'+' || b == b'-');
    }
    let mut count = 0usize;
    for ch in line.chars() {
        if !matches!(ch, '+' | '-' | '↓' | '↑') {
            return false;
        }
        count += 1;
    }
    count >= 10
}
/// Bun's console line of one passing test, `(pass) suite > name [0.05ms]`.
fn is_bun_pass(line: &str) -> bool {
    line.strip_prefix("(pass) ")
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| !c.is_whitespace())
}
/// Strip at least one leading Unicode whitespace character (`^\s+`).
fn strip_leading_ws(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    (trimmed.len() < line.len()).then_some(trimmed)
}

/// Zero-regex parser for `dotnet` restore chatter:
/// `^\s+(?:Determining projects to restore\.\.\.|All projects are up-to-date for restore\.|Restored [^\r\n]+ \(in [^)\r\n]+\)\.)$`.
#[cfg(test)]
fn is_dotnet_restore(line: &str) -> bool {
    is_dotnet_restore_fast(line, true)
}

#[inline]
fn is_dotnet_restore_fast(line: &str, has_cr: bool) -> bool {
    if line.as_bytes().last() != Some(&b'.') {
        return false;
    }
    let Some(rest) = strip_leading_ws(line) else {
        return false;
    };
    if !matches!(rest.as_bytes().first(), Some(b'D' | b'A' | b'R')) {
        return false;
    }
    if rest == "Determining projects to restore..."
        || rest == "All projects are up-to-date for restore."
    {
        return !has_cr || no_crlf(line);
    }
    let Some(body) = rest
        .strip_prefix("Restored ")
        .and_then(|s| s.strip_suffix(")."))
    else {
        return false;
    };
    let Some((project, duration)) = body.rsplit_once(" (in ") else {
        return false;
    };
    !project.is_empty()
        && !duration.is_empty()
        && !duration.contains(')')
        && (!has_cr || no_crlf(line))
}

/// Zero-regex parser for VSTest passing test line:
/// `^\s+Passed \S[^\r\n]* \[[<\d][^\]\r\n]*\]$`.
#[cfg(test)]
fn is_dotnet_passed(line: &str) -> bool {
    is_dotnet_passed_fast(line, true)
}

#[inline]
fn is_dotnet_passed_fast(line: &str, has_cr: bool) -> bool {
    if line.as_bytes().last() != Some(&b']') {
        return false;
    }
    let Some(rest) = strip_leading_ws(line).and_then(|s| s.strip_prefix("Passed ")) else {
        return false;
    };
    let Some(first) = rest.chars().next() else {
        return false;
    };
    if first.is_whitespace() {
        return false;
    }
    let Some(body) = rest.strip_suffix(']') else {
        return false;
    };
    let Some((name, dur)) = body.rsplit_once(" [") else {
        return false;
    };
    !name.is_empty()
        && dur
            .as_bytes()
            .first()
            .is_some_and(|&b| b == b'<' || b.is_ascii_digit())
        && !dur.contains(']')
        && (!has_cr || no_crlf(line))
}

/// Zero-regex parser for MSBuild diagnostic marker:
/// `: (?:warning|error) [A-Za-z]+\d+: `.
fn is_dotnet_diagnostic(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0;
    while let Some(rel) = line[i..].find(": ") {
        let after_colon = &line[i + rel + 2..];
        let rest = after_colon
            .strip_prefix("warning ")
            .or_else(|| after_colon.strip_prefix("error "));
        if let Some(code) = rest {
            let alpha = code.bytes().take_while(u8::is_ascii_alphabetic).count();
            if alpha > 0 {
                let digits = code[alpha..].bytes().take_while(u8::is_ascii_digit).count();
                if digits > 0 && code[alpha + digits..].starts_with(": ") {
                    return true;
                }
            }
        }
        i += rel + 2;
        if i >= bytes.len() {
            break;
        }
    }
    false
}

/// Zero-regex parser for `^\s+at \S[^\r\n]*$`.
fn is_trace_at(line: &str) -> bool {
    if line.bytes().any(|b| b == b'\r' || b == b'\n') {
        return false;
    }
    strip_leading_ws(line)
        .and_then(|s| s.strip_prefix("at "))
        .and_then(|s| s.chars().next())
        .is_some_and(|c| !c.is_whitespace())
}
#[inline]
fn take_pip_num(s: &str) -> Option<&str> {
    let end = s
        .bytes()
        .position(|b| !b.is_ascii_digit() && b != b'.')
        .unwrap_or(s.len());
    if end == 0 { None } else { Some(&s[end..]) }
}

#[inline]
fn strip_pip_unit(s: &str) -> Option<&str> {
    let s = match s.as_bytes().first().copied() {
        Some(b'k' | b'M' | b'G' | b'T') => &s[1..],
        _ => s,
    };
    let s = s.strip_prefix('i').unwrap_or(s);
    s.strip_prefix('B')
}

/// Zero-regex parser for `^ +[━╸╺\-]+ [\d.]+/[\d.]+ [kMGT]?i?B [\d.]+ [kMGT]?i?B/s(?: +(?:eta +)?[\d:]+)?$`.
fn is_pip_progress(line: &str) -> bool {
    if !line.starts_with(' ') {
        return false;
    }
    let s = line.trim_start_matches(' ');
    let bar_end = s
        .char_indices()
        .find(|&(_, c)| !matches!(c, '━' | '╸' | '╺' | '-'))
        .map_or(s.len(), |(i, _)| i);
    if bar_end == 0 {
        return false;
    }
    let Some(rest) = s[bar_end..].strip_prefix(' ') else {
        return false;
    };
    let Some(rest) = take_pip_num(rest).and_then(|r| r.strip_prefix('/')) else {
        return false;
    };
    let Some(rest) = take_pip_num(rest).and_then(|r| r.strip_prefix(' ')) else {
        return false;
    };
    let Some(rest) = strip_pip_unit(rest).and_then(|r| r.strip_prefix(' ')) else {
        return false;
    };
    let Some(rest) = take_pip_num(rest).and_then(|r| r.strip_prefix(' ')) else {
        return false;
    };
    let Some(rest) = strip_pip_unit(rest).and_then(|r| r.strip_prefix("/s")) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let after_spaces = rest.trim_start_matches(' ');
    if after_spaces.len() == rest.len() {
        return false;
    }
    let time_part = if let Some(after_eta) = after_spaces.strip_prefix("eta ") {
        after_eta.trim_start_matches(' ')
    } else {
        after_spaces
    };
    !time_part.is_empty() && time_part.bytes().all(|b| b.is_ascii_digit() || b == b':')
}

/// Zero-regex parser for `^  (?:Downloading|Using cached) ([^\s]+)\.metadata(?: \([^()]*\))?$`.
fn parse_pip_metadata(line: &str) -> Option<&str> {
    let rest = line
        .strip_prefix("  Downloading ")
        .or_else(|| line.strip_prefix("  Using cached "))?;
    let before_paren = if let Some(without_close) = rest.strip_suffix(')') {
        if let Some((lhs, inside)) = without_close.rsplit_once(" (")
            && !inside.bytes().any(|b| b == b'(' || b == b')')
        {
            lhs
        } else {
            rest
        }
    } else {
        rest
    };
    let file = before_paren.strip_suffix(".metadata")?;
    if !file.is_empty() && !file.chars().any(char::is_whitespace) {
        Some(file)
    } else {
        None
    }
}

/// Zero-regex parser for `^(?:Downloading|Using cached) ([^\s]+) \([^()]*\)$`.
fn parse_pip_file(line: &str) -> Option<&str> {
    let rest = line
        .strip_prefix("Downloading ")
        .or_else(|| line.strip_prefix("Using cached "))?;
    let without_close = rest.strip_suffix(')')?;
    let (file, inside) = without_close.split_once(" (")?;
    if !file.is_empty()
        && !file.chars().any(char::is_whitespace)
        && !inside.bytes().any(|b| b == b'(' || b == b')')
    {
        Some(file)
    } else {
        None
    }
}
/// Zero-regex parser for `^  File "([^"]+)", line \d+, in [^\r\n]+$`.
fn parse_py_frame(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("  File \"")?;
    if rest.bytes().any(|b| b == b'\r' || b == b'\n') {
        return None;
    }
    let quote = rest.find('"')?;
    if quote == 0 {
        return None;
    }
    let path = &rest[..quote];
    let after = rest[quote + 1..].strip_prefix(", line ")?;
    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let func = after[digits..].strip_prefix(", in ")?;
    (!func.is_empty()).then_some(path)
}

/// Zero-regex parser for third-party Python packages, frozen import machinery, and stdlib paths:
/// `(?i)[/\\](?:site|dist)-packages[/\\]|^<frozen |[/\\]lib[/\\]python3[\d.]*[/\\]|[/\\]python3\d*[/\\]lib[/\\]|[/\\]pythoncore-[^/\\]+[/\\]lib[/\\]`.
fn is_py_library(path: &str) -> bool {
    #[inline]
    fn is_sep(b: u8) -> bool {
        b == b'/' || b == b'\\'
    }
    #[inline]
    fn strip_prefix_ci<'a>(s: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
        (s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix))
            .then(|| &s[prefix.len()..])
    }
    let b = path.as_bytes();
    if strip_prefix_ci(b, b"<frozen ").is_some() {
        return true;
    }
    for (i, &byte) in b.iter().enumerate() {
        if !is_sep(byte) {
            continue;
        }
        let after = &b[i + 1..];
        if let Some(rest) = strip_prefix_ci(after, b"site-packages")
            .or_else(|| strip_prefix_ci(after, b"dist-packages"))
            && rest.first().copied().is_some_and(is_sep)
        {
            return true;
        }
        if let Some(after_lib) = strip_prefix_ci(after, b"lib")
            && after_lib.first().copied().is_some_and(is_sep)
            && let Some(after_py3) = strip_prefix_ci(&after_lib[1..], b"python3")
        {
            let n = after_py3
                .iter()
                .take_while(|&&c| c.is_ascii_digit() || c == b'.')
                .count();
            if after_py3.get(n).copied().is_some_and(is_sep) {
                return true;
            }
        }
        if let Some(after_py3) = strip_prefix_ci(after, b"python3") {
            let n = after_py3
                .iter()
                .take_while(|&&c| c.is_ascii_digit())
                .count();
            if after_py3.get(n).copied().is_some_and(is_sep)
                && let Some(after_lib) = strip_prefix_ci(&after_py3[n + 1..], b"lib")
                && after_lib.first().copied().is_some_and(is_sep)
            {
                return true;
            }
        }
        if let Some(after_core) = strip_prefix_ci(after, b"pythoncore-") {
            let n = after_core.iter().take_while(|&&c| !is_sep(c)).count();
            if n > 0
                && after_core.get(n).copied().is_some_and(is_sep)
                && let Some(after_lib) = strip_prefix_ci(&after_core[n + 1..], b"lib")
                && after_lib.first().copied().is_some_and(is_sep)
            {
                return true;
            }
        }
    }
    false
}

/// True if `s` contains `[/\\]node_modules[/\\]`.
fn has_node_modules_segment(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while let Some(rel) = s[i..].find("node_modules") {
        let start = i + rel;
        let end = start + "node_modules".len();
        let left_ok = start > 0 && matches!(bytes[start - 1], b'/' | b'\\');
        let right_ok = end < bytes.len() && matches!(bytes[end], b'/' | b'\\');
        if left_ok && right_ok {
            return true;
        }
        i = start + 1;
    }
    false
}

/// Zero-regex parser for `NODE_LIBRARY` given the slice after `^\s+at `.
fn is_node_library_after_at(after_at: &str) -> bool {
    after_at.starts_with("node:")
        || after_at.contains(" (node:")
        || has_node_modules_segment(after_at)
}

/// Zero-regex parser for `^\s+at (?:java|javax|jdk|sun|com\.sun|kotlin|kotlinx|scala)\.[^\s(]+\([^\r\n]*\)$`
/// given the slice after `^\s+at `.
fn is_jvm_library_after_at(after_at: &str) -> bool {
    let Some(rest) = [
        "java.", "javax.", "jdk.", "sun.", "com.sun.", "kotlin.", "kotlinx.", "scala.",
    ]
    .iter()
    .find_map(|p| after_at.strip_prefix(p)) else {
        return false;
    };
    let Some(open) = rest.find('(') else {
        return false;
    };
    if open == 0 || rest[..open].chars().any(char::is_whitespace) {
        return false;
    }
    rest.ends_with(')')
}

/// Zero-regex parser for `^\s+at (?:System|Microsoft)\.[^\r\n]+$`
/// given the slice after `^\s+at `.
fn is_dotnet_library_after_at(after_at: &str) -> bool {
    after_at
        .strip_prefix("System.")
        .or_else(|| after_at.strip_prefix("Microsoft."))
        .is_some_and(|rest| !rest.is_empty())
}

/// Zero-regex parser for `^ *\d+: (?:0x[0-9a-f]+ - )?([^\s][^\r\n]*)$`.
fn parse_rust_frame(line: &str) -> Option<&str> {
    let s = line.trim_start_matches(' ');
    if !s.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    let mut rest = s[digits..].strip_prefix(": ")?;
    if rest.bytes().any(|b| b == b'\r' || b == b'\n') {
        return None;
    }
    if let Some(hex_after) = rest.strip_prefix("0x") {
        let hex = hex_after
            .bytes()
            .take_while(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            .count();
        if hex > 0
            && let Some(after_dash) = hex_after[hex..].strip_prefix(" - ")
        {
            rest = after_dash;
        }
    }
    rest.chars()
        .next()
        .is_some_and(|c| !c.is_whitespace())
        .then_some(rest)
}

/// Zero-regex parser for `^ +at [^\r\n]+$`.
fn is_rust_at(line: &str) -> bool {
    if line.bytes().any(|b| b == b'\r' || b == b'\n') {
        return false;
    }
    let trimmed = line.trim_start_matches(' ');
    trimmed.len() < line.len() && trimmed.strip_prefix("at ").is_some_and(|r| !r.is_empty())
}
/// Zero-regex parser for Rust toolchain sources (`/rustc/<hash>/library`) or registry crates:
/// `[/\\]rustc[/\\][0-9a-f]{40}[/\\]|[/\\]\.cargo[/\\]registry[/\\]`.
fn is_rust_library_path(s: &str) -> bool {
    #[inline]
    fn is_sep(b: u8) -> bool {
        b == b'/' || b == b'\\'
    }
    let b = s.as_bytes();
    for (i, &byte) in b.iter().enumerate() {
        if !is_sep(byte) {
            continue;
        }
        let after = &b[i + 1..];
        if let Some(rest) = after.strip_prefix(b"rustc")
            && rest.len() >= 42
            && is_sep(rest[0])
            && rest[1..41]
                .iter()
                .all(|&c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            && is_sep(rest[41])
        {
            return true;
        }
        if let Some(rest) = after.strip_prefix(b".cargo")
            && rest.first().copied().is_some_and(is_sep)
            && let Some(after_reg) = rest[1..].strip_prefix(b"registry")
            && after_reg.first().copied().is_some_and(is_sep)
        {
            return true;
        }
    }
    false
}
/// Symbols of the Rust runtime, the standard library and the platform start-up code.
const RUST_LIBRARY: [&str; 17] = [
    "std::",
    "core::",
    "alloc::",
    "<std::",
    "<core::",
    "<alloc::",
    "test::",
    "<test::",
    "rust_begin_unwind",
    "__rust",
    "__libc_start",
    "_start",
    "__scrt_common_main",
    "mainCRTStartup",
    "__tmainCRTStartup",
    "BaseThreadInitThunk",
    "RtlUserThreadStart",
];

pub(crate) fn transform(input: &str, format: Format, policy: &Policy) -> Option<(String, usize)> {
    if format == Format::Raw {
        return None;
    }
    match format {
        Format::Json => return Some(json_whitespace(input, policy)),
        Format::Logs => return Some(logs_view(input, policy)),
        Format::GitStatus => return Some(git_status_view(input, policy)),
        Format::GitDiff => return Some(git_view(input, policy, false)),
        Format::GitLog => return Some(git_view(input, policy, true)),
        Format::Trace => return Some(trace_view(input, policy)),
        Format::Tsc | Format::Eslint | Format::Mypy => {
            return Some(diagnostics_view(input, format, policy));
        }
        Format::GoTest => return Some(go_test_view(input, policy)),
        Format::NodeTest => return Some(node_test_view(input, policy)),
        Format::Unittest => return Some(unittest_view(input, policy)),
        Format::CargoTree => return Some(cargo_tree_view(input, policy)),
        Format::NpmLs => return Some(npm_ls_view(input, policy)),
        Format::PnpmLs => return Some(pnpm_ls_view(input, policy)),
        Format::PipList => return Some(pip_list_view(input, policy)),
        Format::PipFreeze => return Some(pip_freeze_view(input, policy)),
        Format::GoList => return Some(go_list_view(input, policy)),
        Format::UvTree => return Some(uv_tree_view(input, policy)),
        Format::GitLsFiles => return Some(git_ls_files_view(input, policy)),
        Format::GitBranch => return Some(git_branch_view(input, policy)),
        Format::GitTag => return Some(git_tag_view(input, policy)),
        Format::GitStashList => return Some(git_stash_list_view(input, policy)),
        Format::GitReflog => return Some(git_reflog_view(input, policy)),
        Format::GitSubmoduleStatus => return Some(git_submodule_status_view(input, policy)),
        Format::GitWorktreeList => return Some(git_worktree_list_view(input, policy)),
        Format::GitRemote => return Some(git_remote_view(input, policy)),
        Format::GitShortlog => return Some(git_shortlog_view(input, policy)),
        Format::GitLsTree => return Some(git_ls_tree_view(input, policy)),
        Format::GitShowRef => return Some(git_show_ref_view(input, policy)),
        Format::GitLsRemote => return Some(git_ls_remote_view(input, policy)),
        Format::Pnpm => return Some(pnpm_view(input, policy)),
        Format::Yarn => return Some(yarn_view(input, policy)),
        Format::Ruff => return Some(ruff_view(input, policy)),
        _ => {}
    }
    if format == Format::Cargo
        && !policy.no_summary
        && let Some((summary, provably_shorter)) = cargo_test_success(input, policy)
    {
        if provably_shorter {
            return Some(summary);
        }
        let view = line_view(input, format, policy);
        if marked_len(&summary) < marked_len(&view) {
            return Some(summary);
        }
        return if view.1 == 0 && view.0.len() == input.len() && view.0 == input {
            None
        } else {
            Some(view)
        };
    }
    let view = line_view(input, format, policy);
    if view.1 == 0 && view.0.len() == input.len() && view.0 == input {
        None
    } else {
        Some(view)
    }
}

/// Length of a view once `compact` has prepended its recovery marker (handles are
/// 32 bytes), so two candidates are compared by what would actually be emitted.
fn marked_len(view: &(String, usize)) -> usize {
    let marker = if view.1 > 0 {
        format!(
            "[nikyu: {} lines omitted; original={}; use nikyu read]\n",
            view.1,
            "0".repeat(32)
        )
        .len()
    } else {
        0
    };
    view.0.len() + marker
}

#[inline]
fn strip_fast(raw: &str, has_cr: bool) -> &str {
    if !has_cr {
        raw.strip_suffix('\n').unwrap_or(raw)
    } else {
        strip(raw)
    }
}

#[inline]
fn is_non_blank_line(raw: &str) -> bool {
    for &b in raw.as_bytes() {
        if !b.is_ascii_whitespace() {
            return b < 0x80 || !strip(raw).trim().is_empty();
        }
    }
    false
}

/// libtest's line of a passing test. A line that is an ignored test whose reason
/// happens to end in `... ok` is not one.
///
/// Equivalent to `CARGO_TEST_OK.is_match(line) && !CARGO_TEST_IGNORED.is_match(line)`
/// without invoking the regex engine on every passing test line.
#[inline]
fn is_test_ok_fast(line: &str, has_cr: bool, has_ignored: bool) -> bool {
    let bytes = line.as_bytes();
    if bytes.len() < 13 || bytes[0] != b't' || bytes[bytes.len() - 1] != b'k' {
        return false;
    }
    let Some(mid) = line
        .strip_prefix("test ")
        .and_then(|s| s.strip_suffix(" ... ok"))
    else {
        return false;
    };
    if mid.is_empty() || (has_cr && mid.contains('\r')) {
        return false;
    }
    // Only check the ignored regex if the input and line even contain " ... ignored".
    !has_ignored || mid.len() < 12 || !mid.contains(" ... ignored") || !is_cargo_test_ignored(line)
}

#[cfg(test)]
fn is_test_ok(line: &str) -> bool {
    is_test_ok_fast(line, true, true)
}

#[inline]
fn looks_like_cargo_progress(line: &str) -> bool {
    let trimmed = line.trim_start_matches(' ');
    trimmed.starts_with("Compiling ") || trimmed.starts_with("Checking ")
}

/// Pure-slice equivalent of `PYTEST_PASS` (`^([^\r\n]+::[^\r\n]+) PASSED(?: +\[ *\d+%\])?$`).
#[inline]
fn parse_pytest_pass_fast(line: &str, has_cr: bool) -> Option<&str> {
    let last = *line.as_bytes().last()?;
    if !matches!(last, b'D' | b']') {
        return None;
    }
    let before_pct = if last == b']' {
        let without_close = &line[..line.len() - 1];
        if let Some(open) = without_close.rfind('[') {
            let inside = &without_close[open + 1..];
            let digits = inside.strip_suffix('%')?.trim_start_matches(' ');
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                let prefix = &without_close[..open];
                let trimmed = prefix.trim_end_matches(' ');
                if trimmed.len() < prefix.len() {
                    trimmed
                } else {
                    line
                }
            } else {
                line
            }
        } else {
            line
        }
    } else {
        line
    };
    let node_id = before_pct.strip_suffix(" PASSED")?;
    if has_cr && line.contains('\r') {
        return None;
    }
    let (left, right) = node_id.split_once("::")?;
    (!left.is_empty() && !right.is_empty()).then_some(node_id)
}

#[cfg(test)]
fn parse_pytest_pass(line: &str) -> Option<&str> {
    parse_pytest_pass_fast(line, true)
}

/// The line at the start of `rest`, including its line break.
fn next_line(rest: &str) -> &str {
    rest.find('\n').map_or(rest, |end| &rest[..=end])
}

#[inline]
fn strip(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &raw[..end]
}

/// Lines and bytes of the run of unprotected lines from byte `pos` (one-based line
/// `line`) that all satisfy `member`, which sees each raw line.
fn run_at(
    input: &str,
    pos: usize,
    line: usize,
    policy: &Policy,
    mut member: impl FnMut(&str) -> bool,
) -> (usize, usize) {
    let has_policy = !policy.keep.is_empty() || !policy.protected.is_empty();
    let (mut lines, mut bytes) = (0, 0);
    for raw in input[pos..].split_inclusive('\n') {
        if (has_policy && policy.protects(line + lines, raw)) || !member(raw) {
            break;
        }
        lines += 1;
        bytes += raw.len();
    }
    (lines, bytes)
}

/// Where the lines before the current one stand in libtest's closing list of failed
/// tests: `failures:`, the indented names, an empty line, then `test result:`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReportTail {
    Other,
    Header,
    Names,
    Blank,
}

impl ReportTail {
    fn next(self, line: &str) -> Self {
        if line == "failures:" {
            return Self::Header;
        }
        match self {
            Self::Header | Self::Names if line.len() > 4 && line.starts_with("    ") => Self::Names,
            Self::Names if line.is_empty() => Self::Blank,
            _ => Self::Other,
        }
    }
}

/// Drops or collapses recognized lines one by one; everything else stays verbatim.
///
/// Walks the input once without an index of its lines: memory stays proportional to
/// the input, not to its line count (16 MiB of one-byte lines would otherwise need
/// 256 MiB of line slices). Look-ahead rescans from the current byte offset.
#[inline]
fn enters_test_protected_section(line: &str) -> bool {
    let bytes = line.as_bytes();
    if bytes.len() < 5 {
        return false;
    }
    if line.contains('F')
        && (line.contains("FAILURES")
            || line.contains("Failed Tests")
            || line.trim_start().starts_with("FAIL "))
    {
        return true;
    }
    if line.contains('R') && line.contains("ERRORS") {
        return true;
    }
    if line.contains('U') && line.contains("Unhandled Errors") {
        return true;
    }
    if line.contains('u')
        && line.contains("summary")
        && (line.contains("warnings summary") || line.contains("short test summary"))
    {
        return true;
    }
    false
}

fn line_view(input: &str, format: Format, policy: &Policy) -> (String, usize) {
    use std::fmt::Write as _;
    let lines = || input.split_inclusive('\n');
    let mut out = String::with_capacity(input.len().min(65536));
    let mut removed = 0;
    let mut protected_section = false;
    let has_policy = !policy.keep.is_empty() || !policy.protected.is_empty();
    let has_cr = input.contains('\r');
    let has_cargo_ignored = format == Format::Cargo && input.contains(" ... ignored");
    let (has_xdist, rerun, mut xdist_passed): (bool, HashSet<&str>, HashMap<&str, usize>) =
        if format == Format::Pytest {
            let has_rerun = input.contains(" RERUN");
            let has_xdist = input.contains("[gw");
            let mut rerun: HashSet<&str> = HashSet::new();
            let mut passed: HashMap<&str, usize> = HashMap::new();
            if has_rerun || has_xdist {
                for raw in lines() {
                    if has_rerun && raw.contains(" RERUN") {
                        let line = strip(raw);
                        if let Some(id) =
                            parse_pytest_rerun(line).or_else(|| parse_xdist_status(line, "RERUN"))
                        {
                            rerun.insert(id);
                        }
                    } else if has_xdist && raw.starts_with("[gw") && raw.contains("] PASSED ") {
                        let line = strip(raw);
                        if let Some(id) = parse_xdist_status(line, "PASSED") {
                            *passed.entry(id).or_default() += 1;
                        }
                    }
                }
                if !rerun.is_empty() {
                    passed.retain(|id, _| !rerun.contains(id));
                }
            }
            (has_xdist, rerun, passed)
        } else {
            (false, HashSet::new(), HashMap::new())
        };
    let is_test_runner = matches!(format, Format::Pytest | Format::Vitest);
    let mut pip_metadata: HashSet<&str> = HashSet::new();
    let mut dotnet_seen: HashSet<&str> = HashSet::new();
    let mut dotnet_summary = false;

    let mut tail = ReportTail::Other;
    let mut copy_start: Option<usize> = None;
    let mut copy_end = 0usize;
    let (mut pos, mut i) = (0, 0);
    while pos < input.len() {
        let raw = next_line(&input[pos..]);
        let line = strip_fast(raw, has_cr);
        let protected = has_policy && policy.protects(i + 1, raw);
        let before = if format == Format::Cargo {
            let b = tail;
            if tail != ReportTail::Other || line.as_bytes().first() == Some(&b'f') {
                tail = tail.next(line);
            }
            b
        } else {
            ReportTail::Other
        };
        if !protected_section && is_test_runner && enters_test_protected_section(line) {
            // For Pytest and Vitest, protected_section is never exited: the entire tail stays verbatim.
            emit_verbatim(
                &mut out,
                input,
                &mut copy_start,
                &mut copy_end,
                pos,
                input.len(),
            );
            break;
        }
        if !protected_section && format == Format::Cargo && line == "failures:" {
            protected_section = true;
        }
        let eligible = !protected && !protected_section;
        if format == Format::Dotnet {
            if matches!(line, "Build succeeded." | "Build FAILED.") {
                dotnet_summary = true;
            } else if !dotnet_summary && is_dotnet_diagnostic(line) {
                dotnet_seen.insert(line);
            }
        }
        if format == Format::Pip
            && let Some(file) = parse_pip_metadata(line)
        {
            pip_metadata.insert(file);
        }
        let drop_line = eligible
            && match format {
                Format::Pytest => {
                    if let Some(id) = parse_pytest_pass_fast(line, has_cr) {
                        rerun.is_empty() || !rerun.contains(id)
                    } else if has_xdist && line.starts_with("[gw") && line.contains("] PASSED ") {
                        parse_xdist_status(line, "PASSED")
                            .is_some_and(|id| rerun.is_empty() || !rerun.contains(id))
                    } else if !xdist_passed.is_empty()
                        && line.ends_with(' ')
                        && line.contains("::")
                        && parse_xdist_start(line).is_some_and(|id| {
                            match xdist_passed.get_mut(id) {
                                Some(left) if *left > 0 => {
                                    *left -= 1;
                                    true
                                }
                                _ => false,
                            }
                        })
                    {
                        true
                    } else {
                        matches!(line.as_bytes().last(), Some(b'.' | b']'))
                            && line.contains("...")
                            && is_pytest_dots(line)
                    }
                }
                Format::Vitest => is_vitest_pass_fast(line, has_cr),
                Format::Dotnet => {
                    is_dotnet_passed_fast(line, has_cr)
                        || is_dotnet_restore_fast(line, has_cr)
                        || (dotnet_summary && !dotnet_seen.is_empty() && dotnet_seen.contains(line))
                }
                Format::Cargo => is_test_ok_fast(line, has_cr, has_cargo_ignored),
                Format::Bun => is_bun_pass(line),
                Format::Pip => {
                    is_pip_progress(line)
                        || parse_pip_file(line).is_some_and(|file| pip_metadata.contains(file))
                }
                _ => false,
            };
        if drop_line {
            removed += 1;
            pos += raw.len();
            i += 1;
            continue;
        }
        if eligible
            && format == Format::Cargo
            && looks_like_cargo_progress(line)
            && parse_cargo_progress(line).is_some()
        {
            let mut counts = [0usize; 2];
            let (run, bytes) = run_at(
                input,
                pos,
                i + 1,
                policy,
                |next| match parse_cargo_progress(strip(next)) {
                    Some(is_checking) => {
                        counts[usize::from(is_checking)] += 1;
                        true
                    }
                    None => false,
                },
            );
            if run >= 3 {
                flush_copy(&mut out, input, &mut copy_start, copy_end);
                let _ = write!(out, "[nikyu: {run} cargo progress lines collapsed: ");
                let mut wrote_any = false;
                if counts[0] > 0 {
                    let _ = write!(out, "Compiling {}", counts[0]);
                    wrote_any = true;
                }
                if counts[1] > 0 {
                    if wrote_any {
                        out.push_str(", ");
                    }
                    let _ = write!(out, "Checking {}", counts[1]);
                }
                out.push_str("]\n");
                removed += run;
                pos += bytes;
                i += run;
                continue;
            }
        }
        if eligible && format == Format::Npm && is_npm_http_ok(line) {
            let (run, bytes) = if !has_policy {
                let mut run = 1usize;
                let mut end = pos + raw.len();
                while end < input.len() {
                    let next = next_line(&input[end..]);
                    if !is_npm_http_ok(strip(next)) {
                        break;
                    }
                    run += 1;
                    end += next.len();
                }
                (run, end - pos)
            } else {
                run_at(input, pos, i + 1, policy, |next| {
                    is_npm_http_ok(strip(next))
                })
            };
            if run >= 3 {
                flush_copy(&mut out, input, &mut copy_start, copy_end);
                let _ = writeln!(
                    out,
                    "[nikyu: {run} successful npm http requests and cache hits omitted]"
                );
                removed += run;
                pos += bytes;
                i += run;
                continue;
            }
        }
        if eligible
            && let Some((parse, prefix)) = deprecation_style(format)
            && line.starts_with(prefix)
            && parse(line).is_some()
        {
            let (run, bytes, omitted) = group_deprecations_at(
                input,
                pos,
                i + 1,
                policy,
                has_policy,
                parse,
                prefix,
                &mut out,
                &mut copy_start,
                &mut copy_end,
            );
            removed += omitted;
            pos += bytes;
            i += run;
            continue;
        }
        if eligible
            && format == Format::Npm
            && line == NPM_FUND_HINT
            && previous_line(input, pos).is_some_and(is_npm_funding)
        {
            removed += 1;
            pos += raw.len();
            i += 1;
            continue;
        }
        if eligible
            && format == Format::Npm
            && matches!(
                line.as_bytes().first(),
                Some(b'T' | b' ' | b'S' | b'a' | b'R')
            )
            && NPM_AUDIT_ADVICE.contains(&line)
        {
            let (_, bytes) = run_at(input, pos, i + 1, policy, |next| {
                let next = strip(next);
                next.is_empty() || NPM_AUDIT_ADVICE.contains(&next)
            });
            let (mut lines, mut kept, mut offset) = (0, 0, 0);
            for (k, advice) in input[pos..pos + bytes].split_inclusive('\n').enumerate() {
                offset += advice.len();
                if !strip(advice).is_empty() {
                    (lines, kept) = (k + 1, offset);
                }
            }
            removed += lines;
            pos += kept;
            i += lines;
            continue;
        }
        if eligible
            && format == Format::Logs
            && !line.trim().is_empty()
            && input[pos + raw.len()..].starts_with(raw)
        {
            let (run, bytes) = run_at(input, pos, i + 1, policy, |next| next == raw);
            if run >= 3 {
                flush_copy(&mut out, input, &mut copy_start, copy_end);
                push_repeat(&mut out, raw, run);
                removed += run - 1;
                pos += bytes;
                i += run;
                continue;
            }
        }
        emit_verbatim(
            &mut out,
            input,
            &mut copy_start,
            &mut copy_end,
            pos,
            pos + raw.len(),
        );
        if protected_section
            && format == Format::Cargo
            && is_cargo_result_failed(line)
            && before == ReportTail::Blank
        {
            protected_section = false;
        }
        pos += raw.len();
        i += 1;
    }
    flush_copy(&mut out, input, &mut copy_start, copy_end);
    (out, removed)
}
/// One compiler or linter diagnostic split into the part that differs (where it is) and
/// the part that repeats (what it says).
struct Diagnostic<'a> {
    /// Text in front of the location list of a grouped line (ESLint's indent).
    indent: &'a str,
    /// `src/a.ts(3,5)`, `pkg/a.py:3` or `3:5`.
    loc: &'a str,
    /// The message with severity and code; what two diagnostics must share to be grouped.
    message: &'a str,
}

/// Parses one line of `tsc`, `mypy` or ESLint's stylish output. A diagnostic that is
/// followed by a line which belongs to it (an indented continuation of tsc, a `note:`
/// of mypy for the same location) is not returned: it stays as it is.
#[inline]
fn parse_diagnostic<'a>(
    format: Format,
    line: &'a str,
    next: &str,
    check_newlines: bool,
) -> Option<Diagnostic<'a>> {
    match format {
        Format::Tsc => {
            let (loc, message) = parse_tsc_diagnostic_fast(line, check_newlines)?;
            if matches!(next.as_bytes().first(), Some(b' ' | b'\t')) {
                return None;
            }
            Some(Diagnostic {
                indent: "",
                loc,
                message,
            })
        }
        Format::Mypy => {
            let (loc, message) = parse_mypy_diagnostic_fast(line, check_newlines)?;
            if matches!(next.as_bytes().first(), Some(b' ' | b'\t'))
                || next
                    .strip_prefix(loc)
                    .is_some_and(|rest| rest.starts_with(": note:"))
            {
                return None;
            }
            Some(Diagnostic {
                indent: "",
                loc,
                message,
            })
        }
        Format::Eslint => {
            let (indent, loc, message) = parse_eslint_problem_fast(line, check_newlines)?;
            Some(Diagnostic {
                indent,
                loc,
                message,
            })
        }
        _ => None,
    }
}

/// Calls `visit` for every line with its diagnostic and its scope. The scope separates
/// the files of ESLint's report (a non-indented line starts a new one); the other
/// formats have a single scope. Protected lines are never diagnostics.
#[inline]
fn push_usize(out: &mut String, mut n: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    // SAFETY: buf[i..] contains only ASCII digits.
    out.push_str(unsafe { std::str::from_utf8_unchecked(&buf[i..]) });
}

struct FastStrHasher(u64);

impl std::hash::Hasher for FastStrHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let mut h = self.0;
        while bytes.len() >= 8 {
            let word = u64::from_ne_bytes(bytes[..8].try_into().unwrap());
            h = (h.rotate_left(5) ^ word).wrapping_mul(K);
            bytes = &bytes[8..];
        }
        if bytes.len() >= 4 {
            let word = u32::from_ne_bytes(bytes[..4].try_into().unwrap()) as u64;
            h = (h.rotate_left(5) ^ word).wrapping_mul(K);
            bytes = &bytes[4..];
        }
        for &b in bytes {
            h = (h.rotate_left(5) ^ (b as u64)).wrapping_mul(K);
        }
        self.0 = h;
    }
}

#[derive(Clone, Copy)]
struct FastStrBuildHasher(u64);

impl std::hash::BuildHasher for FastStrBuildHasher {
    type Hasher = FastStrHasher;

    #[inline]
    fn build_hasher(&self) -> Self::Hasher {
        FastStrHasher(self.0)
    }
}

fn scan_diagnostics<'a>(
    input: &'a str,
    format: Format,
    policy: &Policy,
    has_cr: bool,
    mut visit: impl FnMut(&'a str, Option<(usize, Diagnostic<'a>)>),
) {
    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let is_eslint = format == Format::Eslint;
    let mut scope = 0usize;
    let mut lines = input.split_inclusive('\n');
    let mut current = lines.next();
    let mut line_no = 1usize;
    while let Some(raw) = current {
        let next_raw = lines.next();
        let line = if has_cr {
            strip(raw)
        } else {
            raw.strip_suffix('\n').unwrap_or(raw)
        };
        if is_eslint && line.as_bytes().first() != Some(&b' ') {
            scope += 1;
        }
        let next = next_raw.unwrap_or("");
        let found = if has_policy && policy.protects(line_no, raw) {
            None
        } else {
            parse_diagnostic(format, line, next, has_cr)
        };
        visit(raw, found.map(|d| (scope, d)));
        current = next_raw;
        line_no += 1;
    }
}

/// One deduplication group of identical diagnostic messages within a scope.
/// Stores the first two locations inline so 1x and 2x diagnostics allocate zero heap memory.
struct DiagGroup<'a> {
    message: &'a str,
    indent: &'a str,
    loc0: &'a str,
    loc1: Option<&'a str>,
    extra: Vec<&'a str>,
}

impl<'a> DiagGroup<'a> {
    #[inline]
    fn count(&self) -> usize {
        if self.loc1.is_none() {
            1
        } else {
            2 + self.extra.len()
        }
    }

    #[inline]
    fn push_loc(&mut self, loc: &'a str) -> usize {
        if self.loc1.is_none() {
            self.loc1 = Some(loc);
            2
        } else {
            self.extra.push(loc);
            2 + self.extra.len()
        }
    }
}

/// Byte span of a parsed diagnostic line in `input`. Non-diagnostic lines are not
/// stored at all so memory stays proportional to actual diagnostics (0 extra bytes
/// on plain/non-diagnostic input).
struct DiagSpan {
    start: usize,
    end: usize,
    group: usize,
    is_first: bool,
}

/// `tsc`, `mypy` and ESLint repeat the same message for many places (ESLint per file).
/// The first occurrence of a message that appears at least three times becomes one line
/// that names every location exactly as it was printed; the later occurrences are
/// omitted. Everything else, a diagnostic with a continuation or note included, stays
/// as it was, in its place. Locations keep their order. The line order between
/// different messages changes only by the omitted lines.
///
/// - tsc: `error TS7006: message [3x: src/a.ts(6,27); src/b.ts(6,30); src/c.ts(2,9)]`
/// - mypy: `error: message  [code] [3x: a.py:1; b.py:1; c.py:1]`
/// - ESLint: `  5:3, 9:3, 12:3  warning  message  rule [3x]`
fn diagnostics_view(input: &str, format: Format, policy: &Policy) -> (String, usize) {
    let has_cr = input.contains('\r');
    let base = input.as_ptr() as usize;
    let seed = (base as u64) ^ (input.len() as u64).rotate_left(32);
    // ESLint scopes are strictly monotonic per file header, so clearing `index` on scope
    // change keeps the hash table small and L1-hot instead of growing across the whole file.
    let mut index: HashMap<&str, usize, FastStrBuildHasher> =
        HashMap::with_hasher(FastStrBuildHasher(seed));
    let mut active_scope = usize::MAX;
    let mut groups: Vec<DiagGroup<'_>> = Vec::new();
    let mut spans: Vec<DiagSpan> = Vec::new();
    let mut any_grouped = false;

    scan_diagnostics(input, format, policy, has_cr, |raw, found| {
        let Some((scope, d)) = found else {
            return;
        };
        if scope != active_scope {
            index.clear();
            active_scope = scope;
        }
        let start = raw.as_ptr() as usize - base;
        let end = start + raw.len();
        if let Some(&group_idx) = index.get(d.message) {
            let count = groups[group_idx].push_loc(d.loc);
            if count == 3 {
                any_grouped = true;
            }
            spans.push(DiagSpan {
                start,
                end,
                group: group_idx,
                is_first: false,
            });
        } else {
            let group_idx = groups.len();
            index.insert(d.message, group_idx);
            groups.push(DiagGroup {
                message: d.message,
                indent: d.indent,
                loc0: d.loc,
                loc1: None,
                extra: Vec::new(),
            });
            spans.push(DiagSpan {
                start,
                end,
                group: group_idx,
                is_first: true,
            });
        }
    });

    if !any_grouped {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(512 * 1024));
    let mut removed = 0;
    let mut cursor = 0;
    for span in spans {
        let g = &groups[span.group];
        let count = g.count();
        if count < 3 {
            continue;
        }
        if cursor < span.start {
            out.push_str(&input[cursor..span.start]);
        }
        let raw = &input[span.start..span.end];
        cursor = span.end;
        if !span.is_first {
            removed += 1;
            continue;
        }
        match format {
            Format::Eslint => {
                out.push_str(g.indent);
                out.push_str(g.loc0);
                if let Some(loc1) = g.loc1 {
                    out.push_str(", ");
                    out.push_str(loc1);
                }
                for loc in &g.extra {
                    out.push_str(", ");
                    out.push_str(loc);
                }
                out.push_str("  ");
                out.push_str(g.message);
                out.push_str(" [");
                push_usize(&mut out, count);
                out.push_str("x]");
            }
            _ => {
                out.push_str(g.message);
                out.push_str(" [");
                push_usize(&mut out, count);
                out.push_str("x: ");
                out.push_str(g.loc0);
                if let Some(loc1) = g.loc1 {
                    out.push_str("; ");
                    out.push_str(loc1);
                }
                for loc in &g.extra {
                    out.push_str("; ");
                    out.push_str(loc);
                }
                out.push(']');
            }
        }
        if has_cr {
            out.push_str(&raw[strip(raw).len()..]);
            if !raw.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push('\n');
        }
    }
    if cursor < input.len() {
        out.push_str(&input[cursor..]);
    }
    (out, removed)
}

/// The line before byte `pos`, without its line break.
fn previous_line(input: &str, pos: usize) -> Option<&str> {
    let before = input[..pos].strip_suffix('\n')?;
    Some(strip(before.rsplit('\n').next()?))
}

/// One deprecation message with the package versions it applies to.
struct Deprecation<'a> {
    message: &'a str,
    /// The first line of the message, kept when it stands alone.
    first: &'a str,
    /// Each package spec with the number of times it was reported.
    specs: Vec<(&'a str, usize)>,
}

type DeprecationParser = fn(&str) -> Option<(&str, &str)>;

/// The deprecation warning parser of npm or yarn and the text in front of its package
/// specs. Each parser returns `(spec, message)`.
fn deprecation_style(format: Format) -> Option<(DeprecationParser, &'static str)> {
    match format {
        Format::Npm => Some((parse_npm_deprecated, "npm warn deprecated ")),
        Format::Yarn => Some((parse_yarn_deprecated, "warning ")),
        _ => None,
    }
}

/// Single-pass deprecation run grouper that parses each line once and writes grouped
/// output directly into `out` without intermediate `String` or `Vec<String>` allocations.
#[allow(clippy::too_many_arguments)]
fn group_deprecations_at(
    input: &str,
    pos: usize,
    start_line: usize,
    policy: &Policy,
    has_policy: bool,
    parse: DeprecationParser,
    prefix: &str,
    out: &mut String,
    copy_start: &mut Option<usize>,
    copy_end: &mut usize,
) -> (usize, usize, usize) {
    use std::fmt::Write as _;
    let mut groups: Vec<Deprecation> = Vec::new();
    let mut by_message: HashMap<&str, usize> = HashMap::new();
    let mut by_spec: HashMap<(usize, &str), usize> = HashMap::new();
    let mut run_lines = 0usize;
    let mut end = pos;
    while end < input.len() {
        let raw = next_line(&input[end..]);
        if has_policy && policy.protects(start_line + run_lines, raw) {
            break;
        }
        let Some((spec, message)) = parse(strip(raw)) else {
            break;
        };
        let group = *by_message.entry(message).or_insert_with(|| {
            groups.push(Deprecation {
                message,
                first: raw,
                specs: Vec::new(),
            });
            groups.len() - 1
        });
        let specs = &mut groups[group].specs;
        let slot = *by_spec.entry((group, spec)).or_insert_with(|| {
            specs.push((spec, 0));
            specs.len() - 1
        });
        specs[slot].1 += 1;
        run_lines += 1;
        end += raw.len();
    }
    let bytes = end - pos;
    if groups.len() == run_lines {
        emit_verbatim(out, input, copy_start, copy_end, pos, end);
        return (run_lines, bytes, 0);
    }
    flush_copy(out, input, copy_start, *copy_end);
    for group in &groups {
        if group.specs.len() == 1 && group.specs[0].1 == 1 {
            out.push_str(group.first);
            continue;
        }
        out.push_str(prefix);
        for (idx, &(spec, count)) in group.specs.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            out.push_str(spec);
            if count > 1 {
                let _ = write!(out, " ({count}x)");
            }
        }
        out.push_str(": ");
        out.push_str(group.message);
        out.push_str(if group.first.ends_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        });
    }
    (run_lines, bytes, run_lines - groups.len())
}
/// Reverse-scan for the byte offset of the last `Progress: resolved ...` line in pnpm output.
fn find_last_pnpm_progress(input: &str) -> Option<usize> {
    let mut search_end = input.len();
    while let Some(idx) = input[..search_end].rfind("Progress: resolved ") {
        if idx == 0 || input.as_bytes()[idx - 1] == b'\n' {
            let raw = next_line(&input[idx..]);
            if is_pnpm_progress(strip(raw)) {
                return Some(idx);
            }
        }
        search_end = idx;
    }
    None
}

fn yarn_view(input: &str, policy: &Policy) -> (String, usize) {
    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len());
    let mut copy_start: Option<usize> = None;
    let mut copy_end = 0usize;
    let mut removed = 0usize;
    let (mut pos, mut i) = (0usize, 0usize);
    while pos < input.len() {
        let raw = next_line(&input[pos..]);
        let protected = has_policy && policy.protects(i + 1, raw);
        if !protected && raw.starts_with("warning ") && parse_yarn_deprecated(strip(raw)).is_some()
        {
            let (run, bytes, omitted) = group_deprecations_at(
                input,
                pos,
                i + 1,
                policy,
                has_policy,
                parse_yarn_deprecated,
                "warning ",
                &mut out,
                &mut copy_start,
                &mut copy_end,
            );
            removed += omitted;
            pos += bytes;
            i += run;
            continue;
        }
        emit_verbatim(
            &mut out,
            input,
            &mut copy_start,
            &mut copy_end,
            pos,
            pos + raw.len(),
        );
        pos += raw.len();
        i += 1;
    }
    flush_copy(&mut out, input, &mut copy_start, copy_end);
    (out, removed)
}

fn pnpm_view(input: &str, policy: &Policy) -> (String, usize) {
    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let last_progress = find_last_pnpm_progress(input);
    let mut out = String::with_capacity(input.len());
    let mut copy_start: Option<usize> = None;
    let mut copy_end = 0usize;
    let mut removed = 0usize;
    let (mut pos, mut i) = (0usize, 0usize);
    while pos < input.len() {
        let raw = next_line(&input[pos..]);
        let line = strip(raw);
        let protected = has_policy && policy.protects(i + 1, raw);
        if !protected
            && ((last_progress != Some(pos) && is_pnpm_progress(line)) || is_pnpm_bar(line))
        {
            removed += 1;
        } else {
            emit_verbatim(
                &mut out,
                input,
                &mut copy_start,
                &mut copy_end,
                pos,
                pos + raw.len(),
            );
        }
        pos += raw.len();
        i += 1;
    }
    flush_copy(&mut out, input, &mut copy_start, copy_end);
    (out, removed)
}

#[inline]
fn has_non_whitespace(raw: &str) -> bool {
    for &b in raw.as_bytes() {
        if b < 0x80 {
            if !b.is_ascii_whitespace() {
                return true;
            }
        } else {
            return !strip(raw).trim().is_empty();
        }
    }
    false
}

fn ruff_view(input: &str, policy: &Policy) -> (String, usize) {
    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::new();
    let mut last_flushed = 0usize;
    let mut removed = 0usize;
    let (mut pos, mut i) = (0usize, 0usize);
    while pos < input.len() {
        let raw = next_line(&input[pos..]);
        let next_pos = pos + raw.len();
        if input[next_pos..].starts_with(raw)
            && !(has_policy && policy.protects(i + 1, raw))
            && has_non_whitespace(raw)
        {
            let (run, bytes) = if !has_policy {
                let mut run = 2usize;
                let mut end = next_pos + raw.len();
                while input[end..].starts_with(raw) {
                    run += 1;
                    end += raw.len();
                }
                (run, end - pos)
            } else {
                run_at(input, pos, i + 1, policy, |next| next == raw)
            };
            if run >= 3 {
                if removed == 0 {
                    out.reserve(input.len().min(65536));
                }
                if last_flushed < pos {
                    out.push_str(&input[last_flushed..pos]);
                }
                push_repeat(&mut out, raw, run);
                removed += run - 1;
                pos += bytes;
                last_flushed = pos;
                i += run;
                continue;
            }
        }
        pos = next_pos;
        i += 1;
    }
    if removed == 0 {
        return (input.to_owned(), 0);
    }
    if last_flushed < input.len() {
        out.push_str(&input[last_flushed..]);
    }
    (out, removed)
}

/// One occurrence of a line repeated `run` times, then the count of the others.
#[inline]
fn push_repeat(out: &mut String, raw: &str, run: usize) {
    out.push_str(raw);
    if !raw.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("[nikyu: previous line repeated ");
    push_usize(out, run - 1);
    out.push_str(" more times]\n");
}

/// One libtest block between its `running N tests` line and its `test result:` line.
struct TestBlock {
    expected: usize,
    passed: usize,
    ignored: usize,
    ignored_lines: String,
}

/// Summary view of a `cargo test` run in which every test binary passed.
///
/// Kept: the totals, each `Finished` line, every ignored test line (name and reason)
/// and the `test result:` line of each binary that ran tests, so counts and durations
/// stay exact. Omitted: passing-test lines, `running N tests` lines, `Running` and
/// `Doc-tests` lines, progress lines and binaries that ran nothing (counted).
///
/// Kept lines are appended exactly as they were, an unterminated last line included.
///
/// Every non-blank line must be recognized and every count must add up (a block's
/// `ok` and `ignored` lines against its result line, and its `running` line against
/// both). Anything else returns `None` so the line-based view applies instead: a
/// failure, a warning, captured output, a truncated run or a protected line.
/// Returns the view and the number of omitted lines.
fn cargo_test_success(input: &str, policy: &Policy) -> Option<((String, usize), bool)> {
    if !input.contains("test result: ok.") {
        return None;
    }
    let has_cr = input.contains('\r');
    let has_ignored = input.contains(" ... ignored");
    let mut kept = String::new();
    let mut kept_lines = 0;
    let mut block: Option<TestBlock> = None;
    // passed, ignored, measured, filtered out
    let mut totals = [0usize; 4];
    // test binaries in total, and those that executed at least one passing test
    let (mut ran, mut executed) = (0usize, 0usize);
    // a test target announced by cargo whose `running N tests` line has not arrived yet
    let mut pending = false;
    let has_policy = !policy.keep.is_empty() || !policy.protected.is_empty();
    let mut total_lines = 0;
    let mut extra_dropped_bytes = 0usize;
    for (i, raw) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        if has_policy && policy.protects(i + 1, raw) {
            return None;
        }
        let line = strip_fast(raw, has_cr);
        if line.is_empty() || !is_non_blank_line(line) {
            extra_dropped_bytes += raw.len();
            continue;
        }
        if is_test_ok_fast(line, has_cr, has_ignored) {
            block.as_mut()?.passed += 1;
        } else if looks_like_cargo_progress(line) && parse_cargo_progress(line).is_some() {
            continue;
        } else if is_cargo_finished(line) {
            kept.push_str(raw);
            kept_lines += 1;
        } else if is_cargo_test_target(line) {
            if block.is_some() || pending {
                return None;
            }
            extra_dropped_bytes += raw.len();
            pending = true;
        } else if let Some(expected) = parse_cargo_running_tests(line) {
            if block.is_some() {
                return None;
            }
            extra_dropped_bytes += raw.len();
            pending = false;
            block = Some(TestBlock {
                expected,
                passed: 0,
                ignored: 0,
                ignored_lines: String::new(),
            });
        } else if is_cargo_test_ignored(line) {
            let open = block.as_mut()?;
            open.ignored += 1;
            open.ignored_lines.push_str(raw);
            kept_lines += 1;
        } else {
            let counts = parse_cargo_result_ok(line)?;
            let open = block.take()?;
            let (passed, ignored, measured) = (counts[0], counts[1], counts[2]);
            if measured != 0
                || (open.passed, open.ignored) != (passed, ignored)
                || open.expected != passed.checked_add(ignored)?
            {
                return None;
            }
            ran += 1;
            executed += usize::from(passed > 0);
            if counts.iter().any(|&n| n != 0) {
                kept.push_str(&open.ignored_lines);
                kept.push_str(raw);
                kept_lines += 1;
            } else {
                extra_dropped_bytes += raw.len();
            }
            for (total, n) in totals.iter_mut().zip(&counts) {
                *total = total.checked_add(*n)?;
            }
        }
    }
    let omitted = total_lines - kept_lines;
    let [passed, ignored, measured, filtered] = totals;
    if block.is_some() || pending || ran == 0 || omitted == 0 || passed == 0 {
        return None;
    }
    let head = format!(
        "cargo test: all passed: {passed} passed, 0 failed, {ignored} ignored, {measured} measured, {filtered} filtered out; {executed} of {ran} test binaries ran tests\n"
    );
    let provably_shorter = extra_dropped_bytes > head.len() + 32;
    Some(((head + &kept, omitted), provably_shorter))
}

/// Unchanged lines of a hunk waiting for the next changed line or the hunk's end.
#[derive(Default)]
struct ContextRun {
    start: usize,
    first_end: usize,
    last_start: usize,
    end: usize,
    lines: usize,
    protected: bool,
}

impl ContextRun {
    fn push(&mut self, start: usize, len: usize, protected: bool) {
        if self.lines == 0 {
            self.start = start;
            self.first_end = start + len;
        }
        self.last_start = start;
        self.end = start + len;
        self.lines += 1;
        self.protected |= protected;
    }

    /// Emits the run, keeping one unchanged line next to each changed line. A gap
    /// between two changes keeps a counted marker, so changes never look adjacent;
    /// gaps of fewer than two lines are kept as they are. Returns the omitted lines.
    fn flush(
        &mut self,
        out: &mut String,
        input: &str,
        after_change: bool,
        before_change: bool,
    ) -> usize {
        let run = std::mem::take(self);
        if run.lines == 0 {
            return 0;
        }
        let kept = usize::from(after_change) + usize::from(before_change);
        let omitted = run.lines.saturating_sub(kept);
        let middle = after_change && before_change;
        if run.protected || kept == 0 || omitted == 0 || (middle && omitted < 2) {
            out.push_str(&input[run.start..run.end]);
            return 0;
        }
        if after_change {
            out.push_str(&input[run.start..run.first_end]);
        }
        if middle {
            use std::fmt::Write as _;
            let _ = writeln!(out, "[nikyu: {omitted} unchanged lines]");
        }
        if before_change {
            out.push_str(&input[run.last_start..run.end]);
        }
        omitted
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GitState {
    /// Not inside the diff of a file (commit headers, messages, unknown text).
    Outside,
    /// After `diff --git`, before the first hunk: `index`, `---` and `+++` lines.
    Header,
    /// Between the hunks of one file.
    Body,
    /// Inside a hunk, with the old and new line counts still expected.
    Hunk { old: usize, new: usize },
}

/// `git diff` (and the patches of `git log -p` or `git show`): keeps every
/// `diff --git` line, every extended header except `index`, every hunk header,
/// every changed line and one unchanged line next to each change. Omitted: `index`
/// lines, `---`/`+++` lines that only repeat the paths of their `diff --git`
/// line, and unchanged lines further away from a change (a gap between two changes
/// becomes a counted marker). Hunks are tracked by their line counts, so a changed
/// line that looks like a header is never mistaken for one. A hunk line that does
/// not fit its counts, or a hunk cut off before its last line, leaves the whole
/// input unchanged.
///
/// With `log`, every standard `git log` commit header (`commit`, optional
/// `Merge:`, `Author:`, `Date:` and the empty line) becomes one line with the
/// first 12 digits of the hash, the refs, the merge parents, author and date, and
/// the message loses its four-space indentation. Other layouts stay unchanged.
#[inline]
fn flush_copy(out: &mut String, input: &str, copy_start: &mut Option<usize>, copy_end: usize) {
    if let Some(s) = copy_start.take() {
        out.push_str(&input[s..copy_end]);
    }
}

#[inline]
fn emit_verbatim(
    out: &mut String,
    input: &str,
    copy_start: &mut Option<usize>,
    copy_end: &mut usize,
    start: usize,
    end: usize,
) {
    if let Some(s) = *copy_start {
        if *copy_end == start {
            *copy_end = end;
        } else {
            out.push_str(&input[s..*copy_end]);
            *copy_start = Some(start);
            *copy_end = end;
        }
    } else {
        *copy_start = Some(start);
        *copy_end = end;
    }
}

fn git_status_view(input: &str, policy: &Policy) -> (String, usize) {
    if !input.starts_with("On branch ") && !input.starts_with("HEAD detached ") {
        return (input.to_owned(), 0);
    }
    let has_policy = !policy.keep.is_empty() || !policy.protected.is_empty();
    if !has_policy {
        const NEEDLE: &str = "\n  (use \"git ";
        let bytes = input.as_bytes();
        let mut cursor = 0usize;
        let mut emit_from = 0usize;
        let mut removed = 0usize;
        let mut out = String::new();
        while let Some(rel) = input[cursor..].find(NEEDLE) {
            let line_start = cursor + rel + 1;
            let line_end = match bytes[line_start..].iter().position(|&b| b == b'\n') {
                Some(off) => line_start + off + 1,
                None => input.len(),
            };
            let body = strip_crlf_bytes(&bytes[line_start..line_end]);
            if body.ends_with(b")") {
                if removed == 0 {
                    out.reserve(input.len());
                }
                out.push_str(&input[emit_from..line_start]);
                emit_from = line_end;
                removed += 1;
            }
            cursor = line_end.saturating_sub(1);
            if line_end >= input.len() {
                break;
            }
        }
        if removed == 0 {
            return (input.to_owned(), 0);
        }
        out.push_str(&input[emit_from..]);
        return (out, removed);
    }

    let mut out = String::with_capacity(input.len());
    let mut removed = 0usize;
    let mut copy_start: Option<usize> = None;
    let mut copy_end = 0usize;
    let mut pos = 0usize;
    for (idx, raw) in input.split_inclusive('\n').enumerate() {
        let end = pos + raw.len();
        let body = strip_crlf_bytes(raw.as_bytes());
        if body.starts_with(b"  (use \"git ")
            && body.ends_with(b")")
            && !policy.protects(idx + 1, raw)
        {
            removed += 1;
        } else {
            emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, pos, end);
        }
        pos = end;
    }
    if removed == 0 {
        return (input.to_owned(), 0);
    }
    flush_copy(&mut out, input, &mut copy_start, copy_end);
    (out, removed)
}

fn git_view(input: &str, policy: &Policy, log: bool) -> (String, usize) {
    let mut out = String::with_capacity(input.len());
    let mut removed = 0;
    let mut state = GitState::Outside;
    let mut diff_line = "";
    // A `---` line held back as (start, end) byte offsets until the next line
    // shows whether it repeats the paths.
    let mut minus: Option<(usize, usize)> = None;
    let mut context = ContextRun::default();
    let mut after_change = false;
    let mut message = false;
    let has_policy = !policy.keep.is_empty() || !policy.protected.is_empty();
    let mut copy_start: Option<usize> = None;
    let mut copy_end = 0usize;
    let (mut pos, mut i) = (0, 0);
    while pos < input.len() {
        if let GitState::Hunk { mut old, mut new } = state {
            while pos < input.len() {
                let start = pos;
                let raw = next_line(&input[pos..]);
                let raw_bytes = raw.as_bytes();
                let protected = has_policy && policy.protects(i + 1, raw);
                pos += raw.len();
                i += 1;
                match raw_bytes.first().copied() {
                    Some(b' ' | b'\n') | None => {
                        if old == 0 || new == 0 {
                            return (input.to_owned(), 0);
                        }
                        old -= 1;
                        new -= 1;
                        context.push(start, raw.len(), protected);
                    }
                    Some(b'\r') if raw_bytes == b"\r\n" || raw_bytes == b"\r" => {
                        if old == 0 || new == 0 {
                            return (input.to_owned(), 0);
                        }
                        old -= 1;
                        new -= 1;
                        context.push(start, raw.len(), protected);
                    }
                    Some(marker @ (b'-' | b'+')) => {
                        let left = if marker == b'-' { &mut old } else { &mut new };
                        if *left == 0 {
                            return (input.to_owned(), 0);
                        }
                        *left -= 1;
                        if context.lines > 0 {
                            flush_copy(&mut out, input, &mut copy_start, copy_end);
                            removed += context.flush(&mut out, input, after_change, true);
                        }
                        after_change = true;
                        emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, start, pos);
                    }
                    Some(b'\\') => {
                        if context.lines > 0 {
                            flush_copy(&mut out, input, &mut copy_start, copy_end);
                            removed += context.flush(&mut out, input, after_change, true);
                        }
                        emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, start, pos);
                    }
                    _ => return (input.to_owned(), 0),
                }
                if old == 0 && new == 0 {
                    if context.lines > 0 {
                        flush_copy(&mut out, input, &mut copy_start, copy_end);
                        removed += context.flush(&mut out, input, after_change, false);
                    }
                    state = GitState::Body;
                    break;
                }
            }
            if state != GitState::Body {
                state = GitState::Hunk { old, new };
            }
            continue;
        }
        let start = pos;
        let raw = next_line(&input[pos..]);
        let line = strip(raw);
        let protected = has_policy && policy.protects(i + 1, raw);
        pos += raw.len();
        i += 1;
        let held = minus.take();
        if line.starts_with("diff --git ") {
            if let Some((hs, he)) = held {
                emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, hs, he);
            }
            state = GitState::Header;
            diff_line = line;
            message = false;
            emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, start, pos);
            continue;
        }
        if line.starts_with("diff --cc ") || line.starts_with("diff --combined ") {
            if let Some((hs, he)) = held {
                emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, hs, he);
            }
            state = GitState::Outside;
            emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, start, pos);
            continue;
        }
        if state != GitState::Outside
            && line.starts_with("@@ -")
            && let Some((old, new)) = parse_git_hunk(line)
        {
            if let Some((hs, he)) = held {
                emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, hs, he);
            }
            let (Some(old), Some(new)) = (old, new) else {
                return (input.to_owned(), 0);
            };
            state = if old == 0 && new == 0 {
                GitState::Body
            } else {
                GitState::Hunk { old, new }
            };
            after_change = false;
            emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, start, pos);
            continue;
        }
        if state == GitState::Header && !protected {
            if held.is_none() && is_git_index(line) {
                removed += 1;
                continue;
            }
            if held.is_none() && line.starts_with("--- ") {
                minus = Some((start, pos));
                continue;
            }
            if let (Some((hs, he)), Some(new)) = (held, line.strip_prefix("+++ ")) {
                let old = &strip(&input[hs..he])[4..];
                if let Some(paths) = diff_line.strip_prefix("diff --git ")
                    && let Some(after_old) = paths.strip_prefix(old)
                    && after_old.strip_prefix(' ') == Some(new)
                {
                    removed += 2;
                    continue;
                }
            }
        }
        if let Some((hs, he)) = held {
            emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, hs, he);
        }
        if log
            && !protected
            && line.starts_with("commit ")
            && let Some((lines, bytes)) = parse_and_write_commit_header(
                &mut out,
                input,
                start,
                i,
                policy,
                has_policy,
                &mut copy_start,
                copy_end,
            )
        {
            removed += lines - 1;
            pos = start + bytes;
            i += lines - 1;
            state = GitState::Outside;
            message = true;
            continue;
        }
        if message && !protected && (line.is_empty() || line.starts_with("    ")) {
            let emit_start = if raw.starts_with("    ") {
                start + 4
            } else {
                start
            };
            emit_verbatim(
                &mut out,
                input,
                &mut copy_start,
                &mut copy_end,
                emit_start,
                pos,
            );
            continue;
        }
        message = false;
        emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, start, pos);
    }
    // A hunk still waiting for lines was cut off, so its counts do not fit either.
    if let GitState::Hunk { .. } = state {
        return (input.to_owned(), 0);
    }
    if let Some((hs, he)) = minus {
        emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, hs, he);
    }
    flush_copy(&mut out, input, &mut copy_start, copy_end);
    (out, removed)
}

/// Parse a standard `git log` commit header at byte `start` (one-based line `line`)
/// and write it directly into `out` with zero intermediate allocations. Returns
/// `Some((line_count, byte_len))` on match, or `None` for any other layout.
#[allow(clippy::too_many_arguments)]
fn parse_and_write_commit_header(
    out: &mut String,
    input: &str,
    start: usize,
    line: usize,
    policy: &Policy,
    has_policy: bool,
    copy_start: &mut Option<usize>,
    copy_end: usize,
) -> Option<(usize, usize)> {
    let first = next_line(&input[start..]);
    let (hash, refs) = parse_git_commit(strip(first))?;
    let mut c = start + first.len();
    let mut count = 1usize;
    let mut next_prefixed = |prefix: &str| -> Option<&str> {
        if c >= input.len() {
            return None;
        }
        let raw = next_line(&input[c..]);
        let text = strip(raw).strip_prefix(prefix)?;
        if has_policy && policy.protects(line + count, raw) {
            return None;
        }
        c += raw.len();
        count += 1;
        Some(text)
    };
    let parents = next_prefixed("Merge: ");
    let author = next_prefixed("Author: ")?;
    let date = next_prefixed("Date:   ")?;
    next_prefixed("")?.is_empty().then_some(())?;

    flush_copy(out, input, copy_start, copy_end);
    out.push_str("commit ");
    out.push_str(&hash[..12]);
    out.push_str(refs);
    if let Some(parents) = parents {
        out.push_str(" | Merge: ");
        out.push_str(parents);
    }
    out.push_str(" | ");
    out.push_str(author);
    out.push_str(" | ");
    out.push_str(date);
    out.push('\n');
    Some((count, c - start))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Python,
    Node,
    Jvm,
    DotNet,
    Rust,
}

/// The family of a frame line that belongs to a runtime or a third-party library.
/// `rest` starts at the frame line; a Rust frame is also recognized by the
/// `at` line after it (the toolchain's sources or a registry crate).
fn library_frame(rest: &str) -> Option<Family> {
    if rest.is_empty() {
        return None;
    }
    let raw = next_line(rest);
    let line = strip(raw);
    if let Some(path) = parse_py_frame(line) {
        return is_py_library(path).then_some(Family::Python);
    }
    if let Some(symbol) = parse_rust_frame(line) {
        let runtime = RUST_LIBRARY.iter().any(|prefix| symbol.starts_with(prefix)) || {
            let after = &rest[raw.len()..];
            !after.is_empty() && {
                let at = strip(next_line(after));
                is_rust_at(at) && is_rust_library_path(at)
            }
        };
        return runtime.then_some(Family::Rust);
    }
    let after_at = strip_leading_ws(line)?.strip_prefix("at ")?;
    if is_node_library_after_at(after_at) {
        Some(Family::Node)
    } else if is_jvm_library_after_at(after_at) {
        Some(Family::Jvm)
    } else if is_dotnet_library_after_at(after_at) {
        Some(Family::DotNet)
    } else {
        None
    }
}

/// A line that continues the frame before it: Python's source line (and its caret
/// line), or Rust's `at file:line:column` line.
fn continues_frame(family: Family, line: &str) -> bool {
    match family {
        Family::Python => line.starts_with("    ") && !line.trim().is_empty(),
        Family::Rust => is_rust_at(line),
        _ => false,
    }
}

/// Python 3.11+ marks the failing expression under a source line with `~` and `^`.
fn is_caret_line(line: &str) -> bool {
    let marks = line.trim();
    if marks.is_empty() {
        return false;
    }
    let mut has_caret = false;
    for &b in marks.as_bytes() {
        match b {
            b'^' => has_caret = true,
            b'~' | b' ' => {}
            _ => return false,
        }
    }
    has_caret
}

/// Line count, byte length and protection of the frame starting at byte `pos`.
fn frame_at(
    input: &str,
    pos: usize,
    line: usize,
    family: Family,
    policy: &Policy,
    has_policy: bool,
) -> (usize, usize, bool) {
    if pos >= input.len() {
        return (0, 0, false);
    }
    let first = next_line(&input[pos..]);
    let (mut count, mut bytes) = (1, first.len());
    let mut protected = has_policy && policy.protects(line, first);
    let mut scan = pos + first.len();
    while scan < input.len() {
        let raw = next_line(&input[scan..]);
        if !continues_frame(family, strip(raw)) {
            break;
        }
        if has_policy {
            protected |= policy.protects(line + count, raw);
        }
        count += 1;
        bytes += raw.len();
        scan += raw.len();
    }
    (count, bytes, protected)
}

/// Stack traces of Python, Node.js, the JVM, .NET and Rust. Kept: every exception
/// type and message, every `Caused by`, cause and context line, and every frame of
/// user code. A run of four or more consecutive runtime or library frames of one
/// family (standard library, `site-packages`, `node:internal`, `node_modules`,
/// `java.`, `System.`, Rust's `std::`/`core::`) keeps its first and last frame,
/// where user code calls in and where the error surfaced, around a counted marker.
/// Python's `~~~^^^` caret lines and three or more identical consecutive lines are
/// collapsed as well.
#[inline]
fn strip_line_fast(raw: &str, has_cr: bool) -> &str {
    if !has_cr {
        raw.strip_suffix('\n').unwrap_or(raw)
    } else {
        strip(raw)
    }
}

#[inline]
fn library_frame_parsed(
    line: &str,
    rest_after: &str,
    py_path: Option<&str>,
    has_cr: bool,
) -> Option<Family> {
    if let Some(path) = py_path {
        return is_py_library(path).then_some(Family::Python);
    }
    let first = *line.as_bytes().first()?;
    if first < 0x80 && !matches!(first, b' ' | b'\t' | b'\x0b' | b'\x0c' | b'0'..=b'9') {
        return None;
    }
    if let Some(symbol) = parse_rust_frame(line) {
        let runtime = RUST_LIBRARY.iter().any(|prefix| symbol.starts_with(prefix)) || {
            !rest_after.is_empty() && {
                let at = strip_line_fast(next_line(rest_after), has_cr);
                is_rust_at(at) && is_rust_library_path(at)
            }
        };
        return runtime.then_some(Family::Rust);
    }
    let after_at = strip_leading_ws(line)?.strip_prefix("at ")?;
    if is_node_library_after_at(after_at) {
        Some(Family::Node)
    } else if is_jvm_library_after_at(after_at) {
        Some(Family::Jvm)
    } else if is_dotnet_library_after_at(after_at) {
        Some(Family::DotNet)
    } else {
        None
    }
}

fn trace_view(input: &str, policy: &Policy) -> (String, usize) {
    use std::fmt::Write as _;
    let has_policy = !policy.keep.is_empty() || !policy.protected.is_empty();
    let has_cr = input.as_bytes().contains(&b'\r');
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::new();
    let mut removed = 0;
    let mut copy_start: Option<usize> = None;
    let mut copy_end = 0usize;
    // Inside a Python frame: its `File` line and the indented source lines below it.
    let mut in_py_frame = false;
    let (mut pos, mut i) = (0, 0);
    while pos < len {
        let raw = next_line(&input[pos..]);
        let raw_len = raw.len();
        let next_pos = pos + raw_len;
        let line = strip_line_fast(raw, has_cr);
        let protected = has_policy && policy.protects(i + 1, raw);
        if !protected && in_py_frame && is_caret_line(line) {
            if out.capacity() == 0 {
                out.reserve(len);
            }
            removed += 1;
            pos = next_pos;
            i += 1;
            continue;
        }
        let py_path = parse_py_frame(line);
        in_py_frame = py_path.is_some() || (in_py_frame && line.starts_with("    "));
        if !protected
            && let Some(family) = library_frame_parsed(line, &input[next_pos..], py_path, has_cr)
        {
            // (start, lines, bytes) of the first and the last frame of the run.
            let mut frames = 0;
            let (mut scan, mut at) = (pos, i + 1);
            let mut first = (0, 0, 0);
            let mut last = (0, 0, 0);
            loop {
                let (lines, frame_bytes, held) =
                    frame_at(input, scan, at, family, policy, has_policy);
                if held {
                    break;
                }
                if frames == 0 {
                    first = (scan, lines, frame_bytes);
                }
                last = (scan, lines, frame_bytes);
                frames += 1;
                scan += frame_bytes;
                at += lines;
                if scan >= len || library_frame(&input[scan..]) != Some(family) {
                    break;
                }
            }
            if frames >= 4 {
                if out.capacity() == 0 {
                    out.reserve(len);
                }
                flush_copy(&mut out, input, &mut copy_start, copy_end);
                removed += push_frame(&mut out, input, first);
                let indent = &line[..line.len() - line.trim_start().len()];
                let _ = writeln!(
                    out,
                    "{indent}[nikyu: {} library frames omitted]",
                    frames - 2
                );
                removed += (at - i - 1) - first.1 - last.1;
                removed += push_frame(&mut out, input, last);
                pos = scan;
                i = at - 1;
                in_py_frame = false;
                continue;
            }
        }
        if !protected {
            if !has_policy {
                if next_pos + raw_len * 2 <= len
                    && bytes[next_pos] == bytes[pos]
                    && bytes[next_pos + raw_len] == bytes[pos]
                    && &bytes[next_pos..next_pos + raw_len] == raw.as_bytes()
                    && &bytes[next_pos + raw_len..next_pos + raw_len * 2] == raw.as_bytes()
                    && !line.trim().is_empty()
                {
                    let mut run = 3usize;
                    let mut end = next_pos + raw_len * 2;
                    while end + raw_len <= len
                        && bytes[end] == bytes[pos]
                        && &bytes[end..end + raw_len] == raw.as_bytes()
                    {
                        run += 1;
                        end += raw_len;
                    }
                    if out.capacity() == 0 {
                        out.reserve(len);
                    }
                    flush_copy(&mut out, input, &mut copy_start, copy_end);
                    push_repeat(&mut out, raw, run);
                    removed += run - 1;
                    pos = end;
                    i += run;
                    continue;
                }
            } else if input[next_pos..].starts_with(raw) && !line.trim().is_empty() {
                let (run, run_bytes) = run_at(input, pos, i + 1, policy, |next| next == raw);
                if run >= 3 {
                    if out.capacity() == 0 {
                        out.reserve(len);
                    }
                    flush_copy(&mut out, input, &mut copy_start, copy_end);
                    push_repeat(&mut out, raw, run);
                    removed += run - 1;
                    pos += run_bytes;
                    i += run;
                    continue;
                }
            }
        }
        emit_verbatim(
            &mut out,
            input,
            &mut copy_start,
            &mut copy_end,
            pos,
            next_pos,
        );
        pos = next_pos;
        i += 1;
    }
    if removed == 0 {
        return (input.to_owned(), 0);
    }
    flush_copy(&mut out, input, &mut copy_start, copy_end);
    (out, removed)
}

/// Whether the text of a program's output contains a stack trace that
/// `trace_view` knows: a Python traceback, a Rust panic or backtrace, or three
/// consecutive `at` frame lines (Node.js, the JVM, .NET).
pub(crate) fn looks_like_trace(input: &str) -> bool {
    let mut frames = 0;
    let mut lines = input.split_inclusive('\n').map(strip).peekable();
    while let Some(line) = lines.next() {
        if line == "Traceback (most recent call last):"
            && lines
                .peek()
                .is_some_and(|next| parse_py_frame(next).is_some())
        {
            return true;
        }
        if line == "stack backtrace:"
            || line.starts_with("thread '") && line.contains("' panicked at ")
        {
            return true;
        }
        if is_trace_at(line) {
            frames += 1;
            if frames == 3 {
                return true;
            }
        } else {
            frames = 0;
        }
    }
    false
}

/// Emits one frame without its caret lines; returns how many were left out.
fn push_frame(out: &mut String, input: &str, (start, _, bytes): (usize, usize, usize)) -> usize {
    let slice = &input[start..start + bytes];
    if !slice.as_bytes().contains(&b'^') {
        out.push_str(slice);
        return 0;
    }
    let mut omitted = 0;
    for (k, raw) in slice.split_inclusive('\n').enumerate() {
        if k > 0 && is_caret_line(strip(raw)) {
            omitted += 1;
        } else {
            out.push_str(raw);
        }
    }
    omitted
}

fn logs_view(input: &str, policy: &Policy) -> (String, usize) {
    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out: Option<String> = None;
    let mut copy_start = 0usize;
    let mut removed = 0usize;
    let (mut pos, mut i) = (0usize, 0usize);

    if !has_policy {
        while pos < len {
            let raw = next_line(&input[pos..]);
            let raw_len = raw.len();
            let next_pos = pos + raw_len;

            if next_pos + raw_len * 2 <= len
                && bytes[next_pos] == bytes[pos]
                && bytes[next_pos + raw_len] == bytes[pos]
                && &bytes[next_pos..next_pos + raw_len] == raw.as_bytes()
                && &bytes[next_pos + raw_len..next_pos + raw_len * 2] == raw.as_bytes()
                && !strip(raw).trim().is_empty()
            {
                let mut run = 3usize;
                let mut end = next_pos + raw_len * 2;
                while end + raw_len <= len
                    && bytes[end] == bytes[pos]
                    && &bytes[end..end + raw_len] == raw.as_bytes()
                {
                    run += 1;
                    end += raw_len;
                }
                let buf = out.get_or_insert_with(|| String::with_capacity(len));
                if copy_start < pos {
                    buf.push_str(&input[copy_start..pos]);
                }
                push_repeat(buf, raw, run);
                removed += run - 1;
                pos = end;
                copy_start = pos;
                continue;
            }
            pos = next_pos;
        }
    } else {
        while pos < len {
            let raw = next_line(&input[pos..]);
            let next_pos = pos + raw.len();

            if !policy.protects(i + 1, raw)
                && input[next_pos..].starts_with(raw)
                && !strip(raw).trim().is_empty()
            {
                let (run, run_bytes) = run_at(input, pos, i + 1, policy, |next| next == raw);
                if run >= 3 {
                    let buf = out.get_or_insert_with(|| String::with_capacity(len));
                    if copy_start < pos {
                        buf.push_str(&input[copy_start..pos]);
                    }
                    push_repeat(buf, raw, run);
                    removed += run - 1;
                    pos += run_bytes;
                    copy_start = pos;
                    i += run;
                    continue;
                }
            }
            pos = next_pos;
            i += 1;
        }
    }

    match out {
        None => (input.to_owned(), 0),
        Some(mut buf) => {
            if copy_start < len {
                buf.push_str(&input[copy_start..]);
            }
            (buf, removed)
        }
    }
}

fn json_whitespace(input: &str, policy: &Policy) -> (String, usize) {
    // Validate without converting numbers or round-tripping an object map.
    // Preserve numeric spelling, duplicate keys, key order, and string bytes.
    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    if serde_json::from_str::<serde::de::IgnoredAny>(input).is_err()
        || (has_policy
            && input
                .split_inclusive('\n')
                .enumerate()
                .any(|(i, line)| policy.protects(i + 1, line)))
    {
        return (input.to_owned(), 0);
    }
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::new();
    let mut chunk_start = 0usize;
    let mut removed = 0usize;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b == b'"' {
            i += 1;
            // Jump to the closing quote via stdlib SIMD memchr; only inspect
            // preceding backslashes when the byte before the quote is '\\'.
            while let Some(rel) = input[i..].find('"') {
                let q = i + rel;
                if q > i && bytes[q - 1] == b'\\' {
                    let mut bs = q - 1;
                    while bs > i && bytes[bs - 1] == b'\\' {
                        bs -= 1;
                    }
                    if (q - bs) & 1 == 1 {
                        i = q + 1;
                        continue;
                    }
                }
                i = q + 1;
                break;
            }
        } else if b <= b' ' {
            if out.capacity() == 0 {
                out.reserve(len);
            }
            if chunk_start < i {
                out.push_str(&input[chunk_start..i]);
            }
            while i < len && bytes[i] <= b' ' {
                if bytes[i] == b'\n' {
                    removed += 1;
                }
                i += 1;
            }
            chunk_start = i;
        } else {
            i += 1;
        }
    }
    if out.capacity() == 0 {
        return (input.to_owned(), 0);
    }
    if chunk_start < len {
        out.push_str(&input[chunk_start..len]);
    }
    (out, removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tokenizer;

    const HANDLE: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn json_whitespace_preserves_escaped_quotes_and_backslashes() {
        let input = "{\n  \"a\": \"x\\\"y\",\n  \"b\": \"trail\\\\\",\n  \"c\": \"mix\\\\\\\" z\",\n  \"d\": \"  spaces  \"\n}\n";
        let (out, removed) = json_whitespace(input, &Policy::default());
        assert_eq!(
            out,
            "{\"a\":\"x\\\"y\",\"b\":\"trail\\\\\",\"c\":\"mix\\\\\\\" z\",\"d\":\"  spaces  \"}"
        );
        assert_eq!(removed, 6);
    }

    #[test]
    fn marked_len_is_the_length_compact_emits() {
        let input = "test a ... ok\n".repeat(30) + "done\n";
        let policy = Policy::default();
        let view = transform(&input, Format::Cargo, &policy).unwrap();
        let result = crate::compact(&input, Format::Cargo, Tokenizer::Estimate, HANDLE, &policy);
        assert!(result.report.changed);
        assert_eq!(marked_len(&view), result.content.len());
    }

    /// The summary replaces the line-based view only when it is shorter as emitted,
    /// including the digits of its (larger) omission count in the marker.
    #[test]
    fn the_shorter_emitted_view_wins_over_the_unmarked_one() {
        let policy = Policy::default();
        let mut summary_wins = 0;
        let mut view_wins = 0;
        for blanks in 0..140 {
            for filtered in [0, 9, 10, 99, 100] {
                let input = format!(
                    "    Finished `test` profile [unoptimized + debuginfo] target(s) in 2.50s\n     Running unittests src/lib.rs (target/debug/deps/a-1)\n\nrunning 6 tests\n{}\ntest result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; {filtered} filtered out; finished in 10.00s\n{}",
                    "test t ... ok\n".repeat(6),
                    "\n".repeat(blanks)
                );
                let view = line_view(&input, Format::Cargo, &policy);
                let Some((summary, _)) = cargo_test_success(&input, &policy) else {
                    continue;
                };
                let chosen = transform(&input, Format::Cargo, &policy).unwrap();
                let best = marked_len(&view).min(marked_len(&summary));
                assert_eq!(
                    marked_len(&chosen),
                    best,
                    "{blanks} blanks, {filtered} filtered"
                );
                if marked_len(&summary) < marked_len(&view) {
                    summary_wins += 1;
                } else {
                    view_wins += 1;
                }
            }
        }
        assert!(
            summary_wins > 0 && view_wins > 0,
            "{summary_wins} {view_wins}"
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GoTestOutcome {
    Pass,
    Fail,
    Skip,
}

/// Whether `line` closes a package section in `go test` output.
fn is_go_test_package_summary(line: &str) -> bool {
    line.starts_with("ok  \t")
        || line.starts_with("ok\t")
        || line.starts_with("FAIL\t")
        || line.starts_with("?   \t")
}

/// Parses a `go test -v` lifecycle line (`=== RUN`, `=== PAUSE`, `=== CONT`, `=== NAME`).
/// Returns `(test_name, starts_active_output)`.
fn parse_go_test_event(line: &str) -> Option<(&str, bool)> {
    if let Some(name) = line
        .strip_prefix("=== RUN   ")
        .or_else(|| line.strip_prefix("=== CONT  "))
        .or_else(|| line.strip_prefix("=== NAME  "))
    {
        return (!name.is_empty()).then_some((name, true));
    }
    if let Some(name) = line.strip_prefix("=== PAUSE ") {
        return (!name.is_empty()).then_some((name, false));
    }
    None
}

/// Parses an optionally 4-space-indented `--- PASS:`, `--- FAIL:` or `--- SKIP:` line.
fn parse_go_test_result(line: &str) -> Option<(GoTestOutcome, &str)> {
    let trimmed = line.trim_start_matches(' ');
    if !(line.len() - trimmed.len()).is_multiple_of(4) {
        return None;
    }
    let (outcome, rest) = if let Some(rest) = trimmed.strip_prefix("--- PASS: ") {
        (GoTestOutcome::Pass, rest)
    } else if let Some(rest) = trimmed.strip_prefix("--- FAIL: ") {
        (GoTestOutcome::Fail, rest)
    } else {
        let rest = trimmed.strip_prefix("--- SKIP: ")?;
        (GoTestOutcome::Skip, rest)
    };
    let (name, duration) = rest.rsplit_once(" (")?;
    if name.is_empty() || !duration.ends_with(')') {
        return None;
    }
    Some((outcome, name))
}

/// Whether `line` is a standard 4-space-indented `t.Log` line (`    foo_test.go:12: ...`)
/// with no failure or panic markers.
fn is_go_test_log_line(line: &str) -> bool {
    if !line.starts_with("    ") {
        return false;
    }
    let rest = line.trim_start_matches(' ');
    if rest.contains("Error Trace") || rest.contains("FAIL") || rest.contains("panic:") {
        return false;
    }
    let Some((loc, _)) = rest.split_once(": ") else {
        return false;
    };
    let Some((file, lineno)) = loc.rsplit_once(':') else {
        return false;
    };
    file.ends_with(".go")
        && !file.contains(['/', '\\'])
        && !file.chars().any(char::is_whitespace)
        && !lineno.is_empty()
        && lineno.bytes().all(|b| b.is_ascii_digit())
}

/// Omits passing test lifecycle lines (`=== RUN`, `=== PAUSE`, `=== CONT`, `--- PASS:`)
/// and unambiguous `t.Log` lines of passing tests from `go test -v` output.
///
/// Processed per package chunk in two linear passes without indexing all lines, so memory
/// stays proportional to the input size. Failures, skips, panics, stack traces, build
/// errors, package summaries, protected lines and unrecognized output stay byte-exact.
fn go_test_view(input: &str, policy: &Policy) -> (String, usize) {
    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len());
    let mut removed = 0usize;
    let mut chunk_start = 0usize;
    let mut chunk_first_line = 1usize;
    let mut pos = 0usize;
    let mut passed: HashSet<&str> = HashSet::new();
    let mut non_passed: HashSet<&str> = HashSet::new();

    for (line_no, raw) in (1usize..).zip(input.split_inclusive('\n')) {
        pos += raw.len();
        let at_end = pos == input.len();
        let maybe_summary = matches!(raw.as_bytes().first(), Some(b'o' | b'F' | b'?'));
        if at_end || (maybe_summary && is_go_test_package_summary(strip(raw))) {
            let chunk = &input[chunk_start..pos];
            removed += compact_go_test_chunk(
                chunk,
                chunk_first_line,
                policy,
                has_policy,
                &mut passed,
                &mut non_passed,
                &mut out,
            );
            chunk_start = pos;
            chunk_first_line = line_no + 1;
        }
    }
    (out, removed)
}

fn compact_go_test_chunk<'a>(
    chunk: &'a str,
    first_line: usize,
    policy: &Policy,
    has_policy: bool,
    passed: &mut HashSet<&'a str>,
    non_passed: &mut HashSet<&'a str>,
    out: &mut String,
) -> usize {
    passed.clear();
    non_passed.clear();

    for raw in chunk.split_inclusive('\n') {
        if !matches!(raw.as_bytes().first(), Some(b'-' | b' ')) {
            continue;
        }
        if let Some((outcome, name)) = parse_go_test_result(strip(raw)) {
            match outcome {
                GoTestOutcome::Pass => {
                    passed.insert(name);
                }
                GoTestOutcome::Fail | GoTestOutcome::Skip => {
                    non_passed.insert(name);
                }
            }
        }
    }
    for name in non_passed.iter() {
        passed.remove(name);
    }
    if passed.is_empty() {
        out.push_str(chunk);
        return 0;
    }

    let mut removed = 0usize;
    let mut current_test_passed = false;
    let mut keep_start = 0usize;
    let mut pos = 0usize;

    for (offset, raw) in chunk.split_inclusive('\n').enumerate() {
        let line_start = pos;
        pos += raw.len();
        let line = strip(raw);
        let first = line.as_bytes().first().copied();
        if has_policy && policy.protects(first_line + offset, raw) {
            if first == Some(b'=')
                && let Some((name, active)) = parse_go_test_event(line)
            {
                current_test_passed = active && passed.contains(name);
            } else if (matches!(first, Some(b'-' | b' ')) && parse_go_test_result(line).is_some())
                || (matches!(first, Some(b'o' | b'F' | b'?')) && is_go_test_package_summary(line))
                || line == "PASS"
                || line == "FAIL"
                || line.starts_with("panic:")
            {
                current_test_passed = false;
            }
            continue;
        }
        let omit = match first {
            Some(b'=') => {
                if let Some((name, active)) = parse_go_test_event(line) {
                    let is_passed = passed.contains(name);
                    current_test_passed = active && is_passed;
                    is_passed
                } else {
                    false
                }
            }
            Some(b'-') => {
                if let Some((outcome, name)) = parse_go_test_result(line) {
                    current_test_passed = false;
                    outcome == GoTestOutcome::Pass && passed.contains(name)
                } else {
                    false
                }
            }
            Some(b' ') => {
                if let Some((outcome, name)) = parse_go_test_result(line) {
                    current_test_passed = false;
                    outcome == GoTestOutcome::Pass && passed.contains(name)
                } else {
                    current_test_passed && is_go_test_log_line(line)
                }
            }
            Some(b'o' | b'F' | b'?' | b'P' | b'p') => {
                if is_go_test_package_summary(line)
                    || line == "PASS"
                    || line == "FAIL"
                    || line.starts_with("panic:")
                {
                    current_test_passed = false;
                }
                false
            }
            _ => false,
        };
        if omit {
            if keep_start < line_start {
                out.push_str(&chunk[keep_start..line_start]);
            }
            keep_start = pos;
            removed += 1;
        }
    }
    if keep_start < chunk.len() {
        out.push_str(&chunk[keep_start..]);
    }
    removed
}

fn is_node_test_summary(line: &str) -> bool {
    for prefix in ["ℹ tests ", "ℹ pass ", "ℹ duration_ms "] {
        if let Some(rest) = line.strip_prefix(prefix) {
            return rest.bytes().next().is_some_and(|b| b.is_ascii_digit());
        }
    }
    false
}

/// Omits passing test lines (`✔ <name> (<ms>ms)`) and fully passing suite headers
/// (`▶ <suite>` paired with `✔ <suite> (<ms>ms)`) from Node.js `node --test` spec output.
///
/// Single linear pass with O(nesting depth) auxiliary state. Failing, skipped and todo
/// tests, `ℹ` summary lines, the `✖ failing tests:` section with assertion diffs and
/// stack traces, protected lines and unrecognized output stay byte-exact.
fn node_test_view(input: &str, policy: &Policy) -> (String, usize) {
    // Summary lines (`ℹ tests ...`) appear at the tail of `node --test` output;
    // scanning backwards finds them in a few lines instead of scanning megabytes.
    if !input
        .rsplit('\n')
        .any(|raw| raw.as_bytes().first() == Some(&0xe2) && is_node_test_summary(strip(raw)))
    {
        return (input.to_owned(), 0);
    }

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len());
    let mut removed = 0usize;
    let mut pending_headers: Vec<(usize, &str, &str)> = Vec::new();
    let mut keep_start = 0usize;
    let mut pos = 0usize;

    for (line_no, raw) in (1usize..).zip(input.split_inclusive('\n')) {
        let line_start = pos;
        pos += raw.len();
        let line = strip(raw);
        if has_policy && policy.protects(line_no, raw) {
            if !pending_headers.is_empty() {
                if keep_start < line_start {
                    out.push_str(&input[keep_start..line_start]);
                }
                for (_, _, header) in pending_headers.drain(..) {
                    out.push_str(header);
                }
                keep_start = line_start;
            }
            if line == "✖ failing tests:" {
                out.push_str(&input[keep_start..]);
                return (out, removed);
            }
            continue;
        }
        let trimmed = line.trim_start_matches(' ');
        if trimmed.as_bytes().first() == Some(&0xe2) {
            let indent = line.len() - trimmed.len();
            if let Some(name) = trimmed.strip_prefix("▶ ")
                && !name.is_empty()
            {
                if keep_start < line_start {
                    out.push_str(&input[keep_start..line_start]);
                }
                keep_start = pos;
                pending_headers.push((indent, name, raw));
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("✔ ")
                && let Some(before_ms) = rest.strip_suffix("ms)")
                && let Some((name, dur)) = before_ms.rsplit_once(" (")
                && !name.is_empty()
                && !dur.is_empty()
                && dur.bytes().any(|b| b.is_ascii_digit())
                && dur.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            {
                if keep_start < line_start {
                    out.push_str(&input[keep_start..line_start]);
                }
                keep_start = pos;
                if pending_headers
                    .last()
                    .is_some_and(|&(h_indent, h_name, _)| h_indent == indent && h_name == name)
                {
                    pending_headers.pop();
                    removed += 2;
                } else {
                    removed += 1;
                }
                continue;
            }
        }
        if !pending_headers.is_empty() {
            if keep_start < line_start {
                out.push_str(&input[keep_start..line_start]);
            }
            for (_, _, header) in pending_headers.drain(..) {
                out.push_str(header);
            }
            keep_start = line_start;
        }
        if line == "✖ failing tests:" {
            out.push_str(&input[keep_start..]);
            return (out, removed);
        }
    }
    if keep_start < input.len() {
        out.push_str(&input[keep_start..]);
    }
    for (_, _, header) in pending_headers.drain(..) {
        out.push_str(header);
    }
    (out, removed)
}

const UNITTEST_EQ_BAR: &str =
    "======================================================================";
const UNITTEST_DASH_BAR: &str =
    "----------------------------------------------------------------------";

fn is_unittest_ran_line(line: &str) -> bool {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let Some(rest) = trimmed.strip_prefix("Ran ") else {
        return false;
    };
    let digit_end = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_end == 0 {
        return false;
    }
    let after = &rest[digit_end..];
    (after.starts_with(" test in ") || after.starts_with(" tests in ")) && after.ends_with('s')
}

/// True for a verbose `python -m unittest -v` passing test line, e.g.:
/// `test_add (test_math.TestArithmetic.test_add) ... ok`.
fn is_unittest_pass_line(line: &str) -> bool {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let Some(head) = trimmed.strip_suffix(" ... ok") else {
        return false;
    };
    !head.is_empty() && !head.starts_with([' ', '\t']) && head.contains('(') && head.ends_with(')')
}

/// True for the first line of a verbose `unittest` test that has a docstring:
/// `test_add (test_math.TestArithmetic.test_add)` (followed by `<doc> ... ok`).
fn is_unittest_docstring_header(line: &str) -> bool {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || trimmed.starts_with([' ', '\t']) || trimmed.contains(" ... ") {
        return false;
    }
    let Some((name, rest)) = trimmed.split_once(" (") else {
        return false;
    };
    !name.is_empty() && !name.contains(' ') && rest.ends_with(')') && rest.len() > 1
}

fn is_unittest_docstring_ok(line: &str) -> bool {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    trimmed
        .strip_suffix(" ... ok")
        .is_some_and(|head| !head.is_empty() && !head.starts_with([' ', '\t']))
}

/// `python -m unittest -v`: omit passing test lines (including two-line docstring
/// passes) before the failure/summary separator bars, while preserving failures,
/// errors, skips, expected failures, tracebacks, and the `Ran N tests` summary
/// byte-exact. Non-verbose or unrecognized output passes through unchanged.
fn unittest_view(input: &str, policy: &Policy) -> (String, usize) {
    // `Ran N tests in X.XXXs` appears at the end of unittest output; scanning backwards
    // finds it in a few lines instead of scanning megabytes.
    if !input
        .rsplit('\n')
        .any(|raw| raw.as_bytes().first() == Some(&b'R') && is_unittest_ran_line(raw))
    {
        return (input.to_owned(), 0);
    }

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len());
    let mut omitted = 0usize;
    let mut keep_start = 0usize;
    let mut pos = 0usize;
    let mut lines = input.split_inclusive('\n');
    let mut current = lines.next();
    let mut line_no = 1usize;

    while let Some(line) = current {
        let line_start = pos;
        pos += line.len();
        let next = lines.next();
        let trimmed = strip(line);

        if trimmed.len() == UNITTEST_EQ_BAR.len()
            && (trimmed == UNITTEST_EQ_BAR || trimmed == UNITTEST_DASH_BAR)
        {
            if omitted == 0 {
                return (input.to_owned(), 0);
            }
            out.push_str(&input[keep_start..]);
            return (out, omitted);
        }

        if is_unittest_pass_line(trimmed) && !(has_policy && policy.protects(line_no, line)) {
            if keep_start < line_start {
                out.push_str(&input[keep_start..line_start]);
            }
            keep_start = pos;
            omitted += 1;
            current = next;
            line_no += 1;
            continue;
        }

        if is_unittest_docstring_header(trimmed)
            && !(has_policy && policy.protects(line_no, line))
            && let Some(next_line) = next
            && is_unittest_docstring_ok(strip(next_line))
            && !(has_policy && policy.protects(line_no + 1, next_line))
        {
            if keep_start < line_start {
                out.push_str(&input[keep_start..line_start]);
            }
            pos += next_line.len();
            keep_start = pos;
            omitted += 2;
            current = lines.next();
            line_no += 2;
            continue;
        }

        current = next;
        line_no += 1;
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        if keep_start < input.len() {
            out.push_str(&input[keep_start..]);
        }
        (out, omitted)
    }
}

#[inline]
fn trim_line_end_bytes(mut b: &[u8]) -> &[u8] {
    while let Some(&last) = b.last() {
        if last == b'\n' || last == b'\r' {
            b = &b[..b.len() - 1];
        } else {
            break;
        }
    }
    b
}

#[inline]
fn is_cargo_tree_connector_bytes(b: &[u8]) -> bool {
    match b.first().copied() {
        Some(0xE2) => {
            b.len() >= 10
                && (b[..10] == *b"\xe2\x94\x9c\xe2\x94\x80\xe2\x94\x80 "
                    || b[..10] == *b"\xe2\x94\x94\xe2\x94\x80\xe2\x94\x80 ")
        }
        Some(b'|') => b.starts_with(b"|-- "),
        Some(0x60) => b.starts_with(b"\x60-- "),
        _ => false,
    }
}

#[inline]
fn is_cargo_tree_deep_bytes(mut rest: &[u8]) -> bool {
    let mut indents = 0usize;
    loop {
        match rest.first().copied() {
            Some(0xE2) if rest.starts_with(b"\xe2\x94\x82   ") => {
                rest = &rest[6..];
                indents += 1;
            }
            Some(b'|') if rest.starts_with(b"|   ") => {
                rest = &rest[4..];
                indents += 1;
            }
            Some(b' ') if rest.starts_with(b"    ") => {
                rest = &rest[4..];
                indents += 1;
            }
            _ => break,
        }
    }
    indents >= 1
        && (is_cargo_tree_connector_bytes(rest)
            || rest == b"[build-dependencies]"
            || rest == b"[dev-dependencies]")
}

/// `cargo tree`: keep workspace/root crate headers, direct (depth-1) dependencies,
/// depth-1 `[build-dependencies]` / `[dev-dependencies]` headers, and any errors
/// or warnings; omit transitive dependency lines at depth >= 2 (both UTF-8 box
/// drawing and `--charset ascii`). Shallow trees (`--depth 1`) and non-tree
/// output pass through unchanged.
fn cargo_tree_view(input: &str, policy: &Policy) -> (String, usize) {
    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::new();
    let mut keep_start = 0usize;
    let mut offset = 0usize;
    let mut omitted = 0usize;
    let mut in_tree = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        let next_offset = offset + line.len();
        let trimmed = trim_line_end_bytes(line.as_bytes());
        if is_cargo_tree_connector_bytes(trimmed) {
            in_tree = true;
        } else if in_tree && is_cargo_tree_deep_bytes(trimmed) {
            if !has_policy || !policy.protects(idx + 1, line) {
                if omitted == 0 {
                    out.reserve(input.len());
                }
                if keep_start < offset {
                    out.push_str(&input[keep_start..offset]);
                }
                keep_start = next_offset;
                omitted += 1;
            }
        } else if trimmed != b"[build-dependencies]" && trimmed != b"[dev-dependencies]" {
            in_tree = false;
        }
        offset = next_offset;
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        if keep_start < input.len() {
            out.push_str(&input[keep_start..]);
        }
        (out, omitted)
    }
}

#[inline]
fn strip_npm_ls_connector_bytes(b: &[u8]) -> Option<&[u8]> {
    match b.first().copied() {
        Some(0xE2) if b.len() >= 10 => {
            let p = &b[..10];
            if p == b"\xe2\x94\x9c\xe2\x94\x80\xe2\x94\x80 "
                || p == b"\xe2\x94\x9c\xe2\x94\x80\xe2\x94\xac "
                || p == b"\xe2\x94\x94\xe2\x94\x80\xe2\x94\x80 "
                || p == b"\xe2\x94\x94\xe2\x94\x80\xe2\x94\xac "
            {
                Some(&b[10..])
            } else {
                None
            }
        }
        Some(b'+') if b.starts_with(b"+-- ") => Some(&b[4..]),
        Some(0x60) if b.starts_with(b"\x60-- ") => Some(&b[4..]),
        _ => None,
    }
}

#[inline]
fn npm_ls_deep_payload_bytes(mut rest: &[u8]) -> Option<&[u8]> {
    let mut indents = 0usize;
    loop {
        match rest.first().copied() {
            Some(0xE2) if rest.starts_with(b"\xe2\x94\x82 ") => {
                rest = &rest[4..];
                indents += 1;
            }
            Some(b'|') if rest.starts_with(b"| ") => {
                rest = &rest[2..];
                indents += 1;
            }
            Some(b' ') if rest.starts_with(b"  ") => {
                rest = &rest[2..];
                indents += 1;
            }
            _ => break,
        }
    }
    if indents >= 1 {
        strip_npm_ls_connector_bytes(rest)
    } else {
        None
    }
}

/// True when a depth >= 2 `npm ls` / `pnpm ls` node carries a dependency problem
/// that must stay visible (unmet, invalid, extraneous, missing peer, or error/warn).
#[inline]
fn is_ls_problem_bytes(payload: &[u8], check_pnpm: bool) -> bool {
    match payload.first().copied() {
        Some(b'U') if payload.starts_with(b"UNMET ") => return true,
        Some(b'n')
            if payload.starts_with(b"npm error")
                || payload.starts_with(b"npm ERR!")
                || payload.starts_with(b"npm warn")
                || payload.starts_with(b"npm WARN") =>
        {
            return true;
        }
        Some(b'E') if check_pnpm && payload.starts_with(b"ERROR") => return true,
        Some(b'W') if check_pnpm && payload.starts_with(b"WARN") => return true,
        Some(0xE2)
            if check_pnpm
                && (payload.starts_with(b"\xe2\x80\x89ERROR")
                    || payload.starts_with(b"\xe2\x80\x89WARN")) =>
        {
            return true;
        }
        _ => {}
    }
    let mut maybe_colon_problem = false;
    let mut has_upper_e = false;
    let mut prev = 0u8;
    for &b in payload {
        if b == b':' && matches!(prev, b'd' | b's' | b'g') {
            maybe_colon_problem = true;
        } else if b == b'E' {
            has_upper_e = true;
        }
        prev = b;
    }
    if (maybe_colon_problem || has_upper_e)
        && let Ok(s) = std::str::from_utf8(payload)
    {
        if maybe_colon_problem
            && (s.contains(" invalid:")
                || s.contains(" extraneous:")
                || s.contains(" missing:")
                || s.contains(" peer dep missing:"))
        {
            return true;
        }
        if has_upper_e && (s.contains("ELSPROBLEMS") || (check_pnpm && s.contains("ERR_PNPM_"))) {
            return true;
        }
    }
    false
}

#[inline]
fn is_npm_ls_problem_bytes(payload: &[u8]) -> bool {
    is_ls_problem_bytes(payload, false)
}

#[inline]
fn is_pnpm_ls_problem_bytes(payload: &[u8]) -> bool {
    is_ls_problem_bytes(payload, true)
}

/// `pnpm ls` / `pnpm list`: keep project and workspace headers, dependency
/// section headers (`dependencies:`, `devDependencies:`,
/// `optionalDependencies:`, `peerDependencies:`), direct (depth-1)
/// dependencies, package count summaries, and any depth >= 2 problem, warning,
/// or error lines; omit clean transitive dependency lines at depth >= 2.
/// Shallow trees (`--depth 0`) and non-tree output pass through unchanged.
fn pnpm_ls_view(input: &str, policy: &Policy) -> (String, usize) {
    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::new();
    let mut keep_start = 0usize;
    let mut offset = 0usize;
    let mut omitted = 0usize;
    let mut in_tree = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        let next_offset = offset + line.len();
        let trimmed = trim_line_end_bytes(line.as_bytes());
        if strip_npm_ls_connector_bytes(trimmed).is_some() {
            in_tree = true;
        } else if in_tree {
            if let Some(payload) = npm_ls_deep_payload_bytes(trimmed) {
                if !is_pnpm_ls_problem_bytes(payload)
                    && (!has_policy || !policy.protects(idx + 1, line))
                {
                    if omitted == 0 {
                        out.reserve(input.len());
                    }
                    if keep_start < offset {
                        out.push_str(&input[keep_start..offset]);
                    }
                    keep_start = next_offset;
                    omitted += 1;
                }
            } else {
                in_tree = false;
            }
        }
        offset = next_offset;
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        if keep_start < input.len() {
            out.push_str(&input[keep_start..]);
        }
        (out, omitted)
    }
}

/// `npm ls` / `npm list`: keep root package headers, direct (depth-1)
/// dependencies, any depth >= 2 problem lines (`UNMET ...`, `invalid:`,
/// `extraneous:`, `missing:`), and `npm error` / `npm warn` lines; omit
/// clean transitive dependency lines at depth >= 2 (both Unicode and
/// `--unicode=false` ASCII). Shallow trees and non-tree output pass through
/// unchanged.
fn npm_ls_view(input: &str, policy: &Policy) -> (String, usize) {
    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::new();
    let mut keep_start = 0usize;
    let mut offset = 0usize;
    let mut omitted = 0usize;
    let mut in_tree = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        let next_offset = offset + line.len();
        let trimmed = trim_line_end_bytes(line.as_bytes());
        if strip_npm_ls_connector_bytes(trimmed).is_some() {
            in_tree = true;
        } else if in_tree {
            if let Some(payload) = npm_ls_deep_payload_bytes(trimmed) {
                if !is_npm_ls_problem_bytes(payload)
                    && (!has_policy || !policy.protects(idx + 1, line))
                {
                    if omitted == 0 {
                        out.reserve(input.len());
                    }
                    if keep_start < offset {
                        out.push_str(&input[keep_start..offset]);
                    }
                    keep_start = next_offset;
                    omitted += 1;
                }
            } else {
                in_tree = false;
            }
        }
        offset = next_offset;
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        if keep_start < input.len() {
            out.push_str(&input[keep_start..]);
        }
        (out, omitted)
    }
}

/// True when `line` is a `pip list` / `uv pip list` columns header (`Package  Version ...`)
/// that is safe to compact (excludes `--outdated` tables with a `Latest` column).
fn is_pip_list_header(line: &str) -> bool {
    let mut words = line.split_ascii_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    let Some(second) = words.next() else {
        return false;
    };
    if first != "Package" || second != "Version" {
        return false;
    }
    // Keep pip list --outdated tables intact: every outdated row is actionable.
    !words.any(|w| w == "Latest")
}

/// True when `line` is the dashed column underline (`------ -------`) below a `pip list` header.
fn is_pip_list_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut dash_groups = 0usize;
    let mut in_dashes = false;
    for b in trimmed.bytes() {
        if b == b'-' {
            if !in_dashes {
                dash_groups += 1;
                in_dashes = true;
            }
        } else if b == b' ' || b == b'\t' {
            in_dashes = false;
        } else {
            return false;
        }
    }
    dash_groups >= 2
}

/// Classify a `pip list` / `uv pip list` table row in a single byte scan.
/// Returns `Some(true)` for an editable/local-path row (3+ columns), `Some(false)` for a
/// plain `<package> <version>` row, and `None` if the line is not a table row.
#[inline]
fn classify_pip_list_row(line: &str) -> Option<bool> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    if len == 0 || bytes[0].is_ascii_whitespace() {
        return None;
    }
    let mut i = 0usize;
    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            break;
        }
        if !(b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) {
            return None;
        }
        i += 1;
    }
    while i < len && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= len {
        return None;
    }
    let mut has_digit = false;
    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            break;
        }
        if b.is_ascii_digit() {
            has_digit = true;
        }
        i += 1;
    }
    if !has_digit {
        return None;
    }
    while i < len && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    Some(i < len)
}

struct TailRing<'a, const N: usize> {
    buf: [&'a str; N],
    head: usize,
    len: usize,
}

impl<'a, const N: usize> TailRing<'a, N> {
    #[inline]
    fn new() -> Self {
        Self {
            buf: [""; N],
            head: 0,
            len: 0,
        }
    }

    #[inline]
    fn push(&mut self, item: &'a str) -> bool {
        if self.len < N {
            self.buf[(self.head + self.len) % N] = item;
            self.len += 1;
            false
        } else {
            self.buf[self.head] = item;
            self.head = (self.head + 1) % N;
            true
        }
    }

    #[inline]
    fn flush_to(&mut self, out: &mut String) {
        for i in 0..self.len {
            out.push_str(self.buf[(self.head + i) % N]);
        }
        self.head = 0;
        self.len = 0;
    }

    #[inline]
    fn clear(&mut self) -> usize {
        let dropped = self.len;
        self.head = 0;
        self.len = 0;
        dropped
    }
}

/// `pip list` / `python -m pip list` / `uv pip list` (columns format):
/// preserves environment headers, table header/separator, the first 8 and last 4
/// normal package rows, any editable/local-path rows (3+ columns), protected `--keep`
/// lines, and any warnings/notices/errors; omits clean middle package rows in O(1)
/// extra memory. Small tables (<= 12 packages), `--outdated` tables, and non-table
/// output pass through unchanged.
fn pip_list_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut saw_header = false;
    let mut in_table = false;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        if saw_header {
            saw_header = false;
            if is_pip_list_separator(line) {
                in_table = true;
                head_kept = 0;
                tail.clear();
                out.push_str(line);
                continue;
            }
        }

        if in_table {
            if let Some(is_editable) = classify_pip_list_row(line) {
                if is_editable || (has_policy && policy.protects(idx + 1, line)) {
                    if omitted == 0 {
                        tail.flush_to(&mut out);
                    } else {
                        omitted += tail.clear();
                    }
                    out.push_str(line);
                } else if head_kept < HEAD_ROWS {
                    head_kept += 1;
                    out.push_str(line);
                } else if tail.push(line) {
                    omitted += 1;
                }
                continue;
            }
            // Leaving table (blank line, warning, notice, etc.): flush tail in order.
            tail.flush_to(&mut out);
            in_table = false;
        }

        if is_pip_list_header(line) {
            saw_header = true;
        }
        out.push_str(line);
    }

    tail.flush_to(&mut out);

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

/// True when `raw` is a clean pinned `pip freeze` line (`pkg==version`) without
/// editable flags (`-e`), VCS/direct URLs (`@`), environment markers (`;`), or comments.
#[inline]
fn is_clean_pip_freeze_pin(raw: &str) -> bool {
    let bytes = trim_line_end_bytes(raw.as_bytes());
    let len = bytes.len();
    if len < 4 || bytes[0].is_ascii_whitespace() || matches!(bytes[0], b'#' | b'-' | b'=') {
        return false;
    }
    let mut i = 0usize;
    while i < len {
        let b = bytes[i];
        if b == b'=' {
            break;
        }
        if !(b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) {
            return false;
        }
        i += 1;
    }
    if i == 0 || i + 2 >= len || bytes[i + 1] != b'=' {
        return false;
    }
    i += 2;
    let mut has_digit = false;
    while i < len {
        let b = bytes[i];
        if b.is_ascii_digit() {
            has_digit = true;
        } else if !(b.is_ascii_alphabetic() || matches!(b, b'.' | b'-' | b'_' | b'+' | b'!')) {
            return false;
        }
        i += 1;
    }
    has_digit
}

/// `pip freeze` / `python -m pip freeze` / `uv pip freeze`:
/// keeps the first 8 and last 4 clean `pkg==version` pins, every editable (`-e`/`--editable`),
/// VCS/direct URL (`@`), comment, protected `--keep` line, and any warning/error/notice;
/// omits clean middle pins in O(1) extra memory. Small lists (<= 12 clean pins) and
/// non-freeze output pass through unchanged.
fn pip_freeze_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        let is_clean = is_clean_pip_freeze_pin(line);
        let protected = has_policy && policy.protects(idx + 1, line);
        if is_clean && !protected {
            if head_kept < HEAD_ROWS {
                head_kept += 1;
                out.push_str(line);
            } else if tail.push(line) {
                omitted += 1;
            }
            continue;
        }
        let trimmed = strip(line);
        let is_special_pkg = (is_clean && protected)
            || trimmed.starts_with("-e ")
            || trimmed.starts_with("--editable ")
            || trimmed.starts_with("--editable=")
            || trimmed.contains(" @ ");
        if is_special_pkg && omitted > 0 {
            omitted += tail.clear();
        } else {
            tail.flush_to(&mut out);
        }
        out.push_str(line);
    }

    tail.flush_to(&mut out);

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

#[inline]
fn is_clean_go_list_module(line: &str) -> bool {
    let bytes = trim_line_end_bytes(line.as_bytes());
    let len = bytes.len();
    if len < 4 || bytes[0].is_ascii_whitespace() || bytes[0] == b'-' {
        return false;
    }
    let mut i = 0usize;
    while i < len {
        let b = bytes[i];
        if b == b' ' {
            break;
        }
        if !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'/' | b'-' | b'_' | b'~')) {
            return false;
        }
        i += 1;
    }
    if i == 0 || i + 2 >= len || bytes[i + 1] != b'v' || !bytes[i + 2].is_ascii_digit() {
        return false;
    }
    i += 3;
    while i < len {
        let b = bytes[i];
        if !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_')) {
            return false;
        }
        i += 1;
    }
    true
}

fn go_list_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_clean = 0usize;
    for (idx, line) in input.split_inclusive('\n').enumerate() {
        if is_clean_go_list_module(line) && (!has_policy || !policy.protects(idx + 1, line)) {
            total_clean += 1;
        }
    }

    if total_clean <= HEAD_ROWS + TAIL_ROWS {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_clean = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        if is_clean_go_list_module(line) && (!has_policy || !policy.protects(idx + 1, line)) {
            seen_clean += 1;
            if seen_clean <= HEAD_ROWS || seen_clean > total_clean - TAIL_ROWS {
                out.push_str(line);
            } else {
                omitted += 1;
            }
        } else {
            out.push_str(line);
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn go_list_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        if is_clean_go_list_module(line) && (!has_policy || !policy.protects(idx + 1, line)) {
            if flushed_after_tail {
                // Non-clean lines were interleaved after buffered tail entries;
                // fall back to exact two-pass selection so output stays byte-identical.
                return go_list_view_two_pass(input, policy, has_policy);
            }
            if head_kept < HEAD_ROWS {
                head_kept += 1;
                out.push_str(line);
            } else if tail.push(line) {
                omitted += 1;
            }
        } else {
            if tail.len > 0 {
                tail.flush_to(&mut out);
                flushed_after_tail = true;
            }
            out.push_str(line);
        }
    }

    tail.flush_to(&mut out);

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

#[inline]
fn starts_with_non_whitespace(line: &str) -> bool {
    let Some(&first) = line.as_bytes().first() else {
        return false;
    };
    if first < 0x80 {
        !first.is_ascii_whitespace()
    } else {
        line.chars().next().is_some_and(|c| !c.is_whitespace())
    }
}

/// Zero-regex slice parser for single-line tsc diagnostics.
#[cfg(test)]
fn parse_tsc_diagnostic(line: &str) -> Option<(&str, &str)> {
    parse_tsc_diagnostic_fast(line, true)
}

#[inline]
fn parse_tsc_diagnostic_fast(line: &str, check_newlines: bool) -> Option<(&str, &str)> {
    if !starts_with_non_whitespace(line) {
        return None;
    }
    if check_newlines && line.bytes().any(|b| b == b'\r' || b == b'\n') {
        return None;
    }
    let bytes = line.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = line[search_from..].find("): ") {
        let end_paren = search_from + rel;
        let loc = &line[..end_paren + 1];
        let msg = &line[end_paren + 3..];
        if matches!(msg.as_bytes().first(), Some(b'e' | b'w'))
            && ends_with_paren_coords(loc.as_bytes())
            && is_tsc_message(msg)
        {
            return Some((loc, msg));
        }
        search_from = end_paren + 1;
        if search_from >= bytes.len() {
            break;
        }
    }
    None
}

fn ends_with_paren_coords(b: &[u8]) -> bool {
    if b.last() != Some(&b')') {
        return false;
    }
    let mut i = b.len() - 1;
    let d2_end = i;
    while i > 0 && b[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == d2_end || i == 0 || b[i - 1] != b',' {
        return false;
    }
    i -= 1;
    let d1_end = i;
    while i > 0 && b[i - 1].is_ascii_digit() {
        i -= 1;
    }
    i < d1_end && i > 1 && b[i - 1] == b'('
}

#[inline]
fn is_tsc_message(msg: &str) -> bool {
    let Some(rest) = (match msg.as_bytes().first() {
        Some(b'e') => msg.strip_prefix("error TS"),
        Some(b'w') => msg.strip_prefix("warning TS"),
        _ => None,
    }) else {
        return false;
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return false;
    }
    rest[digits..]
        .strip_prefix(": ")
        .is_some_and(starts_with_non_whitespace)
}

/// Zero-regex slice parser for mypy diagnostics.
#[cfg(test)]
fn parse_mypy_diagnostic(line: &str) -> Option<(&str, &str)> {
    parse_mypy_diagnostic_fast(line, true)
}

#[inline]
fn parse_mypy_diagnostic_fast(line: &str, check_newlines: bool) -> Option<(&str, &str)> {
    if !starts_with_non_whitespace(line) {
        return None;
    }
    if check_newlines && line.bytes().any(|b| b == b'\r' || b == b'\n') {
        return None;
    }
    let mut search_from = 0;
    while let Some(rel) = line[search_from..].find(": ") {
        let sep = search_from + rel;
        let msg = &line[sep + 2..];
        let after_sev = match msg.as_bytes().first() {
            Some(b'e') => msg.strip_prefix("error: "),
            Some(b'w') => msg.strip_prefix("warning: "),
            _ => None,
        };
        if let Some(after) = after_sev
            && starts_with_non_whitespace(after)
        {
            let loc = &line[..sep];
            if ends_with_mypy_line_col(loc.as_bytes()) {
                return Some((loc, msg));
            }
        }
        search_from = sep + 1;
    }
    None
}

fn ends_with_mypy_line_col(b: &[u8]) -> bool {
    let mut i = b.len();
    let d_end = i;
    while i > 0 && b[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == d_end || i == 0 || b[i - 1] != b':' {
        return false;
    }
    // Either path:line or path:line:col; both require at least one byte before the colon.
    i > 1
}

/// Zero-regex slice parser for ESLint stylish problem lines.
#[cfg(test)]
fn parse_eslint_problem(line: &str) -> Option<(&str, &str, &str)> {
    parse_eslint_problem_fast(line, true)
}

#[inline]
fn parse_eslint_problem_fast(line: &str, check_newlines: bool) -> Option<(&str, &str, &str)> {
    let b = line.as_bytes();
    if b.first() != Some(&b' ') {
        return None;
    }
    if check_newlines && b.iter().any(|&c| c == b'\r' || c == b'\n') {
        return None;
    }
    let mut i = 1;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    let indent = &line[..i];
    let loc_start = i;
    let d1_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == d1_start || i >= b.len() || b[i] != b':' {
        return None;
    }
    i += 1;
    let d2_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == d2_start {
        return None;
    }
    let loc = &line[loc_start..i];
    let sp_start = i;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    if i == sp_start {
        return None;
    }
    let msg = &line[i..];
    let after_sev = match msg.as_bytes().first() {
        Some(b'e') => msg.strip_prefix("error  ")?,
        Some(b'w') => msg.strip_prefix("warning  ")?,
        _ => return None,
    };
    let after_spaces = after_sev.trim_start_matches(' ');
    starts_with_non_whitespace(after_spaces).then_some((indent, loc, msg))
}

/// Zero-regex slice check for passing Vitest file summary lines.
#[inline]
fn is_vitest_pass_fast(line: &str, has_cr: bool) -> bool {
    let bytes = line.as_bytes();
    if bytes.last() != Some(&b's') {
        return false;
    }
    let mut start = 0usize;
    while start < bytes.len() && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    let s = if start < bytes.len() && bytes[start] >= 0x80 && bytes[start] != 0xE2 {
        line.trim_start()
    } else {
        &line[start..]
    };
    let Some(rest) = s.strip_prefix("✓ ").or_else(|| s.strip_prefix("✔ ")) else {
        return false;
    };
    if has_cr && line.contains('\r') {
        return false;
    }
    let before_s = &rest[..rest.len() - 1];
    let before_unit = before_s.strip_suffix('m').unwrap_or(before_s);
    let b = before_unit.as_bytes();
    let mut i = b.len();
    let frac_end = i;
    while i > 0 && b[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == frac_end {
        return false;
    }
    if i > 0 && b[i - 1] == b'.' {
        i -= 1;
        let int_end = i;
        while i > 0 && b[i - 1].is_ascii_digit() {
            i -= 1;
        }
        if i == int_end {
            return false;
        }
    }
    let Some(before_dur) = before_unit[..i].strip_suffix(' ') else {
        return false;
    };
    let Some(before_tests) = before_dur
        .strip_suffix(" tests)")
        .or_else(|| before_dur.strip_suffix(" test)"))
    else {
        return false;
    };
    let bt = before_tests.as_bytes();
    let mut j = bt.len();
    let cnt_end = j;
    while j > 0 && bt[j - 1].is_ascii_digit() {
        j -= 1;
    }
    if j == cnt_end {
        return false;
    }
    before_tests[..j]
        .strip_suffix(" (")
        .is_some_and(|name| !name.is_empty())
}

#[cfg(test)]
fn is_vitest_pass(line: &str) -> bool {
    !line.contains('\n') && is_vitest_pass_fast(line, true)
}

/// Zero-regex slice parser for two-way unified diff hunk headers.
fn parse_git_hunk(line: &str) -> Option<(Option<usize>, Option<usize>)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = parse_hunk_range(rest)?;
    let rest = rest.strip_prefix(" +")?;
    let (new, rest) = parse_hunk_range(rest)?;
    rest.starts_with(" @@").then_some((old, new))
}

fn parse_hunk_range(s: &str) -> Option<(Option<usize>, &str)> {
    let d1 = s.bytes().take_while(u8::is_ascii_digit).count();
    if d1 == 0 {
        return None;
    }
    let rest = &s[d1..];
    if let Some(after_comma) = rest.strip_prefix(',') {
        let d2 = after_comma.bytes().take_while(u8::is_ascii_digit).count();
        if d2 == 0 {
            return None;
        }
        Some((after_comma[..d2].parse().ok(), &after_comma[d2..]))
    } else {
        Some((Some(1), rest))
    }
}

fn is_lower_hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Zero-regex slice check for git diff index header lines.
fn is_git_index(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("index ") else {
        return false;
    };
    let Some((left, right)) = rest.split_once("..") else {
        return false;
    };
    if !(7..=64).contains(&left.len()) || !is_lower_hex(left) {
        return false;
    }
    let (hash2, mode) = match right.split_once(' ') {
        Some((h, m)) => (h, Some(m)),
        None => (right, None),
    };
    if !(7..=64).contains(&hash2.len()) || !is_lower_hex(hash2) {
        return false;
    }
    mode.is_none_or(|m| m.len() == 6 && m.bytes().all(|b| (b'0'..=b'7').contains(&b)))
}

/// Zero-regex slice parser for git log commit header lines.
fn parse_git_commit(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("commit ")?;
    let hex_len = rest
        .bytes()
        .take_while(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        .count();
    if hex_len != 40 && hex_len != 64 {
        return None;
    }
    let (hash, tail) = rest.split_at(hex_len);
    if tail.is_empty()
        || (tail.starts_with(" (")
            && tail.ends_with(')')
            && !tail.bytes().any(|b| b == b'\r' || b == b'\n'))
    {
        Some((hash, tail))
    } else {
        None
    }
}

/// Zero-regex slice check for npm --loglevel http successful request/cache lines.
fn is_npm_http_ok(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("npm http ") else {
        return false;
    };
    let tail = if let Some(after_fetch) = rest.strip_prefix("fetch ") {
        let Some(after_method) = after_fetch
            .strip_prefix("GET ")
            .or_else(|| after_fetch.strip_prefix("HEAD "))
            .or_else(|| after_fetch.strip_prefix("POST "))
            .or_else(|| after_fetch.strip_prefix("PUT "))
        else {
            return false;
        };
        let b = after_method.as_bytes();
        if b.len() < 4 || b[3] != b' ' {
            return false;
        }
        let ok_status =
            (b[0] == b'2' && b[1].is_ascii_digit() && b[2].is_ascii_digit()) || &b[..3] == b"304";
        if !ok_status {
            return false;
        }
        &after_method[4..]
    } else if let Some(after_cache) = rest.strip_prefix("cache ") {
        after_cache
    } else {
        return false;
    };
    if !no_crlf(tail) {
        return false;
    }
    if tail.is_ascii() {
        let bytes = tail.as_bytes();
        let Some(&first) = bytes.first() else {
            return false;
        };
        if first.is_ascii_whitespace() {
            return false;
        }
        for &b in &bytes[1..] {
            if b.is_ascii_whitespace() {
                return b == b' ';
            }
        }
        return true;
    }
    let mut chars = tail.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first.is_whitespace() {
        return false;
    }
    for c in chars {
        if c.is_whitespace() {
            return c == ' ';
        }
    }
    true
}

#[inline]
fn strip_crlf_bytes(mut b: &[u8]) -> &[u8] {
    if let Some(rest) = b.strip_suffix(b"\n") {
        b = rest;
    }
    if let Some(rest) = b.strip_suffix(b"\r") {
        b = rest;
    }
    b
}

#[inline]
fn is_git_ls_files_diagnostic_bytes(b: &[u8]) -> bool {
    match b.first().copied() {
        Some(b'f' | b'F') => b.len() >= 6 && b[..6].eq_ignore_ascii_case(b"fatal:"),
        Some(b'e' | b'E') => b.len() >= 6 && b[..6].eq_ignore_ascii_case(b"error:"),
        Some(b'w' | b'W') => b.len() >= 8 && b[..8].eq_ignore_ascii_case(b"warning:"),
        Some(b'u' | b'U') => b.len() >= 6 && b[..6].eq_ignore_ascii_case(b"usage:"),
        Some(b'h' | b'H') => b.len() >= 5 && b[..5].eq_ignore_ascii_case(b"hint:"),
        _ => false,
    }
}

#[inline]
fn has_nul_tab_cr(b: &[u8]) -> bool {
    b.iter().any(|&c| c == 0 || c == b'\t' || c == b'\r')
}

#[inline]
fn has_ctrl_or_del(b: &[u8]) -> bool {
    b.iter().any(|&c| c < 0x20 || c == 0x7f)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitLsFilesScan {
    Raw,
    NonClean,
    Clean { has_marker: bool },
}

#[inline]
fn scan_git_ls_files_line(line: &str) -> GitLsFilesScan {
    let raw = line.as_bytes();
    let body = strip_crlf_bytes(raw);
    let mut has_cr = false;
    let mut has_marker = false;
    for &b in body {
        if b == 0 || b == b'\t' {
            return GitLsFilesScan::Raw;
        }
        if b == b'\r' {
            has_cr = true;
        } else if b == b'/' || b == b'.' {
            has_marker = true;
        }
    }
    if body.is_empty() || has_cr {
        return GitLsFilesScan::NonClean;
    }
    let first = body[0];
    if first.is_ascii_whitespace() {
        return GitLsFilesScan::NonClean;
    }
    if first >= 0x80 && line.chars().next().is_none_or(char::is_whitespace) {
        return GitLsFilesScan::NonClean;
    }
    if is_git_ls_files_diagnostic_bytes(body) {
        return GitLsFilesScan::NonClean;
    }
    GitLsFilesScan::Clean { has_marker }
}

fn git_ls_files_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_clean = 0usize;
    let mut has_path_marker = false;
    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match scan_git_ls_files_line(line) {
            GitLsFilesScan::Raw => return (input.to_owned(), 0),
            GitLsFilesScan::NonClean => {}
            GitLsFilesScan::Clean { has_marker } => {
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_clean += 1;
                    if has_marker {
                        has_path_marker = true;
                    }
                }
            }
        }
    }

    if !has_path_marker || total_clean <= HEAD_ROWS + TAIL_ROWS {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_clean = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        if matches!(scan_git_ls_files_line(line), GitLsFilesScan::Clean { .. })
            && (!has_policy || !policy.protects(idx + 1, line))
        {
            seen_clean += 1;
            if seen_clean <= HEAD_ROWS || seen_clean > total_clean - TAIL_ROWS {
                out.push_str(line);
            } else {
                omitted += 1;
            }
        } else {
            out.push_str(line);
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_ls_files_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut has_path_marker = false;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match scan_git_ls_files_line(line) {
            GitLsFilesScan::Raw => return (input.to_owned(), 0),
            GitLsFilesScan::Clean { has_marker }
                if !has_policy || !policy.protects(idx + 1, line) =>
            {
                if flushed_after_tail {
                    return git_ls_files_view_two_pass(input, policy, has_policy);
                }
                if has_marker {
                    has_path_marker = true;
                }
                if head_kept < HEAD_ROWS {
                    head_kept += 1;
                    out.push_str(line);
                } else if tail.push(line) {
                    omitted += 1;
                }
            }
            _ => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if !has_path_marker || omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitBranchLine {
    Empty,
    Diagnostic,
    KeptBranch,
    OmittableBranch,
    Invalid,
}

#[inline]
fn is_standard_git_branch_bytes(name: &[u8]) -> bool {
    matches!(
        name,
        b"main"
            | b"master"
            | b"dev"
            | b"develop"
            | b"remotes/origin/main"
            | b"remotes/origin/master"
            | b"remotes/origin/dev"
            | b"remotes/origin/develop"
            | b"origin/main"
            | b"origin/master"
            | b"origin/dev"
            | b"origin/develop"
    ) || name.starts_with(b"remotes/origin/HEAD -> ")
        || name.starts_with(b"origin/HEAD -> ")
}

#[inline]
fn classify_git_branch_line(line: &str) -> GitBranchLine {
    let body = strip_crlf_bytes(line.as_bytes());
    let len = body.len();
    if len == 0 {
        return GitBranchLine::Empty;
    }
    match body[0] {
        b' ' if len > 2 && body[1] == b' ' => {
            let rest = &body[2..];
            if rest[0].is_ascii_whitespace() || rest[rest.len() - 1].is_ascii_whitespace() {
                return GitBranchLine::Invalid;
            }
            let mut arrow_seen = false;
            let mut i = 0usize;
            while i < rest.len() {
                let b = rest[i];
                if b == 0 || b == b'\t' || b == b'\r' {
                    return GitBranchLine::Invalid;
                }
                if b.is_ascii_whitespace() {
                    if !arrow_seen && i > 0 && i + 4 < rest.len() && &rest[i..i + 4] == b" -> " {
                        arrow_seen = true;
                        i += 4;
                        continue;
                    }
                    return GitBranchLine::Invalid;
                }
                i += 1;
            }
            if is_standard_git_branch_bytes(rest) {
                GitBranchLine::KeptBranch
            } else {
                GitBranchLine::OmittableBranch
            }
        }
        b'*' | b'+' if len > 2 && body[1] == b' ' => {
            if has_nul_tab_cr(body) {
                GitBranchLine::Invalid
            } else {
                GitBranchLine::KeptBranch
            }
        }
        _ => {
            if has_nul_tab_cr(body) {
                GitBranchLine::Invalid
            } else if is_git_ls_files_diagnostic_bytes(body) {
                GitBranchLine::Diagnostic
            } else {
                GitBranchLine::Invalid
            }
        }
    }
}

fn git_branch_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_branches = 0usize;
    let mut total_omittable = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_branch_line(line) {
            GitBranchLine::Invalid => return (input.to_owned(), 0),
            GitBranchLine::Empty | GitBranchLine::Diagnostic => {}
            GitBranchLine::KeptBranch => {
                total_branches += 1;
            }
            GitBranchLine::OmittableBranch => {
                total_branches += 1;
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_branches == 0
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        if classify_git_branch_line(line) == GitBranchLine::OmittableBranch
            && (!has_policy || !policy.protects(idx + 1, line))
        {
            seen_omittable += 1;
            if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                out.push_str(line);
            } else {
                omitted += 1;
            }
        } else {
            out.push_str(line);
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_branch_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_branch_line(line) {
            GitBranchLine::Invalid => return (input.to_owned(), 0),
            GitBranchLine::OmittableBranch if !has_policy || !policy.protects(idx + 1, line) => {
                if flushed_after_tail {
                    return git_branch_view_two_pass(input, policy, has_policy);
                }
                if head_kept < HEAD_ROWS {
                    head_kept += 1;
                    out.push_str(line);
                } else if tail.push(line) {
                    omitted += 1;
                }
            }
            _ => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitTagLine {
    Empty,
    Diagnostic,
    OmittableTag { multi_char: bool },
    Invalid,
}

#[inline]
fn classify_git_tag_line(line: &str) -> GitTagLine {
    let body = strip_crlf_bytes(line.as_bytes());
    if body.is_empty() {
        return GitTagLine::Empty;
    }
    if is_git_ls_files_diagnostic_bytes(body) {
        return if has_nul_tab_cr(body) {
            GitTagLine::Invalid
        } else {
            GitTagLine::Diagnostic
        };
    }
    if body.iter().any(|&b| b <= 0x20 || b == 0x7f) {
        return GitTagLine::Invalid;
    }
    GitTagLine::OmittableTag {
        multi_char: body.len() >= 2,
    }
}

fn git_tag_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_tags = 0usize;
    let mut total_omittable = 0usize;
    let mut has_multi_char_tag = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_tag_line(line) {
            GitTagLine::Invalid => return (input.to_owned(), 0),
            GitTagLine::Empty | GitTagLine::Diagnostic => {}
            GitTagLine::OmittableTag { multi_char } => {
                total_tags += 1;
                if multi_char {
                    has_multi_char_tag = true;
                }
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_tags == 0
        || !has_multi_char_tag
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        if matches!(classify_git_tag_line(line), GitTagLine::OmittableTag { .. })
            && (!has_policy || !policy.protects(idx + 1, line))
        {
            seen_omittable += 1;
            if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                out.push_str(line);
            } else {
                omitted += 1;
            }
        } else {
            out.push_str(line);
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_tag_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut has_multi_char_tag = false;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_tag_line(line) {
            GitTagLine::Invalid => return (input.to_owned(), 0),
            GitTagLine::OmittableTag { multi_char } => {
                if multi_char {
                    has_multi_char_tag = true;
                }
                if !has_policy || !policy.protects(idx + 1, line) {
                    if flushed_after_tail {
                        return git_tag_view_two_pass(input, policy, has_policy);
                    }
                    if head_kept < HEAD_ROWS {
                        head_kept += 1;
                        out.push_str(line);
                    } else if tail.push(line) {
                        omitted += 1;
                    }
                } else {
                    if tail.len > 0 {
                        tail.flush_to(&mut out);
                        flushed_after_tail = true;
                    }
                    out.push_str(line);
                }
            }
            GitTagLine::Empty | GitTagLine::Diagnostic => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if !has_multi_char_tag || omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitStashListLine {
    Empty,
    Diagnostic,
    OmittableEntry,
    Invalid,
}

#[inline]
fn classify_git_stash_list_line(line: &str) -> GitStashListLine {
    let body = strip_crlf_bytes(line.as_bytes());
    if body.is_empty() {
        return GitStashListLine::Empty;
    }
    if let Some(rest) = body.strip_prefix(b"stash@{") {
        let mut i = 0usize;
        let len = rest.len();
        let mut found = false;
        while i < len {
            let b = rest[i];
            if b < 0x20 || b == 0x7f {
                return GitStashListLine::Invalid;
            }
            if b == b'}' && i + 1 < len && rest[i + 1] == b':' {
                if i == 0 || i + 2 >= len {
                    return GitStashListLine::Invalid;
                }
                found = true;
                i += 2;
                break;
            }
            i += 1;
        }
        if !found || has_ctrl_or_del(&rest[i..]) {
            return GitStashListLine::Invalid;
        }
        return GitStashListLine::OmittableEntry;
    }
    if is_git_ls_files_diagnostic_bytes(body) {
        return if has_nul_tab_cr(body) {
            GitStashListLine::Invalid
        } else {
            GitStashListLine::Diagnostic
        };
    }
    GitStashListLine::Invalid
}

fn git_stash_list_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_entries = 0usize;
    let mut total_omittable = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_stash_list_line(line) {
            GitStashListLine::Invalid => return (input.to_owned(), 0),
            GitStashListLine::Empty | GitStashListLine::Diagnostic => {}
            GitStashListLine::OmittableEntry => {
                total_entries += 1;
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_entries == 0
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        if classify_git_stash_list_line(line) == GitStashListLine::OmittableEntry
            && (!has_policy || !policy.protects(idx + 1, line))
        {
            seen_omittable += 1;
            if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                out.push_str(line);
            } else {
                omitted += 1;
            }
        } else {
            out.push_str(line);
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_stash_list_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_stash_list_line(line) {
            GitStashListLine::Invalid => return (input.to_owned(), 0),
            GitStashListLine::OmittableEntry if !has_policy || !policy.protects(idx + 1, line) => {
                if flushed_after_tail {
                    return git_stash_list_view_two_pass(input, policy, has_policy);
                }
                if head_kept < HEAD_ROWS {
                    head_kept += 1;
                    out.push_str(line);
                } else if tail.push(line) {
                    omitted += 1;
                }
            }
            _ => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitReflogLine {
    Empty,
    Diagnostic,
    OmittableEntry,
    Invalid,
}

#[inline]
fn classify_git_reflog_line(line: &str) -> GitReflogLine {
    let body = strip_crlf_bytes(line.as_bytes());
    let len = body.len();
    if len == 0 {
        return GitReflogLine::Empty;
    }
    if is_git_ls_files_diagnostic_bytes(body) {
        return if has_nul_tab_cr(body) {
            GitReflogLine::Invalid
        } else {
            GitReflogLine::Diagnostic
        };
    }
    // 1. Hex SHA (4..=64 ASCII hex digits) followed by ' '
    let mut i = 0usize;
    while i < len && body[i] != b' ' {
        if !body[i].is_ascii_hexdigit() || i >= 64 {
            return GitReflogLine::Invalid;
        }
        i += 1;
    }
    if i < 4 || i >= len {
        return GitReflogLine::Invalid;
    }
    i += 1; // skip ' '

    // 2. Non-empty ref name (no whitespace or control chars) followed by "@{"
    let ref_start = i;
    let mut found_at = false;
    while i < len {
        let b = body[i];
        if b == b'@' && i + 1 < len && body[i + 1] == b'{' {
            if i == ref_start {
                return GitReflogLine::Invalid;
            }
            found_at = true;
            i += 2;
            break;
        }
        if b <= 0x20 || b == 0x7f {
            return GitReflogLine::Invalid;
        }
        i += 1;
    }
    if !found_at {
        return GitReflogLine::Invalid;
    }

    // 3. Non-empty selector followed by "}:" and non-empty message
    let sel_start = i;
    let mut found_close = false;
    while i < len {
        let b = body[i];
        if b < 0x20 || b == 0x7f {
            return GitReflogLine::Invalid;
        }
        if b == b'}' && i + 1 < len && body[i + 1] == b':' {
            if i == sel_start || i + 2 >= len {
                return GitReflogLine::Invalid;
            }
            found_close = true;
            i += 2;
            break;
        }
        i += 1;
    }
    if !found_close || has_ctrl_or_del(&body[i..]) {
        return GitReflogLine::Invalid;
    }
    GitReflogLine::OmittableEntry
}

fn git_reflog_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_entries = 0usize;
    let mut total_omittable = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_reflog_line(line) {
            GitReflogLine::Invalid => return (input.to_owned(), 0),
            GitReflogLine::Empty | GitReflogLine::Diagnostic => {}
            GitReflogLine::OmittableEntry => {
                total_entries += 1;
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_entries == 0
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        if classify_git_reflog_line(line) == GitReflogLine::OmittableEntry
            && (!has_policy || !policy.protects(idx + 1, line))
        {
            seen_omittable += 1;
            if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                out.push_str(line);
            } else {
                omitted += 1;
            }
        } else {
            out.push_str(line);
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_reflog_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_reflog_line(line) {
            GitReflogLine::Invalid => return (input.to_owned(), 0),
            GitReflogLine::OmittableEntry if !has_policy || !policy.protects(idx + 1, line) => {
                if flushed_after_tail {
                    return git_reflog_view_two_pass(input, policy, has_policy);
                }
                if head_kept < HEAD_ROWS {
                    head_kept += 1;
                    out.push_str(line);
                } else if tail.push(line) {
                    omitted += 1;
                }
            }
            _ => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitSubmoduleStatusLine {
    Empty,
    Diagnostic,
    DirtyEntry,
    CleanEntry,
    Invalid,
}

#[inline]
fn classify_git_submodule_status_line(line: &str) -> GitSubmoduleStatusLine {
    let body = strip_crlf_bytes(line.as_bytes());
    let len = body.len();
    if len == 0 {
        return GitSubmoduleStatusLine::Empty;
    }
    let prefix = body[0];
    if matches!(prefix, b' ' | b'-' | b'+' | b'U') {
        if prefix == b'U' && is_git_ls_files_diagnostic_bytes(body) {
            return if has_nul_tab_cr(body) {
                GitSubmoduleStatusLine::Invalid
            } else {
                GitSubmoduleStatusLine::Diagnostic
            };
        }
        let sha_end = if len > 42 && body[41] == b' ' {
            41
        } else if len > 66 && body[65] == b' ' {
            65
        } else {
            return GitSubmoduleStatusLine::Invalid;
        };
        if !body[1..sha_end].iter().all(|b| b.is_ascii_hexdigit()) {
            return GitSubmoduleStatusLine::Invalid;
        }
        let path = &body[sha_end + 1..];
        if path.is_empty() || path[0] == b' ' || has_ctrl_or_del(path) {
            return GitSubmoduleStatusLine::Invalid;
        }
        return if prefix == b' ' {
            GitSubmoduleStatusLine::CleanEntry
        } else {
            GitSubmoduleStatusLine::DirtyEntry
        };
    }
    if is_git_ls_files_diagnostic_bytes(body) {
        return if has_nul_tab_cr(body) {
            GitSubmoduleStatusLine::Invalid
        } else {
            GitSubmoduleStatusLine::Diagnostic
        };
    }
    GitSubmoduleStatusLine::Invalid
}

fn git_submodule_status_view_two_pass(
    input: &str,
    policy: &Policy,
    has_policy: bool,
) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_entries = 0usize;
    let mut total_omittable = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_submodule_status_line(line) {
            GitSubmoduleStatusLine::Invalid => return (input.to_owned(), 0),
            GitSubmoduleStatusLine::Empty | GitSubmoduleStatusLine::Diagnostic => {}
            GitSubmoduleStatusLine::DirtyEntry => {
                total_entries += 1;
            }
            GitSubmoduleStatusLine::CleanEntry => {
                total_entries += 1;
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_entries == 0
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        if classify_git_submodule_status_line(line) == GitSubmoduleStatusLine::CleanEntry
            && (!has_policy || !policy.protects(idx + 1, line))
        {
            seen_omittable += 1;
            if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                out.push_str(line);
            } else {
                omitted += 1;
            }
        } else {
            out.push_str(line);
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitWorktreeListLine {
    Empty,
    Diagnostic,
    NormalEntry,
    SpecialEntry,
    Invalid,
}

#[inline]
fn parse_worktree_path_and_sha(prefix: &[u8]) -> bool {
    let Some(last_space) = prefix.iter().rposition(|&b| b == b' ') else {
        return false;
    };
    let sha = &prefix[last_space + 1..];
    if !(7..=64).contains(&sha.len()) || !sha.iter().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let path = prefix[..last_space].trim_ascii_end();
    !path.is_empty() && path[0] != b' '
}

#[inline]
fn classify_git_worktree_list_line(line: &str) -> GitWorktreeListLine {
    let body = strip_crlf_bytes(line.as_bytes());
    if body.is_empty() {
        return GitWorktreeListLine::Empty;
    }
    if has_ctrl_or_del(body) {
        return GitWorktreeListLine::Invalid;
    }
    if is_git_ls_files_diagnostic_bytes(body) {
        return GitWorktreeListLine::Diagnostic;
    }
    if body[0] == b' ' {
        return GitWorktreeListLine::Invalid;
    }

    let mut rest = body;
    let mut special = false;
    for _ in 0..2 {
        if let Some(stripped) = rest.strip_suffix(b" prunable") {
            rest = stripped;
            special = true;
        } else if let Some(stripped) = rest.strip_suffix(b" locked") {
            rest = stripped;
            special = true;
        } else {
            break;
        }
    }

    if let Some(prefix) = rest.strip_suffix(b" (bare)") {
        let path = prefix.trim_ascii_end();
        return if !path.is_empty() && path[0] != b' ' {
            GitWorktreeListLine::SpecialEntry
        } else {
            GitWorktreeListLine::Invalid
        };
    }

    if let Some(prefix) = rest
        .strip_suffix(b" (detached HEAD)")
        .or_else(|| rest.strip_suffix(b" (error)"))
    {
        return if parse_worktree_path_and_sha(prefix) {
            GitWorktreeListLine::SpecialEntry
        } else {
            GitWorktreeListLine::Invalid
        };
    }

    if let Some(before_close) = rest.strip_suffix(b"]")
        && let Some(open_pos) = before_close.iter().rposition(|&b| b == b'[')
        && open_pos >= 2
        && before_close[open_pos - 1] == b' '
    {
        let branch = &before_close[open_pos + 1..];
        if !branch.is_empty()
            && !branch.iter().any(|&b| b == b' ' || b == b'[' || b == b']')
            && parse_worktree_path_and_sha(&before_close[..open_pos - 1])
        {
            return if special {
                GitWorktreeListLine::SpecialEntry
            } else {
                GitWorktreeListLine::NormalEntry
            };
        }
    }

    GitWorktreeListLine::Invalid
}

fn git_worktree_list_view_two_pass(
    input: &str,
    policy: &Policy,
    has_policy: bool,
) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_entries = 0usize;
    let mut total_omittable = 0usize;
    let mut seen_first_entry = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_worktree_list_line(line) {
            GitWorktreeListLine::Invalid => return (input.to_owned(), 0),
            GitWorktreeListLine::Empty | GitWorktreeListLine::Diagnostic => {}
            GitWorktreeListLine::SpecialEntry => {
                total_entries += 1;
                seen_first_entry = true;
            }
            GitWorktreeListLine::NormalEntry => {
                total_entries += 1;
                if !seen_first_entry {
                    seen_first_entry = true;
                } else if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_entries == 0
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_first = false;
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_worktree_list_line(line) {
            GitWorktreeListLine::SpecialEntry => {
                seen_first = true;
                out.push_str(line);
            }
            GitWorktreeListLine::NormalEntry => {
                if !seen_first {
                    seen_first = true;
                    out.push_str(line);
                } else if !has_policy || !policy.protects(idx + 1, line) {
                    seen_omittable += 1;
                    if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                        out.push_str(line);
                    } else {
                        omitted += 1;
                    }
                } else {
                    out.push_str(line);
                }
            }
            _ => out.push_str(line),
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_worktree_list_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut seen_first_entry = false;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_worktree_list_line(line) {
            GitWorktreeListLine::Invalid => return (input.to_owned(), 0),
            GitWorktreeListLine::NormalEntry => {
                if !seen_first_entry {
                    seen_first_entry = true;
                    if tail.len > 0 {
                        tail.flush_to(&mut out);
                        flushed_after_tail = true;
                    }
                    out.push_str(line);
                } else if !has_policy || !policy.protects(idx + 1, line) {
                    if flushed_after_tail {
                        return git_worktree_list_view_two_pass(input, policy, has_policy);
                    }
                    if head_kept < HEAD_ROWS {
                        head_kept += 1;
                        out.push_str(line);
                    } else if tail.push(line) {
                        omitted += 1;
                    }
                } else {
                    if tail.len > 0 {
                        tail.flush_to(&mut out);
                        flushed_after_tail = true;
                    }
                    out.push_str(line);
                }
            }
            GitWorktreeListLine::SpecialEntry => {
                seen_first_entry = true;
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
            GitWorktreeListLine::Empty | GitWorktreeListLine::Diagnostic => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

#[inline]
fn has_ctrl_except_tab(b: &[u8]) -> bool {
    b.iter().any(|&c| (c < 0x20 && c != b'\t') || c == 0x7f)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitRemoteLine {
    Empty,
    Diagnostic,
    PriorityEntry,
    NormalEntry,
    Invalid,
}

#[inline]
fn classify_git_remote_line(line: &str) -> GitRemoteLine {
    let body = strip_crlf_bytes(line.as_bytes());
    if body.is_empty() {
        return GitRemoteLine::Empty;
    }
    if has_ctrl_except_tab(body) {
        return GitRemoteLine::Invalid;
    }
    if is_git_ls_files_diagnostic_bytes(body) {
        return GitRemoteLine::Diagnostic;
    }
    let Some(tab_pos) = body.iter().position(|&b| b == b'\t') else {
        return GitRemoteLine::Invalid;
    };
    let name = &body[..tab_pos];
    if name.is_empty() || name.iter().any(|&b| b == b' ' || b == b'\t') {
        return GitRemoteLine::Invalid;
    }
    let rest = &body[tab_pos + 1..];
    let Some(url) = rest
        .strip_suffix(b" (fetch)")
        .or_else(|| rest.strip_suffix(b" (push)"))
    else {
        return GitRemoteLine::Invalid;
    };
    if url.is_empty() || url[0] == b' ' || url[url.len() - 1] == b' ' || url.contains(&b'\t') {
        return GitRemoteLine::Invalid;
    }
    if name == b"origin" || name == b"upstream" {
        GitRemoteLine::PriorityEntry
    } else {
        GitRemoteLine::NormalEntry
    }
}

fn git_remote_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_entries = 0usize;
    let mut total_omittable = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_remote_line(line) {
            GitRemoteLine::Invalid => return (input.to_owned(), 0),
            GitRemoteLine::Empty | GitRemoteLine::Diagnostic => {}
            GitRemoteLine::PriorityEntry => {
                total_entries += 1;
            }
            GitRemoteLine::NormalEntry => {
                total_entries += 1;
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_entries == 0
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_remote_line(line) {
            GitRemoteLine::NormalEntry if !has_policy || !policy.protects(idx + 1, line) => {
                seen_omittable += 1;
                if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                    out.push_str(line);
                } else {
                    omitted += 1;
                }
            }
            _ => out.push_str(line),
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_remote_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_remote_line(line) {
            GitRemoteLine::Invalid => return (input.to_owned(), 0),
            GitRemoteLine::NormalEntry => {
                if !has_policy || !policy.protects(idx + 1, line) {
                    if flushed_after_tail {
                        return git_remote_view_two_pass(input, policy, has_policy);
                    }
                    if head_kept < HEAD_ROWS {
                        head_kept += 1;
                        out.push_str(line);
                    } else if tail.push(line) {
                        omitted += 1;
                    }
                } else {
                    if tail.len > 0 {
                        tail.flush_to(&mut out);
                        flushed_after_tail = true;
                    }
                    out.push_str(line);
                }
            }
            GitRemoteLine::PriorityEntry | GitRemoteLine::Empty | GitRemoteLine::Diagnostic => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitShowRefLine {
    Empty,
    Diagnostic,
    Important,
    Entry,
    Invalid,
}

#[inline]
fn is_important_git_show_ref(refname: &[u8]) -> bool {
    matches!(
        refname,
        b"HEAD"
            | b"refs/heads/main"
            | b"refs/heads/master"
            | b"refs/heads/dev"
            | b"refs/heads/develop"
    )
}

#[inline]
fn classify_git_show_ref_line(line: &str) -> GitShowRefLine {
    let body = strip_crlf_bytes(line.as_bytes());
    if body.is_empty() {
        return GitShowRefLine::Empty;
    }
    if has_ctrl_except_tab(body) || body.contains(&b'\t') {
        return GitShowRefLine::Invalid;
    }
    if is_git_ls_files_diagnostic_bytes(body) {
        return GitShowRefLine::Diagnostic;
    }
    let oid_len = body.iter().take_while(|b| b.is_ascii_hexdigit()).count();
    if oid_len != 40 && oid_len != 64 {
        return GitShowRefLine::Invalid;
    }
    if body.get(oid_len) != Some(&b' ') {
        return GitShowRefLine::Invalid;
    }
    let refname = &body[oid_len + 1..];
    if refname.is_empty() || refname.iter().any(|b| b.is_ascii_whitespace()) {
        return GitShowRefLine::Invalid;
    }
    if refname != b"HEAD" && !refname.starts_with(b"refs/") {
        return GitShowRefLine::Invalid;
    }
    if is_important_git_show_ref(refname) {
        GitShowRefLine::Important
    } else {
        GitShowRefLine::Entry
    }
}

fn git_show_ref_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_entries = 0usize;
    let mut total_omittable = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_show_ref_line(line) {
            GitShowRefLine::Invalid => return (input.to_owned(), 0),
            GitShowRefLine::Empty | GitShowRefLine::Diagnostic | GitShowRefLine::Important => {}
            GitShowRefLine::Entry => {
                total_entries += 1;
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_entries == 0
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_show_ref_line(line) {
            GitShowRefLine::Entry if !has_policy || !policy.protects(idx + 1, line) => {
                seen_omittable += 1;
                if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                    out.push_str(line);
                } else {
                    omitted += 1;
                }
            }
            _ => out.push_str(line),
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_show_ref_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_show_ref_line(line) {
            GitShowRefLine::Invalid => return (input.to_owned(), 0),
            GitShowRefLine::Entry => {
                if !has_policy || !policy.protects(idx + 1, line) {
                    if flushed_after_tail {
                        return git_show_ref_view_two_pass(input, policy, has_policy);
                    }
                    if head_kept < HEAD_ROWS {
                        head_kept += 1;
                        out.push_str(line);
                    } else if tail.push(line) {
                        omitted += 1;
                    }
                } else {
                    if tail.len > 0 {
                        tail.flush_to(&mut out);
                        flushed_after_tail = true;
                    }
                    out.push_str(line);
                }
            }
            GitShowRefLine::Empty | GitShowRefLine::Diagnostic | GitShowRefLine::Important => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitLsRemoteLine {
    Empty,
    Diagnostic,
    Important,
    Entry,
    Invalid,
}

#[inline]
fn is_git_ls_remote_header(body: &[u8]) -> bool {
    body.len() > 5 && body.starts_with(b"From ") && !body.contains(&b'\t')
}

#[inline]
fn classify_git_ls_remote_line(line: &str) -> GitLsRemoteLine {
    let body = strip_crlf_bytes(line.as_bytes());
    if body.is_empty() {
        return GitLsRemoteLine::Empty;
    }
    if has_ctrl_except_tab(body) {
        return GitLsRemoteLine::Invalid;
    }
    if is_git_ls_files_diagnostic_bytes(body) || is_git_ls_remote_header(body) {
        return GitLsRemoteLine::Diagnostic;
    }
    let oid_len = body.iter().take_while(|b| b.is_ascii_hexdigit()).count();
    if oid_len != 40 && oid_len != 64 {
        return GitLsRemoteLine::Invalid;
    }
    if body.get(oid_len) != Some(&b'\t') {
        return GitLsRemoteLine::Invalid;
    }
    let refname = &body[oid_len + 1..];
    if refname.is_empty() || refname.iter().any(|b| b.is_ascii_whitespace()) {
        return GitLsRemoteLine::Invalid;
    }
    if refname != b"HEAD" && !refname.starts_with(b"refs/") {
        return GitLsRemoteLine::Invalid;
    }
    if is_important_git_show_ref(refname) {
        GitLsRemoteLine::Important
    } else {
        GitLsRemoteLine::Entry
    }
}

fn git_ls_remote_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_entries = 0usize;
    let mut total_omittable = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_ls_remote_line(line) {
            GitLsRemoteLine::Invalid => return (input.to_owned(), 0),
            GitLsRemoteLine::Empty | GitLsRemoteLine::Diagnostic | GitLsRemoteLine::Important => {}
            GitLsRemoteLine::Entry => {
                total_entries += 1;
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_entries == 0
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_ls_remote_line(line) {
            GitLsRemoteLine::Entry if !has_policy || !policy.protects(idx + 1, line) => {
                seen_omittable += 1;
                if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                    out.push_str(line);
                } else {
                    omitted += 1;
                }
            }
            _ => out.push_str(line),
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_ls_remote_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_ls_remote_line(line) {
            GitLsRemoteLine::Invalid => return (input.to_owned(), 0),
            GitLsRemoteLine::Entry => {
                if !has_policy || !policy.protects(idx + 1, line) {
                    if flushed_after_tail {
                        return git_ls_remote_view_two_pass(input, policy, has_policy);
                    }
                    if head_kept < HEAD_ROWS {
                        head_kept += 1;
                        out.push_str(line);
                    } else if tail.push(line) {
                        omitted += 1;
                    }
                } else {
                    if tail.len > 0 {
                        tail.flush_to(&mut out);
                        flushed_after_tail = true;
                    }
                    out.push_str(line);
                }
            }
            GitLsRemoteLine::Empty | GitLsRemoteLine::Diagnostic | GitLsRemoteLine::Important => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if omitted == 0 {
        return (input.to_owned(), 0);
    }

    tail.flush_to(&mut out);
    (out, omitted)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitLsTreeLine {
    Empty,
    Diagnostic,
    Entry,
    Invalid,
}

#[inline]
fn classify_git_ls_tree_line(line: &str) -> GitLsTreeLine {
    let body = strip_crlf_bytes(line.as_bytes());
    if body.is_empty() {
        return GitLsTreeLine::Empty;
    }
    if has_ctrl_except_tab(body) {
        return GitLsTreeLine::Invalid;
    }
    if is_git_ls_files_diagnostic_bytes(body) {
        return GitLsTreeLine::Diagnostic;
    }
    let Some(tab_pos) = body.iter().position(|&b| b == b'\t') else {
        return GitLsTreeLine::Invalid;
    };
    let header = &body[..tab_pos];
    let path = &body[tab_pos + 1..];
    if path.is_empty() {
        return GitLsTreeLine::Invalid;
    }
    // Standard format: <6-digit octal mode> (blob|tree|commit) <40|64 hex oid>[ <size>]	<path>
    if header.len() < 7
        || !header[..6].iter().all(|&b| (b'0'..=b'7').contains(&b))
        || header[6] != b' '
    {
        return GitLsTreeLine::Invalid;
    }
    let rest = &header[7..];
    let after_type = if let Some(after) = rest.strip_prefix(b"blob ") {
        after
    } else if let Some(after) = rest.strip_prefix(b"tree ") {
        after
    } else if let Some(after) = rest.strip_prefix(b"commit ") {
        after
    } else {
        return GitLsTreeLine::Invalid;
    };
    let oid_len = after_type
        .iter()
        .take_while(|b| b.is_ascii_hexdigit())
        .count();
    if oid_len != 40 && oid_len != 64 {
        return GitLsTreeLine::Invalid;
    }
    let tail = &after_type[oid_len..];
    if tail.is_empty() {
        return GitLsTreeLine::Entry;
    }
    if tail[0] != b' ' {
        return GitLsTreeLine::Invalid;
    }
    let mut i = 1;
    while i < tail.len() && tail[i] == b' ' {
        i += 1;
    }
    let size_part = &tail[i..];
    if size_part == b"-" || (!size_part.is_empty() && size_part.iter().all(|b| b.is_ascii_digit()))
    {
        GitLsTreeLine::Entry
    } else {
        GitLsTreeLine::Invalid
    }
}

fn git_ls_tree_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_entries = 0usize;
    let mut total_omittable = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_ls_tree_line(line) {
            GitLsTreeLine::Invalid => return (input.to_owned(), 0),
            GitLsTreeLine::Empty | GitLsTreeLine::Diagnostic => {}
            GitLsTreeLine::Entry => {
                total_entries += 1;
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_entries == 0
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_ls_tree_line(line) {
            GitLsTreeLine::Entry if !has_policy || !policy.protects(idx + 1, line) => {
                seen_omittable += 1;
                if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                    out.push_str(line);
                } else {
                    omitted += 1;
                }
            }
            _ => out.push_str(line),
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_ls_tree_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_ls_tree_line(line) {
            GitLsTreeLine::Invalid => return (input.to_owned(), 0),
            GitLsTreeLine::Entry => {
                if !has_policy || !policy.protects(idx + 1, line) {
                    if flushed_after_tail {
                        return git_ls_tree_view_two_pass(input, policy, has_policy);
                    }
                    if head_kept < HEAD_ROWS {
                        head_kept += 1;
                        out.push_str(line);
                    } else if tail.push(line) {
                        omitted += 1;
                    }
                } else {
                    if tail.len > 0 {
                        tail.flush_to(&mut out);
                        flushed_after_tail = true;
                    }
                    out.push_str(line);
                }
            }
            GitLsTreeLine::Empty | GitLsTreeLine::Diagnostic => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum GitShortlogLine {
    Empty,
    Diagnostic,
    Entry,
    Invalid,
}

#[inline]
fn classify_git_shortlog_line(line: &str) -> GitShortlogLine {
    let body = strip_crlf_bytes(line.as_bytes());
    if body.is_empty() {
        return GitShortlogLine::Empty;
    }
    if has_ctrl_except_tab(body) {
        return GitShortlogLine::Invalid;
    }
    if is_git_ls_files_diagnostic_bytes(body) {
        return GitShortlogLine::Diagnostic;
    }
    let mut i = 0;
    while i < body.len() && body[i] == b' ' {
        i += 1;
    }
    let digit_start = i;
    while i < body.len() && body[i].is_ascii_digit() {
        i += 1;
    }
    if i == digit_start || i >= body.len() || body[i] != b'\t' {
        return GitShortlogLine::Invalid;
    }
    let author = &body[i + 1..];
    if author.is_empty() || author.iter().all(|&b| b == b' ' || b == b'\t') {
        return GitShortlogLine::Invalid;
    }
    GitShortlogLine::Entry
}

fn git_shortlog_view_two_pass(input: &str, policy: &Policy, has_policy: bool) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let mut total_lines = 0usize;
    let mut total_entries = 0usize;
    let mut total_omittable = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        total_lines += 1;
        match classify_git_shortlog_line(line) {
            GitShortlogLine::Invalid => return (input.to_owned(), 0),
            GitShortlogLine::Empty | GitShortlogLine::Diagnostic => {}
            GitShortlogLine::Entry => {
                total_entries += 1;
                if !has_policy || !policy.protects(idx + 1, line) {
                    total_omittable += 1;
                }
            }
        }
    }

    if total_entries == 0
        || total_lines <= HEAD_ROWS + TAIL_ROWS
        || total_omittable <= HEAD_ROWS + TAIL_ROWS
    {
        return (input.to_owned(), 0);
    }

    let mut out = String::with_capacity(input.len().min(4096));
    let mut seen_omittable = 0usize;
    let mut omitted = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_shortlog_line(line) {
            GitShortlogLine::Entry if !has_policy || !policy.protects(idx + 1, line) => {
                seen_omittable += 1;
                if seen_omittable <= HEAD_ROWS || seen_omittable > total_omittable - TAIL_ROWS {
                    out.push_str(line);
                } else {
                    omitted += 1;
                }
            }
            _ => out.push_str(line),
        }
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        (out, omitted)
    }
}

fn git_shortlog_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_shortlog_line(line) {
            GitShortlogLine::Invalid => return (input.to_owned(), 0),
            GitShortlogLine::Entry => {
                if !has_policy || !policy.protects(idx + 1, line) {
                    if flushed_after_tail {
                        return git_shortlog_view_two_pass(input, policy, has_policy);
                    }
                    if head_kept < HEAD_ROWS {
                        head_kept += 1;
                        out.push_str(line);
                    } else if tail.push(line) {
                        omitted += 1;
                    }
                } else {
                    if tail.len > 0 {
                        tail.flush_to(&mut out);
                        flushed_after_tail = true;
                    }
                    out.push_str(line);
                }
            }
            GitShortlogLine::Empty | GitShortlogLine::Diagnostic => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

fn git_submodule_status_view(input: &str, policy: &Policy) -> (String, usize) {
    const HEAD_ROWS: usize = 8;
    const TAIL_ROWS: usize = 4;

    let has_policy = !policy.protected.is_empty() || !policy.keep.is_empty();
    let mut out = String::with_capacity(input.len().min(4096));
    let mut omitted = 0usize;
    let mut head_kept = 0usize;
    let mut tail = TailRing::<TAIL_ROWS>::new();
    let mut flushed_after_tail = false;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        match classify_git_submodule_status_line(line) {
            GitSubmoduleStatusLine::Invalid => return (input.to_owned(), 0),
            GitSubmoduleStatusLine::CleanEntry
                if !has_policy || !policy.protects(idx + 1, line) =>
            {
                if flushed_after_tail {
                    return git_submodule_status_view_two_pass(input, policy, has_policy);
                }
                if head_kept < HEAD_ROWS {
                    head_kept += 1;
                    out.push_str(line);
                } else if tail.push(line) {
                    omitted += 1;
                }
            }
            _ => {
                if tail.len > 0 {
                    tail.flush_to(&mut out);
                    flushed_after_tail = true;
                }
                out.push_str(line);
            }
        }
    }

    if omitted == 0 {
        return (input.to_owned(), 0);
    }
    tail.flush_to(&mut out);
    (out, omitted)
}

#[cfg(test)]
mod fast_path_tests {
    use super::*;
    use regex::Regex;

    #[test]
    fn parse_pytest_pass_matches_reference_regex_on_edge_cases() {
        let re = Regex::new(r"^([^\r\n]+::[^\r\n]+) PASSED(?: +\[ *\d+%\])?$").unwrap();
        let cases = [
            "tests/a.py::test_x PASSED",
            "tests/a.py::test_x PASSED [ 50%]",
            "tests/a.py::test_x PASSED   [100%]",
            "tests/a.py::TestA::test_b[1-2] PASSED [  5%]",
            "tests/a.py::test_x PASSED [50%]",
            "tests/a.py::test_x PASSED[50%]",
            "tests/a.py::test_x PASSED []",
            "tests/a.py::test_x PASSED [abc%]",
            "tests/a.py::test_x FAILED [ 50%]",
            "::test_x PASSED",
            "tests/a.py:: PASSED",
            "no_colons PASSED",
            "tests/a.py::test_x PASSED  PASSED [ 10%]",
            "tests/a.py::test_x\r PASSED",
            "",
        ];
        for case in cases {
            let expected = re.captures(case).and_then(|c| c.get(1)).map(|m| m.as_str());
            assert_eq!(parse_pytest_pass(case), expected, "case={case:?}");
        }
    }

    #[test]
    fn is_test_ok_matches_reference_regex_on_edge_cases() {
        let ok_re = Regex::new(r"^test [^\r\n]+ \.\.\. ok$").unwrap();
        let cases = [
            "test foo::bar ... ok",
            "test a ... ok",
            "test  ... ok",
            "test ... ok",
            "test foo ... ignored, ends in ... ok",
            "test foo ... ignored",
            "test foo ... FAILED",
            "test foo\rbar ... ok",
            "  test foo ... ok",
            "",
        ];
        for case in cases {
            let expected = ok_re.is_match(case) && !is_cargo_test_ignored(case);
            assert_eq!(is_test_ok(case), expected, "case={case:?}");
        }
    }

    #[test]
    fn zero_regex_diagnostics_vitest_git_and_npm_match_reference_regexes() {
        let tsc_re =
            Regex::new(r"^(\S[^\r\n]*?\(\d+,\d+\)): ((?:error|warning) TS\d+: \S[^\r\n]*)$")
                .unwrap();
        for case in [
            "src/a.ts(3,5): error TS2322: Type 'string' is not assignable",
            "src/a (1).ts(10,20): warning TS1005: expected",
            "(1,2): error TS1: x",
            " src/a.ts(3,5): error TS2322: leading space",
            "src/a.ts(3,): error TS2322: missing col",
            "src/a.ts(3,5): error TS: missing code",
            "src/a.ts(3,5): error TS2322:  leading space in msg",
            "src/a.ts(1,2): nope(3,4): error TS99: second parens",
            "",
        ] {
            let expected = tsc_re
                .captures(case)
                .map(|c| (c.get(1).unwrap().as_str(), c.get(2).unwrap().as_str()));
            assert_eq!(parse_tsc_diagnostic(case), expected, "tsc case={case:?}");
        }

        let mypy_re =
            Regex::new(r"^(\S[^\r\n]*?:\d+(?::\d+)?): ((?:error|warning): \S[^\r\n]*)$").unwrap();
        for case in [
            "pkg/mod.py:42: error: Incompatible types  [assignment]",
            "pkg/mod.py:42:10: warning: Unused ignore",
            ":42: error: empty path",
            " pkg/mod.py:42: error: leading space",
            "pkg/mod.py:42: note: See docs",
            "pkg/mod.py:42: error:  leading space in msg",
            "",
        ] {
            let expected = mypy_re
                .captures(case)
                .map(|c| (c.get(1).unwrap().as_str(), c.get(2).unwrap().as_str()));
            assert_eq!(parse_mypy_diagnostic(case), expected, "mypy case={case:?}");
        }

        let eslint_re = Regex::new(r"^( +)(\d+:\d+) +((?:error|warning) {2,}\S[^\r\n]*)$").unwrap();
        for case in [
            "  12:5  error    Unexpected var  no-var",
            "    1:1  warning  Unused  no-unused-vars",
            "12:5  error  no leading indent",
            "  12:5  error only one space",
            "  12:  error  missing col",
            "  12:5  info  bad severity",
            "",
        ] {
            let expected = eslint_re.captures(case).map(|c| {
                (
                    c.get(1).unwrap().as_str(),
                    c.get(2).unwrap().as_str(),
                    c.get(3).unwrap().as_str(),
                )
            });
            assert_eq!(parse_eslint_problem(case), expected, "eslint case={case:?}");
        }

        let vitest_re = Regex::new(r"^\s*[✓✔] .+ \(\d+ tests?\) \d+(?:\.\d+)?m?s$").unwrap();
        for case in [
            " ✓ src/math.test.ts (3 tests) 12ms",
            "   ✔ src/one.test.ts (1 test) 1.25s",
            "✓ (2 tests) 4ms",
            " ✓ src/x.test.ts (0 tests) 0ms",
            " ✓ src/x.test.ts (2 tests) .5ms",
            " × src/fail.test.ts (2 tests) 12ms",
            "",
        ] {
            assert_eq!(
                is_vitest_pass(case),
                vitest_re.is_match(case),
                "vitest case={case:?}"
            );
        }

        let hunk_re = Regex::new(r"^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@").unwrap();
        for case in [
            "@@ -1,5 +1,7 @@ fn main()",
            "@@ -1 +1,0 @@",
            "@@ -0,0 +1,3 @@",
            "@@@ -1,2 -1,2 +1,3 @@@",
            "@@ -1, +1,2 @@",
            "@@ -1,2 +1,2 @",
            "",
        ] {
            let expected = hunk_re.captures(case).map(|c| {
                let f = |k: usize| c.get(k).map_or(Some(1), |m| m.as_str().parse().ok());
                (f(1), f(2))
            });
            assert_eq!(parse_git_hunk(case), expected, "hunk case={case:?}");
        }

        let index_re =
            Regex::new(r"^index [0-9a-f]{7,64}\.\.[0-9a-f]{7,64}(?: [0-7]{6})?$").unwrap();
        for case in [
            "index 1234567..89abcdef 100644",
            "index 1234567..89abcdef",
            "index 123456..89abcdef 100644",
            "index 1234567..89abcdef 100648",
            "index 1234567..89ABCDEF 100644",
            "",
        ] {
            assert_eq!(
                is_git_index(case),
                index_re.is_match(case),
                "index case={case:?}"
            );
        }

        let commit_re =
            Regex::new(r"^commit ([0-9a-f]{40}|[0-9a-f]{64})((?: \([^\r\n]*\))?)$").unwrap();
        let sha40 = "a".repeat(40);
        let sha64 = "b".repeat(64);
        for case in [
            format!("commit {sha40}"),
            format!("commit {sha40} (HEAD -> main)"),
            format!("commit {sha64} (tag: v1.0)"),
            format!("commit {} extra", sha40),
            format!("commit {} (unclosed", sha40),
            "commit 1234567".to_owned(),
            String::new(),
        ] {
            let expected = commit_re
                .captures(&case)
                .map(|c| (c.get(1).unwrap().as_str(), c.get(2).unwrap().as_str()));
            assert_eq!(parse_git_commit(&case), expected, "commit case={case:?}");
        }

        let npm_re = Regex::new(
            r"^npm http (?:fetch (?:GET|HEAD|POST|PUT) (?:2\d\d|304) [^\s]+|cache [^\s]+)(?: [^\r\n]*)?$",
        )
        .unwrap();
        for case in [
            "npm http fetch GET 200 https://registry.npmjs.org/chalk 42ms (cache hit)",
            "npm http fetch GET 304 https://registry.npmjs.org/chalk 12ms",
            "npm http fetch GET 404 https://registry.npmjs.org/missing 12ms",
            "npm http cache https://registry.npmjs.org/chalk 1ms",
            "npm http fetch DELETE 200 https://registry.npmjs.org/x 1ms",
            "npm http fetch GET 200 https://registry.npmjs.org/x\t42ms",
            "npm http fetch GET 200 ",
            "",
        ] {
            assert_eq!(
                is_npm_http_ok(case),
                npm_re.is_match(case),
                "npm case={case:?}"
            );
        }
    }

    #[test]
    fn zero_regex_pnpm_dotnet_and_trace_parsers_match_reference_regexes() {
        let pnpm_prog = Regex::new(
            r"^Progress: resolved \d+, reused \d+, downloaded \d+, added \d+(?:, done)?$",
        )
        .unwrap();
        for case in [
            "Progress: resolved 12, reused 10, downloaded 2, added 12",
            "Progress: resolved 12, reused 10, downloaded 2, added 12, done",
            "Progress: resolved 12, reused 10, downloaded 2, added 12, extra",
            "Progress: resolved , reused 10, downloaded 2, added 12",
            "",
        ] {
            assert_eq!(is_pnpm_progress(case), pnpm_prog.is_match(case), "{case:?}");
        }

        let pnpm_bar = Regex::new(r"^[+\-↓↑]{10,}$").unwrap();
        for case in ["++++++++++", "++++---↓↑+", "+++++++++", "+++++x++++", ""] {
            assert_eq!(is_pnpm_bar(case), pnpm_bar.is_match(case), "{case:?}");
        }

        let dotnet_restore = Regex::new(
            r"^\s+(?:Determining projects to restore\.\.\.|All projects are up-to-date for restore\.|Restored [^\r\n]+ \(in [^)\r\n]+\)\.)$",
        )
        .unwrap();
        for case in [
            "  Determining projects to restore...",
            "  All projects are up-to-date for restore.",
            "  Restored /app/App.csproj (in 142 ms).",
            "Restored /app/App.csproj (in 142 ms).",
            "  Restored  (in 1 ms).",
            "  Restored /app/App.csproj (in ).",
            "  Restored /app/App.csproj (in 1)2 ms).",
            "",
        ] {
            assert_eq!(
                is_dotnet_restore(case),
                dotnet_restore.is_match(case),
                "{case:?}"
            );
        }

        let dotnet_passed = Regex::new(r"^\s+Passed \S[^\r\n]* \[[<\d][^\]\r\n]*\]$").unwrap();
        for case in [
            "  Passed App.Tests.Foo [4 ms]",
            "  Passed App.Tests.Bar [< 1 ms]",
            "  Passed App.Tests.Baz [ms]",
            "Passed App.Tests.Foo [4 ms]",
            "  Passed  App.Tests.Foo [4 ms]",
            "",
        ] {
            assert_eq!(
                is_dotnet_passed(case),
                dotnet_passed.is_match(case),
                "{case:?}"
            );
        }

        let dotnet_diag = Regex::new(r": (?:warning|error) [A-Za-z]+\d+: ").unwrap();
        for case in [
            "File.cs(11,25): warning CS8602: Dereference of null. [App.csproj]",
            "File.cs(11,25): error MSB3021: Unable to copy file.",
            "File.cs(11,25): warning 1234: numeric code",
            "File.cs(11,25): info CS8602: note",
            "plain text: no diagnostic",
            "",
        ] {
            assert_eq!(
                is_dotnet_diagnostic(case),
                dotnet_diag.is_match(case),
                "{case:?}"
            );
        }

        let trace_at = Regex::new(r"^\s+at \S[^\r\n]*$").unwrap();
        for case in [
            "    at foo (bar.js:1:1)",
            "\tat java.lang.Thread.run(Thread.java:833)",
            "at foo (bar.js:1:1)",
            "    at  ",
            "",
        ] {
            assert_eq!(is_trace_at(case), trace_at.is_match(case), "{case:?}");
        }

        let py_frame = Regex::new(r#"^  File "([^"]+)", line \d+, in [^\r\n]+$"#).unwrap();
        for case in [
            r#"  File "/usr/lib/python3.12/json/__init__.py", line 293, in loads"#,
            r#"  File "", line 1, in <module>"#,
            r#"  File "a.py", line abc, in f"#,
            r#"  File "a.py", line 1, in "#,
            "",
        ] {
            let expected = py_frame.captures(case).map(|c| c.get(1).unwrap().as_str());
            assert_eq!(parse_py_frame(case), expected, "{case:?}");
        }

        let rust_frame = Regex::new(r"^ *\d+: (?:0x[0-9a-f]+ - )?([^\s][^\r\n]*)$").unwrap();
        for case in [
            "   0: std::panicking::begin_panic_handler",
            "   1: 0x55f8a2b1c0 - core::panicking::panic_fmt",
            "  12: 0xABCDEF - UpperHex",
            "   2:  leading_space",
            "x: not_a_frame",
            "",
        ] {
            let expected = rust_frame
                .captures(case)
                .map(|c| c.get(1).unwrap().as_str());
            assert_eq!(parse_rust_frame(case), expected, "{case:?}");
        }

        let rust_at = Regex::new(r"^ +at [^\r\n]+$").unwrap();
        for case in [
            "             at /rustc/0123456789abcdef0123456789abcdef01234567/library/std/src/panicking.rs:645:5",
            "\tat /foo.rs:1",
            "at /foo.rs:1",
            "   at ",
            "",
        ] {
            assert_eq!(is_rust_at(case), rust_at.is_match(case), "{case:?}");
        }

        let node_lib = Regex::new(
            r"^\s+at (?:[^\r\n]* \()?(?:node:[^\r\n]*|[^\r\n]*[/\\]node_modules[/\\][^\r\n]*)$",
        )
        .unwrap();
        let jvm_lib = Regex::new(
            r"^\s+at (?:java|javax|jdk|sun|com\.sun|kotlin|kotlinx|scala)\.[^\s(]+\([^\r\n]*\)$",
        )
        .unwrap();
        let dotnet_lib = Regex::new(r"^\s+at (?:System|Microsoft)\.[^\r\n]+$").unwrap();
        for case in [
            "    at internal (node:internal/process/task_queues:95:5)",
            "    at node:internal/modules/cjs/loader:1100:10",
            "    at Layer.handle (/app/node_modules/express/lib/router/layer.js:95:5)",
            "    at Layer.handle (C:\\app\\node_modules\\express\\index.js:1:1)",
            "    at processRequest (/app/src/handler.js:42:15)",
            "    at java.base/java.lang.Thread.run(Thread.java:833)",
            "    at java.lang.Thread.run(Thread.java:833)",
            "    at com.sun.proxy.$Proxy0.invoke(Unknown Source)",
            "    at java.lang.Foo (Bar.java:1)",
            "    at System.Threading.Tasks.Task.Execute()",
            "    at Microsoft.AspNetCore.Hosting.Startup.Run()",
            "    at System.",
            "",
        ] {
            let after_at = strip_leading_ws(case).and_then(|s| s.strip_prefix("at "));
            assert_eq!(
                after_at.is_some_and(is_node_library_after_at),
                node_lib.is_match(case),
                "node {case:?}"
            );
            assert_eq!(
                after_at.is_some_and(is_jvm_library_after_at),
                jvm_lib.is_match(case),
                "jvm {case:?}"
            );
            assert_eq!(
                after_at.is_some_and(is_dotnet_library_after_at),
                dotnet_lib.is_match(case),
                "dotnet {case:?}"
            );
        }
    }

    #[test]
    fn zero_regex_pytest_cargo_pip_parsers_match_reference_regexes() {
        let re_pytest_rerun = Regex::new(r"^([^\r\n]+::[^\r\n]+) RERUN(?: +\[ *\d+%\])?$").unwrap();
        let re_pytest_dots = Regex::new(r"^(?:[^\s]+\.py +)?\.{3,}(?: +\[ *\d+%\])?$").unwrap();
        let re_xdist_pass =
            Regex::new(r"^\[gw\d+\] \[ *\d+%\] PASSED ([^\s][^\r\n]*::[^\r\n]*?) ?$").unwrap();
        let re_xdist_rerun =
            Regex::new(r"^\[gw\d+\] \[ *\d+%\] RERUN ([^\s][^\r\n]*::[^\r\n]*?) ?$").unwrap();
        let re_xdist_start = Regex::new(r"^([^\s\[][^\r\n]*::[^\r\n]*[^\s]) $").unwrap();
        let re_cargo_progress =
            Regex::new(r"^ *(Compiling|Checking) [^\s]+ v[0-9][^\s]*(?: \([^\r\n]+\))?$").unwrap();
        let re_cargo_result_ok = Regex::new(r"^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in \d+(?:\.\d+)?s$").unwrap();
        let re_cargo_ignored =
            Regex::new(r"^test [^\r\n]+ \.\.\. ignored(?:, [^\r\n]*)?$").unwrap();
        let re_cargo_running = Regex::new(r"^running (\d+) tests?$").unwrap();
        let re_cargo_target = Regex::new(r"^ *(?:Running (?:unittests )?[^\s]+ \([^\r\n]+\)|Running [^\s]*target[/\\][^\s]+|Doc-tests [^\s]+)$").unwrap();
        let re_cargo_failed = Regex::new(r"^test result: FAILED\. \d+ passed; \d+ failed; \d+ ignored; \d+ measured; \d+ filtered out(?:; finished in \d+(?:\.\d+)?s)?$").unwrap();
        let re_cargo_finished = Regex::new(r"^ *Finished [^\r\n]+$").unwrap();
        let re_pip_progress = Regex::new(
            r"^ +[━╸╺\-]+ [\d.]+/[\d.]+ [kMGT]?i?B [\d.]+ [kMGT]?i?B/s(?: +(?:eta +)?[\d:]+)?$",
        )
        .unwrap();
        let re_pip_metadata =
            Regex::new(r"^  (?:Downloading|Using cached) ([^\s]+)\.metadata(?: \([^()]*\))?$")
                .unwrap();
        let re_pip_file =
            Regex::new(r"^(?:Downloading|Using cached) ([^\s]+) \([^()]*\)$").unwrap();

        let cases = [
            "",
            "tests/a.py::test_x RERUN",
            "tests/a.py::test_x RERUN [ 50%]",
            "::test_x RERUN",
            "tests/a.py ... [ 10%]",
            "....",
            "..",
            "[gw0] [ 50%] PASSED tests/a.py::test_x ",
            "[gw12] [100%] PASSED tests/a.py::test_x",
            "[gw0] [ 50%] RERUN tests/a.py::test_x ",
            "tests/a.py::test_x ",
            "[gw0]::test_x ",
            "   Compiling serde v1.0.210",
            "    Checking nikyu-core v0.1.1 (/work/crates/core)",
            "   Compiling bad vxyz",
            "test result: ok. 49 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.04s",
            "test result: ok. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1s",
            "test foo::bar ... ignored",
            "test foo::bar ... ignored, slow",
            "test  ... ignored",
            "running 1 test",
            "running 42 tests",
            "running 0 tests",
            "     Running unittests src/lib.rs (target/debug/deps/foo-123)",
            "     Running target/debug/deps/foo-123",
            "   Doc-tests nikyu_core",
            "test result: FAILED. 10 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.2s",
            "test result: FAILED. 10 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out",
            "    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.23s",
            "   ━━━━━━ 64.9/64.9 kB 12.4 MB/s eta 0:00:00",
            "   ------ 1.0/2.0 MiB 500 KiB/s 0:01",
            "  Downloading req-1.0.whl.metadata (4.6 kB)",
            "  Using cached urllib3-2.2.whl.metadata",
            "Downloading req-1.0.whl (64 kB)",
            "Using cached urllib3-2.2.whl (126 kB)",
        ];

        for s in cases {
            assert_eq!(
                parse_pytest_rerun(s),
                re_pytest_rerun
                    .captures(s)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str()),
                "pytest_rerun: {s:?}"
            );
            assert_eq!(
                is_pytest_dots(s),
                re_pytest_dots.is_match(s),
                "pytest_dots: {s:?}"
            );
            assert_eq!(
                parse_xdist_status(s, "PASSED"),
                re_xdist_pass
                    .captures(s)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str()),
                "xdist_pass: {s:?}"
            );
            assert_eq!(
                parse_xdist_status(s, "RERUN"),
                re_xdist_rerun
                    .captures(s)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str()),
                "xdist_rerun: {s:?}"
            );
            assert_eq!(
                parse_xdist_start(s),
                re_xdist_start
                    .captures(s)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str()),
                "xdist_start: {s:?}"
            );
            assert_eq!(
                parse_cargo_progress(s),
                re_cargo_progress.captures(s).map(|c| &c[1] == "Checking"),
                "cargo_progress: {s:?}"
            );
            assert_eq!(
                parse_cargo_result_ok(s),
                re_cargo_result_ok.captures(s).map(|c| [
                    c[1].parse().unwrap(),
                    c[2].parse().unwrap(),
                    c[3].parse().unwrap(),
                    c[4].parse().unwrap()
                ]),
                "cargo_result_ok: {s:?}"
            );
            assert_eq!(
                is_cargo_test_ignored(s),
                re_cargo_ignored.is_match(s),
                "cargo_ignored: {s:?}"
            );
            assert_eq!(
                parse_cargo_running_tests(s),
                re_cargo_running.captures(s).map(|c| c[1].parse().unwrap()),
                "cargo_running: {s:?}"
            );
            assert_eq!(
                is_cargo_test_target(s),
                re_cargo_target.is_match(s),
                "cargo_target: {s:?}"
            );
            assert_eq!(
                is_cargo_result_failed(s),
                re_cargo_failed.is_match(s),
                "cargo_failed: {s:?}"
            );
            assert_eq!(
                is_cargo_finished(s),
                re_cargo_finished.is_match(s),
                "cargo_finished: {s:?}"
            );
            assert_eq!(
                is_pip_progress(s),
                re_pip_progress.is_match(s),
                "pip_progress: {s:?}"
            );
            assert_eq!(
                parse_pip_metadata(s),
                re_pip_metadata
                    .captures(s)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str()),
                "pip_metadata: {s:?}"
            );
            assert_eq!(
                parse_pip_file(s),
                re_pip_file
                    .captures(s)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str()),
                "pip_file: {s:?}"
            );
        }
    }

    #[test]
    fn final_five_zero_regex_parsers_match_original_regexes() {
        let re_npm_dep = Regex::new(r"^npm warn deprecated (\S+@\S*): (\S[^\r\n]*)$").unwrap();
        let re_npm_fund = Regex::new(r"^\d+ packages? (?:is|are) looking for funding$").unwrap();
        let re_yarn_dep = Regex::new(r"^warning ((?:\S+ > )*\S+@[^\s:]+): (\S[^\r\n]*)$").unwrap();
        let re_py_lib = Regex::new(
            r"(?i)[/\\](?:site|dist)-packages[/\\]|^<frozen |[/\\]lib[/\\]python3[\d.]*[/\\]|[/\\]python3\d*[/\\]lib[/\\]|[/\\]pythoncore-[^/\\]+[/\\]lib[/\\]",
        )
        .unwrap();
        let re_rust_lib_path =
            Regex::new(r"[/\\]rustc[/\\][0-9a-f]{40}[/\\]|[/\\]\.cargo[/\\]registry[/\\]").unwrap();

        let dep_and_fund_cases = [
            "",
            "npm warn deprecated inflight@1.0.6: This module is not supported",
            "npm warn deprecated @babel/plugin-proposal@7.0.0: use @babel/plugin-transform",
            "npm warn deprecated @humanwhocodes/config-array@0.11.14: Use @eslint/config-array instead",
            "npm warn deprecated pkg@: empty version still matches",
            "npm warn deprecated pkg@http://example.com:8080: colon inside spec",
            "npm warn deprecated pkg@1.0: : colon message",
            "npm warn deprecated pkg@1.0:  two spaces fail",
            "npm warn deprecated @1.0: missing name fails",
            "npm warn deprecated pkg: no at sign fails",
            "npm warn deprecated pkg@1.0: ",
            "npm warn deprecated pkg@1.0: msg\nwith newline",
            "npm warn deprecated pkg@1.0: msg\rwith cr",
            "1 package is looking for funding",
            "42 packages are looking for funding",
            "1 packages is looking for funding",
            "0 package are looking for funding",
            "packages are looking for funding",
            " 42 packages are looking for funding",
            "42 packages are looking for funding ",
            "warning inflight@1.0.6: This module is not supported",
            "warning a > b > c@1.2.3: deprecated chain",
            "warning @scope/a@1.0 > @scope/b@2.0: scoped chain",
            "warning a@1: > b@2: greedy chain consumes colon",
            "warning a@1: > not-a-spec",
            "warning a@1:2: colon in version fails",
            "warning a@: empty version fails",
            "warning @1.0: missing name fails",
            r#"warning "x" has unmet peer dependency"#,
            "warning a@1.0:  two spaces fail",
            "warning  a@1.0: leading space fails",
            "warning a@1.0: ok\nnewline",
        ];

        for s in dep_and_fund_cases {
            assert_eq!(
                parse_npm_deprecated(s),
                re_npm_dep
                    .captures(s)
                    .map(|c| (c.get(1).unwrap().as_str(), c.get(2).unwrap().as_str())),
                "npm_deprecated: {s:?}"
            );
            assert_eq!(
                is_npm_funding(s),
                re_npm_fund.is_match(s),
                "npm_funding: {s:?}"
            );
            assert_eq!(
                parse_yarn_deprecated(s),
                re_yarn_dep
                    .captures(s)
                    .map(|c| (c.get(1).unwrap().as_str(), c.get(2).unwrap().as_str())),
                "yarn_deprecated: {s:?}"
            );
        }

        let path_cases = [
            "",
            "<frozen importlib._bootstrap>",
            "<FROZEN runpy>",
            " <frozen importlib>",
            "/usr/lib/python3.12/site-packages/requests/api.py",
            "C:\\Users\\dev\\venv\\Lib\\SITE-PACKAGES\\pkg\\mod.py",
            "/usr/lib/python3/dist-packages/urllib3/poolmanager.py",
            "/usr/lib/python3.11/json/__init__.py",
            "/usr/LIB/PYTHON3/os.py",
            "/usr/lib/python3.12.1/http/client.py",
            "/usr/lib/python2.7/os.py",
            "C:\\Python312\\Lib\\urllib\\request.py",
            "/opt/python3/lib/asyncio/base_events.py",
            "C:\\Program Files\\PythonCore-3.13\\Lib\\socket.py",
            "/opt/pythoncore-/lib/os.py",
            "/home/user/project/src/app.py",
            "/home/user/site-packages-extra/app.py",
            "at /rustc/4eb161250e340c8f48f66e2b929ef4a5bed7c181/library/std/src/panicking.rs:645:5",
            "at C:\\rustc\\0123456789abcdef0123456789abcdef01234567\\library\\core\\src\\ops.rs:1:1",
            "at /rustc/4eb161250e340c8f48f66e2b929ef4a5bed7c18/library/std/src/panicking.rs:1:1",
            "at /rustc/4EB161250E340C8F48F66E2B929EF4A5BED7C181/library/std/src/panicking.rs:1:1",
            "at /home/user/.cargo/registry/src/index.crates.io-6f17d22bba15001f/tokio-1.0.0/src/lib.rs:10:5",
            "at C:\\Users\\dev\\.cargo\\registry\\src\\foo\\lib.rs:1:1",
            "at /home/user/cargo/registry/src/lib.rs:1:1",
            "at ./src/main.rs:42:5",
        ];

        for s in path_cases {
            assert_eq!(is_py_library(s), re_py_lib.is_match(s), "py_library: {s:?}");
            assert_eq!(
                is_rust_library_path(s),
                re_rust_lib_path.is_match(s),
                "rust_library_path: {s:?}"
            );
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum UvTreeLine {
    Depth1,
    DeepOmittable,
    DeepDiagnostic,
    Other,
}

#[inline]
fn classify_uv_tree_line(line: &str) -> UvTreeLine {
    const BRANCH_T: &[u8] = "├── ".as_bytes();
    const BRANCH_L: &[u8] = "└── ".as_bytes();
    const INDENT_BAR: &[u8] = "│   ".as_bytes();
    const INDENT_SPC: &[u8] = b"    ";

    let body = strip_crlf_bytes(line.as_bytes());
    match body.first().copied() {
        Some(0xE2) => {
            if body.starts_with(BRANCH_T) || body.starts_with(BRANCH_L) {
                return UvTreeLine::Depth1;
            }
            if !body.starts_with(INDENT_BAR) {
                return UvTreeLine::Other;
            }
        }
        Some(b' ') => {
            if !body.starts_with(INDENT_SPC) {
                return UvTreeLine::Other;
            }
        }
        _ => return UvTreeLine::Other,
    }

    let mut rest = body;
    loop {
        if let Some(next) = rest.strip_prefix(INDENT_BAR) {
            rest = next;
        } else if let Some(next) = rest.strip_prefix(INDENT_SPC) {
            rest = next;
        } else {
            break;
        }
    }
    let payload = if let Some(p) = rest.strip_prefix(BRANCH_T) {
        p
    } else if let Some(p) = rest.strip_prefix(BRANCH_L) {
        p
    } else {
        return UvTreeLine::Other;
    };
    if payload.starts_with(b"error:") || payload.starts_with(b"warning:") {
        UvTreeLine::DeepDiagnostic
    } else {
        UvTreeLine::DeepOmittable
    }
}

/// `uv tree` / `uv pip tree`: keep root packages, direct (depth-1) dependencies,
/// `--keep` lines, legend/environment lines, and warnings/errors; omit clean
/// transitive dependency lines at depth >= 2 in O(1) extra memory. Shallow trees
/// (`--depth 1`) and error output pass through unchanged.
fn uv_tree_view(input: &str, policy: &Policy) -> (String, usize) {
    let has_policy = !policy.keep.is_empty() || !policy.protected.is_empty();
    let mut out = String::with_capacity(input.len().min(64 * 1024));
    let mut omitted = 0usize;
    let mut in_tree = false;
    let mut copy_start: Option<usize> = None;
    let mut copy_end = 0usize;
    let mut pos = 0usize;

    for (idx, line) in input.split_inclusive('\n').enumerate() {
        let end = pos + line.len();
        match classify_uv_tree_line(line) {
            UvTreeLine::Depth1 => {
                in_tree = true;
                emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, pos, end);
            }
            UvTreeLine::DeepOmittable if in_tree => {
                if has_policy && policy.protects(idx + 1, line) {
                    emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, pos, end);
                } else {
                    omitted += 1;
                }
            }
            UvTreeLine::DeepDiagnostic if in_tree => {
                emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, pos, end);
            }
            _ => {
                in_tree = false;
                emit_verbatim(&mut out, input, &mut copy_start, &mut copy_end, pos, end);
            }
        }
        pos = end;
    }

    if omitted == 0 {
        (input.to_owned(), 0)
    } else {
        flush_copy(&mut out, input, &mut copy_start, copy_end);
        (out, omitted)
    }
}
