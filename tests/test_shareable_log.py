"""The brain's lines on stderr go to a log that is shared: ids, times,
outcomes and known codes, never what was asked, said, typed or answered."""

import asyncio
import re
from pathlib import Path
from types import SimpleNamespace

import pytest

from freefall.redact import LOG_CODES, log_code
from freefall.server import session

M = "MARKER-7f3a"


def test_a_failure_is_named_by_its_codes_only():
    exc = ValueError(f"HTTP 401 invalid_api_key: sk-{M} for {M} at https://x.test/{M}")
    assert log_code(exc) == "ValueError HTTP 401 invalid_api_key"
    assert log_code(M) == "unknown cause"


def test_the_app_knows_the_same_codes():
    rust = (Path(__file__).parents[1] / "clients/windows/src/journal.rs").read_text(encoding="utf-8")
    listed = rust[rust.index("const CODES") :]
    assert LOG_CODES == set(re.findall(r'"([^"]+)"', listed[: listed.index("];")]))


@pytest.mark.parametrize("how", ["audio", "crash"])
def test_a_provider_error_leaves_no_text_in_the_log(how, capsys):
    async def emit(kind, **data):
        pass

    s = SimpleNamespace(
        emit=emit, stopped=set(), tasks=SimpleNamespace(note=lambda *a: None), cfg=None, last_error=None
    )
    exc = RuntimeError(f"HTTP 500 {M}")
    if how == "audio":
        asyncio.run(session.Session.audio_error(s, "Transcription failed.", f"RuntimeError: {exc}"))
    else:
        asyncio.run(session.Session.task_crashed(s, SimpleNamespace(id=3), exc))
    err = capsys.readouterr().err
    assert "HTTP 500" in err and M not in err
