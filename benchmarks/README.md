# Synthetic output benchmark

Run `cargo run --release --locked -p nikyu-core --example benchmark` and save stdout as JSON. The suite is defined in `crates/core/examples/benchmark.rs`; inputs are generated deterministically or, for the cargo and pytest-xdist cases, read from captured fixtures, and contain no private project data.

Ten cases cover pytest with a buried failure, Vitest with a failure, consecutive log repetition around a distinct error, repeated lint diagnostics, distinct log events, exact code, a tiny input, and two real cargo outputs: `cargo test` with a failing unit test and a failing doctest (stdout, 302 passing tests), and `cargo clippy` after a clean build with two warnings (stderr, 17 progress lines), plus one real `pytest -v -n 4` output with pytest-xdist (181 passing tests on four workers, one failure, one skip, one expected failure, one warning). Distinct log events, exact code, and the tiny input should remain unchanged. Repetition-heavy cases are synthetic opportunities, not estimates of how often those opportunities occur in real projects.

Each case uses both bundled text encodings and runs 20 warm iterations. The report includes tokenizer initialization separately. The p95 uses the nearest-rank 19th sample. Counts include the recovery marker and use a fixed sample handle for reproducibility. Assertions require designated failure evidence to survive and forbid token inflation.

Results cover only the core transform and text counting. They exclude CLI startup, disk storage, command execution, provider envelopes, model output, and retrieval. Do not convert these percentages into bill savings. A production evaluation needs paired tasks with unmodified prompts, Nikyu, and applicable baseline tools, plus task-success scoring and uncertainty estimates.

`local-windows.json`, when present, is a measured local run. Hardware and build details are in [VALIDATION.md](../VALIDATION.md). `real-pytest-windows.json` records the separate optional real-tool smoke check. CI-generated results should be stored as artifacts rather than silently replacing local measurements.

## Store write benchmark

Run `cargo run --release --locked -p nikyu-store --example store_bench` (on Windows with the gnullvm target as in [VALIDATION.md](../VALIDATION.md)). It measures one `record` call, including opening the store, the session lock, the prune check, the quota sum, and two synced file writes, in a session that already holds 0, 100, or 500 records; 50 samples each, every sample opening the store again like a separate CLI process. Data is synthetic. `store-windows.json` compares the run before and after throttled pruning. Steady-state samples after the change skip the prune; the write that does prune, at most once per minute per session, still costs about as much as every write did before.
