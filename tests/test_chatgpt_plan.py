"""Sign in with ChatGPT and `chatgpt-plan:`, against a fake OpenAI."""

import asyncio
import json
import stat
import sys
import time
from urllib.parse import parse_qs, urlsplit

import httpx
import jwt
import pytest
from cryptography.hazmat.primitives.asymmetric import rsa

from freefall import cli
from freefall.config import Config
from freefall.providers import chatgpt_plan as cp
from freefall.providers import get_provider
from freefall.providers.base import Frame, Message, ProviderError, blip_delay, next_step

FRAME = Frame(b"jpg", 1, 1, 0.0)
KEY = rsa.generate_private_key(public_exponent=65537, key_size=2048)
OTHER_KEY = rsa.generate_private_key(public_exponent=65537, key_size=2048)


class FakeOpenAI:
    def __init__(self):
        self.calls = []
        self.query = {}
        self.claims = {}
        self.key = KEY
        self.scope = cp.SCOPES
        self.refresh = None  # (status, json) in place of a renewed token
        self.responses = []  # (status, body) per call to /responses
        self.models = (200, {"models": [{"slug": "gpt-a", "visibility": "list"}, {"slug": "x", "visibility": "hide"}]})
        self.serial = 0

    def tokens(self):
        self.serial += 1
        return {"access_token": f"access-{self.serial}", "refresh_token": f"refresh-{self.serial}", "expires_in": 3600}

    def handle(self, request):
        url, form = str(request.url), {}
        if request.headers.get("content-type", "").startswith("application/x-www-form"):
            form = {k: v[0] for k, v in parse_qs(request.content.decode()).items()}
        self.calls.append((url, form, request))
        if url == cp.TOKEN and form["grant_type"] == "authorization_code":
            now = int(time.time())
            claims = {
                "iss": cp.ISSUER,
                "aud": form["client_id"],
                "sub": "user-1",
                "iat": now,
                "exp": now + 600,
                "nonce": self.query["nonce"],
                "email": "zoé@example.com",
            } | self.claims
            id_token = jwt.encode(claims, self.key, algorithm="RS256", headers={"kid": "k1"})
            return httpx.Response(200, json=self.tokens() | {"id_token": id_token, "scope": self.scope})
        if url == cp.TOKEN:
            return (
                httpx.Response(self.refresh[0], json=self.refresh[1])
                if self.refresh
                else httpx.Response(200, json=self.tokens())
            )
        if url == cp.JWKS:
            jwk = json.loads(jwt.algorithms.RSAAlgorithm.to_jwk(KEY.public_key())) | {"kid": "k1", "alg": "RS256"}
            return httpx.Response(200, json={"keys": [jwk]})
        if url == cp.REVOKE:
            return httpx.Response(200)
        if url == f"{cp.API}/models":
            return httpx.Response(self.models[0], json=self.models[1])
        assert url == f"{cp.API}/responses"
        status, body = self.responses.pop(0)
        return httpx.Response(status, content=body.encode())

    def browser(self, **changes):
        def open_browser(url):
            assert url.startswith(cp.AUTHORIZE + "?")
            self.query = {k: v[0] for k, v in parse_qs(urlsplit(url).query).items()}
            answer = {"code": "c0de", "state": self.query["state"], "iss": cp.ISSUER, "client_id": "oaiapp_1"} | changes
            httpx.get(self.query["redirect_uri"], params={k: v for k, v in answer.items() if v}, trust_env=False)
            return True

        return open_browser


@pytest.fixture
def openai(monkeypatch):
    fake = FakeOpenAI()
    transport = httpx.MockTransport(fake.handle)
    monkeypatch.setattr(cp.Plan, "_http", lambda self: httpx.Client(transport=transport))
    real = httpx.AsyncClient
    monkeypatch.setattr(httpx, "AsyncClient", lambda **kw: real(transport=transport))
    monkeypatch.setenv("OPENAI_API_KEY", "sk-never-used-here")
    return fake


@pytest.fixture
def plan(tmp_path):
    return cp.Plan(tmp_path / "data" / "chatgpt-plan.json")


def say(plan, **kw):
    messages = [Message("system", "Rules"), Message("user", "Hi")]

    async def run():
        return "".join([t async for t in cp.ChatGPTPlanProvider("gpt-a", plan).stream(messages, **kw)])

    return asyncio.run(run())


def sse(*events):
    return "".join(f"data: {json.dumps(e)}\n\n" for e in events)


OK = (
    200,
    sse(
        {"type": "response.output_text.delta", "delta": "ok"},
        {"type": "response.completed", "response": {"usage": {}}},
    ),
)


def test_first_sign_in_registers_and_keeps_the_sign_in_private(openai, plan):
    assert plan.sign_in(openai.browser()) == ""
    q = openai.query
    assert q["client_id"] == "dynamic_agent_client" and q["agent_name_hint"] == "Freefall"
    assert q["ext_agent_host_id"].startswith("urn:uuid:") and q["redirect_uri"].startswith("http://127.0.0.1:")
    assert q["code_challenge_method"] == "S256" and cp.PLAN_SCOPE in q["scope"]
    form = openai.calls[0][1]
    assert form["client_id"] == "oaiapp_1" and form["redirect_uri"] == q["redirect_uri"] and "client_secret" not in form
    assert plan.signed_in() and plan.about() == [("account", "zoé@example.com"), ("model", "gpt-a")]
    if sys.platform == "win32":
        assert "refresh-1" not in plan.path.read_text()
    else:
        assert stat.S_IMODE(plan.path.stat().st_mode) == 0o600


def test_signing_in_again_reuses_the_registration(openai, plan):
    plan.sign_in(openai.browser())
    host = openai.query["ext_agent_host_id"]
    assert plan.sign_out() == "" and not plan.signed_in()
    assert openai.calls[-1][0] == cp.REVOKE and openai.calls[-1][1]["token"] == "refresh-1"
    assert "zoé" not in plan.path.read_text(encoding="utf-8")
    plan.sign_in(openai.browser(client_id=None))
    assert openai.query["client_id"] == "oaiapp_1" and openai.query["ext_agent_host_id"] == host
    assert "agent_name_hint" not in openai.query
    with pytest.raises(ProviderError, match="another one"):
        plan.sign_in(openai.browser(client_id="oaiapp_2"))


@pytest.mark.parametrize(
    "changes, why",
    [
        ({"code": None, "error": "access_denied"}, "cancelled"),
        ({"code": None, "error": "<b>x"}, "unknown error"),
        ({"iss": "https://evil.example"}, "another issuer"),
        ({"client_id": None}, "names no app"),
    ],
)
def test_a_bad_answer_signs_nobody_in(openai, plan, changes, why):
    with pytest.raises(ProviderError, match=why):
        plan.sign_in(openai.browser(**changes))
    assert not plan.signed_in() and openai.calls == []


def test_an_answer_with_another_state_is_ignored(openai, plan):
    with pytest.raises(ProviderError, match="no answer"):
        plan.sign_in(openai.browser(state="guess"), wait=0.2)
    assert openai.calls == []


@pytest.mark.parametrize(
    "claims", [{"nonce": "old"}, {"aud": "oaiapp_9"}, {"iss": "https://evil.example"}, {"exp": 1}, None]
)
def test_an_identity_that_does_not_verify_signs_nobody_in(openai, plan, claims):
    if claims is None:
        openai.key = OTHER_KEY
    else:
        openai.claims = claims
    with pytest.raises(ProviderError, match="could not be verified"):
        plan.sign_in(openai.browser())
    assert not plan.signed_in()


def test_plan_use_not_granted(openai, plan):
    openai.scope = "openid email"
    with pytest.raises(ProviderError, match="was not allowed"):
        plan.sign_in(openai.browser())
    assert not plan.signed_in()


def test_a_model_list_that_fails_does_not_undo_the_sign_in(openai, plan):
    openai.models = (403, {"detail": {"code": "subscription_sharing_user_not_eligible"}})
    assert "cannot use its plan" in plan.sign_in(openai.browser())
    assert plan.signed_in()
    openai.models = (200, {"models": [{"slug": "gpt-a", "visibility": "list"}]})
    assert plan.refresh_models() == "" and ("model", "gpt-a") in plan.about()


def test_a_model_list_error_never_repeats_the_token(openai, plan):
    openai.models = (400, {"detail": "bad token access-1"})
    note = plan.sign_in(openai.browser())
    assert "HTTP 400" in note and "access-1" not in note


@pytest.mark.parametrize("tokens", [{"access": "", "refresh": "r", "expires_at": 9e9}, {"access": "a"}, []])
def test_a_damaged_sign_in_never_falls_back_to_the_api_key(openai, plan, tokens):
    plan.sign_in(openai.browser())
    state = json.loads(plan.path.read_text(encoding="utf-8")) | {"tokens": cp._seal(json.dumps(tokens))}
    plan.path.write_text(json.dumps(state), encoding="utf-8")
    calls = len(openai.calls)
    with pytest.raises(ProviderError, match="Not signed in"):
        say(plan)
    assert len(openai.calls) == calls


def test_a_busy_plan_service_is_tried_again_by_the_caller(openai, plan):
    plan.sign_in(openai.browser())
    openai.responses = [(503, '{"detail": {"code": "subscription_sharing_usage_unavailable"}}')]
    with pytest.raises(ProviderError, match="cannot check") as busy:
        say(plan)
    assert blip_delay(busy.value)


def test_the_request_is_one_the_plan_accepts(openai, plan):
    plan.sign_in(openai.browser())
    openai.responses = [OK]
    assert say(plan, images=[FRAME]) == "ok"
    request = openai.calls[-1][2]
    body = json.loads(request.content)
    assert request.headers["authorization"] == "Bearer access-1"
    assert set(body) == {"model", "input", "stream", "store", "instructions"} and body["store"] is False
    assert body["instructions"] == "Rules" and [i["role"] for i in body["input"]] == ["user"]


def test_an_expiring_token_is_renewed_and_rotated(openai, plan, monkeypatch):
    plan.sign_in(openai.browser())
    later = time.time() + 3590
    monkeypatch.setattr(cp.time, "time", lambda: later)
    assert plan.access_token() == "access-2"
    assert openai.calls[-1][1] == {
        "grant_type": "refresh_token",
        "client_id": "oaiapp_1",
        "refresh_token": "refresh-1",
        "resource": cp.API,
    }
    assert plan.access_token("access-2") == "access-3" and openai.calls[-1][1]["refresh_token"] == "refresh-2"


def test_a_refused_token_is_renewed_once(openai, plan):
    plan.sign_in(openai.browser())
    openai.responses = [(401, '{"detail": "expired"}'), OK]
    assert say(plan) == "ok"
    openai.responses = [(401, "{}"), (401, "{}")]
    with pytest.raises(ProviderError, match="has ended"):
        say(plan)


def test_an_ended_sign_in_is_forgotten_and_a_busy_server_is_not(openai, plan):
    plan.sign_in(openai.browser())
    openai.refresh = (503, {})
    with pytest.raises(ProviderError) as busy:
        plan.access_token("access-1")
    assert blip_delay(busy.value) and plan.signed_in()
    openai.refresh = (400, {"error": "invalid_grant", "error_description": "refresh-1"})
    with pytest.raises(ProviderError, match="has ended"):
        plan.access_token("access-1")
    assert not plan.signed_in()
    with pytest.raises(ProviderError, match="Not signed in"):
        say(plan)


def test_the_usage_limit_is_said_plainly_and_not_retried(openai, plan):
    plan.sign_in(openai.browser())
    code = "subscription_sharing_usage_limit_exceeded"
    failed = sse({"type": "response.failed", "response": {"error": {"code": code, "message": "m" * 300}}})
    top = sse({"type": "error", "code": code, "message": "m"})
    for reply in [(200, top), (429, json.dumps({"detail": {"code": code, "message": "no"}})), (200, failed)]:
        openai.responses = [reply]
        with pytest.raises(ProviderError, match="usage limit reached") as limit:
            say(plan)
        assert cp.USAGE_URL in str(limit.value)
        assert blip_delay(limit.value) is None and next_step(limit.value) is None


def test_the_command_prints_what_the_app_reads(openai, tmp_path, monkeypatch, capfdbinary):
    monkeypatch.setenv("FREEFALL_DATA_DIR", str(tmp_path))
    assert cli.main(["chatgpt", "status"]) == 0
    assert capfdbinary.readouterr().out == b"signed_in=false\n"
    cp.Plan(tmp_path / "chatgpt-plan.json").sign_in(openai.browser())
    assert cli.main(["chatgpt", "status"]) == 0
    assert capfdbinary.readouterr().out.decode() == "signed_in=true\naccount=zoé@example.com\nmodel=gpt-a\n"
    assert cli.main(["chatgpt", "logout"]) == 0
    monkeypatch.setattr(cp.webbrowser, "open", openai.browser(error="access_denied", code=None))
    monkeypatch.setattr(cp.Plan.sign_in, "__defaults__", (cp.webbrowser.open, 5))
    assert cli.main(["chatgpt", "login"]) == 1
    assert b"error: ChatGPT sign-in was cancelled." in capfdbinary.readouterr().err


def test_the_provider_is_found_by_name(tmp_path):
    provider = get_provider("chatgpt-plan:gpt-a", Config(data_dir=str(tmp_path)))
    assert provider.name == "chatgpt-plan:gpt-a" and provider.supports_images


@pytest.mark.skipif(sys.platform != "win32", reason="DPAPI")
def test_windows_seals_for_the_user():
    sealed = cp._seal("refresh-é")
    assert "refresh" not in sealed and cp._unseal(sealed) == "refresh-é"


def test_the_command_ends_well_while_the_app_holds_its_stdin(tmp_path):
    import os
    import subprocess

    env = dict(os.environ, FREEFALL_EXIT_WITH_APP="1", FREEFALL_DATA_DIR=str(tmp_path))
    cmd = [sys.executable, "-B", "-m", "freefall.cli", "chatgpt", "status"]
    pipe = subprocess.PIPE
    with subprocess.Popen(cmd, stdin=pipe, stdout=pipe, stderr=pipe, env=env) as p:
        assert p.wait(60) == 0, p.stderr.read()
        assert p.stdout.read().split() == [b"signed_in=false"]
