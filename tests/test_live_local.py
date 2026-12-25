"""Local voice: this computer writes down what is said, and each sentence is a
task for the planner. Judged by what the session is asked to do."""

import asyncio
import json
import math
import struct

import pytest

from freefall.audio import local_speech
from freefall.live.agent import LiveAgent
from freefall.live.local import RATE, LocalVoiceBackend
from test_live import local_session
from test_live_proof import play

LOUD = b"".join(struct.pack("<h", int(9000 * math.sin(i / 9))) for i in range(RATE // 50))
QUIET = bytes(len(LOUD))


class Room:
    """A Windows session that hears `lines`, one for each time someone speaks."""

    def __init__(self, monkeypatch, *lines, slow=0.0):
        self.lines, self.slow = list(lines), slow
        self.did, self.errors = [], []
        monkeypatch.setattr(local_speech, "problem", lambda spec: None)
        s, _ = local_session()
        s.platform, s.mode, s.local, s.capabilities = "windows", "drive", False, {"steer"}
        self.s, room = s, self

        class Ears:
            async def warm(self):
                pass

            async def transcribe(self, pcm, rate):
                await asyncio.sleep(room.slow)
                return room.lines.pop(0)

        async def emit(kind, **d):
            if kind == "error":
                self.errors.append(d["message"])

        async def start(text, user=False):
            self.did.append(("start" if user else "a model's words", text))
            s.job = asyncio.create_task(asyncio.sleep(30))
            return {"task_id": s.tasks.add(text).id, "state": "active"}

        async def correct(text, heard=False):
            assert heard, "an open microphone: it may not be meant for Freefall"
            self.did.append(("correct", text))

        async def pause():
            self.did.append(("hold",))

        async def resume():
            self.did.append(("go on",))

        async def stop():
            self.did.append(("stop",))

        s.emit, s.start, s.correct, s.pause, s.resume, s.stop = emit, start, correct, pause, resume, stop
        s.steerable = lambda: s.job is not None and not s.job.done()
        self.backend = LocalVoiceBackend("", s.cfg, ears=Ears())
        self.a = s.live = LiveAgent(s, self.backend, None, None, delegates=True)

    async def __aenter__(self):
        await self.a.start()
        return self

    async def __aexit__(self, *_):
        await self.a.close()
        if self.s.job:
            self.s.job.cancel()

    async def speak(self, wait=0.1, pause=50):
        for pcm in [LOUD] * 20 + [QUIET] * pause:
            await self.backend.send_audio(pcm, RATE)
        await asyncio.sleep(wait)


def test_a_sentence_is_the_users_own_task_and_the_next_one_corrects_it(monkeypatch):
    async def run():
        async with Room(monkeypatch, "Ouvre YouTube.", "Non, ouvre Excel.") as r:
            await r.speak()
            await r.speak()
        assert r.did == [("start", "Ouvre YouTube."), ("correct", "Non, ouvre Excel.")]
        assert not r.errors

    play(run())


def test_a_noise_never_holds_the_task_but_their_words_hold_and_stop_it(monkeypatch):
    """Seen with 0.3.77: every sound held the task and threw its planning away."""

    async def run():
        async with Room(monkeypatch, "Ouvre YouTube.", "[BLANK_AUDIO]", "Attends.", "Arrête !") as r:
            for _ in range(4):
                await r.speak()
        assert r.did == [("start", "Ouvre YouTube."), ("hold",), ("stop",)]

    play(run())


def test_words_said_before_the_first_ones_are_written_make_one_task(monkeypatch):
    async def run():
        async with Room(monkeypatch, "Ouvre YouTube", "et joue Titanic.", slow=0.05) as r:
            await r.speak(wait=0)
            await r.speak(wait=0.3)
        assert r.did == [("start", "Ouvre YouTube et joue Titanic.")]

    play(run())


def test_it_costs_nothing_and_a_missing_model_is_named(monkeypatch, capsys):
    async def run():
        async with Room(monkeypatch, "Ouvre YouTube.") as r:
            await r.speak()
            assert r.a.cost() == 0
        assert "cost:" not in capsys.readouterr().err
        monkeypatch.setattr(local_speech, "problem", lambda spec: f"{spec} is not downloaded")
        with pytest.raises(local_speech.LocalSpeechError, match="parakeet:v3 is not downloaded"):
            await r.backend.connect("", [])

    play(run())


@pytest.mark.parametrize("stt", ["whisper-local", "parakeet:v3"])
def test_it_starts_while_the_voice_stays_on_this_computer(monkeypatch, stt):
    async def run():
        r = Room(monkeypatch)
        s = r.s
        s.cfg.stt, s.live, s.steerable = stt, None, lambda: False
        made = []
        monkeypatch.setattr("freefall.live.make_backend", lambda spec, *a, **k: made.append(spec) or r.backend)
        await s.live_start("local-voice:parakeet:v3")
        assert s.live is not None and s.live.delegates and made == ["local-voice:parakeet:v3"]
        await s.live_stop()

    play(run())


def test_a_slow_voice_model_does_not_keep_the_session_from_reading(monkeypatch):
    """Seen with 0.3.72: the session read nothing while the model loaded, so
    after 30 s the Windows app gave the connection up."""

    async def run():
        s, _ = local_session()
        did, ready = [], asyncio.Event()

        async def live_start(provider=None, speak=False):
            did.append("loads")
            await ready.wait()
            did.append("on")

        async def live_stop(notify=True):
            did.append("off")

        monkeypatch.setattr(s, "live_start", live_start)
        monkeypatch.setattr(s, "live_stop", live_stop)

        async def client(kind, **data):
            async with asyncio.timeout(1):
                await s.receive(json.dumps({"type": kind, "data": data}))

        await client("live.start", provider="local-voice:parakeet:v3")
        await client("live.stop")  # keeps its place behind the start
        await asyncio.sleep(0)
        assert did == ["loads"]
        ready.set()
        await asyncio.wait(set(s.live_steps))
        assert did == ["loads", "on", "off"] and not s.live_steps
        ready.clear()
        await client("live.start", provider="local-voice:parakeet:v3")
        await asyncio.sleep(0)
        await s.close()  # nothing is left behind
        await asyncio.sleep(0)
        assert not s.live_steps and did.count("on") == 1

    play(run())


def test_a_voice_that_never_loads_is_said(monkeypatch):
    async def run():
        room = Room(monkeypatch)
        monkeypatch.setattr("freefall.live.local.LOAD_S", 0.01)
        room.backend.ears.warm = asyncio.Event().wait
        with pytest.raises(local_speech.LocalSpeechError, match="did not load"):
            await room.backend.connect("", [])

    play(run())
