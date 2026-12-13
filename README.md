# Nikyu

Local, recoverable context compression for LLM tool output: the model sees less, and the exact original is one `nikyu read` away.

![version](https://img.shields.io/badge/version-0.1.1--prototype-orange)
![rust](https://img.shields.io/badge/rust-1.98%2B-blue)
![platforms](https://img.shields.io/badge/platforms-windows%20%7C%20linux%20%7C%20macos-lightgrey)
![local-first](https://img.shields.io/badge/local--first-no%20LLM%2C%20no%20network%2C%20no%20telemetry-green)
![license](https://img.shields.io/badge/license-MIT-green)

Nikyu wraps a command (or compacts a file or stdin) and drops only what a model rarely needs: passing tests, progress noise, repeated records, JSON whitespace. Distinct failures, warnings and protected lines stay. Everything it removes is stored locally under a handle, so nothing is lost. A Foreseas project named after Kuma's Nikyu Nikyu no Mi.

> Status: **0.1.1 prototype**. The CLI, recovery store, token accounting and MCP file tools work. More agent hooks, SDKs and conversation compaction are on the [roadmap](docs/ROADMAP.md).

## Why

Measured with exact `o200k_base` token counts on real tool outputs ([details](docs/EVALUATION.md)):

- **A/B on 19 agent-style tasks** (the model sees raw output vs. Nikyu output, recovery calls counted): on the original 12 tasks **31.4% fewer tokens** (37,204 to 25,528; 15.0% before the git, trace, npm and pip formats), **14.0% for the median task** (was 0%), 39.1% on the 8 tasks Nikyu changes. All 19 tasks, including 7 new real git, npm, pip and traceback runs: **33.1% fewer tokens** (52,594 to 35,179), median 13.8%. One npm install at `--loglevel http` accounts for 5,134 of the tokens saved on the original 12; without it they save 20.5%. Answers met every checklist item in both arms (41/41 each on the original 12, 20/20 each on the new tasks). The latest run is self-graded; the first 12-task run was also blind-graded by an independent LLM grader with the same result (see [evaluation](docs/EVALUATION.md)).
- **Where it helps:** `cargo test` / `cargo build` (up to 67% fewer tokens), `pytest` with many passing tests (79%), `npm` at http log level (98%), `pip` (26%), pretty-printed JSON (20%), `git log` / `git diff` / `git show` (9-18%), deep stack traces with `--format trace` (32%).
- **Where it does nothing yet:** compiler errors, generic logs without exact repeats, short stack traces, most default-level `npm` output (only repeated deprecation messages and npm's fixed funding and audit advice are trimmed), minified JSON. These pass through byte for byte, with no marker and no overhead.
- **Not lossless:** a summary can drop detail you later need (for example one passing test's name). Recovery is byte-exact and checked by SHA-256, but each `nikyu read` costs tokens.
- **No API-bill claim:** counts cover tool-output text only, not provider framing, caching or output tokens.

## Install prebuilt binary

No Rust needed. Each [release](https://github.com/Foreseas/Nikyu/releases) has one archive per platform and a `SHA256SUMS` file. Download with the GitHub CLI (`gh auth login` first):

| Platform | Download |
| --- | --- |
| Windows x64 | `gh release download v0.1.1 --repo Foreseas/Nikyu --pattern '*x86_64-pc-windows-msvc.zip' --pattern SHA256SUMS` |
| Linux x64 | `gh release download v0.1.1 --repo Foreseas/Nikyu --pattern '*x86_64-unknown-linux-gnu.tar.gz' --pattern SHA256SUMS` |
| macOS arm64 | `gh release download v0.1.1 --repo Foreseas/Nikyu --pattern '*aarch64-apple-darwin.tar.gz' --pattern SHA256SUMS` |
| macOS x64 | `gh release download v0.1.1 --repo Foreseas/Nikyu --pattern '*x86_64-apple-darwin.tar.gz' --pattern SHA256SUMS` |

Windows (PowerShell): check the hash, unpack, and put `nikyu.exe` on PATH for your user:

```powershell
$zip = Get-Item nikyu-*-x86_64-pc-windows-msvc.zip
(Get-FileHash $zip).Hash.ToLower()            # must equal the line in SHA256SUMS
Select-String -Path SHA256SUMS -Pattern $zip.Name
Expand-Archive $zip -DestinationPath "$env:LOCALAPPDATA\Programs" -Force
$dir = "$env:LOCALAPPDATA\Programs\$($zip.BaseName)"
[Environment]::SetEnvironmentVariable('Path', "$dir;" + [Environment]::GetEnvironmentVariable('Path', 'User'), 'User')
& "$dir
ikyu.exe" --version                  # new terminals find plain nikyu
```

Linux and macOS (sh):

```sh
sha256sum --ignore-missing -c SHA256SUMS      # macOS: shasum -a 256 --ignore-missing -c SHA256SUMS
tar -xzf nikyu-*.tar.gz
mkdir -p ~/.local/bin && cp nikyu-*/nikyu ~/.local/bin/   # ~/.local/bin must be on PATH
nikyu --version
```

The binaries are built by `.github/workflows/release.yml` when a `v*` tag is pushed. macOS may quarantine a downloaded binary; `xattr -d com.apple.quarantine ~/.local/bin/nikyu` clears it.

## Quickstart

Install Rust and your platform's native linker (see [building](docs/USAGE.md)), then:

```sh
cargo install --path crates/cli --locked
nikyu doctor

nikyu run -- cargo test                  # wrap a command, keep its exit status
nikyu run -- python -m pytest -v
nikyu compact build.log --format logs    # compact a file, or - for stdin
nikyu read HANDLE --lines 80:130         # recover the exact original (handle is in the output)
nikyu stats                              # local metrics per encoding
```

A compacted output starts with a marker such as `[nikyu: 140 lines omitted; original=HANDLE; use nikyu read]`. When nothing is omitted, the output is the original, unchanged.

## Configuration

| Setting | Flag | Environment | Default |
| --- | --- | --- | --- |
| Session (share one across commands) | `--session NAME` | `NIKYU_SESSION` | `default` |
| Store directory | `--store PATH` | `NIKYU_STORE` | user app-data, per project and session |
| Token encoding | `--tokenizer` | | `cl100k_base` (also `o200k_base`, `estimate`) |
| Original retention | `--ttl-seconds` | | 86400 (24 h) |
| Session disk quota | `--quota-bytes` | | 134217728 (128 MiB) |
| Output format (compact) | `--format` | | `raw` (also `cargo`, `pytest`, `vitest`, `logs`, `ruff`, `git-status`, `git-diff`, `git-log`, `trace`, `npm`, `pip`, `json`) |
| Keep matching lines | `--keep TEXT` | | none |
| Token budget | `--max-tokens N` | | none |

`run` picks the format from the command (`cargo test|build|check|clippy`, `pytest`, `vitest run`, `ruff check`, `git status`, `git diff`, `git log`, `git show`, `npm install`, `pip install`); `python` and `node` scripts, `cargo run`, `dotnet run` and `java` are compacted with `trace` only when their output holds a stack trace; unknown commands pass through. Format rules: [docs/FORMATS.md](docs/FORMATS.md).

## Commands

| Command | What it does |
| --- | --- |
| `nikyu run -- CMD...` | Run a command once, compact its output, keep the exit status (`--timeout-seconds`, exit 124 on timeout) |
| `nikyu compact [FILE\|-]` | Compact a UTF-8 file or stdin (`--json` adds content and metrics) |
| `nikyu read HANDLE` | Recover the exact original, optionally `--lines A:B` |
| `nikyu count` | Count tokens of UTF-8 text with the selected encoding |
| `nikyu stats` | Local recorded savings, separated by encoding; not an API-bill estimate |
| `nikyu prune` | Delete expired records of the session |
| `nikyu doctor` | Check store access, encoding and capabilities |
| `nikyu mcp --root DIR` | Stdio MCP server confined to DIR: `nikyu_file`, `nikyu_read`, `nikyu_stats` ([docs/MCP.md](docs/MCP.md), [example](examples/mcp.json)) |

## Documentation

- [Build and usage](docs/USAGE.md), [formats](docs/FORMATS.md), [correctness and limits, recovery and privacy](docs/CORRECTNESS.md), [MCP](docs/MCP.md)
- [Evaluation](docs/EVALUATION.md), [verification](docs/VERIFICATION.md), [validation record](VALIDATION.md), [contracts](docs/CONTRACTS.md), [roadmap](docs/ROADMAP.md), [benchmarks](benchmarks/README.md), [contributing](CONTRIBUTING.md)

## License

MIT, see [LICENSE](LICENSE). Copyright (c) 2026 Foreseas. Dependencies keep their own licenses.
