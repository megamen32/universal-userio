"""Original archive-locked transcription claim, no process authority."""
import uuid
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_transcription_claim_for,
)


def _unit(call):
    return "agentcall-transcribe@"+call+".service"


def _bound(call,job):
    return job.get("callId")==call and job.get("unit")==_unit(call)


def _attempts(job,default):
    value=job.get("submitAttempts",default)
    if type(value) is not int or value<0:raise ValueError("invalid transcription submit attempt")
    return value


def _legacy_reserve(call,previous):
    if str(uuid.UUID(call))!=call:raise ValueError("invalid transcription call")
    if previous is not None:
        if type(previous) is not dict:raise ValueError("invalid transcription claim")
        if previous.get("status")!="SUBMIT_FAILED":return False,previous
        if not _bound(call,previous):raise ValueError("transcription claim identity mismatch")
        if _attempts(previous,1)>=3:return False,previous
        job=dict(previous)
    else:
        job={"callId":call,"unit":_unit(call),"submitAttempts":0}
    job.update(submitAttempts=_attempts(job,0)+1,status="QUEUED")
    return True,job


def _legacy_fail(call,current,attempt,reason):
    if (type(current) is not dict or not _bound(call,current)
            or current.get("status")!="QUEUED" or type(current.get("submitAttempts")) is not int
            or current.get("submitAttempts")!=attempt or not 1<=attempt<=3):
        return None
    return dict(current,status="SUBMIT_FAILED",error=reason)


def transcription_claim_operations():
    evaluate=configured_read_evaluator()
    if evaluate is None:return _legacy_reserve,_legacy_fail
    operations=native_voice_transcription_claim_for(evaluate)
    if operations is None:raise CoreBindingError()
    return operations
