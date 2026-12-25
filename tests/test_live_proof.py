"""What Live says about an act reaches the speaker and the screen only once the
screen showed it (lot 5, FF-01). Judged by what leaves for the app."""

import asyncio
import time

import pytest

from freefall.live.agent import LiveAgent
from freefall.live.base import LiveEvent
from freefall.live.fake import FakeLiveBackend
from freefall.live.proof import admits, asks, claims
from freefall.types import Frame
from test_live import jpeg, local_session
from test_proof_of_result import NO, UNSURE, YES, Eyes

SUM = ["A1 to A3 show 10, 20, 30", "A4 shows the sum 60"]
VOICE = bytes(4800)


class Desk:
    """A Windows session whose model is played by the test."""

    def __init__(self, monkeypatch, eyes, *, frames=True):
        monkeypatch.setattr("freefall.live.proof.VERIFY_S", 0.6)
        monkeypatch.setattr("freefall.live.proof.LOOK_S", 0.6)
        monkeypatch.setattr("freefall.live.proof.PUSH_WAIT_S", 0.0)  # a model that stays silent
        monkeypatch.setattr("freefall.live.agent.SETTLE_S", 0.0)
        self.s, _ = local_session()
        self.s.platform, self.s.mode, self.s.local = "windows", "drive", False
        self.frames, self.n = frames, 0
        self.heard, self.shown = [], []  # what the person hears, and reads

        async def emit(kind, **d):
            if kind == "say" or (kind == "live.transcript" and d["role"] == "agent"):
                self.shown.append(d["text"])

        async def emit_media(kind, pcm):
            self.heard.append(pcm)

        async def live_act(lines, named=""):
            if self.frames:
                asyncio.get_running_loop().call_later(0.02, self.picture)
            return [f"{lines[0]} (ok)"]

        self.s.emit, self.s.emit_media, self.s.live_act = emit, emit_media, live_act
        self.a = LiveAgent(self.s, FakeLiveBackend(), None, None, speak=True, verifier=eyes)
        self.s.live = self.a

    def picture(self):
        self.s.ring.push(Frame(jpeg(64, 40), 64, 40, self.s.clock.now(), meta={}))

    async def on(self, kind, **kw):
        await self.a._on_event(LiveEvent(kind, **kw))

    async def person(self, words):
        self.n += 1
        uid = f"u{self.n}"
        await self.on("activity", active=True, call_id=uid)
        await self.on("activity", active=False, call_id=uid)
        await self.on("transcript_in", text=words, final=True, call_id=uid)

    async def act(self, *expect, line='type "60"'):
        self.n += 1
        await self.on("tool_call", call_id=f"c{self.n}", name="act", args={"lines": [line], "expect": list(expect)})
        await self.on("turn_complete")

    async def reply(self, text, audio=True):
        if audio:  # the sound first, as it comes
            await self.on("audio_out", audio=VOICE)
        if text:
            await self.on("transcript_out", text=text)
        assert not self.heard, "nothing leaves before the reply is whole"
        await self.on("turn_complete")

    async def end(self):
        async with asyncio.timeout(3):
            while self.a.tasks:
                await asyncio.sleep(0.01)


def play(scenario):
    asyncio.run(asyncio.wait_for(scenario, 10))


def test_a_full_proof_lets_the_reply_out(monkeypatch):
    async def run():
        eyes = Eyes(YES)
        d = Desk(monkeypatch, eyes)
        await d.person("mets 10, 20, 30 et la somme")
        await d.act(SUM[0])
        await d.act(SUM[1])
        await d.reply("C'est fait.")
        await d.end()
        assert d.heard == [VOICE] and d.shown == ["C'est fait."]
        asked = " ".join(eyes.questions[0])
        assert SUM[0] in asked and SUM[1] in asked

    play(run())


@pytest.mark.parametrize(
    "seen, says", [([YES, YES, NO], "Not on screen"), ([YES, YES, UNSURE], "Could not be checked")]
)
def test_a_sum_without_its_formula_is_only_partly_done(monkeypatch, seen, says):
    async def run():
        d = Desk(monkeypatch, Eyes(seen))
        await d.person("mets 10, 20, 30 et la somme")
        await d.act(*SUM)
        await d.reply("C'est fait, le total est 60.")
        await d.end()
        assert not d.heard
        assert len(d.shown) == 1 and d.shown[0].startswith(f"Partly done: {SUM[0]}")
        assert f"{says}: {SUM[1]}" in d.shown[0]

    play(run())


@pytest.mark.parametrize("why", ["old picture", "no checker", "broken checker", "no criteria", "slow checker"])
def test_without_a_proof_it_is_not_verified(monkeypatch, why):
    class Slow(Eyes):
        async def decide(self, *a, **k):
            await asyncio.sleep(5)

    async def run():
        eyes = {"no checker": None, "broken checker": Eyes(RuntimeError("503")), "slow checker": Slow()}.get(
            why, Eyes(YES)
        )
        d = Desk(monkeypatch, eyes, frames=why != "old picture")
        await d.person("mets la somme")
        await d.act(*([] if why == "no criteria" else SUM[1:]))
        began = time.monotonic()
        await d.reply("Voilà, la somme est là.")
        await d.end()
        assert time.monotonic() - began < 2
        assert not d.heard and len(d.shown) == 1 and d.shown[0].startswith("Not verified: mets la somme")

    play(run())


@pytest.mark.parametrize("plays", [True, False])
def test_a_song_that_only_got_searched_is_gone_on_with(monkeypatch, plays):
    """Seen with 0.3.66: the results showed, no video was clicked, and it ended there."""
    song = "the first video plays"

    async def run():
        d = Desk(monkeypatch, Eyes(*[NO] * (1 if plays else 8), YES))
        monkeypatch.setattr("freefall.live.proof.PUSH_WAIT_S", 5.0)
        told = []

        async def send_text(text):
            told.append(text)

        d.a.backend.send_text = send_text

        async def until(n):
            while len(told) < n:
                await asyncio.sleep(0.01)

        await d.person("lance une chanson")
        await d.act(song, line='open "https://www.youtube.com/results?search_query=song"')
        await d.reply("Voilà la chanson.")
        await until(1)
        assert song in told[0] and not d.heard and not d.shown
        await d.act(song, line="press tab")
        await d.reply("La chanson est lancée.")
        if plays:
            await d.end()
            assert len(told) == 1 and d.shown == ["La chanson est lancée."] and d.heard == [VOICE]
            return
        await until(2)
        await d.act(song, line="press return")
        await d.reply("La chanson est lancée.")
        await d.end()
        assert len(told) == 2 and not d.heard and len(d.shown) == 1
        assert d.shown[0].startswith("Not verified: lance une chanson")

    play(run())


def test_a_window_is_never_closed_twice_for_a_doubt(monkeypatch):
    async def run():
        d = Desk(monkeypatch, Eyes(NO))
        told = []

        async def send_text(text):
            told.append(text)

        d.a.backend.send_text = send_text
        await d.person("ferme la calculatrice")
        await d.act("the calculator is closed", line="press alt+f4")
        await d.reply("C'est fermé.")
        await d.end()
        assert not told and d.shown[0].startswith("Not verified")

    play(run())


@pytest.mark.parametrize("opened, waits", [('open "https://www.youtube.com/"', True), ('open "Calculator"', False)])
def test_a_click_waits_for_the_page_just_opened(monkeypatch, opened, waits):
    """Seen with 0.3.66: the first video was looked for 0.3 s after the link opened."""

    async def run():
        d = Desk(monkeypatch, Eyes(YES))
        monkeypatch.setattr("freefall.live.agent.LOAD_S", 0.3)
        monkeypatch.setattr("freefall.live.agent.STILL_S", 0.2)
        looked = []

        async def find(target):
            looked.append(time.monotonic())
            return None

        d.a.resolver = type("R", (), {"find": staticmethod(find)})()
        began = time.monotonic()
        asyncio.get_running_loop().call_later(0.25, d.picture)  # the page, later than its window
        await d.a._act([opened, 'click @"first video"'])
        assert (looked[0] - began >= 0.4) is waits
        await d.a._act(['click @"first video"'])  # only the first aim waits
        assert looked[1] - looked[0] < 0.2

    play(run())


def test_a_stop_during_the_check_is_never_followed_by_a_success(monkeypatch):
    class Late(Eyes):
        async def decide(self, *a, **k):
            looking.set()
            await asyncio.sleep(0.1)
            return await super().decide(*a, **k)

    async def run():
        d = Desk(monkeypatch, Late(YES))
        await d.person("mets la somme")
        await d.act(SUM[1])
        await d.reply("C'est fait.")
        await asyncio.wait_for(looking.wait(), 2)
        await d.s.stop()
        await d.reply("C'est fait.")
        await asyncio.sleep(0.2)
        assert not d.heard and not d.shown

    looking = asyncio.Event()
    play(run())


def test_a_claim_with_nothing_done_never_leaves(monkeypatch):
    async def run():
        d = Desk(monkeypatch, Eyes(YES))
        await d.person("ouvre Excel")
        await d.reply("C'est fait, Excel est ouvert.")
        await d.end()
        assert not d.heard and d.shown == ["Not verified: ouvre Excel"]
        d.shown.clear()
        await d.reply("", audio=True)  # sound nobody wrote down cannot be judged
        await d.end()
        assert not d.heard and d.shown == ["Not verified: ouvre Excel"]

    play(run())


def test_an_answer_and_a_question_still_pass(monkeypatch):
    async def run():
        d = Desk(monkeypatch, Eyes(NO))
        await d.person("quelle est la capitale du Japon")
        await d.reply("C'est Tokyo.")
        await d.end()
        assert d.heard == [VOICE] and d.shown == ["C'est Tokyo."]
        d.heard.clear()
        await d.person("ferme le document")
        await d.act("the document is closed", line="press ctrl+w")
        await d.reply("Tu veux enregistrer le document ?")
        await d.end()
        assert d.heard == [VOICE]

    play(run())


def test_what_was_said_before_the_act_is_not_kept_for_later(monkeypatch):
    async def run():
        d = Desk(monkeypatch, Eyes(YES))
        await d.person("mets la somme")
        await d.on("audio_out", audio=b"early")
        await d.on("transcript_out", text="C'est fait.")
        await d.act(SUM[1])
        await d.reply("La somme est là.")
        await d.end()
        assert d.heard == [VOICE] and d.shown == ["La somme est là."]

    play(run())


def test_a_new_request_does_not_live_on_the_last_proof(monkeypatch):
    async def run():
        d = Desk(monkeypatch, Eyes(YES))
        await d.person("mets la somme")
        await d.act(SUM[1])
        await d.reply("C'est fait.")
        await d.end()
        d.heard.clear(), d.shown.clear()
        await d.person("ferme Excel")
        await d.reply("C'est fait.")
        await d.end()
        assert not d.heard and d.shown == ["Not verified: ferme Excel"]

    play(run())


def test_a_noise_does_not_lose_what_was_to_be_shown(monkeypatch):
    async def run():
        eyes = Eyes([YES, NO, YES])
        d = Desk(monkeypatch, eyes)
        await d.person("mets 10, 20, 30 et la somme")
        await d.act(SUM[0])
        await d.person("")
        await d.act(SUM[1])
        await d.reply("C'est fait.")
        await d.end()
        assert not d.heard and f"Not on screen: {SUM[0]}" in d.shown[0]

    play(run())


@pytest.mark.parametrize("state, leaves", [("done", True), ("stopped", False)])
def test_a_delegated_task_is_announced_as_it_ended(monkeypatch, state, leaves):
    async def run():
        d = Desk(monkeypatch, None)
        await d.person("remplis le tableau")
        over = asyncio.Event()

        async def start(text, user=False):
            d.s.job = asyncio.create_task(over.wait())
            return {"task_id": d.s.tasks.add(text).id, "state": "active"}

        d.s.start = start
        d.s.describe = lambda t: {"state": state, "notes": ["n"]}
        await d.on("tool_call", call_id="t", name="task", args={"op": "delegate", "text": "fill the table"})
        await d.on("turn_complete")
        await asyncio.sleep(0.02)
        await d.reply("C'est fait.")
        await asyncio.sleep(0.05)
        assert not d.heard and d.shown == ["Still working: nothing is checked yet"]
        d.shown.clear()
        over.set()
        await asyncio.sleep(0.05)
        await d.reply("Le tableau est rempli.")
        await d.end()
        assert bool(d.heard) is leaves and bool(d.shown) is leaves

    play(run())


def test_neither_say_nor_draw_announces_it_early(monkeypatch):
    async def run():
        d = Desk(monkeypatch, Eyes(YES))
        await d.person("mets la somme")
        await d.act(SUM[1])
        await asyncio.sleep(0.05)
        assert not (await d.a.tool_say("A4 affiche 60"))["ok"]
        assert not (await d.a.tool_draw(['answer "C\'est fait"']))["ok"]
        assert not d.shown
        await d.reply("C'est fait.")
        await d.end()
        assert (await d.a.tool_say("A4 affiche 60"))["ok"]

    play(run())


def test_which_sentences_claim_ask_or_admit():
    for text in (
        "C’est fait.",
        "J'ai ouvert Excel",
        "Excel est maintenant ouvert.",
        "Done!",
        "I've typed it",
        "The file was saved.",
        "Terminé",
        "Saved.",
        "Saved it as report.xlsx.",
        "Sent!",
        "Notepad ouvert.",
        "Désolé pour l'attente. Fichier enregistré.",
    ):
        assert claims(text) and not asks(text) and not admits(text), text
    for text in ("J'ai bien compris.", "Il est dix heures.", "C'est Tokyo.", "The capital is Tokyo."):
        assert not claims(text), text
    assert asks("Quel montant ?") and asks("Tu veux 10, 20 ou 30 ?")
    assert not asks("A4 affiche 60. Autre chose ?") and not asks("A4 affiche 60, autre chose ?")
    assert admits("Je n'ai pas trouvé Excel.") and admits("I couldn't open it.")
    assert admits("Désolé, je n'ai pas enregistré le fichier.")
    assert not admits("Je n'ai pas vu le menu mais A4 affiche 60.")
    assert not admits("Désolé pour l'attente, A4 contient 60.")
    assert not asks("A4 affiche 60 et que veux-tu ensuite ?")
