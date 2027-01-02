"""Selected existing call-owned running-command queue transition."""
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_command_queue_for,
)


def _job(job):
    return type(job) is dict and type(job.get("id")) is str and bool(job["id"]) and type(job.get("heard")) is str


def _validate(jobs,job):
    if type(jobs) is not list or len(jobs)>5 or not all(_job(item) for item in jobs) or not _job(job):
        raise ValueError("invalid voice command queue")


def _legacy_append(jobs,job):
    _validate(jobs,job)
    return (jobs+[job])[-5:]


def _legacy_complete(jobs,job):
    _validate(jobs,job)
    return jobs[1:] if jobs and jobs[0]==job else None


def command_queue_operations():
    evaluate=configured_read_evaluator()
    if evaluate is None:return _legacy_append,_legacy_complete
    operations=native_voice_command_queue_for(evaluate)
    if operations is None:raise CoreBindingError()
    return operations
