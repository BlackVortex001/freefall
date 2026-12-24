"""Tasks the person saved under a name in the Windows app.

The app keeps the list in a file on the person's computer and gives its path to
the brain it starts. "run my music" becomes the request saved under "my music",
which is then planned from the screen like any typed task: no recorded clicks.
Only the request that runs goes to the model, never the list."""

import os
import re
import unicodedata
from pathlib import Path

ENV = "FREEFALL_SAVED_TASKS"
MAX_BYTES = 256 * 1024
_RUN = re.compile(
    r"(?:lance|lancer|relance|execute|executer|demarre|demarrer|run|start|launch|lanza|ejecuta|inicia|شغل|نفذ) (.+)"
)
_LEAD = re.compile(r"(?:(?:la|ma|the|my|mi) )?(?:tache|task|tarea) ")


def _key(text: str) -> str:
    """As it is said: no accents, case or punctuation (speech adds its own)."""
    plain = "".join(c for c in unicodedata.normalize("NFKD", text) if not unicodedata.combining(c))
    return " ".join(re.sub(r"[\W_]+", " ", plain.casefold()).split())


def load() -> list[tuple[str, str]]:
    """(name, request) of each saved task, one `name<TAB>request` per line."""
    path = os.environ.get(ENV)
    if not path:
        return []
    try:
        with Path(path).open("rb") as f:
            text = f.read(MAX_BYTES).decode("utf-8", "replace")
    except OSError:
        return []
    pairs = (line.split("\t", 1) for line in text.splitlines() if "\t" in line)
    return [(name, request.strip()) for name, request in pairs if _key(name) and request.strip()]


def find(text: str) -> str | None:
    """The request saved under the name that `text` asks to run."""
    said = _RUN.fullmatch(_key(text))
    if not said:
        return None
    wanted = said[1]
    names = {wanted, _LEAD.sub("", wanted, count=1) if _LEAD.match(wanted) else wanted}
    return next((request for name, request in load() if _key(name) in names), None)
