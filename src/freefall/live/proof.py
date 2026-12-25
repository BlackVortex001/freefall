"""What Live may tell the person about what it did (Windows app).

The model speaks before anybody looked: a reply that comes too early cannot be
taken back once it was heard. So each reply waits here, sound and text, until
it is whole. One that follows an act leaves only when the screen shows every
result the act was to have; else the person reads what is missing, in
Freefall's own words. One that claims a success nobody asked the screen about
never leaves.
"""

from __future__ import annotations

import asyncio
import re
import time
import typing
from dataclasses import dataclass, field

from ..brain.loop import MAX_EXPECTED, SEEN_NO, SEEN_YES, VERIFY_S, RunResult
from ..brain.prompt import plain_note
from ..capture.ring import shows_after
from ..decide.base import Decider, result_shown, step_done
from .base import LiveEvent

if typing.TYPE_CHECKING:
    from .agent import LiveAgent

WORKING = "Still working: nothing is checked yet"
NOT_CHECKED = "refused: the screen was not checked for this yet. Say it in your reply: Freefall shows it once it is"

_DONE = (
    r"ouvert|fermé|lancé|écrit|saisi|tapé|rempli|créé|ajouté|enregistré|envoyé|supprimé|sélectionné|calculé|affiché|"
    r"opened|closed|started|written|typed|filled|created|added|saved|sent|deleted|selected|calculated|playing"
)
CLAIMS = re.compile(
    r"\bc'est (?:fait|bon|prêt|parti|ok|réglé|en place)\b|\bvoilà\b|\b(?:terminé|fini|effectué|réussi)e?s?\b"
    r"|\bj'(?:ai|y ai)\b(?! (?:bien )?(?:compris|entendu)| besoin| une question| pas\b)|\bje viens d"
    r"|\b(?:done|finished|completed|succeeded|worked)\b|\ball set\b|\bhere you go\b|\bi(?:'ve| have| just)\b"
    r"|\bit's (?:open|ready|on)\b|\b(?:hecho|listo|erledigt|fertig)\b"
    rf"|\b(?:est|sont|a été|ont été|is|are|was|were|been)\b.{{0,30}}\b(?:{_DONE})(?:e?s?)\b",
    re.IGNORECASE,
)
# Without a verb: "Saved.", "Fichier enregistré !", "Opened it for you."
SHORT = re.compile(rf"^(?:{_DONE})(?:e?s?)\b|\b(?:{_DONE})(?:e?s?)$", re.IGNORECASE)
NOT = re.compile(r"\b(?:pas|not|never|jamais|rien|nothing)\b|n't\b", re.IGNORECASE)
FAILS = re.compile(
    r"\bje n(?:e |'ai |'arrive )|\bimpossible\b|\bn'a pas\b|\béchou|\béchec|\bn'est pas\b"
    r"|\b(?:couldn't|could not|can't|cannot|unable|failed|didn't|did not|isn't|is not)\b",
    re.IGNORECASE,
)


SORRY = re.compile(
    r"^(?:(?:je suis |i'm |i am )?(?:vraiment |very |so )?(?:désolée?|sorry)|excus\w+(?:-moi)?)$", re.IGNORECASE
)
# "A4 shows 60 and what next?": a statement, then a question.
THEN_ASKS = re.compile(
    r"\b(?:et|and|mais|but|alors|so)\s+(?:que|qu'|quel|comment|où|est-ce|veux|voulez|dois|what|which|how|where|do|should|shall)",
    re.IGNORECASE,
)


def _plain(text: str) -> str:
    return " ".join(text.replace("’", "'").split())


def claims(text: str) -> bool:
    text = _plain(text)
    parts = [p.strip() for p in re.split(r"[.!?;:,…]", text)]
    return bool(CLAIMS.search(text)) or any(SHORT.search(p) and not (FAILS.search(p) or NOT.search(p)) for p in parts)


def asks(text: str) -> bool:
    """One question and nothing else: a statement before it could be a claim."""
    text = _plain(text)
    return (
        text.endswith("?")
        and not re.search(r"[.!?;:…]|,(?! ?\d)", text[:-1].strip())
        and not THEN_ASKS.search(text)
        and not claims(text)
    )


def admits(text: str) -> bool:
    """It only says that something did not work."""
    parts = [p.strip() for p in re.split(r"[.!?;:,…]|\b(?:mais|but|et|and)\b", _plain(text), flags=re.I)]
    said = [p for p in parts if p and not SORRY.search(p)]
    return bool(said) and all(FAILS.search(p) for p in said) and not claims(text)


# How often the model is sent back to a request the screen shows unfinished, and
# how long it has to answer before the person is told.
PUSHES, PUSH_WAIT_S = 2, 15.0
CLOSES = re.compile(r"\b(?:alt\+f4|(?:ctrl|cmd)\+(?:shift\+)?[wq])\b", re.IGNORECASE)


@dataclass
class Request:
    """What the person asked, and what was done for it since."""

    turn: int = 0
    first: int = 0  # their utterance it starts at: an answer or a correction goes with what came before
    effects: list[str] = field(default_factory=list)  # what the screen must show
    acts: int = 0
    blocked: bool = False  # the last act did not run whole
    asked: bool = False  # the model asked them something
    pushed: int = 0  # how often the model was sent back to it
    closes: bool = False  # it closed a window: done again, it would close the next one
    verdict: str = ""  # done | partial | unverified | blocked | stopped
    before: Request | None = None  # the one a noise may have cut in two


@dataclass
class Reply:
    turn: int = 0
    text: str = ""
    audio: list[bytes] = field(default_factory=list)
    called: bool = False  # it called a tool: the result comes in a later one


class Announcer:
    """Holds the replies of one LiveAgent until they may leave."""

    def __init__(self, agent: LiveAgent, verifier: Decider | None = None):
        self.a = agent
        self.verifier = verifier
        self.said: dict[int, str] = {}
        self.request = Request()
        self.reply = Reply()
        self.job = ""  # the delegated one: running | done | failed
        self.judging: asyncio.Task | None = None

    # ------------------------------------------------- what the agent tells it
    def heard(self, turn: int, said: str) -> None:
        """Their words, once transcribed: maybe after the act that answers them."""
        if self.a.duplex:  # utterances are not counted there
            if self.request.verdict:
                self.request = Request(0, 0)
                self.said.clear()
            turn = 0
        self.said[turn] = f"{self.said.get(turn, '')} {said}".strip()
        if self.job in ("done", "failed"):
            self.job = ""

    def acting(self, turn: int, expect: str | list[str] | None, lines: str | list[str] = "") -> None:
        r = self._at(turn)
        r.closes |= bool(CLOSES.search(str(lines)))
        if r.verdict:  # it goes on after an answer
            r.verdict = ""
        for what in [expect] if isinstance(expect, str) else expect or ():
            what = plain_note(str(what))[:160]
            if what and what not in r.effects:
                r.effects.append(what)

    def acted(self, result: dict) -> None:
        r = self.request
        r.blocked = not result.get("ok")
        r.acts += bool(result.get("done"))

    def stop(self) -> None:
        self.reply = Reply()
        self.request.verdict = "stopped"
        self.job = ""

    def may_say(self, text: str) -> bool:
        """Whether a tool may write this on the screen now."""
        r = self.request
        if r.verdict == "done" or asks(text):
            return True
        return not claims(text) and not (r.acts and not r.verdict) and self.job != "running"

    # ------------------------------------------------------------- the replies
    def part(self, ev: LiveEvent) -> None:
        if ev.kind == "audio_out":
            self.reply.audio.append(ev.audio)
        else:
            self.reply.text += ev.text

    def called(self) -> None:
        """What was said before a tool call was said before it ran."""
        self.reply = Reply(called=True)

    def drop(self) -> None:
        self.reply = Reply()

    def ended(self) -> None:
        reply, self.reply = self.reply, Reply()
        a = self.a
        reply.turn = a.turn - (a.turn in a.open and a.turn not in a.ended)
        r = self.request
        if not reply.text.strip() and not reply.audio and (reply.called or not r.acts or r.verdict):
            return
        if self.judging is not None:
            self.judging.cancel()  # the newest reply is the one that counts
        self.judging = asyncio.create_task(self._judge(reply))
        a.tasks.add(self.judging)
        self.judging.add_done_callback(a.tasks.discard)

    # ------------------------------------------------------------- the verdict
    def _at(self, turn: int) -> Request:
        r = self.request
        if turn > r.turn:
            open_ = r.asked or (r.acts and not r.verdict)
            self.request = Request(turn, r.first if open_ else turn, before=r if open_ else None)
        return self.request

    def _words(self, r: Request) -> list[str]:
        return [self.said[t] for t in range(r.first, r.turn + 1) if t in self.said][-3:]

    async def _judge(self, reply: Reply) -> None:
        a = self.a
        text = reply.text.strip()
        # A tool of the same reply still runs: what it says is about the result.
        while any(not t.done() for t in a._tool_tasks.values()):
            await asyncio.sleep(0.02)
        if self.job:
            if asks(text) or admits(text) or self.job == "done":
                self.request.asked = asks(text)
                await self._release(reply)
            elif self.job == "running":
                await a.s.emit("say", text=WORKING)
            if self.job != "running":
                self.job = ""  # its end was told once
            return
        if reply.turn > self.request.turn:
            # An answer to newer words, or to a noise: only the words tell.
            while reply.turn in a.open:
                await asyncio.sleep(0.02)
            if reply.turn in self.said:
                self._at(reply.turn)
        r = self.request
        if r.verdict == "stopped":
            return
        if asks(text):
            r.asked = True
            return await self._release(reply)
        if admits(text):
            if r.acts or r.blocked:
                r.verdict = "blocked"
            return await self._release(reply)
        if r.verdict:
            if r.verdict == "done":
                await self._release(reply)
            return
        if r.blocked:
            r.verdict = "blocked"
            return await self._tell(RunResult("unverified", " ".join(self._words(r)[-1:])))
        if not r.acts or a.s.mode == "dry-run":
            if text and not claims(text):
                return await self._release(reply)
            return await self._tell(RunResult("unverified", self.said.get(reply.turn, "")))
        began, acts = time.monotonic(), r.acts
        result = await self._look(r)
        if r is not self.request or r.acts != acts or r.verdict:
            return  # it acted again meanwhile, or was stopped
        a._say(f"verdict: {result.status} in {(time.monotonic() - began) * 1000:.0f} ms")
        if await self._push(r, result):
            await asyncio.sleep(PUSH_WAIT_S)  # its next reply ends this wait
            if (
                r is not self.request
                or r.acts != acts
                or r.verdict
                or any(not t.done() for t in a._tool_tasks.values())
            ):
                return
        r.verdict = result.status
        if result.status != "done":
            await self._tell(result)
        elif text or reply.audio:
            await self._release(reply)
        else:
            await a.s.emit("say", text=f"Done: {result.summary}"[:300])

    async def _push(self, r: Request, result: RunResult) -> bool:
        """Send the model back to work: it answered while the screen still
        lacks a result (a page opened, its first video never clicked)."""
        a = self.a
        if a.duplex or a.heard_stop or a.open or a.turn > r.turn or r.pushed >= PUSHES or self.verifier is None:
            return False
        if r.closes or (r.effects and not result.missing):
            return False  # could not tell: doing it again could do it twice
        r.pushed += 1
        lacks = f"The screen does not show yet: {'; '.join(result.missing)}" if r.effects else "You named no result"
        try:
            await a.backend.send_text(
                f"[Freefall note] {lacks}. The user heard nothing from you. Look at the newest frame and go on now "
                "with act: only the steps still missing, another way if the last one changed nothing; never repeat "
                "what worked. If you cannot, say in a few words what did not work."
            )
        except Exception as exc:
            a.metrics.errors.append(f"push: {type(exc).__name__}")
            return False
        return True

    async def _look(self, r: Request) -> RunResult:
        """Ask the checker about the screen the last act left, within VERIFY_S."""
        a, s = self.a, self.a.s
        end = time.monotonic() + VERIFY_S
        while r.turn in a.open and time.monotonic() < end:
            await asyncio.sleep(0.02)
        if r.before is not None and r.turn not in self.said:  # only a noise came between them
            r.effects = r.before.effects + [e for e in r.effects if e not in r.before.effects]
        r.before = None
        words, effects = self._words(r), r.effects[:MAX_EXPECTED]
        nobody = RunResult("unverified", " ".join(words[-1:]), unclear=list(r.effects))
        if not words or not effects or self.verifier is None:
            return nobody
        await asyncio.sleep(max(0.0, min(VERIFY_S, a.last_act_t + a.settle_s - s.clock.now())))
        seq = 0
        result = nobody
        # The page may be slow: one more look, once the screen changed.
        for _look in range(2):
            frame = await s.ring.wait_for(
                lambda f, seq=seq: (
                    (f.seq > seq if seq else shows_after(f, a.last_act_t, s.act_client_t)) and not a.frame_held(f)
                ),
                max(0.0, end - time.monotonic()),
                poll=0.05,
            )
            newest = s.ring.newest()
            if frame is None or a.frame_held(newest):
                break
            frame, seq = newest, newest.seq
            result = await self._ask(words, effects, frame, end - time.monotonic()) or result
            if result.status == "done":
                break
        result.summary = nobody.summary
        result.unclear += r.effects[MAX_EXPECTED:]
        if result.unclear and result.status == "done":
            result.status = "partial"
        return result

    async def _ask(self, words, effects, frame, seconds) -> RunResult | None:
        names = {f"result_{i}": what for i, what in enumerate(effects)}
        questions = [step_done(), *(result_shown(n, what) for n, what in names.items())]
        text = f"Task: {' / '.join(words)}\nExpected effect: {'; '.join(effects)}"
        try:
            async with asyncio.timeout(max(0.0, seconds)):
                answers = await self.verifier.decide(questions, text=text, images=[frame])
        except Exception as exc:
            self.a.metrics.errors.append(f"verdict: {type(exc).__name__}")
            return None
        self.a.metrics.decisions += 1
        p = {x.name: x.probability for x in answers or () if x.probability is not None}
        if len(p) < len(questions):
            return None
        result = RunResult("unverified")
        for name, what in names.items():
            side = result.seen if p[name] >= SEEN_YES else result.missing if p[name] <= SEEN_NO else result.unclear
            side.append(what)
        if result.seen and (result.missing or result.unclear):
            result.status = "partial"
        elif not result.missing and not result.unclear and p["step_done"] >= SEEN_YES:
            result.status = "done"
        return result

    # ---------------------------------------------------------------- the ways out
    async def _tell(self, result: RunResult) -> None:
        from ..server.session import failure_note

        if self.a.heard_stop:
            return
        await self.a.s.emit("say", text=failure_note(result, "Not verified"))

    async def _release(self, reply: Reply) -> None:
        a = self.a
        if a.heard_stop:
            return
        text = reply.text.strip()
        if text:
            a.trace.append({"t": round(a.s.clock.now(), 3), "agent": text[-200:]})
            await a.s.emit("live.transcript", role="agent", text=text[-400:], final=True)
        if a.turn > reply.turn and max(a.worded, *a.open, 0) > reply.turn:
            return  # they speak, or spoke, since: the text is enough
        for pcm in reply.audio:
            await a.play(pcm)
