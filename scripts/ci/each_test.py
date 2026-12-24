"""Run every test of a Rust test binary, each in its own process.

    python scripts/ci/each_test.py cargo test ... --test e2e_windows

Fails when there is no test, or when one fails, is ignored or skips itself
("skipped: ..."). The last line sums up, for the report of the build.
"""

import subprocess
import sys


def run(command: list[str]) -> tuple[bool, str]:
    def cargo(*args: str):
        p = subprocess.run(
            [*command, "--", *args],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            encoding="utf-8",
            errors="replace",
        )
        print(p.stdout, flush=True)
        return p.returncode, p.stdout

    code, listed = cargo("--list", "--format", "terse")
    tests = [t.removesuffix(": test") for t in listed.splitlines() if t.endswith(": test")]
    if code or not tests:
        return False, "no test listed"
    bad = []
    for test in tests:
        code, out = cargo("--exact", test, "--test-threads=1", "--nocapture")
        if code or "test result: ok. 1 passed" not in out or "skipped:" in out:
            bad.append(test)
    return not bad, f"{len(tests) - len(bad)} of {len(tests)} passed" + "".join(f", not {t}" for t in bad)


if __name__ == "__main__":
    sys.stdout.reconfigure(errors="replace")  # a runner's console can be cp1252
    ok, summary = run(sys.argv[1:])
    print(summary)
    sys.exit(not ok)
