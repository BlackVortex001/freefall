"""`open` on Windows: offered only to an app that says it runs it (capability
`open`), and only in Drive; macOS and clients without it are unchanged."""

from types import SimpleNamespace

from brain_host import as_brain_host

from freefall.brain.prompt import WINDOWS_OPEN_COMMAND_LINE, system_prompt
from freefall.commands import parse_line
from freefall.safety import SafetyGate
from freefall.server.session import Session


def test_the_windows_prompt_lists_open_only_when_the_app_runs_it():
    plain = system_prompt(platform="windows", app_client=True)
    opens = system_prompt(platform="windows", app_client=True, open_command=True)
    assert opens != plain
    assert WINDOWS_OPEN_COMMAND_LINE in opens
    assert 'open "Name"' not in plain
    assert "browser in front" in opens and "never open it a second time" in opens
    assert "Press win to open Start" in plain and "Press win to open Start" not in opens
    # Guide never acts; macOS and Linux keep their own prompts.
    assert system_prompt(platform="windows", app_client=True, open_command=True, guide=True) == system_prompt(
        platform="windows", app_client=True, guide=True
    )
    for platform in ("macos", "linux"):
        assert system_prompt(platform=platform, app_client=True, open_command=True) == system_prompt(
            platform=platform, app_client=True
        )


def test_the_windows_prompt_has_spreadsheet_and_video_keys():
    for platform, has in (("windows", True), ("macos", False), ("linux", False)):
        prompt = system_prompt(platform=platform)
        assert ("In a spreadsheet" in prompt and "On YouTube" in prompt) is has
        # Seen with 0.3.70: a song was on screen, and it scrolled past it, then searched from the address bar.
        assert ("click its picture or title now: do not scroll" in prompt) is has


def test_the_keys_between_spreadsheet_cells_do_not_ask(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    # Return asks (it can send a message); the prompt names these instead.
    gate = SafetyGate(None, platform="windows")
    for key in ("down", "tab"):
        assert not gate.needs_risk_check(parse_line(f"press {key}")), key
    assert gate.needs_risk_check(parse_line("press return"))


def test_open_off_mac_needs_the_capability_and_drive():
    def opens(mode, local=False, caps=("open",), private=False):
        s = SimpleNamespace(local=local, capabilities=set(caps), private_capture=private)
        return Session.opens_off_mac(s, mode)

    assert opens("drive")
    for mode in ("dry-run", "background", "guide"):
        assert not opens(mode), mode
    assert not opens("drive", caps=("ax.query",)), "no capability"
    assert not opens("drive", local=True), "the brain's own runner"
    assert not opens("drive", private=True), "Private mode shares one app"
