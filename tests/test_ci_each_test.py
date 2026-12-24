"""scripts/ci/each_test.py: no MSI after an empty, skipped or failed suite."""

import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).parents[1] / "scripts" / "ci" / "each_test.py"
# Stands for the Rust test binary: argv is the list or one test, after "--".
FAKE = """
import sys
tests = {tests!r}
if "--list" in sys.argv:
    print("".join(t + ": test\\n" for t in tests))
else:
    code, out = tests[sys.argv[sys.argv.index("--exact") + 1]]
    print(out)
    sys.exit(code)
"""
OK = (0, "test result: ok. 1 passed; 0 failed; 0 ignored")


@pytest.mark.parametrize(
    "tests, code, summary",
    [
        ({"a": OK, "b": OK}, 0, "2 of 2 passed"),
        ({}, 1, "no test listed"),
        ({"a": OK, "b": (1, "test result: FAILED. 0 passed; 1 failed")}, 1, "1 of 2 passed, not b"),
        ({"a": (0, "test result: ok. 0 passed; 0 failed; 1 ignored")}, 1, "0 of 1 passed, not a"),
        ({"a": (0, "skipped: no desktop\n" + OK[1])}, 1, "0 of 1 passed, not a"),
    ],
)
def test_only_a_full_success_passes(tmp_path, tests, code, summary):
    fake = tmp_path / "fake.py"
    fake.write_text(FAKE.format(tests=tests))
    p = subprocess.run([sys.executable, SCRIPT, sys.executable, fake], capture_output=True, text=True)
    assert (p.returncode, p.stdout.splitlines()[-1]) == (code, summary)
