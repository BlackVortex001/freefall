"""Times from Freefall's Windows log: median, 95th percentile, count, failures.

    python clients/scripts/measure_log.py freefall.log [other.log ...]

One table per log, so that two versions tried on the same PC can be compared.
Only times and outcomes are printed, never what was asked.
"""

import re
import statistics
import sys
from datetime import datetime

LINE = re.compile(r"(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3}) (\w+): (.*)")
SPEECH = re.compile(r"live: end of speech, ([\d.]+) s after")
PICTURE = re.compile(r"on a picture (\d+) ms old")
ENDS = ("done", "stopped")


def measure(lines) -> dict[str, list[float]]:
    """Milliseconds by measure; "failed" holds one entry per task not done."""
    out = {
        k: []
        for k in (
            "shown",
            "typed: first step",
            "held: first step",
            "spoken: first step",
            "task",
            "stop",
            "picture age",
            "failed",
        )
    }
    asked = shown = spoken = stop = None
    first = ""
    stepped = False
    for line in lines:
        if not (m := LINE.match(line)):
            continue
        t, who, what = datetime.fromisoformat(m[1]).timestamp() * 1000, m[2], m[3]
        if who == "person":
            if what.startswith("asks: "):
                asked, shown, stepped, spoken, first = t, t, False, None, "typed: first step"
            elif what == "let go of the talk keys":
                asked, shown, stepped, spoken, first = t, t, False, None, "held: first step"
            elif what == "stops":
                stop = t
        elif who == "brain":
            if s := SPEECH.search(what):
                spoken = t - float(s[1]) * 1000
            if p := PICTURE.search(what):
                out["picture age"].append(float(p[1]))
        elif who == "app":
            if shown is not None and what.startswith("status: "):
                out["shown"].append(t - shown)
                shown = None
            if stop is not None and what in ("idle", "status: Stopped"):
                out["stop"].append(t - stop)
                stop = None
        elif who == "step":
            if spoken is not None:
                out["spoken: first step"].append(t - spoken)
                spoken = None
            elif asked is not None and not stepped:
                out[first].append(t - asked)
            stepped = True
        elif who == "task" and what.startswith(ENDS) and asked is not None:
            out["task"].append(t - asked)
            if not what.startswith("done"):
                out["failed"].append(t - asked)
            asked = None
    return out


def table(found: dict[str, list[float]]) -> str:
    rows = [f"{'':20} {'median':>9} {'p95':>9} {'count':>6}"]
    for name, ms in found.items():
        if name == "failed":
            continue
        if not ms:
            rows.append(f"{name:20} {'-':>9} {'-':>9} {0:>6}")
            continue
        p95 = sorted(ms)[max(0, -(-len(ms) * 95 // 100) - 1)]
        rows.append(f"{name:20} {statistics.median(ms):6.0f} ms {p95:6.0f} ms {len(ms):>6}")
    return "\n".join([*rows, f"tasks not done: {len(found['failed'])} of {len(found['task'])}"])


if __name__ == "__main__":
    for path in sys.argv[1:]:
        with open(path, encoding="utf-8", errors="replace") as f:
            print(f"{path}\n{table(measure(f))}\n")
