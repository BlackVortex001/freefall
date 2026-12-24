"""Music and volume keys: known off macOS, run without a question, and never
with a modifier that would make them something else."""

import sys
from types import SimpleNamespace

import pytest

from freefall.act import events, keys
from freefall.act.windows import EXTENDED_VKS, VK_NAMES
from freefall.commands import Command, parse_line
from freefall.live.agent import live_prompt
from freefall.safety.gate import SOUND_KEYS, SafetyGate
from brain_host import as_brain_host


@pytest.mark.parametrize("key", sorted(SOUND_KEYS))
def test_a_sound_key_runs_without_a_question(monkeypatch, key):
    as_brain_host(monkeypatch, "windows")
    cmd = parse_line(f"press {key}")
    assert isinstance(cmd, Command)
    gate = SafetyGate(decider=None, platform="windows")
    assert not gate.needs_risk_check(cmd)
    assert gate.needs_risk_check(parse_line(f"press ctrl+{key}"))
    down, up = events.plan_events(cmd, None, events.HeldState())
    assert (down.key, up.key) == (key, key)


def test_music_keys_by_platform(monkeypatch):
    assert {VK_NAMES[k] for k in keys.MEDIA_KEYS} == {0xB0, 0xB1, 0xB3} <= EXTENDED_VKS
    for platform, known in (("win32", True), ("linux", True), ("darwin", False)):
        monkeypatch.setattr(keys, "sys", SimpleNamespace(platform=platform))
        assert all((keys.normalize_key(k) == k) is known for k in keys.MEDIA_KEYS)
        monkeypatch.setattr(sys, "platform", platform)
        assert ("playpause" in live_prompt()) is known
        assert "volumeup" in live_prompt()
        assert ("In a spreadsheet (Excel)" in live_prompt()) is (platform == "win32")
