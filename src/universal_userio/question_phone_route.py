"""Durable, owner-bound question calls over an injected Asterisk adapter."""
from __future__ import annotations

import json
import sqlite3
import uuid
from dataclasses import dataclass

PROTOCOL = "noticeplace.question.v1"


class UnknownAdmission(RuntimeError):
    pass


@dataclass(frozen=True)
class Admission:
    request_id: str
    attempt_id: str
    call_id: str
    not_after: float


class QuestionCallRoute:
    def __init__(self, database, asterisk, *, account, destination, actor, enabled=False,
                 store_generation="1"):
        self.asterisk = asterisk
        self.account, self.destination, self.actor = account, destination, actor
        self.enabled, self.store_generation = enabled, store_generation
        self.db = sqlite3.connect(database)
        self.db.execute("""CREATE TABLE IF NOT EXISTS question_calls (
            request_id TEXT PRIMARY KEY, attempt_id TEXT UNIQUE NOT NULL, call_id TEXT UNIQUE NOT NULL,
            account TEXT NOT NULL, destination TEXT NOT NULL, actor TEXT NOT NULL, generation TEXT NOT NULL,
            question TEXT NOT NULL, choices TEXT NOT NULL, not_after REAL NOT NULL,
            status TEXT NOT NULL, receipt TEXT)""")
        self.db.commit()

    def admit(self, request_id, question, choices, attempt_id, *, not_after):
        if not self.enabled: raise UnknownAdmission("unknown admission")
        if not isinstance(request_id, str) or not request_id or not isinstance(attempt_id, str) or not attempt_id:
            raise ValueError("invalid identity")
        if not isinstance(question, str) or not question or not isinstance(choices, list) or not choices:
            raise ValueError("invalid question")
        row = self.db.execute("SELECT * FROM question_calls WHERE request_id=?", (request_id,)).fetchone()
        if row:
            if row[1] != attempt_id or row[7] != question or json.loads(row[8]) != choices: raise ValueError("request conflict")
            return Admission(request_id, row[1], row[2], row[9])
        call_id = str(uuid.uuid5(uuid.NAMESPACE_URL, f"{self.actor}\0{self.account}\0{request_id}\0{attempt_id}"))
        self.db.execute("INSERT INTO question_calls VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
            (request_id, attempt_id, call_id, self.account, self.destination, self.actor,
             str(self.store_generation), question, json.dumps(choices), float(not_after), "admitted", None))
        self.db.commit()
        return Admission(request_id, attempt_id, call_id, float(not_after))

    def readback(self, attempt_id):
        row = self.db.execute("SELECT * FROM question_calls WHERE attempt_id=?", (attempt_id,)).fetchone()
        if not row: raise KeyError(attempt_id)
        return Admission(row[0], row[1], row[2], row[9])

    def dial(self, admission, *, now):
        row = self.db.execute("SELECT * FROM question_calls WHERE attempt_id=?", (admission.attempt_id,)).fetchone()
        if not row: raise UnknownAdmission("unknown admission")
        if row[10] == "unknown": return {"status": "unknown", "call_id": row[2]}
        if row[10] in {"expired", "no_answer", "confirmed"}: return {"status": row[10], "call_id": row[2]}
        if now >= row[9]:
            self.db.execute("UPDATE question_calls SET status='expired' WHERE attempt_id=?", (admission.attempt_id,)); self.db.commit()
            return {"status": "expired", "call_id": row[2]}
        if row[10] == "admitted":
            result = self.asterisk.dial(account=row[3], destination=row[4], call_id=row[2], request_id=row[0], attempt_id=row[1], question=row[7], choices=json.loads(row[8]), not_after=row[9])
            if result.get("call_id") != row[2]: raise ValueError("provider call identity mismatch")
            self.db.execute("UPDATE question_calls SET status='dialled' WHERE attempt_id=?", (admission.attempt_id,)); self.db.commit()
        return {"status": "dialled", "call_id": row[2]}

    def mark_unknown(self, admission):
        self.db.execute("UPDATE question_calls SET status='unknown' WHERE attempt_id=?", (admission.attempt_id,)); self.db.commit()

    def event(self, call_id, request_id, attempt_id, value, *, method, readback, confirmed):
        row = self.db.execute("SELECT * FROM question_calls WHERE attempt_id=? AND call_id=? AND request_id=?", (attempt_id, call_id, request_id)).fetchone()
        if not row or value not in json.loads(row[8]): raise ValueError("unbound answer")
        status = "confirmed" if readback and confirmed else "no_answer"
        receipt = {"protocol": PROTOCOL, "call_id": call_id, "request_id": request_id, "attempt_id": attempt_id,
                   "actor": row[5], "value": value, "method": method, "readback": bool(readback), "confirmation": bool(confirmed), "status": status}
        self.db.execute("UPDATE question_calls SET status=?,receipt=? WHERE attempt_id=?", (status, json.dumps(receipt), attempt_id)); self.db.commit()
        return receipt
