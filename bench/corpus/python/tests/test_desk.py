from hypothesis import given, strategies as st
import pytest

from desk.intent import confirm_intent, guess_intent
from desk.priority import priority
from desk.text import clean, mentions_cancel, mentions_outage, mentions_refund, subject_size
from desk.timing import received, sla_minutes
from desk.triage import triage
from desk.uncertain import Uncertain


def test_clean_example() -> None:
    assert clean("  Please Cancel  ") == "please cancel"


@given(st.text())
def test_clean_never_grows(text: str) -> None:
    assert len(clean(text)) <= len(text)


@pytest.mark.parametrize("fn,word", [(mentions_refund, "refund"), (mentions_outage, "down"), (mentions_cancel, "cancel")])
def test_mentions(fn, word) -> None:  # type: ignore[no-untyped-def]
    assert fn(f"Something about {word} here") is True
    assert fn("Hello there") is False


def test_received() -> None:
    assert received("2026-12-12T09:30:00Z").isoformat() == "2026-12-12T09:30:00+00:00"


def test_subject_size() -> None:
    assert subject_size("  Refund please ") == 13


@given(st.text())
def test_subject_size_bound(subject: str) -> None:
    assert subject_size(subject) <= len(subject)


def test_sla() -> None:
    assert sla_minutes(4) == 240
    assert sla_minutes(0) == 0


def test_priority() -> None:
    assert priority(3, 5) == 35
    assert priority(0, 2) == 2


def test_guess_intent() -> None:
    assert guess_intent("Please cancel my plan") == Uncertain("cancel", 0.94)


def test_confirm_intent() -> None:
    assert confirm_intent(Uncertain("cancel", 0.94), 0.8) == "cancel"
    assert confirm_intent(Uncertain("refund", 0.55), 0.8) == "other"


def test_triage() -> None:
    out = triage("Please cancel my plan", 2, 1)
    assert (out.intent, out.score) == ("cancel", 21)
