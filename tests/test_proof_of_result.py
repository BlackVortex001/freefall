"""A task is announced as done only when the screen shows it (spec 0.4, V1, V2, V4)."""

import asyncio
import json

import pytest

import freefall.server.session as session_mod
import test_steer as steer
from freefall.decide.base import Answer
from freefall.decide.local import LocalDecider

NO, UNSURE, YES = 0.05, 0.5, 0.95


class Eyes:
    """Stands for the model that looks at the screen."""

    name = "structured:test"

    def __init__(self, *looks):
        self.looks, self.seen, self.questions = list(looks), [], []

    async def decide(self, questions, *, text="", images=(), state=None):
        self.seen.append(images[0].seq)
        self.questions.append([q.instructions for q in questions])
        look = self.looks[min(len(self.seen), len(self.looks)) - 1]
        if isinstance(look, Exception):
            raise look
        look = look if isinstance(look, list) else [look] * len(questions)
        return [Answer(q.name, q.kind, probability=p) for q, p in zip(questions, look, strict=True)]


def rig_with(monkeypatch, turns, eyes):
    """A Windows session with no named checker, as the app starts it."""
    rig = steer.Rig(monkeypatch, turns, mode="background")
    rig.specs = []

    def get(spec, cfg=None):
        if spec == "local":
            return LocalDecider()
        rig.specs.append(spec)
        if eyes is None:
            raise ValueError("no such checker")
        return eyes

    monkeypatch.setattr(session_mod, "get_decider", get)
    rig.s.cfg.decider = "local"
    return rig


def run(rig, frames=True):
    async def scenario():
        await rig.send("input.text.append", text="fill the sheet")
        if frames:
            rig.task = await rig.finish()
        else:
            async with asyncio.timeout(12):
                await rig.s.job
            rig.task = rig.s.tasks.list()[-1]
        rig.end = rig.s.describe(rig.task)

    steer.play(rig, scenario)
    return rig.end


EXPECT = 'note "expect: A1 to A3 show 10, 20, 30"\nnote "expect: A4 shows the sum 60"\n'


def test_done_only_when_each_expected_result_is_seen(monkeypatch):
    eyes = Eyes(YES)
    rig = rig_with(monkeypatch, [EXPECT + 'click 12 20\ndone "the sum is there"\n'], eyes)
    end = run(rig)
    assert end["state"] == "done" and not rig.errors
    assert rig.specs == ["structured:openai"], "the planner's own model looks: no other company"
    asked = " ".join(eyes.questions[0])
    assert "A1 to A3 show 10, 20, 30" in asked and "A4 shows the sum 60" in asked


def test_a_missing_formula_is_a_partial_result_after_one_more_try(monkeypatch):
    done = 'click 12 20\ndone "the sum is there"\n'
    rig = rig_with(monkeypatch, [EXPECT + done, 'click 30 40\ndone "the sum is there"\n'], Eyes([NO, YES, NO]))
    end = run(rig)
    assert end["state"] == "stopped" and len(rig.prompts) == 2
    assert rig.errors[-1]["code"] == "partial"
    note = end["notes"][-1]
    assert note.startswith("Partly done: A1 to A3 show 10, 20, 30") and "A4 shows the sum 60" in note


def test_an_unclear_result_is_said_and_never_repeated(monkeypatch, capsys):
    rig = rig_with(monkeypatch, [EXPECT + 'click 12 20\ndone "the numbers are in"\n'], Eyes([YES, YES, UNSURE]))
    end = run(rig)
    assert end["state"] == "stopped" and len(rig.prompts) == 1 and rig.errors[-1]["code"] == "unverified"
    assert end["notes"][-1].startswith("Not verified: the numbers are in") and "A4 shows the sum 60" in end["notes"][-1]
    # What was looked for can quote typed text: the log and the error leave it out.
    assert "the numbers are in" not in capsys.readouterr().err + rig.errors[-1]["message"]


@pytest.mark.parametrize("eyes", [None, Eyes(RuntimeError("503"))], ids=["none", "unavailable"])
def test_without_a_working_checker_nothing_is_announced_as_done(monkeypatch, eyes):
    rig = rig_with(monkeypatch, ['click 12 20\ndone "clicked"\n'], eyes)
    end = run(rig)
    assert end["state"] == "stopped" and len(rig.prompts) == 1 and rig.errors[-1]["code"] == "unverified"


def test_a_late_page_is_looked_at_once_more(monkeypatch):
    eyes = Eyes(NO, YES)
    rig = rig_with(monkeypatch, ['click 12 20\ndone "the results show"\n'], eyes)
    assert run(rig)["state"] == "done"
    assert len(rig.prompts) == 1 and eyes.seen[0] < eyes.seen[1]


def test_an_old_picture_proves_nothing(monkeypatch):
    eyes = Eyes(YES)
    rig = rig_with(monkeypatch, ['click 12 20\ndone "clicked"\n'], eyes)

    async def ack(c):
        await rig.send("computer.command.results", results=[dict(cmd_id=c["cmd_id"], at=1, ok=True, error="")])
        return True  # and no picture after it

    rig.on_command = ack
    end = run(rig, frames=False)
    assert end["state"] == "stopped" and not eyes.seen and rig.errors[-1]["code"] == "unverified"
    assert len(rig.prompts) == 1


def test_the_same_text_is_not_typed_again_blindly(monkeypatch):
    turns = [
        'click 12 20\ntype "dido songs"\ndone "searched"\n',
        'type "dido songs"\ndone "searched"\n',
        'done "searched"\n',
    ]
    rig = rig_with(monkeypatch, turns, Eyes(NO, NO, YES))
    run(rig)
    assert [c for c in rig.commands if c.startswith("type")] == ['type "dido songs"']


def test_a_simulation_asks_no_checker(monkeypatch):
    eyes = Eyes(NO)
    rig = rig_with(monkeypatch, ['click 12 20\ndone "would click"\n'], eyes)
    rig.mode = "dry-run"
    assert run(rig)["state"] == "done" and not eyes.seen


def test_a_stopped_task_says_what_it_did_last(monkeypatch):
    rig = rig_with(monkeypatch, ['type "secret words"\nwait 5s\ndone "typed"\n'], Eyes(YES))

    async def scenario():
        await rig.send("input.text.append", text="write it")
        async with asyncio.timeout(5):
            while not rig.commands:
                await asyncio.sleep(0.02)
        await asyncio.sleep(0.2)
        await rig.s.stop()
        rig.end = rig.s.describe(rig.s.tasks.list()[-1])

    steer.play(rig, scenario)
    assert rig.end["state"] == "stopped" and rig.end["notes"][-1] == "Stopped. Last step sent: typed text"
    assert "secret words" not in json.dumps(rig.end["notes"])
