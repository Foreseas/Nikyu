//! Deterministic robustness tests across every `Format::ALL` variant.
//!
//! Feeds all checked-in fixtures (mutated with a fixed-seed PRNG) and targeted
//! malformed edge cases through `nikyu_core::compact` for every format, verifying:
//! - no panics (UTF-8 boundary slicing, empty lines, out-of-bounds indexing)
//! - deterministic output for identical inputs
//! - documented byte/token non-inflation and recovery-handle contracts
//! - documented `Policy::keep` literal preservation and `Policy::instructions` bypass

use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";
const DEFAULT_SEED: u64 = 0x4e69_6b79_755f_7231;
const DEFAULT_MUTATIONS_PER_FIXTURE: usize = 12;

/// Small deterministic SplitMix64 PRNG (no external dependencies).
#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }
}

fn collect_fixtures(root: &Path) -> Vec<(String, String)> {
    let mut paths = Vec::new();
    collect_paths(root, &mut paths);
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            let data = fs::read_to_string(&p)
                .unwrap_or_else(|e| panic!("failed to read fixture {rel}: {e}"));
            (rel, data)
        })
        .collect()
}

fn collect_paths(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read fixture dir {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_paths(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

const MULTIBYTE_SAMPLES: &[&str] = &["ä", "ö", "ü", "ß", "🦀", "🚀", "中", "é"];
const ANSI_SAMPLES: &[&str] = &[
    "\x1b[31m",
    "\x1b[0m",
    "\x1b[1;32m",
    "\x1b[38;5;196m",
    "\x1b[",
];
const KEYWORDS: &[&str] = &[
    "test ",
    "PASSED",
    "FAILED",
    "Compiling",
    "Checking",
    "error",
    "warning",
    "commit ",
    "diff --git",
    "refs/",
    "ok",
    "FAIL",
    "PASS",
    "at ",
    "File ",
    "├──",
    "└──",
    "blob ",
    "tree ",
    "worktree ",
    "stash@{",
];

fn apply_single_mutation(input: &str, kind: usize, rng: &mut Rng) -> String {
    match kind % 12 {
        // 0: Truncate at an arbitrary valid char boundary.
        0 => {
            if input.is_empty() {
                return String::new();
            }
            let cut = floor_char_boundary(input, rng.range(input.len() + 1));
            input[..cut].to_owned()
        }
        // 1: Delete one or more lines.
        1 => {
            let mut lines: Vec<&str> = input.split_inclusive('\n').collect();
            if lines.is_empty() {
                return String::new();
            }
            let deletes = 1 + rng.range(lines.len().min(4));
            for _ in 0..deletes {
                if lines.is_empty() {
                    break;
                }
                let idx = rng.range(lines.len());
                lines.remove(idx);
            }
            lines.concat()
        }
        // 2: Duplicate lines.
        2 => {
            let mut lines: Vec<&str> = input.split_inclusive('\n').collect();
            if lines.is_empty() {
                return String::new();
            }
            let idx = rng.range(lines.len());
            let line = lines[idx];
            let copies = 1 + rng.range(4);
            for _ in 0..copies {
                let pos = rng.range(lines.len() + 1);
                lines.insert(pos, line);
            }
            lines.concat()
        }
        // 3: Swap lines.
        3 => {
            let mut lines: Vec<&str> = input.split_inclusive('\n').collect();
            if lines.len() >= 2 {
                let swaps = 1 + rng.range(lines.len().min(4));
                for _ in 0..swaps {
                    let a = rng.range(lines.len());
                    let b = rng.range(lines.len());
                    lines.swap(a, b);
                }
            }
            lines.concat()
        }
        // 4: Convert line endings to CRLF or inject lone CR.
        4 => {
            if rng.range(2) == 0 {
                input.replace("\r\n", "\n").replace('\n', "\r\n")
            } else {
                let mut out = String::with_capacity(input.len() + 16);
                for (i, line) in input.split_inclusive('\n').enumerate() {
                    if i % 3 == 0 {
                        out.push_str(line.trim_end_matches('\n'));
                        out.push('\r');
                    } else {
                        out.push_str(line);
                    }
                }
                out
            }
        }
        // 5: Inject NUL bytes at char boundaries.
        5 => {
            let mut out = input.to_owned();
            let count = 1 + rng.range(3);
            for _ in 0..count {
                let pos = floor_char_boundary(&out, rng.range(out.len() + 1));
                out.insert(pos, '\0');
            }
            out
        }
        // 6: Inject ANSI escape sequences.
        6 => {
            let mut out = input.to_owned();
            let count = 1 + rng.range(3);
            for _ in 0..count {
                let pos = floor_char_boundary(&out, rng.range(out.len() + 1));
                let seq = ANSI_SAMPLES[rng.range(ANSI_SAMPLES.len())];
                out.insert_str(pos, seq);
            }
            out
        }
        // 7: Multi-byte UTF-8 characters at line start.
        7 => {
            let mb = MULTIBYTE_SAMPLES[rng.range(MULTIBYTE_SAMPLES.len())];
            let mut out = String::with_capacity(input.len() + 64);
            for (i, line) in input.split_inclusive('\n').enumerate() {
                if i == 0 || rng.range(4) == 0 {
                    out.push_str(mb);
                }
                out.push_str(line);
            }
            if out.is_empty() {
                out.push_str(mb);
            }
            out
        }
        // 8: Multi-byte UTF-8 characters inside keywords or around delimiters.
        8 => {
            let mb = MULTIBYTE_SAMPLES[rng.range(MULTIBYTE_SAMPLES.len())];
            for &kw in KEYWORDS {
                if let Some(pos) = input.find(kw) {
                    let mid = floor_char_boundary(input, pos + (kw.len() / 2).max(1));
                    let mut out = String::with_capacity(input.len() + mb.len());
                    out.push_str(&input[..mid]);
                    out.push_str(mb);
                    out.push_str(&input[mid..]);
                    return out;
                }
            }
            let pos = floor_char_boundary(input, rng.range(input.len() + 1));
            let mut out = String::with_capacity(input.len() + mb.len());
            out.push_str(&input[..pos]);
            out.push_str(mb);
            out.push_str(&input[pos..]);
            out
        }
        // 9: Inject a very long line (16 KiB).
        9 => {
            let long_line = "x".repeat(16 * 1024);
            let mut out = String::with_capacity(input.len() + long_line.len() + 2);
            let lines: Vec<&str> = input.split_inclusive('\n').collect();
            let insert_at = if lines.is_empty() {
                0
            } else {
                rng.range(lines.len() + 1)
            };
            for (i, line) in lines.iter().enumerate() {
                if i == insert_at {
                    out.push_str(&long_line);
                    out.push('\n');
                }
                out.push_str(line);
            }
            if insert_at >= lines.len() {
                out.push_str(&long_line);
                out.push('\n');
            }
            out
        }
        // 10: Strip trailing newline(s).
        10 => input.trim_end_matches(['\n', '\r']).to_owned(),
        // 11: Empty input or truncated prefix with mixed control/multi-byte bytes.
        _ => {
            if rng.range(3) == 0 {
                String::new()
            } else {
                let cut = floor_char_boundary(input, rng.range(input.len().min(96) + 1));
                let mb = MULTIBYTE_SAMPLES[rng.range(MULTIBYTE_SAMPLES.len())];
                format!("\x1b[31m{mb}{}\0\r", &input[..cut])
            }
        }
    }
}

fn mutate_fixture(input: &str, mutation_idx: usize, rng: &mut Rng) -> String {
    let first = apply_single_mutation(input, mutation_idx, rng);
    if mutation_idx % 2 == 1 {
        let second_kind = rng.range(12);
        apply_single_mutation(&first, second_kind, rng)
    } else {
        first
    }
}

fn run_compact_checked(
    input: &str,
    format: Format,
    policy: &Policy,
    fixture: &str,
    mutation: usize,
    seed: u64,
) -> Compacted {
    let call = |inp: &str| {
        catch_unwind(AssertUnwindSafe(|| {
            compact(inp, format, Tokenizer::Estimate, HANDLE, policy)
        }))
    };

    let first = call(input).unwrap_or_else(|_| {
        panic!(
            "panic in compact(): format={}, fixture={}, mutation={}, seed={:#x}",
            format.as_str(),
            fixture,
            mutation,
            seed
        )
    });
    let second = call(input).unwrap_or_else(|_| {
        panic!(
            "panic on second compact() call: format={}, fixture={}, mutation={}, seed={:#x}",
            format.as_str(),
            fixture,
            mutation,
            seed
        )
    });

    // Determinism: identical input yields identical output and report fields.
    assert_eq!(
        first.content,
        second.content,
        "non-deterministic content: format={}, fixture={}, mutation={}, seed={:#x}",
        format.as_str(),
        fixture,
        mutation,
        seed
    );
    assert_eq!(
        first.source,
        second.source,
        "non-deterministic source: format={}, fixture={}, mutation={}, seed={:#x}",
        format.as_str(),
        fixture,
        mutation,
        seed
    );
    assert_eq!(
        first.report.changed,
        second.report.changed,
        "non-deterministic changed flag: format={}, fixture={}, mutation={}, seed={:#x}",
        format.as_str(),
        fixture,
        mutation,
        seed
    );
    assert_eq!(
        first.report.omitted_lines,
        second.report.omitted_lines,
        "non-deterministic omitted_lines: format={}, fixture={}, mutation={}, seed={:#x}",
        format.as_str(),
        fixture,
        mutation,
        seed
    );
    assert_eq!(
        first.report.emitted_bytes,
        second.report.emitted_bytes,
        "non-deterministic emitted_bytes: format={}, fixture={}, mutation={}, seed={:#x}",
        format.as_str(),
        fixture,
        mutation,
        seed
    );
    assert_eq!(
        first.report.emitted_tokens,
        second.report.emitted_tokens,
        "non-deterministic emitted_tokens: format={}, fixture={}, mutation={}, seed={:#x}",
        format.as_str(),
        fixture,
        mutation,
        seed
    );

    // Documented byte/token non-inflation and recovery-handle contracts
    // (docs/CONTRACTS.md, docs/CORRECTNESS.md).
    assert_eq!(
        first.report.original_bytes,
        input.len(),
        "original_bytes mismatch: format={}, fixture={}, mutation={}, seed={:#x}",
        format.as_str(),
        fixture,
        mutation,
        seed
    );
    assert_eq!(
        first.report.emitted_bytes,
        first.content.len(),
        "emitted_bytes mismatch: format={}, fixture={}, mutation={}, seed={:#x}",
        format.as_str(),
        fixture,
        mutation,
        seed
    );
    if first.report.changed {
        assert!(
            first.report.emitted_bytes < first.report.original_bytes,
            "changed result did not shrink bytes ({} >= {}): format={}, fixture={}, mutation={}, seed={:#x}",
            first.report.emitted_bytes,
            first.report.original_bytes,
            format.as_str(),
            fixture,
            mutation,
            seed
        );
        assert!(
            first.report.emitted_tokens < first.report.original_tokens,
            "changed result did not shrink tokens ({} >= {}): format={}, fixture={}, mutation={}, seed={:#x}",
            first.report.emitted_tokens,
            first.report.original_tokens,
            format.as_str(),
            fixture,
            mutation,
            seed
        );
        assert_eq!(
            first.source.as_deref(),
            Some(HANDLE),
            "changed result missing handle: format={}, fixture={}, mutation={}, seed={:#x}",
            format.as_str(),
            fixture,
            mutation,
            seed
        );
    } else {
        assert_eq!(
            first.content,
            input,
            "unchanged result altered content: format={}, fixture={}, mutation={}, seed={:#x}",
            format.as_str(),
            fixture,
            mutation,
            seed
        );
        assert!(
            first.source.is_none(),
            "unchanged result unexpectedly set source: format={}, fixture={}, mutation={}, seed={:#x}",
            format.as_str(),
            fixture,
            mutation,
            seed
        );
        assert_eq!(
            first.report.omitted_lines,
            0,
            "unchanged result reported omitted_lines > 0: format={}, fixture={}, mutation={}, seed={:#x}",
            format.as_str(),
            fixture,
            mutation,
            seed
        );
    }

    // Documented Policy::keep preservation (docs/CONTRACTS.md).
    for needle in &policy.keep {
        if input.contains(needle.as_str()) {
            assert!(
                first.content.contains(needle.as_str()),
                "keep needle {:?} was lost: format={}, fixture={}, mutation={}, seed={:#x}",
                needle,
                format.as_str(),
                fixture,
                mutation,
                seed
            );
        }
    }

    // Documented instruction-block bypass (docs/CONTRACTS.md).
    if policy.instructions {
        assert!(
            !first.report.changed && first.content == input,
            "instructions policy did not bypass filter: format={}, fixture={}, mutation={}, seed={:#x}",
            format.as_str(),
            fixture,
            mutation,
            seed
        );
    }

    first
}

/// Extract a short non-whitespace literal substring from a line of `input`
/// to test `Policy::keep` against real lines in each fixture.
fn pick_keep_needle(input: &str) -> Option<String> {
    let lines: Vec<&str> = input
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let line = lines[lines.len() / 2];
    let token = line
        .split_whitespace()
        .find(|t| t.len() >= 3)
        .unwrap_or(line);
    let end = floor_char_boundary(token, token.len().min(24));
    let slice = &token[..end];
    if slice.is_empty() {
        None
    } else {
        Some(slice.to_owned())
    }
}

#[test]
fn all_formats_robust_against_malformed_and_mutated_fixtures() {
    let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let fixtures = collect_fixtures(&fixtures_dir);
    assert!(
        !fixtures.is_empty(),
        "expected checked-in fixtures under {}",
        fixtures_dir.display()
    );

    let seed: u64 = std::env::var("NIKYU_ROBUSTNESS_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_SEED);
    let mutations_per_fixture: usize = std::env::var("NIKYU_ROBUSTNESS_MUTATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_MUTATIONS_PER_FIXTURE);

    let mut rng = Rng::new(seed);
    let default_policy = Policy::default();
    let mut checked_cases: usize = 0;

    // 1. Targeted malformed edge cases through every format.
    let long_64k = format!("{}\n", "a".repeat(64 * 1024));
    let long_no_nl = "🦀".repeat(4096);
    let edge_cases: Vec<(&str, &str)> = vec![
        ("edge:empty", ""),
        ("edge:newline-only", "\n"),
        ("edge:cr-only", "\r"),
        ("edge:crlf-only", "\r\n"),
        ("edge:nul-only", "\0"),
        ("edge:ansi-only", "\x1b[31m\x1b[0m"),
        ("edge:ansi-incomplete", "\x1b["),
        (
            "edge:multibyte-start",
            "🦀 test foo ... ok\näöüß PASSED\n中 error: boom",
        ),
        (
            "edge:multibyte-mid-keyword",
            "te🦀st a ... ok\nCompäiling foo v0.1.0\nPA🚀SSED test_x\nerrör[E0001]: bad",
        ),
        (
            "edge:multibyte-delimiters",
            "a🦀:b\n🦀\trefs/heads/🦀\n100644 blob 0123456789abcdef0123456789abcdef01234567\t🦀\nstash@{0}: 🦀\n",
        ),
        (
            "edge:mixed-cr-nul-ansi",
            "\x1b[32mok\x1b[0m\r\0line2\r\nline3",
        ),
        ("edge:long-line-64k", &long_64k),
        ("edge:long-multibyte-no-nl", &long_no_nl),
    ];

    for (idx, (name, input)) in edge_cases.iter().enumerate() {
        for &format in Format::ALL {
            run_compact_checked(input, format, &default_policy, name, idx, seed);
            checked_cases += 1;
        }
    }

    // 2. Instruction-block bypass check across every format.
    let instr_policy = Policy {
        instructions: true,
        ..Policy::default()
    };
    if let Some((name, sample)) = fixtures.first() {
        for &format in Format::ALL {
            run_compact_checked(sample, format, &instr_policy, name, 0, seed);
            checked_cases += 1;
        }
    }

    // 3. Original fixtures (with Policy::keep) and mutated fixtures through every format.
    for (fixture_idx, (name, content)) in fixtures.iter().enumerate() {
        if let Some(needle) = pick_keep_needle(content) {
            let keep_policy = Policy {
                keep: vec![needle],
                ..Policy::default()
            };
            for &format in Format::ALL {
                run_compact_checked(content, format, &keep_policy, name, 0, seed);
                checked_cases += 1;
            }
        }

        for m in 0..mutations_per_fixture {
            let mutation_kind = (fixture_idx + m) % 12;
            let mutated = mutate_fixture(content, mutation_kind, &mut rng);
            let mutation_num = m + 1;
            // Also verify Policy::keep on a subset of mutated inputs.
            let keep_policy = if m == 0 {
                pick_keep_needle(&mutated).map(|needle| Policy {
                    keep: vec![needle],
                    ..Policy::default()
                })
            } else {
                None
            };
            let policy = keep_policy.as_ref().unwrap_or(&default_policy);
            for &format in Format::ALL {
                run_compact_checked(&mutated, format, policy, name, mutation_num, seed);
                checked_cases += 1;
            }
        }
    }

    eprintln!(
        "robustness: checked {} (input x format) cases across {} fixtures and {} formats (seed={:#x}, mutations_per_fixture={})",
        checked_cases,
        fixtures.len(),
        Format::ALL.len(),
        seed,
        mutations_per_fixture
    );
}

#[test]
fn pytest_rerun_multibyte_utf8_boundaries_do_not_panic() {
    let input = concat!(
        "🦀tests/test_app.py::test_alpha RERUN [ 25%]\n",
        "🦀tests/test_app.py::test_alpha PASSED [ 25%]\n",
        "tests/test_app.py::test_🦀 RERUN\n",
        "tests/test_app.py::test_🦀 PASSED\n",
        "ä::ö RERUN [100%]\n",
        "tests/test_ok.py::test_1 PASSED [ 50%]\n",
        "tests/test_ok.py::test_2 PASSED [ 75%]\n",
        "tests/test_ok.py::test_3 PASSED [100%]\n",
        "5 passed, 3 rerun in 0.12s\n",
    );
    let res = compact(
        input,
        Format::Pytest,
        Tokenizer::Estimate,
        HANDLE,
        &Policy::default(),
    );
    assert!(
        res.content
            .contains("🦀tests/test_app.py::test_alpha RERUN")
    );
    assert!(
        res.content
            .contains("🦀tests/test_app.py::test_alpha PASSED")
    );
    assert!(res.content.contains("tests/test_app.py::test_🦀 RERUN"));
    assert!(res.content.contains("tests/test_app.py::test_🦀 PASSED"));
    assert!(res.content.contains("ä::ö RERUN"));
}
