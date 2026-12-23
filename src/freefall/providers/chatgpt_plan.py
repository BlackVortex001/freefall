"""`chatgpt-plan:<model>`: the user's ChatGPT plan through Sign in with ChatGPT.

The system browser signs in, a listener on 127.0.0.1 takes the answer, and
the Responses API is called with the token instead of an API key
(https://developers.openai.com/siwc/token-sharing-open-source). An API key is
never used in its place. The sign-in lives in one owner-only file in the data
folder; on Windows its tokens are encrypted for the user (DPAPI). Audio is not
part of the plan: speech keeps its own provider.
"""

from __future__ import annotations

import asyncio
import base64
import hashlib
import hmac
import json
import queue
import re
import secrets
import sys
import threading
import time
import uuid
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

import httpx

from ..config import http_verify

from ..app_notes import locked, replace_json
from ..datadir import PLAN_FILE
from ._http import USER_AGENT
from .base import ProviderError
from .openai_responses import OpenAIResponses

# As published in ISSUER/.well-known/openid-configuration. Fixed here, so
# nothing on the network or in a config file can move where tokens go.
ISSUER = "https://auth.openai.com"
AUTHORIZE = f"{ISSUER}/api/accounts/authorize"
TOKEN = f"{ISSUER}/api/accounts/oauth/token"
REVOKE = f"{ISSUER}/api/accounts/oauth/revoke"
JWKS = f"{ISSUER}/.well-known/jwks.json"
API = "https://api.openai.com/v1"
PLAN_SCOPE = "chatgpt.tokens.use.direct"
SCOPES = f"openid profile email offline_access resource.invoke {PLAN_SCOPE}"
USAGE_URL = "https://chatgpt.com/settings/usage"
SIGN_IN_WAIT_S = 300
HTTP_TIMEOUT_S = 15
# The refresh token is of no more use: only a new sign-in helps.
ENDED = {
    "invalid_grant",
    "invalid_refresh_token",
    "token_expired",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "refresh_token_reused",
}
SIGN_IN_AGAIN = "Your ChatGPT sign-in has ended. Choose Continue with ChatGPT again (freefall chatgpt login)."
NOT_SIGNED_IN = "Not signed in with ChatGPT. Choose Continue with ChatGPT in Settings (freefall chatgpt login)."
REASONS = {
    "subscription_sharing_user_not_eligible": "This ChatGPT account cannot use its plan in other apps.",
    "subscription_sharing_usage_limit_exceeded": f"ChatGPT usage limit reached. Review it at {USAGE_URL}",
    "subscription_sharing_usage_unavailable": "ChatGPT cannot check your plan's usage now. Try again in a minute.",
    "subscription_sharing_user_unavailable": "ChatGPT cannot check your account now. Try again in a minute.",
    "subscription_sharing_unsupported_capability": "The ChatGPT plan does not support this request. Pick another model.",
    "subscription_sharing_invalid_user": SIGN_IN_AGAIN,
}


def explained(exc: ProviderError) -> ProviderError:
    """The plan's own errors in plain words; any other one unchanged."""
    text = str(exc)
    for code, why in REASONS.items():
        if code in text:
            # A 503 passes: it keeps what a retry needs.
            again = {"status": 503, "retry_after": exc.retry_after} if exc.status == 503 else {}
            return ProviderError(f"{why} ({code})", **again)
    return exc


def _refusal(response: httpx.Response) -> str:
    """The error code of an OAuth reply, never its other text."""
    try:
        code = response.json().get("error")
        code = code.get("code") if isinstance(code, dict) else code
    except (ValueError, AttributeError):
        code = None
    return code if isinstance(code, str) and re.fullmatch(r"[a-z_]{1,60}", code) else f"HTTP {response.status_code}"


def _seal(text: str) -> str:
    if sys.platform != "win32":
        return text
    from .._win32 import dpapi

    return base64.b64encode(dpapi(text.encode(), protect=True)).decode("ascii")


def _unseal(text: str) -> str:
    if sys.platform != "win32":
        return text
    from .._win32 import dpapi

    return dpapi(base64.b64decode(text), protect=False).decode()


class _Callback(BaseHTTPRequestHandler):
    timeout = 10  # a browser may open a connection it never uses

    def do_GET(self):
        url = urlsplit(self.path)
        answer = {k: v[0] for k, v in parse_qs(url.query).items()}
        ours = url.path == "/auth/callback" and hmac.compare_digest(
            answer.get("state", "").encode(), self.server.expected_state.encode()
        )
        if ours:
            self.server.answers.put(answer)
        page = b"<!doctype html><meta charset=utf-8><title>Freefall</title><p>You can close this tab and go back to Freefall."
        self.send_response(200 if ours else 404)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.end_headers()
        self.wfile.write(page if ours else b"Not found")

    def log_message(self, *args):
        """Nothing: the request line holds the sign-in code."""


class Plan:
    """The saved sign-in, one per data folder."""

    def __init__(self, path: str | Path):
        self.path = Path(path).expanduser()

    @classmethod
    def of(cls, config) -> Plan:
        return cls(Path(config.data_dir) / PLAN_FILE)

    # -------------------------------------------------------------- the file
    def _locked(self):
        return locked(self.path, "the ChatGPT sign-in")

    def _read(self) -> dict:
        try:
            state = json.loads(self.path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            return {}
        except (OSError, ValueError) as exc:
            raise ProviderError(f"cannot read the ChatGPT sign-in ({self.path}): {type(exc).__name__}") from None
        return state if isinstance(state, dict) else {}

    def _tokens(self, state: dict) -> dict | None:
        if not state.get("tokens"):
            return None
        try:
            tokens = json.loads(_unseal(state["tokens"]))
            access, refresh, _ = tokens["access"], tokens["refresh"], float(tokens["expires_at"])
        except (OSError, ValueError, TypeError, KeyError):  # another Windows user or computer
            return None
        return tokens if access and refresh else None

    def _save(self, state: dict, reply: dict, old_refresh: str = "") -> str:
        """Keep a token reply; returns the access token."""
        access, refresh = reply.get("access_token"), reply.get("refresh_token") or old_refresh
        if not (isinstance(access, str) and access and isinstance(refresh, str) and refresh):
            raise ProviderError("ChatGPT sign-in: the reply holds no token")
        lifetime = reply.get("expires_in")
        lifetime = lifetime if isinstance(lifetime, (int, float)) and lifetime > 0 else 3600
        tokens = {"access": access, "refresh": refresh, "expires_at": time.time() + lifetime}
        replace_json(self.path, {**state, "tokens": _seal(json.dumps(tokens))})
        return access

    def _forget(self, state: dict) -> None:
        """Signed out. The host and client ids stay: the next sign-in reuses them."""
        replace_json(self.path, {k: state[k] for k in ("host_id", "client_id") if k in state})

    def signed_in(self) -> bool:
        return self._tokens(self._read()) is not None

    def about(self) -> list[tuple[str, str]]:
        state = self._read()
        return [("account", state.get("account", "")), *(("model", m) for m in state.get("models", []))]

    # ------------------------------------------------------------ the network
    def _http(self) -> httpx.Client:
        return httpx.Client(verify=http_verify(), timeout=HTTP_TIMEOUT_S, headers={"user-agent": USER_AGENT})

    def access_token(self, refused: str | None = None) -> str:
        """A token good for a minute or more, renewed when needed or when the
        API `refused` the one it had. The lock spans the renewal: a refresh
        token works once, and the app and a terminal can share the sign-in."""
        with self._locked():
            state = self._read()
            tokens = self._tokens(state)
            if tokens is None:
                raise ProviderError(NOT_SIGNED_IN)
            if tokens["access"] != refused and tokens["expires_at"] > time.time() + 60:
                return tokens["access"]
            form = {
                "grant_type": "refresh_token",
                "client_id": state["client_id"],
                "refresh_token": tokens["refresh"],
                "resource": API,
            }
            with self._http() as http:
                reply = http.post(TOKEN, data=form)
            if reply.is_success:
                return self._save(state, reply.json(), tokens["refresh"])
            code = _refusal(reply)
            if code in ENDED:
                self._forget(state)
                raise ProviderError(SIGN_IN_AGAIN)
            raise ProviderError(f"ChatGPT sign-in could not be renewed ({code})", status=reply.status_code)

    def sign_in(self, open_browser=webbrowser.open, wait: float = SIGN_IN_WAIT_S) -> str:
        """Sign in through the browser; returns a note for the user, or ""."""
        with self._locked():
            state = self._read()
            if "host_id" not in state:
                state["host_id"] = f"urn:uuid:{uuid.uuid4()}"
                replace_json(self.path, state)
        known = state.get("client_id")
        nonce, verifier = secrets.token_urlsafe(32), secrets.token_urlsafe(48)
        digest = hashlib.sha256(verifier.encode()).digest()
        server = ThreadingHTTPServer(("127.0.0.1", 0), _Callback)
        server.daemon_threads = True
        server.answers = queue.Queue()
        server.expected_state = secrets.token_urlsafe(32)
        redirect = f"http://127.0.0.1:{server.server_port}/auth/callback"
        query = {
            "client_id": known or "dynamic_agent_client",
            "ext_agent_host_id": state["host_id"],
            "response_type": "code",
            "redirect_uri": redirect,
            "scope": SCOPES,
            "resource": API,
            "state": server.expected_state,
            "nonce": nonce,
            "code_challenge": base64.urlsafe_b64encode(digest).rstrip(b"=").decode("ascii"),
            "code_challenge_method": "S256",
        }
        if not known:
            query["agent_name_hint"] = "Freefall"
        url = f"{AUTHORIZE}?{urlencode(query)}"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            if not open_browser(url):
                print(f"Open this link to sign in:\n{url}", file=sys.stderr, flush=True)
            answer = server.answers.get(timeout=wait)
        except queue.Empty:
            # An app disconnected in ChatGPT's settings may only get an error page.
            self._unregister()
            raise ProviderError("ChatGPT sign-in: no answer from the browser. Try again.") from None
        finally:
            server.shutdown()
            server.server_close()
        if answer.get("iss", ISSUER) != ISSUER:
            raise ProviderError("ChatGPT sign-in: the answer came from another issuer")
        if "error" in answer or "code" not in answer:
            self._refused(answer.get("error", ""), known)
        client_id = answer.get("client_id") or known
        if not client_id or (known and client_id != known):
            raise ProviderError("ChatGPT sign-in: the answer names no app, or another one. Try again.")
        form = {
            "grant_type": "authorization_code",
            "client_id": client_id,
            "code": answer["code"],
            "code_verifier": verifier,
            "redirect_uri": redirect,
            "resource": API,
        }
        with self._http() as http:
            reply = http.post(TOKEN, data=form)
            if not reply.is_success:
                self._refused(_refusal(reply), known)
            tokens = reply.json()
            keys = http.get(JWKS).raise_for_status().json()
        claims = self._identity(tokens.get("id_token"), keys, client_id, nonce)
        if PLAN_SCOPE not in str(tokens.get("scope", SCOPES)).split():
            raise ProviderError("ChatGPT sign-in: use of your ChatGPT plan was not allowed. Try again and allow it.")
        account = claims.get("email") or claims.get("name") or "ChatGPT"
        models, note = self._listed(str(tokens.get("access_token")))
        # The one write of a sign-in, last: a cancel before it leaves nothing.
        with self._locked():
            self._save(state | {"client_id": client_id, "account": str(account), "models": models}, tokens)
        return note

    def refresh_models(self) -> str:
        """List the models if the sign-in could not; returns a note, or ""."""
        state = self._read()
        if state.get("models") or self._tokens(state) is None:
            return ""
        try:
            models, note = self._listed(self.access_token())
        except (ProviderError, httpx.HTTPError) as exc:
            return str(exc) or type(exc).__name__
        with self._locked():
            now = self._read()
            if now.get("tokens") and now.get("account") == state.get("account"):
                replace_json(self.path, {**now, "models": models})
        return note

    def _unregister(self) -> None:
        """The next sign-in registers this app again."""
        with self._locked():
            state = self._read()
            if not state.get("tokens"):  # a renewal needs the id
                state.pop("client_id", None)
                replace_json(self.path, state)

    def _refused(self, code: str, known: str | None):
        if code == "access_denied":
            raise ProviderError("ChatGPT sign-in was cancelled.")
        if known and code in ("invalid_client", "unauthorized_client"):
            self._unregister()
        code = code if re.fullmatch(r"[A-Za-z0-9_ ]{1,60}", code) else "unknown error"
        raise ProviderError(f"ChatGPT sign-in failed ({code}). Try again.")

    @staticmethod
    def _identity(id_token, keys: dict, client_id: str, nonce: str) -> dict:
        import jwt

        try:
            kid = jwt.get_unverified_header(id_token).get("kid")
            key = next((k for k in jwt.PyJWKSet.from_dict(keys).keys if k.key_id == kid), None)
            if key is None:
                raise jwt.InvalidTokenError("unknown key")
            claims = jwt.decode(
                id_token,
                key,
                algorithms=["RS256"],
                audience=client_id,
                issuer=ISSUER,
                leeway=60,
                options={"require": ["exp", "iat", "iss", "aud", "sub"]},
            )
            if not hmac.compare_digest(str(claims.get("nonce")).encode(), nonce.encode()):
                raise jwt.InvalidTokenError("another nonce")
        except jwt.PyJWTError as exc:
            raise ProviderError(f"ChatGPT sign-in: the identity could not be verified ({type(exc).__name__})") from None
        return claims

    def _listed(self, access: str) -> tuple[list[str], str]:
        """The models, and a note when they could not be listed."""
        try:
            return self._models(access), ""
        except (ProviderError, httpx.HTTPError, ValueError, AttributeError) as exc:
            why = str(exc) if isinstance(exc, ProviderError) else type(exc).__name__
            return [], f"Signed in with ChatGPT, but its models could not be listed: {why}"

    def _models(self, access: str) -> list[str]:
        with self._http() as http:
            reply = http.get(f"{API}/models", headers={"Authorization": f"Bearer {access}"})
        if not reply.is_success:
            # Only a code we know: the body could repeat the token.
            code = next((c for c in REASONS if c in reply.text), "")
            raise explained(ProviderError(f"HTTP {reply.status_code} {code}".strip()))
        rows = reply.json().get("models") or []
        return [
            m["slug"]
            for m in rows
            if isinstance(m, dict) and isinstance(m.get("slug"), str) and m.get("visibility") == "list"
        ]

    def sign_out(self) -> str:
        """Forget the sign-in here and at OpenAI; returns a note, or ""."""
        with self._locked():
            state = self._read()
            tokens = self._tokens(state)
            self._forget(state)
        if tokens is None:
            return ""
        form = {"token": tokens["refresh"], "token_type_hint": "refresh_token", "client_id": state["client_id"]}
        try:
            with self._http() as http:
                if http.post(REVOKE, data=form).is_success:
                    return ""
        except httpx.HTTPError:
            pass
        return "Signed out here, but OpenAI did not confirm it: disconnect Freefall in ChatGPT's settings too."


class ChatGPTPlanProvider(OpenAIResponses):
    def __init__(self, model: str, plan: Plan):
        super().__init__(model, base_url=API)
        self.name = f"chatgpt-plan:{model}"
        self.plan = plan

    def body(self, messages, images, tools, max_tokens) -> dict:
        """The plan refuses an output limit, system messages and plain function tools."""
        if tools:
            raise ProviderError("chatgpt-plan: models take no tools")
        body = super().body(messages, images, tools, max_tokens)
        del body["max_output_tokens"]
        body["instructions"] = "\n\n".join(m.content for m in messages if m.role == "system")
        body["input"] = [item for item in body["input"] if item["role"] != "system"]
        return body

    async def stream(self, messages, *, images=(), tools=(), max_tokens=800):
        refused = None
        while True:
            token = await asyncio.to_thread(self.plan.access_token, refused)
            self.api_key = token  # read before the next await, so another stream cannot change it
            try:
                async for text in super().stream(messages, images=images, tools=tools, max_tokens=max_tokens):
                    yield text
                return
            except ProviderError as exc:
                failed = exc
            why = explained(failed)
            if failed.status != 401 or why is not failed:
                raise why
            if refused:
                raise ProviderError(SIGN_IN_AGAIN)
            refused = token  # ended early: renew it once


def create(model: str, config) -> ChatGPTPlanProvider:
    return ChatGPTPlanProvider(model, Plan.of(config))
