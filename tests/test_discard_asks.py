"""Dropping someone's changes asks every time, like deleting (spec 0.4, S3)."""

import pytest

from freefall.commands import Command
from freefall.decide.local import risky
from freefall.safety.gate import SafetyGate

DROPS = [
    "Don't Save",
    "Don’t save",
    "Do not save",
    "Discard",
    "Discard changes",
    "Ne pas enregistrer",
    "Ignorer les modifications",
    "Abandonner les modifications",
    "Annuler les modifications",
    "Vider la corbeille",
]


@pytest.mark.parametrize("name", DROPS)
def test_a_button_that_drops_changes_always_asks(name):
    click = Command("click", {"x": 1, "y": 2}, raw="click 1 2")
    button = {"role": "button", "title": name}
    assert SafetyGate.floor(click, targets=[button]), name


@pytest.mark.parametrize("name", ["Save", "Enregistrer", "Annuler", "Cancel", "Ignorer", "Save changes", "Discord"])
def test_saving_and_going_back_do_not(name):
    assert not risky(name)


@pytest.mark.parametrize(
    ("answer", "question", "asks"),
    [
        ("No", "Save changes to Book1?", True),
        ("Non", "Voulez-vous enregistrer les modifications ?", True),
        ("Annuler", "Voulez-vous enregistrer les modifications ?", False),
        ("No", "Show tips?", False),
    ],
)
def test_no_to_a_save_question_drops_the_changes(answer, question, asks):
    click = Command("click", {"x": 1, "y": 2}, raw="click 1 2")
    button = {"role": "button", "title": answer, "dialog": question}
    assert bool(SafetyGate.floor(click, targets=[button])) is asks
