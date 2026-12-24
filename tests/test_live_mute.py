"""Muting Live voice: once it is confirmed, no sound of the microphone leaves
for the provider, not even a piece that was already waiting its turn."""

import asyncio
from types import SimpleNamespace

from freefall.live.agent import LiveAgent
from freefall.live.fake import FakeLiveBackend

SILENCE = bytes(48_000)


class Line(FakeLiveBackend):
    """A provider whose connection takes sound only while `open` is set."""

    def __init__(self):
        super().__init__()
        self.open, self.left, self.waiting = asyncio.Event(), [], 0

    async def send_audio(self, pcm, rate):
        self.waiting += 1
        await self.open.wait()
        self.left.append(pcm)


def piece(n):
    return bytes([n, 1]) * 480


async def rig():
    told = []

    async def emit(kind, **data):
        told.append((kind, data))

    s = SimpleNamespace(clock=SimpleNamespace(now=lambda: 0.0), emit=emit, live=None, platform="windows")
    line = Line()
    agent = LiveAgent(s, line, None, None)
    agent.loops = [asyncio.create_task(agent._audio())]
    return agent, line, told


async def settle():
    for _ in range(10):
        await asyncio.sleep(0)


def test_nothing_that_waited_leaves_after_the_mute():
    async def run():
        agent, line, told = await rig()
        for n in range(20):
            agent.feed_audio(piece(n))
        await settle()
        assert line.waiting == 1  # one at the provider's door, the others in the queue
        await agent.mute(True)
        assert told == [("live.muted", {"on": True})]
        agent.feed_audio(piece(99))  # late, from the old recording
        line.open.set()
        await settle()
        assert line.left == [SILENCE]  # so that words cut short get their answer
        await agent.close()

    asyncio.run(run())


def test_neither_sound_nor_silence_of_before_crosses_into_the_next_recording():
    async def run():
        agent, line, told = await rig()
        agent.feed_audio(piece(1))
        await settle()
        await agent.mute(True)
        await agent.mute(False)
        agent.feed_audio(piece(2))
        line.open.set()
        await settle()
        assert line.left == [piece(2)]
        await agent.mute(False)  # already on: what plays goes on
        assert [d["on"] for _, d in told] == [True, False, False]
        await agent.close()

    asyncio.run(run())


def test_the_end_of_live_takes_the_waiting_silence_with_it():
    async def run():
        agent, line, _ = await rig()
        agent.feed_audio(piece(1))
        await agent.mute(True)
        await settle()
        await agent.close()
        line.open.set()
        await settle()
        assert line.left == []

    asyncio.run(run())
