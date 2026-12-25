"""Pausing, resuming and correcting a running task (capability `steer`)."""

import asyncio
import json
from types import SimpleNamespace

import pytest

from freefall.config import Config
from freefall.providers.fake import FakeProvider
from freefall.server import session as session_mod
from freefall.server.session import Session

import brain_host
from test_server import frame


class Rig:
    """A session with a planner that plays `turns` and a client that acks."""

    def __init__(self, monkeypatch, turns, caps=("steer",), answer=True, mode="dry-run"):
        brain_host.as_brain_host(monkeypatch, "windows")
        self.mode = mode
        self.commands, self.labels, self.errors, self.prompts = [], [], [], []
        self.asked = []
        self.seq = 17
        self.on_command = None
        rig = self

        class Planner(FakeProvider):
            async def stream(self, messages, **kwargs):
                rig.prompts.append(messages[-1].content)
                yield turns[min(len(rig.prompts), len(turns)) - 1]

        async def send(raw):
            e = json.loads(raw)
            d = e["data"]
            if e["type"] == "computer.label.updated":
                rig.labels.append(d["label"])
            elif e["type"] == "error":
                rig.errors.append(d)
            elif e["type"] == "confirm.request":
                rig.asked.append(d)
                if len(rig.asked) > 1 or answer is True:
                    asyncio.create_task(rig.send("confirm.reply", confirm_id=d["confirm_id"], approved=True))
            elif e["type"] == "computer.commands":
                for c in d["cmds"]:
                    if not c["line"].startswith("done"):
                        rig.commands.append(c["line"])
                    asyncio.create_task(rig.ack(c))

        monkeypatch.setattr(session_mod, "get_provider", lambda *_: Planner())
        self.s = Session(Config(provider="openai", decider="fake", stt="fake"), ws=SimpleNamespace(send=send))
        self.s.require_key = lambda spec: None
        self.caps = list(caps)

    async def ack(self, c):
        if self.on_command and await self.on_command(c):
            return
        await self.send("computer.command.results", results=[dict(cmd_id=c["cmd_id"], at=1, ok=True, error="")])
        await self.frame()

    async def send(self, kind, **data):
        await self.s.receive(json.dumps(dict(type=kind, data=data)))

    async def frame(self):
        self.seq += 1
        await self.s.receive(frame(self.seq, "white" if self.seq % 2 else "black"))

    async def nack(self, scope="user-input"):
        await self.send("computer.input.nack", scope=scope, cmd_ids=[], released=[])

    async def refuse(self, c):
        await self.nack()
        why = "bad_command: interrupted by the user"
        await self.send("computer.command.results", results=[dict(cmd_id=c["cmd_id"], at=1, ok=False, error=why)])

    async def open(self):
        await self.s.create(
            dict(
                mode=self.mode, modes=[self.mode], capabilities=self.caps, platform="windows", target_app="notepad.exe"
            )
        )
        await self.frame()

    async def held(self):
        async with asyncio.timeout(3):
            while not (self.s.paused and self.s.planning.interrupted.is_set()):
                await asyncio.sleep(0.01)
        await asyncio.sleep(0.05)

    async def finish(self):
        async with asyncio.timeout(5):
            while not self.s.job.done():
                await self.frame()
                await asyncio.sleep(0.05)
        return self.s.tasks.list()[-1]


def play(rig, scenario):
    async def run():
        try:
            await rig.open()
            await scenario()
        finally:
            await rig.s.close()

    asyncio.run(asyncio.wait_for(run(), 15))


def once(rig, act):
    """Run `act` on the first command instead of acknowledging it."""

    async def on_command(c):
        rig.on_command = None
        await act(c)
        return True

    rig.on_command = on_command


def test_a_takeover_holds_the_task_and_resume_goes_on(monkeypatch):
    rig = Rig(monkeypatch, ["click 12 20\nclick 30 40\n", 'done "ok"\n'])
    once(rig, rig.refuse)

    async def scenario():
        await rig.send("input.text.append", text="open the calendar")
        await rig.held()
        assert rig.labels[-1] == "On hold" and rig.commands == ["click 12 20"]
        assert len(rig.prompts) == 1, "nothing is planned while it holds"
        await rig.send("task.resume")
        t = await rig.finish()
        assert t.id not in rig.s.stopped and not rig.errors
        assert "re-check the screen" in rig.prompts[1]
        assert rig.commands == ["click 12 20"]

    play(rig, scenario)


def test_the_next_request_corrects_the_held_task(monkeypatch):
    rig = Rig(monkeypatch, ["click 12 20\n", 'done "ok"\n'])
    once(rig, rig.refuse)

    async def scenario():
        await rig.send("input.text.append", text="open the calendar")
        await rig.held()
        b = rig.s.planning
        await rig.send("input.text.append", text="no, the mail")
        await rig.finish()
        assert len(rig.s.tasks.list()) == 1, "the same task, not a second one"
        assert "no, the mail" in rig.prompts[1] and "open the calendar" in rig.prompts[1]
        assert "no, the mail" in b.task, "the risk and done checks judge the corrected task"
        assert not rig.errors and rig.labels[-1] == "Listening"

    play(rig, scenario)


def test_a_correction_without_a_pause_does_not_say_busy(monkeypatch):
    rig = Rig(monkeypatch, ['click 12 20\ndone "ok"\n', 'done "ok"\n'])

    async def correct(c):
        await rig.send("input.text.append", text="then scroll")
        await rig.send("computer.command.results", results=[dict(cmd_id=c["cmd_id"], at=1, ok=True, error="")])

    once(rig, correct)

    async def scenario():
        await rig.send("input.text.append", text="open the calendar")
        await rig.finish()
        assert len(rig.prompts) == 2 and "then scroll" in rig.prompts[1], "the first done did not end it"
        assert not rig.errors

    play(rig, scenario)


def test_a_pause_withdraws_the_question_and_it_is_asked_again(monkeypatch):
    line = 'note "expect: paid"\ntype "pay now"\npress enter\n'
    rig = Rig(monkeypatch, [line, "press enter\n", 'done "ok"\n'], answer=False, mode="background")

    async def always_ask(self, cmd, *a, **k):
        from freefall.safety.gate import Verdict

        return Verdict("confirm" if cmd.verb == "press" else "allow", "sends")

    monkeypatch.setattr("freefall.server.dispatch.WireGate.assess", always_ask)

    async def scenario():
        await rig.send("input.text.append", text="pay")
        async with asyncio.timeout(3):
            while not rig.asked:
                await asyncio.sleep(0.01)
        await rig.nack()
        await rig.held()
        # A late yes to the withdrawn question changes nothing.
        await rig.send("confirm.reply", confirm_id=rig.asked[0]["confirm_id"], approved=True)
        assert "press enter" not in rig.commands
        await rig.send("task.resume")
        t = await rig.finish()
        assert len(rig.asked) == 2 and rig.commands.count("press enter") == 1
        assert t.id not in rig.s.stopped

    play(rig, scenario)


@pytest.mark.parametrize("how", ["escape", "permission", "stop word", "old client"])
def test_what_still_ends_the_task(monkeypatch, how):
    rig = Rig(monkeypatch, ["click 12 20\n"], caps=() if how == "old client" else ("steer",))
    seen = asyncio.Event()

    async def note(c):
        seen.set()

    once(rig, note)

    async def scenario():
        await rig.send("input.text.append", text="open the calendar")
        await seen.wait()
        if how == "stop word":
            await rig.nack()
            await rig.send("input.text.append", text="stop")
        else:
            await rig.nack("user-input" if how == "old client" else how)
        assert rig.s.job.done() and not rig.s.paused and rig.labels[-1] == "Paused"
        assert rig.s.tasks.list()[-1].id in rig.s.stopped

    play(rig, scenario)


def test_a_pause_does_not_use_the_time_limit_and_ends_alone(monkeypatch):
    monkeypatch.setattr(session_mod, "PAUSE_MAX_S", 0.8)
    rig = Rig(monkeypatch, ["click 12 20\n"])
    rig.s.cfg.max_seconds = 0.5
    once(rig, rig.refuse)

    async def scenario():
        await rig.send("input.text.append", text="open the calendar")
        await rig.held()
        await asyncio.sleep(0.5)
        assert not rig.s.job.done(), "past the task's own limit, still held"
        async with asyncio.timeout(2):
            await rig.s.job
        assert rig.errors[-1]["message"].startswith("Paused for") and not rig.s.paused
        await rig.send("task.resume")  # late: ignored

    play(rig, scenario)


def test_instructions_reach_the_planner_but_not_the_log_or_the_gate(monkeypatch):
    rig = Rig(monkeypatch, ['done "ok"\n'])

    async def scenario():
        await rig.send("instructions.set", text="Always use Firefox")
        await rig.send("input.text.append", text="open the calendar")
        await asyncio.sleep(0)
        await rig.finish()
        assert "Always use Firefox" in rig.prompts[0] and "still need the user's confirmation" in rig.prompts[0]
        with pytest.raises(ValueError):
            await rig.send("instructions.set", text="x" * (session_mod.MAX_INSTRUCTIONS_CHARS + 1))
        await rig.send("instructions.set", text="")
        b = rig.s.brain(planning=True)
        assert not any("Standing instructions" in h for h in b.hints)
        await rig.send("instructions.set", text="Always use Firefox")
        b = rig.s.brain(planning=True)
        assert any("Firefox" in h for h in b.private_hints)

    play(rig, scenario)


def test_words_an_open_microphone_caught_may_be_ignored(monkeypatch):
    rig = Rig(monkeypatch, ["click 12 20\n", 'done "ok"\n'])
    once(rig, rig.refuse)

    async def scenario():
        await rig.send("input.text.append", text="open the calendar")
        await rig.held()
        b = rig.s.planning
        await rig.s.correct("dinner is ready", heard=True)
        await rig.finish()
        assert "dinner is ready" in rig.prompts[1] and "go on with the task" in rig.prompts[1]
        assert "corrected the task" not in rig.prompts[1]
        assert "no part of the task if said to someone else" in b.task, "the done check does not wait for it"

    play(rig, scenario)
