"""Text helpers."""

from __future__ import annotations


def clean(text: str) -> str:
    out = text.strip().lower()
    assert len(out) <= len(text), "clean must not grow the text"
    return out


def mentions_refund(text: str) -> bool:
    return "refund" in clean(text)


def mentions_outage(text: str) -> bool:
    return "down" in clean(text)


def mentions_cancel(text: str) -> bool:
    return "cancel" in clean(text)


def subject_size(subject: str) -> int:
    size = len(clean(subject))
    assert size >= 0
    return size
