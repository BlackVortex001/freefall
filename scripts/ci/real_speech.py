"""On Windows, with the MSI's own Python: download the voice for this PC, load
it and write down one spoken sentence, while the brain's loop keeps running.

    python -I scripts/ci/real_speech.py sentence.wav word
"""

import asyncio
import os
import sys
import time
import wave

from freefall.audio import local_speech

SPEC = "parakeet:v3"


async def main(path: str, word: str) -> None:
    local_speech.install(SPEC)
    with wave.open(path) as w:
        pcm, rate = w.readframes(w.getnframes()), w.getframerate()
    stalls = [0.0]

    async def beat():
        last = time.perf_counter()
        while True:
            await asyncio.sleep(0.02)
            stalls.append(time.perf_counter() - last)
            last = time.perf_counter()

    beating = asyncio.create_task(beat())
    ears = local_speech.LocalTranscription(SPEC)
    t = time.perf_counter()
    await ears.warm()
    loaded = time.perf_counter()
    text = await ears.transcribe(pcm, rate)
    done = time.perf_counter()
    beating.cancel()
    print(
        f"loaded in {loaded - t:.1f} s; {len(pcm) / 2 / rate:.1f} s of sound written in {done - loaded:.1f} s; "
        f"longest stall of the brain {max(stalls):.2f} s; heard: {text}"
    )
    assert word in text.lower(), "the sentence was not understood"
    assert max(stalls) < 1, "the brain was blocked while the model loaded"
    sys.stdout.flush()
    os._exit(0)  # as abrupt as a killed brain: the model's process must end by itself


if __name__ == "__main__":
    asyncio.run(main(*sys.argv[1:]))
