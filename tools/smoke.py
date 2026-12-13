"""Optional real-pytest smoke check. Uses only stdlib plus an installed pytest.

python tools/smoke.py --binary target/release/nikyu.exe
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve()
    root = Path(__file__).resolve().parent.parent
    env = dict(os.environ, PYTEST_DISABLE_PLUGIN_AUTOLOAD="1", PYTHONUTF8="1")
    with tempfile.TemporaryDirectory(prefix="nikyu-smoke-") as directory:
        base = [str(binary), "--store", directory, "--session", "real-pytest"]
        result = subprocess.run(
            [*base, "run", "--", sys.executable, "-m", "pytest", "examples/pytest_demo.py", "-v", "--color=no", "-p", "no:cacheprovider"],
            cwd=root, env=env, capture_output=True, timeout=30,
        )
        text = result.stdout.decode("utf-8")
        assert result.returncode == 1, (result.returncode, result.stderr)
        assert "9007199254740993" in text and "9007199254740994" in text
        assert "100 passed" in text and "1 failed" in text
        match = re.search(r"original=([a-f0-9]{32})", text)
        assert match is not None, text
        recovered = subprocess.run([*base, "read", match[1]], cwd=root, env=env, capture_output=True, check=True, timeout=10)
        assert b"test_valid_customer[99] PASSED" in recovered.stdout
        stats = subprocess.run([*base, "stats", "--json"], cwd=root, env=env, capture_output=True, check=True, timeout=10)
        totals = json.loads(stats.stdout)["by_encoding"]["Cl100kBase/exact-text-encoding"]
        print(json.dumps({
            "suite": "real-pytest-smoke", "exit_code": result.returncode,
            "passed_tests": 100, "failed_tests": 1,
            "critical_values_preserved": True, "original_recovered": True,
            "original_tokens": totals["original_tokens"], "emitted_tokens": totals["emitted_tokens"],
            "reduction_percent": 100 * totals["saved_tokens"] / totals["original_tokens"],
            "scope": "one local pytest output; not a model-quality or API-cost evaluation",
        }, indent=2))


if __name__ == "__main__":
    main()
