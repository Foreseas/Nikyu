use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/git/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

fn view(input: &str, format: Format, policy: &Policy) -> Compacted {
    compact(input, format, Tokenizer::O200kBase, HANDLE, policy)
}

/// The emitted view after its recovery marker; checks that the view saves tokens.
fn body(result: &Compacted, input: &str) -> String {
    assert!(result.report.changed, "{}", result.report.reason);
    assert_eq!(result.source.as_deref(), Some(HANDLE));
    assert!(result.content.len() < input.len());
    assert!(result.report.emitted_tokens < result.report.original_tokens);
    assert_eq!(
        result.report.emitted_tokens,
        Tokenizer::O200kBase.count(&result.content)
    );
    let (marker, body) = result.content.split_once('\n').unwrap();
    assert_eq!(
        marker,
        format!(
            "[nikyu: {} lines omitted; original={HANDLE}; use nikyu read]",
            result.report.omitted_lines
        )
    );
    body.to_owned()
}

/// Every line of `expected` appears among `lines`, in the same order.
fn assert_in_order(expected: &[&str], lines: &[&str]) {
    let mut rest = lines.iter();
    for line in expected {
        assert!(rest.any(|l| l == line), "missing or out of order: {line:?}");
    }
}

/// Every emitted line is an original line or a Nikyu marker.
fn assert_only_original_lines(body: &str, input: &str) {
    for line in body.lines() {
        assert!(
            line.trim_start().starts_with("[nikyu: ") || input.lines().any(|l| l == line),
            "{line:?}"
        );
    }
}

#[test]
fn git_diff_keeps_every_file_hunk_header_and_changed_line() {
    let lf = fixture("inventory-diff.stdout.txt");
    for input in [lf.clone(), lf.replace('\n', "\r\n")] {
        let result = view(&input, Format::GitDiff, &Policy::default());
        let body = body(&result, &input);
        let lines: Vec<&str> = body.lines().collect();
        let evidence: Vec<&str> = input
            .lines()
            .filter(|l| {
                ["diff --git ", "@@ ", "new file", "deleted file", "\\"]
                    .iter()
                    .any(|p| l.starts_with(p))
                    || matches!(*l, "--- /dev/null" | "+++ /dev/null")
                    || (l.starts_with(['+', '-'])
                        && !l.starts_with("+++ b/")
                        && !l.starts_with("--- a/"))
            })
            .collect();
        assert_eq!(evidence.len(), 63);
        assert_in_order(&evidence, &lines);
        assert!(!lines.iter().any(|l| l.starts_with("index ")));
        assert!(!lines.contains(&"--- a/README.md"));
        assert!(lines.contains(&"+++ b/inventory/audit.py"));
        assert_only_original_lines(&body, &input);
    }
}

/// Hunks are tracked by their line counts: changed lines that look like file or
/// hunk headers stay changed lines, and renames keep their extended headers.
#[test]
fn git_diff_exact_view_with_lookalike_lines_and_a_rename() {
    let input = "diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,10 +1,10 @@ mod parser;
 line 1
 line 2
 line 3
--- removed line that looks like a header
+++ added line that looks like a header
 line 5
 line 6
 line 7
 line 8
-@@ -1 +1 @@ not a hunk
+diff --git a/x b/x
 line 10
diff --git a/old.txt b/new.txt
similarity index 90%
rename from old.txt
rename to new.txt
index 3333333..4444444 100644
--- a/old.txt
+++ b/new.txt
@@ -1,2 +1,2 @@
-a
+b
 c
";
    let expected = format!(
        "[nikyu: 10 lines omitted; original={HANDLE}; use nikyu read]
diff --git a/src/lib.rs b/src/lib.rs
@@ -1,10 +1,10 @@ mod parser;
 line 3
--- removed line that looks like a header
+++ added line that looks like a header
 line 5
[nikyu: 2 unchanged lines]
 line 8
-@@ -1 +1 @@ not a hunk
+diff --git a/x b/x
 line 10
diff --git a/old.txt b/new.txt
similarity index 90%
rename from old.txt
rename to new.txt
@@ -1,2 +1,2 @@
-a
+b
 c
"
    );
    let result = view(input, Format::GitDiff, &Policy::default());
    assert_eq!(result.content, expected);
    assert_eq!(result.report.omitted_lines, 10);
    // A protected unchanged line keeps its whole run.
    let policy = Policy {
        keep: vec!["line 6".into()],
        ..Policy::default()
    };
    let kept = view(input, Format::GitDiff, &policy).content;
    assert!(
        kept.contains(" line 5\n line 6\n line 7\n line 8\n"),
        "{kept}"
    );
}

#[test]
fn git_diff_with_a_line_outside_its_hunk_counts_passes_through() {
    let input = "diff --git a/a.txt b/a.txt\nindex 1111111..2222222 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n x\nnot a hunk line\n-y\n+z\n";
    let result = view(input, Format::GitDiff, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, input);
    // A diff cut off inside a hunk is not complete; it passes through too.
    let context: String = (0..25).map(|i| format!(" line {i}\n")).collect();
    let truncated = format!(
        "diff --git a/a.txt b/a.txt\nindex 1111111..2222222 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1,40 +1,40 @@\n-e\n+E\n{context}"
    );
    let result = view(&truncated, Format::GitDiff, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, truncated);
    // Combined diffs of merges are not two-way hunks and stay as they are.
    let combined = "diff --cc a.txt\nindex 1111111,2222222..3333333\n--- a/a.txt\n+++ b/a.txt\n@@@ -1,1 -1,1 +1,1 @@@\n- x\n -y\n++z\n";
    assert_eq!(
        view(combined, Format::GitDiff, &Policy::default()).content,
        combined
    );
}

#[test]
fn git_log_headers_become_one_line_and_messages_stay() {
    let input = fixture("inventory-log.stdout.txt");
    let result = view(&input, Format::GitLog, &Policy::default());
    let body = body(&result, &input);
    let lines: Vec<&str> = body.lines().collect();
    let headers: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| l.starts_with("commit "))
        .collect();
    let hashes: Vec<&str> = input
        .lines()
        .filter_map(|l| l.strip_prefix("commit "))
        .collect();
    assert_eq!(hashes.len(), 6);
    assert_eq!(headers.len(), 6);
    let field = |prefix: &str| -> Vec<&str> {
        input
            .lines()
            .filter_map(|l| l.strip_prefix(prefix))
            .collect()
    };
    let (authors, dates) = (field("Author: "), field("Date:   "));
    for (k, header) in headers.iter().enumerate() {
        assert!(header.starts_with(&format!("commit {}", &hashes[k][..12])));
        assert!(header.ends_with(&format!(" | {} | {}", authors[k], dates[k])));
    }
    assert!(headers[0].contains(&format!(" | Merge: {} | ", field("Merge: ")[0])));
    let messages: Vec<&str> = input
        .lines()
        .filter_map(|l| l.strip_prefix("    "))
        .collect();
    assert_in_order(&messages, &lines);
    assert!(!body.contains("Author: ") && !body.contains("Date:   "));
}

#[test]
fn git_log_exact_view_with_refs_merge_and_indented_body() {
    let mut input = "commit 0123456789abcdef0123456789abcdef01234567 (HEAD -> main, origin/main)
Merge: 1111111 2222222
Author: user <user@example.com>
Date:   Sat Dec 12 18:36:42 2026 +0100

    Merge branch 'feature'
    
    Body line.
        indented code
"
    .to_owned();
    let mut expected = format!(
        "[nikyu: 19 lines omitted; original={HANDLE}; use nikyu read]
commit 0123456789ab (HEAD -> main, origin/main) | Merge: 1111111 2222222 | user <user@example.com> | Sat Dec 12 18:36:42 2026 +0100
Merge branch 'feature'

Body line.
    indented code
"
    );
    for k in 1..=5 {
        input.push_str(&format!(
            "\ncommit {k}9abcdef0123456789abcdef0123456789abcdef\nAuthor: user <user@example.com>\nDate:   Fri Dec 11 10:0{k}:00 2026 +0100\n\n    fix: handle empty orders, case {k}\n"
        ));
        expected.push_str(&format!(
            "\ncommit {k}9abcdef0123 | user <user@example.com> | Fri Dec 11 10:0{k}:00 2026 +0100\nfix: handle empty orders, case {k}\n"
        ));
    }
    assert_eq!(
        view(&input, Format::GitLog, &Policy::default()).content,
        expected
    );
}

#[test]
fn git_log_patches_are_compacted_like_git_diff() {
    let input = fixture("inventory-log-patch.stdout.txt");
    let result = view(&input, Format::GitLog, &Policy::default());
    let body = body(&result, &input);
    let lines: Vec<&str> = body.lines().collect();
    let changed: Vec<&str> = input
        .lines()
        .filter(|l| {
            l.starts_with("diff --git ")
                || l.starts_with("@@ ")
                || (l.starts_with(['+', '-'])
                    && !l.starts_with("+++ b/")
                    && !l.starts_with("--- a/"))
        })
        .collect();
    assert_in_order(&changed, &lines);
    assert_eq!(lines.iter().filter(|l| l.starts_with("commit ")).count(), 4);
    assert!(!lines.iter().any(|l| l.starts_with("index ")));
}

#[test]
fn other_git_log_layouts_pass_through() {
    for input in [
        "commit 0123456789abcdef0123456789abcdef01234567\nAuthor:     user <user@example.com>\nAuthorDate: Sat Dec 12 18:36:42 2026 +0100\nCommit:     user <user@example.com>\nCommitDate: Sat Dec 12 18:36:42 2026 +0100\n\n    fuller format\n",
        "0123456 fix: one\n89abcde feat: two\n",
        "commit 0123456789abcdef0123456789abcdef01234567\nAuthor: user <user@example.com>\nDate:   Sat Dec 12 18:36:42 2026 +0100\n    no blank line\n",
    ] {
        let result = view(input, Format::GitLog, &Policy::default());
        assert!(!result.report.changed, "{input}");
        assert_eq!(result.content, input);
    }
}
