"""The entry point: route a message and score it."""

from __future__ import annotations

from dataclasses import dataclass

from desk.host import LABELS
from desk.intent import confirm_intent, guess_intent
from desk.priority import priority

# Open decision: no data yet on what a wrong route costs (0.7 or 0.9).
THRESHOLD = 0.9


@dataclass(frozen=True)
class Triage:
    intent: str
    score: int


def triage(body: str, tier: int, age_hours: int) -> Triage:
    guess = guess_intent(body)
    intent = confirm_intent(guess, THRESHOLD)
    out = Triage(intent=intent, score=priority(tier, age_hours))
    assert out.intent in LABELS
    return out
