"""Dropping someone's changes asks every time, like deleting (spec 0.4, S3)."""

from types import SimpleNamespace

import pytest

from freefall.brain import Brain
from freefall.commands import Command, parse_line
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
        ("Fermer sans enregistrer", "Voulez-vous enregistrer les modifications ?", True),
        ("Quitter sans enregistrer", "", True),
        ("Abandonner", "Voulez-vous enregistrer les modifications ?", True),
        ("Continue without saving", "Save changes?", True),
        ("Enregistrer", "Voulez-vous enregistrer les modifications ?", False),
        ("&Save", "Save changes to Book1?", False),
        ("Yes", "Save changes to Book1?", False),
        ("Oui", "Modifications non enregistrées. Quitter ?", True),
        ("Continue", "You have unsaved changes.", True),
    ],
)
def test_no_to_a_save_question_drops_the_changes(answer, question, asks):
    click = Command("click", {"x": 1, "y": 2}, raw="click 1 2")
    button = {"role": "button", "title": answer, "dialog": question}
    assert bool(SafetyGate.floor(click, targets=[button])) is asks


@pytest.mark.parametrize(
    ("line", "asks"),
    [("press n", True), ("press alt+n", True), ('type "n"', True), ("press escape", False), ('type "note"', False)],
)
def test_a_letter_that_can_answer_the_save_question_asks(line, asks):
    ask = "Voulez-vous enregistrer les modifications ?"
    elements = {i: {"role": "button", "title": n, "dialog": ask} for i, n in enumerate(["Enregistrer", "Non"])}
    brain = Brain.__new__(Brain)
    brain.table, brain._planned_held, brain._plan_app = SimpleNamespace(elements=elements), set(), None
    brain._focus, brain._client_stale, brain.named_target, brain._pointer_at = None, False, "", None
    brain.clicks_keep_app = lambda: False
    cmd = parse_line(line)
    assert bool(SafetyGate.floor(cmd, targets=brain._plan(cmd)["targets"])) is asks
