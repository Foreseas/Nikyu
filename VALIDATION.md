# Local validation — 2026-10-09

> Commit hashes in this record refer to the development history before the initial public release; they do not exist in this repository.

Validated commit `6830516` on Windows x64, Rust 1.98.1 with the `x86_64-pc-windows-gnullvm` host/target and LLVM-MinGW 20260922, using `tools/windows-gnullvm.ps1 -Task all,smoke`. The release profile enables optimization, thin LTO, and symbol stripping. Static runtime selection removes the compiler toolchain's `libunwind.dll` dependency.

Passed:

- Rust formatting check.
- Clippy across the workspace, all targets, and all features, with warnings denied.
- **73 tests**: 9 CLI unit tests, 20 process/MCP integration tests, 17 preservation contracts, 6 store unit tests, 3 store locking tests, 5 prune-throttle tests (one of them Windows-only: an expired file held open by another handle), 7 quarantine tests, and 6 store/recovery tests. Four additional Unix-only tests (symlinks, directory permissions) are configured but were not run on Windows; on Linux the 76 tests that apply there pass.
- Optimized release build (`--locked`) and standalone execution with the LLVM-MinGW directory absent from PATH.
- Synthetic benchmark: 10 cases with 2 text encodings, 20 warm repetitions each. All designated evidence survived and no tested case inflated. Token counts of the nine earlier cases match the earlier runs; warm timings vary between runs. Three cases use captured real output: `cargo test` stdout with a failing unit test and a failing doctest fell from 3,343 to 461 tokens (86.2%, cl100k_base), `cargo clippy` stderr after a clean build from 468 to 306 (34.6%), and the new `pytest -v -n 4` output with pytest-xdist (181 passes on four workers, one failure) from 6,773 to 453 (93.3%). Detailed timings, counts, and tokenizer initialization are in [the report](benchmarks/local-windows.json).
- Real pytest 9.1.1 smoke check on Python 3.14.5: a demonstration suite produced 100 passes and one intentional failure. Nikyu preserved exit code 1, both distinct 16-digit customer IDs, the failure summary, and recovery of the omitted passing-test lines. Text counts fell from **2,244 to 266**, an **88.1% reduction for this one output**. See [the smoke result](benchmarks/real-pytest-windows.json). The emitted count varies by a few tokens between runs (268 on 2026-09-27, 270 on 2026-10-07, 269 and 266 on 2026-10-08, 266 on 2026-10-09) because the random recovery handle in the marker tokenizes differently.

Run auto-detection with the Windows launcher (2026-10-09, release binary at `4cc52c2`, LLVM-MinGW absent from PATH): `nikyu run -- py -X utf8 -m pytest examples/pytest_demo.py -v --color=no -p no:cacheprovider` was recognized as pytest without `--format`, kept exit code 1, and fell from 2,304 to 332 tokens; before `4cc52c2`, `py` was passed through unchanged.

Store write benchmark (2026-10-07, same machine, at `0f46422`): one `record` call in a session with 500 existing records fell from a mean of **190.6 ms** (p95 287.6 ms, every write pruning, `dd0d343`) to **12.3–13.3 ms** (p95 about 16.4 ms) with pruning throttled to once per minute and a cheaper quota sum. With 0 records it fell from 31.1 ms to 9.9–11.1 ms. The before value is one run, the after values two runs; Windows timings vary between runs. See [the store benchmark](benchmarks/store-windows.json).

The real pytest command executed once through Nikyu. The failure belongs to the deliberate demonstration case, not Nikyu's own test suite.

To reproduce the Windows gnullvm build, put a compatible LLVM-MinGW `bin` directory and Cargo on PATH. If necessary set `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER` to its `x86_64-w64-mingw32-clang.exe`. Use an explicit target so the static-runtime flags do not affect host procedural macros:

```sh
cargo +1.98.1-x86_64-pc-windows-gnullvm fmt --all -- --check
cargo +1.98.1-x86_64-pc-windows-gnullvm clippy --target x86_64-pc-windows-gnullvm --workspace --all-targets --all-features --locked -- -D warnings
cargo +1.98.1-x86_64-pc-windows-gnullvm test --target x86_64-pc-windows-gnullvm --workspace --all-features --locked
cargo +1.98.1-x86_64-pc-windows-gnullvm build --target x86_64-pc-windows-gnullvm --release --locked --bin nikyu
cargo +1.98.1-x86_64-pc-windows-gnullvm run --target x86_64-pc-windows-gnullvm --release --locked -p nikyu-core --example benchmark
python tools/smoke.py --binary target/x86_64-pc-windows-gnullvm/release/nikyu.exe
```

`tools/windows-gnullvm.ps1` runs the same commands. It finds the newest x86_64-hosted `llvm-mingw-*-x86_64` directory in `..\.nikyu-build-tools` next to the repository (or uses `-LlvmMingw PATH` / `NIKYU_LLVM_MINGW`), puts its `bin` first on PATH and sets the linker for that PowerShell process only. It also adds `%USERPROFILE%\.cargo\bin` to PATH when Cargo is not found there. `-Task` accepts `fmt`, `clippy`, `test`, `build`, `bench`, `smoke` or `all` (the default: everything except `smoke`). After a build it prints the binary path, `target\x86_64-pc-windows-gnullvm\release\nikyu.exe`. Use that binary: a plain `cargo build` with the GNU host toolchain produces `target\debug\nikyu.exe`, which needs MinGW runtime DLLs and fails to start with `STATUS_DLL_NOT_FOUND`.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\windows-gnullvm.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File tools\windows-gnullvm.ps1 -Task fmt,test
```

The initial commit `1ddf2d9` subsequently passed the [Windows, Linux, and macOS CI matrix](https://github.com/Foreseas/Nikyu/actions/runs/36339217513).

### pytest-rerunfailures follow-up — 2026-10-25

Pytest mode now keeps every line of a test that pytest-rerunfailures reran (its `RERUN` lines, xdist start lines, and final `PASSED` line); before, a rerun that passed lost its `PASSED` line and, under xdist, both start lines. Three new captured fixtures (classic and xdist reruns, an xdist worker crash) and four preservation contracts were added. On the same machine and toolchain, `tools/windows-gnullvm.ps1 -Task fmt,clippy,test,build,bench` passed on top of `cf7ab6c` with **78 tests** (10 CLI unit tests, 20 process/MCP integration tests, 21 preservation contracts, and the unchanged 27 store tests). The benchmark inputs contain no reruns, and their pytest token counts are unchanged: `pytest_buried_failure` 7,532 to 59 (cl100k_base) and 7,533 to 60 (o200k_base), `pytest_xdist_failure` 6,773 to 453 and 6,778 to 456.

### Passthrough token counting — 2026-10-26

`compact` now applies the byte guard before it counts the candidate: an unchanged or byte-larger candidate is never emitted, so it is no longer tokenized a second time. Reported counts are unchanged; a new preservation contract checks that passthrough reports the original token count for both encodings. The benchmark gained an 11th case, `large_raw_passthrough` (1,244,466 bytes of raw text, 398,780 tokens). On the same machine and toolchain, on top of `1833828`, its warm p95 fell from 310.9 ms to 85.4 ms (cl100k_base) and from 250.0 ms to 66.8 ms (o200k_base); one run each, and Windows timings vary between runs, so expect roughly half the time from removing one of two tokenizer passes rather than the measured factor. Every token count in the other ten cases matches the baseline run on `1833828`. `tools/windows-gnullvm.ps1 -Task fmt,clippy,test,build,bench` passed with **79 tests** (10 CLI unit tests, 20 process/MCP integration tests, 22 preservation contracts, and the unchanged 27 store tests). See [the report](benchmarks/local-windows.json).

## Earlier validation — 2026-09-27

The initial implementation passed the same checks with 23 tests and a smoke count of 2,244 to 268 text tokens.

### JSON format follow-up

The JSON format added three preservation contracts, bringing the Windows suite to **26 passing tests**. It preserves numeric spelling, duplicate keys, key order, escapes, Unicode, and protected inputs. Formatting, Clippy with warnings denied, and the release build passed again.

These measurements do not establish complete-task savings, unchanged model quality, or API billing reductions. The model-evaluation suite and comparison against other tools remain future work. No provider API calls were used for this validation.
