# ESLint fixtures

Real output of ESLint 10.17.0 with the stylish format and `@eslint/js` recommended rules plus `no-console`, `eqeqeq` and `prefer-const`, for six small files with the same problems and one file with fourteen console statements and six loose comparisons, captured on 2026-12-14 on Windows with Node.js 26.2.0 and npm 11.13.0, with the output redirected to a file (so each tool printed its non-terminal form). The temporary project path was replaced with `C:\work` and the user name of the package store path with `user`; line endings are as the tool wrote them. They feed `../../diagnostics.rs`, `../../savings.rs` and the CLI tests.

- `stylish.stdout.txt`: `npx eslint .`, 88 problems.
- `npm-run-lint.stdout.txt`: `npm run lint`, the same with the npm banner.
