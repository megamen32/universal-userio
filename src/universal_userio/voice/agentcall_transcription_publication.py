"""Selected existing archive artifact publication, no path authority."""
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_archive_artifact_writer_for,
)


def transcription_artifact_writer():
    evaluate=configured_read_evaluator()
    if evaluate is None:return None
    writer=native_archive_artifact_writer_for(evaluate)
    if writer is None:raise CoreBindingError()
    return writer
