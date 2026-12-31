"""Exact Matrix account and caller binding shared by intake and the callee."""
from __future__ import annotations

from dataclasses import dataclass
from typing import Mapping


@dataclass(frozen=True)
class MatrixDotRoute:
    account_ref: str
    callee: str
    caller: str

    @classmethod
    def from_env(cls, env: Mapping[str, str]) -> MatrixDotRoute | None:
        account = env.get("USERIO_MATRIX_DOT_ACCOUNT_REF", "").strip()
        callee = env.get("USERIO_MATRIX_DOT_CALLEE", "").strip()
        caller = env.get("USERIO_MATRIX_DOT_CALLER", "").strip()
        if not (account or callee or caller):
            return None
        if not account.startswith("matrix:") or not all(
            mxid.startswith("@") and ":" in mxid for mxid in (callee, caller)
        ) or callee == caller:
            raise ValueError("incomplete Matrix Dot account binding")
        return cls(account, callee, caller)

    def selects(self, account_ref: str, callee: str) -> bool:
        # A stale/mislabeled callee may not fall through to the ordinary answer.
        return account_ref == self.account_ref or callee == self.callee

    def permits(self, account_ref: str, callee: str, caller: str) -> bool:
        return (account_ref, callee, caller) == (self.account_ref, self.callee, self.caller)
