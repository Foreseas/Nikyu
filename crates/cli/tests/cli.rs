#![cfg(feature = "test-fixture")]
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn nikyu(root: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nikyu"));
    command
        .current_dir(root)
        .env("NIKYU_STORE", root.join(".nikyu"))
        .env_remove("NIKYU_SESSION");
    command
}
fn fixture() -> &'static str {
    env!("CARGO_BIN_EXE_nikyu-fixture")
}

#[test]
fn wrapper_executes_once_preserves_exit_status_and_streams_and_recovers_original() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join("executions");
    let output = nikyu(root.path())
        .args(["run", "--format", "pytest", "--", fixture(), "emit"])
        .arg(&marker)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "executed\n");
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "stderr evidence stays separate\n"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("9007199254740993"));
    assert!(!stdout.contains("test_99 PASSED"));
    let handle = stdout
        .split("original=")
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let recovered = nikyu(root.path()).args(["read", handle]).output().unwrap();
    assert!(recovered.status.success());
    assert!(
        String::from_utf8(recovered.stdout)
            .unwrap()
            .contains("test_99 PASSED")
    );
}

#[test]
fn failed_store_preserves_output_without_reexecuting() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("blocked"), "not a directory").unwrap();
    let marker = root.path().join("executions");
    let output = nikyu(root.path())
        .args([
            "--store",
            "blocked",
            "run",
            "--format",
            "pytest",
            "--",
            fixture(),
            "emit",
        ])
        .arg(&marker)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "executed\n");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("test_99 PASSED"));
    assert!(!stdout.contains("[nikyu:"));
}

#[test]
fn argv_boundaries_binary_streams_and_missing_program_are_preserved() {
    let root = tempfile::tempdir().unwrap();
    let values = ["a b", "", "$(not-executed)", ";", "--tokenizer", "東京"];
    let output = nikyu(root.path())
        .args(["run", "--", fixture(), "args"])
        .args(values)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Vec<String>>(&output.stdout).unwrap(),
        values
    );
    let output = nikyu(root.path())
        .args(["run", "--format", "logs", "--", fixture(), "binary"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    assert_eq!(output.stdout, [0xff, 0, 0x0a, 0xfe]);
    assert_eq!(output.stderr, [0xfe, 0]);
    let output = nikyu(root.path())
        .args(["run", "--", "nikyu-deliberately-nonexistent-9d2ebedc"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(127));
}

#[test]
fn oversized_stream_falls_back_without_truncation() {
    let root = tempfile::tempdir().unwrap();
    let output = nikyu(root.path())
        .args(["run", "--format", "logs", "--", fixture(), "flood"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout.len(), 17 * 1024 * 1024 + 3);
    assert!(output.stdout.ends_with(b"END"));
}

#[test]
fn timeout_covers_descendants_holding_output_pipes_after_parent_exits() {
    let root = tempfile::tempdir().unwrap();
    let start = Instant::now();
    let output = nikyu(root.path())
        .args([
            "run",
            "--format",
            "logs",
            "--timeout-seconds",
            "1",
            "--",
            fixture(),
            "spawn",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(124));
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn compact_budget_failure_and_estimated_budget_are_explicit() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("input.txt"),
        "ERROR: retain customer 9007199254740993",
    )
    .unwrap();
    let output = nikyu(root.path())
        .args(["compact", "input.txt", "--max-tokens", "1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("cannot fit")
    );
    let output = nikyu(root.path())
        .args([
            "--tokenizer",
            "estimate",
            "compact",
            "input.txt",
            "--max-tokens",
            "999",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn mcp_handshake_file_compaction_recovery_and_root_confinement() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    let original = "WARN important repeated record number=123456789\n".repeat(100);
    std::fs::write(root.path().join("tool.txt"), &original).unwrap();
    let mut child = nikyu(root.path())
        .args(["mcp", "--root", "."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut exchange = |request: Value| -> Value {
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let init = exchange(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "nikyu");
    let list = exchange(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 13);
    let file = exchange(
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nikyu_file","arguments":{"path":"tool.txt","format":"logs"}}}),
    );
    assert_eq!(file["result"]["isError"], false);
    let text = file["result"]["content"][0]["text"].as_str().unwrap();
    let handle = text
        .split("original=")
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let recovered = exchange(
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nikyu_read","arguments":{"handle":handle,"start_line":1,"end_line":2}}}),
    );
    assert_eq!(
        recovered["result"]["content"][0]["text"],
        original
            .lines()
            .take(2)
            .map(|s| format!("{s}\n"))
            .collect::<String>()
    );
    let denied = exchange(
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"nikyu_file","arguments":{"path":outside.path()}}}),
    );
    assert_eq!(denied["result"]["isError"], true);
    let denied = exchange(
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"nikyu_read","arguments":{"handle":"../escape"}}}),
    );
    assert_eq!(denied["result"]["isError"], true);
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn parallel_processes_share_a_session_and_a_held_lock_is_explained_per_path() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("repeated.log"),
        "same repeated log line\n".repeat(3000),
    )
    .unwrap();
    let compact = |lock_timeout: &str| {
        nikyu(root.path())
            .args(["--lock-timeout-seconds", lock_timeout])
            .args(["compact", "repeated.log", "--format", "logs"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    // Generous wait for the correctness check; the held-lock part uses the 5 s default.
    let children: Vec<_> = (0..8).map(|_| compact("30")).collect();
    for child in children {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8(output.stdout)
                .unwrap()
                .contains("[nikyu:")
        );
    }

    // Another process keeps the session lock for longer than the 5 s wait.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.path().join(".nikyu/sessions/default/.lock"))
        .unwrap();
    lock.lock().unwrap();
    let start = Instant::now();
    let blocked_compact = compact("5");
    let marker = root.path().join("executions");
    let blocked_run = nikyu(root.path())
        .args(["run", "--format", "pytest", "--", fixture(), "emit"])
        .arg(&marker)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let blocked_read = nikyu(root.path())
        .args(["read", &"0".repeat(32)])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut blocked_mcp = nikyu(root.path())
        .args(["mcp", "--root", "."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = blocked_mcp.stdin.take().unwrap();
        for message in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"nikyu_stats","arguments":{}}}),
        ] {
            writeln!(stdin, "{message}").unwrap();
        }
    }

    let output = blocked_compact.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("no output emitted"), "{stderr}");
    assert!(stderr.contains("store is busy"), "{stderr}");
    assert!(!stderr.contains("preserved"), "{stderr}");

    let output = blocked_run.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "executed\n");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("test_99 PASSED"));
    assert!(!stdout.contains("[nikyu:"));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("nikyu: preserving original output: store is busy"),
        "{stderr}"
    );

    let output = blocked_read.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("original not read; retry: store is busy"),
        "{stderr}"
    );

    let output = blocked_mcp.wait_with_output().unwrap();
    let responses: Vec<Value> = output
        .stdout
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(responses[1]["result"]["isError"], true);
    let text = responses[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(
        text.contains("stats unavailable; retry the tool call: store is busy"),
        "{text}"
    );
    assert!(start.elapsed() >= Duration::from_millis(4500));
    drop(lock);
}

#[test]
fn oversized_mcp_message_is_rejected_and_the_server_keeps_serving() {
    let root = tempfile::tempdir().unwrap();
    let mut server = nikyu(root.path())
        .args(["mcp", "--root", "."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = server.stdin.take().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}})
        )
        .unwrap();
        // Larger than the 1 MiB limit, with a readable id the server must not trust.
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":2,"method":"ping","params":{"pad":"x".repeat(1024 * 1024 + 10)}})
        )
        .unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":3,"method":"ping"})).unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":4,"method":"tools/list"})
        )
        .unwrap();
    }
    let output = server.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let responses: Vec<Value> = output
        .stdout
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(responses.len(), 4);
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[1]["id"], Value::Null);
    assert_eq!(responses[1]["error"]["code"], -32600);
    assert!(
        responses[1]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("exceeds 1 MiB")
    );
    assert_eq!(responses[2], json!({"jsonrpc":"2.0","id":3,"result":{}}));
    assert_eq!(responses[3]["id"], 4);
    assert_eq!(
        responses[3]["result"]["tools"].as_array().unwrap().len(),
        13
    );
}

#[test]
fn blank_keep_values_are_rejected_in_cli_and_mcp() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("repeated.log"),
        "same repeated log line\n".repeat(100),
    )
    .unwrap();
    for keep in ["", "   ", "\t"] {
        let output = nikyu(root.path())
            .args([
                "compact",
                "repeated.log",
                "--format",
                "logs",
                "--keep",
                keep,
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "keep {keep:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains("keep values must not be empty or whitespace-only"),
            "{stderr}"
        );
    }
    // A real keep value still works.
    let output = nikyu(root.path())
        .args([
            "compact",
            "repeated.log",
            "--format",
            "logs",
            "--keep",
            "same",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());

    let mut server = nikyu(root.path())
        .args(["mcp", "--root", "."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = server.stdin.take().unwrap();
        for message in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"nikyu_file","arguments":{"path":"repeated.log","format":"logs","keep":[" "]}}}),
        ] {
            writeln!(stdin, "{message}").unwrap();
        }
    }
    let output = server.wait_with_output().unwrap();
    let responses: Vec<Value> = output
        .stdout
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(responses[1]["result"]["isError"], true);
    assert!(
        responses[1]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("keep values must not be empty or whitespace-only")
    );
}

#[test]
fn invalid_line_ranges_explain_the_expected_syntax() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("repeated.log"),
        "same repeated log line\n".repeat(100),
    )
    .unwrap();
    let output = nikyu(root.path())
        .args(["compact", "repeated.log", "--format", "logs"])
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let handle = stdout
        .split("original=")
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    // Syntax errors are reported before the store is read, even for an unknown handle.
    for (handle, spec) in [
        (handle.as_str(), "abc"),
        (handle.as_str(), "5"),
        (handle.as_str(), "0:3"),
        (handle.as_str(), "9:3"),
        (handle.as_str(), "1:x"),
        ("0123456789abcdef0123456789abcdef", "80-130"),
    ] {
        let output = nikyu(root.path())
            .args(["read", handle, "--lines", spec])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{spec}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains(&format!("invalid --lines {spec:?}")),
            "{stderr}"
        );
        assert!(stderr.contains("80:130"), "{stderr}");
    }
    let output = nikyu(root.path())
        .args(["read", &handle, "--lines", "500:600"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("--lines 500:600 is out of range: start line exceeds source length (100)"),
        "{stderr}"
    );
    let output = nikyu(root.path())
        .args(["read", &handle, "--lines", " 2 : 3 "])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"same repeated log line\n".repeat(2));
    assert!(output.stderr.is_empty());
    // An end past the last line returns up to the last line and says so.
    let output = nikyu(root.path())
        .args(["read", &handle, "--lines", "99:150"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"same repeated log line\n".repeat(2));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "nikyu: --lines 99:150 ends after the last line; returned lines 99:100\n"
    );
}

#[test]
fn corrupt_store_record_is_quarantined_with_warnings_on_stderr_only() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("repeated.log"),
        "same repeated log line\n".repeat(100),
    )
    .unwrap();
    let output = nikyu(root.path())
        .args(["compact", "repeated.log", "--format", "logs"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let session = root.path().join(".nikyu/sessions/default");
    let bad = "0123456789abcdef0123456789abcdef";
    std::fs::write(session.join(format!("{bad}.json")), "{oops").unwrap();

    let output = nikyu(root.path())
        .args(["stats", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let stats: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(stats["records"], 1);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.starts_with(&format!(
            "nikyu: quarantined corrupt store record {bad}.json as "
        )),
        "{stderr}"
    );
    assert!(
        stderr.lines().all(|line| line.starts_with("nikyu: ")),
        "{stderr}"
    );

    let output = nikyu(root.path()).args(["read", bad]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("quarantined as corrupt")
    );
}

fn handles(text: &str) -> Vec<String> {
    text.split("original=")
        .skip(1)
        .map(|rest| rest.split(';').next().unwrap().to_owned())
        .collect()
}

#[test]
fn run_with_format_pytest_omits_xdist_passes_and_keeps_the_exit_code() {
    let root = tempfile::tempdir().unwrap();
    let output = nikyu(root.path())
        .args(["run", "--format", "pytest", "--", fixture(), "pytest-xdist"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("[nikyu: 362 lines omitted; original="));
    assert!(!stdout.contains("PASSED tests/test_api.py::test_api_item[0] "));
    for needle in [
        "] FAILED tests/test_orders.py::test_payment_reference \n",
        "E       assert 9007199254740994 == 9007199254740993\n",
        "1 failed, 181 passed, 1 skipped, 1 xfailed, 1 warning in ",
    ] {
        assert!(stdout.contains(needle), "{needle}");
    }
    let recovered = nikyu(root.path())
        .args(["read", &handles(&stdout)[0]])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(recovered.stdout).unwrap(),
        include_str!("../../core/tests/fixtures/pytest/orders-xdist-verbose.stdout.txt")
    );
}

#[test]
fn run_summarizes_an_all_green_cargo_test_and_recovers_every_line() {
    let root = tempfile::tempdir().unwrap();
    let output = nikyu(root.path())
        .args(["run", "--format", "cargo", "--", fixture(), "cargo-green"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("[nikyu: 117 lines omitted; original="));
    for needle in [
        "\ncargo test: all passed: 65 passed, 0 failed, 0 ignored, 0 measured, 0 filtered out; 8 of 12 test binaries ran tests\n",
        "test result: ok. 17 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.42s\n",
    ] {
        assert!(stdout.contains(needle), "{needle}");
    }
    assert!(!stdout.contains(" ... ok"));
    let recovered = nikyu(root.path())
        .args(["read", &handles(&stdout)[0]])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(recovered.stdout).unwrap(),
        include_str!("../../core/tests/fixtures/cargo/nikyu-workspace-test.stdout.txt")
    );
}

#[test]
fn a_failed_command_never_gets_an_all_passed_summary() {
    let root = tempfile::tempdir().unwrap();
    let output = nikyu(root.path())
        .args([
            "run",
            "--format",
            "cargo",
            "--",
            fixture(),
            "cargo-green-fail",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(101));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains("all passed"));
    assert!(stdout.contains("test result: ok. 17 passed; 0 failed;"));
    assert!(!stdout.contains(" ... ok"));
    // The exact output is still recoverable.
    let recovered = nikyu(root.path())
        .args(["read", &handles(&stdout)[0]])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(recovered.stdout).unwrap(),
        include_str!("../../core/tests/fixtures/cargo/nikyu-workspace-test.stdout.txt")
    );
}

#[test]
fn invalid_utf8_without_nul_passes_through_and_warns_once() {
    let root = tempfile::tempdir().unwrap();
    let notice = "nikyu: stdout is not valid UTF-8; passed through unchanged (on Windows, try PYTHONUTF8=1 or a UTF-8 console code page)\n";
    let output = nikyu(root.path())
        .args(["run", "--format", "logs", "--", fixture(), "legacy-text"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"caf\xe9\n");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr.matches(notice).count(), 1);
    assert!(stderr.ends_with(notice));

    let output = nikyu(root.path())
        .args(["run", "--format", "logs", "--", fixture(), "utf8-text"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, "ünï\n".as_bytes());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.contains("is not valid UTF-8"));
}

#[test]
fn utf8_output_with_nul_bytes_passes_through_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let output = nikyu(root.path())
        .args(["run", "--format", "logs", "--", fixture(), "nul-lines"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"abc\0\n".repeat(128));
}

#[test]
fn run_with_format_cargo_compacts_both_streams_and_keeps_the_exit_code() {
    let root = tempfile::tempdir().unwrap();
    let output = nikyu(root.path())
        .args(["run", "--format", "cargo", "--", fixture(), "cargo"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(101));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stdout.starts_with("[nikyu: 302 lines omitted; original="));
    assert!(!stdout.contains("customer_0_total ... ok"));
    for needle in [
        "test tests::payment_sandbox_roundtrip ... ignored, needs the payment sandbox",
        "right: Some(9007199254740994)",
        "test result: FAILED. 240 passed; 1 failed; 1 ignored;",
        "test result: ok. 60 passed;",
    ] {
        assert!(stdout.contains(needle), "{needle}");
    }
    assert!(stderr.starts_with("[nikyu: 17 lines omitted; original="));
    for needle in [
        "[nikyu: 17 cargo progress lines collapsed: Compiling 17]\nwarning: unused variable",
        "     Running tests/api.rs",
        "error: 2 targets failed:",
    ] {
        assert!(stderr.contains(needle), "{needle}");
    }
    for (handle, needle) in [
        (&handles(&stdout)[0], "test tests::customer_0_total ... ok"),
        (&handles(&stderr)[0], "   Compiling regex v1.13.1"),
    ] {
        let recovered = nikyu(root.path()).args(["read", handle]).output().unwrap();
        assert!(
            String::from_utf8(recovered.stdout)
                .unwrap()
                .contains(needle)
        );
    }
}

#[test]
fn run_stores_both_streams_together_and_a_busy_store_emits_both_raw_after_one_wait() {
    let root = tempfile::tempdir().unwrap();
    let output = nikyu(root.path())
        .args(["run", "--format", "pytest", "--", fixture(), "emit-both"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stdout.contains("9007199254740993") && !stdout.contains("test_99 PASSED"));
    assert!(stderr.contains("9007199254740995") && !stderr.contains("test_99 PASSED"));
    let (out_handle, err_handle) = (handles(&stdout), handles(&stderr));
    assert_eq!((out_handle.len(), err_handle.len()), (1, 1));
    for (handle, needle) in [
        (&out_handle[0], "tests/out.py::test_99 PASSED"),
        (&err_handle[0], "tests/err.py::test_99 PASSED"),
    ] {
        let recovered = nikyu(root.path()).args(["read", handle]).output().unwrap();
        assert!(
            String::from_utf8(recovered.stdout)
                .unwrap()
                .contains(needle)
        );
    }
    let stats = nikyu(root.path())
        .args(["stats", "--json"])
        .output()
        .unwrap();
    let stats: Value = serde_json::from_slice(&stats.stdout).unwrap();
    assert_eq!(stats["records"], 2);

    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.path().join(".nikyu/sessions/default/.lock"))
        .unwrap();
    lock.lock().unwrap();
    let start = Instant::now();
    let output = nikyu(root.path())
        .args(["--lock-timeout-seconds", "3"])
        .args(["run", "--format", "pytest", "--", fixture(), "emit-both"])
        .output()
        .unwrap();
    let elapsed = start.elapsed();
    drop(lock);
    assert_eq!(output.status.code(), Some(3));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stdout.contains("tests/out.py::test_99 PASSED") && !stdout.contains("[nikyu:"));
    assert!(stderr.contains("tests/err.py::test_99 PASSED") && !stderr.contains("[nikyu:"));
    // One wait for both streams: the old per-stream locking waited twice.
    assert_eq!(
        stderr
            .matches("nikyu: preserving original output: store is busy")
            .count(),
        1,
        "{stderr}"
    );
    // Waiting once takes 3 s, waiting per stream at least 6 s; the margin
    // leaves room for slow CI machines.
    assert!(elapsed >= Duration::from_secs(3));
    assert!(elapsed < Duration::from_millis(5500), "{elapsed:?}");
}

/// `2>&1 | head` and similar: a closed stderr must not turn the child's exit
/// status into a panic (101), with or without a store warning to print.
#[test]
fn run_keeps_the_child_exit_code_when_stderr_is_closed() {
    let root = tempfile::tempdir().unwrap();
    let run = |busy: bool| {
        let mut command = nikyu(root.path());
        if busy {
            command.args(["--lock-timeout-seconds", "1"]);
        }
        let mut child = command
            .args(["run", "--format", "pytest", "--", fixture(), "emit-both"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Close the read end before Nikyu writes anything to stderr.
        drop(child.stderr.take());
        let mut stdout = String::new();
        std::io::Read::read_to_string(&mut child.stdout.take().unwrap(), &mut stdout).unwrap();
        (child.wait().unwrap().code(), stdout)
    };

    let (code, stdout) = run(false);
    assert_eq!(code, Some(3), "{stdout}");
    assert!(stdout.contains("9007199254740993") && !stdout.contains("test_99 PASSED"));

    // A busy store adds a "preserving original output" warning on stderr.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.path().join(".nikyu/sessions/default/.lock"))
        .unwrap();
    lock.lock().unwrap();
    let (code, stdout) = run(true);
    drop(lock);
    assert_eq!(code, Some(3), "{stdout}");
    assert!(stdout.contains("tests/out.py::test_99 PASSED"));
}

/// A closed stderr is treated like a closed stdout: a successful child stays
/// 0 instead of becoming a delivery failure (2), and an endless stderr writer
/// sees the closed pipe and ends instead of hanging.
#[test]
fn run_keeps_exit_code_zero_and_ends_when_stderr_is_closed() {
    let root = tempfile::tempdir().unwrap();
    for (mode, code) in [("stderr-ok", 0), ("endless-stderr", 5)] {
        let mut child = nikyu(root.path())
            .args(["run", "--format", "pytest", "--", fixture(), mode])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Close the read end before Nikyu writes anything to stderr.
        drop(child.stderr.take());
        let mut stdout_pipe = child.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut stdout_pipe, &mut text).unwrap();
            text
        });
        let deadline = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("{mode}: run did not end after its stderr was closed");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let stdout = reader.join().unwrap();
        assert_eq!(status.code(), Some(code), "{mode}: {stdout}");
    }
}

/// A record from another schema (e.g. a newer Nikyu sharing the store) is left
/// alone and only reported by an explicit prune, not by every stats or run.
#[test]
fn unusable_records_are_reported_by_prune_only() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        nikyu(root.path())
            .arg("stats")
            .output()
            .unwrap()
            .status
            .success()
    );
    let newer = "0123456789abcdef0123456789abcdef";
    let path = root
        .path()
        .join(format!(".nikyu/sessions/default/{newer}.json"));
    std::fs::write(&path, format!(r#"{{"schema":3,"handle":"{newer}"}}"#)).unwrap();
    for args in [&["stats"][..], &["doctor"][..]] {
        let output = nikyu(root.path()).args(args).output().unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
    }
    let output = nikyu(root.path()).arg("prune").output().unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8(output.stderr).unwrap().contains(&format!(
        "nikyu: skipping store record {newer}.json: unsupported store schema"
    )));
    assert!(path.exists());
}

/// Framing edge cases: CRLF, a message of exactly 1 MiB including its line
/// terminator (LF and CRLF), one byte more for each, and a final message
/// without a line terminator.
#[test]
fn mcp_framing_accepts_crlf_the_exact_limit_and_a_final_unterminated_message() {
    const LIMIT: usize = 1024 * 1024;
    let padded = |id: u64, total: usize| {
        let empty =
            json!({"jsonrpc":"2.0","id":id,"method":"ping","params":{"pad":""}}).to_string();
        let message = json!({"jsonrpc":"2.0","id":id,"method":"ping","params":{"pad":"x".repeat(total - empty.len())}})
            .to_string();
        assert_eq!(message.len(), total);
        message
    };
    let root = tempfile::tempdir().unwrap();
    let mut server = nikyu(root.path())
        .args(["mcp", "--root", "."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = server.stdin.take().unwrap();
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}});
        write!(stdin, "{init}\r\n").unwrap();
        // Exactly at the limit with "\n", then one byte over it.
        writeln!(stdin, "{}", padded(2, LIMIT - 1)).unwrap();
        writeln!(stdin, "{}", padded(3, LIMIT)).unwrap();
        // The same boundary with CRLF: "\r\n" counts two bytes toward the limit.
        write!(stdin, "{}\r\n", padded(5, LIMIT - 2)).unwrap();
        write!(stdin, "{}\r\n", padded(6, LIMIT - 1)).unwrap();
        // Last message without a line terminator, then EOF.
        write!(stdin, "{}", json!({"jsonrpc":"2.0","id":4,"method":"ping"})).unwrap();
    }
    let output = server.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let responses: Vec<Value> = output
        .stdout
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(responses.len(), 6, "{responses:?}");
    // Accepted messages answer with their id, oversized ones with null.
    for (response, id) in responses.iter().zip([
        json!(1),
        json!(2),
        Value::Null,
        json!(5),
        Value::Null,
        json!(4),
    ]) {
        assert_eq!(response["id"], id, "{response}");
        if id.is_null() {
            assert_eq!(response["error"]["code"], -32600, "{response}");
        } else {
            assert!(response.get("result").is_some(), "{response}");
        }
    }
}

/// `nikyu run ... | head` under `pipefail`: a stdout closed by its reader is
/// not a delivery failure, so the child's exit status is kept (0 stays 0).
/// Covers buffered output and the streaming path above 16 MiB: an endless
/// writer like `yes` must see the closed pipe and end, as in a shell pipeline,
/// instead of being drained forever.
#[test]
fn run_keeps_the_child_exit_code_when_stdout_is_closed() {
    let root = tempfile::tempdir().unwrap();
    for (mode, code) in [("args", 0), ("emit-both", 3), ("endless", 5)] {
        let mut child = nikyu(root.path())
            .args(["run", "--format", "pytest", "--", fixture(), mode])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Close the read end before Nikyu writes anything to stdout.
        drop(child.stdout.take());
        let mut stderr_pipe = child.stderr.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut stderr_pipe, &mut text).unwrap();
            text
        });
        let deadline = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("{mode}: run did not end after its stdout was closed");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let stderr = reader.join().unwrap();
        assert_eq!(status.code(), Some(code), "{mode}: {stderr}");
        assert!(!stderr.contains("delivery failed"), "{mode}: {stderr}");
        assert!(!stderr.contains("failed to capture"), "{mode}: {stderr}");
    }
}
#[test]
fn timeout_ends_the_run_even_when_nobody_reads_its_stdout() {
    let root = tempfile::tempdir().unwrap();
    let mut child = nikyu(root.path())
        .args([
            "run",
            "--format",
            "logs",
            "--timeout-seconds",
            "3",
            "--",
            fixture(),
            "endless",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Keep stdout open but never read it: once the child wrote more than 16 MiB,
    // Nikyu streams and its own write to stdout blocks.
    let _unread_stdout = child.stdout.take();
    let mut stderr_pipe = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut stderr_pipe, &mut text).unwrap();
        text
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(60) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("run did not end at its timeout while its stdout was not read");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stderr = reader.join().unwrap();
    assert_eq!(status.code(), Some(124), "{stderr}");
    assert!(start.elapsed() < Duration::from_secs(30), "{stderr}");
    assert!(stderr.contains("stdout not delivered"), "{stderr}");
}
#[test]
fn tool_output_fixtures_are_compacted_and_recovered_byte_exact() {
    let root = tempfile::tempdir().unwrap();
    let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures");
    for (format, name) in [
        ("git-diff", "git/inventory-diff.stdout.txt"),
        ("git-log", "git/inventory-log.stdout.txt"),
        ("git-log", "git/inventory-log-patch.stdout.txt"),
        ("trace", "trace/python-requests-timeout.stderr.txt"),
        ("trace", "trace/node-json-parse.stderr.txt"),
        ("trace", "trace/rust-panic-backtrace.stderr.txt"),
        ("trace", "trace/node-express-handler.stderr.txt"),
        ("trace", "trace/python-urlopen-timeout.stderr.txt"),
        ("npm", "npm/install-loglevel-http.txt"),
        ("npm", "npm/install-not-found.stderr.txt"),
        ("npm", "npm/install-deprecated.stderr.txt"),
        ("npm", "npm/install-deprecated.stdout.txt"),
        ("npm", "npm/install-deprecated-duplicates.stderr.txt"),
        ("npm", "npm/install-deprecated-duplicates.stdout.txt"),
        ("npm", "npm/install-native-build-failure.stderr.txt"),
        ("pip", "pip/install.txt"),
        ("pip", "pip/download.stdout.txt"),
        ("dotnet", "dotnet/build-warnings.stdout.txt"),
        ("dotnet", "dotnet/build-errors.stdout.txt"),
        ("dotnet", "dotnet/test-failures.stdout.txt"),
        ("dotnet", "dotnet/test-passed.stdout.txt"),
        ("pnpm", "pnpm/install-small.stdout.txt"),
        ("pnpm", "pnpm/install-legacy-v12.stdout.txt"),
        ("pnpm", "pnpm/install-legacy-v9.stdout.txt"),
        ("yarn", "yarn/install-classic-legacy.stdout.txt"),
        ("bun", "bun/test-pass.stdout.txt"),
        ("bun", "bun/test-fail.stdout.txt"),
        ("tsc", "tsc/errors.stdout.txt"),
        ("tsc", "tsc/errors-multiline.stdout.txt"),
        ("tsc", "tsc/npm-run-build.stdout.txt"),
        ("eslint", "eslint/stylish.stdout.txt"),
        ("eslint", "eslint/npm-run-lint.stdout.txt"),
        ("mypy", "mypy/errors.stdout.txt"),
        ("go-test", "go-test/pass-verbose.stdout.txt"),
        ("go-test", "go-test/fail-verbose.stdout.txt"),
        ("node-test", "node-test/pass.stdout.txt"),
        ("node-test", "node-test/fail.stdout.txt"),
        ("unittest", "unittest/pass.stderr.txt"),
        ("unittest", "unittest/fail.stderr.txt"),
        ("cargo-tree", "cargo-tree/workspace.stdout.txt"),
        ("cargo-tree", "cargo-tree/ascii.stdout.txt"),
        ("npm-ls", "npm-ls/all.stdout.txt"),
        ("npm-ls", "npm-ls/ascii.stdout.txt"),
        ("pnpm-ls", "pnpm-ls/deep.stdout.txt"),
        ("pnpm-ls", "pnpm-ls/workspace.stdout.txt"),
        ("pip-list", "pip-list/columns.stdout.txt"),
        ("pip-list", "pip-list/uv.stdout.txt"),
        ("pip-freeze", "pip-freeze/freeze.stdout.txt"),
        ("pip-freeze", "pip-freeze/uv.stdout.txt"),
        ("go-list", "go-list/all.stdout.txt"),
        ("uv-tree", "uv-tree/tree.stdout.txt"),
        ("git-ls-files", "git/ls-files-large.stdout.txt"),
        ("git-branch", "git/branch-large.stdout.txt"),
        ("git-tag", "git/tag-large.stdout.txt"),
        ("git-stash-list", "git/stash-list-large.stdout.txt"),
        ("git-reflog", "git/reflog-large.stdout.txt"),
        (
            "git-submodule-status",
            "git/submodule-status-large.stdout.txt",
        ),
        ("git-worktree-list", "git/worktree-list-large.stdout.txt"),
        ("git-remote", "git/remote-v-large.stdout.txt"),
        ("git-shortlog", "git/shortlog-sn-large.stdout.txt"),
        ("git-ls-tree", "git/ls-tree-large.stdout.txt"),
        ("git-show-ref", "git/show-ref-large.stdout.txt"),
        ("git-ls-remote", "git/ls-remote-large.stdout.txt"),
        ("git-for-each-ref", "git/for-each-ref-large.stdout.txt"),
    ] {
        let path = format!("{fixtures}/{name}");
        let original = std::fs::read(&path).unwrap();
        let output = nikyu(root.path())
            .args(["compact", "--format", format, &path])
            .output()
            .unwrap();
        assert!(output.status.success(), "{name}");
        let view = String::from_utf8(output.stdout).unwrap();
        assert!(view.len() < original.len(), "{name}");
        let handles = handles(&view);
        assert_eq!(handles.len(), 1, "{name}");
        let recovered = nikyu(root.path())
            .args(["read", &handles[0]])
            .output()
            .unwrap();
        assert!(recovered.status.success(), "{name}");
        assert_eq!(recovered.stdout, original, "{name}");
    }
}

/// A copy of the test fixture under the file name of a program that `run` knows.
fn renamed_fixture(root: &std::path::Path, name: &str) -> std::path::PathBuf {
    let path = root.join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    });
    // Copy to a sibling first and rename it into place, so the final path
    // never names a file that still has an open write handle.
    let partial = root.join(format!(".{name}.partial"));
    std::fs::copy(fixture(), &partial).unwrap();
    // Flushing needs write access on Windows; a read-only handle is denied.
    std::fs::OpenOptions::new()
        .write(true)
        .open(&partial)
        .unwrap()
        .sync_all()
        .unwrap();
    std::fs::rename(&partial, &path).unwrap();
    path
}

#[test]
fn run_compacts_the_stack_trace_of_an_interpreter_without_a_format() {
    let root = tempfile::tempdir().unwrap();
    let python = renamed_fixture(root.path(), "python3");
    let original = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../core/tests/fixtures/trace/python-requests-timeout.stderr.txt"
    ))
    .unwrap();
    let output = nikyu(root.path())
        .args(["run", "--"])
        .arg(&python)
        .arg("trace-python")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    // Only the stream with the trace is compacted; stdout stays exactly as written.
    assert_eq!(output.stdout, b"starting\n");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.starts_with("[nikyu: "), "{stderr}");
    assert!(stderr.contains("library frames omitted]"), "{stderr}");
    assert!(stderr.len() < original.len());
    let recovered = nikyu(root.path())
        .args(["read", &handles(&stderr)[0]])
        .output()
        .unwrap();
    assert_eq!(recovered.stdout, original);
}

#[test]
fn run_leaves_interpreter_output_without_a_trace_and_opted_out_runs_alone() {
    let root = tempfile::tempdir().unwrap();
    let node = renamed_fixture(root.path(), "node");
    let output = nikyu(root.path())
        .args(["run", "--"])
        .arg(&node)
        .arg("quiet-errors")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"working\n");
    // Four identical lines are not collapsed: this is no trace.
    assert_eq!(output.stderr, b"retrying\nretrying\nretrying\nretrying\n");
    let original =
        include_bytes!("../../core/tests/fixtures/trace/python-requests-timeout.stderr.txt");
    for extra in [vec!["--watch"], vec!["--inspect"]] {
        let output = nikyu(root.path())
            .args(["run", "--"])
            .arg(&node)
            .arg("trace-python")
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(output.stderr, original);
    }
    let output = nikyu(root.path())
        .args(["run", "--format", "raw", "--"])
        .arg(&node)
        .arg("trace-python")
        .output()
        .unwrap();
    assert_eq!(output.stderr, original);
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn completions_print_a_script_for_each_shell() {
    let root = tempfile::tempdir().unwrap();
    for (shell, marker) in [
        ("bash", "_nikyu()"),
        ("zsh", "#compdef nikyu"),
        ("fish", "complete -c nikyu"),
        ("powershell", "Register-ArgumentCompleter"),
        ("elvish", "edit:completion:arg-completer"),
    ] {
        let output = nikyu(root.path())
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(output.status.success(), "{shell}");
        let script = String::from_utf8(output.stdout).unwrap();
        assert!(script.contains(marker), "{shell}: {marker}");
        // Subcommands and the format values are completed.
        for word in ["compact", "run", "completions"] {
            assert!(script.contains(word), "{shell}: {word}");
        }
    }
    let output = nikyu(root.path())
        .args(["completions", "tcsh"])
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn run_follows_a_package_script_to_the_format_of_its_command() {
    let root = tempfile::tempdir().unwrap();
    let npm = renamed_fixture(root.path(), "npm");
    let tsc = renamed_fixture(root.path(), "tsc");
    let original = include_bytes!("../../core/tests/fixtures/tsc/npm-run-build.stdout.txt");
    let project = tempfile::tempdir().unwrap();
    let manifest = |scripts: &str| {
        std::fs::write(
            project.path().join("package.json"),
            format!("{{\"name\": \"app\", \"scripts\": {{{scripts}}}}}"),
        )
        .unwrap();
    };
    let run_npm = || {
        nikyu(root.path())
            .current_dir(project.path())
            .args(["run", "--"])
            .arg(&npm)
            .args(["run", "build"])
            .output()
            .unwrap()
    };
    manifest(r#""build": "tsc -p .""#);
    let output = run_npm();
    assert_eq!(output.status.code(), Some(2));
    let view = String::from_utf8(output.stdout).unwrap();
    assert!(view.starts_with("[nikyu: "), "{view}");
    assert!(view.contains("> tsc -p ."), "{view}");
    assert!(
        view.contains("an 'any' type. [8x: src/auth.ts(6,27);"),
        "{view}"
    );
    assert!(view.len() < original.len());
    let recovered = nikyu(root.path())
        .args(["read", &handles(&view)[0]])
        .output()
        .unwrap();
    assert_eq!(recovered.stdout, original);
    // A script of several commands (or one that is not known) is not compacted.
    manifest(r#""build": "tsc -p . && echo done""#);
    assert_eq!(run_npm().stdout, original);
    manifest(r#""other": "tsc -p .""#);
    assert_eq!(run_npm().stdout, original);
    // The checker run directly is compacted the same way.
    let direct = nikyu(root.path())
        .args(["run", "--"])
        .arg(&tsc)
        .arg("tsc-errors")
        .output()
        .unwrap();
    assert_eq!(direct.status.code(), Some(2));
    let direct = String::from_utf8(direct.stdout).unwrap();
    assert!(
        direct.contains("an 'any' type. [8x: src/auth.ts(6,27);"),
        "{direct}"
    );
}

#[test]
fn run_compacts_dotnet_output_directly_and_through_a_shell() {
    let root = tempfile::tempdir().unwrap();
    let dotnet = renamed_fixture(root.path(), "dotnet");
    let original =
        include_bytes!("../../core/tests/fixtures/dotnet/test-failures.stdout.txt").to_vec();
    let direct = nikyu(root.path())
        .args(["run", "--"])
        .arg(&dotnet)
        .arg("test")
        .output()
        .unwrap();
    assert_eq!(direct.status.code(), Some(1));
    let direct = String::from_utf8(direct.stdout).unwrap();
    assert!(direct.starts_with("[nikyu: "), "{direct}");
    assert!(!direct.contains("  Passed App.Tests."), "{direct}");
    assert!(direct.contains("Total tests: 14"), "{direct}");
    let recovered = nikyu(root.path())
        .args(["read", &handles(&direct)[0]])
        .output()
        .unwrap();
    assert_eq!(recovered.stdout, original);
    // The same command started by a shell is compacted the same way.
    let script = format!("{} test", dotnet.display());
    let mut command = nikyu(root.path());
    command.args(["run", "--"]);
    if cfg!(windows) {
        command.args(["powershell", "-NoProfile", "-Command"]);
    } else {
        command.args(["sh", "-c"]);
    }
    let wrapped = command.arg(&script).output().unwrap();
    assert!(!wrapped.status.success());
    let wrapped = String::from_utf8(wrapped.stdout).unwrap();
    assert!(wrapped.starts_with("[nikyu: "), "{wrapped}");
    assert!(wrapped.contains("Total tests: 14"), "{wrapped}");
}

#[test]
fn doctor_lists_every_format_from_format_all() {
    let root = tempfile::tempdir().unwrap();
    let output = nikyu(root.path()).arg("doctor").output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let expected = format!("Formats: {}", nikyu_core::Format::all_names().join(", "));
    assert!(stdout.lines().any(|line| line == expected), "{stdout}");
}

#[test]
fn mcp_ignores_blank_lines_and_recovers_after_malformed_json() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let mut child = nikyu(root.path())
        .args(["mcp", "--root"])
        .arg(root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin).unwrap();
        writeln!(stdin, "   ").unwrap();
        writeln!(stdin, "{{not valid json").unwrap();
        writeln!(stdin).unwrap();
        writeln!(
            stdin,
            "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}}"
        )
        .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let responses: Vec<serde_json::Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(responses.len(), 2, "{stdout}");
    assert_eq!(responses[0]["error"]["code"], -32700);
    assert_eq!(responses[1]["id"], 1);
    assert_eq!(responses[1]["result"], serde_json::json!({}));
}

#[test]
fn read_rejects_traversal_handles_and_invalid_line_ranges() {
    let root = tempfile::tempdir().unwrap();
    let bad = nikyu(root.path())
        .args(["read", "../../etc/passwd"])
        .output()
        .unwrap();
    assert!(!bad.status.success());

    for spec in ["0:5", "5:3", "abc", "1:", ":5"] {
        let out = nikyu(root.path())
            .args(["read", "0123456789abcdef0123456789abcdef", "--lines", spec])
            .output()
            .unwrap();
        assert!(!out.status.success(), "expected failure for --lines {spec}");
    }
}

#[test]
fn count_handles_file_stdin_json_and_missing_file() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let sample = root.path().join("sample.txt");
    let text = "hello world from nikyu\nsecond line\n";
    std::fs::write(&sample, text).unwrap();

    let plain = nikyu(root.path())
        .args(["count"])
        .arg(&sample)
        .output()
        .unwrap();
    assert!(plain.status.success());
    let plain_out = String::from_utf8(plain.stdout).unwrap();
    assert!(
        plain_out.contains("text tokens (Cl100kBase, exact-text-encoding)"),
        "{plain_out}"
    );

    let mut child = nikyu(root.path())
        .args(["count", "-", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let json_out = child.wait_with_output().unwrap();
    assert!(json_out.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(parsed["bytes"], text.len());
    assert!(parsed["text_tokens"].as_u64().unwrap() > 0);
    assert_eq!(parsed["count_kind"], "exact-text-encoding");

    let missing = nikyu(root.path())
        .args(["count"])
        .arg(root.path().join("does-not-exist.txt"))
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("cannot open"),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
}

#[test]
fn compact_json_stats_and_prune_contracts() {
    let root = tempfile::tempdir().unwrap();
    let fixture_path = format!(
        "{}/../core/tests/fixtures/go-test/pass-verbose.stdout.txt",
        env!("CARGO_MANIFEST_DIR")
    );

    let compacted = nikyu(root.path())
        .args(["compact", "--format", "go-test", "--json", &fixture_path])
        .output()
        .unwrap();
    assert!(compacted.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&compacted.stdout).unwrap();
    assert_eq!(parsed["report"]["version"], "nikyu/1");
    assert_eq!(parsed["report"]["format"], "go-test");
    assert_eq!(parsed["report"]["changed"], true);
    assert!(parsed["source"].as_str().unwrap().len() == 32);
    assert!(
        parsed["report"]["emitted_tokens"].as_u64().unwrap()
            < parsed["report"]["original_tokens"].as_u64().unwrap()
    );

    let stats_json = nikyu(root.path())
        .args(["stats", "--json"])
        .output()
        .unwrap();
    assert!(stats_json.status.success());
    let stats: serde_json::Value = serde_json::from_slice(&stats_json.stdout).unwrap();
    assert_eq!(stats["records"], 1);
    assert_eq!(stats["compactions"], 1);

    let stats_plain = nikyu(root.path()).arg("stats").output().unwrap();
    assert!(stats_plain.status.success());
    let plain_out = String::from_utf8(stats_plain.stdout).unwrap();
    assert!(
        plain_out.contains("Recorded outputs: 1 | Compacted: 1"),
        "{plain_out}"
    );

    let prune = nikyu(root.path()).arg("prune").output().unwrap();
    assert!(prune.status.success());
    assert!(
        String::from_utf8(prune.stdout)
            .unwrap()
            .contains("Removed 0 expired records.")
    );

    let missing = nikyu(root.path())
        .args(["compact", "--format", "logs"])
        .arg(root.path().join("missing.log"))
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("cannot open"));
}

#[test]
fn json_compact_reports_zero_omitted_lines_in_report_and_info() {
    let root = tempfile::tempdir().unwrap();
    let json_path = root.path().join("pretty.json");
    let rows: Vec<String> = (0..40)
        .map(|i| format!("    {{\"id\": {i}, \"name\": \"item-{i}\"}}"))
        .collect();
    let input = format!(
        "{{\n  \"service\": \"api\",\n  \"items\": [\n{}\n  ]\n}}\n",
        rows.join(",\n")
    );
    let expected_body = format!(
        "{{\"service\":\"api\",\"items\":[{}]}}",
        (0..40)
            .map(|i| format!("{{\"id\":{i},\"name\":\"item-{i}\"}}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    std::fs::write(&json_path, &input).unwrap();

    let compacted = nikyu(root.path())
        .args([
            "compact",
            "--format",
            "json",
            "--json",
            json_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(compacted.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&compacted.stdout).unwrap();
    assert_eq!(parsed["report"]["changed"], true);
    assert_eq!(parsed["report"]["format"], "json");
    assert_eq!(parsed["report"]["omitted_lines"], 0);
    let content = parsed["content"].as_str().unwrap();
    assert!(
        content.starts_with("[nikyu: JSON whitespace compacted;"),
        "{content}"
    );
    assert!(content.ends_with(&expected_body), "{content}");
    let handle = parsed["source"].as_str().unwrap();

    let info_txt = nikyu(root.path()).args(["info", handle]).output().unwrap();
    assert!(info_txt.status.success());
    let info_str = String::from_utf8(info_txt.stdout).unwrap();
    assert!(info_str.contains("Omitted lines: 0"), "{info_str}");

    let info_json = nikyu(root.path())
        .args(["info", handle, "--json"])
        .output()
        .unwrap();
    assert!(info_json.status.success());
    let info_val: serde_json::Value = serde_json::from_slice(&info_json.stdout).unwrap();
    assert_eq!(info_val["omitted_lines"], 0);
    assert_eq!(info_val["changed"], true);
    assert_eq!(info_val["format"], "json");
}

#[test]
fn run_compacts_go_test_directly_through_env_and_leaves_json_raw() {
    let root = tempfile::tempdir().unwrap();
    let go = renamed_fixture(root.path(), "go");
    let fail_original =
        include_bytes!("../../core/tests/fixtures/go-test/fail-verbose.stdout.txt").to_vec();
    let pass_original =
        include_bytes!("../../core/tests/fixtures/go-test/pass-verbose.stdout.txt").to_vec();

    // Direct go test -v
    let direct = nikyu(root.path())
        .args(["run", "--"])
        .arg(&go)
        .args(["test", "-v", "./..."])
        .output()
        .unwrap();
    assert_eq!(direct.status.code(), Some(1));
    let direct_out = String::from_utf8(direct.stdout).unwrap();
    assert!(direct_out.starts_with("[nikyu: "), "{direct_out}");
    assert!(!direct_out.contains("--- PASS:"), "{direct_out}");
    assert!(
        direct_out.contains("--- FAIL: TestDiscount"),
        "{direct_out}"
    );
    let recovered = nikyu(root.path())
        .args(["read", &handles(&direct_out)[0]])
        .output()
        .unwrap();
    assert_eq!(recovered.stdout, fail_original);

    // Through env CI=1 ... wrapper on Unix
    #[cfg(unix)]
    {
        let wrapped = nikyu(root.path())
            .args(["run", "--", "env", "CI=1"])
            .arg(&go)
            .args(["test", "-v", "./..."])
            .output()
            .unwrap();
        assert_eq!(wrapped.status.code(), Some(1));
        let wrapped_out = String::from_utf8(wrapped.stdout).unwrap();
        assert!(wrapped_out.starts_with("[nikyu: "), "{wrapped_out}");
        assert!(!wrapped_out.contains("--- PASS:"), "{wrapped_out}");
        assert!(
            wrapped_out.contains("--- FAIL: TestDiscount"),
            "{wrapped_out}"
        );
    }

    // go test -json stays completely raw
    let raw = nikyu(root.path())
        .args(["run", "--"])
        .arg(&go)
        .args(["test", "-json", "./..."])
        .output()
        .unwrap();
    assert!(raw.status.success());
    assert_eq!(raw.stdout, pass_original);
}

#[test]
fn read_grep_filters_stored_originals_with_context_ignore_case_and_lines() {
    let root = tempfile::tempdir().unwrap();
    let mut input = String::new();
    for _ in 1..=30 {
        input.push_str("info: steady progress\n");
    }
    input.push_str("ERROR: database connection refused\n");
    input.push_str("retrying in 1s\n");
    input.push_str("info: steady progress\n");
    input.push_str("info: steady progress\n");
    input.push_str("error: timeout waiting for pool\n");
    input.push_str("shutdown complete\n");

    let mut compact_cmd = nikyu(root.path());
    compact_cmd
        .args(["compact", "-", "--format", "logs"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = compact_cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let compacted = child.wait_with_output().unwrap();
    assert!(compacted.status.success());
    let compacted_out = String::from_utf8(compacted.stdout).unwrap();
    let handle = handles(&compacted_out)[0].clone();

    // Case-insensitive grep with -C 1
    let grepped = nikyu(root.path())
        .args(["read", &handle, "--grep", "error:", "-i", "-C", "1"])
        .output()
        .unwrap();
    assert!(grepped.status.success());
    let out = String::from_utf8(grepped.stdout).unwrap();
    assert_eq!(
        out,
        concat!(
            "30-info: steady progress\n",
            "31:ERROR: database connection refused\n",
            "32-retrying in 1s\n",
            "--\n",
            "34-info: steady progress\n",
            "35:error: timeout waiting for pool\n",
            "36-shutdown complete\n",
        )
    );

    // Combining --lines and --grep preserves original 1-based line numbers
    let ranged = nikyu(root.path())
        .args(["read", &handle, "--lines", "33:36", "--grep", "timeout"])
        .output()
        .unwrap();
    assert!(ranged.status.success());
    assert_eq!(
        String::from_utf8(ranged.stdout).unwrap(),
        "35:error: timeout waiting for pool\n"
    );

    // Zero matches exits 0 with empty stdout and a warning on stderr
    let none = nikyu(root.path())
        .args(["read", &handle, "--grep", "never_matches_anything"])
        .output()
        .unwrap();
    assert!(none.status.success());
    assert!(none.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&none.stderr).contains("no lines matched --grep pattern"),
        "{}",
        String::from_utf8_lossy(&none.stderr)
    );

    // Invalid regex exits 2
    let bad_re = nikyu(root.path())
        .args(["read", &handle, "--grep", "[unclosed"])
        .output()
        .unwrap();
    assert_eq!(bad_re.status.code(), Some(2));

    // --max-bytes stops oversized grep output cleanly
    let too_big = nikyu(root.path())
        .args(["read", &handle, "--grep", "info", "--max-bytes", "32"])
        .output()
        .unwrap();
    assert_eq!(too_big.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&too_big.stderr).contains("grep output exceeds max-bytes"),
        "{}",
        String::from_utf8_lossy(&too_big.stderr)
    );

    // --context without --grep is rejected by clap
    let no_grep = nikyu(root.path())
        .args(["read", &handle, "-C", "2"])
        .output()
        .unwrap();
    assert!(!no_grep.status.success());
}

#[test]
fn cli_list_shows_handles_with_limit_and_json() {
    let root = tempfile::tempdir().unwrap();

    // Empty session
    let empty = nikyu(root.path()).args(["list"]).output().unwrap();
    assert!(empty.status.success());
    assert!(
        String::from_utf8_lossy(&empty.stdout).contains("No active records"),
        "{}",
        String::from_utf8_lossy(&empty.stdout)
    );
    let empty_json = nikyu(root.path())
        .args(["list", "--json"])
        .output()
        .unwrap();
    assert!(empty_json.status.success());
    assert_eq!(String::from_utf8(empty_json.stdout).unwrap().trim(), "[]");

    // Compact two inputs into the same session
    let log_file = root.path().join("build.log");
    std::fs::write(
        &log_file,
        format!("{}ERROR: boom\n", "INFO ok\n".repeat(35)),
    )
    .unwrap();
    let c1 = nikyu(root.path())
        .args([
            "compact",
            log_file.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(c1.status.success());
    let j1: serde_json::Value = serde_json::from_slice(&c1.stdout).unwrap();
    let h1 = j1["source"].as_str().unwrap().to_owned();

    let raw_file = root.path().join("plain.txt");
    std::fs::write(&raw_file, "hello world\n").unwrap();
    let c2 = nikyu(root.path())
        .args(["compact", raw_file.to_str().unwrap(), "--format", "raw"])
        .output()
        .unwrap();
    assert!(c2.status.success());

    // Default table output lists both records
    let table = nikyu(root.path()).args(["list"]).output().unwrap();
    assert!(table.status.success());
    let table_out = String::from_utf8(table.stdout).unwrap();
    assert!(table_out.contains("HANDLE"), "{table_out}");
    assert!(table_out.contains(&h1), "{table_out}");

    // --limit 1 truncates and reports total
    let limited = nikyu(root.path())
        .args(["list", "--limit", "1"])
        .output()
        .unwrap();
    assert!(limited.status.success());
    let limited_out = String::from_utf8(limited.stdout).unwrap();
    assert!(
        limited_out.contains("Showing 1 of 2 active records"),
        "{limited_out}"
    );

    // --json --limit 0 returns all entries with expected fields
    let all_json = nikyu(root.path())
        .args(["list", "--json", "--limit", "0"])
        .output()
        .unwrap();
    assert!(all_json.status.success());
    let entries: Vec<serde_json::Value> = serde_json::from_slice(&all_json.stdout).unwrap();
    assert_eq!(entries.len(), 2);
    let log_entry = entries.iter().find(|e| e["handle"] == h1).unwrap();
    assert_eq!(log_entry["format"], "logs");
    assert_eq!(log_entry["archived"], true);
    assert!(log_entry["omitted_lines"].as_u64().unwrap() > 0);
}

#[test]
fn read_head_and_tail_support_streaming_truncation_grep_and_reject_conflicts() {
    let root = tempfile::tempdir().unwrap();
    let mut input = String::from("INFO item 01\nINFO item 02\n");
    for _ in 0..48 {
        input.push_str("INFO heartbeat ok\n");
    }
    input.push_str("ERROR final boom\n");
    let log_path = root.path().join("app.log");
    std::fs::write(&log_path, &input).unwrap();

    let compacted = nikyu(root.path())
        .args([
            "compact",
            log_path.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(compacted.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&compacted.stdout).unwrap();
    let handle = parsed["source"].as_str().unwrap().to_owned();

    // --head 2
    let head = nikyu(root.path())
        .args(["read", &handle, "--head", "2"])
        .output()
        .unwrap();
    assert!(head.status.success());
    assert_eq!(
        String::from_utf8(head.stdout).unwrap(),
        "INFO item 01\nINFO item 02\n"
    );

    // --tail 2
    let tail = nikyu(root.path())
        .args(["read", &handle, "--tail", "2"])
        .output()
        .unwrap();
    assert!(tail.status.success());
    assert_eq!(
        String::from_utf8(tail.stdout).unwrap(),
        "INFO heartbeat ok\nERROR final boom\n"
    );

    // --tail 3 --grep ERROR preserves original 1-based line number (51)
    let tail_grep = nikyu(root.path())
        .args(["read", &handle, "--tail", "3", "--grep", "ERROR"])
        .output()
        .unwrap();
    assert!(tail_grep.status.success());
    assert_eq!(
        String::from_utf8(tail_grep.stdout).unwrap(),
        "51:ERROR final boom\n"
    );

    // --head with small --max-bytes truncates cleanly and warns on stderr
    let trunc = nikyu(root.path())
        .args(["read", &handle, "--head", "10", "--max-bytes", "15"])
        .output()
        .unwrap();
    assert!(trunc.status.success());
    assert_eq!(trunc.stdout.len(), 15);
    assert!(String::from_utf8_lossy(&trunc.stderr).contains("truncated"));

    // Conflicts and zero values fail cleanly
    for args in [
        vec!["read", &handle, "--head", "0"],
        vec!["read", &handle, "--tail", "0"],
        vec!["read", &handle, "--head", "2", "--tail", "2"],
        vec!["read", &handle, "--head", "2", "--lines", "1:5"],
        vec!["read", &handle, "--tail", "2", "--lines", "1:5"],
    ] {
        let out = nikyu(root.path()).args(&args).output().unwrap();
        assert!(!out.status.success(), "expected failure for {args:?}");
    }
}

#[test]
fn read_grep_supports_fixed_strings_count_and_max_matches() {
    let root = tempfile::tempdir().unwrap();
    let mut input = String::new();
    for _ in 0..45 {
        input.push_str("INFO ok\n");
    }
    input.push_str("ERR (a|b) first\nERR (a|b) second\nERR (a|b) third\n");
    let log_path = root.path().join("grep-ext.log");
    std::fs::write(&log_path, &input).unwrap();

    let compacted = nikyu(root.path())
        .args([
            "compact",
            log_path.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(compacted.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&compacted.stdout).unwrap();
    let handle = parsed["source"].as_str().unwrap().to_owned();

    let fixed = nikyu(root.path())
        .args([
            "read",
            &handle,
            "--grep",
            "(a|b)",
            "-F",
            "--max-matches",
            "2",
        ])
        .output()
        .unwrap();
    assert!(fixed.status.success());
    assert_eq!(
        String::from_utf8(fixed.stdout).unwrap(),
        "46:ERR (a|b) first\n47:ERR (a|b) second\n"
    );

    let counted = nikyu(root.path())
        .args(["read", &handle, "--grep", "(a|b)", "-F", "-c"])
        .output()
        .unwrap();
    assert!(counted.status.success());
    assert_eq!(String::from_utf8(counted.stdout).unwrap(), "3\n");

    let bad = nikyu(root.path())
        .args(["read", &handle, "--grep", "ERR", "--max-matches", "0"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
}

#[test]
fn read_grep_invert_match_and_info_and_doctor_json() {
    let root = tempfile::tempdir().unwrap();
    let mut input = String::new();
    for _ in 0..45 {
        input.push_str("INFO ok\n");
    }
    input.push_str("WARN low memory\nERROR crash\n");
    let log_path = root.path().join("inv-info.log");
    std::fs::write(&log_path, &input).unwrap();

    let compacted = nikyu(root.path())
        .args([
            "compact",
            log_path.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(compacted.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&compacted.stdout).unwrap();
    let handle = parsed["source"].as_str().unwrap().to_owned();

    // read --grep -v
    let inv = nikyu(root.path())
        .args(["read", &handle, "--grep", "INFO", "-v"])
        .output()
        .unwrap();
    assert!(inv.status.success());
    assert_eq!(
        String::from_utf8(inv.stdout).unwrap(),
        "46:WARN low memory\n47:ERROR crash\n"
    );

    // read --grep --invert-match -c
    let inv_count = nikyu(root.path())
        .args(["read", &handle, "--grep", "INFO", "--invert-match", "-c"])
        .output()
        .unwrap();
    assert!(inv_count.status.success());
    assert_eq!(String::from_utf8(inv_count.stdout).unwrap(), "2\n");

    // nikyu info <handle> (text)
    let info_txt = nikyu(root.path()).args(["info", &handle]).output().unwrap();
    assert!(info_txt.status.success());
    let info_str = String::from_utf8(info_txt.stdout).unwrap();
    assert!(info_str.contains(&format!("Handle: {handle}")));
    assert!(info_str.contains("Status: active"));
    assert!(info_str.contains("47 lines"));
    assert!(info_str.contains("SHA-256:"));

    // nikyu info <handle> --json
    let info_json = nikyu(root.path())
        .args(["info", &handle, "--json"])
        .output()
        .unwrap();
    assert!(info_json.status.success());
    let info_val: serde_json::Value = serde_json::from_slice(&info_json.stdout).unwrap();
    assert_eq!(info_val["handle"], handle);
    assert_eq!(info_val["status"], "active");
    assert_eq!(info_val["source_lines"], 47);
    assert_eq!(info_val["original_bytes"], input.len());
    assert_eq!(info_val["format"], "logs");
    assert_eq!(info_val["archived"], true);
    assert_eq!(info_val["source_present"], true);

    // nikyu doctor --json
    let doc_json = nikyu(root.path())
        .args(["doctor", "--json"])
        .output()
        .unwrap();
    assert!(doc_json.status.success());
    let doc_val: serde_json::Value = serde_json::from_slice(&doc_json.stdout).unwrap();
    assert_eq!(doc_val["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(doc_val["network"], false);
    assert_eq!(doc_val["telemetry"], false);
    assert!(doc_val["formats"].as_array().is_some_and(|a| !a.is_empty()));
}

#[test]
fn stats_by_format_text_and_json_are_sorted_and_backward_compatible() {
    let root = tempfile::tempdir().unwrap();
    let log_path = root.path().join("app.log");
    let raw_path = root.path().join("note.txt");
    std::fs::write(
        &log_path,
        "2026-01-01T00:00:00Z INFO heartbeat steady
"
        .repeat(40),
    )
    .unwrap();
    std::fs::write(
        &raw_path,
        "plain unchanged line
",
    )
    .unwrap();

    // Empty store with --by-format
    let empty = nikyu(root.path())
        .args(["stats", "--by-format"])
        .output()
        .unwrap();
    assert!(empty.status.success());
    assert!(
        String::from_utf8(empty.stdout)
            .unwrap()
            .contains("By format: (none)")
    );

    assert!(
        nikyu(root.path())
            .args(["compact", log_path.to_str().unwrap(), "--format", "logs"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        nikyu(root.path())
            .args(["compact", raw_path.to_str().unwrap(), "--format", "raw"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Plain stats --json stays backward-compatible (no by_format key).
    let plain_json = nikyu(root.path())
        .args(["stats", "--json"])
        .output()
        .unwrap();
    assert!(plain_json.status.success());
    let plain_val: Value = serde_json::from_slice(&plain_json.stdout).unwrap();
    assert_eq!(plain_val["records"], 2);
    assert!(plain_val.get("by_format").is_none());

    // stats --by-format --json includes overall totals plus sorted by_format array.
    let fmt_json = nikyu(root.path())
        .args(["stats", "--by-format", "--json"])
        .output()
        .unwrap();
    assert!(fmt_json.status.success());
    let fmt_val: Value = serde_json::from_slice(&fmt_json.stdout).unwrap();
    assert_eq!(fmt_val["records"], 2);
    assert_eq!(fmt_val["compactions"], 1);
    let by_fmt = fmt_val["by_format"].as_array().unwrap();
    assert_eq!(by_fmt.len(), 2);
    assert_eq!(by_fmt[0]["format"], "logs");
    assert_eq!(by_fmt[0]["records"], 1);
    assert_eq!(by_fmt[0]["compactions"], 1);
    assert!(by_fmt[0]["saved_bytes"].as_u64().unwrap() > 0);
    assert_eq!(by_fmt[1]["format"], "raw");
    assert_eq!(by_fmt[1]["saved_tokens"], 0);

    // stats --by-format (text) lists formats in sorted order.
    let fmt_txt = nikyu(root.path())
        .args(["stats", "--by-format"])
        .output()
        .unwrap();
    assert!(fmt_txt.status.success());
    let txt = String::from_utf8(fmt_txt.stdout).unwrap();
    assert!(txt.contains("By format:"));
    let logs_pos = txt.find("  logs: 1 handles (1 compacted)").unwrap();
    let raw_pos = txt.find("  raw: 1 handles (0 compacted)").unwrap();
    assert!(logs_pos < raw_pos);
}

#[test]
fn cli_list_filters_by_format_and_expired() {
    let root = tempfile::tempdir().unwrap();
    let log_file = root.path().join("build.log");
    std::fs::write(
        &log_file,
        format!("{}ERROR: boom\n", "INFO ok\n".repeat(35)),
    )
    .unwrap();
    let c1 = nikyu(root.path())
        .args([
            "compact",
            log_file.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(c1.status.success());
    let h_logs = serde_json::from_slice::<Value>(&c1.stdout).unwrap()["source"]
        .as_str()
        .unwrap()
        .to_owned();

    let raw_file = root.path().join("plain.txt");
    std::fs::write(&raw_file, "hello world\n").unwrap();
    let c2 = nikyu(root.path())
        .args([
            "compact",
            raw_file.to_str().unwrap(),
            "--format",
            "raw",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(c2.status.success());

    let exp_file = root.path().join("old.log");
    std::fs::write(
        &exp_file,
        format!("{}ERROR: stale\n", "INFO old\n".repeat(35)),
    )
    .unwrap();
    let c3 = nikyu(root.path())
        .args([
            "compact",
            exp_file.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(c3.status.success());
    let h_expired = serde_json::from_slice::<Value>(&c3.stdout).unwrap()["source"]
        .as_str()
        .unwrap()
        .to_owned();

    // Mark h_expired as expired on disk
    let meta_path = root
        .path()
        .join(".nikyu")
        .join("sessions")
        .join("default")
        .join(format!("{h_expired}.json"));
    let mut meta: Value = serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    meta["expires_at"] = serde_json::json!(1u64);
    std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();

    // --format logs returns only active logs handle
    let logs_only = nikyu(root.path())
        .args(["list", "--format", "logs", "--json"])
        .output()
        .unwrap();
    assert!(logs_only.status.success());
    let logs_entries: Vec<Value> = serde_json::from_slice(&logs_only.stdout).unwrap();
    assert_eq!(logs_entries.len(), 1);
    assert_eq!(logs_entries[0]["handle"], h_logs);
    assert_eq!(logs_entries[0]["expired"], false);

    // --format logs --expired returns both active and expired logs handles
    let logs_exp = nikyu(root.path())
        .args(["list", "--format", "logs", "--expired", "--json"])
        .output()
        .unwrap();
    assert!(logs_exp.status.success());
    let logs_exp_entries: Vec<Value> = serde_json::from_slice(&logs_exp.stdout).unwrap();
    assert_eq!(logs_exp_entries.len(), 2);
    assert!(
        logs_exp_entries
            .iter()
            .any(|e| e["handle"] == h_logs && e["expired"] == false)
    );
    assert!(
        logs_exp_entries
            .iter()
            .any(|e| e["handle"] == h_expired && e["expired"] == true)
    );

    // Text table with --expired shows STATUS column and active/expired labels
    let exp_table = nikyu(root.path())
        .args(["list", "--expired"])
        .output()
        .unwrap();
    assert!(exp_table.status.success());
    let exp_txt = String::from_utf8(exp_table.stdout).unwrap();
    assert!(exp_txt.contains("STATUS"), "{exp_txt}");
    assert!(exp_txt.contains("active"), "{exp_txt}");
    assert!(exp_txt.contains("expired"), "{exp_txt}");

    // Empty match for another valid format
    let empty_fmt = nikyu(root.path())
        .args(["list", "--format", "pytest"])
        .output()
        .unwrap();
    assert!(empty_fmt.status.success());
    assert!(
        String::from_utf8(empty_fmt.stdout)
            .unwrap()
            .contains("No matching records")
    );

    // Invalid format name is rejected
    let invalid = nikyu(root.path())
        .args(["list", "--format", "does-not-exist"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
}

#[test]
fn mcp_list_filters_by_format_and_include_expired() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let log_file = root.path().join("app.log");
    std::fs::write(
        &log_file,
        format!("{}ERROR: boom\n", "INFO ok\n".repeat(35)),
    )
    .unwrap();
    let c1 = nikyu(root.path())
        .args([
            "compact",
            log_file.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(c1.status.success());
    let h_logs = serde_json::from_slice::<Value>(&c1.stdout).unwrap()["source"]
        .as_str()
        .unwrap()
        .to_owned();

    let raw_file = root.path().join("note.txt");
    std::fs::write(&raw_file, "hello\n").unwrap();
    assert!(
        nikyu(root.path())
            .args(["compact", raw_file.to_str().unwrap(), "--format", "raw"])
            .output()
            .unwrap()
            .status
            .success()
    );

    let c3 = nikyu(root.path())
        .args([
            "compact",
            log_file.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(c3.status.success());
    let h_expired = serde_json::from_slice::<Value>(&c3.stdout).unwrap()["source"]
        .as_str()
        .unwrap()
        .to_owned();
    let meta_path = root
        .path()
        .join(".nikyu")
        .join("sessions")
        .join("default")
        .join(format!("{h_expired}.json"));
    let mut meta: Value = serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    meta["expires_at"] = serde_json::json!(1u64);
    std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();

    let mut child = nikyu(root.path())
        .args(["mcp", "--root", "."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let reqs = [
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nikyu_list","arguments":{"format":"logs"}}}),
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nikyu_list","arguments":{"format":"logs","include_expired":true}}}),
        serde_json::json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"nikyu_list","arguments":{"format":"bogus-format"}}}),
    ];
    for req in &reqs {
        writeln!(stdin, "{}", serde_json::to_string(req).unwrap()).unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let responses: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(responses.len(), 5);

    // Schema exposes format enum and include_expired
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    let list_tool = tools.iter().find(|t| t["name"] == "nikyu_list").unwrap();
    let props = &list_tool["inputSchema"]["properties"];
    assert!(
        props["format"]["enum"]
            .as_array()
            .unwrap()
            .contains(&Value::from("logs"))
    );
    assert_eq!(props["include_expired"]["type"], "boolean");

    // id=3: format=logs (active only)
    let active_logs: Vec<Value> = serde_json::from_str(
        responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(active_logs.len(), 1);
    assert_eq!(active_logs[0]["handle"], h_logs);
    assert_eq!(active_logs[0]["expired"], false);

    // id=4: format=logs, include_expired=true
    let all_logs: Vec<Value> = serde_json::from_str(
        responses[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(all_logs.len(), 2);
    assert!(
        all_logs
            .iter()
            .any(|e| e["handle"] == h_expired && e["expired"] == true)
    );

    // id=5: invalid format rejected as tool error
    assert_eq!(responses[4]["result"]["isError"], true);
}

#[test]
fn read_grep_supports_before_and_after_context_flags() {
    let root = tempfile::tempdir().unwrap();
    let mut input = String::new();
    for _ in 1..=35 {
        input.push_str("INFO ok\n");
    }
    input.push_str("WARN before_err\nERROR boom\nINFO after_1\nINFO after_2\nINFO after_3\n");
    let log_path = root.path().join("ba-ctx.log");
    std::fs::write(&log_path, &input).unwrap();

    let compacted = nikyu(root.path())
        .args([
            "compact",
            log_path.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(compacted.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&compacted.stdout).unwrap();
    let handle = parsed["source"].as_str().unwrap().to_owned();

    let out = nikyu(root.path())
        .args(["read", &handle, "--grep", "ERROR", "-B", "1", "-A", "2"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "36-WARN before_err\n37:ERROR boom\n38-INFO after_1\n39-INFO after_2\n"
    );
}

#[test]
fn read_lines_streams_with_max_bytes_truncation_and_grep() {
    let root = tempfile::tempdir().unwrap();
    let mut input = String::new();
    for i in 1..=60 {
        if i == 30 {
            input.push_str("ERROR needle-thirty\n");
        } else {
            input.push_str("2026-01-01T00:00:00Z INFO heartbeat steady\n");
        }
    }
    let compact = nikyu(root.path())
        .args(["compact", "--format", "logs"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    compact
        .stdin
        .as_ref()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let compact_out = compact.wait_with_output().unwrap();
    assert!(compact_out.status.success());
    let handle = handles(&String::from_utf8(compact_out.stdout).unwrap())
        .pop()
        .unwrap();

    // Streaming truncation when --lines exceeds --max-bytes.
    let trunc = nikyu(root.path())
        .args(["read", &handle, "--lines", "1:60", "--max-bytes", "80"])
        .output()
        .unwrap();
    assert!(trunc.status.success());
    assert!(trunc.stdout.len() <= 80);
    assert!(
        String::from_utf8_lossy(&trunc.stderr)
            .contains("--lines 1:60 output truncated to 80 bytes"),
        "stderr: {}",
        String::from_utf8_lossy(&trunc.stderr)
    );

    // Streaming --lines combined with --grep preserves 1-based line numbers.
    let grepped = nikyu(root.path())
        .args(["read", &handle, "--lines", "28:32", "--grep", "needle"])
        .output()
        .unwrap();
    assert!(grepped.status.success());
    assert_eq!(
        String::from_utf8(grepped.stdout).unwrap(),
        "30:ERROR needle-thirty\n"
    );
}

#[test]
fn read_whole_source_bounded_rejects_oversized_and_verifies_sha256() {
    let root = tempfile::tempdir().unwrap();
    let mut input = String::from("HEADER line\n");
    for _ in 0..80 {
        input.push_str("INFO steady heartbeat payload\n");
    }
    let log_path = root.path().join("bounded.log");
    std::fs::write(&log_path, &input).unwrap();

    let compacted = nikyu(root.path())
        .args([
            "compact",
            log_path.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(compacted.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&compacted.stdout).unwrap();
    let handle = parsed["source"].as_str().unwrap().to_owned();

    // Oversized whole-file read fails cleanly without loading full archive.
    let too_big = nikyu(root.path())
        .args(["read", &handle, "--max-bytes", "64"])
        .output()
        .unwrap();
    assert!(!too_big.status.success());
    assert!(
        String::from_utf8_lossy(&too_big.stderr).contains("source exceeds max-bytes"),
        "{}",
        String::from_utf8_lossy(&too_big.stderr)
    );

    // Corrupt a byte past max_bytes and ensure SHA-256 verification still fails.
    let session_dir = std::fs::read_dir(root.path().join(".nikyu/sessions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let blob_path = session_dir.join(format!("{handle}.txt"));
    let mut bytes = std::fs::read(&blob_path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] = b'Z';
    std::fs::write(&blob_path, &bytes).unwrap();

    let corrupted = nikyu(root.path())
        .args(["read", &handle, "--max-bytes", "64"])
        .output()
        .unwrap();
    assert!(!corrupted.status.success());
    assert!(
        String::from_utf8_lossy(&corrupted.stderr).contains("SHA-256"),
        "{}",
        String::from_utf8_lossy(&corrupted.stderr)
    );
}

#[test]
fn verify_and_prune_dry_run_cli_behavior() {
    let root = tempfile::tempdir().unwrap();
    let log_path = root.path().join("verify.log");
    let mut input = String::new();
    for _ in 0..50 {
        input.push_str("INFO steady heartbeat payload\n");
    }
    std::fs::write(&log_path, &input).unwrap();

    // Compact an active record
    let compacted = nikyu(root.path())
        .args([
            "compact",
            log_path.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(compacted.status.success());
    let parsed: Value = serde_json::from_slice(&compacted.stdout).unwrap();
    let handle = parsed["source"].as_str().unwrap().to_owned();

    // Clean store -> verify exits 0 and emits valid JSON report
    let clean = nikyu(root.path())
        .args(["verify", "--json"])
        .output()
        .unwrap();
    assert_eq!(clean.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&clean.stdout).unwrap();
    assert_eq!(report["checked_records"], 1);
    assert_eq!(report["valid_active"], 1);
    assert_eq!(report["corrupt_records"], 0);
    assert_eq!(report["issues"].as_array().unwrap().len(), 0);

    // Compact a second record and mark it expired on disk
    let expired = nikyu(root.path())
        .args([
            "compact",
            log_path.to_str().unwrap(),
            "--format",
            "logs",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(expired.status.success());
    let exp_parsed: Value = serde_json::from_slice(&expired.stdout).unwrap();
    let exp_handle = exp_parsed["source"].as_str().unwrap().to_owned();
    let session_dir = std::fs::read_dir(root.path().join(".nikyu/sessions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let exp_meta_path = session_dir.join(format!("{exp_handle}.json"));
    let mut exp_meta: Value =
        serde_json::from_slice(&std::fs::read(&exp_meta_path).unwrap()).unwrap();
    exp_meta["expires_at"] = json!(1);
    std::fs::write(&exp_meta_path, serde_json::to_vec(&exp_meta).unwrap()).unwrap();

    // prune --dry-run --json previews removal without deleting anything
    let dry = nikyu(root.path())
        .args(["prune", "--dry-run", "--json"])
        .output()
        .unwrap();
    assert_eq!(dry.status.code(), Some(0));
    let dry_report: Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(dry_report["dry_run"], true);
    assert_eq!(dry_report["removed_records"], 1);
    assert_eq!(dry_report["removed_files"], 2);
    assert!(dry_report["reclaimed_bytes"].as_u64().unwrap() > 0);

    // Expired handle still exists after dry-run
    let still_there = nikyu(root.path())
        .args(["info", &exp_handle, "--json"])
        .output()
        .unwrap();
    assert_eq!(still_there.status.code(), Some(0));

    // Corrupt active record's archived source and add a stale staging file
    std::fs::write(session_dir.join(format!("{handle}.txt")), "corrupted\n").unwrap();
    std::fs::write(session_dir.join("staging-broken"), "partial").unwrap();

    // verify exits 1 on corruption/orphans and does not modify files
    let bad = nikyu(root.path())
        .args(["verify", "--json"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(1));
    let bad_report: Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(bad_report["corrupt_records"], 1);
    assert_eq!(bad_report["orphan_files"], 1);
    assert!(session_dir.join(format!("{handle}.txt")).exists());
    assert!(session_dir.join("staging-broken").exists());

    // Actual prune --json removes the expired record
    let pruned = nikyu(root.path())
        .args(["prune", "--json"])
        .output()
        .unwrap();
    assert_eq!(pruned.status.code(), Some(0));
    let prune_report: Value = serde_json::from_slice(&pruned.stdout).unwrap();
    assert_eq!(prune_report["dry_run"], false);
    assert_eq!(prune_report["removed_records"], 1);
    assert_eq!(prune_report["removed_files"], 2);
}

#[test]
fn read_output_streams_large_payload_and_guards_existing_files_symlinks_and_corruption() {
    let root = tempfile::tempdir().unwrap();
    // Build a > 1 MiB repeatable log payload so compaction archives it and default stdout read would hit --max-bytes.
    let mut payload = String::with_capacity(1_900_000);
    payload.push_str("2026-01-01 00:00:00 INFO worker startup ok\n");
    for _ in 0..42_000 {
        payload.push_str("2026-01-01 00:00:00 INFO worker heartbeat ok\n");
    }
    payload.push_str("2026-01-01 00:00:01 ERROR final sentinel 42002\n");
    assert!(payload.len() > 1024 * 1024);

    let input_path = root.path().join("big.log");
    std::fs::write(&input_path, &payload).unwrap();

    let compacted = nikyu(root.path())
        .args(["compact", "--format", "logs"])
        .arg(&input_path)
        .output()
        .unwrap();
    assert!(compacted.status.success(), "{:?}", compacted.stderr);
    let view = String::from_utf8(compacted.stdout).unwrap();
    let hs = handles(&view);
    assert_eq!(hs.len(), 1);
    let handle = &hs[0];

    // 1. Streaming full export (> 1 MiB) bypasses 1 MiB stdout limit, leaves stdout empty, writes byte-exact file.
    let out_file = root.path().join("exported.log");
    let exported = nikyu(root.path())
        .args(["read", handle, "-o"])
        .arg(&out_file)
        .output()
        .unwrap();
    assert!(
        exported.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&exported.stderr)
    );
    assert!(exported.stdout.is_empty());
    let stderr = String::from_utf8(exported.stderr).unwrap();
    assert!(stderr.contains("wrote "), "{stderr}");
    assert_eq!(std::fs::read(&out_file).unwrap(), payload.as_bytes());

    // 2. Existing file without --force fails and preserves existing contents.
    std::fs::write(&out_file, b"keep-me").unwrap();
    let refused = nikyu(root.path())
        .args(["read", handle, "--output"])
        .arg(&out_file)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert_eq!(std::fs::read(&out_file).unwrap(), b"keep-me");

    // 3. Existing file with --force overwrites atomically.
    let forced = nikyu(root.path())
        .args(["read", handle, "--output"])
        .arg(&out_file)
        .arg("--force")
        .output()
        .unwrap();
    assert!(forced.status.success());
    assert_eq!(std::fs::read(&out_file).unwrap(), payload.as_bytes());

    // 4. Filtered exports (--head and --grep) work with -o.
    let head_file = root.path().join("head.log");
    let head_out = nikyu(root.path())
        .args(["read", handle, "--head", "3", "-o"])
        .arg(&head_file)
        .output()
        .unwrap();
    assert!(head_out.status.success());
    assert!(head_out.stdout.is_empty());
    let head_text = std::fs::read_to_string(&head_file).unwrap();
    assert_eq!(head_text.lines().count(), 3);
    assert!(head_text.contains("worker startup ok"));

    let grep_file = root.path().join("grep.log");
    let grep_out = nikyu(root.path())
        .args(["read", handle, "--grep", "final sentinel 42002", "-o"])
        .arg(&grep_file)
        .output()
        .unwrap();
    assert!(grep_out.status.success());
    assert!(grep_out.stdout.is_empty());
    let grep_text = std::fs::read_to_string(&grep_file).unwrap();
    assert!(grep_text.contains("42002:2026-01-01 00:00:01 ERROR final sentinel 42002"));

    // 5. Symlink destination is refused even with --force (target untouched).
    #[cfg(unix)]
    {
        let target = root.path().join("target.txt");
        std::fs::write(&target, b"untouched").unwrap();
        let link = root.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let sym_out = nikyu(root.path())
            .args(["read", handle, "-o"])
            .arg(&link)
            .arg("--force")
            .output()
            .unwrap();
        assert!(!sym_out.status.success());
        let sym_err = String::from_utf8_lossy(&sym_out.stderr);
        assert!(sym_err.contains("symlink"), "{sym_err}");
        assert_eq!(std::fs::read(&target).unwrap(), b"untouched");
    }

    // 6. SHA-256 corruption leaves NO destination file behind and cleans up temp files.
    let txt_path = root
        .path()
        .join(format!(".nikyu/sessions/default/{handle}.txt"));
    let mut bytes = std::fs::read(&txt_path).unwrap();
    let idx = bytes.len() - 3;
    bytes[idx] ^= 0x01;
    std::fs::write(&txt_path, bytes).unwrap();

    let corrupt_dest = root.path().join("must-not-exist.log");
    let corrupt_out = nikyu(root.path())
        .args(["read", handle, "-o"])
        .arg(&corrupt_dest)
        .output()
        .unwrap();
    assert!(!corrupt_out.status.success());
    assert!(
        !corrupt_dest.exists(),
        "corrupt export must not leave destination file"
    );
    let leftovers: Vec<_> = std::fs::read_dir(root.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".nikyu-export-")
        })
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );
}
#[test]
fn cli_rm_deletes_single_handle_and_validates_errors() {
    let store = tempfile::tempdir().unwrap();
    let sample = "INFO step\n".repeat(40);

    // Compact two inputs
    let mut handles = Vec::new();
    for _ in 0..2 {
        let mut child = Command::new(env!("CARGO_BIN_EXE_nikyu"))
            .args([
                "--store",
                store.path().to_str().unwrap(),
                "--session",
                "rm-cli",
                "compact",
                "-",
                "--format",
                "logs",
                "--json",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(sample.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let body: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        handles.push(body["source"].as_str().unwrap().to_owned());
    }

    // Delete first handle with --json
    let rm_json = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "rm-cli",
            "rm",
            &handles[0],
            "--json",
        ])
        .output()
        .unwrap();
    assert!(rm_json.status.success());
    let rep: serde_json::Value = serde_json::from_slice(&rm_json.stdout).unwrap();
    assert_eq!(rep["handle"], handles[0]);
    assert_eq!(rep["deleted"], true);
    assert!(rep["freed_bytes"].as_u64().unwrap() > 0);

    // Deleting same handle again fails with non-zero exit
    let rm_again = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "rm-cli",
            "rm",
            &handles[0],
        ])
        .output()
        .unwrap();
    assert!(!rm_again.status.success());
    assert!(
        String::from_utf8_lossy(&rm_again.stderr).contains("not found"),
        "expected not found stderr, got: {}",
        String::from_utf8_lossy(&rm_again.stderr)
    );

    // Delete second handle via alias delete in human mode
    let rm_human = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "rm-cli",
            "delete",
            &handles[1],
        ])
        .output()
        .unwrap();
    assert!(rm_human.status.success());
    let stdout = String::from_utf8_lossy(&rm_human.stdout);
    assert!(stdout.contains(&handles[1]));
    assert!(stdout.contains("bytes freed"));

    // Invalid handle fails cleanly
    let rm_bad = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "rm-cli",
            "rm",
            "../bad",
        ])
        .output()
        .unwrap();
    assert!(!rm_bad.status.success());

    // Store verify is clean
    let verify = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "rm-cli",
            "verify",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(verify.status.success());
    let v: serde_json::Value = serde_json::from_slice(&verify.stdout).unwrap();
    assert!(v["issues"].as_array().unwrap().is_empty());
    assert_eq!(v["checked_records"], 0);
    assert_eq!(v["orphan_files"], 0);
}

#[test]
fn sessions_cli_lists_sessions_in_text_and_json_readonly() {
    let store = tempfile::tempdir().unwrap();
    let payload = "INFO hello world\n".repeat(20);

    for sess in ["sess-one", "sess-two"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_nikyu"))
            .args([
                "--store",
                store.path().to_str().unwrap(),
                "--session",
                sess,
                "compact",
                "--format",
                "logs",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
    }

    let text_out = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "sess-one",
            "sessions",
        ])
        .output()
        .unwrap();
    assert!(text_out.status.success());
    let text = String::from_utf8(text_out.stdout).unwrap();
    assert!(text.contains("SESSION"));
    assert!(text.contains("sess-one"));
    assert!(text.contains("sess-two"));
    assert!(text.contains("*"));

    let json_out = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "sess-two",
            "sessions",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(json_out.status.success());
    let arr: Vec<serde_json::Value> = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(arr.len(), 2);
    let one = arr.iter().find(|v| v["session_id"] == "sess-one").unwrap();
    let two = arr.iter().find(|v| v["session_id"] == "sess-two").unwrap();
    assert_eq!(one["current"], false);
    assert_eq!(two["current"], true);
    assert_eq!(one["records"], 1);
    assert_eq!(one["active_records"], 1);
    assert_eq!(one["expired_records"], 0);
    assert_eq!(one["total_bytes"], payload.len());
}

#[test]
fn prune_all_sessions_cli_dry_run_and_live() {
    let root = tempfile::tempdir().unwrap();
    let log_path = root.path().join("sample.log");
    let input = "INFO repeated log line\n".repeat(40);
    std::fs::write(&log_path, &input).unwrap();

    let out_main = nikyu(root.path())
        .args(["--session", "main_s", "compact", "--format", "logs"])
        .arg(&log_path)
        .output()
        .unwrap();
    assert!(out_main.status.success());

    let out_old = nikyu(root.path())
        .args(["--session", "old_s", "compact", "--format", "logs"])
        .arg(&log_path)
        .output()
        .unwrap();
    assert!(out_old.status.success());
    let old_handle = handles(&String::from_utf8(out_old.stdout).unwrap())[0].clone();

    let old_dir = root.path().join(".nikyu").join("sessions").join("old_s");
    assert!(old_dir.exists());
    let old_meta_path = old_dir.join(format!("{old_handle}.json"));
    let mut old_meta: Value =
        serde_json::from_slice(&std::fs::read(&old_meta_path).unwrap()).unwrap();
    old_meta["expires_at"] = json!(1);
    std::fs::write(&old_meta_path, serde_json::to_vec(&old_meta).unwrap()).unwrap();

    let dry = nikyu(root.path())
        .args([
            "--session",
            "main_s",
            "prune",
            "--all-sessions",
            "--dry-run",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(dry.status.success());
    let dry_val: serde_json::Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(dry_val["dry_run"], true);
    assert_eq!(dry_val["sessions_scanned"], 2);
    assert_eq!(dry_val["sessions_removed"], 1);
    assert_eq!(dry_val["pruned_records"], 1);
    assert!(old_dir.exists());

    let live = nikyu(root.path())
        .args(["--session", "main_s", "prune", "--all-sessions", "--json"])
        .output()
        .unwrap();
    assert!(live.status.success());
    let live_val: serde_json::Value = serde_json::from_slice(&live.stdout).unwrap();
    assert_eq!(live_val["dry_run"], false);
    assert_eq!(live_val["sessions_scanned"], 2);
    assert_eq!(live_val["sessions_removed"], 1);
    assert_eq!(live_val["pruned_records"], 1);
    assert!(!old_dir.exists());
    assert!(
        root.path()
            .join(".nikyu")
            .join("sessions")
            .join("main_s")
            .exists()
    );
}

#[test]
fn cli_sessions_rm_and_mcp_delete_session() {
    let root = tempfile::tempdir().unwrap();
    let sample = "WARN repeated session entry line\n".repeat(40);
    let sample_file = root.path().join("sample.log");
    std::fs::write(&sample_file, &sample).unwrap();

    // Populate three sessions: active ("current_s"), plus two inactive ("old_cli", "old_mcp").
    for sess in ["current_s", "old_cli", "old_mcp"] {
        let out = nikyu(root.path())
            .args([
                "--session",
                sess,
                "compact",
                "--format",
                "logs",
                sample_file.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "compact for {sess} failed");
    }

    // Backward compatibility: `nikyu sessions --json` still lists all 3 sessions.
    let list_before = nikyu(root.path())
        .args(["--session", "current_s", "sessions", "--json"])
        .output()
        .unwrap();
    assert!(list_before.status.success());
    let before_arr: Vec<serde_json::Value> = serde_json::from_slice(&list_before.stdout).unwrap();
    assert_eq!(before_arr.len(), 3);

    // CLI refuses deleting the active session (including ASCII case variants).
    for candidate in ["current_s", "Current_S", "CURRENT_S"] {
        let rm_active = nikyu(root.path())
            .args(["--session", "current_s", "sessions", "rm", candidate])
            .output()
            .unwrap();
        assert!(
            !rm_active.status.success(),
            "expected failure for {candidate}"
        );
        assert!(
            String::from_utf8_lossy(&rm_active.stderr).contains("active session"),
            "stderr for {candidate}: {}",
            String::from_utf8_lossy(&rm_active.stderr)
        );
    }

    // CLI refuses traversal and unknown sessions.
    for bad in ["../escape", "missing_sess"] {
        let bad_out = nikyu(root.path())
            .args(["--session", "current_s", "sessions", "rm", bad])
            .output()
            .unwrap();
        assert!(!bad_out.status.success(), "expected failure for {bad}");
    }

    // CLI `nikyu sessions rm old_cli --json` succeeds.
    let rm_ok = nikyu(root.path())
        .args([
            "--session",
            "current_s",
            "sessions",
            "rm",
            "old_cli",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        rm_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&rm_ok.stderr)
    );
    let rm_val: serde_json::Value = serde_json::from_slice(&rm_ok.stdout).unwrap();
    assert_eq!(rm_val["session_id"], "old_cli");
    assert_eq!(rm_val["deleted"], true);
    assert_eq!(rm_val["removed_records"], 1);
    assert_eq!(rm_val["removed_files"], 2);
    assert!(rm_val["freed_bytes"].as_u64().unwrap() > 0);
    assert!(!root.path().join(".nikyu/sessions/old_cli").exists());

    // MCP JSON-RPC integration for nikyu_delete_session.
    let mut child = nikyu(root.path())
        .args(["--session", "current_s", "mcp", "--root", "."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut exchange = |request: serde_json::Value| -> serde_json::Value {
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };

    let _init = exchange(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
    );
    let tools = exchange(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 13);

    // Non-object arguments -> JSON-RPC -32602.
    let bad_args = exchange(
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nikyu_delete_session","arguments":"old_mcp"}}),
    );
    assert_eq!(bad_args["error"]["code"], -32602);

    // Unknown field -> isError: true.
    let unknown_field = exchange(
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nikyu_delete_session","arguments":{"session_id":"old_mcp","extra":true}}}),
    );
    assert_eq!(unknown_field["result"]["isError"], true);

    // Active session (exact and ASCII case variant) -> isError: true.
    let active_call = exchange(
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"nikyu_delete_session","arguments":{"session_id":"current_s"}}}),
    );
    assert_eq!(active_call["result"]["isError"], true);

    let active_case_call = exchange(
        json!({"jsonrpc":"2.0","id":51,"method":"tools/call","params":{"name":"nikyu_delete_session","arguments":{"session_id":"Current_S"}}}),
    );
    assert_eq!(active_case_call["result"]["isError"], true);
    assert!(
        active_case_call["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("active session")
    );

    // Traversal / unknown session -> isError: true.
    let traversal_call = exchange(
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"nikyu_delete_session","arguments":{"session_id":"../foo"}}}),
    );
    assert_eq!(traversal_call["result"]["isError"], true);

    let missing_call = exchange(
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"nikyu_delete_session","arguments":{"session_id":"nonexistent"}}}),
    );
    assert_eq!(missing_call["result"]["isError"], true);

    // Valid inactive session deletion -> succeeds with DeleteSessionReport JSON.
    let ok_call = exchange(
        json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"nikyu_delete_session","arguments":{"session_id":"old_mcp"}}}),
    );
    assert_eq!(ok_call["result"]["isError"], false);
    let body = ok_call["result"]["content"][0]["text"].as_str().unwrap();
    let report: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(report["session_id"], "old_mcp");
    assert_eq!(report["deleted"], true);
    assert_eq!(report["removed_records"], 1);
    assert_eq!(report["removed_files"], 2);
    assert!(report["freed_bytes"].as_u64().unwrap() > 0);
    assert!(!root.path().join(".nikyu/sessions/old_mcp").exists());

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success());
}

#[test]
fn stats_all_sessions_cli_text_by_format_and_json() {
    let store = tempfile::tempdir().unwrap();
    let logs_payload = "2026-01-01T00:00:00Z INFO line\n".repeat(50);
    let json_payload = format!(
        "{{\n  \"vals\": [{}]\n}}\n",
        (0..60)
            .map(|i| format!("  {i}"))
            .collect::<Vec<_>>()
            .join(",\n")
    );

    for (sess, fmt, payload) in [
        ("sess-a", "logs", logs_payload.as_str()),
        ("sess-b", "json", json_payload.as_str()),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_nikyu"))
            .args([
                "--store",
                store.path().to_str().unwrap(),
                "--session",
                sess,
                "compact",
                "--format",
                fmt,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
    }

    // Default stats stays single-session.
    let single = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "sess-a",
            "stats",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(single.status.success());
    let single_json: serde_json::Value = serde_json::from_slice(&single.stdout).unwrap();
    assert!(single_json.get("sessions_scanned").is_none());
    assert_eq!(single_json["records"], 1);

    // --all-sessions --by-format text output.
    let text = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "sess-a",
            "stats",
            "--all-sessions",
            "--by-format",
        ])
        .output()
        .unwrap();
    assert!(text.status.success());
    let stdout = String::from_utf8(text.stdout).unwrap();
    assert!(stdout.contains("Sessions scanned: 2 | Recorded outputs: 2 | Compacted: 2"));
    assert!(stdout.contains("By format:"));
    assert!(stdout.contains("logs:"));
    assert!(stdout.contains("json:"));

    // --all-sessions --json (without --by-format).
    let json_only = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "sess-a",
            "stats",
            "--all-sessions",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(json_only.status.success());
    let j1: serde_json::Value = serde_json::from_slice(&json_only.stdout).unwrap();
    assert_eq!(j1["sessions_scanned"], 2);
    assert_eq!(j1["records"], 2);
    assert!(j1.get("by_format").is_none());

    // --all-sessions --by-format --json.
    let json_fmt = Command::new(env!("CARGO_BIN_EXE_nikyu"))
        .args([
            "--store",
            store.path().to_str().unwrap(),
            "--session",
            "sess-a",
            "stats",
            "--all-sessions",
            "--by-format",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(json_fmt.status.success());
    let j2: serde_json::Value = serde_json::from_slice(&json_fmt.stdout).unwrap();
    assert_eq!(j2["sessions_scanned"], 2);
    assert_eq!(j2["records"], 2);
    assert_eq!(j2["by_format"].as_array().unwrap().len(), 2);
}

#[test]
fn verify_all_sessions_cli_text_and_json_readonly() {
    let root = tempfile::tempdir().unwrap();
    let sample = root.path().join("sample.txt");
    let body = "2026-01-01T00:00:00Z INFO repeated log line\n".repeat(60);
    std::fs::write(&sample, &body).unwrap();

    for sess in ["alpha", "beta"] {
        let out = nikyu(root.path())
            .args([
                "--session",
                sess,
                "compact",
                "--format",
                "logs",
                sample.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{sess} compact failed");
    }

    let ok_text = nikyu(root.path())
        .args(["--session", "alpha", "verify", "--all-sessions"])
        .output()
        .unwrap();
    assert!(ok_text.status.success());
    let text = String::from_utf8(ok_text.stdout).unwrap();
    assert!(text.contains("Sessions scanned: 2"), "{text}");
    assert!(text.contains("Store integrity OK."), "{text}");

    let ok_json = nikyu(root.path())
        .args(["--session", "alpha", "verify", "--all-sessions", "--json"])
        .output()
        .unwrap();
    assert!(ok_json.status.success());
    let report: serde_json::Value = serde_json::from_slice(&ok_json.stdout).unwrap();
    assert_eq!(report["sessions_scanned"], 2);
    assert_eq!(report["ok"], true);
    assert_eq!(report["checked_records"], 2);
    assert_eq!(report["valid_records"], 2);
    assert_eq!(report["corrupt_records"], 0);

    let beta_dir = root.path().join(".nikyu").join("sessions").join("beta");
    let txt_file = std::fs::read_dir(&beta_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("txt"))
        .expect("beta archived txt");
    std::fs::write(&txt_file, "tampered\n").unwrap();
    let orphan = beta_dir.join("11111111111111111111111111111111.txt");
    std::fs::write(&orphan, "orphan").unwrap();

    let alpha_only = nikyu(root.path())
        .args(["--session", "alpha", "verify"])
        .output()
        .unwrap();
    assert!(alpha_only.status.success());

    let bad_json = nikyu(root.path())
        .args(["--session", "alpha", "verify", "--all-sessions", "--json"])
        .output()
        .unwrap();
    assert_eq!(bad_json.status.code(), Some(1));
    let bad_report: serde_json::Value = serde_json::from_slice(&bad_json.stdout).unwrap();
    assert_eq!(bad_report["ok"], false);
    assert_eq!(bad_report["corrupt_records"], 1);
    assert_eq!(bad_report["orphan_files"], 1);
    let issues = bad_report["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 2);
    assert!(issues.iter().all(|i| i["session_id"] == "beta"));

    assert!(txt_file.exists());
    assert!(orphan.exists());
}

#[test]
fn list_all_sessions_combines_sessions_and_filters_readonly() {
    let root = tempfile::tempdir().unwrap();
    let logs_file = root.path().join("sample.log");
    let json_file = root.path().join("sample.json");
    std::fs::write(&logs_file, "INFO repeated line\n".repeat(40)).unwrap();
    std::fs::write(
        &json_file,
        "{\n  \"service\": \"api\",\n  \"items\": [1, 2, 3, 4]\n}\n",
    )
    .unwrap();

    // Record logs in alpha, json in beta, and an expired logs record in beta.
    let out_a = nikyu(root.path())
        .args(["--session", "alpha", "compact", "--format", "logs"])
        .arg(&logs_file)
        .output()
        .unwrap();
    assert!(out_a.status.success());

    let out_b = nikyu(root.path())
        .args(["--session", "beta", "compact", "--format", "json"])
        .arg(&json_file)
        .output()
        .unwrap();
    assert!(out_b.status.success());

    let out_b_exp = nikyu(root.path())
        .args(["--session", "beta", "compact", "--format", "logs", "--json"])
        .arg(&logs_file)
        .output()
        .unwrap();
    assert!(out_b_exp.status.success());
    let exp_meta: serde_json::Value = serde_json::from_slice(&out_b_exp.stdout).unwrap();
    let exp_handle = exp_meta["source"].as_str().unwrap();
    let exp_json_path = root
        .path()
        .join(".nikyu")
        .join("sessions")
        .join("beta")
        .join(format!("{exp_handle}.json"));
    let mut exp_val: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&exp_json_path).unwrap()).unwrap();
    exp_val["expires_at"] = serde_json::json!(1);
    std::fs::write(&exp_json_path, serde_json::to_string(&exp_val).unwrap()).unwrap();

    // Corrupt file in beta must remain untouched by --all-sessions.
    let beta_dir = root.path().join(".nikyu").join("sessions").join("beta");
    let corrupt = beta_dir.join("abcdef0123456789abcdef0123456789.json");
    std::fs::write(&corrupt, "{broken").unwrap();

    // Default single-session list in alpha sees only alpha's 1 record.
    let single = nikyu(root.path())
        .args(["--session", "alpha", "list", "--json"])
        .output()
        .unwrap();
    assert!(single.status.success());
    let single_entries: Vec<serde_json::Value> = serde_json::from_slice(&single.stdout).unwrap();
    assert_eq!(single_entries.len(), 1);

    // Cross-session JSON list (active only): 2 sessions, 2 active entries.
    let all_json = nikyu(root.path())
        .args(["--session", "alpha", "list", "--all-sessions", "--json"])
        .output()
        .unwrap();
    assert!(all_json.status.success());
    let report: serde_json::Value = serde_json::from_slice(&all_json.stdout).unwrap();
    assert_eq!(report["sessions_scanned"], 2);
    assert_eq!(report["total_matching"], 2);
    let entries = report["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .any(|e| e["session_id"] == "alpha" && e["format"] == "logs")
    );
    assert!(
        entries
            .iter()
            .any(|e| e["session_id"] == "beta" && e["format"] == "json")
    );

    // Filter combination: --all-sessions --format logs --expired --limit 1 --json
    let filtered = nikyu(root.path())
        .args([
            "--session",
            "alpha",
            "list",
            "--all-sessions",
            "--format",
            "logs",
            "--expired",
            "--limit",
            "1",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(filtered.status.success());
    let filt_report: serde_json::Value = serde_json::from_slice(&filtered.stdout).unwrap();
    assert_eq!(filt_report["total_matching"], 2);
    assert_eq!(filt_report["entries"].as_array().unwrap().len(), 1);

    // Text table includes SESSION column and both sessions.
    let all_text = nikyu(root.path())
        .args(["--session", "alpha", "list", "--all-sessions", "--expired"])
        .output()
        .unwrap();
    assert!(all_text.status.success());
    let text = String::from_utf8_lossy(&all_text.stdout);
    assert!(text.contains("SESSION"));
    assert!(text.contains("STATUS"));
    assert!(text.contains("alpha"));
    assert!(text.contains("beta"));
    assert!(text.contains("expired"));

    assert!(corrupt.exists());
}

#[test]
fn info_all_sessions_finds_foreign_handle_read_only_and_supports_json() {
    let root = tempfile::tempdir().unwrap();
    let logs = "INFO line\n".repeat(40);

    // Compact one handle in session "beta".
    let compacted = nikyu(root.path())
        .args([
            "--session",
            "beta",
            "compact",
            "--format",
            "logs",
            "--json",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        compacted
            .stdin
            .as_ref()
            .unwrap()
            .write_all(logs.as_bytes())
            .unwrap();
    }
    let out = compacted.wait_with_output().unwrap();
    assert!(out.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let handle = payload["source"].as_str().unwrap().to_owned();

    // Default info from session "alpha" does not find beta's handle.
    let single = nikyu(root.path())
        .args(["--session", "alpha", "info", &handle])
        .output()
        .unwrap();
    assert!(!single.status.success());

    // info --all-sessions --json from session "alpha" finds beta's handle with session_id.
    let cross_json = nikyu(root.path())
        .args([
            "--session",
            "alpha",
            "info",
            &handle,
            "--all-sessions",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(cross_json.status.success());
    let report: serde_json::Value = serde_json::from_slice(&cross_json.stdout).unwrap();
    assert_eq!(report["session_id"], "beta");
    assert_eq!(report["handle"], handle);
    assert_eq!(report["status"], "active");
    assert_eq!(report["source_lines"], 40);

    // Text output prints Session: beta and Handle: ...
    let cross_text = nikyu(root.path())
        .args(["--session", "alpha", "info", &handle, "--all-sessions"])
        .output()
        .unwrap();
    assert!(cross_text.status.success());
    let text = String::from_utf8_lossy(&cross_text.stdout);
    assert!(text.contains("Session: beta"));
    assert!(text.contains(&format!("Handle: {handle}")));

    // Missing handle fails cleanly.
    let missing = nikyu(root.path())
        .args([
            "--session",
            "alpha",
            "info",
            "ffffffffffffffffffffffffffffffff",
            "--all-sessions",
        ])
        .output()
        .unwrap();
    assert!(!missing.status.success());
}

#[test]
fn cli_read_rm_and_sessions_rm_enforce_session_boundaries() {
    let root = tempfile::tempdir().unwrap();
    let fixture = format!(
        "{}/../core/tests/fixtures/git/show-ref-large.stdout.txt",
        env!("CARGO_MANIFEST_DIR")
    );

    let compact_out = nikyu(root.path())
        .args([
            "--session",
            "beta",
            "compact",
            "--format",
            "git-show-ref",
            &fixture,
        ])
        .output()
        .unwrap();
    assert!(compact_out.status.success());
    let view = String::from_utf8(compact_out.stdout).unwrap();
    let h_beta = handles(&view).pop().unwrap();

    // From session alpha, every read mode and rm must fail for beta's handle.
    let export_path = root.path().join("should-not-exist.txt");
    for args in [
        vec!["--session", "alpha", "read", &h_beta],
        vec!["--session", "alpha", "read", "--head", "2", &h_beta],
        vec!["--session", "alpha", "read", "--tail", "2", &h_beta],
        vec!["--session", "alpha", "read", "--lines", "1:3", &h_beta],
        vec![
            "--session",
            "alpha",
            "read",
            "--grep",
            "refs/heads",
            &h_beta,
        ],
        vec![
            "--session",
            "alpha",
            "read",
            "--output",
            export_path.to_str().unwrap(),
            &h_beta,
        ],
        vec!["--session", "alpha", "rm", &h_beta],
    ] {
        let out = nikyu(root.path()).args(&args).output().unwrap();
        assert!(!out.status.success(), "expected failure for {args:?}");
    }
    assert!(!export_path.exists());

    // sessions rm refuses active session and invalid session names.
    for bad in ["alpha", "..", "../beta", "a/b"] {
        let out = nikyu(root.path())
            .args(["--session", "alpha", "sessions", "rm", bad])
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "expected failure for sessions rm {bad:?}"
        );
    }

    // Beta's handle is still intact and recoverable in session beta.
    let recovered = nikyu(root.path())
        .args(["--session", "beta", "read", &h_beta])
        .output()
        .unwrap();
    assert!(recovered.status.success());
}
