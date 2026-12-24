"""Each paid call says once what it cost (spend.py)."""

import asyncio
from types import SimpleNamespace

import pytest

from freefall import spend
from freefall.decide.base import Question
from freefall.decide.structured import StructuredDecider


@pytest.fixture
def lines(monkeypatch):
    said = []
    monkeypatch.setattr(spend, "sink", said.append)
    return said


class Paid:
    name = "openai:gpt-6.1-terra"

    def __init__(self, tokens, fails=False):
        self.timing, self.tokens, self.fails = SimpleNamespace(), tokens, fails

    async def stream(self, messages, images=(), max_tokens=0):
        self.timing = SimpleNamespace(input_tokens=self.tokens[0], output_tokens=self.tokens[1])
        yield "{}"
        if self.fails:
            raise RuntimeError("cut")


def ask(provider):
    try:
        asyncio.run(StructuredDecider(provider).decide([Question("q", "predicate", "done?")]))
    except (RuntimeError, ValueError):
        pass  # only what it cost matters here


def test_a_call_says_its_price_also_when_it_fails(lines):
    ask(Paid((1_000_000, 100_000)))
    ask(Paid((1000, 0), fails=True))
    ask(Paid((None, None)))
    assert lines == [
        "cost: verification openai: 1000000 in, 100000 out, $1.500000 estimated",
        "cost: verification openai: 1000 in, 0 out, $0.001000 estimated",
        "cost: verification openai: tokens unknown, price unknown",
    ]


def test_speech_live_and_an_unknown_model(lines):
    spend.speech("openai:gpt-transcribe", 60)
    spend.live("openai-realtime:gpt-realtime-2.1", 21000, 0.09)
    spend.speech("gemini:new-model", 2)
    provider = Paid((10, 1))
    spend.call("planning", provider, provider.timing)  # nothing was asked
    assert lines == [
        "cost: transcription openai: 60.0 s, $0.004500 estimated",
        "cost: live openai: 21000 tokens, $0.090000 estimated",
        "cost: transcription gemini: 2.0 s, price unknown",
    ]
