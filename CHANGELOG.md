# Changelog

All notable changes to this project are documented in this file. The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- Targeted single-handle deletion: `Store::delete` (returning `DeleteReport` with `handle`, `deleted`, and `freed_bytes`, validating handle format strictly and refusing symlinks/non-existent handles), CLI `nikyu rm <HANDLE> [--json]` (alias `delete`), and the 11th MCP tool `nikyu_delete`.
- New `git-reflog` format (`--format git-reflog`) and `run` auto-detection for `git reflog` / `git reflog show` (including leading `-C`, `--git-dir`, `--work-tree`, `--no-pager`; keeping `expire`, `delete`, `exists`, `list`, `drop`, and `-p`/`--patch`, `--stat`, `--numstat`, `--shortstat`, `--name-only`, `--name-status`, `--format`, `--pretty`, `-z`, `--raw`, `--full-diff`, and help flags raw): preserves the first 8 and last 4 `<hex> <ref>@{...}:` entries, `--keep` lines, and warnings/errors in O(1) extra memory (measured `o200k_base` savings: 83%).
- MCP `nikyu_export` (10th stdio MCP tool): streams an archived original (including payloads > 1 MiB) via `Store::export_to_writer` atomically to a destination strictly confined within `--root` (rejecting `..` traversal, symlinks, internal `.git`/`.nikyu`/store paths, and existing files unless `overwrite: true`), leaving no destination or temporary file behind on SHA-256 verification failure.
- New `git-stash-list` format (`--format git-stash-list`) and `run` auto-detection for `git stash list` (including leading `-C`, `--git-dir`, `--work-tree`, `--no-pager`; keeping bare `git stash`, other stash subcommands, and `-p`/`--patch`, `--stat`, `--numstat`, `--shortstat`, `--name-only`, `--name-status`, `--format`, `--pretty`, `-z`, `--raw`, `--full-diff`, and help flags raw): preserves the first 8 and last 4 `stash@{N}:` entries, `--keep` lines, and warnings/errors in O(1) extra memory (measured `o200k_base` savings: 82%).
- Streaming `Store::export_to_writer` (O(1) memory with full SHA-256 verification) and `nikyu read -o/--output <FILE> [--force]` for atomic file recovery of full originals (without the 1 MiB stdout cap) or filtered views (`--head`, `--tail`, `--lines`, `--grep`), refusing existing files without `--force` and symlinks even with `--force`, and leaving no partial file on integrity/I/O errors.
- New `git-tag` format (`--format git-tag`) and `run` auto-detection for `git tag` / `-l` / `--list` (including leading `-C`, `--git-dir`, `--work-tree`, `--no-pager`; keeping `-n`/`-n<N>`, `--format`, `--column`, help, mutation/verification flags, and positional tag-creation arguments outside `-l`/`--list` raw): preserves the first 8 and last 4 tags, `--keep` lines, and warnings/errors in O(1) extra memory (measured `o200k_base` savings: 83%).
- MCP `nikyu_doctor` (read-only local server and store diagnostics including `version`, `transform_version`, store path/status, session, tokenizer, formats, and limits) and `nikyu_count` (local `o200k_base` token, byte, and line counting for a UTF-8 string), expanding the stdio MCP server to 9 tools.
- New `git-branch` format (`--format git-branch`) and `run` auto-detection for `git branch` / `-a` / `-r` (including leading `-C`, `--git-dir`, `--work-tree`, `--no-pager`; keeping verbose, `--format`, `--show-current`, `--column`, help, mutation flags, and positional branch-creation arguments raw): preserves the active `* ` branch, `+ ` worktree branches, standard branches (`main`, `master`, `dev`, `develop` and `origin` refs/HEAD), the first 8 and last 4 remaining branches, `--keep` lines, and warnings/errors in O(1) extra memory (measured `o200k_base` savings: 81%).
- New `git-ls-files` format (`--format git-ls-files`) and `run` auto-detection for `git ls-files` (including leading `-C`, `--git-dir`, `--work-tree`; keeping `-z`, `-s`/`--stage`, `--debug`, `--eol`, `--format`, `-t`, `-v`, `-f`, `-k`, `-u`, `--resolve-undo`, and help flags raw): preserves the first 8 and last 4 file paths, `--keep` lines, and warnings/errors while omitting clean middle paths in O(1) extra memory (measured `o200k_base` savings: 88%).
- MCP `nikyu_verify` (read-only store integrity check matching `nikyu verify --json`) and `nikyu_prune` (optional `dry_run: true` preview or live expired-record pruning matching `nikyu prune --json`) tools, expanding the stdio MCP server to 7 tools.
- New `uv-tree` format (`--format uv-tree`) and `run` auto-detection for `uv tree` and `uv pip tree` (including wrappers such as `env`, `sh -c`, and `timeout`; keeping `-d`/`--depth`, `--invert`, `--outdated`, `--show-sizes`, and help/version flags raw): preserves root packages, direct (depth-1) dependencies, `--keep` lines, legend/environment headers, and warnings/errors while omitting clean depth >= 2 transitive subtrees in O(1) extra memory (measured `o200k_base` savings: 40%).
- Read-only store integrity verification via `Store::verify()` (`VerifyReport`, streaming SHA-256 in O(1) memory) and CLI `nikyu verify [--json]` (exits 0 when clean, 1 when corruption, missing/mismatched archives, orphans, stale staging, or quarantined files are detected), plus `Store::prune_dry_run()` / `Store::prune_report()` and `nikyu prune [--dry-run] [--json]` for read-only expiration previews and structured prune summaries.
- Streaming `nikyu_store::bounded_reader` (`BoundedSlice`, O(1) extra memory beyond `max_bytes`) and `Store::read_bounded` (UTF-8-safe bounded prefix with full-file SHA-256 verification), wired into CLI `nikyu read` and MCP `nikyu_read`/`nikyu_file` whole-source paths so zero whole-file recovery loads remain across CLI and MCP.
- New `go-list` format (`--format go-list`) and `run` auto-detection for `go list -m all` (including leading `-C dir`; keeping `-json`, `-f`/`--format`, `-m` without `all`, `-e`, `-versions`, `-u`, and help flags raw): preserves the main module, `replace` lines (`=>`), `--keep` lines, warnings/errors, and the first 8 and last 4 clean transitive module lines while omitting clean middle transitive lines in O(1) extra memory (measured `o200k_base` savings: 64%).
- New `pip-freeze` format (`--format pip-freeze`) and `run` auto-detection for `pip freeze` / `python -m pip freeze` / `uv pip freeze` (keeping `-r`/`--requirement` and help/version flags raw): preserves the first 8 and last 4 clean `pkg==version` pins, editable (`-e`), VCS/direct URL (`@`), comment, `--keep`, and warning/error lines while omitting clean middle pins in O(1) extra memory (measured `o200k_base` savings: 49-76%).
- Streaming `nikyu_store::range_reader` (`RangeSlice`, O(1) extra memory over `BufRead`) and `Store::read_range` (with full-file SHA-256 verification and UTF-8-safe `max_bytes` truncation), wired into `nikyu read --lines START:END` and MCP `nikyu_read`/`nikyu_file` (`start_line`/`end_line`, including combined `grep`) so all recovery paths (`head`, `tail`, `range`, `grep`) stream without full-file loads.
- New `pip-list` format (`--format pip-list`) and `run` auto-detection for `pip list` / `python -m pip list` / `uv pip list` (keeping non-`columns` `--format`, `-o`/`--outdated`, and `-v`/`--verbose` raw): preserves environment headers, table headers, first 8 and last 4 packages, editable rows, `--keep` lines, and warnings/notices while omitting clean middle package rows in O(1) extra memory.
- Streaming `nikyu_core::grep_reader` (O(1) memory over `BufRead`), `Store::grep` (streaming with full-file SHA-256 verification), and asymmetric `-B`/`--before-context` & `-A`/`--after-context` flags in `nikyu read --grep` (plus `before_context`/`after_context` in MCP `nikyu_read` and `nikyu_file`, streaming whole-archive/whole-file greps without loading the full payload into RAM).
- New `pnpm-ls` format (`--format pnpm-ls`) and `run` auto-detection for `pnpm ls` / `pnpm list` (including leading global flags such as `-C`/`--dir`/`--filter`/`-r`, while keeping `--json`, `-P`/`--parseable`, `--long`, `--depth`, and `--only-projects` raw): preserves project/workspace headers, section headers, direct dependencies, and problem/warning/error lines while omitting clean transitive depth >= 2 nodes in O(1) extra memory.
- `nikyu list --format <FORMAT>` and `--expired` flags, MCP `nikyu_list` `format` and `include_expired` parameters, and `Store::list_with` / `ListOptions` with `StoredEntry::expired` so callers can filter handles by format and inspect unpruned expired records.

- New `npm-ls` format and `run` auto-detection for `npm ls` / `npm list` (supporting Unicode and `--unicode=false` ASCII while keeping `--json`, `-p`/`--parseable`, `-l`/`--long`, `--depth`, and `ll`/`la` raw): preserves root headers, direct (depth-1) dependencies, deep dependency problem lines (`UNMET`, `invalid:`, `extraneous:`, `missing:`), and `npm error`/`npm warn` lines while omitting clean depth >= 2 transitive subtrees.

- MCP `nikyu_info` tool for handle metadata inspection without loading the archived payload, plus `nikyu stats --by-format` (combinable with `--json`, backed by `Store::stats_by_format` / `Store::stats_detailed`, and MCP `nikyu_stats` `by_format` option) for deterministic per-format savings breakdowns.

- New `cargo-tree` format and `run` auto-detection for `cargo tree` (supporting UTF-8 and `--charset ascii` while keeping `-i`/`--invert`, `-d`/`--duplicates`, `--depth`, `-f`/`--format`, and non-`indent` `--prefix` raw): preserves root crates, direct (depth-1) dependencies, and errors/warnings while omitting depth >= 2 transitive subtrees.

- `nikyu read --grep` supports `-v`/`--invert-match` (and MCP `nikyu_read` / `nikyu_file` support `invert_match`) via `GrepOptions::invert_match` in `nikyu-core`.
- `nikyu info HANDLE [--json]` (backed by `Store::info`) inspects metadata for a single stored handle (status, line count, SHA-256, bytes, tokens, timestamps) without loading the payload body into context, and `nikyu doctor --json` emits machine-readable diagnostics.

- `nikyu read --grep` supports `-F`/`--fixed-strings`, `-c`/`--count`, and `--max-matches N` (and MCP `nikyu_read` / `nikyu_file` support `fixed_strings`, `count_only`, and `max_matches`), backed by a zero-regex whole-buffer literal fast path in `nikyu_core::grep`.

- `nikyu read --head N` / `--tail N` and MCP `nikyu_read` / `nikyu_file` `head_lines` / `tail_lines` parameters for streaming, memory-bounded recovery of leading or trailing lines with original 1-based line numbers (combinable with `grep`, verifying SHA-256 on stored handles).

- New `unittest` format and `run` auto-detection for `python -m unittest` (`python`, `python3`, `py`, including leading interpreter flags and wrappers): omits verbose passing test lines (`... ok`) while preserving failures, errors, skips, expected failures, full tracebacks and summaries.

- `nikyu list [--limit N] [--json]` (backed by `Store::list`) and MCP `nikyu_list` list active session handles newest first with size, format and archive metadata while safely ignoring corrupt or foreign files.
- MCP `nikyu_file` supports optional `grep`, `context` and `ignore_case` parameters (combinable with `start_line`/`end_line`, bounded to 128 KiB), matching `nikyu_read`.

- `run` unwraps `poetry run`, `pipenv run`, `pdm run`, `hatch run`, GNU `timeout`, and `python -m ruff check` for format detection.
- New `node-test` format and `run` auto-detection for `node --test` (keeping non-`spec` `--test-reporter` formats and `--watch` raw): omits passing test lines and fully passing suite headers while preserving failures, skips, todos, `ℹ` summaries and full `✖ failing tests:` details.
- `nikyu read` supports `--grep PATTERN` (with `-C`/`--context` and `-i`/`--ignore-case`, combinable with `--lines`) and MCP `nikyu_read` supports optional `grep`, `context` and `ignore_case` parameters for memory-bounded regex search over stored originals.
- `run` detects `go test` after Go's leading `-C dir` (or `-C=dir`) flag, such as `go -C api test ./...`.
- `run` unwraps POSIX shell `-c` wrappers when separate short flags, long login/profile options or `-o opt` appear before `-c` (with an optional `--` before the command string); interactive, trace and noexec shell options still pass through.
- `run` unwraps `uvx` and `uv tool run` as command wrappers, the same way as `uv run`, `npx` and `bunx`.
- `run` unwraps `env` (with `-i`, `-u`, `-C`, `--` and `KEY=VALUE` assignments), `command` and `exec` wrappers, including nested combinations such as `env CI=1 uv run pytest`.
- Single-source-of-truth `Format::ALL` / `Format::as_str` driving `FromStr`, `nikyu doctor` and the MCP schema, backed by anti-drift and edge-case robustness tests across every format.
- Global install scripts (`scripts/install.sh` for Linux/macOS and `scripts/install.ps1` for Windows) with SHA-256 verification against `SHA256SUMS`, plus `aarch64-unknown-linux-gnu` and static `x86_64-unknown-linux-musl` release targets.
- New `go-test` format and `run` auto-detection for `go test` (keeping `go test -json` raw): omits passing test lifecycle and `t.Log` lines while preserving failures, skips, panics, build errors and package summaries.
- `run` unwraps `npm exec`, `yarn exec`, `pnpm dlx`, `yarn dlx` and `bun x` by the inner command they start, the same way as for `npx`, `bunx` and `pnpm exec`.
- New `dotnet` format for `dotnet build`, `test`, `publish` and `pack`: omits restore chatter, passing-test lines and the second copy of each MSBuild diagnostic repeated below the build result.
- New `pnpm`, `yarn`, `bun`, `tsc`, `eslint` and `mypy` formats: pnpm progress lines except the last, grouped yarn classic deprecation warnings, passing bun tests, and repeated tsc, eslint (stylish) and mypy messages as one line that names every location.
- `run` follows the `package.json` script that `npm test`, `npm run <script>`, `pnpm`, `yarn` or `bun run <script>` starts and uses the format of the command it runs, unless a directory or workspace option is given.
- `run` judges a shell command string (`sh`/`bash`/`zsh`/`fish -c`, `pwsh`/`powershell -Command`, `cmd /c`) and `npx`, `bunx` or `pnpm exec` by the one plain command it starts; compound strings still pass through.
- New `nikyu completions SHELL` command for bash, zsh, fish, PowerShell and elvish.
- New [docs/INSTALL.md](docs/INSTALL.md) with global install, checksum verification, update and build requirements.

### Changed
- Optimized `diagnostics_view` (`eslint`/`tsc`/`mypy`), `go-test`, `node-test`, and `unittest` filters with per-scope map clearing, inline 2-location storage, zero-allocation count formatting, reusable chunk sets, contiguous slice copying, reverse summary detection, and instant tail-copying on failure/details sections (100% byte-identical output verified via `cmp`; 7-run interleaved 4 MiB release CLI median: `eslint` 34.16 ms -> 26.41 ms, -22.7%; `unittest` 18.05 ms -> 16.17 ms, -10.4% / details 21.00 ms -> 19.00 ms, -9.5%; `go-test` 28.13 ms -> 26.21 ms, -6.8%; `node-test` 21.29 ms -> 20.90 ms, -1.9%; `mypy` 22.89 ms -> 22.48 ms, -1.8%; `tsc` 23.43 ms -> 23.36 ms, -0.3%).
- Optimized `yarn`, `pnpm`, and `ruff` filters with dedicated slice-copying loops, single-pass zero-allocation deprecation grouping, reverse `Progress: resolved` lookup, and fast repeat-stride matching (byte-identical output; 4 MiB release CLI median: `yarn` -21.3%, `pnpm` -12.3%, `ruff` -6.8%).
- Optimized `trace`, `dotnet`, and `npm` filters in `nikyu-core` with contiguous slice-copying (`emit_verbatim`/`flush_copy`), zero-allocation frame-omission formatting, fast identical-line repeat guards, gated `Policy` checks, prefix/suffix-first fast paths, and ASCII byte checks (100% byte-identical output; release-build 7-run interleaved median end-to-end CLI benchmark on 4 MiB inputs: `trace` 40.15 ms -> 33.07 ms, -17.6%; `dotnet` 21.92 ms -> 17.87 ms, -18.5%; `npm` 19.71 ms -> 17.70 ms, -10.2%).
- Optimized `cargo` and `pytest` filters in `nikyu-core` with contiguous slice-copying (`emit_verbatim`/`flush_copy`), zero-allocation progress markers, fast protected-section tail-copying, gated `ReportTail`/`Policy` checks, and a provably-shorter `cargo_test_success` fast path that skips redundant `line_view` scans (100% byte-identical output; release-build 7-run median end-to-end CLI benchmark: `cargo` 4.00 MiB all-pass 25.25 ms -> 21.69 ms, -14.1%; `pytest` 4.02 MiB mixed 32.39 ms -> 25.76 ms, -20.5%).
- Optimized `git-diff` and `git-log` filters in `nikyu-core` with contiguous slice-copying fast paths, fast byte-level line-ending stripping, zero-allocation `---`/`+++` path matching, zero-allocation `ContextRun` gap formatting, and direct zero-allocation `git log` commit-header emission (100% byte-identical output; release-build 7-run median end-to-end CLI benchmark: `git-diff` 5.0 MiB 34.51 ms -> 31.11 ms, -9.9%; `git-log` 4.2 MiB 30.37 ms -> 23.55 ms, -22.5%).
- Optimized `logs` and `json` filters in `nikyu-core` with dedicated slice-copying fast paths and zero-allocation repeat formatting (`logs_view`, byte-slice chunk-copying `json_whitespace`, and `writeln!` in `push_repeat`), preserving 100% byte-identical output while reducing end-to-end release CLI median time on 4 MiB inputs (`logs`: 17.91 ms -> 15.71 ms, -12.3%; `json`: 24.70 ms -> 21.22 ms, -14.1%).
- Replaced the final 5 `LazyLock<Regex>` parsers in `nikyu-core` (`npm` deprecations/funding, `yarn` deprecations, and Python/Rust `trace` library paths; `filters.rs` now has zero runtime regexes) with byte-identical zero-regex slice parsers (release 7-run median on 4 MiB inputs: `npm` 458.89 ms -> 432.75 ms, `yarn` 603.58 ms -> 548.64 ms, `trace` 619.49 ms -> 576.49 ms).
- Replaced 15 hot per-line `LazyLock<Regex>` parsers in `nikyu-core` (`pytest`/`xdist`, `cargo`, and `pip`, dropping `filters.rs` from 20 to 5 regex statics) with byte-identical zero-regex slice parsers (release 7-run median on 4–5 MiB inputs: `pytest` 119.34 ms -> 34.16 ms, `pip` 52.15 ms -> 27.39 ms, `cargo` 31.84 ms -> 22.08 ms).
- Converted `diagnostics_view` (`tsc`, `mypy`, `eslint`) from two-pass scanning with intermediate `join`/`format!` allocations to a single-pass indexed scan writing directly into the output buffer, and replaced 12 per-line regexes across `pnpm`, `dotnet`, and `trace` with zero-regex slice parsers (100% byte-identical output; 4 MiB release CLI medians: `pnpm` 31.54 -> 17.76 ms, `eslint` 40.35 -> 28.93 ms, `trace` 46.39 -> 35.59 ms, `tsc` 32.74 -> 25.32 ms).

- Replaced eight per-line regular expressions in `nikyu-core` (`tsc`, `mypy`, `eslint`, `vitest`, `git-diff`, `git-log`, and `npm` HTTP log filters) with byte-identical zero-regex slice parsers backed by regex-equivalence tests, speeding up 4 MiB release-mode compaction by 3.9x for `tsc`, 3.7x for `mypy`, 1.8x for `eslint`, 1.4x for `git-log`, and 1.2x for `git-diff`.

- Optimized `nikyu-core` hot paths with byte-identical output: `compact` avoids redundant full-input copies and comparisons on passthrough/unchanged inputs, `pytest` uses a single-pass pre-scan and zero-regex passing-line parser, `cargo` replaces per-line regex checks with slice fast paths, and `logs`/`ruff` skip repeat lookahead when the next line differs.

- `run` unwraps `uv run` as a general command wrapper (including `-m` / `--module`), so formats apply to the inner command the same way as for `npx` or a shell `-c` string.
- Shorter README with a quickstart; install, MCP host setup, configuration and shell completions moved to [docs/INSTALL.md](docs/INSTALL.md), [docs/MCP.md](docs/MCP.md) and [docs/USAGE.md](docs/USAGE.md).
- Install instructions lead with global installs and no longer need a GitHub CLI login; the broken PowerShell line is fixed.
- [examples/mcp.json](examples/mcp.json) uses `nikyu` from PATH instead of an absolute path.

### Fixed

- MCP JSON-RPC 2.0 protocol hardening: invalid request `id` types now return `id: null` with `-32600` instead of echoing the invalid `id`, non-structured `params` and non-object `tools/call` `arguments` return `-32602`, backed by deterministic stdio framing/OOM-guard tests and multi-threaded store concurrency and integrity tests.

- `run` keeps `bun test` output raw when non-default or structured reporters are requested (`--reporter=junit`, `--reporter junit`, `--reporter=dots`, `--reporter-outfile`), and `Format::Bun` uses a zero-regex slice check backed by real `bun test` skip/todo and syntax-error fixtures.

- `run` keeps machine-readable output raw for `git status --porcelain`, `git ... -z`, `cargo test -- --format json|terse`, and `vitest run -r json`.
- `nikyu_store::lines` avoids integer overflow on extreme line ranges (such as `1:usize::MAX`), and `Store::stats` uses saturating arithmetic.
- MCP stdio server ignores blank lines on stdin and treats `"arguments": null` in `tools/call` the same as an omitted object.
- `run` retries launching a program a few times when Linux reports `ETXTBSY` for a freshly written executable, instead of failing with exit code 126.
- `run` keeps `ruff check`, `cargo`, `mypy` and `vitest run` output raw when a structured or non-text format is requested (`--output-format json`, `--message-format json`, `--output json`, `--reporter json` and similar).
- `run` no longer treats every `-w` as watch or workspace: Git `-w` (`--ignore-all-space`) and `uv run -w` (`--with`) use their normal formats again; `-w` still forces raw passthrough on tools where it means watch or workspace.
- Store records are written with schema 2, which Nikyu 0.1.x skips instead of quarantining them as corrupt when they name a format it does not know, so both versions can share a store without losing originals. Records of schema 1 are still read.
- An MCP `nikyu_file` line range no longer gets a summary of the whole run, such as `cargo test: all passed`.
- A program path with backslashes (`C:\tools\dotnet.exe`) inside a shell command string is now recognized on every host.
- Directory and workspace options after the script name, such as `npm run build --workspace web` or `--prefix web`, keep the output raw instead of following the script of the current directory.
- `git show REV:path`, which prints a file at a revision, keeps its output raw instead of treating it as a diff.
- A `git-diff` input that is cut off inside a hunk stays unchanged instead of being compacted as if the hunk were complete.

## [0.1.1] - 2026-12-13

### Added

- Initial public release.
- `nikyu run`, `compact`, `read`, `count`, `stats`, `prune`, `doctor` and `mcp` commands; every omitted line is stored locally under a handle and recovered exactly with `nikyu read`.
- Formats `cargo`, `pytest`, `vitest`, `logs`, `ruff`, `git-status`, `git-diff`, `git-log`, `trace`, `npm`, `pip` and `json`; `run` picks the format from the command, unknown output passes through unchanged.
- Stdio MCP server with `nikyu_file`, `nikyu_read` and `nikyu_stats`, confined to one root.
- Prebuilt binaries for Windows x64, Linux x64, macOS x64 and macOS arm64 with `SHA256SUMS`.
- MIT license.

[Unreleased]: https://github.com/Foreseas/Nikyu/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/Foreseas/Nikyu/releases/tag/v0.1.1
