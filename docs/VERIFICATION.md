# Verification

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo run --release --locked -p nikyu-core --example benchmark
```

The synthetic benchmark measures text reduction and core latency, with the recovery marker included. It checks retained failure evidence and includes inputs that should remain unchanged. Its results are **not API cost savings or proof of unchanged model accuracy**. See [benchmark methodology](../benchmarks/README.md).

CI is configured for Windows, Linux, and macOS. Only platforms actually run in a validation report count as verified. Nikyu is released under the MIT license; dependencies retain their own licenses.

The optional `examples/pytest_demo.py` deliberately contains one failing test. With pytest installed, `python tools/smoke.py --binary PATH_TO_NIKYU` checks a real test-runner output, its exit status, and original recovery. See the [local validation record](../VALIDATION.md) for current results and limitations.
