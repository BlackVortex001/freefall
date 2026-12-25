"""Live voice without a voice model: this computer writes down what is said,
and each sentence goes to the planner of typed tasks, in the user's own words.
Nothing is billed for listening and no sound leaves the computer.

Spec: `local-voice:<speech model>`, for example `local-voice:parakeet:v3`.
"""

from __future__ import annotations

import asyncio
import sys
import time
from typing import AsyncIterator, Sequence

from ..audio import local_speech
from ..audio.utterance import clean_transcript, heard_speech, is_stop, is_wait
from ..audio.vad import EnergyVAD
from ..types import Frame, ToolSpec
from .base import LiveEvent

RATE = 24_000
# Nothing here can tell that a sentence goes on: wait longer than a voice model.
SILENCE_MS = 800
LOAD_S = 120  # for the model: an antivirus may read its 650 MB first
# A click or a key is shorter than a word, and a sound holds the running task.
SOUND_MS = 180


class LocalVoiceBackend:
    max_fps = 1.0
    audio_rate = RATE
    prefers_crops = False
    own_words = True  # its task calls carry what the user said, not a model's version

    def __init__(self, model: str, config, *, silence_ms: int = SILENCE_MS, ears=None):
        self.model = model or local_speech.DEFAULT
        if not local_speech.is_local(self.model):
            raise ValueError(f"unknown speech model {self.model!r}")
        self.name = f"local-voice:{self.model}"
        self.ears = ears or local_speech.LocalTranscription(self.model, config.stt_language)
        self.vad = EnergyVAD(rate=RATE, hangover_ms=max(silence_ms, SILENCE_MS), start_ms=SOUND_MS)
        self.q: asyncio.Queue[LiveEvent] = asyncio.Queue()
        self.sounds: asyncio.Queue[tuple[str, bytes]] = asyncio.Queue()
        self.writer: asyncio.Task | None = None
        self.count = 0  # utterances begun
        self.said = ""  # words that wait for the end of the next utterance
        self.asked = ("", "")  # the call that has no answer yet, and its words

    async def connect(self, system: str, tools: Sequence[ToolSpec]) -> None:
        if why := local_speech.problem(self.model):
            raise local_speech.LocalSpeechError(why)
        try:
            async with asyncio.timeout(LOAD_S):
                await self.ears.warm()
        except TimeoutError:
            raise local_speech.LocalSpeechError(
                "The voice for this PC did not load in two minutes. Restart Freefall and try again."
            ) from None
        self.writer = asyncio.create_task(self._write())

    async def send_audio(self, pcm: bytes, rate: int) -> None:
        for ev in self.vad.feed(pcm, emit_speech=False):
            if ev.kind == "start":
                self.count += 1
            uid = f"u{self.count}"
            await self.q.put(LiveEvent("activity", active=ev.kind == "start", call_id=uid))
            if ev.kind == "end":
                await self.sounds.put((uid, ev.pcm))

    async def _write(self) -> None:
        while True:
            uid, pcm = await self.sounds.get()
            began = time.monotonic()
            try:
                text = await self.ears.transcribe(pcm, RATE) if heard_speech(pcm, RATE) else ""
            except Exception as exc:
                text = ""
                await self.q.put(LiveEvent("error", text=f"speech model: {type(exc).__name__}: {exc}"))
            took = time.monotonic() - began
            print(f"live: {len(pcm) / 2 / RATE:.1f} s of sound written in {took:.1f} s", file=sys.stderr, flush=True)
            text = clean_transcript(text)
            await self.q.put(LiveEvent("transcript_in", text=text, final=True, call_id=uid))
            if is_stop(text) or is_wait(text):
                self.said, self.asked = "", ("", "")  # LiveAgent does these itself
                continue
            if text:
                # A call still unanswered now is refused: they spoke during it.
                self.said = " ".join(filter(None, (self.said, self.asked[1], text)))
                self.asked = ("", "")
            if self.said and uid == f"u{self.count}":  # else they are speaking again
                self.asked, self.said = (uid, self.said), ""
                args = {"op": "delegate", "text": self.asked[1]}
                await self.q.put(LiveEvent("tool_call", call_id=uid, name="task", args=args))

    async def send_frame(self, frame: Frame, note: str = "") -> bool:
        return False

    async def send_text(self, text: str) -> None:
        """The end of a task: the window shows it already."""

    async def send_tool_result(self, call_id: str, name: str, result: dict) -> None:
        if call_id == self.asked[0]:
            self.asked = ("", "")

    async def events(self) -> AsyncIterator[LiveEvent]:
        while True:
            ev = await self.q.get()
            yield ev
            if ev.kind == "closed":
                return

    async def close(self) -> None:
        if self.writer:
            self.writer.cancel()
        await self.q.put(LiveEvent("closed"))


def create(model: str, config, **kw) -> LocalVoiceBackend:
    return LocalVoiceBackend(model, config, **kw)
