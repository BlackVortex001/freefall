"""The user speaks while Live works: nothing new is sent until their words are
known, and what they then say decides (0.4 spec, 3.2, case I1)."""

import asyncio
import json

import pytest

from freefall.live.agent import HOLD_MESSAGE
from freefall.live.base import LiveEvent
from freefall.safety.gate import SafetyGate, Verdict
from freefall.server import dispatch

import test_steer as steer
from test_live import local_session


class Rig:
    """Live on a session whose client answers each command when told to."""

    def __init__(self, monkeypatch, verdict="allow"):
        async def assess(gate, cmd, *args, **kwargs):
            return Verdict(verdict, "test")

        monkeypatch.setattr(SafetyGate, "assess", assess)
        monkeypatch.setattr(dispatch, "SCRIPTED_VENDORS", set())
        self.s, _ = local_session()
        self.s.local, self.s.target_app, self.s.capture_mode = False, "FixtureApp", "app"
        self.s.modes, self.s.mode = {"dry-run", "background"}, "background"
        self.s.capabilities = {"steer"}
        self.sent, self.said, self.asked = [], [], []
        self.withhold = False
        self.s.emit = self.emit

    async def emit(self, kind, **data):
        if kind == "computer.commands":
            for c in data["cmds"]:
                self.sent.append(c["line"])
                if not self.withhold:
                    asyncio.get_running_loop().call_soon(self.ack, c["cmd_id"])
        elif kind == "say":
            self.said.append(data["text"])
        elif kind == "confirm.request":
            self.asked.append(data["confirm_id"])

    def ack(self, cmd_id, ok=True, error=None):
        self.s.resolve(cmd_id, dict(cmd_id=cmd_id, at=1, ok=ok, error=error))

    async def on(self, kind, **data):
        await self.s.live._on_event(LiveEvent(kind, **data))

    async def starts(self, turn=""):
        await self.on("activity", active=True, call_id=turn)

    async def says(self, words, turn=""):
        """The end of what they say, and its transcript."""
        await self.on("activity", active=False, call_id=turn)
        await self.on("transcript_in", text=words, final=True, call_id=turn)

    async def act(self, *lines, call="a1"):
        await self.on("tool_call", call_id=call, name="act", args={"lines": list(lines)})

    async def until(self, true):
        async with asyncio.timeout(4):
            while not true():
                await asyncio.sleep(0.01)

    async def answers(self, n):
        await self.until(lambda: len(self.s.live.backend.results) >= n)
        return [r for _, r in self.s.live.backend.results]


def play(rig, scenario):
    async def run():
        await rig.s.live_start()
        try:
            async with asyncio.timeout(12):
                await scenario()
        finally:
            await rig.s.close()

    asyncio.run(run())


def test_words_during_a_batch_drop_the_lines_that_did_not_run(monkeypatch):
    rig = Rig(monkeypatch)

    async def scenario():
        rig.withhold = True
        await rig.act("press escape", "press tab")
        await rig.until(lambda: rig.sent)
        await rig.starts()
        rig.ack(rig.s.cmd_id)
        await asyncio.sleep(0.1)
        assert rig.sent == ["press escape"]  # held: nobody knows yet what they say
        await rig.says("plutôt dans la cellule B2")
        (result,) = await rig.answers(1)
        assert not result["ok"] and len(result["done"]) == 1 and "user" in result["error"]
        assert rig.sent == ["press escape"]

    play(rig, scenario)


def test_a_noise_lets_the_batch_go_on(monkeypatch):
    rig = Rig(monkeypatch)

    async def scenario():
        rig.withhold = True
        await rig.act("press escape", "press tab")
        await rig.until(lambda: rig.sent)
        await rig.starts()
        rig.withhold = False
        rig.ack(rig.s.cmd_id)
        await asyncio.sleep(0.05)
        await rig.says("")
        (result,) = await rig.answers(1)
        assert result["ok"] and rig.sent == ["press escape", "press tab"]

    play(rig, scenario)


def test_speech_during_the_risk_check_stops_the_line_before_it_is_sent(monkeypatch):
    rig = Rig(monkeypatch)
    checking, go = asyncio.Event(), asyncio.Event()

    async def slow(gate, cmd, *args, **kwargs):
        checking.set()
        await go.wait()
        return Verdict("allow", "test")

    monkeypatch.setattr(SafetyGate, "assess", slow)

    async def scenario():
        await rig.act("press escape")
        await checking.wait()
        await rig.starts()
        go.set()
        await rig.says("non, laisse")
        (result,) = await rig.answers(1)
        assert not result["ok"] and not rig.sent

    play(rig, scenario)


def test_an_instruction_runs_at_once_and_only_a_later_one_can_drop_it(monkeypatch):
    """The transcript of the request itself may come after its tool call."""
    rig = Rig(monkeypatch)

    async def scenario():
        await rig.starts("i1")
        await rig.on("activity", active=False, call_id="i1")
        await rig.act("press escape")
        await rig.until(lambda: rig.sent)  # does not wait for its own transcript
        await rig.on("transcript_in", text="appuie sur échap", final=True, call_id="i1")
        assert (await rig.answers(1))[0]["ok"]

    play(rig, scenario)


@pytest.mark.parametrize("words", ["Attends.", "Wait!", "attends une seconde", "Hold on"])
def test_wait_holds_everything_and_asks_what_to_change(monkeypatch, words):
    rig = Rig(monkeypatch)

    async def scenario():
        await rig.starts("i1")
        await rig.says(words, "i1")
        assert rig.said == [HOLD_MESSAGE]
        await rig.act("press escape")  # the model goes on with its old plan
        assert not (await rig.answers(1))[0]["ok"] and not rig.sent
        await rig.starts("i2")
        await rig.says("", "i2")  # a noise says nothing
        await rig.act("press escape", call="a2")
        assert not (await rig.answers(2))[1]["ok"] and not rig.sent
        await rig.starts("i3")
        await rig.says("appuie sur tab", "i3")
        await rig.act("press tab", call="a3")
        assert (await rig.answers(3))[2]["ok"] and rig.sent == ["press tab"]

    play(rig, scenario)


def test_only_wait_withdraws_an_open_question_and_speech_never_answers_it(monkeypatch):
    rig = Rig(monkeypatch, verdict="confirm")

    async def scenario():
        await rig.act("press escape")
        await rig.until(lambda: rig.asked)
        await rig.starts()
        await rig.says("oui")
        assert rig.asked[0] in rig.s.pending and not rig.sent
        rig.s.resolve(rig.asked[0], True)  # their click: later than their words
        assert (await rig.answers(1))[0]["ok"] and rig.sent == ["press escape"]
        await rig.act("press tab", call="a2")
        await rig.until(lambda: len(rig.asked) == 2)
        await rig.starts()
        await rig.says("attends")
        assert not (await rig.answers(2))[1]["ok"]
        rig.s.resolve(rig.asked[1], True)  # a late yes
        await asyncio.sleep(0.05)
        assert rig.sent == ["press escape"]

    play(rig, scenario)


def test_a_spoken_stop_ends_the_batch(monkeypatch):
    rig = Rig(monkeypatch)

    async def scenario():
        rig.withhold = True
        await rig.act("press escape", "press tab")
        await rig.until(lambda: rig.sent)
        await rig.starts()
        await rig.says("arrête")
        assert not rig.s.turn_busy()
        await rig.act("press tab", call="late")
        await rig.answers(2)
        assert rig.sent == ["press escape"]

    play(rig, scenario)


def test_words_that_never_come_drop_the_rest(monkeypatch):
    monkeypatch.setattr("freefall.live.agent.WORDS_WAIT_S", 0.1)
    rig = Rig(monkeypatch)

    async def scenario():
        rig.withhold = True
        await rig.act("press escape", "press tab")
        await rig.until(lambda: rig.sent)
        await rig.starts()
        rig.ack(rig.s.cmd_id)
        await rig.on("activity", active=False)
        assert not (await rig.answers(1))[0]["ok"] and rig.sent == ["press escape"]

    play(rig, scenario)


def test_openai_speech_and_its_words_carry_the_same_id():
    from types import SimpleNamespace

    from freefall.live.openai import OpenAIRealtimeBackend

    async def run():
        b = OpenAIRealtimeBackend(api_key="k")
        raw = [
            dict(type="input_audio_buffer.speech_started", item_id="i1"),
            dict(type="input_audio_buffer.speech_stopped", item_id="i1"),
            dict(type="conversation.item.input_audio_transcription.delta", item_id="i1", delta="oui"),
            dict(type="conversation.item.input_audio_transcription.completed", item_id="i1", transcript="oui"),
        ]

        async def recv():
            return json.dumps(raw.pop(0))

        b._ws = SimpleNamespace(recv=recv)
        events = b.events()
        got = [await anext(events) for _ in range(4)]
        assert [(e.kind, e.call_id) for e in got] == [("activity", "i1")] * 2 + [("transcript_in", "i1")] * 2

    asyncio.run(run())


def planner(monkeypatch, turns, **kw):
    """A planner job (tests/test_steer.py) with Live on in the same session."""
    rig = steer.Rig(monkeypatch, turns, **kw)
    monkeypatch.setattr(dispatch, "SCRIPTED_VENDORS", set())
    rig.said = []
    send = rig.s.ws.send

    async def heard(raw):
        e = json.loads(raw)
        if e["type"] == "say":
            rig.said.append(e["data"]["text"])
        await send(raw)

    rig.s.ws.send = heard

    async def on(kind, **data):
        await rig.s.live._on_event(LiveEvent(kind, **data))

    rig.on = on
    return rig


async def speak(rig, words, turn):
    await rig.on("activity", active=True, call_id=turn)
    held = rig.s.paused
    await rig.on("activity", active=False, call_id=turn)
    await rig.on("transcript_in", text=words, final=True, call_id=turn)
    return held


async def delegated(rig, text="open the calendar"):
    """Live hands a job to the planner; returns once its first line is out."""
    await rig.s.live_start("fake:fixture")
    seen = asyncio.Event()

    async def first(c):
        seen.set()
        await asyncio.sleep(0.2)
        await rig.ack(c)

    steer.once(rig, first)
    await rig.on("tool_call", call_id="d1", name="task", args={"op": "delegate", "text": text})
    await seen.wait()


async def call(rig, call_id, **args):
    await rig.on("tool_call", call_id=call_id, name="task", args=args)
    await asyncio.gather(*(t for t in [rig.s.live._tool_tasks.get(call_id)] if t))
    return rig.s.live._answered[call_id]


def test_a_delegated_job_holds_while_they_speak_and_goes_on_after_a_noise(monkeypatch):
    rig = planner(monkeypatch, ["click 12 20\n", 'done "ok"\n'])

    async def scenario():
        await delegated(rig)
        assert await speak(rig, "", "i1")
        assert not rig.s.paused
        t = await rig.finish()
        assert t.id not in rig.s.stopped and not rig.errors

    steer.play(rig, scenario)


def test_words_leave_the_job_on_hold_until_live_corrects_it(monkeypatch):
    rig = planner(monkeypatch, ["click 12 20\n", 'done "ok"\n'])

    async def scenario():
        await delegated(rig)
        assert await speak(rig, "plutôt le courrier", "i1")
        await rig.held()
        assert len(rig.prompts) == 1 and not rig.said
        assert not (await call(rig, "d2", op="delegate", text="open the mail"))["ok"]
        assert (await call(rig, "d3", op="correct", text="the mail instead"))["ok"]
        await rig.finish()
        assert "the mail instead" in rig.prompts[1]

    steer.play(rig, scenario)


def test_a_reply_that_leaves_the_job_on_hold_asks_the_user(monkeypatch):
    rig = planner(monkeypatch, ["click 12 20\n", 'done "ok"\n'])

    async def scenario():
        await delegated(rig)
        await speak(rig, "hmm je sais pas", "i1")
        await rig.on("turn_complete")
        await rig.on("turn_complete")
        assert rig.said == [HOLD_MESSAGE] and rig.s.paused
        assert (await call(rig, "d2", op="resume"))["ok"]
        await rig.finish()

    steer.play(rig, scenario)


@pytest.mark.parametrize("late", ["confirm", "tool"])
def test_esc_twice_ends_live_the_job_and_its_question_for_good(monkeypatch, late):
    """I2: nothing that answers late acts, and the question does not come back."""
    rig = planner(monkeypatch, ["press enter\n"], answer=False, mode="background")

    async def always_ask(self, cmd, *a, **k):
        return Verdict("confirm", "sends")

    monkeypatch.setattr("freefall.server.dispatch.WireGate.assess", always_ask)

    async def scenario():
        await rig.s.live_start("fake:fixture")
        old = rig.s.live
        await rig.on("tool_call", call_id="d1", name="task", args={"op": "delegate", "text": "send it"})
        async with asyncio.timeout(3):
            while not rig.asked:
                await asyncio.sleep(0.01)
        await rig.nack("escape")
        assert rig.s.live is None and not rig.s.turn_busy()
        await rig.s.live_start("fake:fixture")
        if late == "confirm":
            await rig.send("confirm.reply", confirm_id=rig.asked[0]["confirm_id"], approved=True)
        else:
            await old._on_event(LiveEvent("tool_call", call_id="a9", name="act", args={"lines": ["press enter"]}))
            await old._on_event(LiveEvent("transcript_in", text="arrête", final=True))
        await asyncio.sleep(0.1)
        assert len(rig.asked) == 1 and not rig.commands
        assert rig.s.live is not None and not rig.s.turn_busy()

    steer.play(rig, scenario)


def test_a_text_cut_by_speech_is_planned_again_from_where_it_stopped(monkeypatch):
    """I1: the client says how far a long text got; that is not a failure of the job."""
    rig = planner(monkeypatch, ['type "a long text"\npress enter\n', 'done "ok"\n'])
    cut = "suspended: the person started to speak; 6 of 11 characters were typed"

    async def scenario():
        await rig.s.live_start("fake:fixture")
        seen = asyncio.Event()

        async def first(c):
            await rig.on("activity", active=True, call_id="i1")
            await rig.send("computer.command.results", results=[dict(cmd_id=c["cmd_id"], at=1, ok=False, error=cut)])
            seen.set()

        steer.once(rig, first)
        await rig.on("tool_call", call_id="d1", name="task", args={"op": "delegate", "text": "write it"})
        await seen.wait()
        await asyncio.sleep(0.1)
        assert rig.commands == ['type "a long text"'] and len(rig.prompts) == 1
        await rig.on("activity", active=False, call_id="i1")
        await rig.on("transcript_in", text="", final=True, call_id="i1")
        t = await rig.finish()
        assert "6 of 11 characters" in rig.prompts[1]
        assert rig.commands == ['type "a long text"'] and t.id not in rig.s.stopped

    steer.play(rig, scenario)


def test_wait_stops_a_job_the_client_cannot_hold(monkeypatch):
    rig = planner(monkeypatch, ["click 12 20\n", 'done "ok"\n'], caps=())

    async def scenario():
        await delegated(rig)
        await speak(rig, "attends", "i1")
        await asyncio.sleep(0.4)
        assert not rig.s.turn_busy() and not rig.said and len(rig.commands) == 1

    steer.play(rig, scenario)


def test_a_noise_does_not_undo_the_pause_of_the_user(monkeypatch):
    rig = planner(monkeypatch, ["click 12 20\n", 'done "ok"\n'])

    async def scenario():
        await delegated(rig)
        await rig.on("activity", active=True, call_id="i1")
        await rig.nack()
        assert rig.labels[-2:] == ["On hold", "On hold"], "each hold of the client is confirmed"
        await rig.on("activity", active=False, call_id="i1")
        await rig.on("transcript_in", text="", final=True, call_id="i1")
        await rig.held()

    steer.play(rig, scenario)


def test_wait_during_the_question_of_a_job_keeps_the_job(monkeypatch):
    rig = planner(monkeypatch, ["press enter\n", 'done "ok"\n'], answer=False, mode="background")

    async def always_ask(self, cmd, *a, **k):
        return Verdict("confirm", "sends")

    monkeypatch.setattr("freefall.server.dispatch.WireGate.assess", always_ask)

    async def scenario():
        await rig.s.live_start("fake:fixture")
        await rig.on("tool_call", call_id="d1", name="task", args={"op": "delegate", "text": "send it"})
        async with asyncio.timeout(3):
            while not rig.asked:
                await asyncio.sleep(0.01)
        await speak(rig, "attends", "i1")
        await rig.held()
        assert rig.said == [HOLD_MESSAGE] and rig.s.turn_busy()
        await rig.send("confirm.reply", confirm_id=rig.asked[0]["confirm_id"], approved=True)
        await rig.send("task.resume")
        t = await rig.finish()
        assert t.id not in rig.s.stopped and not rig.commands

    steer.play(rig, scenario)


def test_speech_as_a_job_starts_holds_it(monkeypatch):
    rig = planner(monkeypatch, ["click 12 20\n", 'done "ok"\n'])

    async def scenario():
        await rig.s.live_start("fake:fixture")
        await rig.on("tool_call", call_id="d1", name="task", args={"op": "delegate", "text": "open it"})
        while rig.s.job is None:
            await asyncio.sleep(0)
        assert not rig.s.steerable(), "the job is not planning yet"
        await rig.on("activity", active=True, call_id="i1")
        await asyncio.sleep(0.3)
        assert rig.s.paused and not rig.commands
        await rig.on("activity", active=False, call_id="i1")
        await rig.on("transcript_in", text="", final=True, call_id="i1")
        await rig.finish()

    steer.play(rig, scenario)


def test_a_cancelled_reply_is_not_the_answer(monkeypatch):
    rig = planner(monkeypatch, ["click 12 20\n", 'done "ok"\n'])

    async def scenario():
        await delegated(rig)
        await rig.on("activity", active=True, call_id="i1")
        await rig.on("interrupted")
        await rig.on("turn_complete")
        await rig.on("activity", active=False, call_id="i1")
        await rig.on("transcript_in", text="plutôt le courrier", final=True, call_id="i1")
        assert not rig.said and rig.s.paused
        await rig.on("turn_complete")
        assert rig.said == [HOLD_MESSAGE]

    steer.play(rig, scenario)


def test_an_utterance_whose_end_is_lost_does_not_block_the_next(monkeypatch):
    rig = planner(monkeypatch, [])

    async def scenario():
        await rig.s.live_start("fake:fixture")
        await rig.on("activity", active=True, call_id="i1")
        await rig.on("activity", active=True, call_id="i2")
        await rig.on("activity", active=False, call_id="i2")
        await rig.on("transcript_in", text="ouvre le courrier", final=True, call_id="i2")
        assert not rig.s.live.open

    steer.play(rig, scenario)
