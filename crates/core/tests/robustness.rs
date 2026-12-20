use nikyu_core::{Format, Policy, TRANSFORM_VERSION, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn format_all_roundtrips_with_from_str_and_serde() {
    let mut seen = std::collections::HashSet::new();
    for &format in Format::ALL {
        let name = format.as_str();
        assert!(seen.insert(name), "duplicate format name: {name}");
        assert_eq!(name.parse::<Format>().unwrap(), format, "{name}");
        let serialized = serde_json::to_value(format).unwrap();
        assert_eq!(serialized, serde_json::Value::String(name.to_owned()));
        let deserialized: Format = serde_json::from_value(serialized).unwrap();
        assert_eq!(deserialized, format);
    }
    assert_eq!(Format::all_names().len(), Format::ALL.len());
}

#[test]
fn every_format_handles_adversarial_and_edge_case_inputs_without_panic_or_inflation() {
    let long_line = "x".repeat(70 * 1024);
    let long_line_nl = format!("{long_line}\n");
    let cases: [(&str, &str); 10] = [
        ("empty", ""),
        ("whitespace", "   \n\t\r\n  \n"),
        ("long_line_no_nl", &long_line),
        ("long_line_nl", &long_line_nl),
        (
            "mixed_crlf_lf",
            "=== RUN   TestA\r\n--- PASS: TestA (0.00s)\nline two\r\n",
        ),
        (
            "unicode_emoji",
            "🦀 日本語 café naïve 🚀\n✓ passing test résumé (1ms)\n",
        ),
        ("truncated_go", "=== RUN   TestIncomplete"),
        ("truncated_trace", "Traceback (most recent call last):"),
        ("broken_json", "{\"a\": [1, 2, \"unterminated"),
        (
            "malformed_diff_and_panic",
            "diff --git\n@@ invalid @@\npanic:\n--- PASS: \n",
        ),
    ];

    let policy = Policy::default();
    for &format in Format::ALL {
        for (label, input) in cases {
            let result = compact(input, format, Tokenizer::Estimate, HANDLE, &policy);
            assert_eq!(result.report.version, TRANSFORM_VERSION);
            assert_eq!(result.report.format, format);
            assert!(
                result.report.emitted_bytes <= input.len(),
                "{format:?} on {label}: emitted {} > input {}",
                result.report.emitted_bytes,
                input.len()
            );
            assert!(
                result.report.emitted_tokens <= result.report.original_tokens,
                "{format:?} on {label}: tokens {} > {}",
                result.report.emitted_tokens,
                result.report.original_tokens
            );
            if !result.report.changed {
                assert_eq!(result.content, input, "{format:?} on {label}");
            }
        }
    }
}
