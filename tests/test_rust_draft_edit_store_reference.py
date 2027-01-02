"""Exact native edit SQL after the actual legacy expiry on fictional SQLite."""
import json
from pathlib import Path
from unittest.mock import patch

import test_rust_draft_edit_effect_reference as old

NATIVE=Path(__file__).resolve().parents[1]/"rust/userio-read-store"


ORIGINAL_METHODS=old.existing_methods

def new_methods():
    methods=ORIGINAL_METHODS()
    def update_draft(self,draft_id,*,body,user_id=None):
        text,user=body.strip(),self._user(user_id)
        if not text:
            raise ValueError("draft body is required")
        self.expire_proposed_drafts(user_id=user)
        select=(NATIVE/"src/draft_edit_store_select.sql").read_text()
        update=(NATIVE/"src/draft_edit_store_update.sql").read_text()
        with self._lock,self._connection:
            self._connection.execute("BEGIN IMMEDIATE")
            row=self._connection.execute(select,(user,draft_id)).fetchone()
            if row is None:
                raise KeyError("draft not found")
            if row["status"]!="proposed":
                raise ValueError("only proposed drafts can be edited")
            if self._connection.execute(update,(text,user,draft_id)).rowcount!=1:
                raise ValueError("only proposed drafts can be edited")
        return methods["ReplyDraft"](str(row["id"]),str(row["conversation_id"]),text,"proposed")
    methods["update_draft"]=update_draft
    return methods


def test_native_edit_after_legacy_expiry_parity():
    cases=json.loads((NATIVE/"tests/fixtures/draft_edit_effect_cases.json").read_text())
    reference=[old.reference(case) for case in cases]
    with patch.object(old,"existing_methods",side_effect=new_methods):
        # Use the saved original factory inside replacement; no recursive call.
        for case,expected in zip(cases,reference):
            assert old.reference(case)==expected==case["expected"],case["name"]
