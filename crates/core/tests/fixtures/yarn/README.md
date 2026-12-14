# yarn fixtures

Real output of `yarn install`, captured on 2026-12-14 on Windows with Node.js 26.2.0 and npm 11.13.0, with the output redirected to a file (so each tool printed its non-terminal form). The temporary project path was replaced with `C:\work` and the user name of the package store path with `user`; line endings are as the tool wrote them. They feed `../../packages.rs` and `../../savings.rs`.

- `install-classic-small.stdout.txt`: yarn 1.22.22, six distinct deprecation warnings.
- `install-classic-legacy.stdout.txt`: yarn 1.22.22, jest 26, mocha 8, webpack 4, eslint 7, request and rimraf: 42 deprecation warnings, many with the same message on different dependency paths.
- `install-berry-legacy.stdout.txt`: yarn 4.19.0 (`@yarnpkg/cli-dist`) on the same project. It prints eleven summary lines and stays unchanged.
