# mypy fixtures

Real output of mypy 2.4.1 (Python 3.14.5) for four small modules with missing stubs, wrong return types, a missing attribute and a bad assignment, captured on 2026-12-14 on Windows with Node.js 26.2.0 and npm 11.13.0, with the output redirected to a file (so each tool printed its non-terminal form). The temporary project path was replaced with `C:\work` and the user name of the package store path with `user`; line breaks were normalized to LF. Notes follow only the last file's first two errors, because mypy prints them once. They feed `../../diagnostics.rs`, `../../savings.rs` and the CLI tests.

- `errors.stdout.txt`: `mypy pkg`, 24 errors in four files.
