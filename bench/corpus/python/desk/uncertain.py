"""A value with a confidence, which must be checked before use."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Generic, TypeVar

T = TypeVar("T")


@dataclass(frozen=True)
class Uncertain(Generic[T]):
    value: T
    confidence: float

    def __post_init__(self) -> None:
        assert 0.0 <= self.confidence <= 1.0, "confidence must be in [0, 1]"


def at_least(guess: Uncertain[T], min_confidence: float, fallback: T) -> T:
    return guess.value if guess.confidence >= min_confidence else fallback
