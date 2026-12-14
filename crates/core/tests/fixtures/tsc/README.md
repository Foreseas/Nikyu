# tsc fixtures

Real output of the TypeScript compiler for a project of eight small files with the same kinds of errors (missing modules, implicit `any`, mismatched types, a misspelled property), captured on 2026-12-14 on Windows with Node.js 26.2.0 and npm 11.13.0, with the output redirected to a file (so each tool printed its non-terminal form). The temporary project path was replaced with `C:\work` and the user name of the package store path with `user`; line breaks were normalized to LF. They feed `../../diagnostics.rs`, `../../savings.rs` and the CLI tests.

- `errors.stdout.txt`: `tsc -p .` with TypeScript 7.0.2, 80 errors, one line each.
- `npm-run-build.stdout.txt`: `npm run build` (`tsc -p .`) with TypeScript 5.4.5: the npm banner and the same 80 errors.
- `errors-multiline.stdout.txt`: TypeScript 5.4.5, four files with four single-line errors and one error with two indented continuation lines each.
