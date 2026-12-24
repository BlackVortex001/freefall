"""Times and costs from Freefall's Windows log.

    python clients/scripts/measure_log.py [--successes N] freefall.log [other.log ...]

One table per log, so that two versions tried on the same PC can be compared.
Only times, costs and outcomes are printed, never what was asked.

Times come from the seconds each line carries since the app started. A log
without them (0.3.65 and before) is read by the clock of the computer, which
can be set meanwhile: the report calls those times estimates.

`--successes` is how many tasks somebody saw succeed, not what the app says of
itself. Without it there is no cost per success.
"""

import argparse
import re
import statistics
from datetime import datetime

LINE = re.compile(r"(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3})(?: \+(\d+\.\d+))? (\w+): (.*)")
SPEECH = re.compile(r"live: end of speech, ([\d.]+) s after")
PICTURE = re.compile(r"on a picture (\d+) ms old")
SHOWN = re.compile(r"shown in (\d+) ms$")
BLOCKED = re.compile(r"input blocked (\d+) ms after Esc$")
TASK = re.compile(r"(\w+)(?: #(\d+))?(?::|$)")
STEP = re.compile(r"(\S+) (\w+)")
COST = re.compile(r"cost: (\w+) (\S+): .*?(?:\$([\d.]+) estimated|unknown)$")
# Steps that do nothing for the person yet.
IDLE_STEPS = ("wait", "move", "mouse_move", "say", "note", "look", "point")
TIMES = (
    "input to display",
    "typed: first act",
    "held: first act",
    "spoken: first act",
    "button to stop",
    "Esc twice to stop",
    "speech start to heard",
    "heard to hold",
    "picture age",
    "task",
)


class Log(dict):
    """Milliseconds by measure. `failed`: how many tasks ended otherwise than
    done. `missing`: measures begun whose end never came or is ambiguous.
    `costs`: dollars by (kind, provider), None for each call of unknown cost."""

    def __init__(self):
        super().__init__({name: [] for name in TIMES})
        self.missing = dict.fromkeys(TIMES, 0)
        self.failed = 0
        self.costs: dict[tuple[str, str], list[float | None]] = {}
        self.wall_clock = False


class Task:
    """`kind`: the measure its first act ends, None when nobody saw it asked."""

    def __init__(self, since: float, kind: str | None):
        self.since, self.kind = since, kind
        self.active = True


def measure(lines) -> Log:
    out = Log()
    asked: list[Task] = []  # not taken by the brain yet
    tasks: dict[str, Task] = {}  # begun, not ended
    verbs: dict[str, str] = {}
    marks: dict[str, float] = {}  # begun: measure -> when

    def begin(name, t):
        out.missing[name] += name in marks
        marks[name] = t

    def end(name, t):
        if name in marks:
            out[name].append(t - marks.pop(name))

    def unpaid():
        """A Live session that ended before it could say its cost."""
        if marks.pop("live cost", None) is not None:
            out.costs.setdefault(("live", "unknown"), []).append(None)

    def first(task, t=None):
        """Its first act at `t`; None when there is none, or it is another's."""
        if task.kind and t is not None:
            out[task.kind].append(t - task.since)
        elif task.kind:
            out.missing[task.kind] += 1
        task.kind = None

    def finish(task, t, done):
        out["task"].append(t - task.since)
        out.failed += not done
        first(task)

    def lose():
        """The app stopped or its session ended: nothing open can end now."""
        unpaid()
        for name in marks:
            out.missing[name] += 1
        for task in [*asked, *tasks.values()]:
            out.missing["task"] += 1
            first(task)
        for open_ in (marks, asked, tasks, verbs):
            open_.clear()

    def act(t):
        end("spoken: first act", t)
        running = [k for k in tasks.values() if k.active] or asked
        for task in running:
            first(task, t if len(running) == 1 else None)

    def stopped(t):
        """By the person: the brain is not there any more to say so."""
        end("button to stop", t)
        for task in tasks.values():
            finish(task, t, False)
        tasks.clear()

    for line in lines:
        if not (m := LINE.match(line)):
            continue
        who, what = m[3], m[4]
        out.wall_clock |= m[2] is None
        t = float(m[2]) * 1000 if m[2] else datetime.fromisoformat(m[1]).timestamp() * 1000
        if who == "person":
            if what.startswith("asks: ") or what == "let go of the talk keys":
                asked.append(Task(t, "typed: first act" if what.startswith("asks") else "held: first act"))
                if m[2] is None:
                    begin("input to display", t)
            elif what == "stops":
                begin("button to stop", t)
        elif who == "brain":
            if what == "live: the model hears speech":
                out.missing["speech start to heard"] += 1  # the log has no sound to tell its start
                if any(k.active for k in tasks.values()):
                    marks["heard to hold"] = t
            elif s := SPEECH.search(what):
                marks.pop("heard to hold", None)  # nothing was running any more
                begin("spoken: first act", t - float(s[1]) * 1000)
            elif p := PICTURE.search(what):
                out["picture age"].append(float(p[1]))
            elif c := COST.match(what):
                if c[1] == "live":
                    marks.pop("live cost", None)
                out.costs.setdefault((c[1], c[2]), []).append(float(c[3]) if c[3] else None)
        elif who == "app":
            if what.startswith("Freefall ") and " started: " in what:
                lose()
            elif what == "Live is on":
                unpaid()
                marks["live cost"] = t
            elif s := SHOWN.match(what):
                out["input to display"].append(float(s[1]))
            elif s := BLOCKED.match(what):
                out["Esc twice to stop"].append(float(s[1]))
            elif what.startswith("status: "):
                if what == "status: On hold":
                    end("heard to hold", t)
                if m[2] is None:
                    end("input to display", t)
            if what.startswith("halted") or what in ("idle", "status: Stopped") and "button to stop" in marks:
                stopped(t)
            if what == "idle":  # what is still waiting was a correction, or came to nothing
                for task in asked:
                    first(task)
                asked.clear()
        elif who == "step" and (s := STEP.match(what)):
            verb = verbs.pop(s[1], None)
            if s[2] == "done":
                if verb not in IDLE_STEPS:
                    act(t)
            elif verb is None:  # else it failed
                verbs[s[1]] = s[2]
        elif who == "task" and (s := TASK.match(what)):
            state, id = s[1], s[2] or ""
            if state in ("done", "stopped"):
                # A log of before may not say that it began.
                task = tasks.pop(id, None) or (asked.pop(0) if asked and not id else None)
                if task:
                    finish(task, t, state == "done")
            elif state == "active" and id not in tasks:
                # One request waits: it is this one. None: Live began it.
                tasks[id] = asked.pop() if len(asked) == 1 else Task(t, None)
                for task in asked:
                    first(task)
                asked.clear()
            elif id in tasks:
                tasks[id].active = state == "active"
    lose()
    return out


def table(found: Log, successes: int | None = None) -> str:
    rows = []
    if found.wall_clock:
        rows.append("estimates: this log only has the clock of the computer, which can be set meanwhile")
    rows.append(f"{'':22} {'median':>9} {'p95':>9} {'count':>6} {'missing':>8}")
    for name, ms in found.items():
        middle = p95 = "-"
        if ms:
            middle = f"{statistics.median(ms):.0f} ms"
            p95 = f"{sorted(ms)[max(0, -(-len(ms) * 95 // 100) - 1)]:.0f} ms"
        elif name == "speech start to heard":
            middle = "unavailable"
        rows.append(f"{name:22} {middle:>9} {p95:>9} {len(ms):>6} {found.missing[name]:>8}")
    rows += [f"tasks not done: {found.failed}", "", "cost, estimated at list prices, not a bill"]
    for (kind, provider), usd in sorted(found.costs.items()):
        unknown = usd.count(None)
        known = sum(u for u in usd if u is not None)
        rows.append(f"{kind + ' ' + provider:22} ${known:.4f} {len(usd):>6}" + f" ({unknown} unknown)" * bool(unknown))
    calls = [u for usd in found.costs.values() for u in usd]
    if not calls:
        ratio = "unavailable: this log has no costs"
    elif None in calls:
        ratio = "unavailable: some costs are unknown"
    elif not successes:
        ratio = "unavailable: no success was observed" if successes == 0 else "unavailable: give --successes"
    else:
        ratio = f"${sum(calls) / successes:.4f}"
    if calls:
        rows.append(f"{'total':22} ${sum(u or 0 for u in calls):.4f} {len(calls):>6}")
    rows.append(f"per success, failures included: {ratio}")
    rows.append("the cap of Live covers its voice and transcription, not planning, pointing or verification")
    return "\n".join(rows)


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    args.add_argument("--successes", type=int, help="tasks somebody saw succeed (one log only)")
    args.add_argument("logs", nargs="+")
    args = args.parse_args()
    if args.successes is not None and len(args.logs) > 1:
        raise SystemExit("--successes goes with one log")
    for path in args.logs:
        with open(path, encoding="utf-8", errors="replace") as f:
            print(f"{path}\n{table(measure(f), args.successes)}\n")
