# Contributing

Keep transformations small and specific to a documented output format. Every filter change needs fixtures showing which evidence it preserves, when it falls back, and whether the recovery marker erases its savings. Do not add blanket whitespace or stopword removal.

Run formatting, Clippy with warnings denied, the complete feature-enabled test suite (`cargo test --workspace --all-features --locked`; without `--all-features` the CLI integration tests are skipped and only an ignored placeholder test reports the gap), and the synthetic benchmark as documented in the README. Execution, storage, and protocol changes need integration tests for failure paths. Keep private logs, credentials, local stores, and generated build tools out of commits.

Update the preservation contracts and supported-format table whenever behavior changes. Record user-facing changes under `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md). Report measured scope and limitations alongside savings numbers. Do not claim provider-wide compatibility from testing one text encoding.
