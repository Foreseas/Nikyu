# Nikyu

Local, recoverable context compression for LLM tool output: the model sees less, and the exact original is one `nikyu read` away.

![version](https://img.shields.io/badge/version-0.1.1--prototype-orange) ![rust](https://img.shields.io/badge/rust-1.98%2B-blue) ![license](https://img.shields.io/badge/license-MIT-green) ![local-first](https://img.shields.io/badge/local--first-no%20LLM%2C%20no%20network%2C%20no%20telemetry-green)

## Quickstart

```sh
cargo install --git https://github.com/Foreseas/Nikyu --locked nikyu   # or a prebuilt binary: docs/INSTALL.md
nikyu run -- cargo test                  # wrap a command, keep its exit status
nikyu compact build.log --format logs    # compact a file, or - for stdin
nikyu read HANDLE --lines 80:130         # recover the exact original (the handle is in the output)
nikyu stats                              # local metrics per encoding
```

Prebuilt global installers (`scripts/install.sh` for Linux/macOS, `scripts/install.ps1` for Windows), manual checksums, update and build requirements: [docs/INSTALL.md](docs/INSTALL.md).

## What it does

Nikyu wraps a command (or compacts a file or stdin) and drops only what a model rarely needs: passing tests, progress noise, repeated records, JSON whitespace. Distinct failures, warnings and protected lines stay. Everything it removes is stored locally under a handle, so nothing is lost. A compacted output starts with a marker such as `[nikyu: 140 lines omitted; original=HANDLE; use nikyu read]`; when nothing is omitted, the output is the original, unchanged.

- **Measured** with exact `o200k_base` token counts on 19 agent-style tasks: 33.1% fewer tokens (52,594 to 35,179), median 13.8%, with every checklist item still answered ([evaluation](docs/EVALUATION.md)).
- **Where it helps:** `cargo test` / `build` (up to 67%), `pytest` with many passing tests (79%), `npm` at http log level (98%), `pip` (26%), `pip list` / `pip freeze` / `uv pip` (49-76%), `go list -m all` (64%), `uv tree` / `uv pip tree` (40%), `git ls-files` (88%), `git branch` (81%), `git tag` (83%), `git stash list` (82%), `git reflog` (83%), `git submodule status` (68%), `git worktree list` (64%), `git remote -v` (79%), `git shortlog -sn` (80%), `git ls-tree -r` (86%), `git show-ref` (85%), `git ls-remote` (83%), `git for-each-ref` (84%), `git log` / `diff` (9-18%), deep stack traces (32%). Other output, such as compiler errors or minified JSON, passes through byte for byte.
- **Not lossless:** a summary can drop detail you later need. Recovery is byte-exact and checked by SHA-256, but each `nikyu read` costs tokens. Counts cover tool-output text only, not an API bill.

## Commands

| Command | What it does |
| --- | --- |
| `nikyu run -- CMD...` | Run a command once, compact its output, keep the exit status (`--timeout-seconds`, exit 124 on timeout) |
| `nikyu compact [FILE\|-]` | Compact a UTF-8 file or stdin (`--json` adds content and metrics) |
| `nikyu read HANDLE` (or `-o FILE` to stream atomically to disk) | Recover the exact original, optionally `--lines A:B`, `--head N`, `--tail N`, or `--grep PATTERN` (`-B`/`-A`/`-C`, `-i`, `-F`, `-v`, `-c`) |
| `nikyu info HANDLE` / `rm HANDLE` / `list` / `count` / `stats` / `verify` / `prune` / `doctor` | Inspect (`--all-sessions`) or delete a handle, list handles (`--format`, `--expired`, `--all-sessions`), count tokens, show local savings (`--by-format`, `--all-sessions`), verify archive integrity (`--all-sessions`), preview (`--dry-run`) or delete expired records (including `--all-sessions`), check the setup |
| `nikyu mcp --root DIR` | Stdio MCP server confined to DIR: `nikyu_file`, `nikyu_read`, `nikyu_info`, `nikyu_list`, `nikyu_stats`, `nikyu_verify`, `nikyu_prune`, `nikyu_doctor`, `nikyu_count`, `nikyu_export`, `nikyu_delete`, `nikyu_sessions`, `nikyu_delete_session` ([MCP](docs/MCP.md)) |
| `nikyu completions SHELL` | Completion script for bash, zsh, fish, PowerShell or elvish |

`run` picks the format from the command, also through `bash -c`, `pwsh -Command`, `cmd /c` or `npx`: cargo, pytest, vitest, ruff, git, npm, pnpm, yarn, bun, tsc, eslint, mypy, pip, dotnet, go test, node --test, unittest, cargo tree, npm ls, pnpm ls, the `package.json` script behind `npm test` or `npm run <script>`, and stack traces. Options and environment variables: [docs/USAGE.md](docs/USAGE.md). Formats: [docs/FORMATS.md](docs/FORMATS.md).

## Development

```sh
git clone https://github.com/Foreseas/Nikyu && cd Nikyu
cargo test --workspace --all-features --locked
cargo install --path crates/cli --locked   # optional: install your local build
```

The toolchain is pinned in `rust-toolchain.toml`; Windows build notes are in [docs/USAGE.md](docs/USAGE.md#development-build). More: [correctness and limits](docs/CORRECTNESS.md), [verification](docs/VERIFICATION.md), [validation record](VALIDATION.md), [contracts](docs/CONTRACTS.md), [roadmap](docs/ROADMAP.md), [benchmarks](benchmarks/README.md), [contributing](CONTRIBUTING.md), [changelog](CHANGELOG.md).

## License

MIT, see [LICENSE](LICENSE). Copyright (c) 2026 Foreseas. Dependencies keep their own licenses.
