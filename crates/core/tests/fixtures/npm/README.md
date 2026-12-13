# npm fixtures

Real npm output on Windows. They feed the contracts in `../../installers.rs` and the CLI recovery test.

- `install-loglevel-http.txt`: `npm install express lodash axios --loglevel http` in an empty project (npm 11, 2026-12-12).
- `install-not-found.stderr.txt`: `npm install express expresss-validator-missing-pkg --loglevel http` (exit 1, E404). The debug log path names a neutral user.
- `install-deprecated.stderr.txt`, `install-deprecated.stdout.txt`: `npm install` at the default log level of a project with `request`, `glob@7`, `rimraf@3`, `uuid@3`, `babel-eslint`, `eslint@8`, `mkdirp@0.5` and `gulp@4` (npm 11.13, Node 26.2, 2026-12-12), stderr (deprecation warnings) and stdout (summary with funding and audit advice) captured separately.
- `install-deprecated-duplicates.stderr.txt`, `install-deprecated-duplicates.stdout.txt`: the same for `@angular/cli`, `@angular/core`, `@angular/compiler-cli`, `typescript`, `rxjs` and `zone.js` 15: the same `glob@7.2.3` is reported twice.
- `install-native-build-failure.stderr.txt`: the first project plus `node-sass@4.14.1`, which fails to build with node-gyp (exit 1): deprecation warnings, an `EPERM` cleanup warning from Windows, and about 80 `npm error` lines. The project path was replaced by a neutral one.
- `install-peer-conflict.stderr.txt`: `react@18`, `react-dom@18`, `react-test-renderer@16` (exit 1, `ERESOLVE`). Nothing in it repeats, so it passes through unchanged.
