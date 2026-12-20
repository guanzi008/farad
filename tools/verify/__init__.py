"""Modular verification suite package for Farad."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Callable

PASS = "PASS"
FAIL = "FAIL"
WARN = "WARN"
SKIP = "SKIP"


@dataclass
class SuiteResult:
    name: str
    status: str
    summary: str
    duration_s: float = 0.0
    metrics: dict[str, Any] = field(default_factory=dict)
    details: list[str] = field(default_factory=list)
    output: str = ""

    def to_dict(self) -> dict[str, Any]:
        return {
            "name": self.name,
            "status": self.status,
            "summary": self.summary,
            "duration_s": round(self.duration_s, 3),
            "metrics": self.metrics,
            "details": self.details,
        }


@dataclass(frozen=True)
class SuiteSpec:
    name: str
    description: str
    default: bool
    runner: Callable[..., SuiteResult]
