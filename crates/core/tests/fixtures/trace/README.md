# Stack trace fixtures

Real stderr of crashing programs on Windows, captured on 2026-12-12. User paths were replaced with neutral ones (`C:\Users\user\project`, `C:\Users\user\AppData\...`); the Rust program and its source file were renamed to `orders` and `src\main.rs`. They feed the contracts in `../../traces.rs` and the CLI recovery test.

- `python-requests-timeout.stderr.txt`: Python 3.14.5 with requests 2.34.2 and urllib3 2.7.0, a GET to a closed port with a 2 s timeout: three chained tracebacks through urllib3, `http.client` and requests, with caret lines.
- `node-json-parse.stderr.txt`: Node.js 26.2.0, `JSON.parse` of an invalid config file in a CommonJS script.
- `rust-panic-backtrace.stderr.txt`: an index-out-of-bounds panic with `RUST_BACKTRACE=1` (Rust 1.98.1, x86_64-pc-windows-gnullvm).
- `node-express-handler.stderr.txt`: Node.js 26.2.0, express 4.21.2: `app.get('/', 'not a function')` in a CommonJS script. Two `node_modules` frames, one user frame and seven `node:internal` frames. Line breaks normalized to LF.
- `python-urlopen-timeout.stderr.txt`: Python 3.14.5, `urllib.request.urlopen` on a closed port with a 2 s timeout: a chained traceback through the standard library only (`urllib`, `http.client`, `socket`), with caret lines. Line breaks normalized to LF.
