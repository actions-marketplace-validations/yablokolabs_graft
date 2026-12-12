"""Host functions, the same set Graft's host.yaml declares."""

from __future__ import annotations

from datetime import datetime, timezone

from desk.uncertain import Uncertain

# Recorded answers for the model call, matched on exact arguments.
LABELS: tuple[str, ...] = ("cancel", "outage", "refund", "other")
_FIXTURES: dict[str, Uncertain[str]] = {
    "please cancel my plan": Uncertain("cancel", 0.94),
    "the app is down again": Uncertain("outage", 0.81),
    "i want my money back, maybe": Uncertain("refund", 0.55),
}


def classify(text: str, labels: tuple[str, ...]) -> Uncertain[str]:
    """Stands in for the model call. Unknown text is an error, as in Graft."""
    if labels != LABELS or text not in _FIXTURES:
        raise LookupError(f"no recorded answer for {text!r}")
    return _FIXTURES[text]


def parse_utc(text: str) -> datetime:
    return datetime.fromisoformat(text.replace("Z", "+00:00")).astimezone(timezone.utc)
