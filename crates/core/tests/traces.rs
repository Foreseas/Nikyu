use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/trace/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

fn view(input: &str, format: Format, policy: &Policy) -> Compacted {
    compact(input, format, Tokenizer::O200kBase, HANDLE, policy)
}

/// The emitted view after its recovery marker; checks that the view saves tokens.
fn body(result: &Compacted, input: &str) -> String {
    assert!(result.report.changed, "{}", result.report.reason);
    assert_eq!(result.source.as_deref(), Some(HANDLE));
    assert!(result.content.len() < input.len());
    assert!(result.report.emitted_tokens < result.report.original_tokens);
    assert_eq!(
        result.report.emitted_tokens,
        Tokenizer::O200kBase.count(&result.content)
    );
    let (marker, body) = result.content.split_once('\n').unwrap();
    assert_eq!(
        marker,
        format!(
            "[nikyu: {} lines omitted; original={HANDLE}; use nikyu read]",
            result.report.omitted_lines
        )
    );
    body.to_owned()
}

/// Every line of `expected` appears among `lines`, in the same order.
fn assert_in_order(expected: &[&str], lines: &[&str]) {
    let mut rest = lines.iter();
    for line in expected {
        assert!(rest.any(|l| l == line), "missing or out of order: {line:?}");
    }
}

/// Every emitted line is an original line or a Nikyu marker.
fn assert_only_original_lines(body: &str, input: &str) {
    for line in body.lines() {
        assert!(
            line.trim_start().starts_with("[nikyu: ") || input.lines().any(|l| l == line),
            "{line:?}"
        );
    }
}

fn is_caret_line(line: &str) -> bool {
    let marks = line.trim();
    marks.contains('^') && marks.chars().all(|c| matches!(c, '^' | '~' | ' '))
}

#[test]
fn python_traceback_keeps_exceptions_and_user_frames_and_collapses_library_runs() {
    let lf = fixture("python-requests-timeout.stderr.txt");
    for input in [lf.clone(), lf.replace('\n', "\r\n")] {
        let result = view(&input, Format::Trace, &Policy::default());
        let body = body(&result, &input);
        let lines: Vec<&str> = body.lines().collect();
        // Exception types and messages, chaining notes and every user frame with its source.
        let mut evidence: Vec<&str> = input
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with(' '))
            .collect();
        assert_eq!(evidence.len(), 11);
        assert_in_order(&evidence, &lines);
        let source: Vec<&str> = input.lines().collect();
        for (k, line) in source.iter().enumerate() {
            if line.starts_with("  File \"C:\\Users\\user\\project\\") {
                evidence.push(line);
                evidence.push(source[k + 1]);
            }
        }
        for line in &evidence {
            assert!(lines.contains(line), "{line}");
        }
        // Where user code enters the library, and where the error was raised.
        for frame in [
            "  File \"C:\\Users\\user\\AppData\\Local\\Python\\pythoncore-3.14-64\\Lib\\site-packages\\requests\\api.py\", line 87, in get",
            "    raise ConnectTimeout(e, request=request)",
            "    raise ConnectTimeoutError(",
        ] {
            assert!(lines.contains(&frame), "{frame}");
        }
        assert!(lines.contains(&"  [nikyu: 6 library frames omitted]"));
        assert!(lines.contains(&"  [nikyu: 3 library frames omitted]"));
        assert!(!lines.iter().any(|l| is_caret_line(l)));
        assert!(input.lines().filter(|l| is_caret_line(l)).count() > 10);
        assert_only_original_lines(&body, &input);
    }
}

#[test]
fn node_stack_keeps_the_error_and_user_frames_and_collapses_node_internals() {
    let input = fixture("node-json-parse.stderr.txt");
    let result = view(&input, Format::Trace, &Policy::default());
    let body = body(&result, &input);
    let expected = "<anonymous_script>:1
{\"port\": 8080,}
              ^

SyntaxError: Expected double-quoted property name in JSON at position 14 (line 1 column 15)
    at JSON.parse (<anonymous>)
    at loadConfig (C:\\Users\\user\\project\\server.js:4:15)
    at start (C:\\Users\\user\\project\\server.js:8:18)
    at Object.<anonymous> (C:\\Users\\user\\project\\server.js:12:1)
    at Module._compile (node:internal/modules/cjs/loader:1873:14)
    [nikyu: 4 library frames omitted]
    at Module.executeUserEntryPoint [as runMain] (node:internal/modules/run_main:154:5)

Node.js v26.2.0
";
    assert_eq!(body, expected);
    assert_eq!(result.report.omitted_lines, 4);
}

#[test]
fn rust_backtrace_keeps_the_panic_and_user_frames_and_collapses_std_frames() {
    let input = fixture("rust-panic-backtrace.stderr.txt");
    let result = view(&input, Format::Trace, &Policy::default());
    let body = body(&result, &input);
    let lines: Vec<&str> = body.lines().collect();
    for line in [
        "thread 'main' (37936) panicked at src\\main.rs:7:15:",
        "index out of bounds: the len is 0 but the index is 0",
        "stack backtrace:",
        "   0: __rustc::rust_begin_unwind",
        "   [nikyu: 4 library frames omitted]",
        "   5: <alloc::vec::Vec<alloc::string::String> as core::ops::index::Index<usize>>::index",
        "   6: orders::main",
        "             at C:\\Users\\user\\project\\src\\main.rs:7:15",
        "   7: <fn() as core::ops::function::FnOnce<()>>::call_once",
        "note: Some details are omitted, run with `RUST_BACKTRACE=full` for a verbose backtrace.",
    ] {
        assert!(lines.contains(&line), "{line}");
    }
    assert_eq!(result.report.omitted_lines, 8);
    assert_only_original_lines(&body, &input);
}

#[test]
fn jvm_and_dotnet_frames_collapse_only_in_runs_of_four_or_more() {
    let java = "Exception in thread \"main\" java.lang.IllegalStateException: order 42 has no customer
\tat com.example.orders.OrderService.load(OrderService.java:31)
\tat java.base/jdk.internal.reflect.DirectMethodHandleAccessor.invoke(DirectMethodHandleAccessor.java:103)
\tat java.base/java.lang.reflect.Method.invoke(Method.java:580)
\tat java.base/java.util.stream.ReferencePipeline$3$1.accept(ReferencePipeline.java:197)
\tat java.base/java.util.ArrayList$ArrayListSpliterator.forEachRemaining(ArrayList.java:1708)
\tat java.base/java.util.stream.AbstractPipeline.copyInto(AbstractPipeline.java:509)
\tat com.example.orders.Main.main(Main.java:12)
Caused by: java.lang.NullPointerException: Cannot invoke \"Customer.id()\" because \"customer\" is null
\tat com.example.orders.Customer.check(Customer.java:8)
\t... 6 more
";
    let result = view(java, Format::Trace, &Policy::default());
    let body = body(&result, java);
    assert_eq!(
        body,
        java.replace(
            "\tat java.base/java.lang.reflect.Method.invoke(Method.java:580)
\tat java.base/java.util.stream.ReferencePipeline$3$1.accept(ReferencePipeline.java:197)
\tat java.base/java.util.ArrayList$ArrayListSpliterator.forEachRemaining(ArrayList.java:1708)
",
            "\t[nikyu: 3 library frames omitted]\n"
        )
    );
    let dotnet =
        "Unhandled exception. System.InvalidOperationException: Sequence contains no elements
   at System.Linq.ThrowHelper.ThrowNoElementsException()
   at System.Linq.Enumerable.First[TSource](IEnumerable`1 source)
   at System.Linq.Enumerable.Single[TSource](IEnumerable`1 source)
   at Orders.Billing.Total(Order order) in C:\\Users\\user\\project\\Billing.cs:line 14
   at Orders.Program.Main(String[] args) in C:\\Users\\user\\project\\Program.cs:line 9
";
    let result = view(dotnet, Format::Trace, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, dotnet);
}

#[test]
fn repeated_frames_collapse_and_protected_frames_end_a_run() {
    let frame = "    at recurse (C:\\Users\\user\\project\\deep.js:2:10)\n";
    let input = format!(
        "RangeError: Maximum call stack size exceeded\n{}    at main (C:\\Users\\user\\project\\deep.js:5:3)\n",
        frame.repeat(10)
    );
    let result = view(&input, Format::Trace, &Policy::default());
    assert_eq!(
        body(&result, &input),
        format!(
            "RangeError: Maximum call stack size exceeded\n{frame}[nikyu: previous line repeated 9 more times]\n    at main (C:\\Users\\user\\project\\deep.js:5:3)\n"
        )
    );
    let input = fixture("node-json-parse.stderr.txt");
    let policy = Policy {
        keep: vec!["Module.load".into()],
        ..Policy::default()
    };
    let result = view(&input, Format::Trace, &policy);
    assert!(!result.report.changed, "{}", result.content);
    assert_eq!(result.content, input);
}

#[test]
fn program_output_with_a_stack_trace_is_recognized_and_plain_errors_are_not() {
    for name in [
        "python-requests-timeout.stderr.txt",
        "node-json-parse.stderr.txt",
        "rust-panic-backtrace.stderr.txt",
    ] {
        assert!(nikyu_core::looks_like_trace(&fixture(name)), "{name}");
    }
    for text in [
        "thread 'main' panicked at src/main.rs:2:5:\nboom\n",
        "stack backtrace:\n   0: std::panicking::begin_panic\n",
        "building\nTraceback (most recent call last):\n  File \"app.py\", line 3, in <module>\n    main()\nValueError: x\n",
        "Exception in thread \"main\" java.lang.IllegalStateException: x\n\tat app.Main.run(Main.java:10)\n\tat app.Main.main(Main.java:5)\n\tat java.base/java.lang.Thread.run(Thread.java:1)\n",
        "Unhandled exception. System.InvalidOperationException: x\n   at App.Program.Run() in C:\\src\\Program.cs:line 12\n   at App.Program.Main() in C:\\src\\Program.cs:line 8\n   at App.Start()\n",
    ] {
        assert!(nikyu_core::looks_like_trace(text), "{text}");
    }
    for text in [
        "",
        "error: could not open file\n",
        "Traceback (most recent call last):\n",
        "Traceback (most recent call last): not a header\n  File \"x\", line 1, in y\n",
        "  at start\n  at stop\n",
        "Error: x\n    at a (f.js:1:1)\n    at b (f.js:2:1)\nnext\n    at c (f.js:3:1)\n",
        "the thread 'main' panicked at the door\n",
        "tests/a.py::test_a PASSED\ntests/a.py::test_b PASSED\n",
    ] {
        assert!(!nikyu_core::looks_like_trace(text), "{text}");
    }
}

#[test]
fn node_modules_and_internal_frames_collapse_but_the_error_and_the_user_frame_stay() {
    let input = fixture("node-express-handler.stderr.txt");
    let result = view(&input, Format::Trace, &Policy::default());
    let body = body(&result, &input);
    let lines: Vec<&str> = body.lines().collect();
    for kept in [
        "Error: Route.get() requires a callback function but got a [object String]",
        "    at Object.<anonymous> (C:\\Users\\user\\project\\app.js:3:5)",
        "    [nikyu: 5 library frames omitted]",
        "    at node:internal/main/run_main_module:33:47",
        "Node.js v26.2.0",
    ] {
        assert!(lines.contains(&kept), "{kept}");
    }
    assert_eq!(result.report.omitted_lines, 5);
    assert_only_original_lines(&body, &input);
}

#[test]
fn a_standard_library_traceback_keeps_both_exceptions_and_the_user_frame() {
    let input = fixture("python-urlopen-timeout.stderr.txt");
    let result = view(&input, Format::Trace, &Policy::default());
    let body = body(&result, &input);
    let lines: Vec<&str> = body.lines().collect();
    for kept in [
        "TimeoutError: timed out",
        "During handling of the above exception, another exception occurred:",
        "  File \"C:\\Users\\user\\project\\urlopen.py\", line 2, in <module>",
        "    urllib.request.urlopen('http://127.0.0.1:1/', timeout=2)",
        "urllib.error.URLError: <urlopen error timed out>",
    ] {
        assert!(lines.contains(&kept), "{kept}");
    }
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.contains("library frames omitted"))
            .count(),
        2
    );
    assert!(!lines.iter().any(|l| is_caret_line(l)));
    assert!(
        result.report.emitted_tokens * 2 < result.report.original_tokens,
        "{} of {}",
        result.report.emitted_tokens,
        result.report.original_tokens
    );
    assert_only_original_lines(&body, &input);
}

#[test]
fn a_short_trace_that_cannot_pay_for_the_recovery_marker_stays_unchanged() {
    // Three library frames are below the run length, and a handful of caret lines is
    // cheaper than the marker that would announce their removal.
    let input = "Traceback (most recent call last):\n  File \"C:\\Users\\user\\project\\app.py\", line 9, in <module>\n    main()\n    ~~~~^^\n  File \"C:\\Users\\user\\project\\app.py\", line 5, in main\n    return 1 / 0\n           ~~^~~\nZeroDivisionError: division by zero\n";
    let result = view(input, Format::Trace, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, input);
}
