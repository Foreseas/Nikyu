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

## Install

Nikyu is one binary named `nikyu`. Install it once, globally, and use it in any project; no clone is needed. Windows comes first, Linux and macOS follow.

### Windows (PowerShell)

**Prebuilt binary** (no Rust needed). The release is public, so no login or GitHub CLI is required. This downloads the archive, verifies its SHA-256 against `SHA256SUMS`, installs `nikyu.exe` into `%LOCALAPPDATA%\Programs\nikyu` and puts that folder on your user PATH:

```powershell
$v    = (Invoke-RestMethod https://api.github.com/repos/Foreseas/Nikyu/releases/latest).tag_name.TrimStart('v')
$name = "nikyu-$v-x86_64-pc-windows-msvc"
$base = "https://github.com/Foreseas/Nikyu/releases/download/v$v"
$tmp  = Join-Path $env:TEMP "nikyu-$v"
New-Item -ItemType Directory -Force $tmp | Out-Null
Invoke-WebRequest "$base/$name.zip" -OutFile "$tmp\$name.zip"
Invoke-WebRequest "$base/SHA256SUMS" -OutFile "$tmp\SHA256SUMS"
$want = ((Select-String -Path "$tmp\SHA256SUMS" -Pattern "$name.zip" -SimpleMatch).Line -split '\s+')[0]
$have = (Get-FileHash "$tmp\$name.zip" -Algorithm SHA256).Hash.ToLower()
if ($have -ne $want) { throw "SHA-256 mismatch: expected $want, got $have" }
Expand-Archive "$tmp\$name.zip" -DestinationPath $tmp -Force
$dir = Join-Path $env:LOCALAPPDATA 'Programs\nikyu'
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item "$tmp\$name\nikyu.exe" $dir -Force
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (($userPath -split ';') -notcontains $dir) {
    [Environment]::SetEnvironmentVariable('Path', "$dir;$userPath", 'User')
}
& "$dir\nikyu.exe" --version                  # new terminals find plain nikyu
```

**From source** with Cargo (see the [build requirements](#build-requirements-for-source-installs)):

```powershell
cargo install --git https://github.com/Foreseas/Nikyu --locked nikyu
nikyu --version
```

Cargo installs `nikyu.exe` into `%USERPROFILE%\.cargo\bin`, which rustup already puts on PATH.

### Linux and macOS (sh)

Prebuilt binary; pick `T` for your platform (`x86_64-unknown-linux-gnu`, `aarch64-apple-darwin` or `x86_64-apple-darwin`):

```sh
V=$(curl -fsSL https://api.github.com/repos/Foreseas/Nikyu/releases/latest | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p')
T=x86_64-unknown-linux-gnu
curl -fsSLO "https://github.com/Foreseas/Nikyu/releases/download/v$V/nikyu-$V-$T.tar.gz"
curl -fsSLO "https://github.com/Foreseas/Nikyu/releases/download/v$V/SHA256SUMS"
sha256sum --ignore-missing -c SHA256SUMS      # macOS: shasum -a 256 --ignore-missing -c SHA256SUMS
tar -xzf "nikyu-$V-$T.tar.gz"
mkdir -p ~/.local/bin && cp "nikyu-$V-$T/nikyu" ~/.local/bin/   # ~/.local/bin must be on PATH
nikyu --version
```

From source: `cargo install --git https://github.com/Foreseas/Nikyu --locked nikyu` (installs into `~/.cargo/bin`).

The binaries are built by `.github/workflows/release.yml` when a `v*` tag is pushed. macOS may quarantine a downloaded binary; `xattr -d com.apple.quarantine ~/.local/bin/nikyu` clears it.

### Update

- Source install: `cargo install --git https://github.com/Foreseas/Nikyu --locked --force nikyu`
- Prebuilt binary: run the same download commands again; they replace the installed binary.

### Build requirements for source installs

- **Rust 1.98 or newer** (`rustup update stable`, then check `rustc --version`). `cargo install --git` builds with your active toolchain: the pin in `rust-toolchain.toml` only applies inside a clone of the repository.
- **Windows:** the default MSVC toolchain with the Visual Studio C++ Build Tools ("Desktop development with C++"), which is what the release binaries use. A GNU-host Rust toolchain also needs MinGW-w64 tools, including `dlltool`; without them the build stops with `error calling dlltool 'dlltool.exe': program not found`. In that case use the prebuilt binary or switch to the MSVC toolchain.
- **Linux and macOS:** a C compiler and linker (build-essential, or the Xcode command line tools).

### Use it from an MCP host

With the global binary on PATH, the host entry needs no repository path. Only the project root changes per project (see [docs/MCP.md](docs/MCP.md) and the [example](examples/mcp.json)):

```json
{
  "mcpServers": {
    "nikyu": {
      "command": "nikyu",
      "args": ["mcp", "--root", "/absolute/path/to/project"]
    }
  }
}
```

If the host does not search PATH, give the full path instead: `C:/Users/YOU/.cargo/bin/nikyu.exe` (Cargo install) or `C:/Users/YOU/AppData/Local/Programs/nikyu/nikyu.exe` (prebuilt) on Windows, `/home/YOU/.cargo/bin/nikyu` or `/home/YOU/.local/bin/nikyu` on Linux.

## Quickstart

After [installing](#install) `nikyu` globally, run it from any project folder:

```sh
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

## Development

To work on Nikyu itself, clone the repository (the toolchain is pinned in `rust-toolchain.toml`; details in [docs/USAGE.md](docs/USAGE.md)):

```sh
git clone https://github.com/Foreseas/Nikyu
cd Nikyu
cargo build --locked
cargo test --workspace --all-features --locked
cargo install --path crates/cli --locked   # optional: install your local build globally
```

## Documentation

- [Build and usage](docs/USAGE.md), [formats](docs/FORMATS.md), [correctness and limits, recovery and privacy](docs/CORRECTNESS.md), [MCP](docs/MCP.md)
- [Evaluation](docs/EVALUATION.md), [verification](docs/VERIFICATION.md), [validation record](VALIDATION.md), [contracts](docs/CONTRACTS.md), [roadmap](docs/ROADMAP.md), [benchmarks](benchmarks/README.md), [contributing](CONTRIBUTING.md)

## License

MIT, see [LICENSE](LICENSE). Copyright (c) 2026 Foreseas. Dependencies keep their own licenses.
