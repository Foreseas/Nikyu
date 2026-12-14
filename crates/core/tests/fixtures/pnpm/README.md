# pnpm fixtures

Real output of `pnpm install`, captured on 2026-12-14 on Windows with Node.js 26.2.0 and npm 11.13.0, with the output redirected to a file (so each tool printed its non-terminal form). The temporary project path was replaced with `C:\work` and the user name of the package store path with `user`; line endings are as the tool wrote them. They feed `../../packages.rs`, `../../savings.rs` and the CLI recovery test.

- `install-small.stdout.txt`: pnpm 12.29.0, five packages with 181 in total.
- `install-legacy-v12.stdout.txt`: pnpm 12.29.0, jest 26, mocha 8, webpack 4, eslint 7, request and rimraf (786 packages, 27 deprecated).
- `install-legacy-v9.stdout.txt`: the same project with pnpm 9.15.9. It separates `WARN` with U+2009 (thin space) characters.
