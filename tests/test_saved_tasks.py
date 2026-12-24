"""Tasks saved by name in the Windows app (server/saved.py)."""

import asyncio

import pytest

from freefall.live.agent import live_prompt
from freefall.server import saved
from test_steer import Rig, play


@pytest.fixture
def tasks(tmp_path, monkeypatch):
    path = tmp_path / "tasks.txt"
    path.write_text("Ma Musique\topen youtube and play dido\nbroken line\nCafé du matin\topen the news\n", "utf-8")
    monkeypatch.setenv(saved.ENV, str(path))
    return path


@pytest.mark.parametrize(
    "said, request_",
    [
        ("lance ma musique", "open youtube and play dido"),
        ("Lance « Ma musique ».", "open youtube and play dido"),
        ("run the task ma musique", "open youtube and play dido"),
        ("Exécute cafe du matin !", "open the news"),
        ("ma musique", None),
        ("lance ma musique et ferme tout", None),
        ("lance firefox", None),
    ],
)
def test_a_name_gives_its_request(tasks, said, request_):
    assert saved.find(said) == request_


def test_no_list_changes_nothing(tasks, monkeypatch):
    tasks.unlink()
    assert saved.load() == [] and saved.find("lance ma musique") is None
    monkeypatch.delenv(saved.ENV)
    assert saved.find("lance ma musique") is None


def test_live_is_told_there_are_names_but_not_which(tasks):
    assert "saved tasks" in live_prompt(saved_tasks=True)
    assert "saved tasks" not in live_prompt()


def test_the_planner_gets_the_request_not_the_name(tasks, monkeypatch):
    rig = Rig(monkeypatch, ['done "ok"\n'])

    async def scenario():
        await rig.send("input.text.append", text="lance ma musique")
        await asyncio.sleep(0)
        await rig.finish()
        assert "open youtube and play dido" in rig.prompts[0]
        assert "open the news" not in rig.prompts[0]

    play(rig, scenario)
