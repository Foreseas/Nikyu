# .NET fixtures

Real console output of `dotnet build` and `dotnet test` (xUnit, net9.0) captured on 2026-12-14 with the English UI (`DOTNET_CLI_UI_LANGUAGE=en`), redirected to a file. The project path was replaced with a neutral one (`C:\work\App.Tests`); line breaks were normalized to LF. They feed the contracts in `../../dotnet.rs` and the CLI recovery test.

- `build-warnings.stdout.txt`: a build with two warnings, including the restore lines. MSBuild prints both warnings again below `Build succeeded.`.
- `build-errors.stdout.txt`: a failed build with two errors and one warning, repeated below `Build FAILED.`.
- `test-failures.stdout.txt`: `dotnet test --logger "console;verbosity=normal"` with 12 passing and 2 failing tests: one `Passed` line per passing test, and the failure report.
- `test-passed.stdout.txt`: the same command with 13 passing tests.
