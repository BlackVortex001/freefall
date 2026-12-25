"""In the Windows app Live only talks: the planner of typed tasks does the work."""

import asyncio

import pytest

from freefall.live.agent import LiveAgent
from freefall.live.fake import FakeLiveBackend
from freefall.types import Frame
from test_live import jpeg, local_session
from test_live_proof import Desk, play


def talker(monkeypatch):
    d = Desk(monkeypatch, None)
    d.a = d.s.live = LiveAgent(d.s, FakeLiveBackend(), None, None, speak=True, delegates=True)
    d.told = []

    async def send_text(text):
        d.told.append(text)

    d.a.backend.send_text = send_text
    return d


def test_it_gets_no_picture_and_only_two_tools(monkeypatch):
    async def run():
        s, _ = local_session()
        s.local, s.platform, s.mode, s.capabilities = False, "windows", "drive", {"open"}
        s.cfg.stt_language = "fr"
        backend = FakeLiveBackend()
        monkeypatch.setattr("freefall.live.make_backend", lambda *a, **k: backend)
        await s.live_start()
        s.ring.push(Frame(jpeg(64, 40), 64, 40, s.clock.now(), meta={}))
        await asyncio.sleep(0.1)
        assert backend.tools == ["act", "task"] and backend.frames_sent == 0
        assert "you do not see their screen" in backend.system and "Always answer in French" in backend.system
        await s.live_stop()

    play(run())


@pytest.mark.parametrize("line", ['open "Excel"', 'click @"first video"', "press alt+f4", "press mute\npress enter"])
def test_it_never_acts_itself(monkeypatch, line):
    async def run():
        d = talker(monkeypatch)
        sent = []
        d.s.live_act = lambda *a: sent.append(a)
        answer = await d.a.tool_act([line])
        assert not answer["ok"] and "task" in answer["error"] and not sent

    play(run())


def test_a_media_key_is_done_once_pressed(monkeypatch):
    async def run():
        d = talker(monkeypatch)
        await d.person("monte le son")
        await d.on("tool_call", call_id="c", name="act", args={"lines": ["press volumeup", "press volumeup"]})
        await d.on("turn_complete")
        await d.reply("C'est fait.")
        await d.end()
        assert d.shown == ["C'est fait."] and d.heard

    play(run())


def test_a_failed_task_comes_back_with_the_words_as_transcribed(monkeypatch):
    async def run():
        d = talker(monkeypatch)
        await d.person("ouvre Excel")

        async def start(text, user=False):
            d.s.job = asyncio.create_task(asyncio.sleep(0))
            return {"task_id": d.s.tasks.add(text).id, "state": "active"}

        d.s.start = start
        d.s.describe = lambda t: {"state": "stopped", "notes": ["no app named xam"]}
        await d.on("tool_call", call_id="t", name="task", args={"op": "delegate", "text": "ouvre xam"})
        await d.on("turn_complete")
        await d.end()
        assert "no app named xam" in d.told[0] and '"ouvre Excel"' in d.told[0]

    play(run())
