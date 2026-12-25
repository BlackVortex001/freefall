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


SHOWN = 'note "expect: the results show"\n'
EXPECT = 'note "expect: A1 to A3 show 10, 20, 30"\nnote "expect: A4 shows the sum 60"\n'


def test_a_done_that_names_no_result_is_asked_for_them_then_refused(monkeypatch):
    done = 'done "the sum is there"\n'
    rig = rig_with(monkeypatch, ["click 12 20\n" + done, EXPECT + done], Eyes(YES))
    assert run(rig)["state"] == "done" and len(rig.prompts) == 2
    assert [c for c in rig.commands if not c.startswith("note")] == ["click 12 20"]
    eyes = Eyes(YES)
    rig = rig_with(monkeypatch, ["click 12 20\n" + done, done], eyes)
    end = run(rig)
    assert end["state"] == "stopped" and len(rig.prompts) == 2 and not eyes.seen
    assert end["notes"][-1] == "Not verified: the sum is there"


def test_a_message_after_an_act_is_no_success(monkeypatch):
    """Seen with 0.3.66: YouTube showed its results, no song played, "Done"."""
    act, told = SHOWN + "click 12 20\n", 'say "Chrome is not showing"\n'
    rig = rig_with(monkeypatch, [act, told, 'click 30 40\ndone "it plays"\n'], Eyes(YES))
    assert run(rig)["state"] == "done" and len(rig.prompts) == 3
    rig = rig_with(monkeypatch, [act, told, told], Eyes(YES))
    end = run(rig)
    assert (end["state"], end["notes"][-1]) == ("stopped", "Not verified: Chrome is not showing")


def test_a_question_waits_for_the_person_and_is_no_success(monkeypatch):
    rig = rig_with(monkeypatch, [SHOWN + "click 12 20\n", 'say "Which song?"\n'], Eyes(YES))
    end = run(rig)
    assert (end["state"], end["notes"][-1]) == ("stopped", "Waiting for you: Which song?")
    assert not rig.errors and len(rig.prompts) == 2
    # An answer or a refusal, with nothing done, ends the task and is no success either.
    rig = rig_with(monkeypatch, ['say "It is ten."\n'], Eyes(YES))
    end = run(rig)
    assert (end["state"], end["notes"][-1]) == ("stopped", "Answer: It is ten.") and not rig.errors


def test_a_result_too_many_is_never_taken_for_seen(monkeypatch):
    many = "".join(f'note "expect: cell {n}"\n' for n in range(6))
    rig = rig_with(monkeypatch, [many + 'click 12 20\ndone "all in"\n'], Eyes(YES))
    end = run(rig)
    assert end["state"] == "stopped" and "Could not be checked: cell 5" in end["notes"][-1]


@pytest.mark.parametrize("look, state", [(YES, "done"), (NO, "stopped")])
def test_a_line_run_without_a_model_is_looked_at_too(monkeypatch, look, state):
    eyes = Eyes(look)
    rig = rig_with(monkeypatch, [], eyes)

    async def scenario():
        await rig.send("input.text.append", text="press f5")
        rig.task = await rig.finish()
        rig.end = rig.s.describe(rig.task)

    steer.play(rig, scenario)
    assert rig.commands == ["press f5"] and eyes.seen and not rig.prompts
    assert rig.end["state"] == state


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
    rig = rig_with(monkeypatch, [SHOWN + 'click 12 20\ndone "clicked"\n'], eyes)
    end = run(rig)
    assert end["state"] == "stopped" and len(rig.prompts) == 1 and rig.errors[-1]["code"] == "unverified"


def test_a_late_page_is_looked_at_once_more(monkeypatch):
    eyes = Eyes(NO, YES)
    rig = rig_with(monkeypatch, [SHOWN + 'click 12 20\ndone "the results show"\n'], eyes)
    assert run(rig)["state"] == "done"
    assert len(rig.prompts) == 1 and eyes.seen[0] < eyes.seen[1]


def test_a_slow_model_gets_the_time_of_its_second_look(monkeypatch):
    """Seen with 0.3.68: looks of 2 to 5 s, the second one cut, "Not verified"."""

    class Slow(Eyes):
        async def decide(self, *a, **k):
            await asyncio.sleep(0.7)
            return await super().decide(*a, **k)

    monkeypatch.setattr("freefall.brain.loop.VERIFY_S", 1.0)
    rig = rig_with(monkeypatch, [SHOWN + 'click 12 20\ndone "the results show"\n'], Slow(UNSURE, YES))
    assert run(rig)["state"] == "done"


def test_an_old_picture_proves_nothing(monkeypatch):
    eyes = Eyes(YES)
    rig = rig_with(monkeypatch, [SHOWN + 'click 12 20\ndone "clicked"\n'], eyes)

    async def ack(c):
        await rig.send("computer.command.results", results=[dict(cmd_id=c["cmd_id"], at=1, ok=True, error="")])
        return True  # and no picture after it

    rig.on_command = ack
    end = run(rig, frames=False)
    assert end["state"] == "stopped" and not eyes.seen and rig.errors[-1]["code"] == "unverified"
    assert len(rig.prompts) == 1


def test_the_same_text_is_not_typed_again_blindly(monkeypatch):
    turns = [
        SHOWN + 'click 12 20\ntype "dido songs"\ndone "searched"\n',
        'type "dido songs"\ndone "searched"\n',
        'done "searched"\n',
    ]
    rig = rig_with(monkeypatch, turns, Eyes(NO, NO, YES))
    run(rig)
    assert [c for c in rig.commands if c.startswith("type")] == ['type "dido songs"']


class Sheet:
    """A spreadsheet client: it names the cell a text goes into, and refuses a
    text already typed unless the current cell is known to be another."""

    def __init__(self, rig, stuck=False, blind=False):
        self.rig, self.row, self.stuck, self.blind = rig, 1, stuck, blind
        self.cells, self.raw = {}, []
        rig.on_command = self.run

    async def run(self, c):
        line, ok, observed = c["line"], True, {"via": "hid-events"}
        self.raw.append(c)
        if line == "press down" and not self.stuck:
            self.row += 1
        elif line == "press up":
            self.row -= 1
        elif line.startswith("type"):
            cell = None if self.blind and self.cells else f"cell-{self.row}"
            ok = "not_cells" not in c or (cell is not None and cell not in c["not_cells"])
            if ok:
                self.cells.setdefault(self.row, []).append(line)
                observed["cell"] = cell
        why = "" if ok else "bad_command: this text was already typed, and the current cell is not known to be another"
        result = dict(cmd_id=c["cmd_id"], at=1, ok=ok, error=why, **({"observed": observed} if ok else {}))
        await self.rig.send("computer.command.results", results=[result])
        await self.rig.frame()
        return True


TEN = 'type "10"\n'


@pytest.mark.parametrize(
    "how, second, cells",
    [
        ({}, "press down\n" + TEN, {1: [TEN[:-1]], 2: [TEN[:-1]]}),
        ({}, TEN, {1: [TEN[:-1]]}),
        ({"stuck": True}, "press down\n" + TEN, {1: [TEN[:-1]]}),
        ({"blind": True}, "press down\n" + TEN, {1: [TEN[:-1]]}),
        ({}, "press down\npress up\n" + TEN, {1: [TEN[:-1]]}),
        ({}, "press ctrl+a\n" + TEN, {1: [TEN[:-1]]}),
    ],
)
def test_the_same_value_goes_only_into_another_known_cell(monkeypatch, how, second, cells):
    done = 'done "10 and 10"\n'
    turns = [SHOWN + TEN + done, second + done, done, done]
    rig = rig_with(monkeypatch, turns, Eyes(NO, NO, YES))
    sheet = Sheet(rig, **how)
    run(rig)
    assert sheet.cells == cells


def test_a_refused_cell_does_not_close_the_others(monkeypatch):
    done = 'done "10 and 10"\n'
    turns = [SHOWN + TEN + done, 'type "10\\n"\n' + done, "press down\n" + TEN + done, done, done]
    rig = rig_with(monkeypatch, turns, Eyes(NO, NO, YES))
    sheet = Sheet(rig)
    run(rig)
    assert sheet.cells == {1: [TEN[:-1]], 2: [TEN[:-1]]}


def test_a_text_that_fills_several_cells_is_never_typed_twice(monkeypatch):
    many = 'type "10\\n20\\n"\n'
    turns = [SHOWN + many + 'done "in"\n', "press down\n" + many + 'done "in"\n', 'done "in"\n']
    rig = rig_with(monkeypatch, turns, Eyes(NO, NO, YES))
    sheet = Sheet(rig)
    run(rig)
    assert [len(v) for v in sheet.cells.values()] == [1]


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
