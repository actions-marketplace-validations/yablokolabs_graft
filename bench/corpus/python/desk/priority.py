"""Ordering tickets."""

from __future__ import annotations


def priority(tier: int, age_hours: int) -> int:
    return tier * 10 + age_hours
