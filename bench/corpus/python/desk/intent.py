"""Guessing and confirming what a message is about."""

from __future__ import annotations

from desk.host import LABELS, classify
from desk.text import clean
from desk.uncertain import Uncertain, at_least


def guess_intent(text: str) -> Uncertain[str]:
    return classify(clean(text), LABELS)


def confirm_intent(guess: Uncertain[str], min_confidence: float) -> str:
    intent = at_least(guess, min_confidence, "other")
    assert intent in LABELS
    return intent
