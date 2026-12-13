# Cargo fixtures

Real, unedited output of cargo 1.98.1 on Linux with `CARGO_TERM_COLOR=never`, captured on 2026-10-08 with stdout and stderr in separate files, as `nikyu run` sees them. They feed the `cargo_*` preservation contracts in `../../contracts.rs` and the cargo cases of the synthetic benchmark.

`orders-*` come from a throwaway crate that depends on `anyhow`, `regex`, `serde` (with `derive`), and `serde_json`. It has 240 passing unit tests, one failing test that prints a customer reference and compares two 16-digit ids, one ignored test with a reason, 60 passing integration tests, two passing doctests, one failing doctest, and an unused variable:

- `orders-test.stdout.txt`, `orders-test.stderr.txt`: `cargo test --offline --no-fail-fast` after a clean build (exit 101).
- `orders-test-quiet.stdout.txt`: `cargo test -q --offline --test api` (passing; libtest prints dots, so the cargo format leaves it unchanged).
- `orders-clippy.stderr.txt`: `cargo clippy --offline` after `cargo clean`, with an added `len() == 0` comparison (exit 0, two warnings).
- `orders-build-error.stderr.txt`: `cargo build --offline` with an undefined name added (exit 101, `error[E0425]`).

`nikyu-workspace-test.*` is `cargo test --workspace --all-features --locked --offline` of this repository at `c5aad86` with a fresh target directory (exit 0). Its stderr contains the warnings some store tests provoke on purpose.
