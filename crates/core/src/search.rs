//! Memory-bounded, single-pass regex search over stored source text.
use regex::RegexBuilder;
use std::collections::VecDeque;
use std::fmt::{self, Write as _};

/// Maximum compiled regex size (1 MiB) to guard against pathological patterns.
const MAX_REGEX_BYTES: usize = 1024 * 1024;
/// Maximum allowed context lines around each match.
pub const MAX_GREP_CONTEXT: usize = 100;

/// Options controlling [`grep`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrepOptions {
    /// Case-insensitive matching (`-i` / `--ignore-case`).
    pub ignore_case: bool,
    /// Number of context lines before and after each match (`-C` / `--context`).
    pub context: usize,
    /// One-based line number assigned to the first line of `text`.
    pub start_line: usize,
    /// Maximum output size in bytes before aborting with [`GrepError::OutputTooLarge`].
    pub max_bytes: usize,
}

impl Default for GrepOptions {
    fn default() -> Self {
        Self {
            ignore_case: false,
            context: 0,
            start_line: 1,
            max_bytes: 1024 * 1024,
        }
    }
}

/// Output of [`grep`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepOutput {
    /// Formatted matching and context lines (`N:line` for matches, `N-line` for context,
    /// `--` between non-contiguous hunks when `context > 0`).
    pub text: String,
    /// Number of matching lines (excluding context lines).
    pub matches: usize,
}

/// Errors returned by [`grep`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrepError {
    /// The search pattern was empty.
    EmptyPattern,
    /// Requested context exceeded [`MAX_GREP_CONTEXT`].
    ContextTooLarge { requested: usize, max: usize },
    /// The regular expression failed to compile or exceeded size limits.
    InvalidPattern(String),
    /// Formatted output would exceed `max_bytes`.
    OutputTooLarge { max_bytes: usize },
}

impl fmt::Display for GrepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPattern => write!(f, "grep pattern must not be empty"),
            Self::ContextTooLarge { requested, max } => {
                write!(f, "grep context {requested} exceeds maximum of {max} lines")
            }
            Self::InvalidPattern(err) => write!(f, "invalid grep pattern: {err}"),
            Self::OutputTooLarge { max_bytes } => {
                write!(f, "grep output exceeds {max_bytes} bytes")
            }
        }
    }
}

impl std::error::Error for GrepError {}

fn strip_line_ending(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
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

/// Search `text` line by line with a regular expression in a single pass.
///
/// Matches are formatted as `<line_no>:<line>`, context lines as `<line_no>-<line>`,
/// and non-contiguous hunks are separated by `--` when `options.context > 0`.
/// Line endings (`\n` and `\r\n`) are stripped before matching so `$` anchors cleanly.
pub fn grep(text: &str, pattern: &str, options: GrepOptions) -> Result<GrepOutput, GrepError> {
    if pattern.is_empty() {
        return Err(GrepError::EmptyPattern);
    }
    if options.context > MAX_GREP_CONTEXT {
        return Err(GrepError::ContextTooLarge {
            requested: options.context,
            max: MAX_GREP_CONTEXT,
        });
    }
    let regex = RegexBuilder::new(pattern)
        .case_insensitive(options.ignore_case)
        .size_limit(MAX_REGEX_BYTES)
        .dfa_size_limit(MAX_REGEX_BYTES)
        .build()
        .map_err(|e| GrepError::InvalidPattern(e.to_string()))?;

    let start = options.start_line.max(1);
    let mut out = String::new();
    let mut matches = 0usize;
    let mut before: VecDeque<(usize, &str)> = VecDeque::with_capacity(options.context);
    let mut after_remaining = 0usize;
    let mut last_emitted_line = 0usize;

    for (idx, raw_line) in text.split_inclusive('\n').enumerate() {
        let line_no = start.saturating_add(idx);
        let body = strip_line_ending(raw_line);
        if regex.is_match(body) {
            matches += 1;
            let first_to_emit = before.front().map_or(line_no, |&(n, _)| n);
            if options.context > 0 && last_emitted_line > 0 && first_to_emit > last_emitted_line + 1
            {
                push_checked(&mut out, "--\n", options.max_bytes)?;
            }
            for (ctx_no, ctx_body) in before.drain(..) {
                push_line_checked(&mut out, ctx_no, '-', ctx_body, options.max_bytes)?;
            }
            push_line_checked(&mut out, line_no, ':', body, options.max_bytes)?;
            last_emitted_line = line_no;
            after_remaining = options.context;
        } else if after_remaining > 0 {
            push_line_checked(&mut out, line_no, '-', body, options.max_bytes)?;
            last_emitted_line = line_no;
            after_remaining -= 1;
        } else if options.context > 0 {
            if before.len() == options.context {
                before.pop_front();
            }
            before.push_back((line_no, body));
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
}
