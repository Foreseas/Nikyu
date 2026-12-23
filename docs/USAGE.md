# Build and usage

## Overview

Local, recoverable context compression for LLM tools. A Foreseas project named after Kuma's Nikyu Nikyu no Mi.

Nikyu compacts supported tool output before it reaches a model, keeps distinct failures and protected lines, and provides handles to recover the exact original. The optimizer runs locally without another LLM, an API key, or a network connection.

This is an initial **0.1.1 prototype**. The CLI, recovery store, text-token accounting, and MCP file tools are implemented. Additional agent hooks, application SDKs, conversation compaction, and end-to-end model-quality evaluation remain on the [roadmap](ROADMAP.md).

## Install and use

Install `nikyu` globally, without cloning: a prebuilt binary or `cargo install --git https://github.com/Foreseas/Nikyu --locked nikyu`. [INSTALL.md](INSTALL.md) has the exact commands for Windows, Linux and macOS, the update command and the build requirements for source installs; the MCP host entry is in [MCP.md](MCP.md#host-setup). Then check the installation from any folder:

```sh
nikyu --version
nikyu doctor
```

## Development build

To work on Nikyu itself, clone the repository first:

```sh
git clone https://github.com/Foreseas/Nikyu
cd Nikyu
cargo build --release --locked
cargo install --path crates/cli --locked   # optional: install your local build globally
```

Inside a clone the toolchain is pinned in `rust-toolchain.toml`; `cargo install --git` ignores that pin and uses your active toolchain (Rust 1.98 or newer). Windows users normally use Rust's MSVC toolchain with Visual Studio C++ Build Tools. Windows gnullvm builds require LLVM-MinGW and an explicit target; see the tested commands in [VALIDATION.md](../VALIDATION.md). With LLVM-MinGW unpacked in `..\.nikyu-build-tools\llvm-mingw-*`, `tools/windows-gnullvm.ps1` runs those commands. Its runnable binary is `target\x86_64-pc-windows-gnullvm\release\nikyu.exe`; a GNU-host `target\debug\nikyu.exe` does not start without MinGW runtime DLLs. Normal builds do not need Python or Node.js.

## Usage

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
nikyu read HANDLE --head 50
nikyu read HANDLE --tail 50 --grep "ERROR|FAIL" -i -C 2
nikyu read HANDLE --grep "Error[E0308]" -F --max-matches 20
nikyu read HANDLE --grep "WARN" -c
nikyu read HANDLE --grep "DEBUG" -v
nikyu read HANDLE --grep "ERROR" -B 1 -A 3
# Stream the full original (even > 1 MiB) or a filtered slice atomically to a file.
nikyu read HANDLE -o recovered.log
nikyu read HANDLE --grep "ERROR" -o errors.log --force

# Inspect handle metadata, list active handles, and check local metrics.
nikyu info HANDLE --json
nikyu info HANDLE --all-sessions --json
nikyu list --format cargo --expired
nikyu list --all-sessions --format logs --limit 10 --json
nikyu stats --by-format
nikyu stats --all-sessions --by-format --json
nikyu doctor --json
nikyu verify --json
nikyu verify --all-sessions --json
nikyu rm HANDLE --json
nikyu sessions --json
nikyu sessions rm SESSION --json
nikyu prune --dry-run --json
nikyu prune --all-sessions --dry-run --json
nikyu prune --all-sessions
nikyu prune
```

Use `--session NAME` consistently when sharing a session between commands. `NIKYU_SESSION` and `NIKYU_STORE` are supported. Run `nikyu --help` and `nikyu run --help` for limits and options.

## Configuration

| Setting | Flag | Environment | Default |
| --- | --- | --- | --- |
| Session (share one across commands) | `--session NAME` | `NIKYU_SESSION` | `default` |
| Store directory | `--store PATH` | `NIKYU_STORE` | user app-data, per project and session |
| Token encoding | `--tokenizer` | | `cl100k_base` (also `o200k_base`, `estimate`) |
| Original retention | `--ttl-seconds` | | 86400 (24 h) |
| Session disk quota | `--quota-bytes` | | 134217728 (128 MiB) |
| Output format (compact) | `--format` | | `raw` (also `cargo`, `pytest`, `vitest`, `logs`, `ruff`, `git-status`, `git-diff`, `git-log`, `trace`, `npm`, `pip`, `dotnet`, `pnpm`, `yarn`, `bun`, `tsc`, `eslint`, `mypy`, `go-test`, `node-test`, `unittest`, `cargo-tree`, `npm-ls`, `pnpm-ls`, `pip-list`, `pip-freeze`, `go-list`, `uv-tree`, `git-ls-files`, `git-branch`, `git-tag`, `git-stash-list`, `git-reflog`, `git-submodule-status`, `git-worktree-list`, `git-remote`, `git-shortlog`, `git-ls-tree`, `git-show-ref`, `git-ls-remote`, `git-for-each-ref`, `json`) |
| Keep matching lines | `--keep TEXT` | | none |
| Token budget | `--max-tokens N` | | none |

`run` picks the format from the command, also through a shell command string (`bash -c`, `pwsh -Command`, `cmd /c`) or `npx` (`cargo test|build|check|clippy`, `pytest`, `vitest run`, `ruff check`, `git status`, `git diff`, `git log`, `git show`, `npm install`, `pnpm|yarn install|add|...`, `bun test`, `tsc`, `eslint`, `mypy`, `pip install`, `dotnet build|test|publish|pack`, and the `package.json` script behind `npm test`, `npm run <script>`, `pnpm|yarn <script>` or `bun run <script>` when it is one plain command); `python` and `node` scripts, `cargo run`, `dotnet run` and `java` are compacted with `trace` only when their output holds a stack trace; unknown commands pass through. Format rules: [FORMATS.md](FORMATS.md).

## Shell completions

`nikyu completions SHELL` prints a completion script for `bash`, `zsh`, `fish`, `powershell` or `elvish`:

```sh
nikyu completions bash > ~/.local/share/bash-completion/completions/nikyu
nikyu completions zsh > ~/.zfunc/_nikyu              # ~/.zfunc must be in fpath
nikyu completions fish > ~/.config/fish/completions/nikyu.fish
nikyu completions powershell | Out-String | Invoke-Expression   # add to $PROFILE
```
