"""On Windows: the voice for this PC, from the click on Live to the words.
Starts the real brain as the app does (its stdin held open, an owner token),
with the real model, says one recorded sentence and waits for it in writing.

    python -I scripts/ci/real_speech.py sentence.wav word
"""

import asyncio
import json
import os
import secrets
import socket
import struct
import subprocess
import sys
import time
import wave

from websockets.asyncio.client import connect

from freefall.audio import local_speech
from freefall.server import OWNER_APP_ROLE, OWNER_TOKEN_ENV, owner_proof

SPEC = "parakeet:v3"


async def talk(port: int, token: str, pcm: bytes, word: str) -> None:
    for _ in range(100):
        try:
            ws = await connect(f"ws://127.0.0.1:{port}/v1/session", max_size=None)
            break
        except OSError:
            await asyncio.sleep(0.3)
    nonce, began = secrets.token_hex(16), time.monotonic()

    async def send(kind: str, **data) -> None:
        await ws.send(json.dumps({"type": kind, "data": data}))

    async def until(what: str, found, seconds: float) -> dict:
        async with asyncio.timeout(seconds):
            async for raw in ws:
                if isinstance(raw, bytes):
                    continue
                event = json.loads(raw)
                print(f"{time.monotonic() - began:6.2f} s", raw[:300], flush=True)
                if found(event["type"], event["data"]):
                    return event["data"]
        raise SystemExit(f"the session ended before {what}")

    await send(
        "session.create",
        modes=["dry-run"],
        mode="dry-run",
        platform="windows",
        capabilities=[],
        displays=[{"id": 1, "w": 800, "h": 600, "scale": 1}],
        owner_nonce=nonce,
        owner_proof=owner_proof(token, OWNER_APP_ROLE, nonce),
    )
    await until("it began", lambda kind, _: kind == "session.created", 20)
    await send("live.start", provider=f"local-voice:{SPEC}", speak=False)
    # What is said while the voice still loads waits, as from the app.
    state = await until("Live answered", lambda kind, _: kind == "live.state", 60)
    assert state["on"], state

    async def speak() -> None:
        step = 24000 * 2 // 25  # 40 ms, at the speed of speech
        sound = pcm + bytes(24000 * 2 * 2)
        for seq, at in enumerate(range(0, len(sound), step)):
            await ws.send(struct.pack(">BdI", 4, seq * 0.04, seq) + sound[at : at + step])
            await asyncio.sleep(0.04)

    speaking = asyncio.create_task(speak())
    await until(
        "the words",
        lambda kind, d: kind == "live.transcript" and d["role"] == "user" and word in d["text"].lower(),
        30,
    )
    speaking.cancel()


def main(path: str, word: str) -> None:
    local_speech.install(SPEC)
    with wave.open(path) as w:
        assert w.getframerate() == 24000
        pcm = w.readframes(w.getnframes())
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    token = secrets.token_hex(32)
    command = f"-I -B -m freefall.cli serve --host 127.0.0.1 --port {port} --only-named-hosted --provider fake:demo"
    brain = subprocess.Popen(
        [sys.executable, *command.split(), "--stt", SPEC, "--stt-language", "en"],
        stdin=subprocess.PIPE,
        env=os.environ | {"FREEFALL_EXIT_WITH_APP": "1", OWNER_TOKEN_ENV: token},
    )
    try:
        asyncio.run(talk(port, token, pcm, word))
    finally:
        brain.kill()  # abrupt: the model's process must end by itself


if __name__ == "__main__":
    main(*sys.argv[1:])
