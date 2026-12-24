"""A phrase typed right after a click waits for the client to say what has
focus, instead of asking the person (its spaces could press a button)."""

import asyncio

from brain_host import as_brain_host
from test_companion import FIELD_FOCUS, ack, client, send, until

from freefall.commands import parse_line
from freefall.safety.gate import SafetyGate


def typed_after_click(focus):
    async def run():
        async with client() as (ws, s):
            await send(ws, "client.state", held=[])  # this client reports its state
            job = asyncio.create_task(s.live_act(["click 10 10"]))
            c = (await until(ws, "computer.commands"))["cmds"][0]
            await ack(ws, c)
            await job
            job = asyncio.create_task(s.live_act(['type "Celine Dion"']))
            await asyncio.sleep(1.3)
            field = {**FIELD_FOCUS, "ax_focus": {**focus, "after_cmd": c["cmd_id"]}} if focus else dict(held=[])
            await send(ws, "client.state", **field)
            await ack(ws, (await until(ws, "computer.commands"))["cmds"][0])
            return await job

    return asyncio.run(run())


def test_a_phrase_in_the_clicked_field_does_not_ask():
    assert typed_after_click(dict(role="combobox", title="")) == ['type "Celine Dion" (ok)']


def test_return_in_a_field_without_a_name_always_asks(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    # Windows sends no name: Return may send a message.
    gate = SafetyGate(None, platform="windows")
    field = dict(role="combobox", title="")
    v = asyncio.run(gate.assess(parse_line("press return"), targets=[field]))
    assert v.action == "confirm" and v.reason.startswith("the focused element is ")


def test_an_unknown_focus_still_asks():
    assert typed_after_click(None) == ['type "Celine Dion" (ok, would ask user)']
