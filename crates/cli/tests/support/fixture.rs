//! Deterministic child process used only by integration tests; not installed by default.
use std::{io::Write, process::Command, time::Duration};
// The spawn scenario intentionally leaves a descendant for the wrapper to reap.
#[allow(clippy::zombie_processes)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args[0].as_str() {
        "emit" => {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&args[1])
                .unwrap();
            writeln!(file, "executed").unwrap();
            for i in 0..100 {
                println!("tests/example.py::test_{i} PASSED [ 50%]");
            }
            println!(
                "=== FAILURES ===\nE assert customer == 9007199254740993\n1 failed, 100 passed"
            );
            eprintln!("stderr evidence stays separate");
            std::process::exit(7);
        }
        "emit-both" => {
            for i in 0..100 {
                println!("tests/out.py::test_{i} PASSED [ 50%]");
                eprintln!("tests/err.py::test_{i} PASSED [ 50%]");
            }
            println!("=== FAILURES ===\nE stdout evidence 9007199254740993\n1 failed");
            eprintln!("=== FAILURES ===\nE stderr evidence 9007199254740995\n1 failed");
            std::process::exit(3);
        }
        "cargo" => {
            // Real cargo output, captured for the core preservation contracts.
            print!(
                "{}",
                include_str!("../../../core/tests/fixtures/cargo/orders-test.stdout.txt")
            );
            eprint!(
                "{}",
                include_str!("../../../core/tests/fixtures/cargo/orders-test.stderr.txt")
            );
            std::process::exit(101);
        }
        "cargo-green" => {
            // Real cargo output of a passing workspace run (stdout only).
            print!(
                "{}",
                include_str!("../../../core/tests/fixtures/cargo/nikyu-workspace-test.stdout.txt")
            );
        }
        "cargo-green-fail" => {
            // The all-green workspace output of `cargo-green`, but the command failed.
            print!(
                "{}",
                include_str!("../../../core/tests/fixtures/cargo/nikyu-workspace-test.stdout.txt")
            );
            std::process::exit(101);
        }
        "nul-lines" => {
            // Valid UTF-8 that contains NUL bytes: binary data in disguise.
            let mut output = std::io::stdout().lock();
            for _ in 0..128 {
                output.write_all(b"abc\0\n").unwrap();
            }
        }
        "pytest-xdist" => {
            // Real `pytest -v -n 4` output, captured for the core preservation contracts.
            print!(
                "{}",
                include_str!("../../../core/tests/fixtures/pytest/orders-xdist-verbose.stdout.txt")
            );
            std::process::exit(1);
        }
        "trace-python" => {
            // Real Python traceback of a failed HTTP request, on stderr.
            println!("starting");
            eprint!(
                "{}",
                include_str!(
                    "../../../core/tests/fixtures/trace/python-requests-timeout.stderr.txt"
                )
            );
            std::process::exit(1);
        }
        "build" => {
            // Real `dotnet build` output of a failed build, on stdout.
            print!(
                "{}",
                include_str!("../../../core/tests/fixtures/dotnet/build-errors.stdout.txt")
            );
            std::process::exit(1);
        }
        "test" if args.get(1).is_some_and(|a| a == "-v") => {
            // Real `go test -v` output with passing and failing tests, on stdout.
            print!(
                "{}",
                include_str!("../../../core/tests/fixtures/go-test/fail-verbose.stdout.txt")
            );
            std::process::exit(1);
        }
        "test" if args.get(1).is_some_and(|a| a == "-json") => {
            // Structured output must stay raw even when lines resemble verbose output.
            print!(
                "{}",
                include_str!("../../../core/tests/fixtures/go-test/pass-verbose.stdout.txt")
            );
        }
        "test" => {
            // Real `dotnet test` output with two failing tests, on stdout.
            print!(
                "{}",
                include_str!("../../../core/tests/fixtures/dotnet/test-failures.stdout.txt")
            );
            std::process::exit(1);
        }
        "tsc-errors" => {
            // Real `tsc -p .` output with eighty errors, on stdout.
            print!(
                "{}",
                include_str!("../../../core/tests/fixtures/tsc/errors.stdout.txt")
            );
            std::process::exit(2);
        }
        "run" => {
            // Real `npm run build` output of a script that runs tsc, on stdout.
            print!(
                "{}",
                include_str!("../../../core/tests/fixtures/tsc/npm-run-build.stdout.txt")
            );
            std::process::exit(2);
        }
        "quiet-errors" => {
            println!("working");
            for _ in 0..4 {
                eprintln!("retrying");
            }
            std::process::exit(1);
        }
        "args" => println!("{}", serde_json::to_string(&args[1..]).unwrap()),
        "binary" => {
            std::io::stdout()
                .write_all(&[0xff, 0x00, 0x0a, 0xfe])
                .unwrap();
            std::io::stderr().write_all(&[0xfe, 0x00]).unwrap();
            std::process::exit(9);
        }
        "legacy-text" => {
            // Invalid UTF-8 without NUL: legacy console bytes, not binary data.
            std::io::stdout().write_all(b"caf\xe9\n").unwrap();
        }
        "utf8-text" => {
            std::io::stdout().write_all("ünï\n".as_bytes()).unwrap();
        }
        "flood" => {
            let block = vec![b'x'; 1024 * 1024];
            let mut output = std::io::stdout().lock();
            for _ in 0..17 {
                output.write_all(&block).unwrap();
            }
            output.write_all(b"END").unwrap();
        }
        "stderr-ok" => {
            for i in 0..100 {
                eprintln!("tests/err.py::test_{i} PASSED [ 50%]");
            }
        }
        "endless-stderr" => {
            // Like `yes >&2`: write until the reader goes away, then exit 5.
            let block = vec![b'y'; 8192];
            let mut output = std::io::stderr().lock();
            loop {
                if let Err(e) = output.write_all(&block) {
                    std::process::exit(if e.kind() == std::io::ErrorKind::BrokenPipe {
                        5
                    } else {
                        6
                    });
                }
            }
        }
        "endless" => {
            // Like `yes`: write until the reader goes away, then exit 5.
            let block = vec![b'y'; 8192];
            let mut output = std::io::stdout().lock();
            loop {
                if let Err(e) = output.write_all(&block) {
                    std::process::exit(if e.kind() == std::io::ErrorKind::BrokenPipe {
                        5
                    } else {
                        6
                    });
                }
            }
        }
        "sleep" => std::thread::sleep(Duration::from_secs(30)),
        "spawn" => {
            Command::new(std::env::current_exe().unwrap())
                .arg("sleep")
                .spawn()
                .unwrap();
        }
        _ => std::process::exit(42),
    }
}
