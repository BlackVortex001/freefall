"""One line per paid model call, with what it cost at the list price.

`sink` gets the line; the server sets it to its log, and without one nothing
is said. Each call says its own cost, never a total, so that adding the lines
up (clients/scripts/measure_log.py) counts nothing twice. An estimate, not a
bill: input the provider had cached is counted at the full price.
"""

from typing import Callable

sink: Callable[[str], None] | None = None


def _say(kind: str, spec: str, amount: str, usd: float | None) -> None:
    if sink is not None:
        cost = "price unknown" if usd is None else f"${usd:.6f} estimated"
        sink(f"cost: {kind} {spec.partition(':')[0].removesuffix('-realtime')}: {amount}, {cost}")


def call(kind: str, provider, before) -> None:
    """The call that `provider` just ended: also one that failed or was cut,
    which can be paid too and often does not say its tokens. `before` is its
    `timing` from before the call: still the same one, nothing was asked."""
    from .live.base import PRICES

    timing = getattr(provider, "timing", None)
    if timing is before:
        return
    tin, tout = getattr(timing, "input_tokens", None), getattr(timing, "output_tokens", None)
    if tin is None or tout is None:
        return _say(kind, provider.name, "tokens unknown", None)
    p = PRICES.get(provider.name.partition(":")[2])
    usd = (tin * p["in_image"] + tout * p["out_text"]) / 1e6 if p else None
    _say(kind, provider.name, f"{tin} in, {tout} out", usd)


def unknown(kind: str, spec: str) -> None:
    """A paid call whose service does not say its price here."""
    _say(kind, spec, "tokens unknown", None)


def speech(spec: str, seconds: float) -> None:
    """`seconds` of sound sent to be transcribed."""
    from .live.base import STT_PER_MIN

    price = STT_PER_MIN.get(spec.partition(":")[2])
    _say("transcription", spec, f"{seconds:.1f} s", None if price is None else price * seconds / 60)


def live(spec: str, tokens: int, usd: float | None) -> None:
    _say("live", spec, f"{tokens} tokens", usd)
