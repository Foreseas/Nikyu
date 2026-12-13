# Build and usage

## Overview

Local, recoverable context compression for LLM tools. A Foreseas project named after Kuma's Nikyu Nikyu no Mi.

Nikyu compacts supported tool output before it reaches a model, keeps distinct failures and protected lines, and provides handles to recover the exact original. The optimizer runs locally without another LLM, an API key, or a network connection.

This is an initial **0.1.1 prototype**. The CLI, recovery store, text-token accounting, and MCP file tools are implemented. Additional agent hooks, application SDKs, conversation compaction, and end-to-end model-quality evaluation remain on the [roadmap](ROADMAP.md).

## Build and use

Install Rust and the native linker for your platform, then from this repository:

```sh
cargo build --release --locked
cargo install --path crates/cli --locked
nikyu doctor
```

The toolchain is pinned in `rust-toolchain.toml`. Windows users normally use Rust's MSVC toolchain with Visual Studio C++ Build Tools. Windows gnullvm builds require LLVM-MinGW and an explicit target; see the tested commands in [VALIDATION.md](../VALIDATION.md). With LLVM-MinGW unpacked in `..\.nikyu-build-tools\llvm-mingw-*`, `tools/windows-gnullvm.ps1` runs those commands. Its runnable binary is `target\x86_64-pc-windows-gnullvm\release\nikyu.exe`; a GNU-host `target\debug\nikyu.exe` does not start without MinGW runtime DLLs. Normal builds do not need Python or Node.js.

```sh
# Wrap a command once. Keep its real exit status.
nikyu run -- python -m pytest -v

# Explicitly compact an existing log, or use - for stdin.
nikyu compact build.log --format logs
nikyu compact tests.txt --format pytest --keep test_checkout
nikyu compact response.json --format json

# Use a specific text encoding; JSON includes the exact content plus metrics.
nikyu --tokenizer o200k_base compact tests.txt --format pytest --json

# Recover an original using the handle printed in the compacted output.
nikyu read HANDLE --lines 80:130

# Inspect local metrics, separated by encoding.
nikyu stats
nikyu prune
```

Use `--session NAME` consistently when sharing a session between commands. `NIKYU_SESSION` and `NIKYU_STORE` are supported. Run `nikyu --help` and `nikyu run --help` for limits and options.
