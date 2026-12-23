# bun fixtures

Real output of bun 1.4.5 (`bun install`, `bun test`), captured on 2026-12-14 on Windows with Node.js 26.2.0 and npm 11.13.0, with the output redirected to a file (so each tool printed its non-terminal form). The temporary project path was replaced with `C:\work` and the user name of the package store path with `user`; line endings are as the tool wrote them. They feed `../../packages.rs` and `../../savings.rs`.

- `install-small.stdout.txt`, `install-legacy.stdout.txt`: `bun install` of the two projects of the pnpm fixtures. Every line is distinct, so they stay unchanged.
- `test-pass.stdout.txt`: `bun test` with 25 passing tests in five files.
- `test-fail.stdout.txt`: the same plus a file with two failing tests (error reports with source excerpts).
- `test-skip-todo.txt`: real output of bun 1.4.4 (`bun test`) with 15 passing tests, 1 `(skip)`, 1 `(todo)` and 1 `(fail)` with error excerpt.
- `test-syntax-error.txt`: real output of bun 1.4.4 (`bun test`) on a file with a syntax error (stays unchanged).
