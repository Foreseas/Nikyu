# pytest fixtures

Real, unedited stdout of pytest 9.1.1 with pytest-xdist 3.8.0 on Linux (Python 3.13.5) with `--color=no -p no:cacheprovider` and `PYTHONUTF8=1`, captured on 2026-10-09, as `nikyu run` sees it. stderr was empty in every run. They feed the pytest preservation contracts in `../../contracts.rs`, a CLI test, and the `pytest_xdist_failure` case of the synthetic benchmark. The `[gwN]` worker assignment and order depend on scheduling and differ between runs.

The throwaway project has `tests/test_api.py` with 60 passing parametrized tests and `tests/test_orders.py` with 120 passing parametrized tests, one failing test that prints a customer reference and compares two 16-digit ids, one skipped test with a reason, one expected failure, and one passing test that emits a `DeprecationWarning` (184 tests: 1 failed, 181 passed, 1 skipped, 1 xfailed, 1 warning; exit 1):

- `orders-verbose.stdout.txt`: `python -m pytest -v -p no:xdist` (classic verbose lines `<node id> PASSED [ n%]`).
- `orders-xdist-verbose.stdout.txt`: `python -m pytest -v -n 4`. xdist prints a start line for every test (the node id followed by one space) and later a result line `[gwN] [ n%] PASSED <node id> `.
- `orders-xdist-quiet.stdout.txt`: `python -m pytest -n 4` (dot progress lines without a file name).

The `inventory-*` fixtures were captured the same way on 2026-10-25 with pytest 9.1.1, pytest-xdist 3.8.0, and pytest-rerunfailures 16.7. stderr was empty. They feed only the preservation contracts. The throwaway project has `tests/test_api.py` with 40 passing parametrized tests, `tests/test_sync.py` with five passing parametrized tests and `test_inventory_sync`, which raises `TimeoutError` on its first attempt and passes on its rerun, and `tests/test_worker.py` with `test_ledger_totals` (passes) and `test_ledger_export`, which kills its worker with `os._exit(1)`:

- `inventory-rerun-verbose.stdout.txt`: `python -m pytest -v -p no:xdist --reruns 1 tests/test_api.py tests/test_sync.py` (46 passed, 1 rerun; exit 0). The flaky test prints `<node id> RERUN [ n%]` and then `<node id> PASSED [ n%]`.
- `inventory-rerun-xdist-verbose.stdout.txt`: `python -m pytest -v -n 4 --reruns 1 tests/test_api.py tests/test_sync.py` (46 passed, 1 rerun; exit 0). The flaky test prints a start line, `[gwN] [ n%] RERUN <node id> `, a second start line, and `[gwN] [ n%] PASSED <node id> `.
- `inventory-crash-xdist-verbose.stdout.txt`: `python -m pytest -v -n 4 tests/test_api.py tests/test_worker.py` (1 failed, 41 passed; exit 1). xdist reports `[gwN] node down: Not properly terminated`, a FAILED result for the running test, `replacing crashed worker gwN`, and `worker 'gwN' crashed while running '<node id>'` in the failure section.
