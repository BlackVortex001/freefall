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


def test_an_old_log_is_still_read_by_the_clock_of_the_computer():
    found = measure_log.measure(LOG.splitlines())
    assert found["input to display"] == [40]
    # To the end of the first act, not to its start.
    assert found["typed: first act"] == [1600]
    assert found["task"] == [4000, 2000, 3000] and found.failed == 1
    assert found["button to stop"] == [12] and found["picture age"] == [640]
    shown = measure_log.table(found)
    assert "estimates" in shown and "tasks not done: 1" in shown and "secret" not in shown


def log(*lines):
    """(seconds since the start, line), on a computer whose clock goes back an hour at 5 s."""
    return [f"2026-12-24 {10 - (t >= 5):02}:00:{t % 60:06.3f} +{t:.3f} {line}" for t, line in lines]


def test_a_clock_set_back_and_two_tasks_at_once_do_not_mix_the_times():
    found = measure_log.measure(
        log(
            (0, "app: Freefall 0.4.1 started: openai:gpt-6.1-terra, Drive, private off, language fr"),
            (1, "person: asks: (9 characters)"),
            (1.02, "app: shown in 20 ms"),
            (1.1, "task: active #1: (9 characters)"),
            (2, "step: c_1 wait (3 characters)"),
            (2.5, "step: c_1 done"),
            (3, "step: c_2 open (4 characters)"),
            (4, "step: c_2 bad_command: (4 characters)"),
            (4.1, "step: c_3 open (4 characters)"),
            (6, "step: c_3 done"),
            (7, "person: asks: (5 characters)"),
            (7.1, "task: queued #1: (9 characters)"),
            (7.2, "task: active #2: (5 characters)"),
            (8, "step: c_4 key win"),
            (8.5, "step: c_4 done"),
            (9, "task: done #1: (9 characters)"),
            (11, "task: stopped #2: (5 characters)"),
        )
    )
    assert not found.wall_clock and "estimates:" not in measure_log.table(found)
    assert found["input to display"] == [20]
    assert found["typed: first act"] == [5000, 1500]
    assert found["task"] == [8000, 4000] and found.failed == 1


def test_a_measure_without_its_end_is_counted_missing():
    found = measure_log.measure(
        log(
            (1, "person: asks: (9 characters)"),
            (1.1, "task: active #1: (9 characters)"),
            (2, "brain: live: the model hears speech"),
            (2.25, "app: status: On hold"),
            (3, "person: stops"),
            (3.05, "app: idle"),
            (4, "app: input blocked 30 ms after Esc"),
            (5, "person: stops"),
            (0, "app: Freefall 0.4.1 started: openai:gpt-6.1-terra, Drive, private off, language fr"),
        )
    )
    assert found["typed: first act"] == [] and found.missing["typed: first act"] == 1
    assert found["heard to hold"] == [250]
    assert found["speech start to heard"] == [] and found.missing["speech start to heard"] == 1
    assert found["button to stop"] == [50] and found.missing["button to stop"] == 1
    assert found["Esc twice to stop"] == [30]
    assert found["task"] == [2050] and found.failed == 1  # the person stopped it


COSTS = (
    (1, "brain: cost: planning openai: 1000 in, 10 out, $0.010000 estimated"),
    (2, "brain: cost: planning openai: 2000 in, 10 out, $0.020000 estimated"),
    (3, "task: stopped #1: (5 characters)"),
    (4, "brain: cost: transcription openai: 3.2 s, $0.000240 estimated"),
    (5, "brain: cost: live openai: 21000 tokens, $0.090000 estimated"),
)


def test_a_failure_is_paid_by_the_successes_seen():
    found = measure_log.measure(log(*COSTS))
    assert found.costs == {
        ("planning", "openai"): [0.01, 0.02],
        ("transcription", "openai"): [0.00024],
        ("live", "openai"): [0.09],
    }
    assert "failures included: $0.0601" in measure_log.table(found, 2)
    assert "failures included: unavailable: no success" in measure_log.table(found, 0)
    assert "failures included: unavailable: give" in measure_log.table(found)
    found = measure_log.measure(log(*COSTS, (6, "brain: cost: verification openai: tokens unknown, price unknown")))
    shown = measure_log.table(found, 2)
    assert "(1 unknown)" in shown and "failures included: unavailable: some costs" in shown


def test_a_live_session_cut_before_its_cost_is_unknown():
    on, cost = "app: Live is on", COSTS[-1][1]
    assert None not in measure_log.measure(log((1, on), (2, cost))).costs[("live", "openai")]
    assert measure_log.measure(log((1, on), (2, cost), (3, on))).costs[("live", "unknown")] == [None]


def test_median_p95_and_count_of_a_known_series():
    found = measure_log.measure(log(*((i, f"app: shown in {i} ms") for i in range(1, 21))))
    row = next(r for r in measure_log.table(found).splitlines() if r.startswith("input to display"))
    assert row.split() == ["input", "to", "display", "10", "ms", "19", "ms", "20", "0"]
