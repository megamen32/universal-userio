"""Generate/check Rust transition fixtures from the real Python SQLite Store.

No provider calls, no production data, no Rust runtime activation. Run this
test to detect drift in the still-authoritative Python write boundary.
"""
from pathlib import Path
from unittest.mock import patch
import json

from universal_userio.store import SQLiteUserIOStore

REFERENCE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/delivery_state_reference.tsv"
NOW = 100.0


def _json(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


BASE_INPUT = dict(row_status="sending", row_state="claimed", attempts=3, generation=7,
                  row_receipt="", old_next=90.0, old_last=80.0, old_reason="prior",
                  row_evidence={"native_claim": {"id": "pinned"},
                                "whatsapp_connector_claim": {"id": "pinned-wa"},
                                "ignored": "old"},
                  expected_generation=7, expected_lease_owner=None,
                  lease_worker=None, lease_until=None, automatic=True,
                  terminal_unknown=False, prior_status=None, prior_state=None,
                  resolution="unknown", receipt=None, reason="read_pending",
                  next_check=110.0, evidence={"observed": "new"})

CASES = [
    ("automatic_unknown", {}),
    ("manual_unknown", {"automatic":False}),
    ("terminal_unknown", {"terminal_unknown":True}),
    ("already_unknown_terminal_guard_no_write", {"row_status":"delivery_unknown","prior_status":"sending","terminal_unknown":True}),
    ("late_terminal_approved_guard_no_write", {"row_status":"approved","row_state":"delivered","row_receipt":"exact",
             "resolution":"delivered","receipt":"exact","prior_status":"sending","terminal_unknown":True}),
    ("matching_delivered_records_metadata", {"row_status":"approved","row_state":"delivered","row_receipt":"exact",
             "resolution":"delivered","receipt":"exact"}),
    ("mismatched_terminal_receipt_ignored", {"row_status":"approved","row_state":"delivered","row_receipt":"exact",
             "resolution":"delivered","receipt":"foreign"}),
    ("definite_not_submitted_records_metadata", {"row_status":"proposed","row_state":"not_submitted",
             "resolution":"not_submitted","receipt":None}),
    ("proposed_not_released_ignored", {"row_status":"proposed","row_state":"claimed","resolution":"not_submitted"}),
    ("rejected_ignored", {"row_status":"rejected","row_state":""}),
    ("stale_generation_precedes_lease", {"expected_generation":6,"expected_lease_owner":"owner-a",
             "lease_worker":"owner-b","lease_until":101.0}),
    ("lease_expires_exactly_at_check", {"expected_lease_owner":"owner-a","lease_worker":"owner-a","lease_until":100.0}),
    ("wrong_lease_owner", {"expected_lease_owner":"owner-a","lease_worker":"owner-b","lease_until":101.0}),
    ("missing_expected_lease", {"expected_lease_owner":"owner-a"}),
    ("valid_lease", {"expected_lease_owner":"owner-a","lease_worker":"owner-a","lease_until":100.01}),
    ("no_expected_generation_or_lease", {"expected_generation":None,"expected_lease_owner":None,
             "lease_worker":"someone","lease_until":1.0}),
    ("empty_prior_status_falls_back", {"prior_status":"","prior_state":"","terminal_unknown":True}),
    ("explicit_previous_state_preserved", {"prior_status":"sending","prior_state":"historical_claim","row_status":"delivery_unknown"}),
    ("empty_resolution_reason_fallback", {"resolution":"","reason":"","next_check":None,"evidence":{},"row_evidence":{}}),
    ("delivered_does_not_approve_sending", {"resolution":"delivered","receipt":"exact","reason":None}),
    ("retry_ready_does_not_submit", {"resolution":"retry_ready","reason":None}),
    ("stale_evidence_kept_but_audit_composed", {"expected_generation":6,"evidence":{"native_claim":{"id":"foreign"},
             "whatsapp_connector_claim":{"id":"foreign-wa"}}}),
]

INPUT_FIELDS = [
    "name","row_status","row_state","attempts","generation","row_receipt",
    "old_next","old_last","old_reason","row_evidence","expected_generation",
    "expected_lease_owner","lease_worker","lease_until","automatic","terminal_unknown",
    "prior_status","prior_state","resolution","receipt","reason","next_check","now","payload",
]
OUTPUT_FIELDS = ["final_status","final_state","final_attempts","final_next","final_last",
                 "final_reason","final_evidence","stale","event_prev_status","event_prev_state",
                 "event_new_status","event_new_state","event_resolution","event_reason",
                 "event_evidence","event_automatic","event_checked_at","write_mode"]
FIELDS = INPUT_FIELDS + OUTPUT_FIELDS


def _cell(value):
    if value is None:
        return "~"
    if isinstance(value,bool):
        return "true" if value else "false"
    if isinstance(value,dict):
        value=_json(value)
    value=str(value)
    assert "\t" not in value and "\n" not in value and value!="~"
    return value


def reference_tsv(store):
    rows=["\t".join(FIELDS)]
    user=store.default_user_id
    chat=store.create_conversation("sms","fixture-peer")["id"]
    db=store._connection
    for name, changes in CASES:
        case={**BASE_INPUT,**changes}
        did="fixture-"+name
        with db:
            db.execute("""INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,
                delivery_state,delivery_attempts,delivery_attempt_generation,outbox_receipt,
                delivery_next_check_at,delivery_last_checked_at,delivery_reason,delivery_evidence_json)
                VALUES (?,?,?,'synthetic',?,1,?,?,?,?,?,?,?,?)""",
                (user,did,chat,case["row_status"],case["row_state"],case["attempts"],case["generation"],
                 case["row_receipt"],case["old_next"],case["old_last"],case["old_reason"],_json(case["row_evidence"])))
            if case["lease_worker"] is not None:
                db.execute("INSERT INTO draft_delivery_reconciliation_leases VALUES (?,?,?,?)",
                           (user,did,case["lease_worker"],case["lease_until"]))
        result={"resolution":case["resolution"],"receipt":case["receipt"],"reason":case["reason"]}
        with patch("universal_userio.store.time.time",return_value=NOW):
            final=store.record_draft_delivery_reconciliation(did,user_id=user,result=result,
                automatic=case["automatic"],terminal_unknown=case["terminal_unknown"],
                next_check_at=case["next_check"],previous_status=case["prior_status"],
                previous_delivery_state=case["prior_state"],expected_generation=case["expected_generation"],
                expected_lease_owner=case["expected_lease_owner"],evidence=case["evidence"])
        event=store.draft_delivery_reconciliation_events(did,user_id=user)[0]
        # Encoding/pinned-claim composition is the existing Python boundary,
        # not a new provider decision. Verify that payload and event agree.
        payload={**case["evidence"]}
        for key in ("native_claim","whatsapp_connector_claim"):
            if key in case["row_evidence"]:
                payload[key]=case["row_evidence"][key]
        assert event["evidence"]==payload
        write_mode=("unknown" if final["status"]!=case["row_status"]
                    else "metadata" if final["last_checked_at"]==NOW else "none")
        data={**case,"name":name,"now":NOW,"payload":payload,
              "final_status":final["status"],"final_state":final["delivery_state"],
              "final_attempts":final["attempts"],"final_next":final["next_check_at"],
              "final_last":final["last_checked_at"],"final_reason":final["reason"],
              "final_evidence":final["evidence"],"stale":final["stale"],
              "event_prev_status":event["previous_status"],"event_prev_state":event["previous_delivery_state"],
              "event_new_status":event["new_status"],"event_new_state":event["new_delivery_state"],
              "event_resolution":event["resolution"],"event_reason":event["reason"],"event_evidence":event["evidence"],
              "event_automatic":event["automatic"],"event_checked_at":event["checked_at"],"write_mode":write_mode}
        rows.append("\t".join(_cell(data[key]) for key in FIELDS))
    return "\n".join(rows)+"\n"


def test_reference_fixture_matches_authoritative_python_store(tmp_path):
    store=SQLiteUserIOStore(tmp_path/"delivery-reference.sqlite3")
    try:
        assert reference_tsv(store)==REFERENCE.read_text()
    finally:
        store.close()


def state_wire_cases():
    """Versioned DTOs derived from actual Python row/audit fixtures."""
    lines=REFERENCE.read_text().splitlines()
    fields=lines[0].split("\t")
    result=[]
    for line in lines[1:]:
        data=dict(zip(fields,line.split("\t"),strict=True))

        def maybe(key,convert=str):
            return None if data[key]=="~" else convert(data[key])

        def boolean(key):
            assert data[key] in ("true","false")
            return data[key]=="true"

        def metadata(prefix):
            if prefix=="row":
                return {"attempts":int(data["attempts"]),"next_check_at":maybe("old_next",float),
                        "last_checked_at":maybe("old_last",float),"reason":data["old_reason"],
                        "evidence_json":data["row_evidence"]}
            return {"attempts":int(data["final_attempts"]),"next_check_at":maybe("final_next",float),
                    "last_checked_at":maybe("final_last",float),"reason":data["final_reason"],
                    "evidence_json":data["final_evidence"]}

        check={"now":float(data["now"]),"automatic":boolean("automatic"),
               "terminal_unknown":boolean("terminal_unknown"),"next_check_at":maybe("next_check",float),
               "previous_status":maybe("prior_status"),"previous_delivery_state":maybe("prior_state"),
               "expected_generation":maybe("expected_generation",int),
               "expected_lease_owner":maybe("expected_lease_owner"),"resolution":maybe("resolution"),
               "receipt":maybe("receipt"),"reason":maybe("reason"),"evidence_json":data["payload"]}
        lease=None if data["lease_worker"]=="~" else {
            "worker_id":data["lease_worker"],"lease_until":float(data["lease_until"])}
        initial={"status":data["row_status"],"delivery_state":data["row_state"],
                 "generation":int(data["generation"]),"receipt":data["row_receipt"],
                 "metadata":metadata("row")}
        final={**initial,"status":data["final_status"],"delivery_state":data["final_state"],
               "metadata":metadata("final")}
        mode=data["write_mode"]
        write={"kind":"mark_delivery_unknown" if mode=="unknown" else mode}
        if mode!="none":
            write["metadata"]=metadata("final")
        event={"checked_at":float(data["event_checked_at"]),"automatic":boolean("event_automatic"),
               "previous_status":data["event_prev_status"],"previous_delivery_state":data["event_prev_state"],
               "new_status":data["event_new_status"],"new_delivery_state":data["event_new_state"],
               "resolution":data["event_resolution"],"reason":data["event_reason"],
               "evidence_json":data["event_evidence"]}
        request_id="state-"+data["name"]
        request={"version":1,"request_id":request_id,"operation":"delivery.record_reconciliation",
                 "input":{"row":initial,"lease":lease,"check":check}}
        expected={"version":1,"request_id":request_id,"ok":True,"result":{
                  "row_write":write,"final_state":final,"event":event,
                  "stale_reason":data["event_reason"] if boolean("stale") else None}}
        result.append((request,expected))
    return result


def shared_wire_cases():
    source=json.loads((REFERENCE.parent/"read_contract_v1.json").read_text())
    rows=[]
    for i,case in enumerate(source["cases"]):
        read=case["operation"]=="channels.read"
        payload={"target":case["target"],"result":case["result"]}
        if not read:
            payload["account_ref"]=case["account_ref"]
        request_id=f"read-{i}"
        request={"version":1,"request_id":request_id,
                 "operation":"read.validate_one" if read else "history.validate_stored","input":payload}
        expected={"version":1,"request_id":request_id,"ok":True,"result":{"valid":case["valid"]}}
        rows.append((request,expected))
    peer_rows=json.loads((REFERENCE.parent/"peer_identity_v1.json").read_text())
    for case in peer_rows:
        request_id=f"peer-{case['id']}"
        request={"version":1,"request_id":request_id,"operation":"peer.conversation_key",
                 "input":case["lexemes"]}
        expected={"version":1,"request_id":request_id,"ok":True,"result":{
                  "conversation_key":case["expected"]}}
        rows.append((request,expected))
    projection_rows=json.loads((REFERENCE.parent/"source_projection_v1.json").read_text())
    for case in projection_rows:
        for kind in ("author","source"):
            request_id=f"projection-{case['id']}-{kind}"
            request={"version":1,"request_id":request_id,"operation":f"message.project_{kind}",
                     "input":{kind:case[kind],"routing":case["lexemes"]}}
            expected={"version":1,"request_id":request_id,"ok":True,"result":case[f"expected_{kind}"]}
            rows.append((request,expected))
    return rows+state_wire_cases()


def test_shared_wire_fixture_round_trips_without_transport():
    rows=shared_wire_cases()
    assert len(rows)==145
    assert len({request["request_id"] for request,_ in rows})==145
    assert {request["operation"] for request,_ in rows}=={
        "read.validate_one","history.validate_stored","peer.conversation_key","delivery.record_reconciliation",
        "message.project_author","message.project_source"}
    # This proves the Python JSON DTOs, not the compiled Rust evaluator.
    for request,expected in rows:
        assert json.loads(_json(request))==request
        assert json.loads(_json(expected))==expected


def verify_compiled_shared_stdio(binary):
    import subprocess
    rows=shared_wire_cases()
    result=subprocess.run([str(Path(binary).resolve())],
        input="".join(_json(request)+"\n" for request,_ in rows),
        capture_output=True,text=True,check=True,timeout=15)
    actual=[json.loads(line) for line in result.stdout.splitlines()]
    assert len(actual)==len(rows)
    for response,(request,expected) in zip(actual,rows):
        assert response==expected,request["request_id"]


if __name__=="__main__":
    import argparse
    parser=argparse.ArgumentParser()
    parser.add_argument("--binary",required=True)
    verify_compiled_shared_stdio(parser.parse_args().binary)
    print("Rust shared stdio read/peer/state/projection parity: 145 actual Python fixture cases passed")
