//! The CLI integration tests in `cli.rs` need the `test-fixture` feature for
//! the `nikyu-fixture` helper binary. Without it, `cargo test` compiles them
//! away and still reports success. This placeholder shows up as an ignored
//! test with the exact reason, so the gap is visible in a default run.

#[cfg(not(feature = "test-fixture"))]
#[test]
#[ignore = "CLI integration tests are skipped; rerun with `--all-features` (feature `test-fixture`)"]
fn cli_integration_tests_require_the_test_fixture_feature() {}
