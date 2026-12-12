"""Times and service levels."""

from __future__ import annotations

from datetime import datetime

from desk.host import parse_utc


def received(raw: str) -> datetime:
    at = parse_utc(raw)
    return at


def sla_minutes(hours: int) -> int:
    return hours * 60
