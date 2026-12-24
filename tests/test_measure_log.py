"""clients/scripts/measure_log.py reads the times of the Windows app's log."""

import importlib.util
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "measure_log", Path(__file__).parents[1] / "clients" / "scripts" / "measure_log.py"
)
measure_log = importlib.util.module_from_spec(spec)
spec.loader.exec_module(measure_log)

LOG = """\
2026-12-24 10:00:00.000 person: asks: my secret
2026-12-24 10:00:00.040 app: status: Thinking
2026-12-24 10:00:01.500 step: c1 key win
2026-12-24 10:00:01.600 step: c1 done
2026-12-24 10:00:04.000 task: done: my secret
2026-12-24 10:01:00.000 person: asks: another
    a second line of it
2026-12-24 10:01:02.000 task: stopped: another
2026-12-24 10:02:00.500 brain: live: end of speech, 0.5 s after the last loud sound
2026-12-24 10:02:01.000 step: c2 open calc
2026-12-24 10:02:01.100 brain: live: act: ok in 90 ms, on a picture 640 ms old
2026-12-24 10:02:30.000 person: let go of the talk keys
2026-12-24 10:02:32.000 step: c3 key win
2026-12-24 10:02:33.000 task: done: spoken with the keys held
2026-12-24 10:03:00.000 person: stops
2026-12-24 10:03:00.012 app: idle
"""


def test_times_and_failures_come_from_the_log_without_what_was_asked():
    found = measure_log.measure(LOG.splitlines())
    assert found["shown"] == [40]
    assert found["typed: first step"] == [1500]
    assert found["spoken: first step"] == [1000] and found["held: first step"] == [2000]
    assert found["task"] == [4000, 2000, 3000] and found["failed"] == [2000]
    assert found["stop"] == [12] and found["picture age"] == [640]
    shown = measure_log.table(found)
    assert "tasks not done: 1 of 3" in shown and "secret" not in shown
