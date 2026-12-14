# vitest fixtures

Real output of `npm test` (`vitest run`, Vitest 5.1.2) in a project with six passing test files, captured on 2026-12-14 on Windows with Node.js 26.2.0 and npm 11.13.0, with the output redirected to a file (so each tool printed its non-terminal form). The temporary project path was replaced with `C:\work` and the user name of the package store path with `user`; line endings are as the tool wrote them. They show that a piped Vitest prints no line per passing file, so they stay unchanged.

- `npm-test-pass.stdout.txt`: 24 tests pass.
- `npm-test-fail.stdout.txt`: one more file with two failing tests; the failure report is kept whole.
