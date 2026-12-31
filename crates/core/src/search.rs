//! Memory-bounded, single-pass regex and literal search over stored source text.
use regex::RegexBuilder;
use std::collections::VecDeque;
use std::fmt::{self, Write as _};
use std::io::BufRead;

/// Maximum compiled regex size (1 MiB) to guard against pathological patterns.
const MAX_REGEX_BYTES: usize = 1024 * 1024;
/// Maximum allowed context lines around each match.
pub const MAX_GREP_CONTEXT: usize = 100;

/// Options controlling [`grep`] and [`grep_reader`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrepOptions {
    /// Case-insensitive matching (`-i` / `--ignore-case`).
    pub ignore_case: bool,
    /// Treat the pattern as a literal substring rather than a regular expression (`-F` / `--fixed-strings`).
    pub fixed_strings: bool,
    /// Select non-matching lines (`-v` / `--invert-match`).
    pub invert_match: bool,
    /// Number of context lines before and after each match (`-C` / `--context`).
    ///
    /// When combined with `before_context` or `after_context`, the effective count for
    /// each side is `context.max(before_context)` and `context.max(after_context)`.
    pub context: usize,
    /// Number of context lines before each match (`-B` / `--before-context`).
    pub before_context: usize,
    /// Number of context lines after each match (`-A` / `--after-context`).
    pub after_context: usize,
    /// Stop after matching at most this many lines (`--max-matches N`).
    pub max_matches: Option<usize>,
    /// Return only the count of matching lines (`-c` / `--count`); `GrepOutput::text` is empty.
    pub count_only: bool,
    /// One-based line number assigned to the first line of input.
    pub start_line: usize,
    /// Maximum output size in bytes before aborting with [`GrepError::OutputTooLarge`].
    pub max_bytes: usize,
}

impl Default for GrepOptions {
    fn default() -> Self {
        Self {
            ignore_case: false,
            fixed_strings: false,
            invert_match: false,
            context: 0,
            before_context: 0,
            after_context: 0,
            max_matches: None,
            count_only: false,
            start_line: 1,
            max_bytes: 1024 * 1024,
        }
    }
}

/// Output of [`grep`] and [`grep_reader`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepOutput {
    /// Formatted matching and context lines (`N:line` for matches, `N-line` for context,
    /// `--` between non-contiguous hunks when any context is requested). Empty when `count_only` is true.
    pub text: String,
    /// Number of matching lines (excluding context lines).
    pub matches: usize,
}

/// Errors returned by [`grep`] and [`grep_reader`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrepError {
    /// The search pattern was empty.
    EmptyPattern,
    /// `max_matches` was set to zero.
    InvalidMaxMatches,
    /// Requested context exceeded [`MAX_GREP_CONTEXT`].
    ContextTooLarge { requested: usize, max: usize },
    /// The regular expression failed to compile or exceeded size limits.
    InvalidPattern(String),
    /// Formatted output would exceed `max_bytes`.
    OutputTooLarge { max_bytes: usize },
    /// Reading from the input stream failed (for example, I/O error or invalid UTF-8).
    Io(String),
}

impl fmt::Display for GrepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPattern => write!(f, "grep pattern must not be empty"),
            Self::InvalidMaxMatches => write!(f, "grep max_matches must be at least 1"),
            Self::ContextTooLarge { requested, max } => {
                write!(f, "grep context {requested} exceeds maximum of {max} lines")
            }
            Self::InvalidPattern(err) => write!(f, "invalid grep pattern: {err}"),
            Self::OutputTooLarge { max_bytes } => {
                write!(f, "grep output exceeds {max_bytes} bytes")
            }
            Self::Io(err) => write!(f, "grep I/O error: {err}"),
        }
    }
}

impl std::error::Error for GrepError {}

fn strip_line_ending(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

/// True when `pattern` contains no regex metacharacters and can be matched
/// literally without compiling a regular expression.
fn is_plain_literal(pattern: &str) -> bool {
    !pattern.bytes().any(|b| {
        matches!(
            b,
            b'\\'
                | b'.'
                | b'+'
                | b'*'
                | b'?'
                | b'('
                | b')'
                | b'|'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'^'
                | b'$'
        )
    })
}

/// Count `\n` bytes in `bytes` using fixed-size chunks that LLVM auto-vectorizes
/// into SIMD byte-compare instructions.
#[inline]
fn count_newlines(bytes: &[u8]) -> usize {
    let mut total = 0usize;
    let (chunks, remainder) = bytes.as_chunks::<64>();
    for chunk in chunks {
        let mut acc = 0u8;
        for &b in chunk {
            acc += u8::from(b == b'\n');
        }
        total += acc as usize;
    }
    for &b in remainder {
        total += usize::from(b == b'\n');
    }
    total
}

fn push_checked(out: &mut String, s: &str, max_bytes: usize) -> Result<(), GrepError> {
    if out.len().saturating_add(s.len()) > max_bytes {
        return Err(GrepError::OutputTooLarge { max_bytes });
    }
    out.push_str(s);
    Ok(())
}

fn push_line_checked(
    out: &mut String,
    line_no: usize,
    sep: char,
    body: &str,
    max_bytes: usize,
) -> Result<(), GrepError> {
    let before = out.len();
    // Estimate decimal digits to avoid allocating past max_bytes for huge lines.
    let digits = if line_no == 0 {
        1
    } else {
        line_no.ilog10() as usize + 1
    };
    let needed = digits.saturating_add(2).saturating_add(body.len());
    if before.saturating_add(needed) > max_bytes {
        return Err(GrepError::OutputTooLarge { max_bytes });
    }
    let _ = writeln!(out, "{line_no}{sep}{body}");
    Ok(())
}

/// Fast whole-buffer literal scan for case-sensitive exact substrings when no
/// context lines are requested. Jumps directly between matches without splitting
/// non-matching lines.
fn grep_literal_fast(
    text: &str,
    needle: &str,
    options: GrepOptions,
) -> Result<GrepOutput, GrepError> {
    // Line endings are stripped before matching, so a literal containing CR or LF
    // can never match any single line.
    if needle.contains('\n') || needle.contains('\r') {
        return Ok(GrepOutput {
            text: String::new(),
            matches: 0,
        });
    }

    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut matches = 0usize;
    let mut pos = 0usize;
    let mut counted_pos = 0usize;
    let mut line_no = options.start_line.max(1);

    while pos < text.len() {
        let Some(rel) = text[pos..].find(needle) else {
            break;
        };
        let hit = pos + rel;
        let line_end = text[hit..].find('\n').map_or(text.len(), |i| hit + i);

        matches += 1;

        if !options.count_only {
            let line_start = text[..hit].rfind('\n').map_or(0, |i| i + 1);
            let newlines = count_newlines(&bytes[counted_pos..line_start]);
            line_no = line_no.saturating_add(newlines);
            counted_pos = line_start;
            let body = strip_line_ending(&text[line_start..line_end]);
            push_line_checked(&mut out, line_no, ':', body, options.max_bytes)?;
        }

        if options.max_matches == Some(matches) {
            break;
        }
        pos = if line_end < text.len() {
            line_end + 1
        } else {
            text.len()
        };
    }

    Ok(GrepOutput { text: out, matches })
}

enum Matcher<'a> {
    Literal(&'a str),
    Regex(regex::Regex),
}

impl Matcher<'_> {
    #[inline]
    fn is_match(&self, body: &str) -> bool {
        match self {
            Self::Literal(needle) => body.contains(needle),
            Self::Regex(re) => re.is_match(body),
        }
    }
}

fn validate_and_resolve_context(
    pattern: &str,
    options: &GrepOptions,
) -> Result<(usize, usize), GrepError> {
    if pattern.is_empty() {
        return Err(GrepError::EmptyPattern);
    }
    if options.max_matches == Some(0) {
        return Err(GrepError::InvalidMaxMatches);
    }
    let max_requested = options
        .context
        .max(options.before_context)
        .max(options.after_context);
    if max_requested > MAX_GREP_CONTEXT {
        return Err(GrepError::ContextTooLarge {
            requested: max_requested,
            max: MAX_GREP_CONTEXT,
        });
    }
    Ok((
        options.before_context.max(options.context),
        options.after_context.max(options.context),
    ))
}

fn build_matcher<'a>(
    pattern: &'a str,
    options: &GrepOptions,
    use_literal: bool,
) -> Result<Option<Matcher<'a>>, GrepError> {
    if use_literal {
        if !options.invert_match && (pattern.contains('\n') || pattern.contains('\r')) {
            return Ok(None);
        }
        Ok(Some(Matcher::Literal(pattern)))
    } else {
        let escaped;
        let compiled_pat = if options.fixed_strings {
            escaped = regex::escape(pattern);
            escaped.as_str()
        } else {
            pattern
        };
        let regex = RegexBuilder::new(compiled_pat)
            .case_insensitive(options.ignore_case)
            .size_limit(MAX_REGEX_BYTES)
            .dfa_size_limit(MAX_REGEX_BYTES)
            .build()
            .map_err(|e| GrepError::InvalidPattern(e.to_string()))?;
        Ok(Some(Matcher::Regex(regex)))
    }
}

/// Search `text` line by line with a regular expression or fixed string in a single pass.
///
/// Matches are formatted as `<line_no>:<line>`, context lines as `<line_no>-<line>`,
/// and non-contiguous hunks are separated by `--` when any context is requested.
/// Line endings (`\n` and `\r\n`) are stripped before matching so `$` anchors cleanly.
///
/// # Errors
///
/// Returns [`GrepError`] if:
///
/// - `pattern` is empty;
/// - `options.max_matches` is `Some(0)`;
/// - `options.before_context`, `options.after_context`, or `options.context` exceeds
///   [`MAX_GREP_CONTEXT`];
/// - the pattern is not a plain literal and the regular expression fails to compile or exceeds
///   size limits;
/// - formatted output would exceed `options.max_bytes`.
pub fn grep(text: &str, pattern: &str, options: GrepOptions) -> Result<GrepOutput, GrepError> {
    let (before_ctx, after_ctx) = validate_and_resolve_context(pattern, &options)?;
    let has_context = before_ctx > 0 || after_ctx > 0;

    let use_literal = (options.fixed_strings || is_plain_literal(pattern)) && !options.ignore_case;
    if use_literal && !options.invert_match && (!has_context || options.count_only) {
        return grep_literal_fast(text, pattern, options);
    }

    let Some(matcher) = build_matcher(pattern, &options, use_literal)? else {
        return Ok(GrepOutput {
            text: String::new(),
            matches: 0,
        });
    };

    if options.count_only {
        let mut matches = 0usize;
        for raw_line in text.split_inclusive('\n') {
            let body = strip_line_ending(raw_line);
            if matcher.is_match(body) ^ options.invert_match {
                matches += 1;
                if options.max_matches == Some(matches) {
                    break;
                }
            }
        }
        return Ok(GrepOutput {
            text: String::new(),
            matches,
        });
    }

    let start = options.start_line.max(1);
    let mut out = String::new();
    let mut matches = 0usize;
    let mut before: VecDeque<(usize, &str)> = VecDeque::with_capacity(before_ctx);
    let mut after_remaining = 0usize;
    let mut last_emitted_line = 0usize;
    let mut limit_reached = false;

    for (idx, raw_line) in text.split_inclusive('\n').enumerate() {
        let line_no = start.saturating_add(idx);
        let body = strip_line_ending(raw_line);
        if !limit_reached && (matcher.is_match(body) ^ options.invert_match) {
            matches += 1;
            let first_to_emit = before.front().map_or(line_no, |&(n, _)| n);
            if has_context && last_emitted_line > 0 && first_to_emit > last_emitted_line + 1 {
                push_checked(&mut out, "--\n", options.max_bytes)?;
            }
            for (ctx_no, ctx_body) in before.drain(..) {
                push_line_checked(&mut out, ctx_no, '-', ctx_body, options.max_bytes)?;
            }
            push_line_checked(&mut out, line_no, ':', body, options.max_bytes)?;
            last_emitted_line = line_no;
            after_remaining = after_ctx;
            if options.max_matches == Some(matches) {
                limit_reached = true;
                if after_remaining == 0 {
                    break;
                }
            }
        } else if after_remaining > 0 {
            push_line_checked(&mut out, line_no, '-', body, options.max_bytes)?;
            last_emitted_line = line_no;
            after_remaining -= 1;
            if limit_reached && after_remaining == 0 {
                break;
            }
        } else if limit_reached {
            break;
        } else if before_ctx > 0 {
            if before.len() == before_ctx {
                before.pop_front();
            }
            before.push_back((line_no, body));
        }
    }

    Ok(GrepOutput { text: out, matches })
}

/// Stream `reader` line by line with a regular expression or fixed string in O(1) memory
/// relative to input size (keeping only a single line buffer and at most `before_context`
/// lines in a ring buffer).
///
/// Output formatting and semantics are identical to [`grep`].
///
/// # Errors
///
/// Returns [`GrepError`] if:
///
/// - `pattern` is empty;
/// - `options.max_matches` is `Some(0)`;
/// - `options.before_context`, `options.after_context`, or `options.context` exceeds
///   [`MAX_GREP_CONTEXT`];
/// - the pattern is not a plain literal and the regular expression fails to compile or exceeds
///   size limits;
/// - reading a line from `reader` fails;
/// - formatted output would exceed `options.max_bytes`.
pub fn grep_reader<R: BufRead>(
    mut reader: R,
    pattern: &str,
    options: GrepOptions,
) -> Result<GrepOutput, GrepError> {
    let (before_ctx, after_ctx) = validate_and_resolve_context(pattern, &options)?;
    let has_context = before_ctx > 0 || after_ctx > 0;
    let use_literal = (options.fixed_strings || is_plain_literal(pattern)) && !options.ignore_case;

    let Some(matcher) = build_matcher(pattern, &options, use_literal)? else {
        return Ok(GrepOutput {
            text: String::new(),
            matches: 0,
        });
    };

    let mut line = String::new();

    if options.count_only {
        let mut matches = 0usize;
        loop {
            line.clear();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| GrepError::Io(e.to_string()))?;
            if n == 0 {
                break;
            }
            let body = strip_line_ending(&line);
            if matcher.is_match(body) ^ options.invert_match {
                matches += 1;
                if options.max_matches == Some(matches) {
                    break;
                }
            }
        }
        return Ok(GrepOutput {
            text: String::new(),
            matches,
        });
    }

    let start = options.start_line.max(1);
    let mut out = String::new();
    let mut matches = 0usize;
    let mut before: VecDeque<(usize, String)> = VecDeque::with_capacity(before_ctx);
    let mut after_remaining = 0usize;
    let mut last_emitted_line = 0usize;
    let mut limit_reached = false;
    let mut idx = 0usize;

    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| GrepError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        let line_no = start.saturating_add(idx);
        idx += 1;
        let body = strip_line_ending(&line);
        if !limit_reached && (matcher.is_match(body) ^ options.invert_match) {
            matches += 1;
            let first_to_emit = before.front().map_or(line_no, |&(n, _)| n);
            if has_context && last_emitted_line > 0 && first_to_emit > last_emitted_line + 1 {
                push_checked(&mut out, "--\n", options.max_bytes)?;
            }
            for (ctx_no, ctx_body) in before.drain(..) {
                push_line_checked(&mut out, ctx_no, '-', &ctx_body, options.max_bytes)?;
            }
            push_line_checked(&mut out, line_no, ':', body, options.max_bytes)?;
            last_emitted_line = line_no;
            after_remaining = after_ctx;
            if options.max_matches == Some(matches) {
                limit_reached = true;
                if after_remaining == 0 {
                    break;
                }
            }
        } else if after_remaining > 0 {
            push_line_checked(&mut out, line_no, '-', body, options.max_bytes)?;
            last_emitted_line = line_no;
            after_remaining -= 1;
            if limit_reached && after_remaining == 0 {
                break;
            }
        } else if limit_reached {
            break;
        } else if before_ctx > 0 {
            if before.len() == before_ctx {
                before.pop_front();
            }
            before.push_back((line_no, body.to_owned()));
        }
    }

    Ok(GrepOutput { text: out, matches })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_and_regex_matches_with_line_numbers() {
        let text = "alpha\nerror: boom\ngamma\nERROR: again\nomega\n";
        let res = grep(text, "error:", GrepOptions::default()).unwrap();
        assert_eq!(res.matches, 1);
        assert_eq!(res.text, "2:error: boom\n");

        let ci = grep(
            text,
            "error:",
            GrepOptions {
                ignore_case: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(ci.matches, 2);
        assert_eq!(ci.text, "2:error: boom\n4:ERROR: again\n");
    }

    #[test]
    fn context_merges_overlapping_and_separates_disjoint_hunks() {
        let text = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\n";
        // Matches on 2 and 5 with C=2 -> contiguous 1..=7, no separator
        let merged = grep(
            text,
            "^l[25]$",
            GrepOptions {
                context: 2,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(merged.matches, 2);
        assert_eq!(merged.text, "1-l1\n2:l2\n3-l3\n4-l4\n5:l5\n6-l6\n7-l7\n");

        // Matches on 1 and 5 with C=1 -> separated by --
        let split = grep(
            text,
            "^l[15]$",
            GrepOptions {
                context: 1,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(split.matches, 2);
        assert_eq!(split.text, "1:l1\n2-l2\n--\n4-l4\n5:l5\n6-l6\n");

        // Adjacent hunks (1 and 4 with C=1) -> lines 1,2,3,4 contiguous, no separator
        let adjacent = grep(
            text,
            "^l[14]$",
            GrepOptions {
                context: 1,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(adjacent.matches, 2);
        assert_eq!(adjacent.text, "1:l1\n2-l2\n3-l3\n4:l4\n5-l5\n");
    }

    #[test]
    fn preserves_start_line_offset_and_handles_crlf() {
        let text = "first\r\nFAILED test_x\r\nlast";
        let res = grep(
            text,
            "test_x$",
            GrepOptions {
                start_line: 80,
                context: 1,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(res.matches, 1);
        assert_eq!(res.text, "80-first\n81:FAILED test_x\n82-last\n");
    }

    #[test]
    fn rejects_empty_invalid_oversized_context_and_output_limit() {
        assert_eq!(
            grep("a\n", "", GrepOptions::default()),
            Err(GrepError::EmptyPattern)
        );
        assert_eq!(
            grep(
                "a\n",
                "a",
                GrepOptions {
                    max_matches: Some(0),
                    ..GrepOptions::default()
                }
            ),
            Err(GrepError::InvalidMaxMatches)
        );
        assert_eq!(
            grep(
                "a\n",
                "a",
                GrepOptions {
                    context: MAX_GREP_CONTEXT + 1,
                    ..GrepOptions::default()
                }
            ),
            Err(GrepError::ContextTooLarge {
                requested: MAX_GREP_CONTEXT + 1,
                max: MAX_GREP_CONTEXT,
            })
        );
        assert!(matches!(
            grep("a\n", "[unclosed", GrepOptions::default()),
            Err(GrepError::InvalidPattern(_))
        ));
        let many = "match line\n".repeat(100);
        assert_eq!(
            grep(
                &many,
                "match",
                GrepOptions {
                    max_bytes: 64,
                    ..GrepOptions::default()
                }
            ),
            Err(GrepError::OutputTooLarge { max_bytes: 64 })
        );
    }

    #[test]
    fn no_matches_and_empty_input() {
        let empty = grep("", "foo", GrepOptions::default()).unwrap();
        assert_eq!(empty.matches, 0);
        assert!(empty.text.is_empty());

        let none = grep("a\nb\nc\n", "zzz", GrepOptions::default()).unwrap();
        assert_eq!(none.matches, 0);
        assert!(none.text.is_empty());
    }

    #[test]
    fn fixed_strings_matches_metacharacters_literally_and_supports_ignore_case() {
        let text = "price is $10.00 (USD)\nregex [a-z]+ match\nPRICE IS $10.00 (usd)\n";
        let res = grep(
            text,
            "$10.00 (USD)",
            GrepOptions {
                fixed_strings: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(res.matches, 1);
        assert_eq!(res.text, "1:price is $10.00 (USD)\n");

        let ci = grep(
            text,
            "$10.00 (USD)",
            GrepOptions {
                fixed_strings: true,
                ignore_case: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(ci.matches, 2);
        assert_eq!(
            ci.text,
            "1:price is $10.00 (USD)\n3:PRICE IS $10.00 (usd)\n"
        );

        let bracket = grep(
            text,
            "[a-z]+",
            GrepOptions {
                fixed_strings: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(bracket.matches, 1);
        assert_eq!(bracket.text, "2:regex [a-z]+ match\n");

        // Pattern with newline never matches single stripped lines
        let nl = grep(
            text,
            "a\nb",
            GrepOptions {
                fixed_strings: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(nl.matches, 0);
    }

    #[test]
    fn max_matches_stops_early_and_count_only_returns_counts() {
        let text = "ok 1\nERR a\nok 2\nERR b\nok 3\nERR c\nok 4\n";
        let limited = grep(
            text,
            "ERR",
            GrepOptions {
                max_matches: Some(2),
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(limited.matches, 2);
        assert_eq!(limited.text, "2:ERR a\n4:ERR b\n");

        // With context, trailing context after the Nth match is still emitted
        let limited_ctx = grep(
            text,
            "ERR",
            GrepOptions {
                max_matches: Some(1),
                context: 1,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(limited_ctx.matches, 1);
        assert_eq!(limited_ctx.text, "1-ok 1\n2:ERR a\n3-ok 2\n");

        // count_only returns count with empty text and does not trip max_bytes
        let counted = grep(
            text,
            "ERR",
            GrepOptions {
                count_only: true,
                max_bytes: 1,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(counted.matches, 3);
        assert!(counted.text.is_empty());

        let counted_capped = grep(
            text,
            "ERR",
            GrepOptions {
                count_only: true,
                max_matches: Some(2),
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(counted_capped.matches, 2);
        assert!(counted_capped.text.is_empty());
    }

    #[test]
    fn literal_fast_path_handles_multiple_hits_per_line_crlf_and_start_line() {
        let text = "foo foo\r\nbar\r\nfoo baz foo";
        let res = grep(
            text,
            "foo",
            GrepOptions {
                start_line: 10,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(res.matches, 2);
        assert_eq!(res.text, "10:foo foo\n12:foo baz foo\n");
    }

    #[test]
    fn invert_match_works_with_regex_fixed_case_context_count_and_limits() {
        let text = "INFO boot\nDEBUG noise\nWARN [a-z]+ disk\nINFO ready\nDEBUG tail\n";

        // Basic regex invert
        let inv = grep(
            text,
            "^DEBUG ",
            GrepOptions {
                invert_match: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(inv.matches, 3);
        assert_eq!(inv.text, "1:INFO boot\n3:WARN [a-z]+ disk\n4:INFO ready\n");

        // Fixed strings + invert (metacharacters treated literally)
        let fixed = grep(
            text,
            "[a-z]+",
            GrepOptions {
                fixed_strings: true,
                invert_match: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(fixed.matches, 4);
        assert!(!fixed.text.contains("WARN [a-z]+ disk"));

        // Case-insensitive + invert
        let icase = grep(
            text,
            "info|debug",
            GrepOptions {
                ignore_case: true,
                invert_match: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(icase.matches, 1);
        assert_eq!(icase.text, "3:WARN [a-z]+ disk\n");

        // Context hunks with inverted match: matching lines become '-' context, non-contiguous hunks get '--'
        let hunk_text = "keep 1\ndrop a\ndrop b\ndrop c\ndrop d\nkeep 2\n";
        let ctx = grep(
            hunk_text,
            "drop",
            GrepOptions {
                invert_match: true,
                context: 1,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(ctx.matches, 2);
        assert_eq!(ctx.text, "1:keep 1\n2-drop a\n--\n5-drop d\n6:keep 2\n");

        // count_only + max_matches + invert
        let cnt = grep(
            text,
            "DEBUG",
            GrepOptions {
                invert_match: true,
                count_only: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(cnt.matches, 3);
        assert!(cnt.text.is_empty());

        let capped = grep(
            text,
            "DEBUG",
            GrepOptions {
                invert_match: true,
                max_matches: Some(2),
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(capped.matches, 2);
        assert_eq!(capped.text, "1:INFO boot\n3:WARN [a-z]+ disk\n");
    }

    #[test]
    fn invert_match_edge_cases_empty_all_match_none_match_and_newline_literal() {
        // Empty input yields 0 matches even with invert_match
        let empty = grep(
            "",
            "anything",
            GrepOptions {
                invert_match: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(empty.matches, 0);
        assert!(empty.text.is_empty());

        // Every line matches pattern -> inverted returns 0
        let all = grep(
            "ok 1\nok 2\n",
            "ok",
            GrepOptions {
                invert_match: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(all.matches, 0);
        assert!(all.text.is_empty());

        // No line matches pattern -> inverted returns all lines
        let none = grep(
            "alpha\nbeta\n",
            "zzz",
            GrepOptions {
                invert_match: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(none.matches, 2);
        assert_eq!(none.text, "1:alpha\n2:beta\n");

        // Literal containing newline can never match a stripped line -> inverted selects all lines
        let nl = grep(
            "a\nb\n",
            "a\nb",
            GrepOptions {
                fixed_strings: true,
                invert_match: true,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(nl.matches, 2);
        assert_eq!(nl.text, "1:a\n2:b\n");
    }

    #[test]
    fn asymmetric_before_and_after_context() {
        let text = "L1\nL2\nL3\nHIT1\nL5\nL6\nL7\nL8\nHIT2\nL10\n";

        // Only before_context (-B 2)
        let b_only = grep(
            text,
            "HIT",
            GrepOptions {
                before_context: 2,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(b_only.matches, 2);
        assert_eq!(b_only.text, "2-L2\n3-L3\n4:HIT1\n--\n7-L7\n8-L8\n9:HIT2\n");

        // Only after_context (-A 1)
        let a_only = grep(
            text,
            "HIT",
            GrepOptions {
                after_context: 1,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(a_only.matches, 2);
        assert_eq!(a_only.text, "4:HIT1\n5-L5\n--\n9:HIT2\n10-L10\n");

        // Combined -B 1 -A 2
        let ba = grep(
            text,
            "HIT",
            GrepOptions {
                before_context: 1,
                after_context: 2,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(ba.matches, 2);
        assert_eq!(
            ba.text,
            "3-L3\n4:HIT1\n5-L5\n6-L6\n--\n8-L8\n9:HIT2\n10-L10\n"
        );

        // -C 1 -A 3 takes max per side (before=1, after=3)
        let ca = grep(
            text,
            "HIT1",
            GrepOptions {
                context: 1,
                after_context: 3,
                ..GrepOptions::default()
            },
        )
        .unwrap();
        assert_eq!(ca.matches, 1);
        assert_eq!(ca.text, "3-L3\n4:HIT1\n5-L5\n6-L6\n7-L7\n");

        // Rejects oversized before_context and after_context
        assert_eq!(
            grep(
                text,
                "HIT",
                GrepOptions {
                    before_context: MAX_GREP_CONTEXT + 1,
                    ..GrepOptions::default()
                },
            ),
            Err(GrepError::ContextTooLarge {
                requested: MAX_GREP_CONTEXT + 1,
                max: MAX_GREP_CONTEXT,
            })
        );
        assert_eq!(
            grep(
                text,
                "HIT",
                GrepOptions {
                    after_context: MAX_GREP_CONTEXT + 1,
                    ..GrepOptions::default()
                },
            ),
            Err(GrepError::ContextTooLarge {
                requested: MAX_GREP_CONTEXT + 1,
                max: MAX_GREP_CONTEXT,
            })
        );
    }

    #[test]
    fn grep_reader_matches_grep_across_all_options() {
        let samples = [
            "",
            "single line without newline",
            "alpha\nerror: boom\ngamma\nERROR: again\nomega\n",
            "L1\r\nL2\r\nHIT1\r\nL4\r\nL5\r\nL6\r\nHIT2\r\nL8",
            "a\nb\nc\nd\ne\nf\ng\n",
        ];
        let patterns = ["error:", "HIT", "a|f", "[0-9]+", "zzz", "a\nb"];
        let option_sets = [
            GrepOptions::default(),
            GrepOptions {
                ignore_case: true,
                ..GrepOptions::default()
            },
            GrepOptions {
                fixed_strings: true,
                ..GrepOptions::default()
            },
            GrepOptions {
                invert_match: true,
                ..GrepOptions::default()
            },
            GrepOptions {
                context: 1,
                ..GrepOptions::default()
            },
            GrepOptions {
                before_context: 2,
                after_context: 1,
                ..GrepOptions::default()
            },
            GrepOptions {
                before_context: 1,
                after_context: 2,
                max_matches: Some(1),
                start_line: 10,
                ..GrepOptions::default()
            },
            GrepOptions {
                count_only: true,
                invert_match: true,
                max_matches: Some(2),
                ..GrepOptions::default()
            },
            GrepOptions {
                max_bytes: 16,
                ..GrepOptions::default()
            },
        ];

        for text in samples {
            for pat in patterns {
                for opts in option_sets {
                    let expected = grep(text, pat, opts);
                    let actual = grep_reader(std::io::Cursor::new(text.as_bytes()), pat, opts);
                    assert_eq!(
                        actual, expected,
                        "mismatch for pat={pat:?} opts={opts:?} text={text:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn grep_reader_reports_io_and_invalid_utf8_errors() {
        let bad_utf8: &[u8] = b"ok\n\xff\xfe\n";
        let err =
            grep_reader(std::io::Cursor::new(bad_utf8), "ok", GrepOptions::default()).unwrap_err();
        assert!(
            matches!(err, GrepError::Io(_)),
            "expected Io error, got {err:?}"
        );
    }
}
