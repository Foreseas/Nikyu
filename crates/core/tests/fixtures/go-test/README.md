# go test fixtures

Real output captured from `go test -count=1 -trimpath` (Go 1.27.3, Linux) on a
small temporary module `example.com/demo`:

- `pass-verbose.stdout.txt`: `go test -count=1 -trimpath -v ./mathutil ./orders ./empty`
  (passing tests, table-driven subtests, parallel subtests, a skipped test, and a package with no test files).
- `fail-verbose.stdout.txt`: `go test -count=1 -trimpath -v ./mathutil ./failing`
  (passing package plus a failing package with a failing test, a failing subtest with passing siblings, and a skipped test).
- `panic.stdout.txt`: `go test -count=1 -trimpath -v ./crash`
  (passing test followed by a nil-pointer dereference panic and goroutine stack trace).
- `build-error.stdout.txt`: `go test -count=1 -trimpath ./broken`
  (compile error before any test runs).
